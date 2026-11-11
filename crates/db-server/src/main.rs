mod cache;
mod complete;
mod validate;

use axum::{
    extract::Json,
    extract::Path,
    http::StatusCode,
    routing::{get, post, put},
    Router,
};
use db_core::{
    AutocompleteIndex, ConnectionProfile, DatabaseKind,
    EnvironmentLevel, EnvironmentTheme, RowCursor, RowData, RowDiff, SqlReverseGenerator, VariableBinder,
};
use db_drivers::{execute_first_chunk, DriverFactory, ParallelQueryExecutor, QueryTarget};
use db_formatter::{FormatterConfig, SqlFormatter};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

/// 한 쿼리 결과에 대응하는 커서 세션
pub struct CursorSession {
    cursor: Arc<tokio::sync::Mutex<Box<dyn RowCursor>>>,
    last_used: std::time::Instant,
}

const CURSOR_IDLE_TTL: std::time::Duration = std::time::Duration::from_secs(600);
const MAX_CURSORS: usize = 64;

#[derive(Clone)]
pub struct AppState {
    pub factory: Arc<DriverFactory>,
    pub autocomplete: Arc<Mutex<AutocompleteIndex>>,
    pub binder: Arc<Mutex<VariableBinder>>,
    pub formatter: Arc<SqlFormatter>,
    pub profiles: Arc<Mutex<Vec<ConnectionProfile>>>,
    /// 열려 있는 서버 측 커서 (더 불러오기용). 오래 쓰지 않으면 자동 정리된다.
    pub cursors: Arc<Mutex<HashMap<String, CursorSession>>>,
    /// 접속별 스키마 오브젝트 캐시 (cache.rs)
    pub cache: cache::CacheStore,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Starting Rust DBMS Server on http://127.0.0.1:8080 ...");

    // 1. 변수 바인더 초기화 (MyBatis 및 Template 패턴 추가)
    let mut binder = VariableBinder::new();
    let _ = binder.add_mybatis_pattern();
    let _ = binder.add_template_pattern();

    // 2. 자동완성: 키워드/함수 색인 (테이블/컬럼은 스키마 캐시에서 문맥에 맞게 제안: complete.rs)
    let ac = AutocompleteIndex::new();

    // 3. 샘플 연결 프로필 (SQLite 실제 라이브 DB 포함)
    let factory = Arc::new(DriverFactory::new());

    // 로컬 SQLite 데모 데이터베이스 초기화
    if let Ok(driver) = factory.get_driver(DatabaseKind::Sqlite) {
        if let Ok(mut conn) = driver.connect("sqlite://data/local_demo.db").await {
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
        ConnectionProfile {
            id: "conn-local-sqlite".to_string(),
            name: "Local SQLite (Live Native)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Development),
            connection_url: "sqlite://data/local_demo.db".to_string(),
            read_only: false,
            cache_schemas: vec![],
        },
        ConnectionProfile {
            id: "conn-local-mssql".to_string(),
            name: "Local MSSQL Server (TDS)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Local),
            connection_url: "mssql://localhost:1433/db".to_string(),
            read_only: false,
            cache_schemas: vec![],
        },
        ConnectionProfile {
            id: "conn-prod-pg".to_string(),
            name: "Production PG (운영)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Production),
            connection_url: "postgres://prod-db:5432/main".to_string(),
            read_only: false,
            cache_schemas: vec![],
        },
        ConnectionProfile {
            id: "conn-stage-mysql".to_string(),
            name: "Staging MySQL (검증)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Staging),
            connection_url: "mysql://staging:3306/app".to_string(),
            read_only: false,
            cache_schemas: vec![],
        },
        ConnectionProfile {
            id: "conn-local-oracle".to_string(),
            name: "Local Oracle XE".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Local),
            connection_url: "oracle://localhost:1521/xe".to_string(),
            read_only: false,
            cache_schemas: vec![],
        },
    ];

    let state = AppState {
        factory: Arc::clone(&factory),
        autocomplete: Arc::new(Mutex::new(ac)),
        binder: Arc::new(Mutex::new(binder)),
        formatter: Arc::new(SqlFormatter::new(FormatterConfig::default())),
        profiles: Arc::new(Mutex::new(profiles)),
        cache: Arc::new(Mutex::new(HashMap::new())),
        cursors: Arc::new(Mutex::new(HashMap::new())),
    };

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

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let serve_dir = ServeDir::new("frontend/dist")
        .fallback(ServeFile::new("frontend/dist/index.html"));

