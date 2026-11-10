mod validate;

use axum::{
    extract::Json,
    extract::Path,
    http::StatusCode,
    routing::{get, post, put},
    Router,
};
use db_core::{
    AutocompleteIndex, CompletionItem, CompletionKind, ConnectionProfile, DatabaseKind,
    EnvironmentLevel, EnvironmentTheme, RowDiff, SqlReverseGenerator, VariableBinder,
};
use db_drivers::{DriverFactory, ParallelQueryExecutor, QueryTarget};
use db_formatter::{FormatterConfig, SqlFormatter};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

#[derive(Clone)]
pub struct AppState {
    pub factory: Arc<DriverFactory>,
    pub autocomplete: Arc<Mutex<AutocompleteIndex>>,
    pub binder: Arc<Mutex<VariableBinder>>,
    pub formatter: Arc<SqlFormatter>,
    pub profiles: Arc<Mutex<Vec<ConnectionProfile>>>,
    pub schema_cache: Arc<Mutex<HashMap<String, (std::time::Instant, Option<validate::Schema>)>>>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Starting Rust DBMS Server on http://127.0.0.1:8080 ...");

    // 1. 변수 바인더 초기화 (MyBatis 및 Template 패턴 추가)
    let mut binder = VariableBinder::new();
    let _ = binder.add_mybatis_pattern();
    let _ = binder.add_template_pattern();

    // 2. 자동완성 Trie 초기화
    let mut ac = AutocompleteIndex::new();
    ac.insert(CompletionItem {
        label: "users".to_string(),
        kind: CompletionKind::Table,
        detail: Some("Table in public schema".to_string()),
        insert_text: None,
    });
    ac.insert(CompletionItem {
        label: "orders".to_string(),
        kind: CompletionKind::Table,
        detail: Some("Table in public schema".to_string()),
        insert_text: None,
    });
    ac.insert(CompletionItem {
        label: "products".to_string(),
        kind: CompletionKind::Table,
        detail: Some("Table in public schema".to_string()),
        insert_text: None,
    });
    ac.insert(CompletionItem {
        label: "created_at".to_string(),
        kind: CompletionKind::Column,
        detail: Some("TIMESTAMP 컬럼".to_string()),
        insert_text: None,
    });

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
        },
        ConnectionProfile {
            id: "conn-local-mssql".to_string(),
            name: "Local MSSQL Server (TDS)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Local),
            connection_url: "mssql://localhost:1433/db".to_string(),
            read_only: false,
        },
        ConnectionProfile {
            id: "conn-prod-pg".to_string(),
            name: "Production PG (운영)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Production),
            connection_url: "postgres://prod-db:5432/main".to_string(),
            read_only: false,
        },
        ConnectionProfile {
            id: "conn-stage-mysql".to_string(),
            name: "Staging MySQL (검증)".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Staging),
            connection_url: "mysql://staging:3306/app".to_string(),
            read_only: false,
        },
        ConnectionProfile {
            id: "conn-local-oracle".to_string(),
            name: "Local Oracle XE".to_string(),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Local),
            connection_url: "oracle://localhost:1521/xe".to_string(),
            read_only: false,
        },
    ];

    let state = AppState {
        factory: Arc::clone(&factory),
        autocomplete: Arc::new(Mutex::new(ac)),
        binder: Arc::new(Mutex::new(binder)),
        formatter: Arc::new(SqlFormatter::new(FormatterConfig::default())),
        profiles: Arc::new(Mutex::new(profiles)),
        schema_cache: Arc::new(Mutex::new(HashMap::new())),
    };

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
        .route("/api/autocomplete", post(autocomplete_search))
        .route("/api/query/execute", post(execute_query))
        .route("/api/sql/validate", post(validate_sql))
        .route("/api/grid/apply-sql", post(generate_apply_sql))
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
            *slot = profile.clone();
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
    let before = list.len();
    list.retain(|p| p.id != id);
    if list.len() < before { StatusCode::NO_CONTENT } else { StatusCode::NOT_FOUND }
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
struct AutocompleteRequest {
    prefix: String,
    limit: Option<usize>,
}

async fn autocomplete_search(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(payload): Json<AutocompleteRequest>,
) -> Json<Vec<CompletionItem>> {
    let ac = state.autocomplete.lock().unwrap();
    let items = ac.search(&payload.prefix, payload.limit.unwrap_or(20));
    Json(items)
}

#[derive(Deserialize)]
struct ExecuteRequest {
    targets: Vec<TargetDto>,
}

#[derive(Deserialize)]
struct TargetDto {
    id: String,
    kind: DatabaseKind,
    connection_url: String,
    sql: String,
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
                }
            })
            .collect()
    };

    let results = ParallelQueryExecutor::execute_parallel(&state.factory, query_targets, cancel_token).await;

    let outcomes = results
        .into_iter()
        .map(|o| match o.result {
            Ok(qr) => OutcomeDto {
                target_id: o.target_id,
                success: true,
                data: Some(qr),
                error: None,
            },
            Err(e) => OutcomeDto {
                target_id: o.target_id,
                success: false,
                data: None,
                error: Some(e.to_string()),
            },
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
        Some(url) => load_schema(&state, req.kind, url).await,
        None => None,
    };
    let markers = validate::validate(&masked, req.kind, schema.as_ref());
    Json(ValidateResponse { markers, schema_checked: schema.is_some() })
}

const SCHEMA_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// 접속 스키마를 가져온다 (30초 캐시, 3초 타임아웃). 실패하면 None → 구문 검사만 수행.
async fn load_schema(state: &AppState, kind: DatabaseKind, url: &str) -> Option<validate::Schema> {
    if let Some((at, cached)) = state.schema_cache.lock().unwrap().get(url) {
        if at.elapsed() < SCHEMA_TTL {
            return cached.clone();
        }
    }

    let fetched = tokio::time::timeout(std::time::Duration::from_secs(3), fetch_schema(state, kind, url))
        .await
        .ok()
        .and_then(|r| r.ok());

    state
        .schema_cache
        .lock()
        .unwrap()
        .insert(url.to_string(), (std::time::Instant::now(), fetched.clone()));
    fetched
}

async fn fetch_schema(
    state: &AppState,
    kind: DatabaseKind,
    url: &str,
) -> Result<validate::Schema, db_core::DbError> {
    let driver = state.factory.get_driver(kind)?;
    let mut provider = driver.schema_provider(url).await?;
    let mut schema = validate::Schema::new();

    let databases = provider.get_databases().await.unwrap_or_default();
    let db = databases.first().cloned().unwrap_or_default();
    let schemas = provider.get_schemas(&db).await.unwrap_or_default();

    for sch in schemas {
        for table in provider.get_tables(&sch).await.unwrap_or_default() {
            let cols = provider
                .get_columns(&table.schema, &table.name)
                .await
                .unwrap_or_default();
            schema
                .entry(table.name.to_lowercase())
                .or_default()
                .extend(cols.into_iter().map(|c| c.name.to_lowercase()));
        }
    }
    Ok(schema)
}
