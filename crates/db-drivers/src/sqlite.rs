use async_trait::async_trait;
use db_core::{
    BoundValue, CancelHandle, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError,
    QueryResult, RowCursor, RowData, SchemaProvider, TableMeta,
};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::task;
use tokio_util::sync::CancellationToken;

pub struct SqliteDriver;

#[async_trait]
impl DbDriver for SqliteDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Sqlite
    }

    fn display_name(&self) -> &'static str {
        "SQLite (Embedded Native)"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let target = parse_sqlite_url(connection_url)?;
        let conn = task::spawn_blocking(move || open_sqlite(&target, true))
            .await
            .map_err(|e| DbError::ConnectionError(e.to_string()))??;

        let cancel = Arc::new(SqliteCancel(conn.get_interrupt_handle()));
        Ok(Box::new(SqliteConnection {
            conn: Arc::new(Mutex::new(conn)),
            manual: false,
            cancel,
        }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        let target = parse_sqlite_url(connection_url)?;
        let conn = task::spawn_blocking(move || open_sqlite(&target, false))
            .await
            .map_err(|e| DbError::ConnectionError(e.to_string()))??;

        Ok(Box::new(SqliteSchemaProvider {
            conn: Arc::new(Mutex::new(conn)),
        }))
    }
}

fn parse_sqlite_path(url: &str) -> String {
    let clean = url.trim();
    if clean.starts_with("sqlite://") {
        clean.trim_start_matches("sqlite://").to_string()
    } else if clean.starts_with("sqlite:") {
        clean.trim_start_matches("sqlite:").to_string()
    } else {
        clean.to_string()
    }
}

// ---------------------------------------------------------------- 암호화 DB (SQLite3 Multiple Ciphers)
//
// 접속 URL: `sqlite://<경로>?cipher=<암호 방식>[&<매개변수>=<값>...][&key=<키>]`
//  - cipher: sqlite3mc 암호 방식 (chacha20, sqlcipher, aes128cbc, aes256cbc, rc4, ascon128, aegis)
//  - 매개변수: 그 암호 방식의 설정 (예: SQLCipher 4 이전 파일은 legacy=3, kdf_iter=64000). PRAGMA <이름> = <값> 으로 적용한다
//  - key: 퍼센트 인코딩한 키. `x'0123…'` 형식이면 16진수 원시 키(PRAGMA hexkey), 그 밖에는 암호문(PRAGMA key)
// 물음표 뒤에 `cipher=` 가 없으면 경로의 일부로 보고 예전처럼 그대로 연다 (암호화하지 않은 DB 는 동작이 바뀌지 않는다).

/// sqlite3mc 가 지원하는 암호 방식 이름
pub const SQLITE_CIPHERS: [&str; 7] = ["chacha20", "sqlcipher", "aes128cbc", "aes256cbc", "rc4", "ascon128", "aegis"];

/// SQLite 접속 대상
#[derive(Debug, Clone, PartialEq)]
pub struct SqliteTarget {
    pub path: String,
    pub cipher: Option<SqliteCipher>,
}

/// 암호화 DB 를 여는 설정
#[derive(Debug, Clone, PartialEq)]
pub struct SqliteCipher {
    pub name: String,
    /// 암호 방식 매개변수 (이름, 값). URL 에 적힌 순서대로 적용한다
    pub params: Vec<(String, String)>,
    /// 키 (퍼센트 디코딩한 값). 없으면 열 수 없다 (자격 증명 저장소에서 키를 찾지 못한 경우 등)
    pub key: Option<String>,
}

fn percent_decode(s: &str) -> Result<String, DbError> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                    }
                    None => return Err(DbError::ConnectionError("invalid percent encoding in the SQLite URL".to_string())),
                }
            }
            b'%' => return Err(DbError::ConnectionError("invalid percent encoding in the SQLite URL".to_string())),
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| DbError::ConnectionError("the SQLite URL is not valid UTF-8 after decoding".to_string()))
}