    let app = Router::new()
        .route("/api/health", get(|| async { "OK" }))
        .route("/api/connections", get(get_connections).post(create_connection))
        .route("/api/connections/:id", put(update_connection).delete(delete_connection))
        .route("/api/query/format", post(format_sql))
        .route("/api/variables/extract", post(extract_variables))
        .route("/api/autocomplete", post(complete::complete))
        .route("/api/query/execute", post(execute_query))
        .route("/api/query/fetch", post(fetch_more))
        .route("/api/query/close-cursor", post(close_cursor))
        .route("/api/sql/validate", post(validate_sql))
        .route("/api/grid/apply-sql", post(generate_apply_sql))
        .route("/api/grid/context", post(grid_context))
        .route("/api/schema/tree", post(cache::schema_tree))
        .route("/api/schema/columns", post(cache::schema_columns))
        .route("/api/cache/status", post(cache::cache_status))
        .route("/api/cache/schemas", post(cache::available_schemas))
        .route("/api/cache/refresh", post(cache::cache_refresh))
        .route("/api/cache/clear", post(cache::cache_clear))
        .route("/api/grid/apply", post(grid_apply))
        .fallback_service(serve_dir)
        .layer(cors)
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    println!("API Server listening on http://127.0.0.1:8080");
    axum::serve(listener, app).await?;

    Ok(())
}

async fn get_connections(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Json<Vec<ConnectionProfile>> {
    Json(state.profiles.lock().unwrap().clone())
}

#[derive(Deserialize)]
struct ProfileInput {
    name: String,
    /// production | staging | development | local | (custom name)
    level: String,
    connection_url: String,
    #[serde(default)]
    read_only: bool,
    /// 캐시 대상 스키마 (복수). 비어 있으면 자동
    #[serde(default)]
    cache_schemas: Vec<String>,
}

fn build_profile(id: String, input: ProfileInput) -> Result<ConnectionProfile, (StatusCode, String)> {
    if input.name.trim().is_empty() || input.connection_url.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "name and connection_url are required".into()));
    }
    let level = match input.level.to_lowercase().as_str() {
        "production" => EnvironmentLevel::Production,
        "staging" => EnvironmentLevel::Staging,
        "development" => EnvironmentLevel::Development,
        "local" => EnvironmentLevel::Local,
        other => EnvironmentLevel::Custom(other.to_string()),
    };
    Ok(ConnectionProfile {
        id,
        name: input.name.trim().to_string(),
        environment: EnvironmentTheme::preset(level),
        connection_url: input.connection_url.trim().to_string(),
        read_only: input.read_only,
        cache_schemas: {
            // 공백 제거, 빈 값/대소문자 무시 중복 제거 (입력 순서 유지)
            let mut seen = std::collections::HashSet::new();
            input
                .cache_schemas
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
                .collect()
        },
    })
}

async fn create_connection(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(input): Json<ProfileInput>,
) -> Result<Json<ConnectionProfile>, (StatusCode, String)> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let profile = build_profile(format!("conn-{nanos:x}"), input)?;
    state.profiles.lock().unwrap().push(profile.clone());
    Ok(Json(profile))
}

async fn update_connection(
    axum::extract::State(state): axum::extract::State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ProfileInput>,
) -> Result<Json<ConnectionProfile>, (StatusCode, String)> {
    let profile = build_profile(id.clone(), input)?;
    let mut list = state.profiles.lock().unwrap();
    match list.iter_mut().find(|p| p.id == id) {
        Some(slot) => {
            let old_url = slot.connection_url.clone();
            *slot = profile.clone();
            drop(list);
            // URL 이 바뀌면 이전 캐시는 버리고, 대상 스키마에서 빠진 스키마의 캐시를 정리한다
            if old_url != profile.connection_url {
                cache::drop_connection(&state, &old_url);
            }
            cache::prune(&state, &profile);
            Ok(Json(profile))
        }
        None => Err((StatusCode::NOT_FOUND, "connection not found".into())),
    }
}

async fn delete_connection(
    axum::extract::State(state): axum::extract::State<AppState>,
    Path(id): Path<String>,
) -> StatusCode {
    let mut list = state.profiles.lock().unwrap();
    let removed_url = list.iter().find(|p| p.id == id).map(|p| p.connection_url.clone());
    let before = list.len();
    list.retain(|p| p.id != id);
    let deleted = list.len() < before;
    // 같은 URL 을 쓰는 다른 프로필이 없으면 캐시 삭제
    let still_used = removed_url.as_ref().map(|u| list.iter().any(|p| &p.connection_url == u)).unwrap_or(true);
    drop(list);
    if let (true, false, Some(url)) = (deleted, still_used, removed_url) {
        cache::drop_connection(&state, &url);
    }
    if deleted { StatusCode::NO_CONTENT } else { StatusCode::NOT_FOUND }
}

