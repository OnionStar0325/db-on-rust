use async_trait::async_trait;
use db_core::{
    BoundValue, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError,
    QueryResult, RowCursor, RowData, SchemaProvider, TableMeta,
};
use futures::TryStreamExt;
use std::sync::Arc;
use std::time::Instant;
use tiberius::{AuthMethod, Client, ColumnData, Config, QueryItem, Row};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;

pub struct MssqlDriver;

#[async_trait]
impl DbDriver for MssqlDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Mssql
    }

    fn display_name(&self) -> &'static str {
        "Microsoft SQL Server (Native TDS)"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let config = parse_mssql_config(connection_url)?;
        let tcp = TcpStream::connect(config.get_addr())
            .await
            .map_err(|e| DbError::ConnectionError(format!("TCP connection failed: {}", e)))?;
        tcp.set_nodelay(true)
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        let client = Client::connect(config, tcp.compat_write())
            .await
            .map_err(|e| DbError::ConnectionError(format!("TDS handshake failed: {}", e)))?;

        Ok(Box::new(MssqlConnection { client: Arc::new(tokio::sync::Mutex::new(client)) }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        let config = parse_mssql_config(connection_url)?;
        let tcp = TcpStream::connect(config.get_addr())
            .await
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;
        tcp.set_nodelay(true)
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        let client = Client::connect(config, tcp.compat_write())
            .await
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        Ok(Box::new(MssqlSchemaProvider { client }))
    }
}

/// MSSQL 연결 문자열 파싱 (예: mssql://user:password@host:port/database?trustServerCertificate=true)
fn parse_mssql_config(url: &str) -> Result<Config, DbError> {
    let clean = url.trim();
    let mut config = Config::new();

    // ADO.NET 형태 파싱 시도 (Server=...;Database=...;User Id=...;Password=...)
    if clean.contains(';') && clean.contains('=') {
        return Config::from_ado_string(clean)
            .map_err(|e| DbError::ConnectionError(format!("Invalid ADO connection string: {}", e)));
    }

    // URL 형태 파싱
    let parsed_url = clean.trim_start_matches("mssql://");
    let (auth_host, db_part) = if let Some(idx) = parsed_url.find('/') {
        (&parsed_url[..idx], Some(&parsed_url[idx + 1..]))
    } else {
        (parsed_url, None)
    };

    let (user_pass, host_port) = if let Some(idx) = auth_host.find('@') {
        (Some(&auth_host[..idx]), &auth_host[idx + 1..])
    } else {
        (None, auth_host)
    };

    let (host, port) = if let Some(idx) = host_port.find(':') {
        (&host_port[..idx], host_port[idx + 1..].parse::<u16>().unwrap_or(1433))
    } else {
        (host_port, 1433)
    };

    config.host(host);
    config.port(port);

    if let Some(user_pass) = user_pass {
        if let Some(idx) = user_pass.find(':') {
            config.authentication(AuthMethod::sql_server(&user_pass[..idx], &user_pass[idx + 1..]));
        } else {
            config.authentication(AuthMethod::sql_server(user_pass, ""));
        }
    }

    if let Some(db) = db_part {
        let db_name = db.split('?').next().unwrap_or(db);
        if !db_name.is_empty() {
            config.database(db_name);
        }
    }

    config.trust_cert(); // 개발 및 클라이언트 편의를 위한 SSL 기본 신뢰
    Ok(config)
}

/// 커서가 연결을 독점(OwnedMutexGuard)할 수 있도록 Arc<Mutex> 로 보관한다.
pub struct MssqlConnection {
    client: Arc<tokio::sync::Mutex<Client<Compat<TcpStream>>>>,
}

fn mssql_column_meta(col: &tiberius::Column) -> ColumnMeta {
    ColumnMeta {
        name: col.name().to_string(),
        data_type: ColumnType::Text,
        raw_type_name: format!("{:?}", col.column_type()),
        is_nullable: true,
        is_primary_key: false,
        comment: None,
    }
}

struct MssqlFetchCmd {
    n: usize,
    reply: tokio::sync::oneshot::Sender<Result<(Vec<RowData>, bool), DbError>>,
}

/// MSSQL 네이티브 커서: 전용 태스크가 연결과 TDS 결과 스트림을 소유하고,
/// 요청받은 만큼만 스트림에서 읽는다 (나머지 행은 서버/소켓 버퍼에 남아 있다).
pub struct MssqlCursor {
    columns: Vec<ColumnMeta>,
    tx: tokio::sync::mpsc::UnboundedSender<MssqlFetchCmd>,
}