fn is_param_name(s: &str) -> bool {
    !s.is_empty() && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_param_value(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// `sqlite://경로[?cipher=...]` 해석. 암호화 매개변수가 잘못되었으면 오류
pub fn parse_sqlite_url(url: &str) -> Result<SqliteTarget, DbError> {
    let full = parse_sqlite_path(url);
    let Some((path, query)) = full.rsplit_once('?') else {
        return Ok(SqliteTarget { path: full, cipher: None });
    };
    let pairs: Vec<(&str, &str)> = query.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).collect();
    if !pairs.iter().any(|(k, _)| k.eq_ignore_ascii_case("cipher")) {
        return Ok(SqliteTarget { path: full, cipher: None });
    }
    let mut name = String::new();
    let mut params = Vec::new();
    let mut key = None;
    for (k, v) in pairs {
        let lower = k.to_ascii_lowercase();
        match lower.as_str() {
            "cipher" => {
                let v = percent_decode(v)?.to_ascii_lowercase();
                if !SQLITE_CIPHERS.contains(&v.as_str()) {
                    return Err(DbError::ConnectionError(format!(
                        "unknown SQLite cipher '{v}' (supported: {})",
                        SQLITE_CIPHERS.join(", ")
                    )));
                }
                name = v;
            }
            "key" => {
                let v = percent_decode(v)?;
                if !v.is_empty() {
                    key = Some(v);
                }
            }
            _ => {
                let v = percent_decode(v)?;
                if !is_param_name(k) || !is_param_value(&v) {
                    return Err(DbError::ConnectionError(format!("invalid SQLite cipher parameter '{k}={v}'")));
                }
                params.push((lower, v));
            }
        }
    }
    Ok(SqliteTarget {
        path: path.to_string(),
        cipher: Some(SqliteCipher { name, params, key }),
    })
}

/// 결과 행이 있을 수 있는 PRAGMA 실행 (sqlite3mc 의 PRAGMA cipher 는 값을 돌려준다)
fn run_pragma(conn: &Connection, sql: &str) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}

/// `x'0123ABCD'` 형식이면 16진수 문자열
fn hex_key(key: &str) -> Option<&str> {
    let inner = key.strip_prefix("x'").or_else(|| key.strip_prefix("X'"))?.strip_suffix('\'')?;
    (!inner.is_empty() && inner.len() % 2 == 0 && inner.chars().all(|c| c.is_ascii_hexdigit())).then_some(inner)
}

