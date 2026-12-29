//! MySQL / MariaDB 드라이버 (mysql_async).
//!
//! - 쿼리는 텍스트 프로토콜로 실행하고, 컬럼 타입/문자셋을 보고 값을 변환한다.
//! - 커서: 전용 태스크가 연결과 결과 스트림을 소유하고 요청한 만큼만 읽는다 (서버가 결과를 스트리밍).
//! - MySQL 에서 "스키마"는 데이터베이스다. 캐시 대상 스키마 = 데이터베이스 이름.
//!
//! 접속 URL: `mysql://사용자:비밀번호@호스트:3306/데이터베이스` (TLS: `?require_ssl=true&verify_ca=false`)

use async_trait::async_trait;
use db_core::{
    BoundValue, CancelHandle, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError, QueryResult,
    RoutineMeta, RoutineParam, RowCursor, RowData, SchemaProvider, TableMeta,
};
use mysql_async::consts::ColumnType as MyType;
use mysql_async::prelude::*;
use mysql_async::{Column, Conn, Opts, Row, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub struct MysqlDriver;

/// 바인드 값 (문자열 계열은 바이트로 보내고 서버가 컬럼 타입으로 바꾼다)
fn mysql_param(v: &DataValue) -> Value {
    match v {
        DataValue::Null => Value::NULL,
        DataValue::Bool(b) => Value::Int(*b as i64),
        DataValue::Int(n) => Value::Int(*n),
        DataValue::UInt(n) => Value::UInt(*n),
        DataValue::Float(f) => Value::Double(*f),
        DataValue::Text(s) | DataValue::DateTime(s) => Value::Bytes(s.as_bytes().to_vec()),
        DataValue::Json(j) => Value::Bytes(j.to_string().into_bytes()),
        DataValue::Bytes(b) => Value::Bytes(b.clone()),
    }
}

fn qerr(e: mysql_async::Error) -> DbError {
    match &e {
        mysql_async::Error::Server(s) => DbError::QueryError(format!("{} (error {}, SQLSTATE {})", s.message, s.code, s.state)),
        other => DbError::QueryError(other.to_string()),
    }
}

fn serr(e: mysql_async::Error) -> DbError {
    DbError::SchemaError(match &e {
        mysql_async::Error::Server(s) => s.message.clone(),
        other => other.to_string(),
    })
}

/// URL 을 해석해 연결한다.
pub async fn connect_conn(url: &str) -> Result<Conn, DbError> {
    let opts = Opts::from_url(url.trim()).map_err(|e| DbError::ConnectionError(format!("Invalid MySQL URL: {e}")))?;
    if opts.user().is_none() {
        return Err(DbError::ConnectionError(
            "MySQL connection requires a user: mysql://user:password@host:3306/database".to_string(),
        ));
    }
    Conn::new(opts).await.map_err(|e| {
        DbError::ConnectionError(format!(
            "MySQL connection failed: {}",
            match &e {
                mysql_async::Error::Server(s) => s.message.clone(),
                other => other.to_string(),
            }
        ))
    })
}

#[async_trait]
impl DbDriver for MysqlDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Mysql
    }

    fn display_name(&self) -> &'static str {
        "MySQL / MariaDB"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let conn = connect_conn(connection_url).await?;
        let cancel = Arc::new(MysqlCancel { url: connection_url.to_string(), id: conn.id() });
        Ok(Box::new(MysqlConnection { conn: Arc::new(tokio::sync::Mutex::new(conn)), cancel }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        Ok(Box::new(MysqlSchemaProvider { conn: connect_conn(connection_url).await? }))
    }
}

// ----------------------------------------------------------------------------- 타입 변환

fn numeric_value(s: &str) -> DataValue {
    if let Ok(i) = s.parse::<i64>() {
        return DataValue::Int(i);
    }
    match s.parse::<f64>() {
        Ok(f) if s.len() <= 15 && f.is_finite() => DataValue::Float(f),
        _ => DataValue::Text(s.to_string()),
    }
}

