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

/// 파싱된 접속 정보 (테스트하기 쉽도록 tiberius Config 와 분리)
#[derive(Debug, PartialEq, Eq)]
pub struct MssqlTarget {
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub database: Option<String>,
    /// encrypt 파라미터: Some(true)=필수, Some(false)=로그인만 암호화, None=기본(필수)
    pub encrypt: Option<bool>,
    /// encrypt=disable 이면 암호화를 아예 쓰지 않음
    pub no_encryption: bool,
    pub trust_cert: bool,
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `mssql://사용자:비밀번호@호스트:포트/데이터베이스?encrypt=true&trustServerCertificate=true`
pub fn parse_mssql_url(url: &str) -> Result<MssqlTarget, DbError> {
    let clean = url.trim();
    let rest = clean
        .strip_prefix("mssql://")
        .or_else(|| clean.strip_prefix("sqlserver://"))
        .ok_or_else(|| DbError::ConnectionError("MSSQL URL must start with mssql://".to_string()))?;

    let (main, query) = match rest.split_once('?') {
        Some((m, q)) => (m, q),
        None => (rest, ""),
    };
    let (auth, host_part) = match main.rfind('@') {
        Some(i) => (Some(&main[..i]), &main[i + 1..]),
        None => (None, main),
    };
    let (user, password) = match auth {
        Some(a) => match a.find(':') {
            Some(i) => (percent_decode(&a[..i]), percent_decode(&a[i + 1..])),
            None => (percent_decode(a), String::new()),
        },
        None => (String::new(), String::new()),
    };
    if user.is_empty() {
        return Err(DbError::ConnectionError(
            "MSSQL connection requires a user: mssql://user:password@host:1433/database".to_string(),
        ));
    }

    let (hostport, database) = match host_part.split_once('/') {
        Some((h, d)) => (h, Some(percent_decode(d.trim_matches('/'))).filter(|d| !d.is_empty())),
        None => (host_part, None),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(1433)),
        None => (hostport.to_string(), 1433),
    };
    if host.is_empty() {
        return Err(DbError::ConnectionError("MSSQL URL is missing the host".to_string()));
    }

    let mut target = MssqlTarget { user, password, host, port, database, encrypt: None, no_encryption: false, trust_cert: true };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (k.to_ascii_lowercase(), v.to_ascii_lowercase());
        match k.as_str() {
            "encrypt" => match v.as_str() {
                "true" | "yes" | "required" => target.encrypt = Some(true),
                "false" | "no" | "off" => target.encrypt = Some(false),
                "disable" | "disabled" | "notsupported" => target.no_encryption = true,
                _ => {}
            },
            "trustservercertificate" => target.trust_cert = !matches!(v.as_str(), "false" | "no" | "0"),
            _ => {}
        }
    }
    Ok(target)
}

/// MSSQL 연결 설정 (URL 또는 ADO.NET 연결 문자열: Server=...;Database=...;User Id=...;Password=...)
fn parse_mssql_config(url: &str) -> Result<Config, DbError> {
    let clean = url.trim();

    if clean.contains(';') && clean.contains('=') {
        return Config::from_ado_string(clean)
            .map_err(|e| DbError::ConnectionError(format!("Invalid ADO connection string: {}", e)));
    }

    let t = parse_mssql_url(clean)?;
    let mut config = Config::new();
    config.host(&t.host);
    config.port(t.port);
    config.authentication(AuthMethod::sql_server(&t.user, &t.password));
    if let Some(db) = &t.database {
        config.database(db);
    }
    if t.no_encryption {
        config.encryption(tiberius::EncryptionLevel::NotSupported);
    } else if t.encrypt == Some(false) {
        config.encryption(tiberius::EncryptionLevel::Off);
    }
    if t.trust_cert {
        config.trust_cert(); // 자체 서명 인증서를 쓰는 개발/사내 서버가 많아 기본값은 신뢰
    }
    Ok(config)
}

/// 커서가 연결을 독점(OwnedMutexGuard)할 수 있도록 Arc<Mutex> 로 보관한다.
pub struct MssqlConnection {
    client: Arc<tokio::sync::Mutex<Client<Compat<TcpStream>>>>,
}

fn mssql_column_meta(col: &tiberius::Column) -> ColumnMeta {
    let raw = format!("{:?}", col.column_type());
    ColumnMeta {
        name: col.name().to_string(),
        data_type: mssql_type_of(&raw),
        raw_type_name: raw.to_uppercase(),
        is_nullable: true,
        is_primary_key: false,
        comment: None,
    }
}

