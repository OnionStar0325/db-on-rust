pub mod account;
mod builtin_syntax;
pub mod cache;
pub mod complete;
pub mod describe;
pub mod embedded;
pub mod fsbrowse;
pub mod history;
mod mssql_ddl;
mod mssql_syntax;
mod oracle_syntax;
pub mod readonly;
pub mod secrets;
pub mod storage;
pub mod store;
pub mod tabledef;
pub mod terminal;
pub mod validate;

use axum::{
    extract::{Json, Path, State},
    middleware::{self, Next},
    response::Response,
    http::StatusCode,
    routing::{get, post, put},
    Router,
};
use db_core::{
    ConnectionProfile, DatabaseKind,
    EnvironmentLevel, EnvironmentTheme, RowCursor, RowData, RowDiff, SqlReverseGenerator, VariableBinder,
};
use db_drivers::{execute_first_chunk_pooled, DriverFactory, ParallelQueryExecutor, PoolConfig, QueryTarget, TxSession};
use db_formatter::{FormatMode, FormatterConfig, SqlFormatter};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use tower_http::services::{ServeDir, ServeFile};

/// 한 쿼리 결과에 대응하는 커서 세션
pub struct CursorSession {
    cursor: Arc<tokio::sync::Mutex<Box<dyn RowCursor>>>,
    /// 커서를 연 접속 URL (접속 끊기에서 함께 닫는다)
    url: String,
    last_used: std::time::Instant,
}

const CURSOR_IDLE_TTL: std::time::Duration = std::time::Duration::from_secs(600);
/// 웹 모드: 브라우저가 이 시간 동안 수동 커밋 세션을 쓰지도 알리지도(heartbeat) 않으면 비활성으로 보고 세션을 강제 종료한다.
/// 브라우저는 15초마다 알리지만, 숨긴 탭은 타이머가 1분 간격까지 늦춰지므로 여유를 둔다.
const TX_INACTIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// 쉬고 있는 DB 연결(풀의 유휴 연결, 수동 커밋 세션)을 ping 해서 살려 두는 주기.
/// 접속을 끊기 전까지 DB 서버나 방화벽의 유휴 끊김으로 연결이 사라지지 않게 한다
const KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);
/// keepalive ping 응답을 기다리는 최대 시간 (넘으면 끊긴 연결로 보고 버린다)
const KEEPALIVE_PING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_CURSORS: usize = 64;

#[derive(Clone)]
pub struct AppState {
    pub factory: Arc<DriverFactory>,
    pub binder: Arc<Mutex<VariableBinder>>,
    pub formatter: Arc<SqlFormatter>,
    pub profiles: Arc<Mutex<Vec<ConnectionProfile>>>,
    /// 열려 있는 서버 측 커서 (더 불러오기용). 오래 쓰지 않으면 자동 정리된다.
    pub cursors: Arc<Mutex<HashMap<String, CursorSession>>>,
    /// 접속별 스키마 오브젝트 캐시 (cache.rs)
    pub cache: cache::CacheStore,
    /// 접속(URL)별 커넥션 풀 (쿼리 실행/그리드 반영에서 연결을 재사용)
    pub pool: Arc<db_drivers::ConnectionPool>,
    /// 수동 커밋 모드 세션 (콘솔 탭별 전용 연결, 커넥션 풀과 분리)
    pub tx: Arc<db_drivers::TxSessions>,
    /// 진행 중인 그리드 Apply 의 취소 토큰 (Apply ID → 토큰). Apply 가 끝나면 지운다
    pub applies: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// 진행 중인 쿼리 실행의 취소 토큰 (실행 ID → 토큰). 실행이 끝나면 지운다
    pub runs: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// 쿼리 실행 기록 (history.rs)
    pub history: Arc<history::HistoryStore>,
    /// 파일 저장소 (저장이 꺼져 있으면 None)
    pub store: Option<Arc<store::Store>>,
    /// 접속 그룹 순서 (빈 그룹 포함)
    pub groups: Arc<Mutex<Vec<String>>>,
    pub storage_warnings: Arc<Mutex<Vec<String>>>,
    pub last_export: Arc<Mutex<Option<PathBuf>>>,
    pub data_dir: PathBuf,
    pub desktop: bool,
    /// 저장된 비밀번호를 내주기 전의 OS 계정 확인 (account.rs)
    pub account: Arc<account::AccountGate>,
}

/// 서버 설정 (웹 빌드/데스크톱 빌드가 공유)
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// 데모 SQLite 등 데이터 파일을 두는 폴더
    pub data_dir: PathBuf,
    /// 이 서버가 받아들이는 Host 헤더 값 목록(예: "127.0.0.1:8080"). 비어 있으면 Host 검사를 하지 않는다(원격 허용 모드).
    pub allowed_hosts: Vec<String>,
    /// Host 와 같은 출처 외에 추가로 허용할 Origin (개발 서버 등)
    pub extra_origins: Vec<String>,
    /// 지정하면 내장 UI 대신 이 폴더의 정적 파일을 서빙 (개발/디버깅용)
    pub static_dir: Option<PathBuf>,
    /// 접속 목록과 스키마 캐시를 데이터 폴더에 파일로 저장 (비밀번호는 OS 자격 증명 저장소)
    pub persist: bool,
    /// `persist` 일 때 비밀번호를 둘 곳. 없으면 OS 자격 증명 저장소. 시험에서는 꼭 메모리 저장소를 넣는다
    pub secrets: Option<Arc<dyn store::SecretStore>>,
    /// 데스크톱 앱으로 실행 중 (폴더 열기, 파일로 내보내기 같은 로컬 기능 허용)
    pub desktop: bool,
    /// 원격 허용 모드의 접근 토큰. 있으면 모든 요청에 이 토큰(쿠키 또는 헤더)이 필요하다 (access_guard)
    pub access_token: Option<String>,
    /// 저장된 비밀번호를 보거나 내보내기 전에 OS 계정을 확인하는 부품. 데스크톱 앱만 넣는다. 없으면 모두 거절한다
    pub account_verifier: Option<Arc<dyn account::AccountVerifier>>,
}

/// 원격 접속 토큰을 담는 쿠키 이름 / 헤더 이름
pub const TOKEN_COOKIE: &str = "dbtool_token";
pub const TOKEN_HEADER: &str = "x-dbtool-token";

/// 서버 로그를 표준 오류로 남긴다 (기본 info, RUST_LOG 로 조정: 예 `RUST_LOG=db_server=debug`).
/// SQL 문은 로그에 남기지 않는다 (민감한 값이 있을 수 있음). 여러 번 불러도 처음 한 번만 설정된다.
pub fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_target(false).try_init();
}

/// API 요청 한 줄 로그: 메서드, 경로, 상태, 걸린 시간 (정적 파일은 남기지 않는다)
/// 브라우저가 `X-Connection-Id` 헤더로 보낸 접속 ID 를 요청 처리 동안 둔다 (cache::profile_for_url 이 쓴다)
async fn profile_hint(req: axum::extract::Request, next: Next) -> Response {
    let hint = req
        .headers()
        .get("x-connection-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= 200)
        .map(String::from);
    cache::PROFILE_HINT.scope(hint, next.run(req)).await
}

async fn log_requests(req: axum::extract::Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let start = std::time::Instant::now();
    let res = next.run(req).await;
    tracing::info!(target: "db_server::http", "{} {} {} {}ms", method, path, res.status().as_u16(), start.elapsed().as_millis());
    res
}

/// 원격 허용 모드의 접근 토큰 (128비트 난수, 16진수)
pub fn generate_access_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("OS random number generator");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 길이가 같으면 내용과 상관없이 같은 시간에 비교한다 (토큰 추측 시간차 공격 방지)
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl ServerConfig {
    /// 루프백 주소에 바인딩한 서버용 기본 설정: DNS 리바인딩/타 사이트의 API 호출을 막기 위해 Host 를 제한한다.
    pub fn loopback(port: u16, data_dir: PathBuf) -> Self {
        let mut extra_origins = Vec::new();
        // 디버그 빌드에서는 Vite 개발 서버(프록시)에서 오는 요청도 허용
        if cfg!(debug_assertions) {
            for p in [3000, 5173] {
                extra_origins.push(format!("http://localhost:{p}"));
                extra_origins.push(format!("http://127.0.0.1:{p}"));
            }
        }
        Self {
            data_dir,
            allowed_hosts: vec![format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")],
            extra_origins,
            static_dir: None,
            persist: false,
            secrets: None,
            desktop: false,
            access_token: None,
            account_verifier: None,
        }
    }
}

/// 이 서버에 직접 쓸 수 있는 요청인지 검사한다.
/// - Host 가 허용 목록에 없으면 거부 (DNS 리바인딩 방지)
/// - Origin 이 있으면 Host 와 같은 출처이거나 허용 목록에 있어야 한다 (다른 웹사이트가 로컬 API 를 호출하는 것을 방지)
async fn request_guard(State(cfg): State<Arc<ServerConfig>>, req: axum::extract::Request, next: Next) -> Response {
    use axum::http::header::{HOST, ORIGIN};
    use axum::response::IntoResponse;

    let host = req.headers().get(HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if !cfg.allowed_hosts.is_empty() && !cfg.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        return (StatusCode::FORBIDDEN, "forbidden host").into_response();
    }
    if let Some(origin) = req.headers().get(ORIGIN).and_then(|v| v.to_str().ok()) {
        let authority = origin.split_once("://").map(|(_, a)| a).unwrap_or(origin);
        let same_origin = authority.eq_ignore_ascii_case(&host);
        if !same_origin && !cfg.extra_origins.iter().any(|o| o.eq_ignore_ascii_case(origin)) {
            return (StatusCode::FORBIDDEN, "forbidden origin").into_response();
        }
    }
    if let Some(token) = cfg.access_token.as_deref() {
        return access_guard(token, req, next).await;
    }
    next.run(req).await
}

/// 원격 허용 모드: 서버가 시작할 때 알려 준 토큰이 있어야 한다.
/// - `/?token=<토큰>` 으로 열면 세션 쿠키(HttpOnly, SameSite=Strict)를 심고 토큰 없는 주소로 보낸다
/// - 그 뒤 모든 요청은 쿠키(또는 X-DBTool-Token 헤더)로 확인한다. 없거나 틀리면 401
async fn access_guard(token: &str, req: axum::extract::Request, next: Next) -> Response {
    use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
    use axum::response::IntoResponse;

    let from_query = req
        .uri()
        .query()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("token=")))
        .map(str::to_string);
    if let Some(t) = from_query {
        if !same_secret(&t, token) {
            return (StatusCode::UNAUTHORIZED, "invalid token").into_response();
        }
        // 쿼리에서 token 만 빼고 같은 경로로 보낸다 (주소창·기록에 토큰을 남기지 않음)
        let rest: Vec<&str> = req.uri().query().unwrap_or("").split('&').filter(|kv| !kv.starts_with("token=") && !kv.is_empty()).collect();
        let location = if rest.is_empty() { req.uri().path().to_string() } else { format!("{}?{}", req.uri().path(), rest.join("&")) };
        return (
            StatusCode::SEE_OTHER,
            [
                (SET_COOKIE, format!("{TOKEN_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/")),
                (LOCATION, location),
            ],
        )
            .into_response();
    }
    let from_cookie = req
        .headers()
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(&format!("{TOKEN_COOKIE}=")).map(str::to_string));
    let from_header = req.headers().get(TOKEN_HEADER).and_then(|v| v.to_str().ok()).map(str::to_string);
    if from_cookie.iter().chain(from_header.iter()).any(|t| same_secret(t, token)) {
        return next.run(req).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "db-on-rust: open the URL with ?token=... printed by the server when it started.",
    )
        .into_response()
}