/// 부호 없는 정수. i64 보다 크면 글자 그대로 (화면이 정수 컬럼의 값으로 다룬다)
fn unsigned_value(u: u64) -> DataValue {
    i64::try_from(u).map(DataValue::Int).unwrap_or_else(|_| DataValue::Text(u.to_string()))
}

fn column_type_of(col: &Column) -> ColumnType {
    match col.column_type() {
        MyType::MYSQL_TYPE_TINY if col.column_length() == 1 => ColumnType::Boolean,
        MyType::MYSQL_TYPE_TINY
        | MyType::MYSQL_TYPE_SHORT
        | MyType::MYSQL_TYPE_LONG
        | MyType::MYSQL_TYPE_LONGLONG
        | MyType::MYSQL_TYPE_INT24
        | MyType::MYSQL_TYPE_BIT
        | MyType::MYSQL_TYPE_YEAR => ColumnType::Integer,
        MyType::MYSQL_TYPE_FLOAT
        | MyType::MYSQL_TYPE_DOUBLE
        | MyType::MYSQL_TYPE_DECIMAL
        | MyType::MYSQL_TYPE_NEWDECIMAL => ColumnType::Float,
        MyType::MYSQL_TYPE_DATE | MyType::MYSQL_TYPE_NEWDATE => ColumnType::Date,
        MyType::MYSQL_TYPE_TIME | MyType::MYSQL_TYPE_TIME2 => ColumnType::Time,
        MyType::MYSQL_TYPE_DATETIME
        | MyType::MYSQL_TYPE_TIMESTAMP
        | MyType::MYSQL_TYPE_DATETIME2
        | MyType::MYSQL_TYPE_TIMESTAMP2 => ColumnType::DateTime,
        MyType::MYSQL_TYPE_JSON => ColumnType::Json,
        MyType::MYSQL_TYPE_TINY_BLOB
        | MyType::MYSQL_TYPE_MEDIUM_BLOB
        | MyType::MYSQL_TYPE_LONG_BLOB
        | MyType::MYSQL_TYPE_BLOB
        | MyType::MYSQL_TYPE_VARCHAR
        | MyType::MYSQL_TYPE_VAR_STRING
        | MyType::MYSQL_TYPE_STRING
            if col.character_set() == 63 =>
        {
            ColumnType::Blob
        }
        MyType::MYSQL_TYPE_GEOMETRY => ColumnType::Blob,
        _ => ColumnType::Text,
    }
}

fn column_meta(col: &Column) -> ColumnMeta {
    use mysql_async::consts::ColumnFlags;
    ColumnMeta {
        name: col.name_str().to_string(),
        data_type: column_type_of(col),
        raw_type_name: format!("{:?}", col.column_type()).trim_start_matches("MYSQL_TYPE_").to_string(),
        is_nullable: !col.flags().contains(ColumnFlags::NOT_NULL_FLAG),
        is_primary_key: col.flags().contains(ColumnFlags::PRI_KEY_FLAG),
        comment: None,
    }
}

fn fmt_time(neg: bool, days: u32, h: u8, m: u8, s: u8, us: u32) -> String {
    let hours = days * 24 + h as u32;
    let base = format!("{}{:02}:{:02}:{:02}", if neg { "-" } else { "" }, hours, m, s);
    if us > 0 { format!("{base}.{us:06}") } else { base }
}