#[async_trait]
impl RowCursor for MssqlCursor {
    fn columns(&self) -> &[ColumnMeta] {
        &self.columns
    }

    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(MssqlFetchCmd { n: n.max(1), reply })
            .map_err(|_| DbError::QueryError("cursor is closed".to_string()))?;
        rx.await.map_err(|_| DbError::QueryError("cursor task ended".to_string()))?
    }
}

#[async_trait]
impl DbConnection for MssqlConnection {
    async fn execute_query(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        let start = Instant::now();
        let mut client = self.client.lock().await;
        let stream = client
            .query(sql, &[])
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL query error: {}", e)))?;

        let rows_raw = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL result fetch error: {}", e)))?;

        let mut columns = Vec::new();
        if let Some(first_row) = rows_raw.first() {
            for col in first_row.columns() {
                columns.push(ColumnMeta {
                    name: col.name().to_string(),
                    data_type: ColumnType::Text,
                    raw_type_name: format!("{:?}", col.column_type()),
                    is_nullable: true,
                    is_primary_key: false,
                    comment: None,
                });
            }
        }

        let mut rows = Vec::new();
        for row in rows_raw {
            rows.push(convert_mssql_row(row));
        }

        let total_rows = rows.len();
        let elapsed = start.elapsed().as_millis() as u64;

        Ok(QueryResult {
            columns,
            rows,
            total_rows,
            affected_rows: 0,
            execution_time_ms: elapsed,
        })
    }

    async fn open_cursor(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        let client = Arc::clone(&self.client);
        let sql = sql.to_string();
        let (init_tx, init_rx) = tokio::sync::oneshot::channel::<Result<Vec<ColumnMeta>, DbError>>();
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<MssqlFetchCmd>();

        tokio::spawn(async move {
            let mut guard = client.lock_owned().await;
            let mut stream = match guard.query(sql.as_str(), &[]).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::QueryError(format!("MSSQL query error: {}", e))));
                    return;
                }
            };

            // 첫 번째 결과 집합의 메타데이터를 읽는다
            let mut columns: Vec<ColumnMeta> = Vec::new();
            let mut pending: Option<Row> = None;
            let mut finished = false;
            match stream.try_next().await {
                Ok(Some(QueryItem::Metadata(meta))) => {
                    columns = meta.columns().iter().map(mssql_column_meta).collect();
                }
                Ok(Some(QueryItem::Row(row))) => {
                    columns = row.columns().iter().map(mssql_column_meta).collect();
                    pending = Some(row);
                }
                Ok(None) => finished = true,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::QueryError(format!("MSSQL result fetch error: {}", e))));
                    return;
                }
            }
            let _ = init_tx.send(Ok(columns));

            while let Some(cmd) = cmd_rx.recv().await {
                let mut out: Vec<RowData> = Vec::new();
                let mut error: Option<DbError> = None;
                if let Some(row) = pending.take() {
                    out.push(convert_mssql_row(row));
                }

                // 다음 행(또는 종료)을 읽는 도우미: 두 번째 결과 집합이 시작되면 종료로 본다
                while error.is_none() && !finished && out.len() < cmd.n {
                    match stream.try_next().await {
                        Ok(Some(QueryItem::Row(row))) => out.push(convert_mssql_row(row)),
                        Ok(Some(QueryItem::Metadata(_))) | Ok(None) => finished = true,
                        Err(e) => error = Some(DbError::QueryError(format!("MSSQL result fetch error: {}", e))),
                    }
                }

                // 한 행 미리 읽어 "더 있는지"를 정확히 알려 준다
                if error.is_none() && !finished && out.len() >= cmd.n {
                    match stream.try_next().await {
                        Ok(Some(QueryItem::Row(row))) => pending = Some(row),
                        Ok(Some(QueryItem::Metadata(_))) | Ok(None) => finished = true,
                        Err(e) => error = Some(DbError::QueryError(format!("MSSQL result fetch error: {}", e))),
                    }
                }

                let done = finished && pending.is_none();
                let _ = cmd.reply.send(match error {
                    Some(e) => Err(e),
                    None => Ok((out, done)),
                });
            }
        });

        let columns = init_rx
            .await
            .map_err(|_| DbError::QueryError("cursor task ended".to_string()))??;
        Ok(Box::new(MssqlCursor { columns, tx: cmd_tx }))
    }

    async fn execute_statement(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        let mut client = self.client.lock().await;
        let res = client
            .execute(sql, &[])
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL execute statement error: {}", e)))?;

        let affected = res.rows_affected().into_iter().sum();
        Ok(affected)
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        self.execute_statement("BEGIN TRANSACTION;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        self.execute_statement("COMMIT TRANSACTION;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        self.execute_statement("ROLLBACK TRANSACTION;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        self.execute_statement("SELECT 1;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }
}

fn convert_mssql_row(row: Row) -> RowData {
    let mut values = Vec::new();
    for col_data in row.into_iter() {
        let val = match col_data {
            ColumnData::I32(Some(v)) => DataValue::Int(v as i64),
            ColumnData::I64(Some(v)) => DataValue::Int(v),
            ColumnData::F32(Some(v)) => DataValue::Float(v as f64),
            ColumnData::F64(Some(v)) => DataValue::Float(v),
            ColumnData::Bit(Some(v)) => DataValue::Bool(v),
            ColumnData::String(Some(v)) => {
                let s = v.as_ref().to_string();
                if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']')) {
                    if let Ok(j) = serde_json::from_str(&s) {
                        DataValue::Json(j)
                    } else {
                        DataValue::Text(s)
                    }
                } else {
                    DataValue::Text(s)
                }
            }
            ColumnData::Binary(Some(v)) => DataValue::Bytes(v.as_ref().to_vec()),
            ColumnData::Guid(Some(v)) => DataValue::Text(v.to_string()),
            _ => DataValue::Null,
        };
        values.push(val);
    }
    RowData { values }
}