/// 처음 실행할 때 보여 주는 샘플 접속 (옵션은 모두 기본값)
fn sample_profile(id: &str, name: &str, level: EnvironmentLevel, url: &str) -> ConnectionProfile {
    ConnectionProfile {
        id: id.to_string(),
        name: name.to_string(),
        environment: EnvironmentTheme::preset(level),
        connection_url: url.to_string(),
        read_only: false,
        cache_schemas: vec![],
        shared_cache: None,
        pool_max: None,
        pool_idle_secs: None,
        manual_commit: false,
        warn_nolock: false,
        save_password: true,
        login_required: false,
        has_password: false,
        secret_missing: false,
        group: None,
    }
}

/// 상태를 만들고 모든 API 와 정적 UI 를 묶은 라우터를 반환한다.
pub async fn build_app(cfg: ServerConfig) -> Router {
    let _ = std::fs::create_dir_all(&cfg.data_dir);
    // 파일 브라우저(접속 정보의 파일 선택)는 서버 PC 의 폴더를 보여 주므로 원격 허용 모드에서는 끈다
    fsbrowse::set_enabled(cfg.access_token.is_none());
    // 통합 터미널도 서버 PC 의 셸을 여는 것이므로 원격 허용 모드에서는 끈다
    terminal::set_enabled(cfg.access_token.is_none());
    let demo_path = cfg.data_dir.join("local_demo.db");
    let demo_url = format!("sqlite://{}", demo_path.to_string_lossy().replace('\\', "/"));

    // 1. 변수 바인더 초기화 (MyBatis 및 Template 패턴 추가)
    let mut binder = VariableBinder::new();
    let _ = binder.add_mybatis_pattern();
    let _ = binder.add_template_pattern();

    // 2. 샘플 연결 프로필 (SQLite 실제 라이브 DB 포함)
    let factory = Arc::new(DriverFactory::new());

    // 로컬 SQLite 데모 데이터베이스 초기화
    if let Ok(driver) = factory.get_driver(DatabaseKind::Sqlite) {
        if let Ok(mut conn) = driver.connect(&demo_url).await {
            let cancel = CancellationToken::new();
            let _ = conn.execute_statement(
                "CREATE TABLE IF NOT EXISTS users (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    email TEXT,
                    extra_info TEXT,
                    status TEXT DEFAULT 'ACTIVE'
                );",
                &[],
                cancel.clone(),
            ).await;

            let _ = conn.execute_statement(
                "INSERT INTO users (name, email, extra_info, status) 
                SELECT '홍길동', 'hong@test.com', '{\"role\": \"ADMIN\", \"theme\": \"dark\", \"nodes\": [\"n1\",\"n2\"]}', 'ACTIVE'
                WHERE NOT EXISTS (SELECT 1 FROM users WHERE id = 1);",
                &[],
                cancel.clone(),
            ).await;

            let _ = conn.execute_statement(
                "INSERT INTO users (name, email, extra_info, status) 
                SELECT '이순신', 'lee@test.com', '{\"role\": \"DEV\", \"theme\": \"light\", \"timeout\": 5000}', 'ACTIVE'
                WHERE NOT EXISTS (SELECT 1 FROM users WHERE id = 2);",
                &[],
                cancel.clone(),
            ).await;
        }
    }

    let profiles = vec![
        sample_profile("conn-local-sqlite", "Local SQLite (Live Native)", EnvironmentLevel::Development, &demo_url),
        sample_profile("conn-local-mssql", "Local MSSQL Server (TDS)", EnvironmentLevel::Local, "mssql://localhost:1433/db"),
        sample_profile("conn-prod-pg", "Production PG (운영)", EnvironmentLevel::Production, "postgres://prod-db:5432/main"),
        sample_profile("conn-stage-mysql", "Staging MySQL (검증)", EnvironmentLevel::Staging, "mysql://staging:3306/app"),
        sample_profile("conn-local-oracle", "Local Oracle XE", EnvironmentLevel::Local, "oracle://localhost:1521/xe"),
    ];

    // 파일 저장: 저장된 접속 목록이 있으면 그것을 쓰고, 처음이면 데모 SQLite 접속만 만들어 저장한다.
    let store: Option<Arc<store::Store>> = cfg.persist.then(|| {
        let secrets = cfg.secrets.clone().unwrap_or_else(|| Arc::new(store::OsSecretStore::open()));
        Arc::new(store::Store::new(cfg.data_dir.clone(), secrets))
    });
    // 닫은 탭의 본문 파일 정리
    if let Some(s) = &store {
        s.remove_orphan_tab_bodies();
    }
    let mut storage_warnings: Vec<String> = Vec::new();
    let stored_groups: Vec<String> = store.as_ref().map(|s| s.load_groups()).unwrap_or_default();
    let profiles = match &store {
        Some(st) if st.has_connections_file() => match st.load_profiles() {
            Ok(list) => list,
            Err(e) => {
                // 손상된 파일은 덮어쓰기 전에 옆에 보관한다
                let bad = st.connections_path().with_extension("json.bad");
                let _ = std::fs::rename(st.connections_path(), &bad);
                storage_warnings.push(format!("{e} (kept as {})", bad.display()));
                profiles.into_iter().take(1).collect()
            }
        },
        Some(_) => profiles.into_iter().take(1).collect(),
        None => profiles,
    };

    let initial_groups = merge_groups(stored_groups, &profiles);
    let state = AppState {
        factory: Arc::clone(&factory),
        binder: Arc::new(Mutex::new(binder)),
        formatter: Arc::new(SqlFormatter::new(FormatterConfig::default())),
        profiles: Arc::new(Mutex::new(profiles)),
        cache: Arc::new(Mutex::new(HashMap::new())),
        pool: db_drivers::ConnectionPool::new(),
        tx: db_drivers::TxSessions::new(),
        applies: Arc::new(Mutex::new(HashMap::new())),
        runs: Arc::new(Mutex::new(HashMap::new())),
        history: Arc::new(history::HistoryStore::new(store.as_ref().map(|s| s.dir().join("history")))),
        cursors: Arc::new(Mutex::new(HashMap::new())),
        store: store.clone(),
        groups: Arc::new(Mutex::new(initial_groups)),
        storage_warnings: Arc::new(Mutex::new(storage_warnings)),
        last_export: Arc::new(Mutex::new(None)),
        data_dir: cfg.data_dir.clone(),
        desktop: cfg.desktop,
        // 웹판은 확인기가 들어와도 쓰지 않는다
        account: Arc::new(account::AccountGate::new(
            cfg.account_verifier.clone().filter(|_| cfg.desktop && cfg.access_token.is_none()),
        )),
    };
    if store.is_some() {
        persist_profiles(&state).await;
        cache::load_persisted(&state);
    }
    // 유휴 시간이 지난 풀 연결을 주기적으로 닫는다 (DB 세션을 오래 붙잡지 않도록)
    {
        let pool = Arc::clone(&state.pool);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                tick.tick().await;
                pool.prune_idle();
            }
        });
    }

    // 접속을 끊기 전까지 연결 유지: 쉬고 있는 풀 연결과 수동 커밋 세션을 주기적으로 ping 한다
    {
        let pool = Arc::clone(&state.pool);
        let tx = state.tx.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(KEEPALIVE_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await; // 첫 tick 은 바로 오므로 건너뛴다
            loop {
                tick.tick().await;
                pool.keepalive(KEEPALIVE_INTERVAL, KEEPALIVE_PING_TIMEOUT).await;
                tx.keepalive(KEEPALIVE_PING_TIMEOUT).await;
            }
        });
    }

    // 오래 쓰지 않은 커서 정리 (연결/메모리 누수 방지)
    {
        let cursors = Arc::clone(&state.cursors);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tick.tick().await;
                cursors.lock().unwrap().retain(|_, s| s.last_used.elapsed() < CURSOR_IDLE_TTL);
            }
        });
    }

    // 웹 모드: 비활성 브라우저의 수동 커밋 세션 강제 종료 (커밋하지 않은 변경은 롤백).
    // 데스크톱 앱은 창을 닫으면 서버도 끝나므로 하지 않는다.
    if !state.desktop {
        let st = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
            loop {
                tick.tick().await;
                for reaped in st.tx.reap_inactive(TX_INACTIVE_TIMEOUT) {
                    let st = st.clone();
                    tokio::spawn(async move {
                        let mut s = reaped.session.lock().await;
                        close_session_cursor(&st, &mut s);
                        let pending = s.pending;
                        let rolled = s.rollback().await;
                        tracing::info!(
                            "closed manual-commit session {} (browser {}) after {}s without activity; pending={}, rollback={}",
                            reaped.id,
                            reaped.client.as_deref().unwrap_or("-"),
                            TX_INACTIVE_TIMEOUT.as_secs(),
                            pending,
                            rolled.map_or_else(|e| e.to_string(), |_| "ok".into()),
                        );
                    });
                }
            }
        });
    }

    let cfg = Arc::new(cfg);

    let app = Router::new()
        .route("/api/health", get(|| async { "OK" }))
        .route("/api/connections", get(get_connections).post(create_connection))
        .route("/api/connections/layout", put(update_layout))
        .route("/api/connection-groups", get(get_groups))
        .route("/api/connections/:id", put(update_connection).delete(delete_connection))
        .route("/api/connections/:id/login", post(login_connection))
        .route("/api/connections/:id/reveal-password", post(account::reveal_password))
        .route("/api/connections/unlock", get(account::unlock_info).post(account::unlock))
        .route("/api/connections/unlock/keep", post(account::keep))
        .route("/api/connections/lock", post(account::lock))
        .route("/api/connections/export", post(storage::export_connections))
        .route("/api/connections/export-file", post(storage::export_connections_file))
        // 결과 내보내기(CSV/JSON)는 수백 MB 가 될 수 있으므로 이 경로만 요청 본문 한도를 늘린다
        .route(
            "/api/export/save-file",
            post(storage::save_export_file).layer(axum::extract::DefaultBodyLimit::max(storage::EXPORT_MAX_BYTES)),
        )
        .route("/api/connections/import", post(storage::import_connections))
        .route(
            "/api/client-state",
            get(storage::get_client_state)
                .put(storage::put_client_state)
                // 탭 SQL 전체가 들어가므로 기본 본문 제한(2MB)보다 크게
                .layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/tabs/read", post(storage::read_tab_bodies))
        .route(
            "/api/tabs/:id",
            put(storage::put_tab_body).layer(axum::extract::DefaultBodyLimit::max(store::TAB_BODY_MAX)),
        )
        .route("/api/storage/info", get(storage::storage_info))
        .route("/api/fs/list", post(fsbrowse::list))
        .route("/api/terminal/shells", get(terminal::shells))
        .route("/api/terminal/ws", get(terminal::open))
        .route("/api/storage/open-folder", post(storage::open_data_folder))
        .route("/api/storage/reveal-export", post(storage::reveal_export))
        .route("/api/storage/cache/delete", post(storage::delete_cache))
        .route("/api/query/format", post(format_sql))
        .route("/api/variables/extract", post(extract_variables))
        .route("/api/autocomplete", post(complete::complete))
        .route("/api/autocomplete/accept", post(complete::accept))
        .route("/api/builtins/:kind", get(complete::builtin_functions))
        .route("/api/query/execute", post(execute_query))
        .route("/api/pool/status", post(pool_status))
        .route("/api/pool/connected", get(pool_connected))
        .route("/api/pool/close", post(pool_close))
        .route("/api/pool/disconnect", post(pool_disconnect))
        .route("/api/tx/commit", post(tx_commit))
        .route("/api/tx/rollback", post(tx_rollback))
        .route("/api/tx/close", post(tx_close))
        .route("/api/tx/status", post(tx_status))
        .route("/api/tx/heartbeat", post(tx_heartbeat))
        .route("/api/query/fetch", post(fetch_more))
        .route("/api/query/close-cursor", post(close_cursor))
        .route("/api/sql/validate", post(validate_sql))
        .route("/api/sql/classify", post(classify_sql))
        .route("/api/grid/apply-sql", post(generate_apply_sql))
        .route("/api/grid/context", post(grid_context))
        .route("/api/schema/tree", post(cache::schema_tree))
        .route("/api/schema/columns", post(cache::schema_columns))
        .route("/api/schema/routine-source", post(cache::routine_source))
        .route("/api/schema/describe", post(describe::describe))
        .route("/api/schema/table-details", post(describe::table_details_api))
        .route("/api/schema/table-definition", post(tabledef::table_definition))
        .route("/api/schema/routine-cache-update", post(cache::routine_cache_update))
        .route("/api/cache/status", post(cache::cache_status))
        .route("/api/cache/schemas", post(cache::available_schemas))
        .route("/api/cache/refresh", post(cache::cache_refresh))
        .route("/api/cache/refresh-objects", post(cache::refresh_objects))
        .route("/api/cache/clear", post(cache::cache_clear))
        .route("/api/grid/apply", post(grid_apply))
        .route("/api/grid/apply/cancel", post(grid_apply_cancel))
        .route("/api/grid/apply/progress", post(grid_apply_progress))
        .route("/api/query/cancel", post(query_cancel))
        .route(
            "/api/export/xlsx",
            post(storage::export_xlsx).layer(axum::extract::DefaultBodyLimit::max(storage::EXPORT_MAX_BYTES)),
        )
        .route("/api/history/list", post(history::history_list))
        .route("/api/history/clear", post(history::history_clear))
        // 요청 본문의 비밀번호 없는 접속 URL 에 저장된 비밀번호를 붙인다 (브라우저는 비밀번호를 받지 않는다)
        .layer(middleware::from_fn_with_state(state.clone(), secrets::resolve_connection_urls))
        .layer(middleware::from_fn(profile_hint))
        .with_state(state);

    // UI: 개발용 정적 폴더가 지정되면 그것을, 아니면 실행 파일에 내장된 UI 를 서빙
    let app = match &cfg.static_dir {
        Some(dir) => app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html")))),
        None => app.fallback(embedded::static_handler),
    };
    app.layer(middleware::from_fn_with_state(cfg, request_guard)).layer(middleware::from_fn(log_requests))
}

