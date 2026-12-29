//! 접속별 스키마 오브젝트 캐시.
//!
//! - 접속 프로필의 `cache_schemas` 에 지정한 스키마(여러 개 가능)의 테이블/뷰/컬럼/키와
//!   프로시저/함수(드라이버가 지원하는 경우, 현재 Oracle)를 메모리에 적재한다.
//!   지정이 없으면 드라이버가 알려 주는 스키마 전체를 대상으로 한다(자동).
//! - 사이드바 트리, 컬럼 조회, 구문 검사, 그리드 편집(PK)이 모두 이 캐시를 사용한다.
//! - 자동 만료는 없다. 스키마 단위로 갱신(refresh)/삭제(clear)한다. DDL 을 실행하면 프론트가 갱신을 요청한다.
//! - 캐시 영역: 기본은 접속(비밀번호를 뺀 URL)마다 하나(로컬 캐시). 프로필에 공용 캐시 이름을 지정하면
//!   같은 이름의 접속들이 영역 하나(`shared:<이름>`)를 함께 쓰고, 스키마 이름이 같은 캐시 정보를 공유한다.
//! - 프로시저/함수는 정의(소스)도 캐시한다: 처음 열 때 저장하고, 다음에 열 때 DB 정의와 비교한다.

use axum::extract::{Json, State};
use db_core::{ColumnMeta, DatabaseKind, DbError, PackageMeta, RoutineMeta, RoutineParam, SchemaProvider, SequenceMeta, SynonymMeta, TableMeta};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::store::now_ms;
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
    /// 테이블 코멘트, 컬럼 코멘트, 인덱스 (스키마를 캐시할 때 함께 읽는다. 못 읽었으면 None 이고 필요할 때 읽는다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<TableDetails>,
}

/// 테이블 인덱스 하나 (컬럼은 인덱스 안의 순서대로. 내림차순은 ` DESC`, 식 인덱스는 식)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedIndex {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

/// 컬럼 코멘트 하나
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnComment {
    pub column: String,
    pub comment: String,
}

/// 테이블 코멘트와 인덱스 (Quick View, 자동 완성의 인덱스 표시)
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TableDetails {
    pub comment: Option<String>,
    /// 코멘트가 있는 컬럼만, 컬럼 순서대로
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_comments: Vec<ColumnComment>,
    pub indexes: Vec<CachedIndex>,
    /// DB 에서 읽은 시각 (epoch ms)
    pub loaded_at_ms: u64,
}

impl TableDetails {
    /// 인덱스마다 이 컬럼이 몇 번째 컬럼인지: [(인덱스 이름, 1부터의 순서)]
    pub fn column_positions(&self, column: &str) -> Vec<(&str, usize)> {
        let bare = |c: &str| {
            let c = c.trim();
            let c = c.strip_suffix(" DESC").or_else(|| c.strip_suffix(" ASC")).unwrap_or(c);
            c.trim_matches(|ch| ch == '"' || ch == '`' || ch == '[' || ch == ']').to_string()
        };
        self.indexes
            .iter()
            .filter_map(|i| i.columns.iter().position(|c| bare(c).eq_ignore_ascii_case(column)).map(|p| (i.name.as_str(), p + 1)))
            .collect()
    }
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
    /// 마지막 DDL 시각 (DB 값). 갱신 때 같으면 캐시된 정의를 유지한다
    #[serde(default)]
    pub last_ddl: Option<String>,
    /// 캐시된 정의 (`CREATE OR REPLACE ...`). 처음 열 때 저장된다
    #[serde(default)]
    pub source: Option<String>,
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
    /// 시퀀스 (Oracle / PostgreSQL / SQL Server). None: 아직 읽지 않음 (이 필드가 생기기 전에 저장된 캐시 포함)
    #[serde(default)]
    pub sequences: Option<Vec<SequenceMeta>>,
    /// 패키지와 서브프로그램 이름 (Oracle). None: 아직 읽지 않음 (이 필드가 생기기 전에 저장된 캐시 포함)
    #[serde(default)]
    pub packages: Option<Vec<PackageMeta>>,
    pub loaded_at_ms: u64,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct ConnCache {
    schemas: BTreeMap<String, SchemaEntry>,
    loading: HashSet<String>,
    /// 자동 완성에서 고른 항목의 기록 (가중치). 키는 [`usage_key`]
    usage: HashMap<String, Usage>,
}

/// 자동 완성 항목 하나를 고른 기록
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub count: u32,
    /// 마지막으로 고른 시각 (epoch ms)
    pub last_ms: u64,
}

/// 고른 횟수가 같으면 최근 것을 위로: 30일이 지날 때마다 가중치가 줄어든다 (30일 전 10회 = 오늘 5회)
const USAGE_HALF_LIFE_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;
/// 접속(캐시 영역)마다 보관하는 최대 항목 수. 넘으면 가중치가 낮은 것부터 지운다
const USAGE_MAX_ENTRIES: usize = 2000;

impl Usage {
    pub fn weight(&self, now_ms: u64) -> f64 {
        let age = now_ms.saturating_sub(self.last_ms) as f64;
        self.count as f64 / (1.0 + age / USAGE_HALF_LIFE_MS)
    }
}

/// 가중치 키: 항목 종류(Table/Column/...)와 이름(대소문자 무시)
pub fn usage_key(kind: &str, label: &str) -> String {
    format!("{}|{}", kind.to_lowercase(), label.to_lowercase())
}

/// 자동 완성에서 항목을 골랐다: 횟수와 시각을 올리고 파일에 저장한다
pub fn record_usage(state: &AppState, url: &str, kind: &str, label: &str) {
    let key = area_key(state, url);
    let now = now_ms();
    let snapshot = {
        let mut store = state.cache.lock().unwrap();
        let usage = &mut store.entry(key).or_default().usage;
        let u = usage.entry(usage_key(kind, label)).or_default();
        u.count = u.count.saturating_add(1);
        u.last_ms = now;
        if usage.len() > USAGE_MAX_ENTRIES {
            let mut all: Vec<(String, f64)> = usage.iter().map(|(k, u)| (k.clone(), u.weight(now))).collect();
            all.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (k, _) in all.into_iter().take(usage.len() - USAGE_MAX_ENTRIES) {
                usage.remove(&k);
            }
        }
        usage.clone()
    };
    if let (Some(store), Some((file_id, _))) = (&state.store, cache_file_target(state, url)) {
        if let Err(e) = store.save_usage(&file_id, &snapshot) {
            tracing::warn!("could not save completion usage: {e}");
        }
    }
}

/// 접속의 자동 완성 가중치 (키 → 가중치)
pub fn usage_weights(state: &AppState, url: &str) -> HashMap<String, f64> {
    let now = now_ms();
    let store = state.cache.lock().unwrap();
    store.get(&area_key(state, url)).map(|c| c.usage.iter().map(|(k, u)| (k.clone(), u.weight(now))).collect()).unwrap_or_default()
}

/// connection_url → 캐시
pub type CacheStore = Arc<Mutex<HashMap<String, ConnCache>>>;

/// 캐시/파일 키. 비밀번호를 뺀 URL 이라 비밀번호가 바뀌어도 같은 접속의 캐시로 취급한다.
pub fn ukey(url: &str) -> String {
    crate::store::split_secret(url).0
}

const SHARED_PREFIX: &str = "shared:";

/// 공용 캐시 영역 키
pub fn shared_key(name: &str) -> String {
    format!("{SHARED_PREFIX}{}", name.trim())
}

/// 공용 캐시 영역 키(또는 파일의 connection_id)에서 이름을 꺼낸다
pub fn shared_name(key: &str) -> Option<&str> {
    key.strip_prefix(SHARED_PREFIX)
}

tokio::task_local! {
    /// 요청이 가리키는 접속(프로필) ID (브라우저가 `X-Connection-Id` 헤더로 보낸다).
    /// 같은 URL 의 프로필이 여럿일 때(접속 복제) 어느 프로필의 설정(공용 캐시, 캐시 대상 스키마 등)을 쓸지 정한다
    pub static PROFILE_HINT: Option<String>;
}

/// 지금 요청의 접속 ID (없으면 None)
pub fn profile_hint() -> Option<String> {
    PROFILE_HINT.try_with(|h| h.clone()).ok().flatten()
}

/// 요청이 가리킨 접속 ID 의 프로필 (그 프로필의 URL 이 같을 때만. 헤더가 없거나 다르면 None)
pub fn hinted_profile<'a>(profiles: &'a [db_core::ConnectionProfile], url: &str) -> Option<&'a db_core::ConnectionProfile> {
    let id = profile_hint()?;
    let key = ukey(url);
    profiles.iter().find(|p| p.id == id && ukey(&p.connection_url) == key)
}

