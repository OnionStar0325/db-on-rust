//! Oracle 드라이버.
//!
//! - `oracle` 기능(feature) 이 켜져 있으면 ODPI-C 기반 `oracle` 크레이트로 실제 연결한다.
//!   런타임에 Oracle Instant Client(oci.dll / libclntsh.so)가 PATH 에 있어야 한다.
//! - 기능이 꺼져 있으면 가짜 결과를 돌려주지 않고 명확한 오류를 반환한다.
//!
//! 접속 URL: `oracle://사용자:비밀번호@호스트:포트/서비스명` (비밀번호는 퍼센트 인코딩 가능, 포트 생략 시 1521)
//! `@` 뒤에는 Easy Connect 대신 다음도 쓸 수 있다.
//! - TNS 별칭: `oracle://사용자:비밀번호@MY_TNS_ALIAS` — 접속할 때 Oracle Client 가 tnsnames.ora
//!   (TNS_ADMIN 또는 Instant Client 의 network/admin)에서 찾는다.
//! - 연결 기술자: `oracle://사용자:비밀번호@(DESCRIPTION=(ADDRESS=...)(CONNECT_DATA=...))`

use async_trait::async_trait;
use db_core::{DatabaseKind, DbConnection, DbDriver, DbError, SchemaProvider};

pub struct OracleDriver;

/// 파싱된 접속 정보
#[derive(Debug, PartialEq, Eq)]
pub struct OracleTarget {
    pub user: String,
    pub password: String,
    /// Oracle Client 에 넘길 접속 문자열: Easy Connect `//host:port/service`, TNS 별칭, 또는 `(DESCRIPTION=...)` 기술자
    pub connect_string: String,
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

/// TNS 별칭으로 볼 수 있는 이름인지 (tnsnames.ora 의 net_service_name: 영숫자, `_`, `.`, `-`)
fn is_tns_alias(s: &str) -> bool {
    !s.is_empty()
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `oracle://user:pass@host:port/service`, `oracle://user:pass@TNS_ALIAS`,
/// `oracle://user:pass@(DESCRIPTION=...)` 해석
pub fn parse_oracle_url(url: &str) -> Result<OracleTarget, DbError> {
    let clean = url.trim();
    let rest = clean
        .strip_prefix("oracle://")
        .or_else(|| clean.strip_prefix("oracle:"))
        .ok_or_else(|| DbError::ConnectionError("Oracle URL must start with oracle://".to_string()))?;

    // 쿼리스트링 제거 (연결 기술자에는 '?' 가 없다)
    let rest = rest.split('?').next().unwrap_or(rest);

    // 마지막 '@' 가 사용자 정보와 접속 대상의 경계 (비밀번호에는 '@' 가 올 수 있고, 연결 기술자에는 없다)
    let (auth, host_part) = match rest.rfind('@') {
        Some(idx) => (Some(&rest[..idx]), &rest[idx + 1..]),
        None => (None, rest),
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
            "Oracle connection requires a user name: oracle://user:password@host:1521/SERVICE".to_string(),
        ));
    }

    let host_part = host_part.trim();

    // 연결 기술자: 그대로 Oracle Client 에 넘긴다
    if host_part.starts_with('(') {
        let balanced = host_part.chars().fold(0i32, |d, c| match c {
            '(' => d + 1,
            ')' => d - 1,
            _ => d,
        }) == 0;
        if !balanced || !host_part.ends_with(')') {
            return Err(DbError::ConnectionError("Oracle connect descriptor has unbalanced parentheses".to_string()));
        }
        return Ok(OracleTarget { user, password, connect_string: host_part.to_string() });
    }

    // TNS 별칭: 포트(:)도 서비스(/)도 없는 이름. tnsnames.ora 에서 찾는 것은 Oracle Client 가 한다
    if !host_part.contains('/') && !host_part.contains(':') {
        if !is_tns_alias(host_part) {
            return Err(DbError::ConnectionError(format!(
                "invalid TNS alias '{host_part}': use oracle://user:password@TNS_ALIAS or oracle://user:password@host:1521/SERVICE"
            )));
        }
        return Ok(OracleTarget { user, password, connect_string: host_part.to_string() });
    }