async fn get_connections(
    State(state): State<AppState>,
) -> Json<Vec<ConnectionProfile>> {
    // 비밀번호를 뺀 URL 만 보낸다 (secrets.rs)
    Json(state.profiles.lock().unwrap().iter().map(secrets::public_profile).collect())
}

#[derive(Deserialize)]
pub(crate) struct ProfileInput {
    name: String,
    /// production | staging | development | local | (custom name)
    level: String,
    connection_url: String,
    #[serde(default)]
    read_only: bool,
    /// 캐시 대상 스키마 (복수). 비어 있으면 자동
    #[serde(default)]
    cache_schemas: Vec<String>,
    /// 소속 그룹 이름 (비우면 미분류)
    #[serde(default)]
    group: Option<String>,
    /// 공용 캐시 이름 (비우면 로컬 캐시)
    #[serde(default)]
    shared_cache: Option<String>,
    /// 커넥션 풀 최대 연결 수 (비우면 기본)
    #[serde(default)]
    pool_max: Option<u32>,
    /// 커넥션 풀 유휴 시간(초) (비우면 기본)
    #[serde(default)]
    pool_idle_secs: Option<u64>,
    /// 기본 트랜잭션 모드: true 면 수동 커밋
    #[serde(default)]
    manual_commit: bool,
    /// SQL Server: SELECT 에 WITH (NOLOCK) 이 없으면 경고
    #[serde(default)]
    warn_nolock: bool,
    /// 비밀번호를 자격 증명 저장소에 저장할지 (없으면 저장: 예전 화면·가져오기 파일과 같은 동작)
    #[serde(default = "default_true")]
    save_password: bool,
}

/// 앞뒤 공백을 뺀 값. 비어 있으면 None
fn trimmed(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(String::from)
}

fn default_true() -> bool {
    true
}

pub(crate) fn build_profile(id: String, input: ProfileInput) -> Result<ConnectionProfile, (StatusCode, String)> {
    if input.name.trim().is_empty() || input.connection_url.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "name and connection_url are required".into()));
    }
    Ok(ConnectionProfile {
        id,
        name: input.name.trim().to_string(),
        environment: EnvironmentTheme::preset(store::level_from(&input.level)),
        connection_url: input.connection_url.trim().to_string(),
        read_only: input.read_only,
        secret_missing: false,
        group: trimmed(&input.group),
        shared_cache: trimmed(&input.shared_cache),
        pool_max: input.pool_max.map(|n| n.clamp(1, 50)),
        pool_idle_secs: input.pool_idle_secs.map(|n| n.clamp(10, 86_400)),
        manual_commit: input.manual_commit,
        warn_nolock: input.warn_nolock,
        save_password: input.save_password,
        login_required: false,
        has_password: false,
        cache_schemas: {
            // 공백 제거, 빈 값/대소문자 무시 중복 제거 (입력 순서 유지)
            let mut seen = std::collections::HashSet::new();
            cache::update_schema_names(&input.connection_url, input.cache_schemas)
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
                .collect()
        },
    })
}

/// 저장된 그룹 순서에 (프로필에만 있는) 그룹을 덧붙이고 중복을 없앤다.
pub(crate) fn merge_groups(mut groups: Vec<String>, profiles: &[ConnectionProfile]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    groups.retain(|g| !g.trim().is_empty() && seen.insert(g.clone()));
    for p in profiles {
        if let Some(g) = &p.group {
            if seen.insert(g.clone()) {
                groups.push(g.clone());
            }
        }
    }
    groups
}

/// 프로필이 쓰는 그룹이 그룹 목록에 있도록 보장한다.
pub(crate) fn ensure_group(state: &AppState, group: &Option<String>) {
    if let Some(g) = group {
        let mut groups = state.groups.lock().unwrap();
        if !groups.contains(g) {
            groups.push(g.clone());
        }
    }
}

async fn get_groups(State(state): State<AppState>) -> Json<Vec<String>> {
    Json(state.groups.lock().unwrap().clone())
}

#[derive(Deserialize)]
struct LayoutItem {
    id: String,
    #[serde(default)]
    group: Option<String>,
}

#[derive(Deserialize)]
struct LayoutRequest {
    /// 그룹 순서 (빈 그룹 포함)
    groups: Vec<String>,
    /// 접속의 새 순서와 소속 그룹
    items: Vec<LayoutItem>,
}

/// 그룹 순서와 접속의 그룹/순서를 한 번에 바꾼다 (드래그앤드롭, 그룹 이름 변경/삭제).
/// 요청에 없는 접속은 뒤에 그대로 붙인다. 변경된 그룹 목록을 돌려준다.
async fn update_layout(
    State(state): State<AppState>,
    Json(req): Json<LayoutRequest>,
) -> Json<Vec<String>> {
    {
        let mut profiles = state.profiles.lock().unwrap();
        let mut remaining: Vec<ConnectionProfile> = std::mem::take(&mut *profiles);
        let mut ordered: Vec<ConnectionProfile> = Vec::with_capacity(remaining.len());
        for item in &req.items {
            if let Some(pos) = remaining.iter().position(|p| p.id == item.id) {
                let mut p = remaining.remove(pos);
                p.group = trimmed(&item.group);
                ordered.push(p);
            }
        }
        ordered.extend(remaining);
        *profiles = ordered;
    }
    {
        let profiles = state.profiles.lock().unwrap().clone();
        let cleaned: Vec<String> = req.groups.iter().map(|g| g.trim().to_string()).collect();
        *state.groups.lock().unwrap() = merge_groups(cleaned, &profiles);
    }
    persist_profiles(&state).await;
    Json(state.groups.lock().unwrap().clone())
}

/// 새 접속 id (시각 + 카운터)
pub(crate) fn new_profile_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("conn-{nanos:x}{:x}", SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 접속 목록을 파일에 저장한다 (저장이 꺼져 있으면 아무 것도 하지 않음).
/// 자격 증명 저장소와 파일 쓰기는 블로킹 작업이므로 tokio 워커를 막지 않도록 블로킹 스레드에서 실행한다.
pub(crate) async fn persist_profiles(state: &AppState) {
    if state.store.is_none() {
        return;
    }
    let state = state.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || persist_profiles_blocking(&state)).await {
        tracing::warn!("could not save connections: {e}");
    }
}

fn persist_profiles_blocking(state: &AppState) {
    let Some(store) = &state.store else { return };
    // 스냅샷을 뜨기 전에 잠가서 동시에 저장해도 나중 스냅샷이 마지막으로 쓰이게 한다
    let _save = store.lock_save();
    let list = state.profiles.lock().unwrap().clone();
    let groups = state.groups.lock().unwrap().clone();
    let warnings = match store.save_profiles(&list, &groups) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("could not save connections: {e}");
            vec![e]
        }
    };
    *state.storage_warnings.lock().unwrap() = warnings;
}

async fn create_connection(
    State(state): State<AppState>,
    Json(input): Json<ProfileInput>,
) -> Result<Json<ConnectionProfile>, (StatusCode, String)> {
    let profile = build_profile(new_profile_id(), input)?;
    ensure_group(&state, &profile.group);
    state.profiles.lock().unwrap().push(profile.clone());
    persist_profiles(&state).await;
    Ok(Json(secrets::public_profile(&profile)))
}

async fn update_connection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ProfileInput>,
) -> Result<Json<ConnectionProfile>, (StatusCode, String)> {
    let mut profile = build_profile(id.clone(), input)?;
    // 잠금은 블록 안에서만 잡는다 (await 를 넘어 들고 있으면 핸들러 future 가 Send 가 아니게 된다)
    let old_url = {
        let mut list = state.profiles.lock().unwrap();
        // 편집 화면은 저장된 비밀번호를 받지 않는다: 비밀번호 칸을 비워 저장하면 저장된 비밀번호를 그대로 쓴다
        if store::split_secret(&profile.connection_url).1.is_none() {
            if let Some((_, Some(secret))) = list.iter().find(|p| p.id == id).map(|p| store::split_secret(&p.connection_url)) {
                profile.connection_url = store::join_secret(&profile.connection_url, &secret);
            }
        }
        list.iter_mut().find(|p| p.id == id).map(|slot| {
            let old_url = slot.connection_url.clone();
            *slot = profile.clone();
            old_url
        })
    };
    match old_url {
        Some(old_url) => {
            ensure_group(&state, &profile.group);
            // 접속 주소/비밀번호가 바뀌면 이전 연결은 더 쓰지 않는다
            if old_url != profile.connection_url {
                state.pool.close(&old_url);
                state.tx.close_where(|u| u == old_url);
            }
            // URL 이 바뀌면 이전 캐시는 버리고, 대상 스키마에서 빠진 스키마의 캐시를 정리한다
            // 비밀번호만 바뀐 경우는 같은 DB 이므로 캐시를 유지한다
            if cache::ukey(&old_url) != cache::ukey(&profile.connection_url) {
                cache::drop_connection(&state, &old_url);
                if let Some(store) = &state.store {
                    store.delete_cache(&profile.id);
                }
            }
            cache::prune(&state, &profile);
            persist_profiles(&state).await;
            Ok(Json(secrets::public_profile(&profile)))
        }
        None => Err((StatusCode::NOT_FOUND, "connection not found".into())),
    }
}

#[derive(Deserialize)]
struct LoginInput {
    /// 사용자 이름 (SQLite 는 쓰지 않는다). 바꾸면 접속 정보에 저장한다
    #[serde(default)]
    user: Option<String>,
    /// 비밀번호 (SQLite 는 암호화 키). 메모리에만 둔다
    password: String,
}

/// URL 의 사용자 이름을 바꾼다 (`scheme://user@host...`). 사용자 이름이 들어갈 자리가 없는 URL 은 그대로
fn with_url_user(url: &str, user: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    if scheme.starts_with("sqlite") {
        return url.to_string();
    }
    let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let host = authority.rfind('@').map(|at| &authority[at + 1..]).unwrap_or(authority);
    let user = percent_encode_component(user);
    if user.is_empty() {
        format!("{scheme}://{host}{}", &rest[auth_end..])
    } else {
        format!("{scheme}://{user}@{host}{}", &rest[auth_end..])
    }
}