/// tiberius 의 ColumnType 이름 → 공통 컬럼 타입
fn mssql_type_of(raw: &str) -> ColumnType {
    let t = raw.to_lowercase();
    if t == "bit" || t == "bitn" {
        ColumnType::Boolean
    } else if t.starts_with("int") || t == "bigint" || t == "bigintn" {
        ColumnType::Integer
    } else if t.starts_with("float") || t.starts_with("decimal") || t.starts_with("numeric") || t.starts_with("money") || t.starts_with("smallmoney") {
        ColumnType::Float
    } else if t == "daten" {
        ColumnType::Date
    } else if t == "timen" {
        ColumnType::Time
    } else if t.starts_with("datetime") || t == "smalldatetime" {
        ColumnType::DateTime
    } else if t == "guid" {
        ColumnType::Uuid
    } else if t.contains("binary") || t == "image" || t.contains("varbin") {
        ColumnType::Blob
    } else if t == "xml" {
        ColumnType::Text
    } else {
        ColumnType::Text
    }
}

/// 결과 집합이 없는 문장(INSERT/UPDATE/DELETE/MERGE/DDL, OUTPUT 절 없는 것)
fn is_non_query(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    let first = lower.split_whitespace().next().unwrap_or("");
    let writes = matches!(first, "insert" | "update" | "delete" | "merge" | "create" | "alter" | "drop" | "truncate" | "grant" | "revoke");
    writes && !lower.contains(" output ") && !lower.contains("\noutput ")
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

        // 결과 집합이 없는 DML/DDL 은 execute 로 실행해야 영향 행 수를 알 수 있다
        if is_non_query(sql) {
            let res = client
                .execute(sql, &[])
                .await
                .map_err(|e| DbError::QueryError(format!("MSSQL execute error: {}", e)))?;
            return Ok(QueryResult {
                columns: vec![],
                rows: vec![],
                total_rows: 0,
                affected_rows: res.rows_affected().iter().sum(),
                execution_time_ms: start.elapsed().as_millis() as u64,
                ..Default::default()
            });
        }

        let mut stream = client
            .query(sql, &[])
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL query error: {}", e)))?;

        // 첫 결과 집합만 사용하고, 나머지는 연결이 깨끗하도록 끝까지 읽어서 버린다. 빈 결과도 컬럼 정보를 유지한다.
        let mut columns: Vec<ColumnMeta> = Vec::new();
        let mut rows: Vec<RowData> = Vec::new();
        let mut result_sets = 0;
        while let Some(item) = stream
            .try_next()
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL result fetch error: {}", e)))?
        {
            match item {
                QueryItem::Metadata(meta) => {
                    result_sets += 1;
                    if result_sets == 1 {
                        columns = meta.columns().iter().map(mssql_column_meta).collect();
                    }
                }
                QueryItem::Row(row) => {
                    if result_sets <= 1 {
                        rows.push(convert_mssql_row(row));
                    }
                }
            }
        }

        let total_rows = rows.len();
        Ok(QueryResult {
            columns,
            rows,
            total_rows,
            affected_rows: 0,
            execution_time_ms: start.elapsed().as_millis() as u64,
            ..Default::default()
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
        // 수동 커밋 모드에서는 열린 트랜잭션이 없을 수 있다
        self.execute_statement("IF @@TRANCOUNT > 0 COMMIT TRANSACTION;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        self.execute_statement("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError> {
        // IMPLICIT_TRANSACTIONS ON: 첫 문장에서 트랜잭션이 자동으로 열리고 COMMIT/ROLLBACK 전까지 유지된다
        let sql = if on { "SET IMPLICIT_TRANSACTIONS OFF;" } else { "SET IMPLICIT_TRANSACTIONS ON;" };
        self.execute_statement(sql, &[], CancellationToken::new())
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?;
        Ok(())
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        self.execute_statement("SELECT 1;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }
}

fn text_or_json(s: String) -> DataValue {
    if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']')) {
        if let Ok(j) = serde_json::from_str(&s) {
            return DataValue::Json(j);
        }
    }
    DataValue::Text(s)
}

/// DECIMAL/NUMERIC → 정밀도를 잃지 않는 값 (i64 범위 정수 → Int, 짧은 소수 → Float, 그 외 문자열)
fn numeric_value(value: i128, scale: u8) -> DataValue {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let text = if scale == 0 {
        digits
    } else {
        let scale = scale as usize;
        let padded = format!("{:0>width$}", digits, width = scale + 1);
        let (int_part, frac) = padded.split_at(padded.len() - scale);
        format!("{int_part}.{frac}")
    };
    let text = if negative { format!("-{text}") } else { text };
    if let Ok(i) = text.parse::<i64>() {
        return DataValue::Int(i);
    }
    match text.parse::<f64>() {
        Ok(f) if text.len() <= 15 => DataValue::Float(f),
        _ => DataValue::Text(text),
    }
}

fn naive_datetime(data: &ColumnData<'static>) -> DataValue {
    use tiberius::FromSql;
    match chrono::NaiveDateTime::from_sql(data) {
        Ok(Some(dt)) => DataValue::DateTime(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()),
        _ => DataValue::Null,
    }
}

fn convert_cell(data: &ColumnData<'_>) -> DataValue {
    use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
    use tiberius::FromSql;

    match data {
        ColumnData::U8(Some(v)) => DataValue::Int(*v as i64),
        ColumnData::I16(Some(v)) => DataValue::Int(*v as i64),
        ColumnData::I32(Some(v)) => DataValue::Int(*v as i64),
        ColumnData::I64(Some(v)) => DataValue::Int(*v),
        ColumnData::F32(Some(v)) => DataValue::Float(*v as f64),
        ColumnData::F64(Some(v)) => DataValue::Float(*v),
        ColumnData::Bit(Some(v)) => DataValue::Bool(*v),
        ColumnData::String(Some(v)) => text_or_json(v.as_ref().to_string()),
        ColumnData::Binary(Some(v)) => DataValue::Bytes(v.as_ref().to_vec()),
        ColumnData::Guid(Some(v)) => DataValue::Text(v.to_string().to_uppercase()),
        ColumnData::Numeric(Some(n)) => numeric_value(n.value(), n.scale()),
        ColumnData::Xml(Some(x)) => DataValue::Text(x.as_ref().to_string()),
        // tiberius 의 FromSql 은 'static 데이터를 요구하므로 (Copy 인) 값을 새 ColumnData 로 다시 감싸서 넘긴다
        ColumnData::DateTime(Some(v)) => naive_datetime(&ColumnData::DateTime(Some(*v))),
        ColumnData::SmallDateTime(Some(v)) => naive_datetime(&ColumnData::SmallDateTime(Some(*v))),
        ColumnData::DateTime2(Some(v)) => naive_datetime(&ColumnData::DateTime2(Some(*v))),
        ColumnData::Date(Some(d)) => match NaiveDate::from_sql(&ColumnData::Date(Some(*d))) {
            Ok(Some(d)) => DataValue::DateTime(d.format("%Y-%m-%d").to_string()),
            _ => DataValue::Null,
        },
        ColumnData::Time(Some(t)) => match NaiveTime::from_sql(&ColumnData::Time(Some(*t))) {
            Ok(Some(t)) => DataValue::DateTime(t.format("%H:%M:%S%.f").to_string()),
            _ => DataValue::Null,
        },
        // datetimeoffset 은 UTC 시각 + 오프셋(분)으로 전달되므로 현지 시각으로 바꿔서 보여 준다
        ColumnData::DateTimeOffset(Some(dto)) => {
            let (offset, dt2) = (dto.offset(), dto.datetime2());
            match NaiveDateTime::from_sql(&ColumnData::DateTime2(Some(dt2))) {
                Ok(Some(utc)) => {
                    let local = utc + chrono::Duration::minutes(offset as i64);
                    let sign = if offset < 0 { '-' } else { '+' };
                    let abs = offset.unsigned_abs();
                    DataValue::DateTime(format!(
                        "{} {}{:02}:{:02}",
                        local.format("%Y-%m-%d %H:%M:%S%.f"),
                        sign,
                        abs / 60,
                        abs % 60
                    ))
                }
                _ => DataValue::Null,
            }
        }
        // 나머지(NULL 값 포함)
        _ => DataValue::Null,
    }
}

fn convert_mssql_row(row: Row) -> RowData {
    RowData { values: row.into_iter().map(|c| convert_cell(&c)).collect() }
}

pub struct MssqlSchemaProvider {
    client: Client<Compat<TcpStream>>,
}

fn serr<E: std::fmt::Display>(e: E) -> DbError {
    DbError::SchemaError(e.to_string())
}

/// sys.types 이름 + 길이/정밀도 → 표시용 타입명
fn describe_mssql_type(name: &str, max_length: i32, precision: i32, scale: i32) -> String {
    match name {
        "varchar" | "char" | "varbinary" | "binary" => {
            if max_length < 0 { format!("{name}(max)") } else { format!("{name}({max_length})") }
        }
        // 유니코드 타입은 max_length 가 바이트 수
        "nvarchar" | "nchar" => {
            if max_length < 0 { format!("{name}(max)") } else { format!("{name}({})", max_length / 2) }
        }
        "decimal" | "numeric" => format!("{name}({precision},{scale})"),
        "datetime2" | "datetimeoffset" | "time" if scale != 7 => format!("{name}({scale})"),
        other => other.to_string(),
    }
}

fn column_type_from_sys(name: &str) -> ColumnType {
    match name {
        "bit" => ColumnType::Boolean,
        "tinyint" | "smallint" | "int" | "bigint" => ColumnType::Integer,
        "decimal" | "numeric" | "float" | "real" | "money" | "smallmoney" => ColumnType::Float,
        "date" => ColumnType::Date,
        "time" => ColumnType::Time,
        "datetime" | "datetime2" | "smalldatetime" | "datetimeoffset" => ColumnType::DateTime,
        "uniqueidentifier" => ColumnType::Uuid,
        "binary" | "varbinary" | "image" | "timestamp" | "rowversion" => ColumnType::Blob,
        _ => ColumnType::Text,
    }
}

const COLUMNS_SQL: &str = "SELECT o.name, c.name, ty.name, CAST(c.max_length AS INT), CAST(c.precision AS INT), CAST(c.scale AS INT), \
        CAST(c.is_nullable AS INT), CAST(CASE WHEN pk.column_id IS NULL THEN 0 ELSE 1 END AS INT), CAST(ep.value AS NVARCHAR(4000)) \
    FROM sys.columns c \
    JOIN sys.objects o ON o.object_id = c.object_id \
    JOIN sys.schemas s ON s.schema_id = o.schema_id \
    JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
    LEFT JOIN (SELECT ic.object_id, ic.column_id FROM sys.index_columns ic \
               JOIN sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
               WHERE i.is_primary_key = 1) pk ON pk.object_id = c.object_id AND pk.column_id = c.column_id \
    LEFT JOIN sys.extended_properties ep ON ep.class = 1 AND ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.name = 'MS_Description' \
    WHERE s.name = @P1 AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0";

fn column_from(row: &Row) -> Option<(String, ColumnMeta)> {
    let table = row.get::<&str, _>(0)?.to_string();
    let name = row.get::<&str, _>(1)?.to_string();
    let ty = row.get::<&str, _>(2)?;
    let (len, prec, scale) = (row.get::<i32, _>(3)?, row.get::<i32, _>(4)?, row.get::<i32, _>(5)?);
    Some((
        table,
        ColumnMeta {
            name,
            data_type: column_type_from_sys(ty),
            raw_type_name: describe_mssql_type(ty, len, prec, scale),
            is_nullable: row.get::<i32, _>(6)? != 0,
            is_primary_key: row.get::<i32, _>(7)? != 0,
            comment: row.get::<&str, _>(8).map(|s| s.to_string()),
        },
    ))
}

#[async_trait]
impl SchemaProvider for MssqlSchemaProvider {
    /// 연결된 데이터베이스 (MSSQL 은 연결 단위로 하나의 데이터베이스를 쓴다)
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        let rows = self
            .client
            .query("SELECT DB_NAME()", &[])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.iter().filter_map(|r| r.get::<&str, _>(0).map(|s| s.to_string())).collect())
    }

    /// 사용자 스키마 (시스템 스키마/내장 역할 스키마 제외, 오브젝트가 있는 것만, 기본 스키마 우선)
    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT s.name FROM sys.schemas s \
                  WHERE s.schema_id < 16384 AND s.name NOT IN ('sys', 'INFORMATION_SCHEMA', 'guest') \
                    AND EXISTS (SELECT 1 FROM sys.objects o WHERE o.schema_id = s.schema_id AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0) \
                  ORDER BY CASE WHEN s.name = SCHEMA_NAME() THEN 0 ELSE 1 END, s.name",
                &[],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.iter().filter_map(|r| r.get::<&str, _>(0).map(|s| s.to_string())).collect())
    }

    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT o.name, o.type, CAST(ep.value AS NVARCHAR(4000)) FROM sys.objects o \
                   JOIN sys.schemas s ON s.schema_id = o.schema_id \
                   LEFT JOIN sys.extended_properties ep ON ep.class = 1 AND ep.major_id = o.object_id AND ep.minor_id = 0 AND ep.name = 'MS_Description' \
                  WHERE s.name = @P1 AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0 ORDER BY o.name",
                &[&schema],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                Some(TableMeta {
                    schema: schema.to_string(),
                    name: r.get::<&str, _>(0)?.to_string(),
                    is_view: r.get::<&str, _>(1)?.trim() == "V",
                    comment: r.get::<&str, _>(2).map(|s| s.to_string()),
                    columns: Vec::new(),
                })
            })
            .collect())
    }

    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let sql = format!("{COLUMNS_SQL} AND o.name = @P2 ORDER BY c.column_id");
        let rows = self
            .client
            .query(sql, &[&schema, &table])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.iter().filter_map(column_from).map(|(_, c)| c).collect())
    }

    /// 테이블/뷰 + 컬럼 + 키를 쿼리 2번으로 가져온다
    async fn get_schema_objects(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let mut tables = self.get_tables(schema).await?;
        let sql = format!("{COLUMNS_SQL} ORDER BY o.name, c.column_id");
        let rows = self
            .client
            .query(sql, &[&schema])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        let mut by_table: std::collections::HashMap<String, Vec<ColumnMeta>> = std::collections::HashMap::new();
        for r in &rows {
            if let Some((t, c)) = column_from(r) {
                by_table.entry(t).or_default().push(c);
            }
        }
        for t in &mut tables {
            t.columns = by_table.remove(&t.name).unwrap_or_default();
        }
        Ok(tables)
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        Ok(self.get_columns(schema, table).await?.into_iter().filter(|c| c.is_primary_key).map(|c| c.name).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_with_options() {
        let t = parse_mssql_url("mssql://sa:P%40ss%21@db.example.com:14330/app?encrypt=false&trustServerCertificate=false").unwrap();
        assert_eq!((t.user.as_str(), t.password.as_str()), ("sa", "P@ss!"));
        assert_eq!((t.host.as_str(), t.port), ("db.example.com", 14330));
        assert_eq!(t.database.as_deref(), Some("app"));
        assert_eq!((t.encrypt, t.trust_cert, t.no_encryption), (Some(false), false, false));
    }

    #[test]
    fn defaults_and_errors() {
        let t = parse_mssql_url("mssql://sa:pw@localhost").unwrap();
        assert_eq!((t.port, t.database.clone(), t.trust_cert), (1433, None, true));
        assert!(parse_mssql_url("mssql://localhost:1433/db").is_err()); // 사용자 없음
        assert!(parse_mssql_url("postgres://x").is_err());
        assert!(parse_mssql_url("mssql://sa:pw@localhost/db?encrypt=disable").unwrap().no_encryption);
    }

    #[test]
    fn numeric_conversion_keeps_precision() {
        assert!(matches!(numeric_value(12345, 0), DataValue::Int(12345)));
        assert!(matches!(numeric_value(-5, 2), DataValue::Float(f) if (f + 0.05).abs() < 1e-12));
        assert!(matches!(numeric_value(1250, 2), DataValue::Float(f) if (f - 12.5).abs() < 1e-12));
        assert!(matches!(numeric_value(1200, 2), DataValue::Float(f) if (f - 12.0).abs() < 1e-12));
        assert!(matches!(numeric_value(123456789012345678901234567890i128, 3), DataValue::Text(_)));
    }

    #[test]
    fn detects_statements_without_result_set() {
        assert!(is_non_query("UPDATE t SET a = 1"));
        assert!(is_non_query("  delete from t where id = 1"));
        assert!(is_non_query("CREATE TABLE t (a int)"));
        assert!(!is_non_query("SELECT 1"));
        assert!(!is_non_query("INSERT INTO t OUTPUT inserted.id VALUES (1)"));
        assert!(!is_non_query("EXEC sp_who"));
    }

    #[test]
    fn describes_types() {
        assert_eq!(describe_mssql_type("nvarchar", 100, 0, 0), "nvarchar(50)");
        assert_eq!(describe_mssql_type("nvarchar", -1, 0, 0), "nvarchar(max)");
        assert_eq!(describe_mssql_type("varchar", 20, 0, 0), "varchar(20)");
        assert_eq!(describe_mssql_type("decimal", 9, 10, 2), "decimal(10,2)");
        assert_eq!(describe_mssql_type("datetime2", 8, 27, 7), "datetime2");
        assert_eq!(describe_mssql_type("datetime2", 8, 23, 3), "datetime2(3)");
        assert_eq!(describe_mssql_type("int", 4, 10, 0), "int");
    }
}
