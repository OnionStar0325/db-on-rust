//! MySQL / MariaDB 드라이버 (mysql_async).
//!
//! - 쿼리는 텍스트 프로토콜로 실행하고, 컬럼 타입/문자셋을 보고 값을 변환한다. FLOAT 컬럼이 있는 조회만 바이너리 프로토콜로 읽는다
//!   (`prepare_for_float`).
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
use mysql_async::{Column, Conn, Opts, OptsBuilder, Row, Value};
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

/// 바인드 값의 형식을 주석으로 앞에 붙인 문장. 값의 형식이 다르면 다른 문장으로 준비하게 한다.
/// MySQL 은 준비한 문장에 처음 받은 형식을 기억하고 뒤에 받은 값을 그 형식으로 바꾼다: 실수(1.5)를 받은 문장에 긴 십진수를 글자로 보내면
/// 배정밀도로 반올림해 DECIMAL 키가 이웃한 행을 찾거나, 반올림한 값을 오류 없이 저장한다
fn typed_statement(sql: &str, values: &[Value]) -> String {
    let types: String = values
        .iter()
        .map(|v| match v {
            Value::NULL => 'n',
            Value::Int(_) => 'i',
            Value::UInt(_) => 'u',
            Value::Float(_) | Value::Double(_) => 'd',
            Value::Bytes(_) => 't',
            Value::Date(..) | Value::Time(..) => 'c',
        })
        .collect();
    format!("/* {types} */ {sql}")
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
    // 준비한 문장은 `prepare` 가 모아서 닫는다: 드라이버가 하나씩 닫지 않게 그 개수보다 크게 둔다. URL 에 정한 값은 그대로 따른다
    let opts = if opts.stmt_cache_size() == mysql_async::DEFAULT_STMT_CACHE_SIZE { OptsBuilder::from_opts(opts).stmt_cache_size(Some(2 * MAX_PREPARED)).into() } else { opts };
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
        Ok(Box::new(MysqlConnection { conn: Arc::new(tokio::sync::Mutex::new(conn)), cancel, prepared: Arc::default(), manual: false, in_transaction: false }))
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

fn fmt_time(neg: bool, days: u32, h: u8, m: u8, s: u8, us: u32, decimals: u8) -> String {
    let hours = days * 24 + h as u32;
    let base = format!("{}{:02}:{:02}:{:02}", if neg { "-" } else { "" }, hours, m, s);
    base + &fraction(us, decimals)
}

/// 텍스트 프로토콜과 같은 소수 초: 컬럼에 정한 자릿수만큼 쓴다 (DATETIME(3) → `.500`, 0 이면 없음)
fn fraction(us: u32, decimals: u8) -> String {
    match decimals {
        0 => String::new(),
        d @ 1..=6 => format!(".{us:06}")[..1 + d as usize].to_string(),
        _ if us > 0 => format!(".{us:06}"),
        _ => String::new(),
    }
}

/// 자릿수를 정하지 않은 실수 컬럼의 decimals
const NOT_FIXED_DEC: u8 = 31;

/// FLOAT(M,D), DOUBLE(M,D) 는 텍스트 프로토콜처럼 소수 D 자리로 쓴다
fn fixed_decimals(v: f64, col: &Column) -> Option<DataValue> {
    let d = Some(col.decimals()).filter(|d| *d < NOT_FIXED_DEC)?;
    format!("{v:.*}", d as usize).parse().ok().map(DataValue::Float)
}

fn convert_value(v: &Value, col: &Column) -> DataValue {
    match v {
        Value::NULL => DataValue::Null,
        Value::Int(i) => DataValue::Int(*i),
        Value::UInt(u) => unsigned_value(*u),
        Value::Float(f) => fixed_decimals(*f as f64, col).unwrap_or_else(|| crate::util::single_value(*f)),
        Value::Double(d) => fixed_decimals(*d, col).unwrap_or(DataValue::Float(*d)),
        Value::Date(y, mo, d, h, mi, s, us) => {
            let date_only = matches!(col.column_type(), MyType::MYSQL_TYPE_DATE | MyType::MYSQL_TYPE_NEWDATE);
            let mut out = format!("{y:04}-{mo:02}-{d:02}");
            if !date_only {
                out.push_str(&format!(" {h:02}:{mi:02}:{s:02}"));
                out.push_str(&fraction(*us, col.decimals()));
            }
            DataValue::DateTime(out)
        }
        Value::Time(neg, days, h, m, s, us) => DataValue::DateTime(fmt_time(*neg, *days, *h, *m, *s, *us, col.decimals())),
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
    prepared: Arc<PreparedList>,
    /// 수동 커밋 모드 (autocommit = 0)
    manual: bool,
    /// begin_transaction 으로 연 트랜잭션 안인지
    in_transaction: bool,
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

type CursorStart = Result<(Vec<ColumnMeta>, Option<u64>), DbError>;

#[derive(Default)]
struct Prepared {
    /// 연결에 준비해 둔 문장 (준비한 순서)
    statements: Vec<mysql_async::Statement>,
    /// 이 트랜잭션에서 구조를 잠근 테이블 (`lock_table`)
    locked: Vec<String>,
}

type PreparedList = std::sync::Mutex<Prepared>;

/// 연결 하나에 준비해 두는 문장 수
const MAX_PREPARED: usize = 128;

/// 문장을 준비한다 (같은 문장은 연결의 캐시를 재사용). 캐시에서 꺼냈는지도 알려 준다.
/// 문장이 많아지면 오래된 절반을 한꺼번에 닫는다: 닫기 요청에는 응답이 없어서, 바로 이어 다른 요청을 보내면 포트 포워딩 같은
/// 중계를 거치는 연결에서 40ms 쯤 기다린다. 하나씩 닫으면 새 문장마다 기다리게 된다
async fn prepare(conn: &mut Conn, sql: &str, list: &PreparedList) -> mysql_async::Result<(mysql_async::Statement, bool)> {
    let stmt = conn.prep(sql).await?;
    let old: Vec<_> = {
        let list = &mut list.lock().unwrap_or_else(|e| e.into_inner()).statements;
        if list.iter().any(|s| s.id() == stmt.id()) {
            return Ok((stmt, true));
        }
        list.push(stmt.clone());
        if list.len() > MAX_PREPARED { list.drain(..MAX_PREPARED / 2).collect() } else { Vec::new() }
    };
    for s in old {
        conn.close(s).await?;
    }
    Ok((stmt, false))
}

/// 바인드 변수를 쓰는 문장을 닫는다. 서버는 변수의 형식을 처음 준비할 때 정하고, 테이블이 바뀌어 스스로 다시 준비할 때도 그대로 둔다.
/// 그 뒤에 DECIMAL 컬럼을 VARCHAR 로 바꾸면 007 이 오류 없이 7 로 저장되고, 글자 키가 다른 행까지 찾는다. 그래서 테이블 잠금이
/// 이어지는 동안(Apply 한 번)에만 재사용한다. 닫기는 끝낸 뒤에 한다: 바로 이어 요청을 보내면 기다릴 수 있다 (`prepare`)
async fn close_bound(conn: &mut Conn, list: &PreparedList) -> mysql_async::Result<()> {
    let old: Vec<_> = {
        let mut list = list.lock().unwrap_or_else(|e| e.into_inner());
        list.locked.clear();
        let (bound, rest) = std::mem::take(&mut list.statements).into_iter().partition(|s| s.num_params() > 0);
        list.statements = rest;
        bound
    };
    for s in old {
        conn.close(s).await?;
    }
    Ok(())
}

/// 트랜잭션에서 처음 쓰는 테이블의 구조를 끝날 때까지 바꾸지 못하게 잠근다. 준비만 하면 잠금이 남지 않아서, 준비와 첫 실행 사이에
/// 다른 연결이 컬럼 형식을 바꾸면 이미 옛 형식의 문장이 된다. 행을 잠그거나 읽지 않고 스냅샷도 만들지 않는다. 쓰기 잠금이어야 한다:
/// 읽기 잠금을 쥔 채 뒤의 UPDATE 가 쓰기 잠금을 얻으려 하면 그사이 기다리던 ALTER 와 교착 상태가 된다.
/// 조회 권한이 없는 등의 오류는 넘어간다 (이어서 실행하는 문장이 같은 문제를 알린다)
async fn lock_table(conn: &mut Conn, sql: &str, list: &PreparedList) -> Result<(), DbError> {
    /// 잠금 대기 시간 초과, 교착 상태(서버가 트랜잭션을 롤백했다), KILL QUERY
    const STOP: [u16; 3] = [1205, 1213, 1317];
    let Some(table) = changed_table(sql) else { return Ok(()) };
    if list.lock().unwrap_or_else(|e| e.into_inner()).locked.iter().any(|t| t == table) {
        return Ok(());
    }
    match conn.query_drop(format!("SELECT 1 FROM {table} LIMIT 0 FOR UPDATE")).await {
        Err(mysql_async::Error::Server(e)) if !STOP.contains(&e.code) => {}
        result => result.map_err(qerr)?,
    }
    list.lock().unwrap_or_else(|e| e.into_inner()).locked.push(table.to_string());
    Ok(())
}

/// 그리드 변경 문장(`UPDATE t SET`, `INSERT INTO t (`, `DELETE FROM t WHERE`)의 테이블. 따옴표와 스키마를 포함한 그대로
fn changed_table(sql: &str) -> Option<&str> {
    let sql = sql.trim_start();
    let rest = ["update ", "insert into ", "delete from "].iter().find_map(|w| sql.get(..w.len()).filter(|s| s.eq_ignore_ascii_case(w)).map(|_| sql[w.len()..].trim_start()))?;
    let mut quoted = false;
    let end = rest.find(|c: char| {
        quoted ^= c == '`';
        !quoted && (c.is_whitespace() || c == '(')
    })?;
    Some(&rest[..end]).filter(|t| !t.is_empty())
}

/// 텍스트 프로토콜은 FLOAT 를 6자리로 줄여 보낸다 (1.2345678 → 1.23457). 그 값으로는 행을 다시 찾지 못하고 잘못된 값을 보여 준다.
/// 결과에 자릿수를 정하지 않은 FLOAT 컬럼이 있으면 준비한 문장을 돌려준다: 바이너리 프로토콜은 저장한 32비트 값을 그대로 보낸다.
/// 준비만으로는 실행되지 않으므로 사용자의 문장은 한 번만 실행된다.
/// 준비한 문장은 연결의 캐시에 남는다 (`prepare`). 캐시에서 꺼낸 문장은 컬럼 형식이 그 뒤에 바뀌었을 수 있으므로 FLOAT 가 없어도 그대로 실행한다
/// (서버가 바뀐 형식으로 다시 준비한다). 그래서 같은 조회를 다시 하면 요청도 한 번뿐이다.
/// 준비할 수 없는 문장(여러 문장 등)은 None 이고, 오류가 있으면 텍스트로 실행할 때 서버가 같은 오류를 알린다
async fn prepare_for_float(conn: &mut Conn, sql: &str, list: &PreparedList, token: &CancellationToken) -> Result<Option<mysql_async::Statement>, DbError> {
    const QUERY_INTERRUPTED: u16 = 1317;
    if !db_core::is_read_only_sql(sql) {
        close_bound(conn, list).await.map_err(qerr)?;
    }
    if !may_return_float(sql) {
        return Ok(None);
    }
    let prepared = prepare(conn, sql, list).await;
    // 준비하는 동안 취소했으면 실행하지 않는다
    if token.is_cancelled() {
        return Err(DbError::Cancelled);
    }
    match prepared {
        Ok((stmt, cached)) => Ok((stmt.num_params() == 0 && (cached || stmt.columns().iter().any(is_plain_float))).then_some(stmt)),
        Err(mysql_async::Error::Server(e)) if e.code != QUERY_INTERRUPTED => Ok(None),
        Err(e) => Err(qerr(e)),
    }
}

/// 준비한 문장을 서버가 다시 준비하지 못해 실행하지 않았다는 오류인지
fn not_reprepared(e: &mysql_async::Error) -> bool {
    matches!(e, mysql_async::Error::Server(e) if e.code == 1615)
}

/// 테이블을 읽는 조회문인지. ROW_COUNT() 처럼 앞 문장의 상태를 묻는 `SELECT` 는 준비 요청을 끼워 넣지 않는다
fn may_return_float(sql: &str) -> bool {
    let sql = sql.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
    let has = |word: &str| sql.as_bytes().windows(word.len()).any(|w| w.eq_ignore_ascii_case(word.as_bytes()));
    db_core::is_query_sql(sql) && has("from") && !has("row_count") && !has("found_rows")
}

/// 표시 자릿수를 정하지 않은 FLOAT. FLOAT(M,D) 는 텍스트로도 값을 알아볼 만큼 보낸다
fn is_plain_float(col: &Column) -> bool {
    col.column_type() == MyType::MYSQL_TYPE_FLOAT && col.decimals() >= NOT_FIXED_DEC
}

/// 결과를 끝까지 읽는다: 컬럼, 행, 반영 행 수
async fn read_all<P: Protocol>(mut result: mysql_async::QueryResult<'_, '_, P>) -> Result<(Vec<Column>, Vec<Row>, u64), DbError> {
    let cols: Vec<Column> = result.columns_ref().to_vec();
    let raw: Vec<Row> = result.collect().await.map_err(qerr)?;
    let affected = result.affected_rows();
    result.drop_result().await.map_err(qerr)?;
    Ok((cols, raw, affected))
}

/// 그리드 변경의 반영 행 수. MySQL 은 UPDATE 에서 값이 실제로 바뀐 행만 세므로 저장된 값으로 반올림되는 값을 쓰면 0 이고, 행이 없을 때와
/// 구별되지 않는다. 서버가 함께 보내는 안내(`Rows matched: 1  Changed: 0  Warnings: 0`)에서 조건에 맞은 행 수를 읽는다.
/// 안내는 서버의 언어로 오므로 (`lc_messages`) 글자 대신 첫 숫자를 본다. 안내가 없으면 바뀐 행 수 그대로.
/// 연결 옵션(CLIENT_FOUND_ROWS)으로 바꾸면 사용자가 실행한 문장의 행 수까지 달라진다
fn matched_rows(sql: &str, info: &str, changed: u64) -> u64 {
    let update = sql.trim_start().get(..7).is_some_and(|s| s.eq_ignore_ascii_case("update "));
    let first = info.split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty()).and_then(|s| s.parse::<u64>().ok());
    first.filter(|_| update).map_or(changed, |matched| matched.max(changed))
}

/// 커서 태스크의 본체: 시작을 알리고, 요청한 만큼씩 읽어 보낸다
async fn serve_cursor<P: Protocol>(
    result: mysql_async::Result<mysql_async::QueryResult<'_, '_, P>>,
    init_tx: tokio::sync::oneshot::Sender<CursorStart>,
    mut cmd_rx: tokio::sync::mpsc::UnboundedReceiver<FetchCmd>,
) {
    let mut result = match result {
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
        token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        let start = Instant::now();
        let mut conn = self.conn.lock().await;
        let mut read = None;
        if let Some(stmt) = prepare_for_float(&mut conn, sql, &self.prepared, &token).await? {
            match conn.exec_iter(stmt, ()).await {
                Err(e) if not_reprepared(&e) => {}
                result => read = Some(read_all(result.map_err(qerr)?).await?),
            }
        }
        let (cols, raw, affected) = match read {
            Some(r) => r,
            None => read_all(conn.query_iter(sql).await.map_err(qerr)?).await?,
        };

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
        token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        let conn = Arc::clone(&self.conn);
        let prepared = Arc::clone(&self.prepared);
        let sql = sql.to_string();
        let (init_tx, init_rx) = tokio::sync::oneshot::channel::<CursorStart>();
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<FetchCmd>();

        tokio::spawn(async move {
            let mut guard = conn.lock_owned().await;
            match prepare_for_float(&mut guard, &sql, &prepared, &token).await {
                Ok(Some(stmt)) => match guard.exec_iter(stmt, ()).await {
                    Err(e) if not_reprepared(&e) => {}
                    result => return serve_cursor(result, init_tx, cmd_rx).await,
                },
                Ok(None) => {}
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                    return;
                }
            }
            serve_cursor(guard.query_iter(sql.as_str()).await, init_tx, cmd_rx).await;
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
        cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        let mut conn = self.conn.lock().await;
        if !params.is_empty() {
            // 바인드 변수 (?): 서버 쪽 준비 문장으로 실행한다. 한 트랜잭션에서 같은 문장은 다시 준비하지 않는다
            if self.in_transaction || self.manual {
                lock_table(&mut conn, sql, &self.prepared).await?;
                if cancel_token.is_cancelled() {
                    return Err(DbError::Cancelled);
                }
            } else {
                close_bound(&mut conn, &self.prepared).await.map_err(qerr)?;
            }
            let values: Vec<Value> = params.iter().map(|p| mysql_param(&p.value)).collect();
            let (stmt, _) = prepare(&mut conn, &typed_statement(sql, &values), &self.prepared).await.map_err(qerr)?;
            let result = conn.exec_iter(stmt, mysql_async::Params::Positional(values)).await.map_err(qerr)?;
            let affected = matched_rows(sql, &result.info(), result.affected_rows());
            result.drop_result().await.map_err(qerr)?;
            return Ok(affected);
        }
        let run = async {
            let result = conn.query_iter(sql).await?;
            let affected = matched_rows(sql, &result.info(), result.affected_rows());
            result.drop_result().await.map(|_| affected)
        };
        let result = run.await.map_err(qerr);
        // 수동 커밋의 Apply 앞뒤에 거는 세이브포인트, DDL 등: 이 뒤에는 테이블이 바뀔 수 있다
        let _ = close_bound(&mut conn, &self.prepared).await;
        result
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        self.end_transaction("START TRANSACTION").await?;
        self.in_transaction = true;
        Ok(())
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        self.end_transaction("COMMIT").await
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        self.end_transaction("ROLLBACK").await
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
        self.end_transaction(sql).await?;
        self.manual = !on;
        Ok(())
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        self.conn.lock().await.ping().await.map_err(qerr)
    }
}

impl MysqlConnection {
    /// 앞선 트랜잭션을 끝내는 문장(START TRANSACTION 도 그렇다)을 실행하고 그 트랜잭션에서 준비한 문장을 닫는다.
    /// 닫지 못했으면 연결이 끊긴 것이라 다음 요청이 알린다: 이미 커밋한 것을 실패라고 하지 않는다
    async fn end_transaction(&mut self, sql: &str) -> Result<(), DbError> {
        let mut conn = self.conn.lock().await;
        conn.query_drop(sql).await.map_err(|e| DbError::TransactionError(e.to_string()))?;
        self.in_transaction = false;
        let _ = close_bound(&mut conn, &self.prepared).await;
        Ok(())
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
    fn values_of_other_types_use_another_statement() {
        let sql = "UPDATE `t` SET `x` = ? WHERE `k` = ?;";
        let of = |k: DataValue| typed_statement(sql, &[Value::Int(1), mysql_param(&k)]);
        assert_eq!(of(DataValue::Float(1.5)), format!("/* id */ {sql}"));
        assert_eq!(of(DataValue::Text("1234567890123456.78".into())), format!("/* it */ {sql}"));
        assert_eq!(of(DataValue::Float(1.5)), of(DataValue::Float(2.5)));
    }

    #[test]
    fn update_counts_the_rows_the_condition_matched() {
        let sql = "UPDATE `t` SET `n` = ? WHERE `id` = ?;";
        assert_eq!(matched_rows(sql, "Rows matched: 1  Changed: 0  Warnings: 0", 0), 1);
        assert_eq!(matched_rows(sql, "Rows matched: 2  Changed: 1  Warnings: 0", 1), 2);
        assert_eq!(matched_rows(sql, "Rows matched: 0  Changed: 0  Warnings: 0", 0), 0);
        assert_eq!(matched_rows(sql, "Datensätze gefunden: 1  Geändert: 0  Warnungen: 3", 0), 1);
        assert_eq!(matched_rows(sql, "", 1), 1);
        assert_eq!(matched_rows("INSERT INTO `t` VALUES (1)", "Records: 3  Duplicates: 0  Warnings: 0", 1), 1);
        assert_eq!(matched_rows("DELETE FROM `t`", "", 0), 0);
    }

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
        assert_eq!(fmt_time(false, 0, 1, 2, 3, 0, 0), "01:02:03");
        assert_eq!(fmt_time(true, 1, 2, 3, 4, 500000, 6), "-26:03:04.500000");
        assert_eq!(fmt_time(false, 0, 1, 2, 3, 0, 3), "01:02:03.000");
        assert_eq!(fmt_time(false, 0, 1, 2, 3, 120000, 2), "01:02:03.12");
    }

    #[test]
    fn floats_show_the_stored_single_precision_value() {
        let plain = Column::new(MyType::MYSQL_TYPE_FLOAT).with_decimals(NOT_FIXED_DEC);
        assert_eq!(convert_value(&Value::Float(1.2345678), &plain), DataValue::Float(1.2345678));
        assert_eq!(convert_value(&Value::Float(0.1), &plain), DataValue::Float(0.1));
        assert_eq!(convert_value(&Value::Float(f32::MAX), &plain), DataValue::Float(3.4028235e38));
        assert!(is_plain_float(&plain));
        // FLOAT(10,2): 텍스트 프로토콜과 같은 표기
        let fixed = Column::new(MyType::MYSQL_TYPE_FLOAT).with_decimals(2);
        assert_eq!(convert_value(&Value::Float(1234567.9), &fixed), DataValue::Float(1234567.88));
        assert!(!is_plain_float(&fixed));
    }

    #[test]
    fn finds_the_table_of_a_grid_change() {
        for (sql, table) in [
            ("UPDATE `a b`.`t``(1` SET `x` = ? WHERE id = ?;", Some("`a b`.`t``(1`")),
            ("INSERT INTO t (a) VALUES (?);", Some("t")),
            ("delete from d.t WHERE id = ?;", Some("d.t")),
            ("SELECT * FROM t WHERE id = ?", None),
            ("UPDATE", None),
        ] {
            assert_eq!(changed_table(sql), table, "{sql}");
        }
    }

    #[test]
    fn only_table_queries_are_prepared_to_look_for_floats() {
        for sql in ["SELECT f FROM t", "with a as (select 1) select * From a", "(SELECT f FROM t) UNION SELECT 1"] {
            assert!(may_return_float(sql), "{sql}");
        }
        for sql in ["SELECT 1", "SELECT ROW_COUNT() FROM dual", "SELECT FOUND_ROWS() FROM dual", "UPDATE t SET a = 1", "DELETE FROM t", "SHOW TABLES FROM x"] {
            assert!(!may_return_float(sql), "{sql}");
        }
    }

    #[test]
    fn parses_url_with_encoded_password() {
        let opts = Opts::from_url("mysql://root:p%40ss%21@localhost:3306/app").unwrap();
        assert_eq!(opts.user(), Some("root"));
        assert_eq!(opts.pass(), Some("p@ss!"));
        assert_eq!(opts.db_name(), Some("app"));
    }
}