/// URL 구성 요소 퍼센트 인코딩 (JavaScript encodeURIComponent 와 같은 문자를 남긴다)
fn percent_encode_component(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// 비밀번호를 저장하지 않는 접속에 접속: 입력받은 사용자 이름·비밀번호로 실제로 연결해 보고, 성공하면 비밀번호를 메모리에만 둔다
/// (앱이 켜져 있는 동안 다시 묻지 않음). 사용자 이름이 바뀌었으면 접속 정보에 저장한다. 실패하면 400 과 오류 내용
async fn login_connection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<LoginInput>,
) -> Result<Json<ConnectionProfile>, (StatusCode, String)> {
    let profile = state.profiles.lock().unwrap().iter().find(|p| p.id == id).cloned();
    let Some(profile) = profile else {
        return Err((StatusCode::NOT_FOUND, "connection not found".into()));
    };
    let stripped = store::split_secret(&profile.connection_url).0;
    let base = match input.user.as_deref().map(str::trim) {
        Some(user) => with_url_user(&stripped, user),
        None => stripped.clone(),
    };
    let full = store::join_secret(&base, &percent_encode_component(&input.password));
    if full == base && !input.password.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "enter the user name".into()));
    }
    // 실제로 연결해 본다 (풀을 거치지 않음)
    let kind = cache::kind_of_url(&full);
    let driver = state.factory.get_driver(kind).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    match tokio::time::timeout(std::time::Duration::from_secs(30), driver.connect(&full)).await {
        Ok(Ok(_conn)) => {}
        Ok(Err(e)) => return Err((StatusCode::BAD_REQUEST, e.to_string())),
        Err(_) => return Err((StatusCode::BAD_REQUEST, "connection timed out (30s)".into())),
    }
    let user_changed = base != stripped;
    let updated = {
        let mut list = state.profiles.lock().unwrap();
        let Some(slot) = list.iter_mut().find(|p| p.id == id) else {
            return Err((StatusCode::NOT_FOUND, "connection not found".into()));
        };
        let old_url = slot.connection_url.clone();
        slot.connection_url = full.clone();
        slot.secret_missing = false;
        (slot.clone(), old_url)
    };
    let (updated, old_url) = updated;
    if old_url != full {
        state.pool.close(&old_url);
        state.tx.close_where(|u| u == old_url);
    }
    // 비밀번호를 저장하는 접속이면 입력한 비밀번호를 저장소에, 아니면 사용자 이름만 파일에 저장한다
    if user_changed || updated.save_password {
        persist_profiles(&state).await;
    }
    Ok(Json(secrets::public_profile(&updated)))
}

async fn delete_connection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> StatusCode {
    // 잠금은 블록 안에서만 잡는다 (await 를 넘어 들고 있으면 핸들러 future 가 Send 가 아니게 된다)
    let (removed_url, deleted, still_used) = {
        let mut list = state.profiles.lock().unwrap();
        let removed_url = list.iter().find(|p| p.id == id).map(|p| p.connection_url.clone());
        let before = list.len();
        list.retain(|p| p.id != id);
        let deleted = list.len() < before;
        // 같은 URL 을 쓰는 다른 프로필이 없으면 캐시 삭제
        let still_used = removed_url
            .as_ref()
            .map(|u| list.iter().any(|p| cache::ukey(&p.connection_url) == cache::ukey(u)))
            .unwrap_or(true);
        (removed_url, deleted, still_used)
    };
    if let (true, false, Some(url)) = (deleted, still_used, removed_url.clone()) {
        cache::drop_connection(&state, &url);
    }
    if deleted {
        // 지운 접속의 실행 기록도 지운다 (SQL 에 민감한 값이 있을 수 있음)
        state.history.remove_connection(&id);
    }
    if let (true, Some(url)) = (deleted, removed_url) {
        if !state.profiles.lock().unwrap().iter().any(|p| p.connection_url == url) {
            state.pool.close(&url);
            state.tx.close_where(|u| u == url);
        }
    }
    if deleted {
        if let Some(store) = &state.store {
            store.delete_cache(&id);
            store.delete_secret(&id);
        }
        persist_profiles(&state).await;
    }
    if deleted { StatusCode::NO_CONTENT } else { StatusCode::NOT_FOUND }
}

#[derive(Deserialize)]
struct FormatRequest {
    sql: String,
    /// 토큰화·구문 분석 방언. 없으면 범용 방언.
    #[serde(default)]
    kind: Option<DatabaseKind>,
    /// 문장을 실행할 수 있는 DB 들 (멀티 DB 탭의 대상). `kind` 까지 하나라도 MySQL 이나 SQL Server 면 이름의 대소문자를 그대로 둔다
    #[serde(default)]
    targets: Vec<DatabaseKind>,
    /// "layout"(기본) | "ast"
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Serialize)]
struct FormatResponse {
    formatted: String,
}

async fn format_sql(
    State(state): State<AppState>,
    Json(payload): Json<FormatRequest>,
) -> Json<FormatResponse> {
    let mode = match payload.mode.as_deref() {
        Some("ast") => FormatMode::Ast,
        _ => FormatMode::Layout,
    };
    let kind = payload.kind.unwrap_or(DatabaseKind::Custom);
    let mut targets = payload.targets;
    targets.push(kind);
    // sqlparser 는 Oracle 의 q 따옴표를 모른다
    let plain = if kind == DatabaseKind::Oracle { db_core::plain_q_quotes(&payload.sql) } else { None };
    let plain = plain.as_deref().unwrap_or(&payload.sql);
    let formatted = state.formatter.format_for(&payload.sql, plain, validate::dialect_for(kind).as_ref(), mode, &targets);
    Json(FormatResponse { formatted })
}

#[derive(Deserialize)]
struct ExtractRequest {
    sql: String,
    /// 접속한 DB. JSON_OBJECT 의 `키:값` 콜론을 받는 DB 에서만 변수로 보지 않는다
    #[serde(default)]
    kind: Option<DatabaseKind>,
}

#[derive(Serialize)]
struct ExtractResponse {
    variables: Vec<String>,
}

async fn extract_variables(
    State(state): State<AppState>,
    Json(payload): Json<ExtractRequest>,
) -> Json<ExtractResponse> {
    let binder = state.binder.lock().unwrap();
    let vars = binder.extract_variables(&payload.sql, payload.kind.unwrap_or(DatabaseKind::Custom));
    Json(ExtractResponse { variables: vars })
}

#[derive(Deserialize)]
struct ExecuteRequest {
    targets: Vec<TargetDto>,
    /// 한 번에 가져올 행 수. 지정하면(대상이 1개일 때) 커서로 첫 청크만 읽고 나머지는 /api/query/fetch 로 가져온다.
    #[serde(default)]
    fetch_size: Option<usize>,
    /// true 면 커넥션 풀을 쓰지 않고 새로 연결한다 (접속 테스트)
    #[serde(default)]
    no_pool: bool,
    /// 수동 커밋 모드 세션 ID (콘솔 탭). 지정하면 풀 대신 그 세션의 전용 연결에서 실행한다 (대상 1개만)
    #[serde(default)]
    tx_session: Option<String>,
    /// 브라우저가 붙인 실행 ID. 있으면 /api/query/cancel 로 이 실행을 취소할 수 있다
    #[serde(default)]
    run_id: Option<String>,
    /// 실행 시간 제한(초). 넘으면 DB 쪽에서 문장을 멈춘다 (취소와 같은 방식). 없거나 0 이면 제한 없음
    #[serde(default)]
    timeout_secs: Option<u64>,
    /// 사용자가 실행한 문장이면 true: 실행 기록에 남긴다 (대상 ID = 접속 ID). 앱 내부 조회는 남기지 않는다
    #[serde(default)]
    history: bool,
    /// 임시 연결로 실행한다: 풀의 최대 연결 수와 상관없이 새로 연결하고, 결과(커서)를 닫으면 그 연결도 닫는다.
    /// 가용 연결을 모두 쓰는 중에 사용자가 새 결과 그리드를 열기로 한 경우
    #[serde(default)]
    extra_connection: bool,
}

#[derive(Deserialize)]
struct TargetDto {
    id: String,
    kind: DatabaseKind,
    connection_url: String,
    sql: String,
    /// 본 쿼리 전에 같은 세션에서 실행할 문장들
    #[serde(default)]
    pre_statements: Vec<String>,
    /// 바인딩 변수 입력값 (변수명 → 값)
    #[serde(default)]
    variables: HashMap<String, String>,
}

#[derive(Serialize)]
struct ExecutionResponse {
    outcomes: Vec<OutcomeDto>,
}

#[derive(Serialize)]
struct OutcomeDto {
    target_id: String,
    success: bool,
    data: Option<db_core::QueryResult>,
    error: Option<String>,
    /// 실제로 DB 에 전달된 SQL (변수 치환 후)
    executed_sql: Option<String>,
    /// 더 가져올 행이 남았을 때 커서 ID
    cursor_id: Option<String>,
    has_more: bool,
    /// 수동 커밋 세션에서 실행했을 때: 커밋/롤백하지 않은 변경이 있는지
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_pending: Option<bool>,
    /// 수동 커밋 세션의 연결 상태를 알 수 없어 닫았다(커밋하지 않은 변경은 롤백됨): 이전 작업이 도중에 끊겼거나 취소로 실행을 버림
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    tx_reset: bool,
}

impl OutcomeDto {
    /// 성공. 커서가 있으면 더 가져올 행이 남아 있다
    fn ok(target_id: String, data: db_core::QueryResult, executed_sql: Option<String>, cursor_id: Option<String>, tx_pending: Option<bool>) -> Self {
        Self { target_id, success: true, data: Some(data), error: None, executed_sql, has_more: cursor_id.is_some(), cursor_id, tx_pending, tx_reset: false }
    }

    fn fail(target_id: String, error: String, executed_sql: Option<String>, tx_pending: Option<bool>) -> Self {
        Self { target_id, success: false, data: None, error: Some(error), executed_sql, cursor_id: None, has_more: false, tx_pending, tx_reset: false }
    }
}

/// 접속 URL 의 풀 설정: 프로필(비밀번호를 뺀 URL 이 같은 것)의 값, 없으면 기본
pub(crate) fn pool_config(state: &AppState, url: &str) -> PoolConfig {
    let mut cfg = PoolConfig::default();
    if let Some(p) = cache::profile_for_url(&state.profiles.lock().unwrap(), url) {
        if let Some(n) = p.pool_max {
            cfg.max_size = n.clamp(1, 50) as usize;
        }
        if let Some(s) = p.pool_idle_secs {
            cfg.idle_timeout = std::time::Duration::from_secs(s.clamp(10, 86_400));
        }
    }
    cfg
}

#[derive(Deserialize)]
struct PoolRequest {
    connection_url: String,
}

#[derive(Serialize)]
struct PoolStatusResponse {
    max_size: usize,
    in_use: usize,
    idle: usize,
    /// 열린 커서(가져오는 중인 결과)가 쥐고 있는 연결
    fetching: usize,
    /// 최대 연결 수 밖에서 연 임시 연결 (in_use/fetching 에 포함)
    extra: usize,
    /// 지금까지 새로 연 연결 수 / 풀에서 재사용한 횟수
    opened: u64,
    reused: u64,
    idle_timeout_secs: u64,
    /// 이 접속에 열려 있는 수동 커밋 세션 수 (풀과 별도로 연결을 하나씩 쥔다)
    sessions: usize,
    /// 접속 중인지: 한 번 연결한 뒤 접속 끊기(또는 접속 정보 수정/삭제) 전까지 true.
    /// 쉬는 동안 연결이 잠시 0개여도 접속 상태는 유지된다 (다음 실행이 다시 연결)
    connected: bool,
}