fn convert_value(v: &Value, col: &Column) -> DataValue {
    match v {
        Value::NULL => DataValue::Null,
        Value::Int(i) => DataValue::Int(*i),
        Value::UInt(u) => unsigned_value(*u),
        Value::Float(f) => DataValue::Float(*f as f64),
        Value::Double(d) => DataValue::Float(*d),
        Value::Date(y, mo, d, h, mi, s, us) => {
            let date_only = matches!(col.column_type(), MyType::MYSQL_TYPE_DATE | MyType::MYSQL_TYPE_NEWDATE);
            let mut out = format!("{y:04}-{mo:02}-{d:02}");
            if !date_only {
                out.push_str(&format!(" {h:02}:{mi:02}:{s:02}"));
                if *us > 0 {
                    out.push_str(&format!(".{us:06}"));
                }
            }
            DataValue::DateTime(out)
        }
        Value::Time(neg, days, h, m, s, us) => DataValue::DateTime(fmt_time(*neg, *days, *h, *m, *s, *us)),
        Value::Bytes(b) => convert_bytes(b, col),
    }
}

/// 텍스트 프로토콜의 값은 모두 바이트 문자열이므로 컬럼 타입을 보고 해석한다.
fn convert_bytes(b: &[u8], col: &Column) -> DataValue {
    let text = || String::from_utf8_lossy(b).to_string();
    match col.column_type() {
        MyType::MYSQL_TYPE_TINY
        | MyType::MYSQL_TYPE_SHORT
        | MyType::MYSQL_TYPE_LONG
        | MyType::MYSQL_TYPE_LONGLONG
        | MyType::MYSQL_TYPE_INT24
        | MyType::MYSQL_TYPE_YEAR => {
            let s = text();
            s.parse::<i64>().map(DataValue::Int).unwrap_or(DataValue::Text(s))
        }
        MyType::MYSQL_TYPE_FLOAT | MyType::MYSQL_TYPE_DOUBLE => {
            let s = text();
            s.parse::<f64>().ok().filter(|f| f.is_finite()).map(DataValue::Float).unwrap_or(DataValue::Text(s))
        }
        MyType::MYSQL_TYPE_DECIMAL | MyType::MYSQL_TYPE_NEWDECIMAL => numeric_value(&text()),
        MyType::MYSQL_TYPE_BIT if b.len() <= 8 => unsigned_value(b.iter().fold(0, |acc, x| (acc << 8) | *x as u64)),
        MyType::MYSQL_TYPE_JSON => {
            crate::util::json_value(text())
        }
        MyType::MYSQL_TYPE_DATE
        | MyType::MYSQL_TYPE_NEWDATE
        | MyType::MYSQL_TYPE_DATETIME
        | MyType::MYSQL_TYPE_TIMESTAMP
        | MyType::MYSQL_TYPE_DATETIME2
        | MyType::MYSQL_TYPE_TIMESTAMP2
        | MyType::MYSQL_TYPE_TIME
        | MyType::MYSQL_TYPE_TIME2 => DataValue::DateTime(text()),
        MyType::MYSQL_TYPE_GEOMETRY => DataValue::Bytes(b.to_vec()),
        MyType::MYSQL_TYPE_TINY_BLOB
        | MyType::MYSQL_TYPE_MEDIUM_BLOB
        | MyType::MYSQL_TYPE_LONG_BLOB
        | MyType::MYSQL_TYPE_BLOB
        | MyType::MYSQL_TYPE_VARCHAR
        | MyType::MYSQL_TYPE_VAR_STRING
        | MyType::MYSQL_TYPE_STRING
            if col.character_set() == 63 =>
        {
            DataValue::Bytes(b.to_vec()) // binary 문자셋: BLOB / VARBINARY / BINARY
        }
        _ => DataValue::Text(text()),
    }
}

fn convert_row(row: &Row, cols: &[Column]) -> RowData {
    RowData {
        values: (0..row.len())
            .map(|i| match (row.as_ref(i), cols.get(i)) {
                (Some(v), Some(c)) => convert_value(v, c),
                (Some(Value::NULL), None) | (None, _) => DataValue::Null,
                (Some(v), None) => DataValue::Text(format!("{v:?}")),
            })
            .collect(),
    }
}

// ----------------------------------------------------------------------------- 연결

pub struct MysqlConnection {
    conn: Arc<tokio::sync::Mutex<Conn>>,
    cancel: Arc<MysqlCancel>,
}

