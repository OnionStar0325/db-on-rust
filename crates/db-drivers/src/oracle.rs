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
//! - TNS 별칭 + 파일 위치: `oracle://사용자:비밀번호@MY_TNS_ALIAS?tns_admin=<퍼센트 인코딩한 경로>` —
//!   경로는 tnsnames.ora 파일 또는 그 파일이 있는 디렉터리. 접속할 때 앱이 그 파일에서 별칭을 찾아
//!   연결 기술자로 바꿔 Oracle Client 에 넘긴다 (접속마다 다른 파일을 쓸 수 있다).

use crate::util::percent_decode;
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
    /// TNS 별칭일 때 tnsnames.ora 위치 (`?tns_admin=`). 없으면 Oracle Client 기본 위치에서 찾는다
    pub tns_admin: Option<String>,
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

    // 쿼리스트링 분리 (연결 기술자에는 '?' 가 없다). tns_admin 만 사용한다
    let (rest, query) = match rest.split_once('?') {
        Some((r, q)) => (r, Some(q)),
        None => (rest, None),
    };
    let tns_admin = query
        .and_then(|q| {
            q.split('&').find_map(|kv| {
                let (k, v) = kv.split_once('=')?;
                k.eq_ignore_ascii_case("tns_admin").then(|| percent_decode(v))
            })
        })
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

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
        return Ok(OracleTarget { user, password, connect_string: host_part.to_string(), tns_admin: None });
    }

    // TNS 별칭: 포트(:)도 서비스(/)도 없는 이름. tns_admin 이 있으면 접속할 때 앱이 그 파일에서 찾고,
    // 없으면 Oracle Client 가 기본 위치(TNS_ADMIN 등)의 tnsnames.ora 에서 찾는다
    if !host_part.contains('/') && !host_part.contains(':') {
        if !is_tns_alias(host_part) {
            return Err(DbError::ConnectionError(format!(
                "invalid TNS alias '{host_part}': use oracle://user:password@TNS_ALIAS or oracle://user:password@host:1521/SERVICE"
            )));
        }
        return Ok(OracleTarget { user, password, connect_string: host_part.to_string(), tns_admin });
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

    Ok(OracleTarget { user, password, connect_string: format!("//{hostport}/{service}"), tns_admin: None })
}

impl OracleTarget {
    /// Oracle Client 에 실제로 넘길 접속 문자열. tnsnames.ora 위치가 지정된 TNS 별칭은 그 파일에서 기술자로 바꾼다
    pub fn resolved_connect_string(&self) -> Result<String, DbError> {
        match &self.tns_admin {
            Some(loc) => resolve_tns_alias(loc, &self.connect_string),
            None => {
                if is_tns_alias(&self.connect_string) {
                    check_default_tns_alias(&default_tns_dirs(), &self.connect_string)?;
                }
                Ok(self.connect_string.clone())
            }
        }
    }
}

/// Oracle Client 가 tnsnames.ora 를 찾는 폴더 (우선순위 순): TNS_ADMIN, ORACLE_HOME/network/admin,
/// PATH(리눅스는 LD_LIBRARY_PATH)에서 찾은 클라이언트 라이브러리 폴더의 network/admin (Instant Client 는 그 폴더,
/// 전체 클라이언트는 bin 의 상위 폴더). 클라이언트 위치를 모르면 빈 목록
fn default_tns_dirs() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("TNS_ADMIN").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(v));
    }
    if let Some(v) = std::env::var_os("ORACLE_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(v).join("network").join("admin"));
    }
    let (var, lib) = if cfg!(windows) {
        ("PATH", "oci.dll")
    } else if cfg!(target_os = "macos") {
        ("DYLD_LIBRARY_PATH", "libclntsh.dylib")
    } else {
        ("LD_LIBRARY_PATH", "libclntsh.so")
    };
    if let Some(client) = std::env::var_os(var).and_then(|p| std::env::split_paths(&p).find(|d| d.join(lib).is_file())) {
        dirs.push(client.join("network").join("admin"));
        if let Some(parent) = client.parent() {
            dirs.push(parent.join("network").join("admin"));
        }
    }
    dirs
}

/// TNS 별칭을 Oracle Client 에 넘기기 전에 기본 위치의 설정 파일을 확인한다.
/// 별칭을 못 찾으면 Oracle Client 는 그 이름을 호스트로 보고(EZCONNECT) 한참 접속을 시도한 뒤에야 ORA-12154 를 낸다.
/// - 클라이언트 위치를 모르면(dirs 가 비면) 확인하지 않는다: 클라이언트가 없다는 오류(DPI-1047)를 그대로 보여 준다
/// - 처음 발견한 tnsnames.ora 에 별칭이 없으면 바로 오류. 같은 폴더에 sqlnet.ora 가 있으면(LDAP·기본 도메인 등) 클라이언트에 맡긴다
/// - 어느 폴더에도 tnsnames.ora 와 sqlnet.ora 가 없으면 바로 오류
fn check_default_tns_alias(dirs: &[std::path::PathBuf], alias: &str) -> Result<(), DbError> {
    if dirs.is_empty() {
        return Ok(());
    }
    for dir in dirs {
        let has_sqlnet = dir.join("sqlnet.ora").is_file();
        if dir.join("tnsnames.ora").is_file() {
            if has_sqlnet {
                return Ok(());
            }
            return resolve_tns_alias(&dir.to_string_lossy(), alias).map(|_| ());
        }
        if has_sqlnet {
            return Ok(());
        }
    }
    let looked = dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ");
    Err(DbError::ConnectionError(format!(
        "TNS alias '{alias}': tnsnames.ora not found (looked in: {looked}). \
         Set TNS_ADMIN or choose the tnsnames.ora file in the connection settings"
    )))
}

/// tnsnames.ora 위치: 디렉터리면 그 안의 tnsnames.ora, 아니면 파일 경로 그대로
fn tnsnames_path(location: &str) -> std::path::PathBuf {
    let p = std::path::PathBuf::from(location.trim().trim_matches('"'));
    if p.is_dir() {
        p.join("tnsnames.ora")
    } else {
        p
    }
}