/// 접속 대상 열기. 암호화 설정이 있으면 키를 적용하고 실제로 읽을 수 있는지 확인한다.
/// create_parent: 일반 DB 를 처음 만들 때 상위 폴더를 만든다 (암호화 DB 는 있는 파일만 연다)
pub fn open_sqlite(target: &SqliteTarget, create_parent: bool) -> Result<Connection, DbError> {
    let conn_err = |e: rusqlite::Error| DbError::ConnectionError(e.to_string());
    let Some(cipher) = &target.cipher else {
        // 암호화하지 않은 DB: 예전과 같은 방식
        if target.path == ":memory:" {
            return Connection::open_in_memory().map_err(conn_err);
        }
        if create_parent {
            if let Some(parent) = Path::new(&target.path).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        return Connection::open(&target.path).map_err(conn_err);
    };
    // 암호화 DB 는 기존 파일만 연다 (경로를 잘못 적어 빈 암호화 DB 가 새로 생기지 않게)
    if !Path::new(&target.path).is_file() {
        return Err(DbError::ConnectionError(format!("encrypted SQLite database file not found: {}", target.path)));
    }
    let Some(key) = &cipher.key else {
        return Err(DbError::ConnectionError("the encryption key for this SQLite database is missing".to_string()));
    };
    // SQLCipher: legacy 를 적지 않았으면 sqlite3mc 의 기본(legacy=0)으로 먼저 열고, 맞지 않으면 SQLCipher 4 가 만든 파일 형식(legacy=4)으로 다시 연다.
    // (SQLCipher 라이브러리·앱으로 만든 파일은 legacy=4 여야 열린다)
    let mut attempts = vec![cipher.params.clone()];
    if cipher.name == "sqlcipher" && !cipher.params.iter().any(|(n, _)| n == "legacy") {
        let mut with_legacy = vec![("legacy".to_string(), "4".to_string())];
        with_legacy.extend(cipher.params.iter().cloned());
        attempts.push(with_legacy);
    }
    // 키 형식: x'16진수' 는 PRAGMA hexkey (16진수를 바이트로 바꾼 키). SQLCipher 는 x'…' 를 그대로 넘기면 원시 키(키 유도 없음)로 쓰므로 그것부터 시도한다
    let key_forms: Vec<KeyForm> = match hex_key(key) {
        Some(hex) if cipher.name == "sqlcipher" => vec![KeyForm::Passphrase(key.clone()), KeyForm::Hex(hex.to_string())],
        Some(hex) => vec![KeyForm::Hex(hex.to_string())],
        None => vec![KeyForm::Passphrase(key.clone())],
    };
    let mut first_err = None;
    for params in &attempts {
        for form in &key_forms {
            match open_with_cipher(&target.path, &cipher.name, params, form) {
                Ok(conn) => return Ok(conn),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
    }
    Err(first_err.expect("at least one attempt"))
}

/// 키를 넘기는 방법
enum KeyForm {
    /// PRAGMA key = '…' (암호문. SQLCipher 는 x'…' 형식이면 원시 키)
    Passphrase(String),
    /// PRAGMA hexkey = '…' (16진수를 바이트로 바꾼 키)
    Hex(String),
}

/// 암호 설정(cipher → 매개변수 → 키)을 적용해 열고, 실제로 읽을 수 있는지 확인한다
fn open_with_cipher(path: &str, cipher: &str, params: &[(String, String)], key: &KeyForm) -> Result<Connection, DbError> {
    let conn = Connection::open(path).map_err(|e| DbError::ConnectionError(e.to_string()))?;
    let setup = || -> rusqlite::Result<()> {
        run_pragma(&conn, &format!("PRAGMA cipher = '{cipher}'"))?;
        for (name, value) in params {
            // 값은 따옴표로 감싼다: aegis-256x2 같은 이름이 식으로 해석되지 않게 (숫자도 문자열로 받아 같은 값이 된다)
            run_pragma(&conn, &format!("PRAGMA {name} = '{value}'"))?;
        }
        match key {
            KeyForm::Hex(hex) => run_pragma(&conn, &format!("PRAGMA hexkey = '{hex}'")),
            KeyForm::Passphrase(k) => run_pragma(&conn, &format!("PRAGMA key = '{}'", k.replace('\'', "''"))),
        }
    };
    setup().map_err(|e| DbError::ConnectionError(format!("cannot apply the SQLite cipher settings: {e}")))?;
    // 키나 암호 방식이 틀리면 첫 읽기에서 "file is not a database" 가 난다
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(|e| {
        DbError::ConnectionError(format!(
            "cannot open the encrypted SQLite database: wrong key or cipher settings ({e})"
        ))
    })?;
    Ok(conn)
}

/// rusqlite 행 → RowData. 문자열은 JSON 모양이어도 원문 그대로 둔다
/// (JSON 으로 풀면 줄바꿈·들여쓰기·키 순서가 사라져 복사/편집 저장 시 원문과 달라진다. JSON View 는 문자열을 직접 푼다)
fn sqlite_row_to_data(row: &rusqlite::Row<'_>, ncols: usize) -> Result<RowData, DbError> {
    let mut values = Vec::with_capacity(ncols);
    for i in 0..ncols {
        let val_ref = row.get_ref(i).map_err(|e| DbError::QueryError(e.to_string()))?;
        let data_val = match val_ref {
            ValueRef::Null => DataValue::Null,
            ValueRef::Integer(v) => DataValue::Int(v),
            ValueRef::Real(v) => DataValue::Float(v),
            ValueRef::Text(v) => DataValue::Text(String::from_utf8_lossy(v).to_string()),
            ValueRef::Blob(v) => DataValue::Bytes(v.to_vec()),
        };
        values.push(data_val);
    }
    Ok(RowData { values })
}

fn text_columns(names: Vec<String>) -> Vec<ColumnMeta> {
    names
        .into_iter()
        .map(|name| ColumnMeta {
            name,
            data_type: ColumnType::Text,
            raw_type_name: "TEXT".to_string(),
            is_nullable: true,
            is_primary_key: false,
            comment: None,
        })
        .collect()
}

struct FetchCmd {
    n: usize,
    reply: tokio::sync::oneshot::Sender<Result<(Vec<RowData>, bool), DbError>>,
}

/// SQLite 네이티브 커서. rusqlite 의 Statement/Rows 는 Connection 을 빌려 쓰므로(자기 참조),
/// 전용 스레드가 연결·문장·행 반복자를 소유하고 청크 요청을 채널로 받아 처리한다.
/// 커서가 drop 되면 채널이 닫혀 스레드가 끝나고 연결 잠금이 풀린다.
pub struct SqliteCursor {
    columns: Vec<ColumnMeta>,
    tx: std::sync::mpsc::Sender<FetchCmd>,
    /// DML 이 반영한 행 수 (커서를 열 때 실행을 끝내고 읽어 둔다)
    affected: Option<u64>,
}

#[async_trait]
impl RowCursor for SqliteCursor {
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
        rx.await.map_err(|_| DbError::QueryError("cursor thread ended".to_string()))?
    }
}

pub struct SqliteConnection {
    conn: Arc<Mutex<Connection>>,
    /// 수동 커밋 모드: 문장 실행 전에 열린 트랜잭션이 없으면 BEGIN 한다
    manual: bool,
    cancel: Arc<SqliteCancel>,
}

/// SQLite 취소: 실행 중인 문장을 sqlite3_interrupt 로 멈춘다 (연결은 그대로 쓸 수 있다)
struct SqliteCancel(rusqlite::InterruptHandle);

#[async_trait]
impl CancelHandle for SqliteCancel {
    async fn cancel(&self) -> Result<(), DbError> {
        self.0.interrupt();
        Ok(())
    }
}

/// 수동 커밋 모드에서 열린 트랜잭션이 없으면 시작한다 (SQLite 에는 세션 단위 autocommit 설정이 없다).
/// 조회 문장은 트랜잭션을 열지 않는다 (읽기 잠금을 커밋할 때까지 쥐고 있지 않도록).
/// 바인드 값
fn sqlite_param(v: &DataValue) -> rusqlite::types::Value {
    use rusqlite::types::Value as V;
    match v {
        DataValue::Null => V::Null,
        DataValue::Bool(b) => V::Integer(*b as i64),
        DataValue::Int(n) => V::Integer(*n),
        DataValue::Float(f) => V::Real(*f),
        DataValue::Text(s) | DataValue::DateTime(s) => V::Text(s.clone()),
        DataValue::Json(j) => V::Text(j.to_string()),
        DataValue::Bytes(b) => V::Blob(b.clone()),
    }
}

fn ensure_tx(conn: &Connection, manual: bool, sql: &str) -> Result<(), DbError> {
    if manual && conn.is_autocommit() && !db_core::is_read_only_sql(sql) && !db_core::is_transaction_control(sql) {
        conn.execute_batch("BEGIN").map_err(|e| DbError::TransactionError(e.to_string()))?;
    }
    Ok(())
}

#[async_trait]
impl DbConnection for SqliteConnection {
    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
        Some(self.cancel.clone())
    }

    async fn execute_query(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        let sql = sql.to_string();
        let conn_arc = Arc::clone(&self.conn);
        let manual = self.manual;

        task::spawn_blocking(move || {
            let start = Instant::now();
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            ensure_tx(&conn, manual, &sql)?;
            let mut stmt = conn.prepare(&sql).map_err(|e| DbError::QueryError(e.to_string()))?;

            let column_names: Vec<String> = stmt
                .column_names()
                .into_iter()
                .map(|s| s.to_string())
                .collect();

            let mut rows_data = Vec::new();
            let mut rows = stmt
                .query([])
                .map_err(|e| DbError::QueryError(e.to_string()))?;

            while let Some(row) = rows.next().map_err(|e| DbError::QueryError(e.to_string()))? {
                rows_data.push(sqlite_row_to_data(row, column_names.len())?);
            }
            drop(rows);
            // 결과 집합이 없는 DML 의 반영 행 수 (changes() 는 DDL 에서 갱신되지 않으므로 DML 만)
            let affected_rows = if column_names.is_empty() && db_core::is_dml_sql(&sql) { conn.changes() } else { 0 };

            let elapsed = start.elapsed().as_millis() as u64;

            let columns: Vec<ColumnMeta> = column_names
                .into_iter()
                .map(|name| ColumnMeta {
                    name,
                    data_type: ColumnType::Text,
                    raw_type_name: "TEXT".to_string(),
                    is_nullable: true,
                    is_primary_key: false,
                    comment: None,
                })
                .collect();

            let total_rows = rows_data.len();
            Ok(QueryResult {
                columns,
                rows: rows_data,
                total_rows,
                affected_rows,
                execution_time_ms: elapsed,
                ..Default::default()
            })
        })
        .await
        .map_err(|e| DbError::QueryError(e.to_string()))?
    }

    async fn open_cursor(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        let sql = sql.to_string();
        let conn_arc = Arc::clone(&self.conn);
        let (init_tx, init_rx) = tokio::sync::oneshot::channel::<Result<(Vec<String>, Option<u64>), DbError>>();
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<FetchCmd>();
        let manual = self.manual;

        std::thread::spawn(move || {
            let conn = match conn_arc.lock() {
                Ok(c) => c,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::Other(e.to_string())));
                    return;
                }
            };
            if let Err(e) = ensure_tx(&conn, manual, &sql) {
                let _ = init_tx.send(Err(e));
                return;
            }
            let mut stmt = match conn.prepare(&sql) {
                Ok(s) => s,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::QueryError(e.to_string())));
                    return;
                }
            };
            let names: Vec<String> = stmt.column_names().into_iter().map(|s| s.to_string()).collect();
            let ncols = names.len();
            let mut rows = match stmt.query([]) {
                Ok(r) => r,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::QueryError(e.to_string())));
                    return;
                }
            };
            // 결과 집합이 없는 DML 은 지금 실행을 끝내고 반영 행 수를 읽는다 (DDL 은 changes() 를 갱신하지 않아 제외)
            let mut finished = false;
            let mut affected = None;
            if ncols == 0 && db_core::is_dml_sql(&sql) {
                if let Err(e) = rows.next() {
                    let _ = init_tx.send(Err(DbError::QueryError(e.to_string())));
                    return;
                }
                finished = true;
                affected = Some(conn.changes());
            }
            let _ = init_tx.send(Ok((names, affected)));

            // 한 행 미리 읽어 두어 "더 있는지"를 정확히 알려 준다 (빈 마지막 청크 요청 방지)
            let mut pending: Option<RowData> = None;

            while let Ok(cmd) = cmd_rx.recv() {
                let mut out: Vec<RowData> = Vec::new();
                let mut error: Option<DbError> = None;
                if let Some(p) = pending.take() {
                    out.push(p);
                }

                while error.is_none() && !finished && out.len() < cmd.n {
                    match rows.next() {
                        Ok(Some(row)) => match sqlite_row_to_data(row, ncols) {
                            Ok(d) => out.push(d),
                            Err(e) => error = Some(e),
                        },
                        Ok(None) => finished = true,
                        Err(e) => error = Some(DbError::QueryError(e.to_string())),
                    }
                }

                if error.is_none() && !finished && out.len() >= cmd.n {
                    match rows.next() {
                        Ok(Some(row)) => match sqlite_row_to_data(row, ncols) {
                            Ok(d) => pending = Some(d),
                            Err(e) => error = Some(e),
                        },
                        Ok(None) => finished = true,
                        Err(e) => error = Some(DbError::QueryError(e.to_string())),
                    }
                }

                let done = finished && pending.is_none();
                let _ = cmd.reply.send(match error {
                    Some(e) => Err(e),
                    None => Ok((out, done)),
                });
            }
        });

        let (names, affected) = init_rx
            .await
            .map_err(|_| DbError::QueryError("cursor thread ended".to_string()))??;
        Ok(Box::new(SqliteCursor { columns: text_columns(names), tx: cmd_tx, affected }))
    }

    async fn execute_statement(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        let sql = sql.to_string();
        let conn_arc = Arc::clone(&self.conn);

        let manual = self.manual;
        // 바인드 변수 (?): 준비 문장 캐시를 써서 같은 문장을 재사용한다
        let values: Vec<rusqlite::types::Value> = params.iter().map(|p| sqlite_param(&p.value)).collect();

        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            ensure_tx(&conn, manual, &sql)?;
            let affected = if values.is_empty() {
                conn.execute(&sql, [])
            } else {
                conn.prepare_cached(&sql).and_then(|mut stmt| stmt.execute(rusqlite::params_from_iter(values.iter())))
            }
            .map_err(|e| DbError::QueryError(e.to_string()))?;
            Ok(affected as u64)
        })
        .await
        .map_err(|e| DbError::QueryError(e.to_string()))?
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            conn.execute("BEGIN TRANSACTION;", [])
                .map_err(|e| DbError::TransactionError(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| DbError::TransactionError(e.to_string()))?
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            // 수동 커밋 모드에서는 열린 트랜잭션이 없을 수 있다
            if !conn.is_autocommit() {
                conn.execute("COMMIT;", [])
                    .map_err(|e| DbError::TransactionError(e.to_string()))?;
            }
            Ok(())
        })
        .await
        .map_err(|e| DbError::TransactionError(e.to_string()))?
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            // 수동 커밋 모드에서는 열린 트랜잭션이 없을 수 있다
            if !conn.is_autocommit() {
                conn.execute("ROLLBACK;", [])
                    .map_err(|e| DbError::TransactionError(e.to_string()))?;
            }
            Ok(())
        })
        .await
        .map_err(|e| DbError::TransactionError(e.to_string()))?
    }

    async fn transaction_open(&mut self, _ask: bool) -> Option<bool> {
        if let Ok(conn) = self.conn.try_lock() {
            return Some(!conn.is_autocommit());
        }
        // 방금 끝난 커서 스레드가 잠금을 놓는 중일 수 있다
        let conn = Arc::clone(&self.conn);
        task::spawn_blocking(move || conn.lock().map(|c| !c.is_autocommit()).ok()).await.ok()?
    }

    async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError> {
        self.manual = !on;
        Ok(())
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            // 결과 행이 있는 문장은 execute 가 아니라 query_row 로 (execute 는 "Execute returned results" 오류)
            conn.query_row("SELECT 1", [], |_| Ok(()))
                .map_err(|e| DbError::ConnectionError(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| DbError::ConnectionError(e.to_string()))?
    }
}