/// URL 에 해당하는 프로필: 같은 URL 의 프로필이 여럿이면 요청이 가리킨 접속 ID 의 프로필, 없으면 처음 것
pub fn profile_for_url<'a>(profiles: &'a [db_core::ConnectionProfile], url: &str) -> Option<&'a db_core::ConnectionProfile> {
    let key = ukey(url);
    let hint = profile_hint();
    let mut same = profiles.iter().filter(|p| ukey(&p.connection_url) == key);
    let first = same.next()?;
    if let Some(id) = hint.as_deref() {
        if first.id == id {
            return Some(first);
        }
        if let Some(p) = same.find(|p| p.id == id) {
            return Some(p);
        }
    }
    Some(first)
}

/// 접속이 쓰는 캐시 영역 키: 프로필에 공용 캐시 이름이 있으면 `shared:<이름>`, 아니면 로컬(비밀번호를 뺀 URL)
pub fn area_key(state: &AppState, url: &str) -> String {
    let shared = profile_for_url(&state.profiles.lock().unwrap(), url)
        .and_then(|p| p.shared_cache.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(shared_key));
    shared.unwrap_or_else(|| ukey(url))
}

/// 공용 캐시 파일 id: 파일 이름에 쓸 수 있는 글자 + 이름 해시 (특수문자만 다른 이름끼리 겹치지 않도록)
fn shared_file_id(key: &str) -> String {
    let name = shared_name(key).unwrap_or(key);
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    format!("shared-{safe}-{:08x}", h.finish() as u32)
}

/// v0.2.0-rc.28 까지 SQLite 의 `main` 스키마를 부르던 이름. 저장된 캐시와 접속의 캐시 대상 스키마에 남아 있을 수 있다
const SQLITE_OLD_SCHEMA: &str = "default";

/// 스키마 이름 정규화 (Oracle 은 대소문자 무시 → 대문자, SQLite 는 예전 이름 `default` → `main`)
fn norm(kind: DatabaseKind, name: &str) -> String {
    let t = name.trim();
    if kind == DatabaseKind::Oracle {
        t.to_uppercase()
    } else if kind == DatabaseKind::Sqlite && t == SQLITE_OLD_SCHEMA {
        "main".to_string()
    } else {
        t.to_string()
    }
}

/// 접속에 저장된 캐시 대상 스키마 중 SQLite 의 예전 이름을 바꾼다 (다른 DB 의 목록은 그대로)
pub(crate) fn update_schema_names(url: &str, schemas: Vec<String>) -> Vec<String> {
    if kind_of_url(url) == DatabaseKind::Sqlite {
        dedup_norm(DatabaseKind::Sqlite, schemas)
    } else {
        schemas
    }
}