    let (hostport, service) = match host_part.find('/') {
        Some(i) => (&host_part[..i], host_part[i + 1..].trim_matches('/')),
        None => (host_part, ""),
    };
    if hostport.is_empty() {
        return Err(DbError::ConnectionError("Oracle URL is missing the host".to_string()));
    }
    if service.is_empty() {
        return Err(DbError::ConnectionError(
            "Oracle URL is missing the service name: oracle://user:password@host:1521/SERVICE".to_string(),
        ));
    }
    let hostport = if hostport.contains(':') { hostport.to_string() } else { format!("{hostport}:1521") };

    Ok(OracleTarget { user, password, connect_string: format!("//{hostport}/{service}") })
}

/// Oracle 은 문장 끝의 `;` 를 허용하지 않는다(ORA-00933). 단, PL/SQL 블록(`END;`)은 유지한다.
pub fn normalize_oracle_sql(sql: &str) -> String {
    let t = sql.trim();
    let lower = t.to_ascii_lowercase();
    let plsql = lower.starts_with("begin") || lower.starts_with("declare") || lower.ends_with("end;");
    if plsql {
        return t.to_string();
    }
    t.trim_end_matches(|c: char| c == ';' || c.is_whitespace()).to_string()
}

#[cfg(not(feature = "oracle"))]
fn disabled() -> DbError {
    DbError::UnsupportedDriver(
        "이 빌드에는 Oracle 지원이 포함되어 있지 않습니다. `cargo build --features oracle` 로 빌드하고 \
         Oracle Instant Client(oci.dll / libclntsh.so)를 PATH 에 추가하세요."
            .to_string(),
    )
}

#[async_trait]
impl DbDriver for OracleDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Oracle
    }

    fn display_name(&self) -> &'static str {
        "Oracle Database (ODPI-C / Instant Client)"
    }

    #[cfg(feature = "oracle")]
    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let conn = native::open(connection_url).await?;
        Ok(Box::new(native::NativeOracleConnection { conn }))
    }

    #[cfg(not(feature = "oracle"))]
    async fn connect(&self, _connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        Err(disabled())
    }

    #[cfg(feature = "oracle")]
    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        let conn = native::open(connection_url).await?;
        Ok(Box::new(native::OracleSchemaProvider { conn }))
    }

    #[cfg(not(feature = "oracle"))]
    async fn schema_provider(&self, _connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        Err(disabled())
    }
}

// ----------------------------------------------------------------------------- 네이티브 구현

#[cfg(feature = "oracle")]
mod native {
    use super::{normalize_oracle_sql, parse_oracle_url};
    use async_trait::async_trait;
    use db_core::{
        BoundValue, ColumnMeta, ColumnType, DataValue, DbConnection, DbError, QueryResult, RowCursor,
        RowData, SchemaProvider, TableMeta,
    };
    use oracle::sql_type::OracleType;
    use oracle::Connection;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use tokio::task;
    use tokio_util::sync::CancellationToken;

    /// 연결은 가변 설정(autocommit)과 커서 스레드 공유가 필요해서 Arc<Mutex<..>> 로 보관한다.
    pub type SharedConn = Arc<Mutex<Connection>>;

    fn qerr(e: oracle::Error) -> DbError {
        DbError::QueryError(e.to_string())
    }