/// MySQL/MariaDB 취소 요청: 새 연결에서 `KILL QUERY <연결 ID>` 로 실행 중인 문장만 멈춘다 (연결은 유지)
struct MysqlCancel {
    url: String,
    id: u32,
}

#[async_trait]
impl CancelHandle for MysqlCancel {
    async fn cancel(&self) -> Result<(), DbError> {
        let mut killer = connect_conn(&self.url).await?;
        let res = killer.query_drop(format!("KILL QUERY {}", self.id)).await;
        let _ = killer.disconnect().await;
        res.map_err(|e| DbError::QueryError(format!("cancel request failed: {e}")))
    }
}

struct FetchCmd {
    n: usize,
    reply: tokio::sync::oneshot::Sender<Result<(Vec<RowData>, bool), DbError>>,
}

/// 전용 태스크가 연결(OwnedMutexGuard)과 결과 스트림을 소유한다. 커서가 drop 되면 태스크가 끝나 연결이 풀린다.
pub struct MysqlCursor {
    columns: Vec<ColumnMeta>,
    tx: tokio::sync::mpsc::UnboundedSender<FetchCmd>,
    /// 결과 집합이 없는 문장(DML 등)의 반영 행 수
    affected: Option<u64>,
}

#[async_trait]
impl RowCursor for MysqlCursor {
    fn columns(&self) -> &[ColumnMeta] {
        &self.columns
    }

    fn affected_rows(&self) -> Option<u64> {
        self.affected
    }

    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(FetchCmd { n: n.max(1), reply })
            .map_err(|_| DbError::QueryError("cursor is closed".to_string()))?;
        rx.await.map_err(|_| DbError::QueryError("cursor task ended".to_string()))?
    }
}