pub struct SqliteSchemaProvider {
    conn: Arc<Mutex<Connection>>,
}

#[async_trait]
impl SchemaProvider for SqliteSchemaProvider {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        Ok(vec!["main".to_string()])
    }

    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        Ok(vec!["default".to_string()])
    }

    async fn get_tables(&mut self, _schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            let mut stmt = conn
                .prepare("SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%';")
                .map_err(|e| DbError::SchemaError(e.to_string()))?;

            let mut tables = Vec::new();
            let mut rows = stmt.query([]).map_err(|e| DbError::SchemaError(e.to_string()))?;

            while let Some(row) = rows.next().map_err(|e| DbError::SchemaError(e.to_string()))? {
                let name: String = row.get(0).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let kind: String = row.get(1).map_err(|e| DbError::SchemaError(e.to_string()))?;
                tables.push(TableMeta {
                    schema: "main".to_string(),
                    name,
                    is_view: kind == "view",
                    comment: None,
                    columns: Vec::new(),
                });
            }

            Ok(tables)
        })
        .await
        .map_err(|e| DbError::SchemaError(e.to_string()))?
    }

    async fn get_view_source(&mut self, _schema: &str, name: &str) -> Result<String, DbError> {
        let conn_arc = Arc::clone(&self.conn);
        let name = name.to_string();
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'view' AND name = ?1", [&name], |r| r.get::<_, String>(0))
                .map_err(|e| DbError::SchemaError(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    async fn get_columns(&mut self, _schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let table = table.to_string();
        let conn_arc = Arc::clone(&self.conn);

        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            let pragma_sql = format!("PRAGMA table_info(\"{}\");", table.replace('"', "\"\""));
            let mut stmt = conn
                .prepare(&pragma_sql)
                .map_err(|e| DbError::SchemaError(e.to_string()))?;

            let mut cols = Vec::new();
            let mut rows = stmt.query([]).map_err(|e| DbError::SchemaError(e.to_string()))?;

            // PRAGMA table_info cols: cid, name, type, notnull, dflt_value, pk
            while let Some(row) = rows.next().map_err(|e| DbError::SchemaError(e.to_string()))? {
                let name: String = row.get(1).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let raw_type: String = row.get(2).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let notnull: i32 = row.get(3).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let pk: i32 = row.get(5).map_err(|e| DbError::SchemaError(e.to_string()))?;

                let col_type = match raw_type.to_uppercase().as_str() {
                    t if t.contains("INT") => ColumnType::Integer,
                    t if t.contains("CHAR") || t.contains("TEXT") => ColumnType::Text,
                    t if t.contains("REAL") || t.contains("FLOA") || t.contains("DOUB") => ColumnType::Float,
                    t if t.contains("BLOB") => ColumnType::Blob,
                    t if t.contains("JSON") => ColumnType::Json,
                    _ => ColumnType::Text,
                };

                cols.push(ColumnMeta {
                    name,
                    data_type: col_type,
                    raw_type_name: raw_type,
                    is_nullable: notnull == 0,
                    is_primary_key: pk > 0,
                    comment: None,
                });
            }

            Ok(cols)
        })
        .await
        .map_err(|e| DbError::SchemaError(e.to_string()))?
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        let cols = self.get_columns(schema, table).await?;
        Ok(cols
            .into_iter()
            .filter(|c| c.is_primary_key)
            .map(|c| c.name)
            .collect())
    }
}