/// 따옴표 밖의 공백을 지운다 (여러 줄로 쓴 기술자를 한 줄로)
fn compact_descriptor(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quoted = false;
    for c in s.chars() {
        if c == '"' {
            quoted = !quoted;
        }
        if quoted || !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// tnsnames.ora 내용 → `(이름들, 값)` 목록. 값은 `(DESCRIPTION=...)` 기술자(공백 제거) 또는 `IFILE=경로` 같은 한 줄 값
pub fn parse_tnsnames(text: &str) -> Vec<(Vec<String>, String)> {
    // '#' 주석 제거 (따옴표 안은 유지)
    let mut clean = String::with_capacity(text.len());
    for line in text.lines() {
        let mut quoted = false;
        for c in line.chars() {
            if c == '"' {
                quoted = !quoted;
            }
            if c == '#' && !quoted {
                break;
            }
            clean.push(c);
        }
        clean.push('\n');
    }

    let chars: Vec<char> = clean.chars().collect();
    let len = chars.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < len {
        // 이름 부분: '=' 까지 (그 전에 괄호가 나오면 깨진 항목이므로 건너뜀)
        let start = i;
        while i < len && !matches!(chars[i], '=' | '(' | ')') {
            i += 1;
        }
        if i >= len {
            break;
        }
        if chars[i] != '=' {
            i += 1;
            continue;
        }
        let names: Vec<String> = chars[start..i]
            .iter()
            .collect::<String>()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        i += 1;
        while i < len && chars[i].is_whitespace() {
            i += 1;
        }
        let value = if i < len && chars[i] == '(' {
            let s = i;
            let mut depth = 0i32;
            let mut quoted = false;
            while i < len {
                let c = chars[i];
                i += 1;
                if c == '"' {
                    quoted = !quoted;
                } else if !quoted && c == '(' {
                    depth += 1;
                } else if !quoted && c == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            compact_descriptor(&chars[s..i].iter().collect::<String>())
        } else {
            let s = i;
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            chars[s..i].iter().collect::<String>().trim().to_string()
        };
        if !names.is_empty() {
            out.push((names, value));
        }
    }
    out
}

/// tnsnames.ora 파일(IFILE 포함)을 읽어 `(별칭, 기술자)` 목록을 만든다
fn load_tnsnames(path: &std::path::Path, out: &mut Vec<(String, String)>, depth: u8) -> Result<(), DbError> {
    if depth > 8 {
        return Err(DbError::ConnectionError(format!("tnsnames.ora IFILE nesting is too deep: {}", path.display())));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| DbError::ConnectionError(format!("cannot read tnsnames.ora '{}': {e}", path.display())))?;
    for (names, value) in parse_tnsnames(&String::from_utf8_lossy(&bytes)) {
        if names.len() == 1 && names[0].eq_ignore_ascii_case("IFILE") {
            let inc = std::path::PathBuf::from(value.trim_matches('"'));
            let inc = match (inc.is_relative(), path.parent()) {
                (true, Some(dir)) => dir.join(inc),
                _ => inc,
            };
            load_tnsnames(&inc, out, depth + 1)?;
        } else if value.starts_with('(') {
            out.extend(names.into_iter().map(|n| (n, value.clone())));
        }
    }
    Ok(())
}

/// tnsnames.ora 위치(파일 또는 디렉터리)에서 별칭을 찾아 연결 기술자를 돌려준다.
/// 대소문자는 무시하고, 정확히 같은 이름이 없으면 도메인을 뗀 이름(`ORCL` ↔ `ORCL.WORLD`)이 하나뿐일 때 그것을 쓴다.
pub fn resolve_tns_alias(location: &str, alias: &str) -> Result<String, DbError> {
    let path = tnsnames_path(location);
    let mut entries = Vec::new();
    load_tnsnames(&path, &mut entries, 0)?;

    if let Some((_, d)) = entries.iter().find(|(n, _)| n.eq_ignore_ascii_case(alias)) {
        return Ok(d.clone());
    }
    let base = |s: &str| s.split('.').next().unwrap_or(s).to_ascii_uppercase();
    let hits: Vec<_> = entries.iter().filter(|(n, _)| base(n) == base(alias)).collect();
    if hits.len() == 1 {
        return Ok(hits[0].1.clone());
    }

    let shown = entries.iter().take(20).map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
    Err(DbError::ConnectionError(format!(
        "TNS alias '{alias}' not found in {} (available: {})",
        path.display(),
        if shown.is_empty() { "none" } else { &shown }
    )))
}

/// PL/SQL 프로그램 단위를 만드는 문장인지 (`CREATE [OR REPLACE] [[NON]EDITIONABLE] PROCEDURE|FUNCTION|PACKAGE|TRIGGER|TYPE ...`)
pub fn is_plsql_unit(sql: &str) -> bool {
    let words: Vec<String> = sql.split_whitespace().take(6).map(|w| w.to_ascii_lowercase()).collect();
    let mut i = 0;
    if words.get(i).map(String::as_str) != Some("create") {
        return false;
    }
    i += 1;
    if words.get(i).map(String::as_str) == Some("or") && words.get(i + 1).map(String::as_str) == Some("replace") {
        i += 2;
    }
    if matches!(words.get(i).map(String::as_str), Some("editionable" | "noneditionable")) {
        i += 1;
    }
    matches!(
        words.get(i).map(String::as_str),
        Some("procedure" | "function" | "package" | "trigger" | "type" | "library")
    ) || words.get(i).is_some_and(|w| w.starts_with("procedure") || w.starts_with("function"))
}

/// Oracle 은 문장 끝의 `;` 를 허용하지 않는다(ORA-00933). 단, PL/SQL 블록(`END;`)과
/// 프로그램 단위 정의(`CREATE ... PROCEDURE` 등)는 유지하고, SQL*Plus 식 마지막 `/` 줄만 뗀다.
pub fn normalize_oracle_sql(sql: &str) -> String {
    let mut t = sql.trim();
    // 마지막 줄이 `/` 만 있으면 SQL*Plus 실행 표시이므로 제거
    if let Some(head) = t.strip_suffix('/') {
        if head.ends_with('\n') || head.ends_with("\r\n") {
            t = head.trim_end();
        }
    }
    let lower = t.to_ascii_lowercase();
    let plsql = lower.starts_with("begin") || lower.starts_with("declare") || lower.ends_with("end;") || is_plsql_unit(t);
    if plsql {
        return t.to_string();
    }
    t.trim_end_matches(|c: char| c == ';' || c.is_whitespace()).to_string()
}

#[cfg(not(feature = "oracle"))]
fn disabled() -> DbError {
    DbError::UnsupportedDriver(
        "this build does not include Oracle support. Build with `cargo build --features oracle` and \
         add Oracle Instant Client (oci.dll / libclntsh.so) to PATH."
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
        let breaker = native::breaker_of(&conn)?;
        Ok(Box::new(native::NativeOracleConnection { conn, auto_commit: true, in_transaction: false, breaker }))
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
    use crate::util::{double_value, oracle_number, single_value, text_or_json};
    use async_trait::async_trait;
    use db_core::{
        AbandonedStatement, BoundValue, BufferedCursor, CancelHandle, ColumnMeta, ColumnType, DataValue, DbConnection, DbError, QueryResult, RowCursor,
        PackageMeta, RoutineMeta, RoutineParam, RowData, SchemaProvider, SequenceMeta, SynonymMeta, TableMeta,
    };
    use std::collections::HashMap;
    use oracle::sql_type::OracleType;
    use oracle::Connection;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
    use std::time::Instant;
    use tokio::task;
    use tokio_util::sync::CancellationToken;

    /// 사전(딕셔너리) 조회가 한 번 왕복할 때 받는 행 수. 드라이버 기본값은 100 이라
    /// 컬럼이 수만 개인 스키마를 캐시하면 왕복이 수백 번 생기고, 지연이 큰 망에서는 캐시 적재 시간을 넘긴다
    const DICT_FETCH_ROWS: u32 = 1000;
    /// 일반 조회(전체 결과를 한 번에 받는 경우)의 왕복당 행 수. 커서와 같은 값
    const QUERY_FETCH_ROWS: u32 = 500;

    /// 왕복당 행 수를 늘린 `query_as`
    trait DictQuery {
        fn dict_query_as<T: oracle::RowValue>(&self, sql: &str, params: &[&dyn oracle::sql_type::ToSql]) -> oracle::Result<oracle::ResultSet<'static, T>>;
    }

    impl DictQuery for Connection {
        fn dict_query_as<T: oracle::RowValue>(&self, sql: &str, params: &[&dyn oracle::sql_type::ToSql]) -> oracle::Result<oracle::ResultSet<'static, T>> {
            self.statement(sql).fetch_array_size(DICT_FETCH_ROWS).prefetch_rows(DICT_FETCH_ROWS).build()?.into_result_set(params)
        }
    }

    /// 바인드 값 (스레드로 넘기기 위해 소유한 값). 문자열 계열은 VARCHAR2 로 보내고 Oracle 이 컬럼 타입으로 바꾼다
    /// (날짜는 생성기가 TO_TIMESTAMP(:n, 형식) 으로 감싼다)
    enum OraParam {
        Null,
        Int(i64),
        Float(f64),
        /// NUMBER 에 담기지 않는 실수 (1e300, 1e-300)
        Double(BinaryDouble),
        Text(String),
        Bytes(Vec<u8>),
    }

    /// BINARY_DOUBLE 로 보내는 실수. 드라이버는 f64 를 NUMBER 로 보내서 그 범위를 넘으면 실패한다.
    /// 모든 실수를 이렇게 보내면 NUMBER 컬럼과 근삿값으로 비교하므로 범위를 넘는 값에만 쓴다
    struct BinaryDouble(f64);

    impl oracle::sql_type::ToSql for BinaryDouble {
        fn oratype(&self, _conn: &Connection) -> oracle::Result<OracleType> {
            Ok(OracleType::BinaryDouble)
        }
        fn to_sql(&self, val: &mut oracle::SqlValue) -> oracle::Result<()> {
            self.0.to_sql(val)
        }
    }

    impl OraParam {
        fn from(v: &DataValue) -> Self {
            match v {
                DataValue::Null => OraParam::Null,
                DataValue::Bool(b) => OraParam::Int(*b as i64),
                DataValue::Int(n) => OraParam::Int(*n),
                DataValue::UInt(n) => OraParam::Text(n.to_string()),
                DataValue::Float(f) if db_core::literal::plain_number(*f, db_core::DatabaseKind::Oracle).is_none() => OraParam::Double(BinaryDouble(*f)),
                DataValue::Float(f) => OraParam::Float(*f),
                DataValue::Text(s) | DataValue::DateTime(s) => OraParam::Text(s.clone()),
                DataValue::Json(j) => OraParam::Text(j.to_string()),
                DataValue::Bytes(b) => OraParam::Bytes(b.clone()),
            }
        }

        fn as_sql(&self) -> &dyn oracle::sql_type::ToSql {
            const NULL: Option<String> = None;
            match self {
                OraParam::Null => &NULL,
                OraParam::Int(n) => n,
                OraParam::Float(f) => f,
                OraParam::Double(f) => f,
                OraParam::Text(s) => s,
                OraParam::Bytes(b) => b,
            }
        }
    }

    /// 연결은 가변 설정(autocommit)과 커서 스레드 공유가 필요해서 Arc 로 보관한다.
    /// - exec: 한 연결에서 문장을 한 번에 하나씩만 실행하게 한다
    /// - conn: 실행은 읽기 잠금(&Connection)으로, autocommit 변경만 쓰기 잠금으로 쓴다.
    ///   그래서 문장이 실행되는 동안에도 다른 스레드가 읽기 잠금으로 break_execution(취소)을 부를 수 있다
    ///   (oracle::Connection 은 Sync 이고 dpiConn_breakExecution 은 실행 중인 다른 스레드에 쓰도록 만들어졌다)
    /// - ending: 문장이 끝나 커밋하거나 되돌리는 중이다. 이때 취소(break)를 보내면 그 커밋이나 롤백이 멈춘다
    /// - committing: 취소되지 않은 것을 확인하고 커밋을 보냈다
    /// - all_rolled_back: 취소한 문장이 스스로 트랜잭션을 끝내서 남은 변경을 모두 롤백했다
    pub struct OracleShared {
        exec: Mutex<()>,
        conn: RwLock<Connection>,
        ending: AtomicBool,
        committing: AtomicBool,
        all_rolled_back: AtomicBool,
    }
    pub type SharedConn = Arc<OracleShared>;

    /// 실행용 잠금: exec + 읽기 잠금
    pub struct ConnGuard<'a> {
        _exec: MutexGuard<'a, ()>,
        conn: RwLockReadGuard<'a, Connection>,
    }
    impl std::ops::Deref for ConnGuard<'_> {
        type Target = Connection;
        fn deref(&self) -> &Connection {
            &self.conn
        }
    }

    /// autocommit 변경용 잠금: exec + 쓰기 잠금
    pub struct ConnGuardMut<'a> {
        _exec: MutexGuard<'a, ()>,
        conn: RwLockWriteGuard<'a, Connection>,
    }
    impl std::ops::Deref for ConnGuardMut<'_> {
        type Target = Connection;
        fn deref(&self) -> &Connection {
            &self.conn
        }
    }
    impl std::ops::DerefMut for ConnGuardMut<'_> {
        fn deref_mut(&mut self) -> &mut Connection {
            &mut self.conn
        }
    }

    fn qerr(e: oracle::Error) -> DbError {
        DbError::QueryError(e.to_string())
    }

    fn lock(conn: &SharedConn) -> Result<ConnGuard<'_>, DbError> {
        let exec = conn.exec.lock().map_err(|e| DbError::Other(e.to_string()))?;
        conn.ending.store(false, SeqCst);
        let c = conn.conn.read().map_err(|e| DbError::Other(e.to_string()))?;
        Ok(ConnGuard { _exec: exec, conn: c })
    }

    fn lock_mut(conn: &SharedConn) -> Result<ConnGuardMut<'_>, DbError> {
        let exec = conn.exec.lock().map_err(|e| DbError::Other(e.to_string()))?;
        conn.ending.store(false, SeqCst);
        let c = conn.conn.write().map_err(|e| DbError::Other(e.to_string()))?;
        Ok(ConnGuardMut { _exec: exec, conn: c })
    }

    pub async fn open(url: &str) -> Result<SharedConn, DbError> {
        let target = parse_oracle_url(url)?;
        task::spawn_blocking(move || {
            let connect_string = target.resolved_connect_string()?;
            let mut conn = Connection::connect(&target.user, &target.password, &connect_string)
                .map_err(|e| DbError::ConnectionError(format!("Oracle connection failed: {e}")))?;
            // 콘솔은 Auto-Commit 이 기본 (명시적 트랜잭션은 begin_transaction 에서 해제)
            conn.set_autocommit(true);
            let flag = || AtomicBool::new(false);
            Ok::<_, DbError>(Arc::new(OracleShared {
                exec: Mutex::new(()),
                conn: RwLock::new(conn),
                ending: flag(),
                committing: flag(),
                all_rolled_back: flag(),
            }))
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
            OracleType::Json => ColumnType::Json,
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

    fn convert_row(row: &oracle::Row) -> Result<RowData, DbError> {
        let mut values = Vec::with_capacity(row.sql_values().len());
        for (sv, info) in row.sql_values().iter().zip(row.column_info()) {
            if sv.is_null().map_err(qerr)? {
                values.push(DataValue::Null);
                continue;
            }
            let value = match info.oracle_type() {
                // 문자열로 읽어 정밀도 손실을 막는다. FLOAT(p)·REAL·DOUBLE PRECISION 도 서버는 NUMBER 로 저장하므로 f64 에 다 담기지 않는다
                OracleType::Number(_, _) | OracleType::Float(_) | OracleType::Int64 | OracleType::UInt64 => oracle_number(sv.get().map_err(qerr)?),
                OracleType::BinaryFloat => single_value(sv.get::<f32>().map_err(qerr)?),
                OracleType::BinaryDouble => double_value(sv.get::<f64>().map_err(qerr)?),
                OracleType::Boolean => DataValue::Bool(sv.get::<bool>().map_err(qerr)?),
                OracleType::Raw(_) | OracleType::BLOB | OracleType::LongRaw => {
                    DataValue::Bytes(sv.get::<Vec<u8>>().map_err(qerr)?)
                }
                OracleType::Date
                | OracleType::Timestamp(_)
                | OracleType::TimestampTZ(_)
                | OracleType::TimestampLTZ(_) => DataValue::DateTime(sv.get::<String>().map_err(qerr)?),
                // 고유 JSON 타입만 JSON 값으로. 문자열 컬럼은 JSON 모양이어도 원문 그대로 (줄바꿈·키 순서 유지)
                OracleType::Json => text_or_json(sv.get::<String>().map_err(qerr)?),
                _ => DataValue::Text(sv.get::<String>().map_err(qerr)?),
            };
            values.push(value);
        }
        Ok(RowData { values })
    }

    // ------------------------------------------------------------------ 연결

    pub struct NativeOracleConnection {
        pub conn: SharedConn,
        /// 세션의 기본 커밋 모드. commit/rollback 뒤 이 값으로 되돌린다 (false = 수동 커밋 모드)
        pub auto_commit: bool,
        /// begin_transaction 으로 연 트랜잭션 안인지
        pub in_transaction: bool,
        /// 실행 중인 문장을 멈추는 데 쓰는 같은 세션의 복제본 (실행 중에는 conn 이 잠겨 있으므로 따로 둔다)
        pub breaker: Arc<OracleCancel>,
    }

    /// Oracle 취소: OCIBreak 로 실행 중인 문장을 멈춘다 (ORA-01013). 세션은 그대로 쓸 수 있다.
    /// 실행 잠금(exec)은 잡지 않고 읽기 잠금만 잡으므로 실행 중에도 부를 수 있다
    pub struct OracleCancel(SharedConn);

    pub fn breaker_of(conn: &SharedConn) -> Result<Arc<OracleCancel>, DbError> {
        Ok(Arc::new(OracleCancel(Arc::clone(conn))))
    }

    #[async_trait]
    impl CancelHandle for OracleCancel {
        async fn cancel(&self) -> Result<(), DbError> {
            let shared = Arc::clone(&self.0);
            task::spawn_blocking(move || {
                let c = shared.conn.read().map_err(|e| DbError::Other(e.to_string()))?;
                if shared.ending.load(SeqCst) {
                    return Ok(());
                }
                c.break_execution().map_err(|e| DbError::QueryError(format!("cancel request failed: {e}")))
            })
            .await
            .map_err(|e| DbError::QueryError(e.to_string()))?
        }

        fn is_committing(&self) -> bool {
            self.0.committing.load(SeqCst)
        }
    }

    fn run_query(conn: &Connection, sql: &str) -> Result<QueryResult, DbError> {
        let start = Instant::now();
        let sql = normalize_oracle_sql(sql);
        let mut stmt = conn.statement(&sql).fetch_array_size(QUERY_FETCH_ROWS).prefetch_rows(QUERY_FETCH_ROWS).build().map_err(qerr)?;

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
                ..Default::default()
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
                ..Default::default()
            })
        }
    }

    /// 다른 세션의 잠금을 한 번에 기다리는 시간(초). 취소를 기다리는 시간(CANCEL_WAIT)보다 짧아야 한다
    const LOCK_WAIT_STEP: u64 = 3;

    /// 잠금을 짧게 나눠 기다리며 실행한다. 서버가 잠금을 기다리는 동안에는 취소(break)를 알아차리지 못할 수 있어서,
    /// 한 번에 기다리면 취소한 뒤에도 먼저 잠근 행이 남는다. 다시 기다리기 전에 그때까지 잠근 행을 푼다
    fn run_waiting_in_steps(conn: &Connection, sql: &str, token: &CancellationToken) -> Result<QueryResult, DbError> {
        let sql = normalize_oracle_sql(sql);
        let Some((head, limit)) = db_core::oracle_lock_wait(&sql) else { return run_query(conn, &sql) };
        let start = Instant::now();
        let mut left = limit;
        loop {
            let step = left.map_or(LOCK_WAIT_STEP, |s| s.min(LOCK_WAIT_STEP));
            // 줄을 바꿔 붙인다: 문장이 `--` 주석으로 끝날 수 있다
            let result = run_query(conn, &format!("{head}\nWAIT {step}"));
            left = left.map(|s| s - step);
            match result {
                // 기다리는 시간이 지났다: ORA-30006, 최근 버전은 NOWAIT 와 같은 ORA-00054
                Err(e) if left != Some(0) && !token.is_cancelled() && ["ORA-30006", "ORA-00054"].iter().any(|c| e.to_string().contains(c)) => conn.rollback().map_err(qerr)?,
                Ok(mut r) => {
                    r.execution_time_ms = start.elapsed().as_millis() as u64;
                    return Ok(r);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// 롤백한다. 먼저 보낸 취소(break)가 롤백을 멈출 수 있으므로(ORA-01013) 몇 번 더 시도한다
    fn end_with(run: impl Fn() -> oracle::Result<()>) -> oracle::Result<()> {
        let mut result = run();
        for _ in 0..5 {
            match &result {
                Err(e) if e.to_string().contains("ORA-01013") => result = run(),
                _ => break,
            }
        }
        result
    }

    /// 수동 커밋에서 취소한 문장만 되돌릴 자리
    const CANCEL_SAVEPOINT: &str = "dbtool_cancel";

    fn set_cancel_savepoint(conn: &Connection) -> Result<(), DbError> {
        conn.execute(&format!("SAVEPOINT {CANCEL_SAVEPOINT}"), &[]).map(|_| ()).map_err(qerr)
    }

    /// 수동 커밋에서 취소한 문장의 변경과 잠금만 되돌리고, 알릴 오류를 돌려준다.
    /// ORA-01013 으로 끝난 문장도 서버에서는 끝까지 실행되어 변경이 트랜잭션에 남아 있을 수 있다
    fn undo_cancelled(shared: &OracleShared, conn: &Connection) -> DbError {
        shared.ending.store(true, SeqCst);
        match end_with(|| conn.execute(&format!("ROLLBACK TO SAVEPOINT {CANCEL_SAVEPOINT}"), &[]).map(|_| ())) {
            Ok(()) => DbError::Cancelled,
            // 세이브포인트가 없다: 문장이 스스로 커밋하거나 롤백했으므로 지금 남은 변경은 그 뒤에 그 문장이 한 것이다
            Err(e) if e.to_string().contains("ORA-01086") => {
                let _ = end_with(|| conn.rollback());
                shared.all_rolled_back.store(true, SeqCst);
                DbError::Cancelled
            }
            Err(e) => DbError::CancelledWithNote(format!("Its changes could not be undone ({e}): roll back the transaction")),
        }
    }

    /// 데이터나 잠금을 바꾸는 문장을 실행하고 끝맺는다. 취소한 문장은 나중에라도 반영되지 않는다.
    ///
    /// 서버는 다른 세션의 잠금을 기다리는 동안 취소(break)를 알아차리지 못하고, 잠금이 풀리면 문장을 끝까지 실행한다.
    /// 그래서 실행과 커밋을 나누고(실행과 함께 커밋하는 OCI 자동 커밋을 쓰지 않는다), 끝난 뒤 취소됐는지 보고 정한다.
    /// - 자동 커밋: 취소되지 않았으면 커밋, 취소됐거나 실패했으면 롤백
    /// - 수동 커밋: 취소됐으면 세이브포인트로 그 문장만 되돌린다. 그 전의 변경은 남는다
    ///
    /// 부른 쪽이 기다리기를 그만둔 뒤에도 이 스레드가 연결을 쥐고 끝까지 처리한다 (exec 잠금을 계속 쥔다)
    fn run_and_end<T>(shared: &SharedConn, sql: &str, token: &CancellationToken, work: impl FnOnce(&Connection) -> Result<T, DbError>) -> Result<T, DbError> {
        let mut guard = lock_mut(shared)?;
        if token.is_cancelled() {
            return Err(DbError::Cancelled);
        }
        let auto = guard.autocommit();
        guard.set_autocommit(false);
        // 실행하는 동안은 읽기 잠금만 쥐어 취소(break)를 받을 수 있게 한다
        let ConnGuardMut { _exec: exec, conn } = guard;
        drop(conn);
        let conn = shared.conn.read().map_err(|e| DbError::Other(e.to_string()))?;
        if !auto {
            let undoable = db_core::oracle_undoable(sql);
            if undoable {
                set_cancel_savepoint(&conn)?;
            }
            let result = work(&conn);
            return if undoable && token.is_cancelled() { Err(undo_cancelled(shared, &conn)) } else { result };
        }
        let result = work(&conn);
        shared.ending.store(true, SeqCst);
        // 순서가 중요하다: 표시를 먼저 하고 취소를 확인해야, 취소를 기다리는 쪽이 "커밋 전"이라고 보면 여기서도 반드시 취소를 본다
        shared.committing.store(true, SeqCst);
        let result = match result {
            Ok(v) if !token.is_cancelled() => conn.commit().map(|_| v).map_err(|e| match conn.rollback() {
                // 서버가 답했으므로 커밋되지 않은 것이 확실하다 (지연된 제약 조건 위반 등)
                Ok(()) => qerr(e),
                Err(_) => DbError::CommitUnknown(e.to_string()),
            }),
            other => {
                shared.committing.store(false, SeqCst);
                let _ = end_with(|| conn.rollback());
                Err(other.err().unwrap_or(DbError::Cancelled))
            }
        };
        shared.committing.store(false, SeqCst);
        drop(conn);
        shared.conn.write().map_err(|e| DbError::Other(e.to_string()))?.set_autocommit(true);
        drop(exec);
        result
    }

    /// 결과를 한 번에 읽는 실행. 조회는 그대로 실행하고, 데이터나 잠금을 바꾸는 문장은 `run_and_end` 로 끝맺는다.
    ///
    /// 자동 커밋의 `SELECT ... FOR UPDATE` 도 행을 모두 읽은 뒤 커밋한다: 그 커서는 커밋하면 더 읽을 수 없고(ORA-01002),
    /// 다음 페이지를 기다리는 동안 잠금을 쥐고 있을 수도 없다
    fn run_whole(shared: &SharedConn, sql: &str, token: &CancellationToken) -> Result<QueryResult, DbError> {
        let locking = db_core::is_oracle_locking_select(sql);
        if db_core::is_query_sql(sql) && !locking {
            return run_query(&*lock(shared)?, sql);
        }
        run_and_end(shared, sql, token, |conn| if locking { run_waiting_in_steps(conn, sql, token) } else { run_query(conn, sql) })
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
        fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
            Some(self.breaker.clone())
        }

        fn abandoned_statement(&self) -> AbandonedStatement {
            // 문장을 실행하는 스레드는 끝맺을 때까지 exec 잠금을 쥔다
            if matches!(self.conn.exec.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
                AbandonedStatement::Running
            } else if self.conn.all_rolled_back.swap(false, SeqCst) {
                AbandonedStatement::AllRolledBack
            } else {
                AbandonedStatement::Undone
            }
        }

        async fn execute_query(
            &mut self,
            sql: &str,
            _params: &[BoundValue],
            cancel_token: CancellationToken,
        ) -> Result<QueryResult, DbError> {
            let sql = sql.to_string();
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || run_whole(&conn, &sql, &cancel_token))
                .await
                .map_err(|e| DbError::QueryError(e.to_string()))?
        }

        async fn open_cursor(
            &mut self,
            sql: &str,
            _params: &[BoundValue],
            cancel_token: CancellationToken,
        ) -> Result<Box<dyn RowCursor>, DbError> {
            let sql = normalize_oracle_sql(sql);
            // 잠금을 쥔 채로 나눠 읽는 것은 수동 커밋의 FOR UPDATE 뿐이다
            let locking = db_core::is_oracle_locking_select(&sql);
            if !db_core::is_query_sql(&sql) || locking && self.auto_commit {
                return Ok(Box::new(BufferedCursor::from_result(self.execute_query(&sql, &[], cancel_token).await?)));
            }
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
                let mut stmt = match guard.statement(&sql).fetch_array_size(QUERY_FETCH_ROWS).build() {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(qerr(e)));
                        return;
                    }
                };

                // 취소하면 이 문장이 잡은 잠금만 푼다 (`run_and_end` 의 수동 커밋과 같다)
                if locking {
                    if let Err(e) = set_cancel_savepoint(&guard) {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                }
                let rs = stmt.query(&[]);
                if locking && cancel_token.is_cancelled() {
                    drop(rs);
                    let _ = init_tx.send(Err(undo_cancelled(&conn, &guard)));
                    return;
                }
                let rs = match rs {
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
            params: &[BoundValue],
            cancel_token: CancellationToken,
        ) -> Result<u64, DbError> {
            let sql = normalize_oracle_sql(sql);
            let conn = Arc::clone(&self.conn);
            let values: Vec<OraParam> = params.iter().map(|p| OraParam::from(&p.value)).collect();
            // 열린 트랜잭션 안(그리드 적용 등)이면 끝맺음은 부른 쪽이 한다: 문장마다 세이브포인트를 두지 않는다
            let in_transaction = !self.auto_commit || self.in_transaction;
            task::spawn_blocking(move || {
                let work = |conn: &Connection| {
                    // 바인드 변수 (:1, :2 ...): 문장 캐시로 같은 문장은 커서를 재사용한다
                    let mut stmt = conn.statement(&sql).build().map_err(qerr)?;
                    let refs: Vec<&dyn oracle::sql_type::ToSql> = values.iter().map(OraParam::as_sql).collect();
                    stmt.execute(&refs).map_err(qerr)?;
                    stmt.row_count().map_err(qerr)
                };
                if !in_transaction {
                    return run_and_end(&conn, &sql, &cancel_token, work);
                }
                let guard = lock(&conn)?;
                // 앞 문장을 기다리는 동안 취소된 문장은 시작하지 않는다
                if cancel_token.is_cancelled() {
                    return Err(DbError::Cancelled);
                }
                work(&guard)
            })
            .await
            .map_err(|e| DbError::QueryError(e.to_string()))?
        }

        async fn begin_transaction(&mut self) -> Result<(), DbError> {
            self.in_transaction = true;
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                lock_mut(&conn)?.set_autocommit(false);
                Ok(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?
        }

        async fn commit(&mut self) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            let auto_commit = self.auto_commit;
            let ended = task::spawn_blocking(move || {
                let mut guard = lock_mut(&conn)?;
                guard.commit().map_err(|e| DbError::TransactionError(e.to_string()))?;
                guard.set_autocommit(auto_commit);
                Ok(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?;
            self.in_transaction &= ended.is_err();
            ended
        }

        async fn rollback(&mut self) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            let auto_commit = self.auto_commit;
            let ended = task::spawn_blocking(move || {
                let mut guard = lock_mut(&conn)?;
                guard.rollback().map_err(|e| DbError::TransactionError(e.to_string()))?;
                guard.set_autocommit(auto_commit);
                Ok(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))?;
            self.in_transaction &= ended.is_err();
            ended
        }

        async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError> {
            let conn = Arc::clone(&self.conn);
            task::spawn_blocking(move || {
                lock_mut(&conn)?.set_autocommit(on);
                Ok::<_, DbError>(())
            })
            .await
            .map_err(|e| DbError::TransactionError(e.to_string()))??;
            self.auto_commit = on;
            Ok(())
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
                    .dict_query_as::<(String,)>(modern, &[])
                    .or_else(|_| guard.dict_query_as::<(String,)>(legacy, &[]))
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
                    .dict_query_as::<(String, String, Option<String>)>(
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
                    .dict_query_as::<(String, String, Option<i64>, Option<i64>, Option<i64>, String, Option<String>)>(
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

        /// 독립 프로시저/함수 (패키지 안의 서브프로그램은 제외)
        async fn get_routines(&mut self, schema: &str) -> Result<Vec<RoutineMeta>, DbError> {
            let conn = Arc::clone(&self.conn);
            let schema = schema.to_string();
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let rows = guard
                    .dict_query_as::<(String, String, String, Option<String>)>(
                        "SELECT object_name, object_type, status, TO_CHAR(last_ddl_time, 'YYYY-MM-DD\"T\"HH24:MI:SS') \
                           FROM all_objects \
                          WHERE owner = :1 AND object_type IN ('PROCEDURE', 'FUNCTION') \
                          ORDER BY object_name",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut objects = Vec::new();
                for r in rows {
                    objects.push(r.map_err(schema_err)?);
                }

                // 파라미터는 한 번에 읽는다. DEFAULTED 가 없는 구버전은 기본값 정보 없이
                type ArgRow = (String, Option<String>, i64, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>);
                let args_sql = |defaulted: &str| {
                    format!(
                        "SELECT object_name, argument_name, position, data_type, in_out, type_owner, type_name, {defaulted} \
                           FROM all_arguments \
                          WHERE owner = :1 AND package_name IS NULL AND data_level = 0 \
                          ORDER BY object_name, sequence"
                    )
                };
                let arg_rows = guard
                    .dict_query_as::<ArgRow>(&args_sql("defaulted"), &[&schema])
                    .or_else(|_| guard.dict_query_as::<ArgRow>(&args_sql("'N'"), &[&schema]))
                    .map_err(schema_err)?;
                let mut params: HashMap<String, Vec<RoutineParam>> = HashMap::new();
                for r in arg_rows {
                    let (object, arg, position, data_type, in_out, type_owner, type_name, defaulted) = r.map_err(schema_err)?;
                    // 인자가 없는 프로시저는 이름/타입이 빈 행 하나가 있다
                    if arg.is_none() && position != 0 {
                        continue;
                    }
                    let data_type = match (type_owner, type_name) {
                        (Some(o), Some(n)) => format!("{o}.{n}"),
                        (None, Some(n)) => n,
                        _ => data_type.unwrap_or_default(),
                    };
                    params.entry(object).or_default().push(RoutineParam {
                        name: arg.unwrap_or_default(),
                        data_type,
                        mode: if position == 0 { "RETURN".to_string() } else { in_out.unwrap_or_else(|| "IN".to_string()) },
                        has_default: defaulted.as_deref() == Some("Y"),
                    });
                }

                Ok(objects
                    .into_iter()
                    .map(|(name, kind, status, last_ddl)| RoutineMeta {
                        last_ddl,
                        params: Some(params.remove(&name).unwrap_or_default()),
                        schema: schema.clone(),
                        name,
                        is_function: kind == "FUNCTION",
                        valid: status == "VALID",
                    })
                    .collect())
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        /// DBMS_METADATA 로 `CREATE OR REPLACE ... "OWNER"."NAME"` 를 만들고, 권한이 없으면 ALL_SOURCE 로 대신한다.
        /// 끝에는 SQL*Plus 식 `/` 줄을 붙인다 (스크립트 실행 시 문장 경계).
        /// Oracle 이름 해석 순서: 자기 스키마 오브젝트 → 자기(개인) 시노님 → 공용 시노님. 시노님 체인은 5단계까지
        async fn resolve_synonym(&mut self, name: &str) -> Result<Option<(String, String)>, DbError> {
            let conn = Arc::clone(&self.conn);
            let name = name.to_string();
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let own = guard
                    .query_row_as::<(i64,)>(
                        "SELECT COUNT(*) FROM user_objects WHERE object_name = :1 AND object_type IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW')",
                        &[&name],
                    )
                    .map_err(schema_err)?
                    .0;
                if own > 0 {
                    return Ok(None);
                }
                let first = guard
                    .dict_query_as::<(String, String)>(
                        "SELECT table_owner, table_name FROM all_synonyms                           WHERE synonym_name = :1 AND owner IN (USER, 'PUBLIC') AND db_link IS NULL                           ORDER BY CASE WHEN owner = 'PUBLIC' THEN 1 ELSE 0 END",
                        &[&name],
                    )
                    .map_err(schema_err)?
                    .next()
                    .transpose()
                    .map_err(schema_err)?;
                let Some(mut target) = first else { return Ok(None) };
                for _ in 0..5 {
                    let next = guard
                        .dict_query_as::<(String, String)>(
                            "SELECT table_owner, table_name FROM all_synonyms WHERE owner = :1 AND synonym_name = :2 AND db_link IS NULL",
                            &[&target.0, &target.1],
                        )
                        .map_err(schema_err)?
                        .next()
                        .transpose()
                        .map_err(schema_err)?;
                    match next {
                        Some(n) => target = n,
                        None => break,
                    }
                }
                Ok(Some(target))
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        /// ALL_VIEWS.TEXT (LONG). 접속 사용자가 볼 수 있는 뷰만
        async fn get_view_source(&mut self, schema: &str, name: &str) -> Result<String, DbError> {
            let conn = Arc::clone(&self.conn);
            let (schema, name) = (schema.to_string(), name.to_string());
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let text = guard
                    .query_row_as::<(Option<String>,)>("SELECT text FROM all_views WHERE owner = :1 AND view_name = :2", &[&schema, &name])
                    .map_err(schema_err)?
                    .0
                    .unwrap_or_default();
                Ok(format!("CREATE OR REPLACE VIEW {schema}.{name} AS\n{}", text.trim_end()))
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        async fn get_routine_source(&mut self, schema: &str, name: &str, is_function: bool) -> Result<String, DbError> {
            let conn = Arc::clone(&self.conn);
            let (schema, name) = (schema.to_string(), name.to_string());
            let kind = if is_function { "FUNCTION" } else { "PROCEDURE" };
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let ddl = guard
                    .query_row_as::<(Option<String>,)>("SELECT DBMS_METADATA.GET_DDL(:1, :2, :3) FROM dual", &[&kind, &name, &schema])
                    .ok()
                    .and_then(|r| r.0)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let source = match ddl {
                    Some(s) => s,
                    None => {
                        let rows = guard
                            .dict_query_as::<(Option<String>,)>(
                                "SELECT text FROM all_source WHERE owner = :1 AND name = :2 AND type = :3 ORDER BY line",
                                &[&schema, &name, &kind],
                            )
                            .map_err(schema_err)?;
                        let mut text = String::new();
                        for r in rows {
                            text.push_str(&r.map_err(schema_err)?.0.unwrap_or_default());
                        }
                        if text.trim().is_empty() {
                            return Err(DbError::SchemaError(format!(
                                "source of {kind} {schema}.{name} is not available (missing or no privilege)"
                            )));
                        }
                        format!("CREATE OR REPLACE {}", text.trim())
                    }
                };
                Ok(format!("{}\n/\n", source.trim_end().trim_end_matches('/').trim_end()))
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        /// 그 스키마 소유 시노님 + 그 스키마 오브젝트를 가리키는 공용/현재 사용자 시노님 (DB 링크 제외)
        async fn get_synonyms(&mut self, schema: &str) -> Result<Vec<SynonymMeta>, DbError> {
            let conn = Arc::clone(&self.conn);
            let schema = schema.to_string();
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let rows = guard
                    .dict_query_as::<(String, String, Option<String>, String)>(
                        "SELECT owner, synonym_name, table_owner, table_name FROM all_synonyms \
                          WHERE db_link IS NULL \
                            AND (owner = :1 OR (owner IN ('PUBLIC', USER) AND table_owner = :1)) \
                          ORDER BY synonym_name, owner",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut out = Vec::new();
                for r in rows {
                    let (owner, name, target_owner, target_name) = r.map_err(schema_err)?;
                    out.push(SynonymMeta { target_owner: target_owner.unwrap_or_else(|| owner.clone()), owner, name, target_name });
                }
                Ok(out)
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        /// ALL_SEQUENCES. 값은 NUMBER(28) 까지 가므로 문자열로 읽는다 (LAST_NUMBER 는 캐시만큼 앞선 다음 값)
        /// 패키지와 그 서브프로그램 (ALL_PROCEDURES: 패키지 행은 procedure_name 이 NULL)
        async fn get_packages(&mut self, schema: &str) -> Result<Vec<PackageMeta>, DbError> {
            let conn = Arc::clone(&self.conn);
            let schema = schema.to_string();
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let rows = guard
                    .dict_query_as::<(String, Option<String>)>(
                        "SELECT object_name, procedure_name FROM all_procedures                           WHERE owner = :1 AND object_type = 'PACKAGE'                           ORDER BY object_name, subprogram_id",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut out: Vec<PackageMeta> = Vec::new();
                for r in rows {
                    let (name, member) = r.map_err(schema_err)?;
                    if out.last().is_none_or(|p| p.name != name) {
                        out.push(PackageMeta { schema: schema.clone(), name: name.clone(), members: Vec::new() });
                    }
                    if let Some(m) = member {
                        let p = out.last_mut().unwrap();
                        if !p.members.contains(&m) {
                            p.members.push(m);
                        }
                    }
                }
                Ok(out)
            })
            .await
            .map_err(|e| DbError::SchemaError(e.to_string()))?
        }

        async fn get_sequences(&mut self, schema: &str) -> Result<Vec<SequenceMeta>, DbError> {
            let conn = Arc::clone(&self.conn);
            let schema = schema.to_string();
            task::spawn_blocking(move || {
                let guard = lock(&conn)?;
                let rows = guard
                    .dict_query_as::<(String, String, Option<String>, Option<String>, Option<String>, String, Option<String>)>(
                        "SELECT sequence_name, TO_CHAR(increment_by), TO_CHAR(min_value), TO_CHAR(max_value), TO_CHAR(last_number),                                 cycle_flag, TO_CHAR(cache_size)                            FROM all_sequences WHERE sequence_owner = :1 ORDER BY sequence_name",
                        &[&schema],
                    )
                    .map_err(schema_err)?;
                let mut out = Vec::new();
                for r in rows {
                    let (name, increment_by, min_value, max_value, last_value, cycle, cache_size) = r.map_err(schema_err)?;
                    out.push(SequenceMeta { schema: schema.clone(), name, increment_by, min_value, max_value, last_value, cycle: cycle == "Y", cache_size });
                }
                Ok(out)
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
                    .dict_query_as::<(String, String, String, Option<i64>, Option<i64>, Option<i64>, String)>(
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
                    .dict_query_as::<(String, String)>(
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
            .dict_query_as::<(String,)>(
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
    fn tns_alias_with_tns_admin() {
        let t = parse_oracle_url("oracle://scott:tiger@MY_DB?tns_admin=C%3A%5Coracle%5Cnetwork%5Cadmin").unwrap();
        assert_eq!(t.connect_string, "MY_DB");
        assert_eq!(t.tns_admin.as_deref(), Some(r"C:\oracle\network\admin"));
        // 빈 값은 무시, Easy Connect 에는 적용하지 않음
        assert_eq!(parse_oracle_url("oracle://u:p@MY_DB?tns_admin=").unwrap().tns_admin, None);
        assert_eq!(parse_oracle_url("oracle://u:p@h:1521/XE?tns_admin=x").unwrap().tns_admin, None);
        // 지정하지 않으면 별칭 그대로 Oracle Client 에 넘긴다 (기본 위치 확인은 checks_alias_in_default_tns_dirs)
    }

    #[test]
    fn parses_tnsnames_entries() {
        let text = r#"
# comment line
ORCL, ORCL.WORLD =
  (DESCRIPTION =
    (ADDRESS = (PROTOCOL = TCP)(HOST = db1.example.com)(PORT = 1521)) # trailing comment
    (CONNECT_DATA = (SERVICE_NAME = orcl))
  )
dev.example.com=(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=dev)(PORT=1522))(CONNECT_DATA=(SID=DEV)))
IFILE = other.ora
"#;
        let e = parse_tnsnames(text);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].0, vec!["ORCL".to_string(), "ORCL.WORLD".to_string()]);
        assert_eq!(
            e[0].1,
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=db1.example.com)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=orcl)))"
        );
        assert_eq!(e[1].0, vec!["dev.example.com".to_string()]);
        assert_eq!((e[2].0[0].as_str(), e[2].1.as_str()), ("IFILE", "other.ora"));
    }

    #[test]
    fn resolves_alias_from_file_and_directory() {
        let dir = std::env::temp_dir().join(format!("tns-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("tnsnames.ora"),
            "PROD = (DESCRIPTION=(ADDRESS=(HOST=p)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=P)))\nIFILE=extra.ora\n",
        )
        .unwrap();
        std::fs::write(dir.join("extra.ora"), "dev.world = (DESCRIPTION=(ADDRESS=(HOST=d))(CONNECT_DATA=(SID=D)))\n").unwrap();

        let loc = dir.to_string_lossy().to_string();
        let file = dir.join("tnsnames.ora").to_string_lossy().to_string();
        let prod = "(DESCRIPTION=(ADDRESS=(HOST=p)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=P)))";
        assert_eq!(resolve_tns_alias(&loc, "prod").unwrap(), prod); // 디렉터리, 대소문자 무시
        assert_eq!(resolve_tns_alias(&file, "PROD").unwrap(), prod); // 파일 경로
        // IFILE + 도메인 없는 이름
        assert_eq!(resolve_tns_alias(&loc, "DEV").unwrap(), "(DESCRIPTION=(ADDRESS=(HOST=d))(CONNECT_DATA=(SID=D)))");
        let err = resolve_tns_alias(&loc, "NOPE").unwrap_err().to_string();
        assert!(err.contains("PROD") && err.contains("dev.world"), "{err}");
        assert!(resolve_tns_alias(&dir.join("missing.ora").to_string_lossy(), "PROD").is_err());

        let enc = loc.replace('%', "%25").replace('\\', "%5C").replace(':', "%3A").replace('/', "%2F");
        let t = parse_oracle_url(&format!("oracle://u:p@prod?tns_admin={enc}")).unwrap();
        assert_eq!(t.resolved_connect_string().unwrap(), prod);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn checks_alias_in_default_tns_dirs() {
        let root = std::env::temp_dir().join(format!("tns-default-{}", std::process::id()));
        let (none, tns, sqlnet) = (root.join("none"), root.join("tns"), root.join("sqlnet"));
        for d in [&none, &tns, &sqlnet] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(tns.join("tnsnames.ora"), "PROD = (DESCRIPTION=(ADDRESS=(HOST=p))(CONNECT_DATA=(SID=P)))\n").unwrap();
        std::fs::write(sqlnet.join("sqlnet.ora"), "NAMES.DIRECTORY_PATH=(LDAP)\n").unwrap();

        // 클라이언트 위치를 모르면 확인하지 않는다 (DPI-1047 을 가리지 않음)
        assert!(check_default_tns_alias(&[], "PROD").is_ok());
        // 설정 파일이 하나도 없으면 바로 오류 (찾아본 폴더 표시)
        let err = check_default_tns_alias(&[none.clone()], "PROD").unwrap_err().to_string();
        assert!(err.contains("tnsnames.ora not found") && err.contains(&none.display().to_string()), "{err}");
        // 처음 발견한 tnsnames.ora 에서 찾는다
        assert!(check_default_tns_alias(&[none.clone(), tns.clone()], "prod").is_ok());
        let err = check_default_tns_alias(&[tns.clone()], "NOPE").unwrap_err().to_string();
        assert!(err.contains("not found") && err.contains("PROD"), "{err}");
        // sqlnet.ora 가 있으면 클라이언트에 맡긴다
        assert!(check_default_tns_alias(&[sqlnet.clone(), tns.clone()], "NOPE").is_ok());
        std::fs::remove_dir_all(&root).ok();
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
    fn keeps_plsql_unit_definitions() {
        let p = "CREATE OR REPLACE EDITIONABLE PROCEDURE \"TEST\".\"P\" AS\nBEGIN\n  NULL;\nEND p;";
        assert!(is_plsql_unit(p));
        assert_eq!(normalize_oracle_sql(&format!("{p}\n/\n")), p);
        assert!(is_plsql_unit("create function f return number is begin return 1; end;"));
        assert!(is_plsql_unit("CREATE PACKAGE BODY pk AS END;"));
        assert!(!is_plsql_unit("CREATE TABLE t (id NUMBER)"));
        assert_eq!(normalize_oracle_sql("CREATE TABLE t (id NUMBER);"), "CREATE TABLE t (id NUMBER)");
        // 나눗셈 '/' 는 건드리지 않음
        assert_eq!(normalize_oracle_sql("SELECT 4 / 2 FROM dual"), "SELECT 4 / 2 FROM dual");
    }

    #[test]
    fn strips_trailing_semicolon_except_plsql() {
        assert_eq!(normalize_oracle_sql("SELECT 1 FROM dual;"), "SELECT 1 FROM dual");
        assert_eq!(normalize_oracle_sql("UPDATE t SET a=1 ;  "), "UPDATE t SET a=1");
        assert_eq!(normalize_oracle_sql("BEGIN NULL; END;"), "BEGIN NULL; END;");
    }
}