#[async_trait]
impl DbConnection for MysqlConnection {
    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
        Some(self.cancel.clone())
    }

    async fn execute_query(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        let start = Instant::now();
        let mut conn = self.conn.lock().await;
        let mut result = conn.query_iter(sql).await.map_err(qerr)?;
        let cols: Vec<Column> = result.columns_ref().to_vec();
        let raw: Vec<Row> = result.collect().await.map_err(qerr)?;
        let affected = result.affected_rows();
        result.drop_result().await.map_err(qerr)?;

        let rows: Vec<RowData> = raw.iter().map(|r| convert_row(r, &cols)).collect();
        let total_rows = rows.len();
        Ok(QueryResult {
            columns: cols.iter().map(column_meta).collect(),
            rows,
            total_rows,
            affected_rows: if cols.is_empty() { affected } else { 0 },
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
        let conn = Arc::clone(&self.conn);
        let sql = sql.to_string();
        let (init_tx, init_rx) = tokio::sync::oneshot::channel::<Result<(Vec<ColumnMeta>, Option<u64>), DbError>>();
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<FetchCmd>();

        tokio::spawn(async move {
            let mut guard = conn.lock_owned().await;
            let mut result = match guard.query_iter(sql.as_str()).await {
                Ok(r) => r,
                Err(e) => {
                    let _ = init_tx.send(Err(qerr(e)));
                    return;
                }
            };
            let cols: Vec<Column> = result.columns_ref().to_vec();
            // 결과 집합이 없는 문장(DML 등)은 이미 실행이 끝났다: 반영 행 수를 함께 알린다
            let affected = cols.is_empty().then(|| result.affected_rows());
            let _ = init_tx.send(Ok((cols.iter().map(column_meta).collect(), affected)));

            // 한 행 미리 읽어 "더 있는지"를 정확히 알려 준다
            let mut pending: Option<RowData> = None;
            let mut finished = cols.is_empty();

            while let Some(cmd) = cmd_rx.recv().await {
                let mut out: Vec<RowData> = Vec::new();
                let mut error: Option<DbError> = None;
                if let Some(p) = pending.take() {
                    out.push(p);
                }
                while error.is_none() && !finished && out.len() < cmd.n {
                    match result.next().await {
                        Ok(Some(row)) => out.push(convert_row(&row, &cols)),
                        Ok(None) => finished = true,
                        Err(e) => error = Some(qerr(e)),
                    }
                }
                if error.is_none() && !finished && out.len() >= cmd.n {
                    match result.next().await {
                        Ok(Some(row)) => pending = Some(convert_row(&row, &cols)),
                        Ok(None) => finished = true,
                        Err(e) => error = Some(qerr(e)),
                    }
                }
                let done = finished && pending.is_none();
                let _ = cmd.reply.send(match error {
                    Some(e) => Err(e),
                    None => Ok((out, done)),
                });
            }
        });

        let (columns, affected) = init_rx
            .await
            .map_err(|_| DbError::QueryError("cursor task ended".to_string()))??;
        Ok(Box::new(MysqlCursor { columns, tx: cmd_tx, affected }))
    }

    async fn execute_statement(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        let mut conn = self.conn.lock().await;
        if !params.is_empty() {
            // 바인드 변수 (?): 서버 쪽 준비 문장으로 실행한다 (같은 문장은 연결의 문장 캐시를 재사용)
            let values: Vec<mysql_async::Value> = params.iter().map(|p| mysql_param(&p.value)).collect();
            let result = conn.exec_iter(sql, mysql_async::Params::Positional(values)).await.map_err(qerr)?;
            let affected = result.affected_rows();
            result.drop_result().await.map_err(qerr)?;
            return Ok(affected);
        }
        let result = conn.query_iter(sql).await.map_err(qerr)?;
        let affected = result.affected_rows();
        result.drop_result().await.map_err(qerr)?;
        Ok(affected)
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        self.conn.lock().await.query_drop("START TRANSACTION").await.map_err(|e| DbError::TransactionError(e.to_string()))
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        self.conn.lock().await.query_drop("COMMIT").await.map_err(|e| DbError::TransactionError(e.to_string()))
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        self.conn.lock().await.query_drop("ROLLBACK").await.map_err(|e| DbError::TransactionError(e.to_string()))
    }

    /// 서버가 응답마다 알려 주는 상태를 읽는다. 오류 응답에는 상태가 없으므로 그 뒤에는 ping 으로 묻는다
    async fn transaction_open(&mut self, ask: bool) -> Option<bool> {
        let mut conn = self.conn.lock().await;
        if ask || conn.last_ok_packet().is_none() {
            conn.ping().await.ok()?;
        }
        conn.last_ok_packet().map(|ok| ok.status_flags().contains(mysql_async::consts::StatusFlags::SERVER_STATUS_IN_TRANS))
    }

    async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError> {
        let sql = if on { "SET autocommit = 1" } else { "SET autocommit = 0" };
        self.conn.lock().await.query_drop(sql).await.map_err(|e| DbError::TransactionError(e.to_string()))
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        self.conn.lock().await.ping().await.map_err(qerr)
    }
}

// ----------------------------------------------------------------------------- 스키마

/// 루틴 정의(`CREATE DEFINER=... PROCEDURE \`p\`(...)`)를 다시 실행할 수 있는 스크립트로 만든다.
/// 이름 앞에 스키마를 붙여 현재 데이터베이스와 상관없이 같은 곳에 만들어지게 한다.
fn mysql_routine_script(kind: &str, schema: &str, name: &str, create: &str) -> String {
    let q = |s: &str| format!("`{}`", s.replace('`', "``"));
    let qualified = format!("{}.{}", q(schema), q(name));
    let bare = format!("{kind} {}", q(name));
    let create = match create.find(&bare) {
        Some(at) => format!("{}{kind} {qualified}{}", &create[..at], &create[at + bare.len()..]),
        None => create.to_string(),
    };
    format!("DROP {kind} IF EXISTS {qualified};\nDELIMITER $$\n{}$$\nDELIMITER ;\n", create.trim_end())
}

pub struct MysqlSchemaProvider {
    conn: Conn,
}

fn my_column_type(column_type: &str) -> ColumnType {
    let t = column_type.to_lowercase();
    if t == "tinyint(1)" {
        ColumnType::Boolean
    } else if t.starts_with("datetime") || t.starts_with("timestamp") {
        ColumnType::DateTime
    } else if t.starts_with("date") {
        ColumnType::Date
    } else if t.starts_with("time") {
        ColumnType::Time
    } else if t.contains("int") || t.starts_with("year") || t.starts_with("bit") {
        ColumnType::Integer
    } else if t.starts_with("decimal") || t.starts_with("numeric") || t.starts_with("float") || t.starts_with("double") {
        ColumnType::Float
    } else if t.starts_with("json") {
        ColumnType::Json
    } else if t.contains("blob") || t.contains("binary") {
        ColumnType::Blob
    } else {
        ColumnType::Text
    }
}

const COLUMNS_SQL: &str = "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, NULLIF(COLUMN_COMMENT, '') \
    FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ?";

type ColumnRow = (String, String, String, String, String, Option<String>);

fn column_from(row: ColumnRow) -> (String, ColumnMeta) {
    let (table, name, column_type, nullable, key, comment) = row;
    (
        table,
        ColumnMeta {
            name,
            data_type: my_column_type(&column_type),
            raw_type_name: column_type,
            is_nullable: nullable == "YES",
            is_primary_key: key == "PRI",
            comment,
        },
    )
}

#[async_trait]
impl SchemaProvider for MysqlSchemaProvider {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        let db: Option<Option<String>> = self.conn.query_first("SELECT DATABASE()").await.map_err(serr)?;
        Ok(vec![db.flatten().unwrap_or_default()])
    }

    async fn get_view_source(&mut self, schema: &str, name: &str) -> Result<String, DbError> {
        let def: Option<Option<String>> = self
            .conn
            .exec_first(
                "SELECT VIEW_DEFINITION FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                (schema, name),
            )
            .await
            .map_err(serr)?;
        match def.flatten().filter(|s| !s.trim().is_empty()) {
            Some(d) => Ok(format!("CREATE OR REPLACE VIEW `{schema}`.`{name}` AS\n{}", d.trim_end())),
            None => Err(DbError::SchemaError(format!("view {schema}.{name} not found or no privilege"))),
        }
    }

    async fn current_schema(&mut self) -> Result<Option<String>, DbError> {
        let db: Option<Option<String>> = self.conn.query_first("SELECT DATABASE()").await.map_err(serr)?;
        Ok(db.flatten())
    }

    /// MySQL 의 스키마 = 데이터베이스. 시스템 데이터베이스는 제외하고 현재 데이터베이스를 먼저 보여 준다.
    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        self.conn
            .query(
                "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA \
                  WHERE SCHEMA_NAME NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') \
                  ORDER BY (SCHEMA_NAME = DATABASE()) DESC, SCHEMA_NAME",
            )
            .await
            .map_err(serr)
    }

    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let rows: Vec<(String, String, Option<String>)> = self
            .conn
            .exec(
                "SELECT TABLE_NAME, TABLE_TYPE, NULLIF(TABLE_COMMENT, '') FROM information_schema.TABLES \
                  WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
                (schema,),
            )
            .await
            .map_err(serr)?;
        Ok(rows
            .into_iter()
            .map(|(name, kind, comment)| TableMeta {
                schema: schema.to_string(),
                name,
                is_view: kind.contains("VIEW"),
                comment,
                columns: Vec::new(),
            })
            .collect())
    }

    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let sql = format!("{COLUMNS_SQL} AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION");
        let rows: Vec<ColumnRow> = self.conn.exec(sql, (schema, table)).await.map_err(serr)?;
        Ok(rows.into_iter().map(|r| column_from(r).1).collect())
    }

    /// 테이블/뷰 + 컬럼 + 키를 쿼리 2번으로 가져온다
    async fn get_schema_objects(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let mut tables = self.get_tables(schema).await?;
        let sql = format!("{COLUMNS_SQL} ORDER BY TABLE_NAME, ORDINAL_POSITION");
        let rows: Vec<ColumnRow> = self.conn.exec(sql, (schema,)).await.map_err(serr)?;
        let mut by_table: HashMap<String, Vec<ColumnMeta>> = HashMap::new();
        for r in rows {
            let (t, c) = column_from(r);
            by_table.entry(t).or_default().push(c);
        }
        for t in &mut tables {
            t.columns = by_table.remove(&t.name).unwrap_or_default();
        }
        Ok(tables)
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        Ok(self.get_columns(schema, table).await?.into_iter().filter(|c| c.is_primary_key).map(|c| c.name).collect())
    }

    /// 프로시저/함수와 파라미터 (MySQL 파라미터에는 기본값이 없다).
    /// 변경 감지 값은 LAST_ALTERED(초 단위) + 정의 해시: 같은 초에 DROP/CREATE 해도 알아챈다.
    async fn get_routines(&mut self, schema: &str) -> Result<Vec<RoutineMeta>, DbError> {
        let rows: Vec<(String, String, Option<String>)> = self
            .conn
            .exec(
                "SELECT ROUTINE_NAME, ROUTINE_TYPE, \
                        CONCAT(DATE_FORMAT(LAST_ALTERED, '%Y-%m-%dT%H:%i:%s'), ' ', SHA2(COALESCE(ROUTINE_DEFINITION, ''), 256)) \
                   FROM information_schema.ROUTINES \
                  WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE IN ('PROCEDURE', 'FUNCTION') ORDER BY ROUTINE_NAME",
                (schema,),
            )
            .await
            .map_err(serr)?;
        let mut routines: Vec<RoutineMeta> = rows
            .into_iter()
            .map(|(name, kind, last_ddl)| RoutineMeta {
                schema: schema.to_string(),
                name,
                is_function: kind == "FUNCTION",
                valid: true,
                params: Some(Vec::new()),
                last_ddl,
            })
            .collect();
        // ORDINAL_POSITION 0 = 함수의 반환값
        let params: Vec<(String, u64, Option<String>, Option<String>, Option<String>)> = self
            .conn
            .exec(
                "SELECT SPECIFIC_NAME, ORDINAL_POSITION, PARAMETER_MODE, PARAMETER_NAME, DTD_IDENTIFIER \
                   FROM information_schema.PARAMETERS \
                  WHERE SPECIFIC_SCHEMA = ? ORDER BY SPECIFIC_NAME, ORDINAL_POSITION",
                (schema,),
            )
            .await
            .map_err(serr)?;
        for (routine, pos, mode, name, data_type) in params {
            let Some(meta) = routines.iter_mut().find(|m| m.name == routine) else { continue };
            meta.params.get_or_insert_with(Vec::new).push(RoutineParam {
                name: if pos == 0 { String::new() } else { name.unwrap_or_default() },
                data_type: data_type.unwrap_or_default(),
                mode: if pos == 0 {
                    "RETURN".into()
                } else {
                    match mode.as_deref() {
                        Some("OUT") => "OUT".into(),
                        Some("INOUT") => "IN/OUT".into(),
                        _ => "IN".into(),
                    }
                },
                has_default: false,
            });
        }
        Ok(routines)
    }

    /// `SHOW CREATE PROCEDURE|FUNCTION` 으로 다시 만들 수 있는 스크립트를 돌려준다.
    /// MySQL 은 CREATE OR REPLACE 가 없어 `DROP ... IF EXISTS` 뒤에 만들고, 본문의 `;` 때문에 DELIMITER 로 감싼다.
    async fn get_routine_source(&mut self, schema: &str, name: &str, is_function: bool) -> Result<String, DbError> {
        let kind = if is_function { "FUNCTION" } else { "PROCEDURE" };
        let q = |s: &str| format!("`{}`", s.replace('`', "``"));
        let qualified = format!("{}.{}", q(schema), q(name));
        let row: Option<Row> = self
            .conn
            .query_first(format!("SHOW CREATE {kind} {qualified}"))
            .await
            .map_err(serr)?;
        let col = if is_function { "Create Function" } else { "Create Procedure" };
        let create: Option<String> = row.and_then(|r| r.get_opt::<Option<String>, _>(col).and_then(|v| v.ok()).flatten());
        let Some(create) = create.filter(|c| !c.trim().is_empty()) else {
            return Err(DbError::SchemaError(format!(
                "source of {kind} {schema}.{name} is not available (missing or no privilege)"
            )));
        };
        Ok(mysql_routine_script(kind, schema, name, &create))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_script_is_qualified_and_delimited() {
        let s = mysql_routine_script("PROCEDURE", "shop", "p`x", "CREATE DEFINER=`root`@`%` PROCEDURE `p``x`(IN a INT)\nBEGIN\n  SELECT a;\nEND");
        assert_eq!(
            s,
            "DROP PROCEDURE IF EXISTS `shop`.`p``x`;\nDELIMITER $$\nCREATE DEFINER=`root`@`%` PROCEDURE `shop`.`p``x`(IN a INT)\nBEGIN\n  SELECT a;\nEND$$\nDELIMITER ;\n"
        );
    }

    #[test]
    fn long_numbers_keep_every_digit() {
        for v in [(1i64 << 53) + 1, -(1i64 << 53) - 1, i64::MIN, i64::MAX] {
            assert_eq!(numeric_value(&v.to_string()), DataValue::Int(v));
        }
        for v in ["18446744073709551615", "1234567890123456789012345678.0123456789", "9007199254740993.0"] {
            assert_eq!(numeric_value(v), DataValue::Text(v.into()));
        }
        assert_eq!(numeric_value("1.5"), DataValue::Float(1.5));
    }

    #[test]
    fn bit_values_are_unsigned_integers() {
        let col = Column::new(MyType::MYSQL_TYPE_BIT);
        assert_eq!(column_type_of(&col), ColumnType::Integer);
        let bit = |b: &[u8]| convert_bytes(b, &col);
        assert_eq!(bit(&[0xff; 8]), DataValue::Text("18446744073709551615".into()));
        assert_eq!(bit(&[0x80, 0, 0, 0, 0, 0, 0, 0]), DataValue::Text("9223372036854775808".into()));
        assert_eq!(bit(&[0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]), DataValue::Int(i64::MAX));
        assert_eq!(bit(&[5]), DataValue::Int(5));
    }

    #[test]
    fn maps_information_schema_types() {
        assert_eq!(my_column_type("tinyint(1)"), ColumnType::Boolean);
        assert_eq!(my_column_type("bigint unsigned"), ColumnType::Integer);
        assert_eq!(my_column_type("decimal(10,2)"), ColumnType::Float);
        assert_eq!(my_column_type("datetime(6)"), ColumnType::DateTime);
        assert_eq!(my_column_type("date"), ColumnType::Date);
        assert_eq!(my_column_type("json"), ColumnType::Json);
        assert_eq!(my_column_type("varbinary(16)"), ColumnType::Blob);
        assert_eq!(my_column_type("varchar(100)"), ColumnType::Text);
    }

    #[test]
    fn formats_time_values() {
        assert_eq!(fmt_time(false, 0, 1, 2, 3, 0), "01:02:03");
        assert_eq!(fmt_time(true, 1, 2, 3, 4, 500000), "-26:03:04.500000");
    }

    #[test]
    fn parses_url_with_encoded_password() {
        let opts = Opts::from_url("mysql://root:p%40ss%21@localhost:3306/app").unwrap();
        assert_eq!(opts.user(), Some("root"));
        assert_eq!(opts.pass(), Some("p@ss!"));
        assert_eq!(opts.db_name(), Some("app"));
    }
}
