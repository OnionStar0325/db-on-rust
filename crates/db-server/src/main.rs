use axum::{
    extract::Json,
    routing::{get, post},
    Router,
};
use db_core::{
    AutocompleteIndex, CompletionItem, CompletionKind, ConnectionProfile, DatabaseKind,
    EnvironmentLevel, EnvironmentTheme, RowDiff, SqlReverseGenerator, VariableBinder,
};
use db_drivers::{DriverFactory, ParallelQueryExecutor, QueryTarget};
use db_formatter::{FormatterConfig, SqlFormatter};
use serde::{Deserialize, Serialize};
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
    pub profiles: Arc<Vec<ConnectionProfile>>,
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
        profiles: Arc::new(profiles),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let serve_dir = ServeDir::new("frontend/dist")
        .fallback(ServeFile::new("frontend/dist/index.html"));

    let app = Router::new()
        .route("/api/health", get(|| async { "OK" }))
        .route("/api/connections", get(get_connections))
        .route("/api/query/format", post(format_sql))
        .route("/api/variables/extract", post(extract_variables))
        .route("/api/autocomplete", post(autocomplete_search))
        .route("/api/query/execute", post(execute_query))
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
    Json((*state.profiles).clone())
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

    let query_targets: Vec<QueryTarget> = payload
        .targets
        .into_iter()
        .map(|t| QueryTarget {
            id: t.id,
            kind: t.kind,
            connection_url: t.connection_url,
            sql: t.sql,
            params: vec![],
        })
        .collect();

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
