//! 접속별 스키마 오브젝트 캐시.
//!
//! - 접속 프로필의 `cache_schemas` 에 지정한 스키마(여러 개 가능)의 테이블/뷰/컬럼/키와
//!   프로시저/함수(드라이버가 지원하는 경우, 현재 Oracle)를 메모리에 적재한다.
//!   지정이 없으면 드라이버가 알려 주는 스키마 전체를 대상으로 한다(자동).
//! - 사이드바 트리, 컬럼 조회, 구문 검사, 그리드 편집(PK)이 모두 이 캐시를 사용한다.
//! - 자동 만료는 없다. 스키마 단위로 갱신(refresh)/삭제(clear)한다.

use axum::extract::{Json, State};
use db_core::{DatabaseKind, DbError, RoutineMeta, RoutineParam, SchemaProvider, SynonymMeta, TableMeta};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{validate, AppState};

const LOAD_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Clone, Serialize, Deserialize)]
pub struct CachedColumn {
    pub name: String,
    pub type_name: String,
    pub is_pk: bool,
    pub nullable: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CachedTable {
    pub name: String,
    /// 드라이버가 알려 준 실제 스키마명 (컬럼 조회 시 그대로 사용)
    pub schema: String,
    pub is_view: bool,
    pub columns: Vec<CachedColumn>,
}

/// 프로시저/함수 (사이드바에서 하나의 그룹으로 표시)
#[derive(Clone, Serialize, Deserialize)]
pub struct CachedRoutine {
    pub name: String,
    pub schema: String,
    pub is_function: bool,
    pub valid: bool,
    /// None: 드라이버가 알려 주지 않았거나 파라미터가 생기기 전에 저장된 캐시
    #[serde(default)]
    pub params: Option<Vec<RoutineParam>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SchemaEntry {
    pub tables: Vec<CachedTable>,
    /// None: 이 필드가 생기기 전에 저장된 캐시 (아직 읽지 않음)
    #[serde(default)]
    pub routines: Option<Vec<CachedRoutine>>,
    /// 시노님 (그 스키마 소유 + 그 스키마 오브젝트를 가리키는 공용/현재 사용자 시노님). None: 아직 읽지 않음
    #[serde(default)]
    pub synonyms: Option<Vec<SynonymMeta>>,
    pub loaded_at_ms: u64,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct ConnCache {
    schemas: BTreeMap<String, SchemaEntry>,
    loading: HashSet<String>,
}

/// connection_url → 캐시
pub type CacheStore = Arc<Mutex<HashMap<String, ConnCache>>>;

/// 캐시/파일 키. 비밀번호를 뺀 URL 이라 비밀번호가 바뀌어도 같은 접속의 캐시로 취급한다.
pub fn ukey(url: &str) -> String {
    crate::store::split_secret(url).0
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 스키마 이름 정규화 (Oracle 은 대소문자 무시 → 대문자)
fn norm(kind: DatabaseKind, name: &str) -> String {
    let t = name.trim();
    if kind == DatabaseKind::Oracle {
        t.to_uppercase()
    } else {
        t.to_string()
    }
}

fn dedup_norm(kind: DatabaseKind, names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .into_iter()
        .map(|n| norm(kind, &n))
        .filter(|n| !n.is_empty() && seen.insert(n.clone()))
        .collect()
}

/// 프로필에 지정된 캐시 대상 스키마 (비어 있으면 자동)
fn configured(state: &AppState, kind: DatabaseKind, url: &str) -> Vec<String> {
    let profiles = state.profiles.lock().unwrap();
    profiles
        .iter()
        .find(|p| ukey(&p.connection_url) == ukey(url))
        .map(|p| dedup_norm(kind, p.cache_schemas.clone()))
        .unwrap_or_default()
}

async fn provider_for(state: &AppState, kind: DatabaseKind, url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
    state.factory.get_driver(kind)?.schema_provider(url).await
}

/// 캐시 대상 스키마: 지정값, 없으면 드라이버가 알려 주는 전체
pub async fn resolve_targets(state: &AppState, kind: DatabaseKind, url: &str) -> Result<Vec<String>, DbError> {
    let cfg = configured(state, kind, url);
    if !cfg.is_empty() {
        return Ok(cfg);
    }
    let mut provider = provider_for(state, kind, url).await?;
    let db = provider.get_databases().await.unwrap_or_default().first().cloned().unwrap_or_default();
    Ok(dedup_norm(kind, provider.get_schemas(&db).await?))
}

fn convert(tables: Vec<TableMeta>) -> Vec<CachedTable> {
    let mut out: Vec<CachedTable> = tables
        .into_iter()
        .map(|t| CachedTable {
            name: t.name,
            schema: t.schema,
            is_view: t.is_view,
            columns: t
                .columns
                .into_iter()
                .map(|c| CachedColumn {
                    name: c.name,
                    type_name: c.raw_type_name,
                    is_pk: c.is_primary_key,
                    nullable: c.is_nullable,
                })
                .collect(),
        })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn convert_routines(routines: Vec<RoutineMeta>) -> Vec<CachedRoutine> {
    let mut out: Vec<CachedRoutine> = routines
        .into_iter()
        .map(|r| CachedRoutine { name: r.name, schema: r.schema, is_function: r.is_function, valid: r.valid, params: r.params })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// 한 스키마를 DB 에서 다시 읽어 캐시에 저장한다. 실패하면 이전 내용은 유지하고 오류만 기록한다.
pub async fn refresh_schema(state: &AppState, kind: DatabaseKind, url: &str, schema: &str) -> SchemaEntry {
    let schema = norm(kind, schema);
    state
        .cache
        .lock()
        .unwrap()
        .entry(ukey(url))
        .or_default()
        .loading
        .insert(schema.clone());

    let loaded = tokio::time::timeout(LOAD_TIMEOUT, async {
        let mut provider = provider_for(state, kind, url).await?;
        let tables = provider.get_schema_objects(&schema).await?;
        // 프로시저/함수/시노님을 못 읽어도 테이블 캐시는 살린다 (오류는 기록)
        let routines = provider.get_routines(&schema).await;
        let synonyms = provider.get_synonyms(&schema).await;
        Ok::<_, DbError>((tables, routines, synonyms))
    })
    .await;

    let mut store = state.cache.lock().unwrap();
    let conn = store.entry(ukey(url)).or_default();
    conn.loading.remove(&schema);

    let previous = conn.schemas.get(&schema).cloned();
    let entry = match loaded {
        Ok(Ok((tables, routines, synonyms))) => {
            let mut errors = Vec::new();
            let routines = match routines {
                Ok(r) => Some(convert_routines(r)),
                Err(e) => {
                    errors.push(format!("procedures/functions: {e}"));
                    previous.as_ref().and_then(|p| p.routines.clone())
                }
            };
            let synonyms = match synonyms {
                Ok(s) => Some(s),
                Err(e) => {
                    errors.push(format!("synonyms: {e}"));
                    previous.as_ref().and_then(|p| p.synonyms.clone())
                }
            };
            let error = (!errors.is_empty()).then(|| errors.join("; "));
            SchemaEntry { tables: convert(tables), routines, synonyms, loaded_at_ms: now_ms(), error }
        }
        Ok(Err(e)) => SchemaEntry {
            tables: previous.as_ref().map(|p| p.tables.clone()).unwrap_or_default(),
            routines: previous.as_ref().and_then(|p| p.routines.clone()),
            synonyms: previous.as_ref().and_then(|p| p.synonyms.clone()),
            loaded_at_ms: previous.as_ref().map(|p| p.loaded_at_ms).unwrap_or(0),
            error: Some(e.to_string()),
        },
        Err(_) => SchemaEntry {
            tables: previous.as_ref().map(|p| p.tables.clone()).unwrap_or_default(),
            routines: previous.as_ref().and_then(|p| p.routines.clone()),
            synonyms: previous.as_ref().and_then(|p| p.synonyms.clone()),
            loaded_at_ms: previous.as_ref().map(|p| p.loaded_at_ms).unwrap_or(0),
            error: Some(format!("timeout ({}s)", LOAD_TIMEOUT.as_secs())),
        },
    };
    conn.schemas.insert(schema, entry.clone());
    drop(store);
    persist_cache(state, url);
    entry
}

/// 대상 스키마 중 아직 적재되지 않은 것을 적재한다. 대상 목록을 돌려준다.
pub async fn ensure_loaded(state: &AppState, kind: DatabaseKind, url: &str) -> Result<Vec<String>, DbError> {
    let targets = resolve_targets(state, kind, url).await?;
    for schema in &targets {
        let missing = {
            let store = state.cache.lock().unwrap();
            match store.get(&ukey(url)).and_then(|c| c.schemas.get(schema)) {
                None => true,
                // 이전 시도가 실패했고 내용이 없으면 다시 시도
                Some(e) if e.error.is_some() && e.tables.is_empty() => true,
                // 프로시저/함수(파라미터)/시노님을 읽기 전에 저장된 Oracle 캐시는 한 번 다시 읽는다
                Some(e) => {
                    kind == DatabaseKind::Oracle
                        && (e.synonyms.is_none()
                            || e.routines.as_ref().is_none_or(|rs| rs.iter().any(|r| r.params.is_none())))
                }
            }
        };
        if missing {
            refresh_schema(state, kind, url, schema).await;
        }
    }
    Ok(targets)
}

// ---------------------------------------------------------------- 구문 검사/그리드용 조회

/// 구문 검사용 스키마 맵. 캐시가 비어 있으면 백그라운드로 적재를 시작하고 None.
pub fn schema_for_validation(state: &AppState, kind: DatabaseKind, url: &str) -> Option<validate::Schema> {
    let (schema, any_loading) = {
        let store = state.cache.lock().unwrap();
        let Some(conn) = store.get(&ukey(url)) else {
            drop(store);
            spawn_background_load(state, kind, url);
            return None;
        };
        let mut map = validate::Schema::new();
        for entry in conn.schemas.values() {
            for t in &entry.tables {
                let cols = map.entry(t.name.to_lowercase()).or_default();
                for c in &t.columns {
                    cols.insert(c.name.to_lowercase());
                }
            }
        }
        (map, !conn.loading.is_empty())
    };
    if schema.is_empty() {
        if !any_loading {
            spawn_background_load(state, kind, url);
        }
        return None;
    }
    Some(schema)
}

fn spawn_background_load(state: &AppState, kind: DatabaseKind, url: &str) {
    // 이미 적재 중이면 중복 시작하지 않는다
    {
        let mut store = state.cache.lock().unwrap();
        let conn = store.entry(ukey(url)).or_default();
        if !conn.loading.is_empty() {
            return;
        }
        conn.loading.insert("*".to_string());
    }
    let state = state.clone();
    let url = url.to_string();
    tokio::spawn(async move {
        let _ = ensure_loaded(&state, kind, &url).await;
        if let Some(c) = state.cache.lock().unwrap().get_mut(&ukey(&url)) {
            c.loading.remove("*");
        }
    });
}

/// 캐시에서 테이블의 키 컬럼을 찾는다 (없으면 None → 호출자가 DB 에 직접 조회)
pub fn cached_primary_keys(state: &AppState, url: &str, schema: Option<&str>, table: &str) -> Option<Vec<String>> {
    let store = state.cache.lock().unwrap();
    let conn = store.get(&ukey(url))?;
    let matches = |t: &CachedTable| t.name == table || t.name.eq_ignore_ascii_case(table);
    let found = conn
        .schemas
        .iter()
        .filter(|(name, _)| schema.map(|s| name.eq_ignore_ascii_case(s)).unwrap_or(true))
        .flat_map(|(_, e)| e.tables.iter())
        .find(|t| matches(t))?;
    Some(found.columns.iter().filter(|c| c.is_pk).map(|c| c.name.clone()).collect())
}

// ---------------------------------------------------------------- API

#[derive(Deserialize)]
pub struct CacheRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    /// 생략하면 접속에 지정된 전체 대상
    #[serde(default)]
    pub schemas: Option<Vec<String>>,
}

#[derive(Serialize)]
pub struct StatusItem {
    pub name: String,
    pub cached: bool,
    pub loading: bool,
    pub tables: usize,
    pub views: usize,
    /// 프로시저 + 함수
    pub routines: usize,
    pub synonyms: usize,
    pub columns: usize,
    /// 마지막 갱신 시각 (epoch ms), 없으면 0
    pub loaded_at_ms: u64,
    pub error: Option<String>,
}

#[derive(Serialize)]
pub struct CacheStatus {
    /// 프로필에 지정된 대상 스키마
    pub configured: Vec<String>,
    /// 지정이 없어 전체를 자동으로 캐싱하는 중인지
    pub auto: bool,
    pub schemas: Vec<StatusItem>,
}

fn status_of(state: &AppState, kind: DatabaseKind, url: &str) -> CacheStatus {
    let configured = configured(state, kind, url);
    let store = state.cache.lock().unwrap();
    let conn = store.get(&ukey(url));

    // 지정된 스키마는 적재 여부와 관계없이 모두 표시, 자동 모드는 적재된 것만
    let names: Vec<String> = if configured.is_empty() {
        conn.map(|c| c.schemas.keys().cloned().collect()).unwrap_or_default()
    } else {
        configured.clone()
    };
    let schemas = names
        .into_iter()
        .map(|name| {
            let entry = conn.and_then(|c| c.schemas.get(&name));
            let tables: &[CachedTable] = entry.map(|e| e.tables.as_slice()).unwrap_or(&[]);
            StatusItem {
                cached: entry.is_some(),
                loading: conn.map(|c| c.loading.contains(&name) || c.loading.contains("*")).unwrap_or(false),
                tables: tables.iter().filter(|t| !t.is_view).count(),
                views: tables.iter().filter(|t| t.is_view).count(),
                routines: entry.and_then(|e| e.routines.as_ref()).map_or(0, |r| r.len()),
                synonyms: entry.and_then(|e| e.synonyms.as_ref()).map_or(0, |s| s.len()),
                columns: tables.iter().map(|t| t.columns.len()).sum(),
                loaded_at_ms: entry.map(|e| e.loaded_at_ms).unwrap_or(0),
                error: entry.and_then(|e| e.error.clone()),
                name,
            }
        })
        .collect();
    CacheStatus { auto: configured.is_empty(), configured, schemas }
}

pub async fn cache_status(State(state): State<AppState>, Json(req): Json<CacheRequest>) -> Json<CacheStatus> {
    Json(status_of(&state, req.kind, &req.connection_url))
}

#[derive(Serialize)]
pub struct AvailableSchemas {
    pub schemas: Vec<String>,
    pub error: Option<String>,
}

/// 접속에서 선택 가능한 스키마 목록 (캐시 대상 후보)
pub async fn available_schemas(State(state): State<AppState>, Json(req): Json<CacheRequest>) -> Json<AvailableSchemas> {
    let work = async {
        let mut provider = provider_for(&state, req.kind, &req.connection_url).await?;
        let db = provider.get_databases().await.unwrap_or_default().first().cloned().unwrap_or_default();
        provider.get_schemas(&db).await
    };
    match tokio::time::timeout(Duration::from_secs(30), work).await {
        Ok(Ok(schemas)) => Json(AvailableSchemas { schemas, error: None }),
        Ok(Err(e)) => Json(AvailableSchemas { schemas: vec![], error: Some(e.to_string()) }),
        Err(_) => Json(AvailableSchemas { schemas: vec![], error: Some("timeout (30s)".to_string()) }),
    }
}

/// 지정한 스키마(생략 시 전체 대상)의 캐시를 DB 에서 다시 읽는다.
pub async fn cache_refresh(State(state): State<AppState>, Json(req): Json<CacheRequest>) -> Json<CacheStatus> {
    let targets = match &req.schemas {
        Some(list) if !list.is_empty() => dedup_norm(req.kind, list.clone()),
        _ => resolve_targets(&state, req.kind, &req.connection_url).await.unwrap_or_default(),
    };
    for schema in targets {
        refresh_schema(&state, req.kind, &req.connection_url, &schema).await;
    }
    Json(status_of(&state, req.kind, &req.connection_url))
}

/// 캐시를 삭제한다 (지정 스키마만, 생략 시 해당 접속 전체).
pub async fn cache_clear(State(state): State<AppState>, Json(req): Json<CacheRequest>) -> Json<CacheStatus> {
    {
        let mut store = state.cache.lock().unwrap();
        match &req.schemas {
            Some(list) if !list.is_empty() => {
                if let Some(conn) = store.get_mut(&ukey(&req.connection_url)) {
                    for s in dedup_norm(req.kind, list.clone()) {
                        conn.schemas.remove(&s);
                    }
                }
            }
            _ => {
                store.remove(&ukey(&req.connection_url));
            }
        }
    }
    persist_cache(&state, &req.connection_url);
    Json(status_of(&state, req.kind, &req.connection_url))
}

// ---------------------------------------------------------------- 사이드바 트리

#[derive(Serialize)]
pub struct TreeTable {
    name: String,
    schema: String,
    is_view: bool,
}

#[derive(Serialize)]
pub struct TreeRoutine {
    name: String,
    schema: String,
    is_function: bool,
    valid: bool,
    /// 사이드바에서 펼치면 보여 줄 파라미터 (없으면 빈 목록)
    params: Vec<RoutineParam>,
}

#[derive(Serialize)]
pub struct TreeSchema {
    name: String,
    tables: Vec<TreeTable>,
    routines: Vec<TreeRoutine>,
    synonyms: Vec<SynonymMeta>,
    error: Option<String>,
    loaded_at_ms: u64,
}

#[derive(Serialize)]
pub struct SchemaTreeResponse {
    schemas: Vec<TreeSchema>,
    error: Option<String>,
}

/// 캐시 대상 스키마의 테이블/뷰 목록 (처음이면 적재)
pub async fn schema_tree(State(state): State<AppState>, Json(req): Json<CacheRequest>) -> Json<SchemaTreeResponse> {
    let targets = match ensure_loaded(&state, req.kind, &req.connection_url).await {
        Ok(t) => t,
        Err(e) => return Json(SchemaTreeResponse { schemas: vec![], error: Some(e.to_string()) }),
    };
    let store = state.cache.lock().unwrap();
    let conn = store.get(&ukey(&req.connection_url));
    let schemas = targets
        .into_iter()
        .map(|name| {
            let entry = conn.and_then(|c| c.schemas.get(&name));
            // 드라이버가 테이블에 실제 스키마명을 채워 주면 그 이름을 표시 (예: SQLite 키 "default" → "main")
            let display = entry
                .and_then(|e| e.tables.first())
                .map(|t| t.schema.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| name.clone());
            TreeSchema {
                tables: entry
                    .map(|e| {
                        e.tables
                            .iter()
                            .map(|t| TreeTable { name: t.name.clone(), schema: t.schema.clone(), is_view: t.is_view })
                            .collect()
                    })
                    .unwrap_or_default(),
                routines: entry
                    .and_then(|e| e.routines.as_ref())
                    .map(|rs| {
                        rs.iter()
                            .map(|r| TreeRoutine {
                                name: r.name.clone(),
                                schema: r.schema.clone(),
                                is_function: r.is_function,
                                valid: r.valid,
                                params: r.params.clone().unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                synonyms: entry.and_then(|e| e.synonyms.clone()).unwrap_or_default(),
                error: entry.and_then(|e| e.error.clone()),
                loaded_at_ms: entry.map(|e| e.loaded_at_ms).unwrap_or(0),
                name: display,
            }
        })
        .collect();
    Json(SchemaTreeResponse { schemas, error: None })
}

#[derive(Deserialize)]
pub struct RoutineSourceRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    pub schema: String,
    pub name: String,
    pub is_function: bool,
}

#[derive(Serialize)]
pub struct RoutineSourceResponse {
    source: Option<String>,
    error: Option<String>,
}

/// 프로시저/함수 정의 (항상 DB 에서 읽는다: 캐시 이후 바뀌었을 수 있음)
pub async fn routine_source(State(state): State<AppState>, Json(req): Json<RoutineSourceRequest>) -> Json<RoutineSourceResponse> {
    let work = async {
        let mut provider = provider_for(&state, req.kind, &req.connection_url).await?;
        provider.get_routine_source(&req.schema, &req.name, req.is_function).await
    };
    match tokio::time::timeout(Duration::from_secs(30), work).await {
        Ok(Ok(source)) => Json(RoutineSourceResponse { source: Some(source), error: None }),
        Ok(Err(e)) => Json(RoutineSourceResponse { source: None, error: Some(e.to_string()) }),
        Err(_) => Json(RoutineSourceResponse { source: None, error: Some("timeout (30s)".to_string()) }),
    }
}

#[derive(Deserialize)]
pub struct ColumnsRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    pub schema: String,
    pub table: String,
}

#[derive(Serialize)]
pub struct ColumnsResponse {
    columns: Vec<CachedColumn>,
    error: Option<String>,
}

/// 테이블 컬럼: 캐시에 있으면 DB 접속 없이 즉시 응답, 없으면 DB 에서 직접 조회
pub async fn schema_columns(State(state): State<AppState>, Json(req): Json<ColumnsRequest>) -> Json<ColumnsResponse> {
    {
        let store = state.cache.lock().unwrap();
        if let Some(conn) = store.get(&ukey(&req.connection_url)) {
            let hit = conn
                .schemas
                .values()
                .flat_map(|e| e.tables.iter())
                .find(|t| t.name == req.table && t.schema == req.schema);
            if let Some(t) = hit {
                return Json(ColumnsResponse { columns: t.columns.clone(), error: None });
            }
        }
    }

    let work = async {
        let mut provider = provider_for(&state, req.kind, &req.connection_url).await?;
        provider.get_columns(&req.schema, &req.table).await
    };
    match tokio::time::timeout(Duration::from_secs(10), work).await {
        Ok(Ok(cols)) => Json(ColumnsResponse {
            columns: cols
                .into_iter()
                .map(|c| CachedColumn { name: c.name, type_name: c.raw_type_name, is_pk: c.is_primary_key, nullable: c.is_nullable })
                .collect(),
            error: None,
        }),
        Ok(Err(e)) => Json(ColumnsResponse { columns: vec![], error: Some(e.to_string()) }),
        Err(_) => Json(ColumnsResponse { columns: vec![], error: Some("timeout (10s)".to_string()) }),
    }
}

// ---------------------------------------------------------------- 프로필 변경 시 정리

fn kind_of_url(url: &str) -> DatabaseKind {
    if url.starts_with("oracle") {
        DatabaseKind::Oracle
    } else if url.starts_with("postgres") {
        DatabaseKind::Postgres
    } else if url.starts_with("mysql") {
        DatabaseKind::Mysql
    } else if url.starts_with("sqlite") {
        DatabaseKind::Sqlite
    } else {
        DatabaseKind::Mssql
    }
}

/// 대상 스키마 목록에서 빠진 스키마의 캐시를 삭제한다 (목록이 비어 있으면 자동 모드라 그대로 둔다).
pub fn prune(state: &AppState, profile: &db_core::ConnectionProfile) {
    let kind = kind_of_url(&profile.connection_url);
    let keep = dedup_norm(kind, profile.cache_schemas.clone());
    if keep.is_empty() {
        return;
    }
    if let Some(conn) = state.cache.lock().unwrap().get_mut(&ukey(&profile.connection_url)) {
        conn.schemas.retain(|name, _| keep.contains(name));
    }
    persist_cache(state, &profile.connection_url);
}

/// 접속(URL) 전체 캐시 삭제
pub fn drop_connection(state: &AppState, url: &str) {
    state.cache.lock().unwrap().remove(&ukey(url));
}

/// 연결의 캐시된 스키마들을 빌려 쓴다. 캐시가 비어 있으면 백그라운드 적재를 시작하고 빈 맵을 넘긴다.
pub fn with_schemas<R>(
    state: &AppState,
    kind: DatabaseKind,
    url: &str,
    f: impl FnOnce(&BTreeMap<String, SchemaEntry>) -> R,
) -> R {
    {
        let store = state.cache.lock().unwrap();
        if let Some(conn) = store.get(&ukey(url)) {
            if conn.schemas.values().any(|e| !e.tables.is_empty()) {
                return f(&conn.schemas);
            }
        }
    }
    spawn_background_load(state, kind, url);
    f(&BTreeMap::new())
}

// ---------------------------------------------------------------- 파일 저장/복원

/// 접속 URL 에 대응하는 프로필 id
fn profile_id_for(state: &AppState, url: &str) -> Option<String> {
    let key = ukey(url);
    state.profiles.lock().unwrap().iter().find(|p| ukey(&p.connection_url) == key).map(|p| p.id.clone())
}

/// 이 접속의 캐시를 파일에 저장한다 (캐시가 비었으면 파일 삭제). 저장이 꺼져 있으면 아무 것도 하지 않는다.
pub fn persist_cache(state: &AppState, url: &str) {
    let Some(store) = &state.store else { return };
    let Some(id) = profile_id_for(state, url) else { return };
    let snapshot = state.cache.lock().unwrap().get(&ukey(url)).map(|c| c.schemas.clone());
    match snapshot {
        Some(schemas) if !schemas.is_empty() => {
            if let Err(e) = store.save_cache(&id, &schemas) {
                eprintln!("warning: could not save the schema cache: {e}");
            }
        }
        _ => store.delete_cache(&id),
    }
}

/// 시작할 때 저장된 캐시 파일을 메모리로 복원한다 (갱신은 수동).
pub fn load_persisted(state: &AppState) {
    let Some(store) = &state.store else { return };
    let profiles = state.profiles.lock().unwrap().clone();
    let mut cache = state.cache.lock().unwrap();
    for p in profiles {
        if let Some(schemas) = store.load_cache(&p.id) {
            cache.entry(ukey(&p.connection_url)).or_default().schemas = schemas;
        }
    }
}