/// 파일에서 읽은 SQLite 캐시의 예전 키 `default` 를 `main` 으로 옮긴다. 그대로 두면 같은 테이블이 두 스키마에 나온다.
/// 공용 캐시에는 다른 DB 의 `default` 스키마가 있을 수 있으므로 SQLite 드라이버가 채운 것(테이블의 스키마가 `main`)만 옮긴다
fn rename_old_sqlite_schema(schemas: &mut BTreeMap<String, SchemaEntry>) {
    if schemas.get(SQLITE_OLD_SCHEMA).is_some_and(|e| e.tables.iter().all(|t| t.schema == "main")) {
        if let Some(entry) = schemas.remove(SQLITE_OLD_SCHEMA) {
            schemas.entry("main".to_string()).or_insert(entry);
        }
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
    profile_for_url(&profiles, url)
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

impl From<ColumnMeta> for CachedColumn {
    fn from(c: ColumnMeta) -> Self {
        Self { name: c.name, type_name: c.raw_type_name, is_pk: c.is_primary_key, nullable: c.is_nullable }
    }
}

fn convert(tables: Vec<TableMeta>) -> Vec<CachedTable> {
    let mut out: Vec<CachedTable> = tables
        .into_iter()
        .map(|t| CachedTable {
            name: t.name,
            schema: t.schema,
            is_view: t.is_view,
            columns: t.columns.into_iter().map(CachedColumn::from).collect(),
            details: None,
        })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn convert_routines(routines: Vec<RoutineMeta>) -> Vec<CachedRoutine> {
    let mut out: Vec<CachedRoutine> = routines
        .into_iter()
        .map(|r| CachedRoutine {
            name: r.name,
            schema: r.schema,
            is_function: r.is_function,
            valid: r.valid,
            params: r.params,
            last_ddl: r.last_ddl,
            source: None,
        })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// 한 스키마를 DB 에서 다시 읽어 캐시에 저장한다. 실패하면 이전 내용은 유지하고 오류만 기록한다.
pub async fn refresh_schema(state: &AppState, kind: DatabaseKind, url: &str, schema: &str) -> SchemaEntry {
    let schema = norm(kind, schema);
    let key = area_key(state, url);
    // 이전에 캐시된 정의: 이름 → (마지막 DDL 시각, 정의)
    let prev_sources: HashMap<String, (Option<String>, String)> = {
        let mut store = state.cache.lock().unwrap();
        let conn = store.entry(key.clone()).or_default();
        conn.loading.insert(schema.clone());
        conn.schemas
            .get(&schema)
            .and_then(|e| e.routines.as_ref())
            .map(|rs| {
                rs.iter()
                    .filter_map(|r| r.source.clone().map(|s| (r.name.clone(), (r.last_ddl.clone(), s))))
                    .collect()
            })
            .unwrap_or_default()
    };

    let loaded = tokio::time::timeout(LOAD_TIMEOUT, async {
        let mut provider = provider_for(state, kind, url).await?;
        let tables = provider.get_schema_objects(&schema).await?;
        // 프로시저/함수/시노님을 못 읽어도 테이블 캐시는 살린다 (오류는 기록)
        let routines = match provider.get_routines(&schema).await {
            Ok(list) => {
                let mut out = convert_routines(list);
                // 정의가 캐시된 루틴: DDL 시각이 같으면 그대로, 바뀌었으면 DB 에서 다시 읽는다
                for r in &mut out {
                    if let Some((ddl, src)) = prev_sources.get(&r.name) {
                        r.source = if r.last_ddl.is_some() && *ddl == r.last_ddl {
                            Some(src.clone())
                        } else {
                            provider.get_routine_source(&r.schema, &r.name, r.is_function).await.ok()
                        };
                    }
                }
                Ok(out)
            }
            Err(e) => Err(e),
        };
        let synonyms = provider.get_synonyms(&schema).await;
        let sequences = provider.get_sequences(&schema).await;
        let packages = provider.get_packages(&schema).await;
        // 인덱스·코멘트 (정의 보기, 컬럼 자동 완성). 못 읽으면 테이블마다 필요할 때 읽는다
        // 캐시 키가 아니라 드라이버가 알려 준 실제 스키마명으로 읽는다
        let real = tables
            .iter()
            .map(|t| t.schema.as_str())
            .find(|s| !s.is_empty())
            .unwrap_or(&schema)
            .to_string();
        let details = read_schema_details(state, kind, url, &real).await;
        Ok::<_, DbError>((tables, routines, synonyms, sequences, packages, details))
    })
    .await;

    let mut store = state.cache.lock().unwrap();
    let conn = store.entry(key).or_default();
    conn.loading.remove(&schema);

    let previous = conn.schemas.get(&schema).cloned();
    // 실패: 이전 내용은 유지하고 오류만 기록한다
    let failed = |error: String| SchemaEntry {
        tables: previous.as_ref().map(|p| p.tables.clone()).unwrap_or_default(),
        routines: previous.as_ref().and_then(|p| p.routines.clone()),
        synonyms: previous.as_ref().and_then(|p| p.synonyms.clone()),
        sequences: previous.as_ref().and_then(|p| p.sequences.clone()),
        packages: previous.as_ref().and_then(|p| p.packages.clone()),
        loaded_at_ms: previous.as_ref().map(|p| p.loaded_at_ms).unwrap_or(0),
        error: Some(error),
    };
    let entry = match loaded {
        Ok(Ok((tables, routines, synonyms, sequences, packages, details))) => {
            let mut errors = Vec::new();
            let routines = match routines {
                Ok(r) => Some(r),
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
            let sequences = match sequences {
                Ok(s) => Some(s),
                Err(e) => {
                    errors.push(format!("sequences: {e}"));
                    previous.as_ref().and_then(|p| p.sequences.clone())
                }
            };
            let packages = match packages {
                Ok(p) => Some(p),
                Err(e) => {
                    errors.push(format!("packages: {e}"));
                    previous.as_ref().and_then(|p| p.packages.clone())
                }
            };
            let mut tables = convert(tables);
            match details {
                Ok(mut map) => {
                    let now = now_ms();
                    for t in &mut tables {
                        let rows = map.remove(&t.name);
                        t.details = Some(TableDetails {
                            comment: rows.as_ref().and_then(|r| r.comment.clone()),
                            column_comments: rows
                                .as_ref()
                                .map(|r| r.column_comments.iter().map(|(column, comment)| ColumnComment { column: column.clone(), comment: comment.clone() }).collect())
                                .unwrap_or_default(),
                            indexes: rows
                                .map(|r| r.indexes.into_iter().map(|i| CachedIndex { name: i.name, unique: i.unique, columns: i.columns }).collect())
                                .unwrap_or_default(),
                            loaded_at_ms: now,
                        });
                    }
                }
                Err(e) => errors.push(format!("indexes: {e}")),
            }
            let error = (!errors.is_empty()).then(|| errors.join("; "));
            SchemaEntry { tables, routines, synonyms, sequences, packages, loaded_at_ms: now_ms(), error }
        }
        Ok(Err(e)) => failed(e.to_string()),
        Err(_) => failed(format!("timeout ({}s)", LOAD_TIMEOUT.as_secs())),
    };
    conn.schemas.insert(schema, entry.clone());
    drop(store);
    persist_cache(state, url);
    entry
}

/// 스키마의 인덱스·테이블 코멘트·컬럼 코멘트를 풀의 연결로 한 번에 읽는다
async fn read_schema_details(
    state: &AppState,
    kind: DatabaseKind,
    url: &str,
    schema: &str,
) -> Result<HashMap<String, crate::tabledef::TableDetailRows>, String> {
    let cfg = crate::pool_config(state, url);
    let mut pooled = state.pool.acquire(&state.factory, kind, url, &cfg).await.map_err(|e| e.to_string())?;
    pooled.begin_op();
    let r = crate::tabledef::read_schema_details(pooled.conn(), kind, schema).await;
    pooled.end_op();
    r
}

/// 캐시된 테이블 하나의 인덱스·코멘트를 다시 읽어 캐시에 넣는다. 못 읽으면 비워 두고 필요할 때 읽는다
async fn reload_table_details(state: &AppState, kind: DatabaseKind, url: &str, schema_key: &str, name: &str) {
    let real = {
        let store = state.cache.lock().unwrap();
        store
            .get(&area_key(state, url))
            .and_then(|c| c.schemas.get(schema_key))
            .and_then(|e| e.tables.iter().find(|t| t.name == name))
            .map(|t| if t.schema.is_empty() { schema_key.to_string() } else { t.schema.clone() })
    };
    let Some(real) = real else { return };
    let cfg = crate::pool_config(state, url);
    let work = async {
        let mut pooled = state.pool.acquire(&state.factory, kind, url, &cfg).await.map_err(|e| e.to_string())?;
        pooled.begin_op();
        let r = crate::tabledef::read_details(pooled.conn(), kind, &real, name).await;
        pooled.end_op();
        r
    };
    if let Ok(Ok(rows)) = tokio::time::timeout(OBJECT_TIMEOUT, work).await {
        let details = TableDetails {
            comment: rows.comment,
            column_comments: rows.column_comments.into_iter().map(|(column, comment)| ColumnComment { column, comment }).collect(),
            indexes: rows.indexes.into_iter().map(|i| CachedIndex { name: i.name, unique: i.unique, columns: i.columns }).collect(),
            loaded_at_ms: now_ms(),
        };
        // 캐시 파일은 refresh_objects 가 끝에 저장한다
        with_cached_table(state, url, &real, name, |t| t.details = Some(details));
    }
}

/// 시퀀스를 읽는 DB (MySQL/SQLite 는 시퀀스가 없다)
fn has_sequences(kind: DatabaseKind) -> bool {
    matches!(kind, DatabaseKind::Oracle | DatabaseKind::Postgres | DatabaseKind::Mssql)
}

/// 대상 스키마 중 아직 적재되지 않은 것을 적재한다. 대상 목록을 돌려준다.
pub async fn ensure_loaded(state: &AppState, kind: DatabaseKind, url: &str) -> Result<Vec<String>, DbError> {
    let targets = resolve_targets(state, kind, url).await?;
    let key = area_key(state, url);
    for schema in &targets {
        // 공용 캐시: 같은 이름의 스키마를 다른 접속이 이미 적재했으면 그대로 쓴다
        let missing = {
            let store = state.cache.lock().unwrap();
            match store.get(&key).and_then(|c| c.schemas.get(schema)) {
                None => true,
                // 이전 시도가 실패했고 내용이 없으면 다시 시도
                Some(e) if e.error.is_some() && e.tables.is_empty() => true,
                // 프로시저/함수(파라미터)/시노님을 읽기 전에 저장된 Oracle 캐시는 한 번 다시 읽는다.
                // 시퀀스를 읽기 전에 저장된 캐시도 시퀀스가 있는 DB 면 한 번 다시 읽는다
                Some(e) => {
                    (kind == DatabaseKind::Oracle
                        && (e.synonyms.is_none()
                            || e.routines.as_ref().is_none_or(|rs| rs.iter().any(|r| r.params.is_none()))))
                        || (has_sequences(kind) && e.sequences.is_none())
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

/// 구문 검사용 이름: 캐시된 스키마, 독립 함수·프로시저, 패키지와 서브프로그램 (모두 소문자)
pub fn names_for_validation(state: &AppState, url: &str) -> validate::Names {
    let key = area_key(state, url);
    let store = state.cache.lock().unwrap();
    let mut names = validate::Names::default();
    let Some(conn) = store.get(&key) else { return names };
    for (schema, entry) in &conn.schemas {
        names.schemas.insert(schema.to_lowercase());
        for r in entry.routines.iter().flatten() {
            names.routines.insert(r.name.to_lowercase());
        }
        for p in entry.packages.iter().flatten() {
            names.packages.entry(p.name.to_lowercase()).or_default().extend(p.members.iter().map(|m| m.to_lowercase()));
        }
    }
    names
}

/// 구문 검사용 스키마 맵. 캐시가 비어 있으면 백그라운드로 적재를 시작하고 None.
pub fn schema_for_validation(state: &AppState, kind: DatabaseKind, url: &str) -> Option<validate::Schema> {
    let key = area_key(state, url);
    let (schema, any_loading) = {
        let store = state.cache.lock().unwrap();
        let Some(conn) = store.get(&key) else {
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
        // 시노님 (Oracle): 이름이 테이블과 달라도 테이블로 본다. 대상(시노님의 시노님이면 끝까지 따라감)이 캐시에 있으면
        // 그 컬럼으로 검사하고, 없으면(캐시하지 않은 스키마, DB 링크 등) 컬럼은 검사하지 않는다(빈 목록)
        let synonyms: Vec<&SynonymMeta> = conn.schemas.values().flat_map(|e| e.synonyms.iter().flatten()).collect();
        let find_syn = |owner: &str, name: &str| synonyms.iter().find(|s| s.owner.eq_ignore_ascii_case(owner) && s.name.eq_ignore_ascii_case(name)).copied();
        let find_table = |owner: &str, name: &str| {
            conn.schemas
                .iter()
                .filter(|(s, _)| s.eq_ignore_ascii_case(owner))
                .flat_map(|(_, e)| e.tables.iter())
                .find(|t| t.name.eq_ignore_ascii_case(name))
        };
        for syn in &synonyms {
            let mut target = (syn.target_owner.as_str(), syn.target_name.as_str());
            for _ in 0..5 {
                match find_syn(target.0, target.1) {
                    Some(next) => target = (next.target_owner.as_str(), next.target_name.as_str()),
                    None => break,
                }
            }
            let key = syn.name.to_lowercase();
            match find_table(target.0, target.1) {
                Some(t) => {
                    let cols = map.entry(key).or_default();
                    cols.extend(t.columns.iter().map(|c| c.name.to_lowercase()));
                }
                // 대상을 모르면 컬럼을 검사하지 않는다 (같은 이름의 테이블이 이미 있으면 그대로 둔다)
                None => {
                    map.entry(key).or_default();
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
    let key = area_key(state, url);
    {
        let mut store = state.cache.lock().unwrap();
        let conn = store.entry(key.clone()).or_default();
        if !conn.loading.is_empty() {
            return;
        }
        conn.loading.insert("*".to_string());
    }
    let state = state.clone();
    let url = url.to_string();
    // 백그라운드 작업에도 요청의 접속 ID 를 넘긴다 (같은 URL 의 다른 프로필 캐시에 적재하지 않도록)
    let hint = profile_hint();
    tokio::spawn(PROFILE_HINT.scope(hint, async move {
        // 적재 도중 패닉이 나도 "*" 표시가 남아 계속 적재 중으로 보이지 않도록 drop 에서 지운다
        struct ClearOnDrop(AppState, String);
        impl Drop for ClearOnDrop {
            fn drop(&mut self) {
                let mut store = self.0.cache.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(c) = store.get_mut(&self.1) {
                    c.loading.remove("*");
                }
            }
        }
        let _clear = ClearOnDrop(state.clone(), key);
        let _ = ensure_loaded(&state, kind, &url).await;
    }));
}

/// 캐시에서 테이블의 키 컬럼을 찾는다 (없으면 None → 호출자가 DB 에 직접 조회)
pub fn cached_primary_keys(state: &AppState, url: &str, schema: Option<&str>, table: &str) -> Option<Vec<String>> {
    let store = state.cache.lock().unwrap();
    let key = area_key(state, url);
    let conn = store.get(&key)?;
    let matches = |t: &CachedTable| t.name == table || t.name.eq_ignore_ascii_case(table);
    let found = conn
        .schemas
        .iter()
        .filter(|(name, _)| schema.map(|s| name.eq_ignore_ascii_case(s)).unwrap_or(true))
        .flat_map(|(_, e)| e.tables.iter())
        .find(|t| matches(t))?;
    Some(found.columns.iter().filter(|c| c.is_pk).map(|c| c.name.clone()).collect())
}

/// 스키마 없이 쓴 이름의 시노님 대상 (Oracle). 캐시된 시노님에서 접속 사용자의 개인 시노님 → 공용 시노님 순서로 찾고,
/// 대상이 다시 시노님이면 따라간다 (5단계까지). 캐시에 없으면 None
pub fn cached_synonym_target(state: &AppState, url: &str, user: &str, name: &str) -> Option<(String, String)> {
    let store = state.cache.lock().unwrap();
    let conn = store.get(&area_key(state, url))?;
    let all: Vec<&SynonymMeta> = conn.schemas.values().flat_map(|e| e.synonyms.iter().flatten()).collect();
    let find = |owner: &str, n: &str| all.iter().find(|s| s.owner.eq_ignore_ascii_case(owner) && s.name.eq_ignore_ascii_case(n)).copied();
    let first = find(user, name).or_else(|| find("PUBLIC", name))?;
    let mut target = (first.target_owner.clone(), first.target_name.clone());
    for _ in 0..5 {
        match find(&target.0, &target.1) {
            Some(s) => target = (s.target_owner.clone(), s.target_name.clone()),
            None => break,
        }
    }
    Some(target)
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
    pub sequences: usize,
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
    /// 공용 캐시를 쓰면 그 이름 (None = 로컬 캐시)
    pub shared_cache: Option<String>,
    pub schemas: Vec<StatusItem>,
}

fn status_of(state: &AppState, kind: DatabaseKind, url: &str) -> CacheStatus {
    let configured = configured(state, kind, url);
    let key = area_key(state, url);
    let store = state.cache.lock().unwrap();
    let conn = store.get(&key);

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
                // 백그라운드 적재("*")는 아직 적재되지 않은 스키마만 읽으므로, 이미 적재된 스키마는 적재 중이 아니다
                loading: conn
                    .map(|c| c.loading.contains(&name) || (c.loading.contains("*") && entry.is_none()))
                    .unwrap_or(false),
                tables: tables.iter().filter(|t| !t.is_view).count(),
                views: tables.iter().filter(|t| t.is_view).count(),
                routines: entry.and_then(|e| e.routines.as_ref()).map_or(0, |r| r.len()),
                synonyms: entry.and_then(|e| e.synonyms.as_ref()).map_or(0, |s| s.len()),
                sequences: entry.and_then(|e| e.sequences.as_ref()).map_or(0, |s| s.len()),
                columns: tables.iter().map(|t| t.columns.len()).sum(),
                loaded_at_ms: entry.map(|e| e.loaded_at_ms).unwrap_or(0),
                error: entry.and_then(|e| e.error.clone()),
                name,
            }
        })
        .collect();
    CacheStatus { auto: configured.is_empty(), configured, schemas, shared_cache: shared_name(&key).map(String::from) }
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
    let key = area_key(&state, &req.connection_url);
    {
        let mut store = state.cache.lock().unwrap();
        match &req.schemas {
            Some(list) if !list.is_empty() => {
                if let Some(conn) = store.get_mut(&key) {
                    for s in dedup_norm(req.kind, list.clone()) {
                        conn.schemas.remove(&s);
                    }
                }
            }
            _ => {
                store.remove(&key);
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
    /// 표시 이름 (드라이버가 알려 준 실제 스키마명)
    name: String,
    /// 캐시 키 (스키마 갱신/오브젝트 갱신 요청에 그대로 돌려준다)
    key: String,
    tables: Vec<TreeTable>,
    routines: Vec<TreeRoutine>,
    synonyms: Vec<SynonymMeta>,
    sequences: Vec<SequenceMeta>,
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
    let key = area_key(&state, &req.connection_url);
    let store = state.cache.lock().unwrap();
    let conn = store.get(&key);
    let schemas = targets
        .into_iter()
        .map(|name| {
            let entry = conn.and_then(|c| c.schemas.get(&name));
            // 드라이버가 테이블에 실제 스키마명을 채워 주면 그 이름을 표시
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
                sequences: entry.and_then(|e| e.sequences.clone()).unwrap_or_default(),
                error: entry.and_then(|e| e.error.clone()),
                loaded_at_ms: entry.map(|e| e.loaded_at_ms).unwrap_or(0),
                key: name,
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

#[derive(Serialize, Default)]
pub struct RoutineSourceResponse {
    /// 탭에 표시할 정의 (DB 값, DB 를 읽지 못하면 캐시 값)
    source: Option<String>,
    /// DB 정의와 캐시된 정의가 다를 때 캐시 값 (같거나 캐시가 없으면 None)
    cached_source: Option<String>,
    /// DB 정의가 캐시와 다름 → 캐시를 갱신할지 사용자에게 묻는다
    differs: bool,
    /// DB 를 읽지 못해 캐시된 정의를 돌려줬음
    from_cache: bool,
    error: Option<String>,
}

/// 비교용 정규화: 줄 끝 공백/CRLF 차이와 앞뒤 빈 줄은 무시
fn same_source(a: &str, b: &str) -> bool {
    let n = |s: &str| s.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string();
    n(a) == n(b)
}

/// 캐시된 루틴을 찾아 바꾼다 (없으면 None)
fn with_cached_routine<R>(
    state: &AppState,
    kind: DatabaseKind,
    url: &str,
    schema: &str,
    name: &str,
    f: impl FnOnce(&mut CachedRoutine) -> R,
) -> Option<R> {
    let key = area_key(state, url);
    let mut store = state.cache.lock().unwrap();
    let r = store
        .get_mut(&key)?
        .schemas
        .get_mut(&norm(kind, schema))?
        .routines
        .as_mut()?
        .iter_mut()
        .find(|r| r.name == name)?;
    Some(f(r))
}

/// 프로시저/함수 정의. 항상 DB 에서 읽고 캐시된 정의와 비교한다.
/// - 캐시에 정의가 없으면 DB 정의를 캐시에 저장한다.
/// - 다르면 `differs` 로 알리고 캐시는 그대로 둔다 (사용자가 확인하면 routine-cache-update 로 갱신).
/// - DB 를 읽지 못하면 캐시된 정의가 있을 때 그것을 돌려준다.
pub async fn routine_source(State(state): State<AppState>, Json(req): Json<RoutineSourceRequest>) -> Json<RoutineSourceResponse> {
    let work = async {
        let mut provider = provider_for(&state, req.kind, &req.connection_url).await?;
        provider.get_routine_source(&req.schema, &req.name, req.is_function).await
    };
    let db = match tokio::time::timeout(Duration::from_secs(30), work).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("timeout (30s)".to_string()),
    };
    let url = &req.connection_url;
    match db {
        Ok(source) => {
            let mut stored = false;
            let cached = with_cached_routine(&state, req.kind, url, &req.schema, &req.name, |r| match &r.source {
                None => {
                    r.source = Some(source.clone());
                    stored = true;
                    None
                }
                Some(c) if same_source(c, &source) => None,
                Some(c) => Some(c.clone()),
            })
            .flatten();
            if stored {
                persist_cache(&state, url);
            }
            Json(RoutineSourceResponse { differs: cached.is_some(), cached_source: cached, source: Some(source), ..Default::default() })
        }
        Err(e) => {
            let cached = with_cached_routine(&state, req.kind, url, &req.schema, &req.name, |r| r.source.clone()).flatten();
            Json(RoutineSourceResponse { from_cache: cached.is_some(), source: cached, error: Some(e), ..Default::default() })
        }
    }
}

#[derive(Serialize)]
pub struct RoutineCacheUpdateResponse {
    ok: bool,
    error: Option<String>,
}

/// 루틴 하나의 캐시(파라미터/상태/DDL 시각/정의)를 DB 기준으로 갱신한다. DB 에 없으면 캐시에서 뺀다.
pub async fn routine_cache_update(State(state): State<AppState>, Json(req): Json<RoutineSourceRequest>) -> Json<RoutineCacheUpdateResponse> {
    let schema = norm(req.kind, &req.schema);
    let result = match provider_for(&state, req.kind, &req.connection_url).await {
        Ok(mut provider) => refresh_routine(&state, provider.as_mut(), &req.connection_url, &schema, &req.name).await,
        Err(e) => Err(e.to_string()),
    };
    if result.is_ok() {
        persist_cache(&state, &req.connection_url);
    }
    match result {
        Ok(_) => Json(RoutineCacheUpdateResponse { ok: true, error: None }),
        Err(e) => Json(RoutineCacheUpdateResponse { ok: false, error: Some(e) }),
    }
}

/// 오브젝트 하나를 갱신하는 데 허용하는 시간
const OBJECT_TIMEOUT: Duration = Duration::from_secs(30);

async fn with_object_timeout<T>(work: impl std::future::Future<Output = Result<T, DbError>>) -> Result<T, String> {
    match tokio::time::timeout(OBJECT_TIMEOUT, work).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err(format!("timeout ({}s)", OBJECT_TIMEOUT.as_secs())),
    }
}

/// 캐시 영역(`area`)의 `schema_key` 항목에서 루틴 하나를 DB 기준으로 바꾼다. 반환: DB 에서 사라져 캐시에서 뺐는지.
async fn refresh_routine(
    state: &AppState,
    provider: &mut dyn SchemaProvider,
    url: &str,
    schema_key: &str,
    name: &str,
) -> Result<bool, String> {
    let (meta, source) = with_object_timeout(async {
        let meta = provider.get_routines(schema_key).await?.into_iter().find(|r| r.name == name);
        let source = match &meta {
            Some(m) => Some(provider.get_routine_source(&m.schema, &m.name, m.is_function).await?),
            None => None,
        };
        Ok((meta, source))
    })
    .await?;
    let key = area_key(state, url);
    let mut store = state.cache.lock().unwrap();
    let Some(routines) = store.get_mut(&key).and_then(|c| c.schemas.get_mut(schema_key)).and_then(|e| e.routines.as_mut()) else {
        return Err(format!("{schema_key} is not cached"));
    };
    routines.retain(|r| r.name != name);
    let removed = meta.is_none();
    if let Some(m) = meta {
        let mut r = convert_routines(vec![m]).remove(0);
        r.source = source;
        routines.push(r);
        routines.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    }
    Ok(removed)
}

/// 캐시된 테이블/뷰 하나의 컬럼과 PK 를 DB 에서 다시 읽는다. 컬럼이 없으면(삭제됨) 캐시에서 뺀다.
async fn refresh_table(
    state: &AppState,
    provider: &mut dyn SchemaProvider,
    url: &str,
    schema_key: &str,
    name: &str,
) -> Result<bool, String> {
    let key = area_key(state, url);
    // 드라이버에 넘길 실제 스키마명과 뷰 여부는 캐시에 있는 값을 쓴다
    let (schema, is_view) = {
        let store = state.cache.lock().unwrap();
        store
            .get(&key)
            .and_then(|c| c.schemas.get(schema_key))
            .and_then(|e| e.tables.iter().find(|t| t.name == name))
            .map(|t| (t.schema.clone(), t.is_view))
            .ok_or_else(|| format!("{schema_key}.{name} is not cached"))?
    };
    let columns = with_object_timeout(async {
        let cols = provider.get_columns(&schema, name).await?;
        // 드라이버마다 get_columns 의 PK 표시가 달라 PK 는 따로 읽어 맞춘다 (뷰는 PK 없음)
        let pks = if is_view || cols.is_empty() { vec![] } else { provider.get_primary_keys(&schema, name).await.unwrap_or_default() };
        Ok(cols
            .into_iter()
            .map(|c| {
                let pk = pks.iter().any(|p| p == &c.name);
                let mut col = CachedColumn::from(c);
                col.is_pk |= pk;
                col
            })
            .collect::<Vec<_>>())
    })
    .await?;
    let mut store = state.cache.lock().unwrap();
    let Some(entry) = store.get_mut(&key).and_then(|c| c.schemas.get_mut(schema_key)) else {
        return Err(format!("{schema_key} is not cached"));
    };
    if columns.is_empty() {
        entry.tables.retain(|t| t.name != name);
        return Ok(true);
    }
    if let Some(t) = entry.tables.iter_mut().find(|t| t.name == name) {
        t.columns = columns;
        // 코멘트·인덱스도 바뀌었을 수 있다: 바로 다시 읽는다 (reload_table_details)
        t.details = None;
    }
    Ok(false)
}

/// 스키마 하나의 시노님 목록을 DB 에서 다시 읽는다.
async fn refresh_synonyms(state: &AppState, provider: &mut dyn SchemaProvider, url: &str, schema_key: &str) -> Result<(), String> {
    let synonyms = with_object_timeout(provider.get_synonyms(schema_key)).await?;
    let key = area_key(state, url);
    let mut store = state.cache.lock().unwrap();
    let Some(entry) = store.get_mut(&key).and_then(|c| c.schemas.get_mut(schema_key)) else {
        return Err(format!("{schema_key} is not cached"));
    };
    entry.synonyms = Some(synonyms);
    Ok(())
}

/// 갱신할 트리 노드
#[derive(Deserialize, Clone)]
pub struct ObjectRef {
    /// "schema" | "table" | "routine" | "synonym" (뷰는 table)
    #[serde(rename = "type")]
    pub kind: String,
    /// 캐시 키 (트리 응답의 스키마 `key`)
    pub schema_key: String,
    /// 오브젝트 이름 (schema 는 무시)
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize)]
pub struct RefreshObjectsRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    pub objects: Vec<ObjectRef>,
}

#[derive(Serialize)]
pub struct RefreshObjectResult {
    #[serde(rename = "type")]
    kind: String,
    schema_key: String,
    name: String,
    ok: bool,
    /// DB 에서 사라져 캐시에서 뺐음
    removed: bool,
    error: Option<String>,
}

#[derive(Serialize)]
pub struct RefreshObjectsResponse {
    results: Vec<RefreshObjectResult>,
}

/// 트리에서 선택한 오브젝트만 캐시를 갱신한다.
/// - schema: 스키마 전체 (`refresh_schema`). 같은 스키마의 다른 항목은 건너뛴다.
/// - table: 컬럼/PK, routine: 파라미터/상태/정의, synonym: 그 스키마의 시노님 목록 (스키마당 한 번)
pub async fn refresh_objects(State(state): State<AppState>, Json(req): Json<RefreshObjectsRequest>) -> Json<RefreshObjectsResponse> {
    let url = &req.connection_url;
    let objects: Vec<ObjectRef> = req
        .objects
        .into_iter()
        .map(|o| ObjectRef { schema_key: norm(req.kind, &o.schema_key), ..o })
        .collect();
    let schemas: HashSet<String> = objects.iter().filter(|o| o.kind == "schema").map(|o| o.schema_key.clone()).collect();
    let mut results = Vec::new();
    let result = |o: &ObjectRef, r: Result<bool, String>| RefreshObjectResult {
        kind: o.kind.clone(),
        schema_key: o.schema_key.clone(),
        name: o.name.clone(),
        ok: r.is_ok(),
        removed: *r.as_ref().unwrap_or(&false),
        error: r.err(),
    };

    // 스키마 전체 갱신 (내부에서 캐시 파일 저장)
    for s in &schemas {
        let entry = refresh_schema(&state, req.kind, url, s).await;
        let o = ObjectRef { kind: "schema".into(), schema_key: s.clone(), name: String::new() };
        results.push(result(&o, entry.error.map_or(Ok(false), Err)));
    }

    let rest: Vec<&ObjectRef> = objects.iter().filter(|o| o.kind != "schema" && !schemas.contains(&o.schema_key)).collect();
    if !rest.is_empty() {
        let mut provider = match provider_for(&state, req.kind, url).await {
            Ok(p) => Some(p),
            Err(e) => {
                let e = e.to_string();
                results.extend(rest.iter().map(|o| result(o, Err(e.clone()))));
                None
            }
        };
        if let Some(provider) = provider.as_mut() {
            let mut synonyms_done: HashMap<String, Result<bool, String>> = HashMap::new();
            let mut seen = HashSet::new();
            for o in rest {
                if !seen.insert((o.kind.clone(), o.schema_key.clone(), o.name.clone())) {
                    continue;
                }
                let r = match o.kind.as_str() {
                    "table" => {
                        let r = refresh_table(&state, provider.as_mut(), url, &o.schema_key, &o.name).await;
                        if matches!(r, Ok(false)) {
                            reload_table_details(&state, req.kind, url, &o.schema_key, &o.name).await;
                        }
                        r
                    }
                    "routine" => refresh_routine(&state, provider.as_mut(), url, &o.schema_key, &o.name).await,
                    "synonym" => match synonyms_done.get(&o.schema_key) {
                        Some(r) => r.clone(),
                        None => {
                            let r = refresh_synonyms(&state, provider.as_mut(), url, &o.schema_key).await.map(|_| false);
                            synonyms_done.insert(o.schema_key.clone(), r.clone());
                            r
                        }
                    },
                    other => Err(format!("unknown object type: {other}")),
                };
                results.push(result(o, r));
            }
            persist_cache(&state, url);
        }
    }
    Json(RefreshObjectsResponse { results })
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
    let key = area_key(&state, &req.connection_url);
    {
        let store = state.cache.lock().unwrap();
        if let Some(conn) = store.get(&key) {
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
        Ok(Ok(cols)) => Json(ColumnsResponse { columns: cols.into_iter().map(CachedColumn::from).collect(), error: None }),
        Ok(Err(e)) => Json(ColumnsResponse { columns: vec![], error: Some(e.to_string()) }),
        Err(_) => Json(ColumnsResponse { columns: vec![], error: Some("timeout (10s)".to_string()) }),
    }
}

// ---------------------------------------------------------------- 프로필 변경 시 정리

pub(crate) fn kind_of_url(url: &str) -> DatabaseKind {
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
    // 공용 캐시는 다른 접속의 스키마도 들어 있으므로 정리하지 않는다
    if keep.is_empty() || profile.shared_cache.as_deref().is_some_and(|n| !n.trim().is_empty()) {
        return;
    }
    if let Some(conn) = state.cache.lock().unwrap().get_mut(&ukey(&profile.connection_url)) {
        conn.schemas.retain(|name, _| keep.contains(name));
    }
    persist_cache(state, &profile.connection_url);
}

/// 접속(URL) 전체 캐시 삭제 (로컬 캐시만. 공용 캐시는 다른 접속이 쓰므로 그대로 둔다)
pub fn drop_connection(state: &AppState, url: &str) {
    state.cache.lock().unwrap().remove(&ukey(url));
}

/// 캐시된 테이블 하나 (실제 스키마명과 이름이 같은 것)를 바꾼다. 없으면 None
fn with_cached_table<R>(state: &AppState, url: &str, schema: &str, name: &str, f: impl FnOnce(&mut CachedTable) -> R) -> Option<R> {
    let key = area_key(state, url);
    let mut store = state.cache.lock().unwrap();
    let t = store.get_mut(&key)?.schemas.values_mut().flat_map(|e| e.tables.iter_mut()).find(|t| t.schema == schema && t.name == name)?;
    Some(f(t))
}

/// 캐시된 테이블의 코멘트·인덱스 (캐시에 없거나 아직 읽지 못했으면 None)
pub fn cached_table_details(state: &AppState, url: &str, schema: &str, name: &str) -> Option<TableDetails> {
    with_cached_table(state, url, schema, name, |t| t.details.clone()).flatten()
}

/// 테이블의 코멘트·인덱스를 캐시에 넣고 캐시 파일도 저장한다. 캐시에 없는 테이블이면 false
pub fn store_table_details(state: &AppState, url: &str, schema: &str, name: &str, details: TableDetails) -> bool {
    let found = with_cached_table(state, url, schema, name, |t| t.details = Some(details)).is_some();
    if found {
        persist_cache(state, url);
    }
    found
}

/// 연결의 캐시된 스키마들을 빌려 쓴다. 캐시가 비어 있으면 백그라운드 적재를 시작하고 빈 맵을 넘긴다.
pub fn with_schemas<R>(
    state: &AppState,
    kind: DatabaseKind,
    url: &str,
    f: impl FnOnce(&BTreeMap<String, SchemaEntry>) -> R,
) -> R {
    let key = area_key(state, url);
    {
        let store = state.cache.lock().unwrap();
        if let Some(conn) = store.get(&key) {
            // 테이블이 없어도 루틴/시노님/시퀀스만 있는 스키마는 적재된 것으로 본다
            if conn.schemas.values().any(|e| {
                !e.tables.is_empty()
                    || e.routines.as_ref().is_some_and(|r| !r.is_empty())
                    || e.synonyms.as_ref().is_some_and(|s| !s.is_empty())
                    || e.sequences.as_ref().is_some_and(|s| !s.is_empty())
            }) {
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
    profile_for_url(&state.profiles.lock().unwrap(), url).map(|p| p.id.clone())
}

/// 이 접속의 캐시 영역을 파일에 저장한다 (캐시가 비었으면 파일 삭제). 저장이 꺼져 있으면 아무 것도 하지 않는다.
/// 로컬 캐시는 프로필 id 파일, 공용 캐시는 `shared-<이름>-<해시>` 파일 (파일 안의 connection_id 는 `shared:<이름>`).
/// 이 접속의 캐시 영역을 저장할 파일 id 와 파일 안의 connection_id
fn cache_file_target(state: &AppState, url: &str) -> Option<(String, String)> {
    let key = area_key(state, url);
    if shared_name(&key).is_some() {
        Some((shared_file_id(&key), key))
    } else {
        profile_id_for(state, url).map(|id| (id.clone(), id))
    }
}

pub fn persist_cache(state: &AppState, url: &str) {
    let Some(store) = &state.store else { return };
    let key = area_key(state, url);
    let Some((file_id, owner)) = cache_file_target(state, url) else { return };
    let snapshot = state.cache.lock().unwrap().get(&key).map(|c| c.schemas.clone());
    match snapshot {
        Some(schemas) if !schemas.is_empty() => {
            if let Err(e) = store.save_cache_as(&file_id, &owner, &schemas) {
                tracing::warn!("could not save the schema cache: {e}");
            }
        }
        _ => store.delete_cache(&file_id),
    }
}

/// 시작할 때 저장된 캐시 파일을 메모리로 복원한다 (갱신은 수동).
pub fn load_persisted(state: &AppState) {
    let Some(store) = &state.store else { return };
    let profiles = state.profiles.lock().unwrap().clone();
    let mut cache = state.cache.lock().unwrap();
    for p in profiles {
        let sqlite = kind_of_url(&p.connection_url) == DatabaseKind::Sqlite;
        match p.shared_cache.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => {
                let key = shared_key(name);
                if !cache.contains_key(&key) {
                    let schemas = store.load_cache(&shared_file_id(&key));
                    let usage = store.load_usage(&shared_file_id(&key));
                    if schemas.is_some() || !usage.is_empty() {
                        let c = cache.entry(key).or_default();
                        c.schemas = schemas.unwrap_or_default();
                        c.usage = usage;
                    }
                }
                if let Some(c) = cache.get_mut(&shared_key(name)).filter(|_| sqlite) {
                    rename_old_sqlite_schema(&mut c.schemas);
                }
            }
            None => {
                let schemas = store.load_cache(&p.id);
                let usage = store.load_usage(&p.id);
                if schemas.is_some() || !usage.is_empty() {
                    let c = cache.entry(ukey(&p.connection_url)).or_default();
                    c.schemas = schemas.unwrap_or_default();
                    c.usage = usage;
                    if sqlite {
                        rename_old_sqlite_schema(&mut c.schemas);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_details_are_saved_with_the_cache() {
        let details = TableDetails {
            comment: Some("orders".into()),
            column_comments: vec![ColumnComment { column: "A".into(), comment: "first".into() }],
            indexes: vec![CachedIndex { name: "IX_A".into(), unique: false, columns: vec!["A".into(), "B DESC".into()] }],
            loaded_at_ms: 5,
        };
        let table = |d| CachedTable { name: "T".into(), schema: "S".into(), is_view: false, columns: vec![], details: d };
        // 아직 읽지 못한 것은 파일에 남기지 않는다
        assert!(!serde_json::to_string(&table(None)).unwrap().contains("details"));
        let saved = serde_json::to_string(&table(Some(details))).unwrap();
        let back: CachedTable = serde_json::from_str(&saved).unwrap();
        let d = back.details.unwrap();
        assert_eq!(d.loaded_at_ms, 5);
        assert_eq!(d.comment.as_deref(), Some("orders"));
        assert_eq!(d.column_comments, vec![ColumnComment { column: "A".into(), comment: "first".into() }]);
        assert_eq!(d.column_positions("b"), vec![("IX_A", 2)]);
    }

    #[test]
    fn shared_keys_and_file_ids() {
        assert_eq!(shared_key(" HR-ALL "), "shared:HR-ALL");
        assert_eq!(shared_name("shared:HR-ALL"), Some("HR-ALL"));
        assert_eq!(shared_name("oracle://u@h/x"), None);
        let a = shared_file_id("shared:a/b");
        let b = shared_file_id("shared:a?b");
        assert!(a.starts_with("shared-a_b-") && b.starts_with("shared-a_b-"));
        assert_ne!(a, b, "names that differ only in special characters must not share a file");
    }

    fn profile(id: &str, url: &str, shared: Option<&str>) -> db_core::ConnectionProfile {
        db_core::ConnectionProfile {
            id: id.into(),
            name: id.into(),
            environment: db_core::EnvironmentTheme::preset(db_core::EnvironmentLevel::Local),
            connection_url: url.into(),
            read_only: false,
            cache_schemas: vec!["HR".into()],
            secret_missing: false,
            group: None,
            shared_cache: shared.map(String::from),
            pool_max: None,
            pool_idle_secs: None,
            manual_commit: false,
            warn_nolock: false,
            save_password: true,
            login_required: false,
            has_password: false,
        }
    }

    #[test]
    fn synonyms_with_other_names_pass_validation() {
        let dir = std::env::temp_dir().join(format!("dbtool-cache-syn-{}", std::process::id()));
        let url = "oracle://u@h:1521/svc";
        let st = state(&dir, vec![profile("p", url, None)]);
        let syn = |owner: &str, name: &str, to: &str, tn: &str| db_core::SynonymMeta {
            owner: owner.into(),
            name: name.into(),
            target_owner: to.into(),
            target_name: tn.into(),
        };
        let mut hr = entry("EMP_T");
        hr.tables[0].columns =
            vec![CachedColumn { name: "ID".into(), type_name: "NUMBER".into(), is_pk: true, nullable: false }];
        hr.synonyms = Some(vec![
            syn("PUBLIC", "EMP_SYN", "HR", "EMP_T"),
            // 시노님의 시노님
            syn("PUBLIC", "EMP_SYN2", "PUBLIC", "EMP_SYN"),
            // 대상이 캐시에 없는 시노님 (다른 스키마)
            syn("PUBLIC", "FAR_SYN", "OTHER", "UNKNOWN_T"),
        ]);
        st.cache.lock().unwrap().entry(area_key(&st, url)).or_default().schemas.insert("HR".into(), hr);
        let schema = schema_for_validation(&st, DatabaseKind::Oracle, url).expect("schema");
        let check = |sql: &str| validate::validate(sql, DatabaseKind::Oracle, Some(&schema)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        assert!(check("SELECT ID FROM EMP_SYN").is_empty());
        assert!(check("SELECT S.ID FROM EMP_SYN2 S").is_empty());
        assert_eq!(check("SELECT NOPE FROM EMP_SYN"), vec!["Unknown column 'NOPE'".to_string()]);
        // 대상을 모르면 테이블은 맞고 컬럼은 검사하지 않는다
        assert!(check("SELECT ANY_COL FROM FAR_SYN").is_empty());
        assert_eq!(check("SELECT ID FROM NO_SUCH_T"), vec!["Unknown table 'NO_SUCH_T'".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn duplicated_profile_with_same_url_uses_its_own_cache_setting() {
        // 접속 복제: 같은 URL, 원본은 공용 캐시 APP, 복제본은 로컬 캐시
        let dir = std::env::temp_dir().join(format!("dbtool-cache-dup-{}", std::process::id()));
        let url = "oracle://u@h:1521/svc";
        let mut copy = profile("copy", url, None);
        copy.cache_schemas = vec!["SALES".into()];
        let st = state(&dir, vec![profile("orig", url, Some("APP")), copy]);
        // 접속 ID 가 없으면(이전 브라우저) 처음 프로필
        assert_eq!(area_key(&st, url), "shared:APP");
        // 복제본을 가리키면 로컬 캐시와 그 접속의 캐시 대상 스키마
        let (key, schemas, file) = PROFILE_HINT
            .scope(Some("copy".into()), async { (area_key(&st, url), configured(&st, DatabaseKind::Oracle, url), cache_file_target(&st, url)) })
            .await;
        assert_eq!(key, ukey(url));
        assert_eq!(schemas, vec!["SALES".to_string()]);
        assert_eq!(file, Some(("copy".to_string(), "copy".to_string())));
        // 원본을 가리키면 공용 캐시
        let key = PROFILE_HINT.scope(Some("orig".into()), async { area_key(&st, url) }).await;
        assert_eq!(key, "shared:APP");
        // 다른 URL 의 접속 ID 는 무시한다
        let key = PROFILE_HINT.scope(Some("copy".into()), async { area_key(&st, "oracle://u@other:1521/svc") }).await;
        assert_eq!(key, ukey("oracle://u@other:1521/svc"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sqlite_schema_cache_reads_indexes_of_the_main_schema() {
        let dir = std::env::temp_dir().join(format!("dbtool-cache-sqlite-ix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("ix.db");
        let url = format!("sqlite://{}", db.to_string_lossy().replace('\\', "/"));
        let st = state(&dir, vec![]);
        let mut c = db_drivers::DriverFactory::new().get_driver(DatabaseKind::Sqlite).unwrap().connect(&url).await.unwrap();
        for sql in ["CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT)", "CREATE INDEX ix_t_a ON t (a)"] {
            c.execute_query(sql, &[], tokio_util::sync::CancellationToken::new()).await.unwrap();
        }
        drop(c);
        let entry = refresh_schema(&st, DatabaseKind::Sqlite, &url, "main").await;
        assert_eq!(entry.error, None);
        let t = entry.tables.iter().find(|t| t.name == "t").unwrap();
        let details = t.details.as_ref().expect("details loaded with the cache");
        assert!(details.indexes.iter().any(|i| i.name == "ix_t_a"), "{:?}", details.indexes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn state(dir: &std::path::Path, profiles: Vec<db_core::ConnectionProfile>) -> AppState {
        let store = crate::store::Store::new(dir.to_path_buf(), Arc::new(crate::store::MemorySecretStore::default()));
        AppState {
            factory: Arc::new(db_drivers::DriverFactory::new()),
            autocomplete: Arc::new(Mutex::new(db_core::AutocompleteIndex::new())),
            binder: Arc::new(Mutex::new(db_core::VariableBinder::new())),
            formatter: Arc::new(db_formatter::SqlFormatter::new(db_formatter::FormatterConfig::default())),
            profiles: Arc::new(Mutex::new(profiles)),
            cache: Arc::new(Mutex::new(HashMap::new())),
            pool: db_drivers::ConnectionPool::new(),
            tx: db_drivers::TxSessions::new(),
            applies: Arc::new(Mutex::new(HashMap::new())),
            runs: Arc::new(Mutex::new(HashMap::new())),
            history: Arc::new(crate::history::HistoryStore::new(None)),
            cursors: Arc::new(Mutex::new(HashMap::new())),
            store: Some(Arc::new(store)),
            groups: Arc::new(Mutex::new(vec![])),
            storage_warnings: Arc::new(Mutex::new(vec![])),
            last_export: Arc::new(Mutex::new(None)),
            data_dir: dir.to_path_buf(),
            desktop: false,
            account: Arc::new(crate::account::AccountGate::new(None)),
        }
    }

    fn entry(table: &str) -> SchemaEntry {
        SchemaEntry {
            tables: vec![CachedTable { name: table.into(), schema: "HR".into(), is_view: false, columns: vec![], details: None }],
            routines: None,
            synonyms: None,
            packages: None,
            sequences: None,
            loaded_at_ms: 1,
            error: None,
        }
    }

    #[test]
    fn shared_area_is_used_by_every_connection_with_the_same_name_and_persists() {
        let dir = std::env::temp_dir().join(format!("dbtool-shared-cache-{}", now_ms()));
        let (a, b, c) = ("oracle://u@h1:1521/DEV", "oracle://u@h2:1521/QA", "oracle://u@h3:1521/LOCAL");
        let profiles = || vec![profile("a", a, Some("APP")), profile("b", b, Some(" APP ")), profile("c", c, None)];
        let st = state(&dir, profiles());

        // 같은 공용 캐시 이름 → 같은 영역, 이름 없으면 로컬 영역
        assert_eq!(area_key(&st, a), "shared:APP");
        assert_eq!(area_key(&st, b), "shared:APP");
        assert_eq!(area_key(&st, c), ukey(c));

        // A 로 적재한 HR 을 B 가 그대로 본다 (스키마 이름이 같은 캐시 정보)
        st.cache.lock().unwrap().entry(area_key(&st, a)).or_default().schemas.insert("HR".into(), entry("EMP"));
        st.cache.lock().unwrap().entry(area_key(&st, a)).or_default().schemas.insert("OTHER".into(), entry("X"));
        let seen_by_b = with_schemas(&st, DatabaseKind::Oracle, b, |s| s.get("HR").map(|e| e.tables[0].name.clone()));
        assert_eq!(seen_by_b.as_deref(), Some("EMP"));
        assert!(st.cache.lock().unwrap().get(&ukey(c)).is_none(), "local connection does not see the shared area");

        // 공용 영역은 prune 대상이 아니다 (B 가 HR 만 대상으로 해도 OTHER 유지)
        prune(&st, &profiles()[1]);
        assert!(st.cache.lock().unwrap()[&area_key(&st, a)].schemas.contains_key("OTHER"));

        // 파일 저장 → 재시작 시 공용 영역으로 복원
        persist_cache(&st, b);
        let files = st.store.as_ref().unwrap().list_cache_files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].connection_id, "shared:APP");
        let st2 = state(&dir, profiles());
        load_persisted(&st2);
        let cache = st2.cache.lock().unwrap();
        assert_eq!(cache["shared:APP"].schemas["HR"].tables[0].name, "EMP");
        assert!(cache.get(&ukey(a)).is_none() && cache.get(&ukey(b)).is_none());
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 이름이 `default` 이던 때 저장한 SQLite 캐시는 `main` 으로 옮기고, 다른 DB 의 `default` 스키마는 그대로 둔다
    #[test]
    fn sqlite_cache_saved_with_the_old_schema_name_moves_to_main() {
        let dir = std::env::temp_dir().join(format!("dbtool-cache-old-sqlite-{}", now_ms()));
        let (lite, lite2, pg) = ("sqlite://a.db", "sqlite://b.db", "postgres://u@h/db");
        let mut st = state(&dir, vec![profile("lite", lite, None), profile("lite2", lite2, Some("S")), profile("pg", pg, None), profile("pg2", "postgres://u@h/db2", Some("P"))]);
        let old = |table: &str, schema: &str| {
            let mut e = entry(table);
            e.tables[0].schema = schema.into();
            BTreeMap::from([("default".to_string(), e)])
        };
        let store = st.store.clone().unwrap();
        store.save_cache("lite", &old("orders", "main")).unwrap();
        store.save_cache("pg", &old("orders", "default")).unwrap();
        for (name, schema) in [("S", "main"), ("P", "default")] {
            let key = shared_key(name);
            store.save_cache_as(&shared_file_id(&key), &key, &old("orders", schema)).unwrap();
        }
        load_persisted(&st);
        let names = |st: &AppState, url: &str| st.cache.lock().unwrap()[&area_key(st, url)].schemas.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&st, lite), ["main"]);
        assert_eq!(names(&st, lite2), ["main"]);
        assert_eq!(names(&st, pg), ["default"]);
        assert_eq!(names(&st, "postgres://u@h/db2"), ["default"]);
        assert_eq!(cached_primary_keys(&st, lite, Some("main"), "orders"), Some(vec![]));

        // SQLite 접속이 함께 쓰는 공용 캐시라도 다른 DB 가 채운 `default` 는 옮기지 않는다
        let key = shared_key("S");
        store.save_cache_as(&shared_file_id(&key), &key, &old("orders", "default")).unwrap();
        st.cache = Arc::new(Mutex::new(HashMap::new()));
        load_persisted(&st);
        assert_eq!(names(&st, lite2), ["default"]);

        // 새 이름의 캐시가 이미 있으면 그것을 남긴다
        let mut both = old("stale", "main");
        both.insert("main".into(), old("fresh", "main").remove("default").unwrap());
        rename_old_sqlite_schema(&mut both);
        assert_eq!(both.keys().collect::<Vec<_>>(), ["main"]);
        assert_eq!(both["main"].tables[0].name, "fresh");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_sqlite_schema_name_is_replaced_in_profiles_only_for_sqlite() {
        let list = |url: &str, names: &[&str]| update_schema_names(url, names.iter().map(|s| s.to_string()).collect());
        assert_eq!(list("sqlite://a.db", &["default"]), ["main"]);
        assert_eq!(list("sqlite://a.db", &["default", "main"]), ["main"]);
        assert_eq!(list("mysql://u@h/d", &["default", "main"]), ["default", "main"]);
        assert_eq!(norm(DatabaseKind::Sqlite, "default"), "main");
        assert_eq!(norm(DatabaseKind::Mysql, "default"), "default");
    }

    #[test]
    fn synonym_targets_follow_private_then_public_and_chains() {
        let dir = std::env::temp_dir().join(format!("dbtool-syn-cache-{}", now_ms()));
        let url = "oracle://test@h:1521/X";
        let st = state(&dir, vec![profile("a", url, None)]);
        let syn = |owner: &str, name: &str, to: &str, target: &str| SynonymMeta { owner: owner.into(), name: name.into(), target_owner: to.into(), target_name: target.into() };
        let mut hr = entry("EMP");
        hr.tables[0].columns = vec![CachedColumn { name: "ID".into(), type_name: "NUMBER".into(), is_pk: true, nullable: false }];
        hr.synonyms = Some(vec![
            syn("PUBLIC", "EMP", "HR", "EMP"),
            // 공용 시노님 → 다른 시노님 → 테이블
            syn("PUBLIC", "STAFF", "APP", "STAFF_SYN"),
            syn("APP", "STAFF_SYN", "HR", "EMP"),
            // 개인 시노님이 같은 이름의 공용 시노님보다 우선
            syn("PUBLIC", "DEPT", "OLD", "DEPT"),
            syn("TEST", "DEPT", "HR", "DEPT"),
        ]);
        st.cache.lock().unwrap().entry(area_key(&st, url)).or_default().schemas.insert("HR".into(), hr);
        assert_eq!(cached_synonym_target(&st, url, "TEST", "emp"), Some(("HR".into(), "EMP".into())));
        assert_eq!(cached_synonym_target(&st, url, "TEST", "STAFF"), Some(("HR".into(), "EMP".into())));
        assert_eq!(cached_synonym_target(&st, url, "TEST", "DEPT"), Some(("HR".into(), "DEPT".into())));
        assert_eq!(cached_synonym_target(&st, url, "SCOTT", "DEPT"), Some(("OLD".into(), "DEPT".into())));
        assert_eq!(cached_synonym_target(&st, url, "TEST", "NONE"), None);
        // 시노님 대상 테이블의 PK
        assert_eq!(cached_primary_keys(&st, url, Some("HR"), "EMP"), Some(vec!["ID".to_string()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn completion_usage_is_weighted_persisted_and_restored() {
        let dir = std::env::temp_dir().join(format!("dbtool-usage-{}", now_ms()));
        let url = "postgres://u@h:5432/db";
        let st = state(&dir, vec![profile("a", url, None)]);
        record_usage(&st, url, "Table", "Orders");
        record_usage(&st, url, "Table", "orders");
        record_usage(&st, url, "Column", "status");
        let w = usage_weights(&st, url);
        assert!((w[&usage_key("Table", "ORDERS")] - 2.0).abs() < 0.01, "{w:?}");
        assert!(w[&usage_key("Column", "status")] < w[&usage_key("Table", "orders")]);
        // 오래될수록 줄어든다: 30일 전 2회 = 지금 1회
        let old = Usage { count: 2, last_ms: now_ms() - 30 * 24 * 3600 * 1000 };
        assert!((old.weight(now_ms()) - 1.0).abs() < 0.01);
        // 재시작: 캐시 파일이 없어도 가중치 파일은 복원
        let st2 = state(&dir, vec![profile("a", url, None)]);
        load_persisted(&st2);
        assert_eq!(usage_weights(&st2, url).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn source_comparison_ignores_trailing_whitespace_and_crlf() {
        assert!(same_source("CREATE X AS\r\nBEGIN  \r\nNULL;\r\nEND;\r\n/\r\n", "\nCREATE X AS\nBEGIN\nNULL;\nEND;\n/"));
        assert!(!same_source("BEGIN NULL; END;", "BEGIN NULL ; END;"));
    }
}