pub struct MssqlSchemaProvider {
    client: Client<Compat<TcpStream>>,
}

#[async_trait]
impl SchemaProvider for MssqlSchemaProvider {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        let stream = self
            .client
            .query("SELECT name FROM sys.databases WHERE state_desc = 'ONLINE';", &[])
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let rows = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let mut dbs = Vec::new();
        for r in rows {
            if let Some(name) = r.get::<&str, _>(0) {
                dbs.push(name.to_string());
            }
        }
        Ok(dbs)
    }

    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        let stream = self
            .client
            .query("SELECT SCHEMA_NAME FROM INFORMATION_SCHEMA.SCHEMATA;", &[])
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let rows = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let mut schemas = Vec::new();
        for r in rows {
            if let Some(name) = r.get::<&str, _>(0) {
                schemas.push(name.to_string());
            }
        }
        Ok(schemas)
    }

    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let sql = format!(
            "SELECT TABLE_NAME, TABLE_TYPE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA = '{}';",
            schema.replace('\'', "''")
        );
        let stream = self
            .client
            .query(sql, &[])
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let rows = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let mut tables = Vec::new();
        for r in rows {
            if let (Some(name), Some(tbl_type)) = (r.get::<&str, _>(0), r.get::<&str, _>(1)) {
                tables.push(TableMeta {
                    schema: schema.to_string(),
                    name: name.to_string(),
                    is_view: tbl_type.contains("VIEW"),
                    comment: None,
                    columns: Vec::new(),
                });
            }
        }
        Ok(tables)
    }

    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let sql = format!(
            "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA = '{}' AND TABLE_NAME = '{}';",
            schema.replace('\'', "''"),
            table.replace('\'', "''")
        );
        let stream = self
            .client
            .query(sql, &[])
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let rows = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let mut cols = Vec::new();
        for r in rows {
            if let (Some(name), Some(dtype), Some(nullable)) =
                (r.get::<&str, _>(0), r.get::<&str, _>(1), r.get::<&str, _>(2))
            {
                cols.push(ColumnMeta {
                    name: name.to_string(),
                    data_type: ColumnType::Text,
                    raw_type_name: dtype.to_string(),
                    is_nullable: nullable.eq_ignore_ascii_case("YES"),
                    is_primary_key: false,
                    comment: None,
                });
            }
        }
        Ok(cols)
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        let sql = format!(
            "SELECT kcu.COLUMN_NAME FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE kcu ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY' AND tc.TABLE_SCHEMA = '{}' AND tc.TABLE_NAME = '{}';",
            schema.replace('\'', "''"),
            table.replace('\'', "''")
        );
        let stream = self
            .client
            .query(sql, &[])
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let rows = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?;

        let mut pks = Vec::new();
        for r in rows {
            if let Some(col) = r.get::<&str, _>(0) {
                pks.push(col.to_string());
            }
        }
        Ok(pks)
    }
}