/// 접속 하나의 커넥션 풀 상태 (아직 쓰지 않았으면 0)
async fn pool_status(State(state): State<AppState>, Json(req): Json<PoolRequest>) -> Json<PoolStatusResponse> {
    let cfg = pool_config(&state, &req.connection_url);
    let s = state.pool.stats(&req.connection_url);
    Json(PoolStatusResponse {
        max_size: s.as_ref().map_or(cfg.max_size, |s| s.max_size),
        in_use: s.as_ref().map_or(0, |s| s.in_use),
        idle: s.as_ref().map_or(0, |s| s.idle),
        fetching: s.as_ref().map_or(0, |s| s.fetching),
        extra: s.as_ref().map_or(0, |s| s.extra),
        opened: s.as_ref().map_or(0, |s| s.opened),
        reused: s.as_ref().map_or(0, |s| s.reused),
        idle_timeout_secs: cfg.idle_timeout.as_secs(),
        sessions: state.tx.find_where(|u| u == req.connection_url).len(),
        // 첫 연결을 여는 중인 풀은 아직 접속 전 (실패하면 풀이 지워진다)
        connected: s.as_ref().is_some_and(|s| s.opened > 0),
    })
}

/// 저장된 접속 중 접속 중인 것 (풀이 있거나 수동 커밋 세션이 하나라도 있음).
/// 풀은 접속 끊기 전까지 남으므로, 쉬는 동안 연결이 잠시 0개여도 접속 중으로 본다.
/// 사이드바가 접속 중인 커넥션의 오브젝트 트리를 함께 보여 주는 데 쓴다. 접속 ID 만 돌려준다 (URL 은 보내지 않는다)
async fn pool_connected(State(state): State<AppState>) -> Json<Vec<String>> {
    let profiles: Vec<(String, String)> = state.profiles.lock().unwrap().iter().map(|p| (p.id.clone(), p.connection_url.clone())).collect();
    let ids = profiles
        .into_iter()
        .filter(|(_, url)| {
            let open = state.pool.stats(url).is_some_and(|s| s.opened > 0);
            open || !state.tx.find_where(|u| u == url).is_empty()
        })
        .map(|(id, _)| id)
        .collect();
    Json(ids)
}

#[derive(Deserialize)]
struct DisconnectRequest {
    connection_url: String,
    /// true 면 커밋하지 않은 변경이 있거나 실행 중인 세션도 닫는다 (변경은 DB 가 롤백)
    #[serde(default)]
    force: bool,
}

#[derive(Serialize)]
struct DisconnectResponse {
    /// 접속을 끊었는지 (false 면 아래 이유로 멈춤: force 로 다시 요청)
    disconnected: bool,
    /// 커밋하지 않은 변경이 있는 세션 ID
    pending_sessions: Vec<String>,
    /// 실행 중이라 상태를 확인하지 못한 세션 ID
    busy_sessions: Vec<String>,
    /// 닫은 수동 커밋 세션 ID
    closed_sessions: Vec<String>,
}

/// 접속 하나를 끊는다: 풀 연결, 수동 커밋 세션, 결과 커서를 모두 닫는다.
/// 사용 중인 풀 연결은 실행이 끝나 반납될 때 닫힌다. 다음 실행은 새로 연결한다.
async fn pool_disconnect(State(state): State<AppState>, Json(req): Json<DisconnectRequest>) -> Json<DisconnectResponse> {
    let url = req.connection_url.as_str();
    let sessions = state.tx.find_where(|u| u == url);
    let mut pending_sessions = Vec::new();
    let mut busy_sessions = Vec::new();
    for (id, session) in &sessions {
        match session.try_lock() {
            Ok(s) if s.pending => pending_sessions.push(id.clone()),
            Ok(_) => {}
            Err(_) => busy_sessions.push(id.clone()),
        }
    }
    if !req.force && (!pending_sessions.is_empty() || !busy_sessions.is_empty()) {
        return Json(DisconnectResponse { disconnected: false, pending_sessions, busy_sessions, closed_sessions: Vec::new() });
    }
    let closed_sessions: Vec<String> = sessions.into_iter().map(|(id, _)| id).collect();
    state.tx.close_where(|u| u == url);
    let cursors: Vec<CursorSession> = {
        let mut map = state.cursors.lock().unwrap();
        let ids: Vec<String> = map.iter().filter(|(_, c)| c.url == url).map(|(k, _)| k.clone()).collect();
        ids.into_iter().filter_map(|k| map.remove(&k)).collect()
    };
    drop(cursors);
    state.pool.close(url);
    Json(DisconnectResponse { disconnected: true, pending_sessions, busy_sessions, closed_sessions })
}

/// 접속 하나의 풀을 비운다 (유휴 연결 종료, 사용 중인 연결은 끝나면 닫힘)
async fn pool_close(State(state): State<AppState>, Json(req): Json<PoolRequest>) -> StatusCode {
    state.pool.close(&req.connection_url);
    StatusCode::NO_CONTENT
}

async fn execute_query(
    State(state): State<AppState>,
    Json(payload): Json<ExecuteRequest>,
) -> Json<ExecutionResponse> {
    // 취소 요청을 받을 수 있게 등록한다 (응답을 돌려줄 때 지운다)
    let reg = CancelRegistration::new(&state.runs, payload.run_id.clone());
    // 실행 시간 제한: 시간이 지나면 취소와 같은 방식으로 DB 쪽에서 문장을 멈춘다
    let timeout = payload.timeout_secs.filter(|s| *s > 0);
    let timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let timer = timeout.map(|secs| {
        let (token, flag) = (reg.token.clone(), Arc::clone(&timed_out));
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            token.cancel();
        })
    });
    // 실행 기록: 사용자가 실행한 문장만 (접속 테스트는 제외). 변수 치환 전 SQL 을 남긴다
    let record: Vec<(String, String)> = if payload.history && !payload.no_pool {
        payload.targets.iter().map(|t| (t.id.clone(), t.sql.clone())).collect()
    } else {
        vec![]
    };
    let started = std::time::Instant::now();
    let Json(mut resp) = run_query(&state, payload, reg.token.clone()).await;
    if let Some(t) = timer {
        t.abort();
    }
    if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
        // 시간 제한으로 멈춘 실행은 사용자 취소와 구분해 알린다 (화면은 사용자 취소만 조용히 끝낸다)
        let cancelled = db_core::DbError::Cancelled.to_string();
        for o in resp.outcomes.iter_mut() {
            if let Some(e) = o.error.as_mut().filter(|e| e.starts_with(&cancelled)) {
                *e = e.replacen(&cancelled, &format!("Query timed out after {} s and was cancelled", timeout.unwrap_or_default()), 1);
            }
        }
    }
    drop(reg);
    // 실행 로그: 접속 ID, 걸린 시간, 행 수 또는 오류 (SQL 문은 남기지 않는다)
    for o in &resp.outcomes {
        match (&o.data, &o.error) {
            (Some(d), _) => tracing::info!(target: "db_server::query", "run conn={} {}ms rows={} affected={}", o.target_id, d.execution_time_ms, d.total_rows, d.affected_rows),
            (None, Some(e)) => tracing::warn!(target: "db_server::query", "run conn={} failed: {}", o.target_id, e.lines().next().unwrap_or("")),
            _ => {}
        }
    }
    for (id, sql) in record {
        let Some(o) = resp.outcomes.iter().find(|o| o.target_id == id) else { continue };
        let data = o.data.as_ref();
        state.history.add(history::HistoryEntry {
            time_ms: history::now_ms(),
            connection_id: id,
            sql,
            success: o.success,
            error: o.error.clone(),
            duration_ms: data.map_or(started.elapsed().as_millis() as u64, |d| d.execution_time_ms),
            rows: data.filter(|d| !d.columns.is_empty()).map(|d| d.total_rows as u64),
            affected: data.filter(|d| d.columns.is_empty()).map(|d| d.affected_rows),
        });
    }
    Json(resp)
}

/// 쿼리 실행 본체 (취소 토큰은 execute_query 가 만든다)
async fn run_query(state: &AppState, payload: ExecuteRequest, cancel_token: CancellationToken) -> Json<ExecutionResponse> {
    let state = state.clone();

    // 사용자가 입력한 변수 값을 SQL 에 반영 (드라이버가 파라미터 바인딩을 지원하지 않아 리터럴로 치환)
    let query_targets: Vec<QueryTarget> = {
        let binder = state.binder.lock().unwrap();
        payload
            .targets
            .into_iter()
            .map(|t| {
                let sql = if t.variables.is_empty() {
                    t.sql
                } else {
                    binder.inline_literals(&t.sql, &t.variables, t.kind)
                };
                QueryTarget {
                    pool: (!payload.no_pool).then(|| PoolConfig { extra: payload.extra_connection, ..pool_config(&state, &t.connection_url) }),
                    id: t.id,
                    kind: t.kind,
                    connection_url: t.connection_url,
                    sql,
                    params: vec![],
                    pre: t.pre_statements,
                }
            })
            .collect()
    };

    // 수동 커밋 모드: 콘솔 탭의 전용 세션에서 실행한다 (풀을 쓰지 않음)
    if let Some(sid) = payload.tx_session.as_deref() {
        let outcome = match <[QueryTarget; 1]>::try_from(query_targets) {
            Ok([target]) => match read_only_violation(&state, &target) {
                Some(e) => OutcomeDto::fail(target.id.clone(), e, Some(executed_sql_of(&target)), None),
                None => execute_in_session(&state, sid, target, payload.fetch_size, cancel_token.clone()).await,
            },
            Err(_) => OutcomeDto::fail(String::new(), "a manual-commit session runs on exactly one connection".into(), None, None),
        };
        return Json(ExecutionResponse { outcomes: vec![outcome] });
    }

    // 로그에는 선행 문장도 함께 보여준다
    let executed: HashMap<String, String> = query_targets.iter().map(|t| (t.id.clone(), executed_sql_of(t))).collect();

    // 청크 페칭: 대상이 하나이고 fetch_size 가 지정되면 커서로 첫 청크만 읽는다
    if let (Some(size), [target]) = (payload.fetch_size.filter(|n| *n > 0), query_targets.as_slice()) {
        let size = size.min(1_000_000);
        let executed_sql = executed.get(&target.id).cloned();
        if let Some(e) = read_only_violation(&state, target) {
            return Json(ExecutionResponse { outcomes: vec![OutcomeDto::fail(target.id.clone(), e, executed_sql, None)] });
        }
        let outcome = match execute_first_chunk_pooled(&state.factory, Some(&state.pool), target, size, cancel_token).await {
            Ok((data, cursor)) => {
                let cursor_id = cursor.map(|c| register_cursor(&state, &target.connection_url, c));
                OutcomeDto::ok(target.id.clone(), data, executed_sql, cursor_id, None)
            }
            Err(e) => OutcomeDto::fail(target.id.clone(), e.to_string(), executed_sql, None),
        };
        return Json(ExecutionResponse { outcomes: vec![outcome] });
    }

    // 읽기 전용 접속에서 조회가 아닌 문장을 받은 대상은 실행하지 않고 오류로 돌려준다 (나머지 대상은 그대로 실행)
    let mut blocked: Vec<OutcomeDto> = Vec::new();
    let mut runnable: Vec<QueryTarget> = Vec::with_capacity(query_targets.len());
    for target in query_targets {
        match read_only_violation(&state, &target) {
            Some(e) => blocked.push(OutcomeDto::fail(target.id.clone(), e, executed.get(&target.id).cloned(), None)),
            None => runnable.push(target),
        }
    }

    let results = ParallelQueryExecutor::execute_parallel_pooled(&state.factory, Some(&state.pool), runnable, cancel_token).await;

    let mut outcomes: Vec<OutcomeDto> = results
        .into_iter()
        .map(|o| {
            let executed_sql = executed.get(&o.target_id).cloned();
            match o.result {
                Ok(qr) => OutcomeDto::ok(o.target_id, qr, executed_sql, None, None),
                Err(e) => OutcomeDto::fail(o.target_id, e.to_string(), executed_sql, None),
            }
        })
        .collect();
    outcomes.append(&mut blocked);

    Json(ExecutionResponse { outcomes })
}