#[derive(Deserialize)]
struct FormatRequest {
    sql: String,
}

#[derive(Serialize)]
struct FormatResponse {
    formatted: String,
}

async fn format_sql(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(payload): Json<FormatRequest>,
) -> Json<FormatResponse> {
    let formatted = state.formatter.format(&payload.sql);
    Json(FormatResponse { formatted })
}

#[derive(Deserialize)]
struct ExtractRequest {
    sql: String,
}

#[derive(Serialize)]
struct ExtractResponse {
    variables: Vec<String>,
}

async fn extract_variables(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(payload): Json<ExtractRequest>,
) -> Json<ExtractResponse> {
    let binder = state.binder.lock().unwrap();
    let vars = binder.extract_variables(&payload.sql);
    Json(ExtractResponse { variables: vars })
}

#[derive(Deserialize)]
struct ExecuteRequest {
    targets: Vec<TargetDto>,
    /// 한 번에 가져올 행 수. 지정하면(대상이 1개일 때) 커서로 첫 청크만 읽고 나머지는 /api/query/fetch 로 가져온다.
    #[serde(default)]
    fetch_size: Option<usize>,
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
}

async fn execute_query(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(payload): Json<ExecuteRequest>,
) -> Json<ExecutionResponse> {
    let cancel_token = CancellationToken::new();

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

    let executed: HashMap<String, String> =
        query_targets
            .iter()
            .map(|t| {
                // 로그에는 선행 문장도 함께 보여준다
                let all: Vec<&str> = t.pre.iter().map(|p| p.as_str()).chain(std::iter::once(t.sql.as_str())).collect();
                (t.id.clone(), all.join(";\n"))
            })
            .collect();

    // 청크 페칭: 대상이 하나이고 fetch_size 가 지정되면 커서로 첫 청크만 읽는다
    if let (Some(size), [target]) = (payload.fetch_size.filter(|n| *n > 0), query_targets.as_slice()) {
        let size = size.min(1_000_000);
        let executed_sql = executed.get(&target.id).cloned();
        let outcome = match execute_first_chunk(&state.factory, target, size, cancel_token).await {
            Ok((data, cursor)) => {
                let cursor_id = cursor.map(|c| register_cursor(&state, c));
                OutcomeDto {
                    target_id: target.id.clone(),
                    success: true,
                    data: Some(data),
                    error: None,
                    executed_sql,
                    has_more: cursor_id.is_some(),
                    cursor_id,
                }
            }
            Err(e) => OutcomeDto {
                target_id: target.id.clone(),
                success: false,
                data: None,
                error: Some(e.to_string()),
                executed_sql,
                cursor_id: None,
                has_more: false,
            },
        };
        return Json(ExecutionResponse { outcomes: vec![outcome] });
    }

    let results = ParallelQueryExecutor::execute_parallel(&state.factory, query_targets, cancel_token).await;

    let outcomes = results
        .into_iter()
        .map(|o| {
            let executed_sql = executed.get(&o.target_id).cloned();
            match o.result {
                Ok(qr) => OutcomeDto {
                    target_id: o.target_id,
                    success: true,
                    data: Some(qr),
                    error: None,
                    executed_sql,
                    cursor_id: None,
                    has_more: false,
                },
                Err(e) => OutcomeDto {
                    target_id: o.target_id,
                    success: false,
                    data: None,
                    error: Some(e.to_string()),
                    executed_sql,
                    cursor_id: None,
                    has_more: false,
                },
            }
        })
        .collect();

    Json(ExecutionResponse { outcomes })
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
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(req): Json<ValidateRequest>,
) -> Json<ValidateResponse> {
    // 바인딩 변수는 같은 길이의 더미 값으로 가려 위치를 보존
    let masked = state.binder.lock().unwrap().mask_variables(&req.sql);
    let schema = match &req.connection_url {
        Some(url) => cache::schema_for_validation(&state, req.kind, url),
        None => None,
    };
    let markers = validate::validate(&masked, req.kind, schema.as_ref());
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
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(req): Json<GridContextRequest>,
) -> Json<GridContextResponse> {
    let masked = state.binder.lock().unwrap().mask_variables(&req.sql);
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
    let pk_schema = schema.clone().unwrap_or_else(|| match req.kind {
        // Oracle: 스키마를 생략한 테이블은 접속 사용자의 스키마
        DatabaseKind::Oracle => db_drivers::oracle::parse_oracle_url(&req.connection_url)
            .map(|t| t.user.to_uppercase())
            .unwrap_or_default(),
        _ => "main".to_string(),
    });
    // 캐시에 있으면 DB 접속 없이 즉시 사용 (Oracle 은 스키마 생략 시 접속 사용자 스키마에서 찾는다)
    let cache_schema = if req.kind == DatabaseKind::Oracle { Some(pk_schema.as_str()) } else { schema.as_deref() };
    let primary_keys = match cache::cached_primary_keys(&state, &req.connection_url, cache_schema, &table) {
        Some(pks) => pks,
        None => {
            let live = async {
                let driver = state.factory.get_driver(req.kind).ok()?;
                let mut provider = driver.schema_provider(&req.connection_url).await.ok()?;
                provider.get_primary_keys(&pk_schema, &table).await.ok()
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
}

fn apply_error(statements: Vec<ExecutedStatement>, msg: impl Into<String>) -> Json<GridApplyResponse> {
    Json(GridApplyResponse { statements, committed: false, error: Some(msg.into()) })
}

/// 그리드 변경을 SQL 로 만들어 하나의 트랜잭션으로 실행한다.
/// 각 UPDATE 는 정확히 1행에 반영되어야 하며, 아니면 전체 롤백한다.
async fn grid_apply(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(req): Json<GridApplyRequest>,
) -> Json<GridApplyResponse> {
    let mut sqls = Vec::new();
    for diff in &req.diffs {
        match SqlReverseGenerator::generate_sql(diff, req.kind) {
            Ok(sql) => sqls.push(sql),
            Err(e) => return apply_error(vec![], e.to_string()),
        }
    }

    if req.dry_run {
        let statements = sqls.into_iter().map(|sql| ExecutedStatement { sql, affected: 0 }).collect();
        return Json(GridApplyResponse { statements, committed: false, error: None });
    }

    let read_only = state
        .profiles
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.connection_url == req.connection_url && p.read_only);
    if read_only {
        return apply_error(vec![], "read-only connection: changes cannot be applied");
    }

    let driver = match state.factory.get_driver(req.kind) {
        Ok(d) => d,
        Err(e) => return apply_error(vec![], e.to_string()),
    };
    let mut conn = match driver.connect(&req.connection_url).await {
        Ok(c) => c,
        Err(e) => return apply_error(vec![], e.to_string()),
    };
    if let Err(e) = conn.begin_transaction().await {
        return apply_error(vec![], e.to_string());
    }

    let mut done = Vec::new();
    for sql in sqls {
        match conn.execute_statement(&sql, &[], CancellationToken::new()).await {
            Ok(1) => done.push(ExecutedStatement { sql, affected: 1 }),
            Ok(n) => {
                let _ = conn.rollback().await;
                done.push(ExecutedStatement { sql, affected: n });
                return apply_error(
                    done,
                    format!("{n} row(s) affected (expected 1): the row was changed or deleted by someone else. Rolled back."),
                );
            }
            Err(e) => {
                let _ = conn.rollback().await;
                done.push(ExecutedStatement { sql, affected: 0 });
                return apply_error(done, format!("{e}. Rolled back."));
            }
        }
    }

    if let Err(e) = conn.commit().await {
        return apply_error(done, e.to_string());
    }
    Json(GridApplyResponse { statements: done, committed: true, error: None })
}

// ------------------------------------------------------------------ 커서 (청크 더 가져오기)

fn register_cursor(state: &AppState, cursor: Box<dyn RowCursor>) -> String {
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
        CursorSession { cursor: Arc::new(tokio::sync::Mutex::new(cursor)), last_used: std::time::Instant::now() },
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
    axum::extract::State(state): axum::extract::State<AppState>,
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
    #[allow(unused_assignments)]
    let mut done = false;
    let mut error = None;

    // count 가 없으면 남은 행을 큰 청크로 반복해서 전부 가져온다
    let chunk = req.count.map(|c| c.clamp(1, 1_000_000)).unwrap_or(5_000);
    loop {
        match guard.fetch(chunk).await {
            Ok((mut got, finished)) => {
                rows.append(&mut got);
                done = finished;
                if finished || req.count.is_some() {
                    break;
                }
            }
            Err(e) => {
                error = Some(e.to_string());
                done = true;
                break;
            }
        }
    }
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
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(req): Json<CloseCursorRequest>,
) -> StatusCode {
    state.cursors.lock().unwrap().remove(&req.cursor_id);
    StatusCode::NO_CONTENT
}