    fn lock(conn: &SharedConn) -> Result<std::sync::MutexGuard<'_, Connection>, DbError> {
        conn.lock().map_err(|e| DbError::Other(e.to_string()))
    }

    pub async fn open(url: &str) -> Result<SharedConn, DbError> {
        let target = parse_oracle_url(url)?;
        task::spawn_blocking(move || {
            let mut conn = Connection::connect(&target.user, &target.password, &target.connect_string)
                .map_err(|e| DbError::ConnectionError(format!("Oracle connection failed: {e}")))?;
            // 콘솔은 Auto-Commit 이 기본 (명시적 트랜잭션은 begin_transaction 에서 해제)
            conn.set_autocommit(true);
            Ok::<_, DbError>(Arc::new(Mutex::new(conn)))
        })
        .await
        .map_err(|e| DbError::ConnectionError(e.to_string()))?
    }

    // ------------------------------------------------------------------ 타입 변환

    fn column_type(ty: &OracleType) -> ColumnType {
        match ty {
            OracleType::Number(_, scale) if *scale == 0 => ColumnType::Integer,
            OracleType::Number(_, _)
            | OracleType::Float(_)
            | OracleType::BinaryFloat
            | OracleType::BinaryDouble
            | OracleType::Int64
            | OracleType::UInt64 => ColumnType::Float,
            OracleType::Date => ColumnType::Date,
            OracleType::Timestamp(_) | OracleType::TimestampTZ(_) | OracleType::TimestampLTZ(_) => ColumnType::DateTime,
            OracleType::Raw(_) | OracleType::BLOB | OracleType::LongRaw => ColumnType::Blob,
            OracleType::Boolean => ColumnType::Boolean,
            _ => ColumnType::Text,
        }
    }

    fn column_meta(info: &oracle::ColumnInfo) -> ColumnMeta {
        ColumnMeta {
            name: info.name().to_string(),
            data_type: column_type(info.oracle_type()),
            raw_type_name: info.oracle_type().to_string(),
            is_nullable: info.nullable(),
            is_primary_key: false,
            comment: None,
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

    fn convert_row(row: &oracle::Row) -> Result<RowData, DbError> {
        let mut values = Vec::with_capacity(row.sql_values().len());
        for (sv, info) in row.sql_values().iter().zip(row.column_info()) {
            if sv.is_null().map_err(qerr)? {
                values.push(DataValue::Null);
                continue;
            }
            let value = match info.oracle_type() {
                OracleType::Number(_, _) | OracleType::Int64 | OracleType::UInt64 => {
                    // 문자열로 읽어 정밀도 손실을 막는다 (i64 범위 밖은 텍스트로 유지)
                    let s: String = sv.get().map_err(qerr)?;
                    match s.parse::<i64>() {
                        Ok(i) => DataValue::Int(i),
                        Err(_) => match s.parse::<f64>() {
                            Ok(f) if s.len() <= 15 => DataValue::Float(f),
                            _ => DataValue::Text(s),
                        },
                    }
                }
                OracleType::Float(_) | OracleType::BinaryFloat | OracleType::BinaryDouble => {
                    DataValue::Float(sv.get::<f64>().map_err(qerr)?)
                }
                OracleType::Boolean => DataValue::Bool(sv.get::<bool>().map_err(qerr)?),
                OracleType::Raw(_) | OracleType::BLOB | OracleType::LongRaw => {
                    DataValue::Bytes(sv.get::<Vec<u8>>().map_err(qerr)?)
                }
                OracleType::Date
                | OracleType::Timestamp(_)
                | OracleType::TimestampTZ(_)
                | OracleType::TimestampLTZ(_) => DataValue::DateTime(sv.get::<String>().map_err(qerr)?),
                _ => text_or_json(sv.get::<String>().map_err(qerr)?),
            };
            values.push(value);
        }
        Ok(RowData { values })
    }

    // ------------------------------------------------------------------ 연결

    pub struct NativeOracleConnection {
        pub conn: SharedConn,
    }

    fn run_query(conn: &Connection, sql: &str) -> Result<QueryResult, DbError> {
        let start = Instant::now();
        let sql = normalize_oracle_sql(sql);
        let mut stmt = conn.statement(&sql).build().map_err(qerr)?;

        if stmt.is_query() {
            let rs = stmt.query(&[]).map_err(qerr)?;
            let columns: Vec<ColumnMeta> = rs.column_info().iter().map(column_meta).collect();
            let mut rows = Vec::new();
            for row in rs {
                rows.push(convert_row(&row.map_err(qerr)?)?);
            }
            let total_rows = rows.len();
            Ok(QueryResult {
                columns,
                rows,
                total_rows,
                affected_rows: 0,
                execution_time_ms: start.elapsed().as_millis() as u64,
            })
        } else {
            stmt.execute(&[]).map_err(qerr)?;
            let affected = stmt.row_count().map_err(qerr)?;
            Ok(QueryResult {
                columns: vec![],
                rows: vec![],
                total_rows: 0,
                affected_rows: affected,
                execution_time_ms: start.elapsed().as_millis() as u64,
            })
        }
    }

    struct FetchCmd {
        n: usize,
        reply: tokio::sync::oneshot::Sender<Result<(Vec<RowData>, bool), DbError>>,
    }

    /// 네이티브 커서. ResultSet 은 Statement/Connection 을 빌려 쓰므로(자기 참조) 전용 스레드가 소유하고
    /// 요청받은 만큼만 읽는다. 커서가 drop 되면 스레드가 끝나며 연결 잠금이 풀린다.
    pub struct OracleCursor {
        columns: Vec<ColumnMeta>,
        tx: std::sync::mpsc::Sender<FetchCmd>,
    }

    #[async_trait]
    impl RowCursor for OracleCursor {
        fn columns(&self) -> &[ColumnMeta] {
            &self.columns
        }

        async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
            let (reply, rx) = tokio::sync::oneshot::channel();
            self.tx
                .send(FetchCmd { n: n.max(1), reply })
                .map_err(|_| DbError::QueryError("cursor is closed".to_string()))?;
            rx.await.map_err(|_| DbError::QueryError("cursor thread ended".to_string()))?
        }
    }

    #[async_trait]
    impl DbConnection for NativeOracleConnection {
        async fn execute_query(
            &mut self,
            sql: &str,
            _params: &[BoundValue],
            _cancel_token: CancellationToken,
        ) -> Result<QueryResult, DbError> {
            let sql = sql.to_string();
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                run_query(&guard, &sql)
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
            let sql = normalize_oracle_sql(sql);
            let conn = Arc::clone(&self.conn);
            let (init_tx, init_rx) = tokio::sync::oneshot::channel::<Result<Vec<ColumnMeta>, DbError>>();
            let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<FetchCmd>();

            std::thread::spawn(move || {
                let guard = match lock(&conn) {
                    Ok(g) => g,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                let mut stmt = match guard.statement(&sql).fetch_array_size(500).build() {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(qerr(e)));
                        return;
                    }
                };

                // 조회가 아닌 문장은 즉시 실행하고 빈 커서를 돌려준다
                if !stmt.is_query() {
                    let res = stmt.execute(&[]).map_err(qerr);
                    let _ = init_tx.send(res.map(|_| Vec::new()));
                    while let Ok(cmd) = cmd_rx.recv() {
                        let _ = cmd.reply.send(Ok((Vec::new(), true)));
                    }
                    return;
                }

                let rs = match stmt.query(&[]) {
                    Ok(rs) => rs,
                    Err(e) => {
                        let _ = init_tx.send(Err(qerr(e)));
                        return;
                    }
                };
                let columns: Vec<ColumnMeta> = rs.column_info().iter().map(column_meta).collect();
                let _ = init_tx.send(Ok(columns));

                let mut rs = rs;
                // 한 행 미리 읽어 "더 있는지"를 정확히 알려 준다
                let mut pending: Option<RowData> = None;
                let mut finished = false;

                let next_row = |rs: &mut oracle::ResultSet<'_, oracle::Row>| -> Result<Option<RowData>, DbError> {
                    match rs.next() {
                        Some(Ok(row)) => convert_row(&row).map(Some),
                        Some(Err(e)) => Err(qerr(e)),
                        None => Ok(None),
                    }
                };

                while let Ok(cmd) = cmd_rx.recv() {
                    let mut out: Vec<RowData> = Vec::new();
                    let mut error: Option<DbError> = None;
                    if let Some(p) = pending.take() {
                        out.push(p);
                    }
                    while error.is_none() && !finished && out.len() < cmd.n {
                        match next_row(&mut rs) {
                            Ok(Some(r)) => out.push(r),
                            Ok(None) => finished = true,
                            Err(e) => error = Some(e),
                        }
                    }
                    if error.is_none() && !finished && out.len() >= cmd.n {
                        match next_row(&mut rs) {
                            Ok(Some(r)) => pending = Some(r),
                            Ok(None) => finished = true,
                            Err(e) => error = Some(e),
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
                .map_err(|_| DbError::QueryError("cursor thread ended".to_string()))??;
            Ok(Box::new(OracleCursor { columns, tx: cmd_tx }))
        }

        async fn execute_statement(
            &mut self,
            sql: &str,
            _params: &[BoundValue],
            _cancel_token: CancellationToken,
        ) -> Result<u64, DbError> {
            let sql = normalize_oracle_sql(sql);
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let mut stmt = guard.statement(&sql).build().map_err(qerr)?;
                stmt.execute(&[]).map_err(qerr)?;
                stmt.row_count().map_err(qerr)
            })
            .await
            .map_err(|e| DbError::QueryError(e.to_string()))?
        }

        async fn begin_transaction(&mut self) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                lock(&conn)?.set_autocommit(false);
                Ok(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?
        }

        async fn commit(&mut self) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                let mut guard = lock(&conn)?;
                guard.commit().map_err(|e| DbError::TransactionError(e.to_string()))?;
                guard.set_autocommit(true);
                Ok(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?
        }

        async fn rollback(&mut self) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                let mut guard = lock(&conn)?;
                guard.rollback().map_err(|e| DbError::TransactionError(e.to_string()))?;
                guard.set_autocommit(true);
                Ok(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?
        }

        async fn ping(&mut self) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || lock(&conn)?.ping().map_err(qerr))
                .await
                .map_err(|e| DbError::Other(e.to_string()))?
        }
    }

    // ------------------------------------------------------------------ 스키마

    pub struct OracleSchemaProvider {
        pub conn: SharedConn,
    }

    fn schema_err(e: oracle::Error) -> DbError {
        DbError::SchemaError(e.to_string())
    }

    #[async_trait]
    impl SchemaProvider for OracleSchemaProvider {
        async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                // 12c+ 는 컨테이너(PDB) 이름, 구버전은 DB 이름
                let name = guard
                    .query_row_as::<(Option<String>,)>("SELECT SYS_CONTEXT('USERENV','CON_NAME') FROM dual", &[])
                    .ok()
                    .and_then(|r| r.0)
                    .or_else(|| {
                        guard
                            .query_row_as::<(Option<String>,)>("SELECT SYS_CONTEXT('USERENV','DB_NAME') FROM dual", &[])
                            .ok()
                            .and_then(|r| r.0)
                    })
                    .unwrap_or_else(|| "ORACLE".to_string());
                Ok(vec![name])
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        /// 접근 가능한 테이블/뷰를 가진 사용자 스키마 (Oracle 기본 시스템 스키마 제외, 현재 사용자 우선)
        async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let modern = "SELECT o.owner FROM (SELECT owner FROM all_tables UNION SELECT owner FROM all_views) o \
                              WHERE o.owner IN (SELECT username FROM all_users WHERE oracle_maintained = 'N') \
                              ORDER BY CASE WHEN o.owner = USER THEN 0 ELSE 1 END, o.owner";
                // oracle_maintained 는 12.2+ 에서만 존재
                let legacy = "SELECT o.owner FROM (SELECT owner FROM all_tables UNION SELECT owner FROM all_views) o \
                              WHERE o.owner NOT IN ('SYS','SYSTEM','XDB','MDSYS','CTXSYS','ORDSYS','ORDDATA','OUTLN','WMSYS','DBSNMP','APPQOSSYS','DVSYS','LBACSYS','GSMADMIN_INTERNAL','OJVMSYS','AUDSYS','SYSMAN','EXFSYS') \
                              ORDER BY CASE WHEN o.owner = USER THEN 0 ELSE 1 END, o.owner";
                let rows = guard
                    .query_as::<(String,)>(modern, &[])
                    .or_else(|_| guard.query_as::<(String,)>(legacy, &[]))
                    .map_err(schema_err)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r.map_err(schema_err)?.0);
                }
                Ok(out)
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
            let conn = Arc::clone(&self.conn);
            let schema = schema.to_string();
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let rows = guard
                    .query_as::<(String, String, Option<String>)>(
                        "SELECT t.table_name, 'TABLE', c.comments FROM all_tables t \
                           LEFT JOIN all_tab_comments c ON c.owner = t.owner AND c.table_name = t.table_name \
                          WHERE t.owner = :1 AND t.nested = 'NO' AND t.table_name NOT LIKE 'BIN$%' \
                         UNION ALL \
                         SELECT v.view_name, 'VIEW', c.comments FROM all_views v \
                           LEFT JOIN all_tab_comments c ON c.owner = v.owner AND c.table_name = v.view_name \
                          WHERE v.owner = :1 \
                         ORDER BY 1",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut out = Vec::new();
                for r in rows {
                    let (name, kind, comment) = r.map_err(schema_err)?;
                    out.push(TableMeta {
                        schema: schema.clone(),
                        name,
                        is_view: kind == "VIEW",
                        comment,
                        columns: Vec::new(),
                    });
                }
                Ok(out)
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
            let conn = Arc::clone(&self.conn);
            let (schema, table) = (schema.to_string(), table.to_string());
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let pks = primary_keys(&guard, &schema, &table)?;
                let rows = guard
                    .query_as::<(String, String, Option<i64>, Option<i64>, Option<i64>, String, Option<String>)>(
                        "SELECT c.column_name, c.data_type, c.data_length, c.data_precision, c.data_scale, c.nullable, m.comments \
                           FROM all_tab_columns c \
                           LEFT JOIN all_col_comments m ON m.owner = c.owner AND m.table_name = c.table_name AND m.column_name = c.column_name \
                          WHERE c.owner = :1 AND c.table_name = :2 \
                          ORDER BY c.column_id",
                        &[&schema, &table],
                    )
                    .map_err(schema_err)?;

                let mut cols = Vec::new();
                for r in rows {
                    let (name, data_type, length, precision, scale, nullable, comment) = r.map_err(schema_err)?;
                    let (raw, ty) = describe_column(&data_type, length, precision, scale);
                    cols.push(ColumnMeta {
                        is_primary_key: pks.iter().any(|p| p == &name),
                        name,
                        data_type: ty,
                        raw_type_name: raw,
                        is_nullable: nullable == "Y",
                        comment,
                    });
                }
                Ok(cols)
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        /// 테이블/뷰 + 컬럼 + 키를 쿼리 3번으로 가져온다 (테이블마다 왕복하지 않음)
        async fn get_schema_objects(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
            let mut tables = self.get_tables(schema).await?;
            let conn = Arc::clone(&self.conn);
            let schema = schema.to_string();

            let (cols, pks) = task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let col_rows = guard
                    .query_as::<(String, String, String, Option<i64>, Option<i64>, Option<i64>, String)>(
                        "SELECT table_name, column_name, data_type, data_length, data_precision, data_scale, nullable \
                           FROM all_tab_columns WHERE owner = :1 AND table_name NOT LIKE 'BIN$%' \
                          ORDER BY table_name, column_id",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut cols = Vec::new();
                for r in col_rows {
                    cols.push(r.map_err(schema_err)?);
                }

                let pk_rows = guard
                    .query_as::<(String, String)>(
                        "SELECT c.table_name, cc.column_name FROM all_constraints c \
                           JOIN all_cons_columns cc ON cc.owner = c.owner AND cc.constraint_name = c.constraint_name \
                          WHERE c.constraint_type = 'P' AND c.owner = :1",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut pks = Vec::new();
                for r in pk_rows {
                    pks.push(r.map_err(schema_err)?);
                }
                Ok::<_, DbError>((cols, pks))
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))??;

            let mut by_table: std::collections::HashMap<String, Vec<ColumnMeta>> = std::collections::HashMap::new();
            for (table, name, data_type, length, precision, scale, nullable) in cols {
                let (raw, ty) = describe_column(&data_type, length, precision, scale);
                by_table.entry(table.clone()).or_default().push(ColumnMeta {
                    is_primary_key: pks.iter().any(|(t, c)| t == &table && c == &name),
                    name,
                    data_type: ty,
                    raw_type_name: raw,
                    is_nullable: nullable == "Y",
                    comment: None,
                });
            }
            for t in &mut tables {
                t.columns = by_table.remove(&t.name).unwrap_or_default();
            }
            Ok(tables)
        }

        async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
            let conn = Arc::clone(&self.conn);
            let (schema, table) = (schema.to_string(), table.to_string());
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                primary_keys(&guard, &schema, &table)
            })
                .await
                .map_err(|e| DbError::SchemaError(e.to_string()))?
        }
    }

    /// 딕셔너리 컬럼 정보 → (표시용 타입명, 컬럼 타입)
    fn describe_column(data_type: &str, length: Option<i64>, precision: Option<i64>, scale: Option<i64>) -> (String, ColumnType) {
        let raw = match data_type {
            "NUMBER" => match (precision, scale) {
                (Some(p), Some(s)) if s != 0 => format!("NUMBER({p},{s})"),
                (Some(p), _) => format!("NUMBER({p})"),
                _ => "NUMBER".to_string(),
            },
            "VARCHAR2" | "NVARCHAR2" | "CHAR" | "NCHAR" | "RAW" => format!("{data_type}({})", length.unwrap_or(0)),
            other => other.to_string(),
        };
        let ty = match data_type {
            "NUMBER" if scale.unwrap_or(0) == 0 && precision.is_some() => ColumnType::Integer,
            "NUMBER" | "FLOAT" | "BINARY_FLOAT" | "BINARY_DOUBLE" => ColumnType::Float,
            "DATE" => ColumnType::Date,
            t if t.starts_with("TIMESTAMP") => ColumnType::DateTime,
            "BLOB" | "RAW" | "LONG RAW" => ColumnType::Blob,
            _ => ColumnType::Text,
        };
        (raw, ty)
    }

    fn primary_keys(conn: &Connection, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        let rows = conn
            .query_as::<(String,)>(
                "SELECT cc.column_name FROM all_constraints c \
                   JOIN all_cons_columns cc ON cc.owner = c.owner AND cc.constraint_name = c.constraint_name \
                  WHERE c.constraint_type = 'P' AND c.owner = :1 AND c.table_name = :2 \
                  ORDER BY cc.position",
                &[&schema, &table],
            )
            .map_err(schema_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(schema_err)?.0);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url() {
        let t = parse_oracle_url("oracle://test:pa%21ss@db.example.com:1521/FREEPDB1").unwrap();
        assert_eq!(t.user, "test");
        assert_eq!(t.password, "pa!ss");
        assert_eq!(t.connect_string, "//db.example.com:1521/FREEPDB1");
    }

    #[test]
    fn default_port_and_at_sign_in_password() {
        // 마지막 '@' 가 사용자 정보와 호스트의 경계
        let t = parse_oracle_url("oracle://scott:ti@ger@host/XE").unwrap();
        assert_eq!((t.user.as_str(), t.password.as_str()), ("scott", "ti@ger"));
        assert_eq!(t.connect_string, "//host:1521/XE");
    }

    #[test]
    fn rejects_missing_parts() {
        assert!(parse_oracle_url("oracle://localhost:1521/xe").is_err()); // 사용자 없음
        assert!(parse_oracle_url("oracle://u:p@localhost:1521").is_err()); // 서비스명 없음
        assert!(parse_oracle_url("mysql://x").is_err());
    }

    #[test]
    fn tns_alias() {
        let t = parse_oracle_url("oracle://scott:tiger@MY_TNS_ALIAS").unwrap();
        assert_eq!((t.user.as_str(), t.password.as_str()), ("scott", "tiger"));
        assert_eq!(t.connect_string, "MY_TNS_ALIAS");
        // 도메인이 붙은 별칭, '@' 가 들어간 비밀번호
        let t = parse_oracle_url("oracle://scott:p%40ss@ti@orcl.example.com").unwrap();
        assert_eq!(t.password, "p@ss@ti");
        assert_eq!(t.connect_string, "orcl.example.com");
        // 사용자 없음, 잘못된 이름
        assert!(parse_oracle_url("oracle://MY_TNS_ALIAS").is_err());
        assert!(parse_oracle_url("oracle://u:p@1BAD").is_err());
        assert!(parse_oracle_url("oracle://u:p@bad name").is_err());
    }

    #[test]
    fn connect_descriptor() {
        let d = "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=db1.example.com)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=ORCL)))";
        let t = parse_oracle_url(&format!("oracle://scott:tiger@{d}")).unwrap();
        assert_eq!((t.user.as_str(), t.password.as_str()), ("scott", "tiger"));
        assert_eq!(t.connect_string, d);
        // 비밀번호에 괄호/'@' 가 있어도 경계는 마지막 '@'
        let t = parse_oracle_url(&format!("oracle://scott:p(a@s)s@{d}")).unwrap();
        assert_eq!(t.password, "p(a@s)s");
        assert_eq!(t.connect_string, d);
        assert!(parse_oracle_url("oracle://scott:tiger@(DESCRIPTION=(ADDRESS=(HOST=x)").is_err());
        assert!(parse_oracle_url(&format!("oracle://{d}")).is_err()); // 사용자 없음
    }

    #[test]
    fn strips_trailing_semicolon_except_plsql() {
        assert_eq!(normalize_oracle_sql("SELECT 1 FROM dual;"), "SELECT 1 FROM dual");
        assert_eq!(normalize_oracle_sql("UPDATE t SET a=1 ;  "), "UPDATE t SET a=1");
        assert_eq!(normalize_oracle_sql("BEGIN NULL; END;"), "BEGIN NULL; END;");
    }
}