#[derive(Deserialize)]
struct ClassifyRequest {
    kind: DatabaseKind,
    statements: Vec<String>,
}

#[derive(Serialize)]
struct ClassifyResponse {
    /// 문장마다: 조회(또는 트랜잭션 제어)가 아니어서 데이터·스키마·세션을 바꿀 수 있는지
    writes: Vec<bool>,
}

/// 문장들이 조회가 아닌지 판정한다. 운영 환경 실행 확인이 읽기 전용 접속 차단(readonly.rs)과 같은 기준을 쓰도록 한다
async fn classify_sql(Json(req): Json<ClassifyRequest>) -> Json<ClassifyResponse> {
    let writes = req.statements.iter().map(|sql| !readonly::is_read_only_statement(sql, req.kind)).collect();
    Json(ClassifyResponse { writes })
}

/// 이 접속 URL 이 읽기 전용으로 저장된 접속인지.
/// 요청이 접속 ID 를 알려 주면 그 접속의 설정, 아니면 같은 URL 의 접속 중 하나라도 읽기 전용이면 읽기 전용
fn is_read_only_connection(state: &AppState, url: &str) -> bool {
    let profiles = state.profiles.lock().unwrap();
    match cache::hinted_profile(&profiles, url) {
        Some(p) => p.read_only,
        None => profiles.iter().any(|p| p.connection_url == url && p.read_only),
    }
}

/// 읽기 전용 접속에서 실행할 수 없는 문장(선행 문장 포함)이 있으면 오류 메시지를 돌려준다
fn read_only_violation(state: &AppState, target: &QueryTarget) -> Option<String> {
    if !is_read_only_connection(state, &target.connection_url) {
        return None;
    }
    let allowed = target
        .pre
        .iter()
        .chain(std::iter::once(&target.sql))
        .all(|sql| readonly::is_read_only_statement(sql, target.kind));
    (!allowed).then(|| readonly::READ_ONLY_ERROR.to_string())
}

/// 로그에 보여줄 실행 SQL (선행 문장 포함)
fn executed_sql_of(t: &QueryTarget) -> String {
    t.pre.iter().map(String::as_str).chain(std::iter::once(t.sql.as_str())).collect::<Vec<_>>().join(";\n")
}

/// 세션 연결을 잡고 있던 이전 결과 커서를 닫는다 (다음 실행/커밋/롤백 전에)
fn close_session_cursor(state: &AppState, s: &mut TxSession) {
    if let Some(id) = s.cursor_id.take() {
        let cursor = state.cursors.lock().unwrap().remove(&id);
        drop(cursor);
    }
}

async fn execute_in_session(state: &AppState, sid: &str, target: QueryTarget, fetch_size: Option<usize>, token: CancellationToken) -> OutcomeDto {
    let executed_sql = Some(executed_sql_of(&target));
    let fail = |e: String, pending: Option<bool>| OutcomeDto::fail(target.id.clone(), e, executed_sql.clone(), pending);
    let session = match state.tx.open(&state.factory, sid, target.kind, &target.connection_url).await {
        Ok(s) => s,
        Err(e) => {
            // 다른 접속에 묶인 세션에 변경이 남아 있으면 그 상태를 그대로 알려 준다
            let pending = match state.tx.get(sid) {
                Some(s) => Some(s.lock().await.pending),
                None => None,
            };
            return fail(e.to_string(), pending);
        }
    };
    let mut s = session.lock().await;
    close_session_cursor(state, &mut s);
    // 상태를 알 수 없던 이전 세션을 닫고 새로 열었으면 이번 응답에서 알린다
    let reset = s.take_reset_notice();
    let run = match fetch_size.filter(|n| *n > 0) {
        Some(size) => s.execute_first_chunk(&target, size.min(1_000_000), token).await,
        None => s.execute(&target, token).await.map(|d| (d, None)),
    };
    // 취소하면서 실행을 버린 세션(DB 쪽 취소를 지원하지 않는 드라이버)은 연결 상태를 알 수 없으므로 닫는다.
    // 닫히면 DB 가 커밋하지 않은 변경을 롤백한다
    if s.is_unusable() {
        drop(s);
        state.tx.remove(sid);
        let msg = match run {
            Ok(_) => db_drivers::SESSION_CLOSED.to_string(),
            Err(e) => format!("{e}. {}", db_drivers::SESSION_CLOSED),
        };
        let mut out = fail(msg, Some(false));
        out.tx_reset = true;
        return out;
    }
    let mut out = match run {
        Ok((data, cursor)) => {
            let cursor_id = cursor.map(|c| register_cursor(state, &target.connection_url, c));
            s.cursor_id = cursor_id.clone();
            OutcomeDto::ok(target.id.clone(), data, executed_sql, cursor_id, Some(s.pending))
        }
        Err(e) => fail(e.to_string(), Some(s.pending)),
    };
    out.tx_reset = reset;
    out
}

#[derive(Deserialize)]
struct TxRequest {
    session_id: String,
}

#[derive(Deserialize)]
struct TxCloseRequest {
    session_id: String,
    /// true 면 커밋하고 닫는다 (기본: 롤백)
    #[serde(default)]
    commit: bool,
}

#[derive(Serialize)]
struct TxResponse {
    /// 세션이 아직 열려 있는지
    open: bool,
    /// 커밋/롤백하지 않은 변경이 있는지
    pending: bool,
    error: Option<String>,
}

impl TxResponse {
    /// 세션이 없거나 닫힘
    const CLOSED: Self = Self { open: false, pending: false, error: None };
}

/// 수동 커밋 세션 커밋 (세션은 수동 모드로 계속 열려 있다)
async fn tx_commit(State(state): State<AppState>, Json(req): Json<TxRequest>) -> Json<TxResponse> {
    let Some(session) = state.tx.get(&req.session_id) else {
        return Json(TxResponse::CLOSED);
    };
    let mut s = session.lock().await;
    close_session_cursor(&state, &mut s);
    let error = s.commit().await.err().map(|e| e.to_string());
    Json(TxResponse { open: true, pending: s.pending, error })
}

/// 수동 커밋 세션 롤백. 롤백이 실패하면(연결 끊김 등) 세션을 닫는다: 연결이 닫히면 DB 가 롤백한다.
async fn tx_rollback(State(state): State<AppState>, Json(req): Json<TxRequest>) -> Json<TxResponse> {
    let Some(session) = state.tx.get(&req.session_id) else {
        return Json(TxResponse::CLOSED);
    };
    let mut s = session.lock().await;
    close_session_cursor(&state, &mut s);
    if s.is_waiting_for_cancelled() {
        // 취소한 문장이 서버에서 끝나지 않아 연결을 쓸 수 없다. 모두 버리기로 했으므로 세션을 닫는다 (문장이 끝나면 롤백된다)
        drop(s);
        state.tx.remove(&req.session_id);
        return Json(TxResponse::CLOSED);
    }
    match s.rollback().await {
        Ok(()) => Json(TxResponse { open: true, pending: false, error: None }),
        Err(e) => {
            drop(s);
            state.tx.remove(&req.session_id);
            Json(TxResponse { open: false, pending: false, error: Some(format!("{e}. The session was closed.")) })
        }
    }
}

/// 수동 커밋 세션을 닫는다 (자동 커밋으로 전환, 탭 닫기). `commit` 이 true 인데 커밋이 실패하면 세션을 남긴다.
async fn tx_close(State(state): State<AppState>, Json(req): Json<TxCloseRequest>) -> Json<TxResponse> {
    let Some(session) = state.tx.get(&req.session_id) else {
        return Json(TxResponse::CLOSED);
    };
    let mut s = session.lock().await;
    close_session_cursor(&state, &mut s);
    if req.commit {
        if let Err(e) = s.commit().await {
            return Json(TxResponse { open: true, pending: s.pending, error: Some(e.to_string()) });
        }
    } else {
        // 실패해도 연결을 닫으면 DB 가 롤백한다
        let _ = s.rollback().await;
    }
    drop(s);
    state.tx.remove(&req.session_id);
    Json(TxResponse::CLOSED)
}

#[derive(Deserialize)]
struct TxStatusRequest {
    session_ids: Vec<String>,
}

#[derive(Deserialize)]
struct HeartbeatRequest {
    /// 브라우저 페이지 ID (페이지를 열 때마다 새로 만든다)
    client_id: String,
    /// 이 페이지가 가진 세션 ID (콘솔 탭 ID)
    session_ids: Vec<String>,
}

/// 브라우저가 살아 있다고 알린다. 알린 세션은 강제 종료 대상에서 빠지고, 열려 있는 세션의 대기 변경 여부를 돌려준다
/// (빠진 ID 는 닫혔거나 비활성으로 강제 종료된 세션).
async fn tx_heartbeat(State(state): State<AppState>, Json(req): Json<HeartbeatRequest>) -> Json<HashMap<String, bool>> {
    let mut out = HashMap::new();
    for (id, session) in state.tx.heartbeat(&req.client_id, &req.session_ids) {
        out.insert(id, session.lock().await.pending);
    }
    Json(out)
}

/// 열려 있는 세션의 대기 중인 변경 여부 (세션 ID → pending). 닫혔거나 없는 세션은 빠진다.
async fn tx_status(State(state): State<AppState>, Json(req): Json<TxStatusRequest>) -> Json<HashMap<String, bool>> {
    let mut out = HashMap::new();
    for id in req.session_ids {
        if let Some(session) = state.tx.get(&id) {
            out.insert(id, session.lock().await.pending);
        }
    }
    Json(out)
}

#[derive(Deserialize)]
struct ApplySqlRequest {
    diff: RowDiff,
    dialect: DatabaseKind,
}

#[derive(Serialize)]
struct ApplySqlResponse {
    sql: Option<String>,
    error: Option<String>,
}

async fn generate_apply_sql(
    Json(payload): Json<ApplySqlRequest>,
) -> Json<ApplySqlResponse> {
    match SqlReverseGenerator::generate_sql(&payload.diff, payload.dialect) {
        Ok(sql) => Json(ApplySqlResponse {
            sql: Some(sql),
            error: None,
        }),
        Err(e) => Json(ApplySqlResponse {
            sql: None,
            error: Some(e.to_string()),
        }),
    }
}

#[derive(Deserialize)]
struct ValidateRequest {
    sql: String,
    kind: DatabaseKind,
    connection_url: Option<String>,
}

#[derive(Serialize)]
struct ValidateResponse {
    markers: Vec<validate::Marker>,
    /// 스키마(테이블/컬럼) 검증을 수행했는지 여부
    schema_checked: bool,
}

async fn validate_sql(
    State(state): State<AppState>,
    Json(req): Json<ValidateRequest>,
) -> Json<ValidateResponse> {
    // 바인딩 변수는 같은 길이의 더미 값으로 가려 위치를 보존
    let masked = state.binder.lock().unwrap().mask_variables(&req.sql, req.kind);
    let schema = match &req.connection_url {
        Some(url) => cache::schema_for_validation(&state, req.kind, url),
        None => None,
    };
    // SQL Server 접속에 NOLOCK 경고 옵션이 켜져 있으면 SELECT 의 테이블 힌트도 검사한다
    let nolock = req.kind == DatabaseKind::Mssql
        && req.connection_url.as_deref().is_some_and(|url| {
            let key = cache::ukey(url);
            let profiles = state.profiles.lock().unwrap();
            match cache::hinted_profile(&profiles, url) {
                Some(p) => p.warn_nolock,
                None => profiles.iter().any(|p| p.warn_nolock && cache::ukey(&p.connection_url) == key),
            }
        });
    let names = req.connection_url.as_deref().filter(|_| schema.is_some()).map(|url| cache::names_for_validation(&state, url));
    let markers = validate::validate_full(&masked, req.kind, schema.as_ref(), names.as_ref(), validate::Checks { nolock });
    Json(ValidateResponse { markers, schema_checked: schema.is_some() })
}

// ------------------------------------------------------------------ 그리드 편집 컨텍스트 / 적용

#[derive(Deserialize)]
struct GridContextRequest {
    sql: String,
    kind: DatabaseKind,
    connection_url: String,
}

#[derive(Serialize)]
struct GridContextResponse {
    /// 단일 테이블 SELECT 일 때만 값이 있다 (편집 가능)
    table: Option<String>,
    schema: Option<String>,
    primary_keys: Vec<String>,
}

/// 결과를 만든 SQL 이 단일 테이블 SELECT 인지 판별하고, 테이블과 PK 를 돌려준다.
async fn grid_context(
    State(state): State<AppState>,
    Json(req): Json<GridContextRequest>,
) -> Json<GridContextResponse> {
    let masked = state.binder.lock().unwrap().mask_variables(&req.sql, req.kind);
    let masked = if req.kind == DatabaseKind::Oracle { db_core::plain_q_quotes(&masked).unwrap_or(masked) } else { masked };
    let none = GridContextResponse { table: None, schema: None, primary_keys: vec![] };

    // 동기 블록: 파서/방언 객체(Send 아님)가 await 지점을 넘지 않도록 분리
    let parsed: Option<(String, Option<String>)> = (|| {
        let dialect = validate::dialect_for(req.kind);
        let statements = sqlparser::parser::Parser::parse_sql(dialect.as_ref(), &masked).ok()?;
        let [sqlparser::ast::Statement::Query(query)] = statements.as_slice() else { return None };
        if query.with.is_some() {
            return None;
        }
        let sqlparser::ast::SetExpr::Select(select) = query.body.as_ref() else { return None };
        let [from] = select.from.as_slice() else { return None };
        if !from.joins.is_empty() {
            return None;
        }
        let sqlparser::ast::TableFactor::Table { name, .. } = &from.relation else { return None };
        // Oracle 은 따옴표 없는 식별자를 대문자로 저장하므로 대문자로 맞춘다 (생성되는 SQL 은 따옴표로 감싸므로 필수)
        let fold_upper = req.kind == DatabaseKind::Oracle;
        let idents: Vec<String> = name
            .0
            .iter()
            .filter_map(|p| p.as_ident())
            .map(|i| if fold_upper && i.quote_style.is_none() { i.value.to_uppercase() } else { i.value.clone() })
            .collect();
        let table = idents.last().cloned()?;
        let schema = if idents.len() >= 2 { Some(idents[idents.len() - 2].clone()) } else { None };
        Some((table, schema))
    })();
    let Some((table, schema)) = parsed else {
        return Json(none);
    };

    // PK 조회 실패 시 빈 목록 → 프론트가 행 전체 값 매칭(낙관적 락)으로 대체
    // Oracle: 스키마를 생략한 테이블은 접속 사용자의 스키마
    let oracle_user = (req.kind == DatabaseKind::Oracle)
        .then(|| db_drivers::oracle::parse_oracle_url(&req.connection_url).map(|t| t.user.to_uppercase()).ok())
        .flatten();
    // 캐시에 있으면 DB 접속 없이 즉시 사용 (Oracle 은 스키마 생략 시 접속 사용자 스키마에서 찾는다)
    let cache_schema = if req.kind == DatabaseKind::Oracle { schema.as_deref().or(oracle_user.as_deref()) } else { schema.as_deref() };
    let cached = cache::cached_primary_keys(&state, &req.connection_url, cache_schema, &table);
    // Oracle: 스키마 없이 쓴 이름이 자기 스키마에 없으면 시노님(개인 → 공용)이 가리키는 다른 스키마의 테이블이다.
    // 캐시에 시노님과 대상 테이블이 있으면 대상 테이블의 PK 를 쓴다
    let via_synonym = match (&cached, &oracle_user, &schema) {
        (None, Some(user), None) => cache::cached_synonym_target(&state, &req.connection_url, user, &table)
            .and_then(|(owner, name)| cache::cached_primary_keys(&state, &req.connection_url, Some(&owner), &name)),
        _ => None,
    };
    let primary_keys = match cached.into_iter().chain(via_synonym).find(|pks| !pks.is_empty()) {
        // 캐시에 PK 가 없다고 되어 있어도(캐시 뒤에 PK 를 만들었을 수 있음) DB 에 다시 묻는다
        Some(pks) => pks,
        None => {
            // 캐시가 아직 적재되지 않았으면(처음 접속 직후 등) DB 에서 바로 읽는다.
            // 스키마를 생략했으면 그 DB 의 현재 스키마(search_path / 현재 DB / 기본 스키마)에서 찾는다
            let live = async {
                let driver = state.factory.get_driver(req.kind).ok()?;
                let mut provider = driver.schema_provider(&req.connection_url).await.ok()?;
                let pk_schema = match (&schema, req.kind) {
                    (Some(s), _) => s.clone(),
                    (None, DatabaseKind::Oracle) => oracle_user.clone()?,
                    (None, DatabaseKind::Sqlite) => "main".to_string(),
                    (None, _) => provider.current_schema().await.ok().flatten()?,
                };
                let pks = provider.get_primary_keys(&pk_schema, &table).await.ok()?;
                if !pks.is_empty() || schema.is_some() {
                    return Some(pks);
                }
                // 자기 스키마에서 PK 를 못 찾았으면 시노님 대상 (Oracle 외에는 None)
                match provider.resolve_synonym(&table).await.ok().flatten() {
                    Some((owner, name)) => provider.get_primary_keys(&owner, &name).await.ok(),
                    None => Some(pks),
                }
            };
            tokio::time::timeout(std::time::Duration::from_secs(10), live)
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
        }
    };

    Json(GridContextResponse { table: Some(table), schema, primary_keys })
}

#[derive(Deserialize)]
struct GridApplyRequest {
    kind: DatabaseKind,
    connection_url: String,
    diffs: Vec<RowDiff>,
    /// true 면 SQL 만 생성하고 실행하지 않는다 (미리보기)
    #[serde(default)]
    dry_run: bool,
    /// 수동 커밋 세션 ID. 지정하면 그 세션의 트랜잭션 안에서 실행하고 커밋하지 않는다
    #[serde(default)]
    tx_session: Option<String>,
    /// 브라우저가 붙인 Apply ID. 있으면 /api/grid/apply/cancel 로 이 Apply 를 취소할 수 있다
    #[serde(default)]
    apply_id: Option<String>,
    /// 문장 재사용: UPDATE/INSERT/DELETE 를 바인드 변수 방식(값과 PK 조건만 자리표시자)으로 실행한다
    #[serde(default)]
    reuse_statements: bool,
}

#[derive(Deserialize)]
struct GridApplyProgressRequest {
    apply_id: String,
}

#[derive(Serialize)]
struct GridApplyProgressResponse {
    /// 지금 실행 중인 문장의 순번 (0부터). 아직 시작 전이거나 끝났으면 None
    current: Option<usize>,
}

/// 진행 중인 Apply 의 현재 문장 순번 (Apply ID → 순번). 화면이 문장 옆 진행 표시를 그리려고 읽는다
static APPLY_PROGRESS: std::sync::LazyLock<Mutex<HashMap<String, usize>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// Apply 가 끝나면(어떤 경로로든) 진행 기록을 지운다
struct ApplyProgress(Option<String>);

impl ApplyProgress {
    fn set(&self, i: usize) {
        if let Some(id) = &self.0 {
            APPLY_PROGRESS.lock().unwrap().insert(id.clone(), i);
        }
    }
}

impl Drop for ApplyProgress {
    fn drop(&mut self) {
        if let Some(id) = &self.0 {
            APPLY_PROGRESS.lock().unwrap().remove(id);
        }
    }
}

async fn grid_apply_progress(Json(req): Json<GridApplyProgressRequest>) -> Json<GridApplyProgressResponse> {
    Json(GridApplyProgressResponse { current: APPLY_PROGRESS.lock().unwrap().get(&req.apply_id).copied() })
}

#[derive(Deserialize)]
struct GridApplyCancelRequest {
    apply_id: String,
}

/// 진행 중인 작업(Apply, 쿼리 실행)의 취소 토큰. drop 되면 목록에서 지운다
struct CancelRegistration {
    list: Arc<Mutex<HashMap<String, CancellationToken>>>,
    id: Option<String>,
    token: CancellationToken,
}

impl CancelRegistration {
    fn new(list: &Arc<Mutex<HashMap<String, CancellationToken>>>, id: Option<String>) -> Self {
        let token = CancellationToken::new();
        if let Some(id) = &id {
            list.lock().unwrap().insert(id.clone(), token.clone());
        }
        Self { list: Arc::clone(list), id, token }
    }
}

impl Drop for CancelRegistration {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            self.list.lock().unwrap().remove(id);
        }
    }
}

#[derive(Deserialize)]
struct QueryCancelRequest {
    run_id: String,
}

/// 진행 중인 쿼리 실행을 취소한다: DB 에 실행 중인 문장을 멈추라고 요청한다 (cancel.rs).
/// 결과(취소 오류 또는 취소 전에 끝난 결과)는 원래 /api/query/execute 요청의 응답으로 알려 준다.
async fn query_cancel(State(state): State<AppState>, Json(req): Json<QueryCancelRequest>) -> StatusCode {
    if let Some(token) = state.runs.lock().unwrap().get(&req.run_id) {
        token.cancel();
    }
    StatusCode::NO_CONTENT
}

/// 진행 중인 Apply 를 취소한다. 커밋 전이면 그 Apply 의 변경을 롤백하고, 이미 끝났으면 아무 일도 하지 않는다.
/// 결과(롤백/커밋)는 원래 /api/grid/apply 요청의 응답으로 알려 준다.
async fn grid_apply_cancel(State(state): State<AppState>, Json(req): Json<GridApplyCancelRequest>) -> StatusCode {
    if let Some(token) = state.applies.lock().unwrap().get(&req.apply_id) {
        token.cancel();
    }
    StatusCode::NO_CONTENT
}

#[derive(Serialize)]
struct ExecutedStatement {
    sql: String,
    affected: u64,
}

#[derive(Serialize)]
struct GridApplyResponse {
    statements: Vec<ExecutedStatement>,
    committed: bool,
    error: Option<String>,
    /// 수동 커밋 세션에서 실행했을 때: 커밋/롤백하지 않은 변경이 있는지
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_pending: Option<bool>,
    /// 수동 커밋 세션을 닫았다 (연결 상태를 알 수 없음, 커밋하지 않은 변경은 롤백됨)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    tx_reset: bool,
}

fn apply_error(statements: Vec<ExecutedStatement>, msg: impl Into<String>) -> Json<GridApplyResponse> {
    Json(GridApplyResponse { statements, committed: false, error: Some(msg.into()), tx_pending: None, tx_reset: false })
}

/// 그리드 변경을 SQL 로 만들어 하나의 트랜잭션으로 실행한다.
/// 각 UPDATE 는 정확히 1행에 반영되어야 하며, 아니면 전체 롤백한다.
async fn grid_apply(
    State(state): State<AppState>,
    Json(req): Json<GridApplyRequest>,
) -> Json<GridApplyResponse> {
    // (실행할 SQL, 바인드 값, 화면/로그에 보여 줄 SQL). 문장 재사용이면 UPDATE 는 바인드 변수 방식
    let mut stmts: Vec<(String, Vec<db_core::BoundValue>, String)> = Vec::new();
    for diff in &req.diffs {
        let made = if req.reuse_statements {
            SqlReverseGenerator::generate_bound(diff, req.kind)
        } else {
            SqlReverseGenerator::generate_sql(diff, req.kind).map(|sql| (sql, Vec::new()))
        };
        match made {
            Ok((sql, values)) => {
                let shown = SqlReverseGenerator::describe_bound(&sql, &values, req.kind);
                let params = values.into_iter().enumerate().map(|(i, value)| db_core::BoundValue { name: (i + 1).to_string(), value }).collect();
                stmts.push((sql, params, shown));
            }
            Err(e) => return apply_error(vec![], e.to_string()),
        }
    }

    if req.dry_run {
        let statements = stmts.into_iter().map(|(_, _, sql)| ExecutedStatement { sql, affected: 0 }).collect();
        return Json(GridApplyResponse { statements, committed: false, error: None, tx_pending: None, tx_reset: false });
    }
    let progress = ApplyProgress(req.apply_id.clone());
    let shown: Vec<String> = stmts.iter().map(|(_, _, s)| s.clone()).collect();

    if is_read_only_connection(&state, &req.connection_url) {
        return apply_error(vec![], "read-only connection: changes cannot be applied");
    }

    // 취소 요청을 받을 수 있게 등록한다 (응답을 돌려줄 때 지운다)
    let reg = CancelRegistration::new(&state.applies, req.apply_id.clone());
    let cancel = reg.token.clone();

    // 수동 커밋 모드: 탭의 세션 트랜잭션 안에서 실행하고 커밋하지 않는다 (풀을 쓰지 않음)
    if let Some(sid) = req.tx_session.as_deref() {
        let session = match state.tx.open(&state.factory, sid, req.kind, &req.connection_url).await {
            Ok(s) => s,
            Err(e) => return apply_error(vec![], e.to_string()),
        };
        let mut s = session.lock().await;
        close_session_cursor(&state, &mut s);
        let reset = s.take_reset_notice();
        let bound = stmts.into_iter().map(|(sql, params, _)| (sql, params)).collect();
        let outcome = s.apply_bound(bound, &cancel, &|i| progress.set(i)).await;
        let statements = outcome
            .statements
            .into_iter()
            .enumerate()
            .map(|(i, (sql, affected))| ExecutedStatement { sql: shown.get(i).cloned().unwrap_or(sql), affected })
            .collect();
        // 취소하면서 실행을 버린 세션은 닫는다 (DB 가 커밋하지 않은 변경을 롤백)
        if s.is_unusable() {
            drop(s);
            state.tx.remove(sid);
            return Json(GridApplyResponse { statements, committed: false, error: outcome.error, tx_pending: Some(false), tx_reset: true });
        }
        return Json(GridApplyResponse { statements, committed: false, error: outcome.error, tx_pending: Some(s.pending), tx_reset: reset });
    }

    // 커넥션 풀에서 빌린다. 트랜잭션을 깔끔히 끝내지 못한 연결(롤백/커밋 실패)은 풀에 돌려보내지 않는다
    let cfg = pool_config(&state, &req.connection_url);
    let mut pooled = match state.pool.acquire(&state.factory, req.kind, &req.connection_url, &cfg).await {
        Ok(c) => c,
        Err(e) => return apply_error(vec![], e.to_string()),
    };
    // 트랜잭션이 끝날 때(end_op)까지는 작업 중: 요청이 끊겨 도중에 버려지면 연결을 풀에 돌려보내지 않고 닫는다
    // (닫히면 DB 가 열린 트랜잭션을 롤백한다)
    pooled.begin_op();
    let handle = pooled.conn().cancel_handle();
    let conn = pooled.conn();
    if let Err(e) = conn.begin_transaction().await {
        pooled.discard();
        return apply_error(vec![], e.to_string());
    }

    let cancelled_msg = format!("{} Rolled back.", db_drivers::APPLY_CANCELLED);
    let mut done = Vec::new();
    for (i, (exec_sql, params, sql)) in stmts.into_iter().enumerate() {
        progress.set(i);
        // 문장 사이에서 취소됨: 아직 커밋하지 않았으므로 롤백한다
        if cancel.is_cancelled() {
            if conn.rollback().await.is_err() {
                pooled.discard();
            }
            pooled.end_op();
            return apply_error(done, cancelled_msg);
        }
        // 실행 중인 문장은 취소 신호와 경쟁시킨다: DB 쪽 취소를 지원하면 문장을 멈추고 연결을 그대로 쓰며,
        // 아니면(SQL Server) 실행을 버린다 (cancel.rs)
        let run = db_drivers::cancel::run_cancellable(handle.clone(), &cancel, conn.execute_statement(&exec_sql, &params, cancel.clone())).await;
        if !run.clean {
            // 실행을 버렸다: 롤백을 시도하되, 연결 상태를 알 수 없으므로 풀에 돌려보내지 않는다.
            // 롤백이 안 되어도 COMMIT 은 보내지 않았으므로 연결이 닫힐 때 DB 가 트랜잭션을 롤백한다
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), conn.rollback()).await;
            pooled.discard();
            done.push(ExecutedStatement { sql, affected: 0 });
            return apply_error(done, cancelled_msg);
        }
        if matches!(run.result, Err(db_core::DbError::Cancelled)) {
            // DB 쪽에서 문장을 멈췄다: 연결은 그대로 쓸 수 있으므로 롤백하고 끝낸다
            if conn.rollback().await.is_err() {
                pooled.discard();
            }
            pooled.end_op();
            done.push(ExecutedStatement { sql, affected: 0 });
            return apply_error(done, cancelled_msg);
        }
        match run.result {
            Ok(1) => done.push(ExecutedStatement { sql, affected: 1 }),
            Ok(n) => {
                if conn.rollback().await.is_err() {
                    pooled.discard();
                }
                pooled.end_op();
                done.push(ExecutedStatement { sql, affected: n });
                return apply_error(
                    done,
                    format!("{n} row(s) affected (expected 1): the row was changed or deleted by someone else. Rolled back."),
                );
            }
            Err(e) => {
                if conn.rollback().await.is_err() {
                    pooled.discard();
                }
                pooled.end_op();
                done.push(ExecutedStatement { sql, affected: 0 });
                return apply_error(done, format!("{e}. Rolled back."));
            }
        }
    }

    // 마지막 문장 뒤, 커밋 전에 취소됨: 롤백한다 (커밋을 보낸 뒤에는 취소할 수 없다)
    if cancel.is_cancelled() {
        if conn.rollback().await.is_err() {
            pooled.discard();
        }
        pooled.end_op();
        return apply_error(done, cancelled_msg);
    }
    if let Err(e) = conn.commit().await {
        let _ = conn.rollback().await;
        pooled.discard();
        return apply_error(done, e.to_string());
    }
    pooled.end_op();
    drop(reg);
    Json(GridApplyResponse { statements: done, committed: true, error: None, tx_pending: None, tx_reset: false })
}

// ------------------------------------------------------------------ 커서 (청크 더 가져오기)

fn register_cursor(state: &AppState, url: &str, cursor: Box<dyn RowCursor>) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let id = format!("cur-{:x}-{}", nanos, SEQ.fetch_add(1, Ordering::Relaxed));

    let mut map = state.cursors.lock().unwrap();
    // 상한 초과 시 가장 오래 안 쓴 커서부터 닫는다
    while map.len() >= MAX_CURSORS {
        let Some(oldest) = map.iter().min_by_key(|(_, s)| s.last_used).map(|(k, _)| k.clone()) else { break };
        map.remove(&oldest);
    }
    map.insert(
        id.clone(),
        CursorSession { cursor: Arc::new(tokio::sync::Mutex::new(cursor)), url: url.to_string(), last_used: std::time::Instant::now() },
    );
    id
}

#[derive(Deserialize)]
struct FetchRequest {
    cursor_id: String,
    /// 가져올 행 수. 생략하면 남은 행 전부.
    count: Option<usize>,
}

#[derive(Serialize)]
struct FetchResponse {
    rows: Vec<RowData>,
    /// 더 이상 가져올 행이 없음 (커서는 서버에서 닫힘)
    done: bool,
    error: Option<String>,
}

async fn fetch_more(
    State(state): State<AppState>,
    Json(req): Json<FetchRequest>,
) -> Json<FetchResponse> {
    let cursor = {
        let mut map = state.cursors.lock().unwrap();
        match map.get_mut(&req.cursor_id) {
            Some(s) => {
                s.last_used = std::time::Instant::now();
                Arc::clone(&s.cursor)
            }
            None => {
                return Json(FetchResponse {
                    rows: vec![],
                    done: true,
                    error: Some("cursor not found or expired. Run the query again.".to_string()),
                })
            }
        }
    };

    let mut guard = cursor.lock().await;
    let mut rows: Vec<RowData> = Vec::new();
    let mut error = None;

    // count 가 없으면 남은 행을 큰 청크로 반복해서 전부 가져온다
    let chunk = req.count.map(|c| c.clamp(1, 1_000_000)).unwrap_or(5_000);
    let done = loop {
        match guard.fetch(chunk).await {
            Ok((mut got, finished)) => {
                rows.append(&mut got);
                if finished || req.count.is_some() {
                    break finished;
                }
            }
            Err(e) => {
                error = Some(e.to_string());
                break true;
            }
        }
    };
    drop(guard);

    if done {
        state.cursors.lock().unwrap().remove(&req.cursor_id);
    }
    Json(FetchResponse { rows, done, error })
}

#[derive(Deserialize)]
struct CloseCursorRequest {
    cursor_id: String,
}

async fn close_cursor(
    State(state): State<AppState>,
    Json(req): Json<CloseCursorRequest>,
) -> StatusCode {
    state.cursors.lock().unwrap().remove(&req.cursor_id);
    StatusCode::NO_CONTENT
}


/// 폴더(또는 한 단계 아래 하위 폴더)에서 Oracle Instant Client 라이브러리가 있는 폴더를 찾는다.
fn find_instantclient(dir: &std::path::Path, depth: u8) -> Option<PathBuf> {
    let has_lib = ["oci.dll", "libclntsh.so", "libclntsh.dylib"].iter().any(|f| dir.join(f).exists());
    if has_lib {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .find_map(|e| find_instantclient(&e.path(), depth - 1))
}

/// Oracle Instant Client 폴더를 PATH 앞에 추가한다.
/// 배포본은 실행 파일 옆의 `instantclient*` 폴더, 개발 중에는 저장소의 `.tools/instantclient` 를 찾는다.
pub fn prepend_instantclient_to_path() {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        roots.push(dir);
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.join(".tools"));
    }

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_client_dir = path.is_dir() && entry.file_name().to_string_lossy().to_lowercase().starts_with("instantclient");
            if !is_client_dir {
                continue;
            }
            if let Some(found) = find_instantclient(&path, 1) {
                let old = std::env::var_os("PATH").unwrap_or_default();
                let mut paths = vec![found];
                paths.extend(std::env::split_paths(&old));
                if let Ok(joined) = std::env::join_paths(paths) {
                    std::env::set_var("PATH", joined);
                }
                return;
            }
        }
    }
}

/// 라우터를 리스너에서 서빙한다 (웹 빌드/데스크톱 빌드 공용).
pub async fn serve(listener: tokio::net::TcpListener, app: Router) -> std::io::Result<()> {
    axum::serve(listener, app).await
}

#[cfg(test)]
mod login_tests {
    use super::{percent_encode_component, with_url_user};

    #[test]
    fn replaces_the_user_in_urls() {
        assert_eq!(with_url_user("postgres://old@h:5432/d", "new"), "postgres://new@h:5432/d");
        assert_eq!(with_url_user("postgres://h:5432/d?sslmode=require", "u"), "postgres://u@h:5432/d?sslmode=require");
        assert_eq!(with_url_user("oracle://scott@TNS_ALIAS?tns_admin=x", "hr"), "oracle://hr@TNS_ALIAS?tns_admin=x");
        assert_eq!(with_url_user("mssql://sa@h:1433/db", "DOM\\me"),"mssql://DOM%5Cme@h:1433/db");
        assert_eq!(with_url_user("sqlite://a.db?cipher=chacha20", "u"), "sqlite://a.db?cipher=chacha20");
    }

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(percent_encode_component("p@ss w/rd!"), "p%40ss%20w%2Frd!");
        assert_eq!(percent_encode_component("한"), "%ED%95%9C");
    }
}
