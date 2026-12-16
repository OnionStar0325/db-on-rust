//! 에디터 Ctrl+Q: 커서 위치 오브젝트의 정의.
//!
//! 이름(선택적으로 `스키마.이름`)을 스키마 캐시에서 찾는다: 테이블/뷰 → 프로시저/함수 → 시퀀스 → 시노님(대상으로 다시 찾음).
//! - 테이블: 캐시된 컬럼으로 만든 `CREATE TABLE` 형태
//! - 뷰: DB 에서 읽은 정의 (못 읽으면 컬럼 목록)
//! - 프로시저/함수: 캐시된 정의, 없으면 DB 에서 읽음
//! - 시퀀스: 캐시된 속성으로 만든 `CREATE SEQUENCE` 형태
//!
//! 캐시가 아직 없으면(처음 접속 직후) DB 에서 테이블 컬럼을 직접 읽어 본다.

use axum::extract::{Json, State};
use db_core::{DatabaseKind, SequenceMeta};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

use crate::cache::{self, CachedColumn, CachedIndex, CachedRoutine, CachedTable, SchemaEntry, TableDetails};
use crate::AppState;

const LIVE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
pub struct DescribeRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    /// 이름 앞의 한정자 (`HR.EMP` 의 HR). 없으면 기본/현재 스키마 우선
    #[serde(default)]
    pub schema: Option<String>,
    pub name: String,
    /// 프로시저/함수만 찾는다 (에디터 Ctrl+클릭). 정의(text)는 읽지 않는다
    #[serde(default)]
    pub routine: bool,
    /// 테이블/뷰의 코멘트·인덱스는 캐시에 있을 때만 붙인다. 없으면 `details_pending` 으로 알리고,
    /// 화면은 정의를 먼저 보여 준 뒤 `/api/schema/table-details` 로 따로 읽는다
    #[serde(default)]
    pub defer_details: bool,
}

/// 코멘트·인덱스를 따로 읽을 테이블 (`/api/schema/table-details`)
#[derive(Deserialize)]
pub struct TableDetailsRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    pub schema: String,
    pub name: String,
}

/// 아직 읽지 않은 코멘트·인덱스의 대상 (실제 스키마와 이름)
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct DetailsRef {
    pub schema: String,
    pub name: String,
}

#[derive(Serialize, Default, Debug, PartialEq, Eq)]
pub struct DescribeResponse {
    /// TABLE | VIEW | FUNCTION | PROCEDURE | SEQUENCE (찾지 못하면 None)
    pub kind: Option<String>,
    pub schema: Option<String>,
    pub name: Option<String>,
    /// 시노님을 거쳐 찾았으면 `OWNER.SYNONYM`
    pub via_synonym: Option<String>,
    /// 표시할 정의 (SQL)
    pub text: Option<String>,
    pub error: Option<String>,
    /// 테이블/뷰: 테이블 코멘트
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// 테이블/뷰: 코멘트가 있는 컬럼의 코멘트 (컬럼 순서대로)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_comments: Option<Vec<cache::ColumnComment>>,
    /// 테이블/뷰: 인덱스 (읽지 못했으면 None)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexes: Option<Vec<CachedIndex>>,
    /// 코멘트·인덱스를 스키마 캐시에서 가져왔으면 그 정보를 읽은 시각 (epoch ms)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_cached_at: Option<u64>,
    /// 코멘트·인덱스를 읽지 못한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_error: Option<String>,
    /// `defer_details`: 코멘트·인덱스가 캐시에 없어 DB 에서 따로 읽어야 한다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_pending: Option<DetailsRef>,
}

/// 코멘트·인덱스를 DB 에서 읽는 데 허용하는 시간
const DETAILS_TIMEOUT: Duration = Duration::from_secs(10);

/// 테이블 하나의 코멘트·인덱스.
/// - 스키마 캐시에 저장된 것(읽는 데 1초를 넘었던 것)이 있으면 그것을 쓴다 (`true` = 캐시).
/// - 아니면 DB 에서 읽는다. 1초를 넘게 걸렸으면 스키마 캐시에 저장하고(파일 포함), 아니면 메모리에만 잠시 둔다.
pub(crate) async fn table_details(state: &AppState, kind: DatabaseKind, url: &str, schema: &str, name: &str) -> Result<(TableDetails, bool), String> {
    if let Some(d) = cache::cached_table_details(state, url, schema, name).filter(|d| !d.transient) {
        return Ok((d, true));
    }
    let cfg = crate::pool_config(state, url);
    let work = async {
        let mut pooled = state.pool.acquire(&state.factory, kind, url, &cfg).await.map_err(|e| e.to_string())?;
        pooled.begin_op();
        // 접속을 얻는 시간(새 연결)은 빼고 잰다
        let started = std::time::Instant::now();
        let read = crate::tabledef::read_details(pooled.conn(), kind, schema, name).await;
        let elapsed = started.elapsed();
        pooled.end_op();
        read.map(|r| (r, elapsed))
    };
    let (rows, elapsed) = match tokio::time::timeout(DETAILS_TIMEOUT, work).await {
        Ok(r) => r?,
        Err(_) => return Err(format!("timeout ({}s)", DETAILS_TIMEOUT.as_secs())),
    };
    let details = TableDetails {
        comment: rows.comment,
        column_comments: rows.column_comments.into_iter().map(|(column, comment)| cache::ColumnComment { column, comment }).collect(),
        indexes: rows.indexes.into_iter().map(|i| CachedIndex { name: i.name, unique: i.unique, columns: i.columns }).collect(),
        loaded_at_ms: crate::store::now_ms(),
        transient: elapsed.as_millis() as u64 <= cache::SLOW_DETAILS_MS,
    };
    cache::store_table_details(state, url, schema, name, details.clone());
    Ok((details, false))
}

/// 응답에 코멘트·인덱스를 붙인다 (실제 스키마, 이름).
/// `defer` 면 캐시에 있는 것만 붙이고, 없으면 DB 에서 읽지 않고 `details_pending` 을 채운다
async fn attach_details(state: &AppState, kind: DatabaseKind, url: &str, schema: &str, name: &str, defer: bool, out: &mut DescribeResponse) {
    if defer {
        // 1초 안에 읽어 메모리에만 둔 것은 쓰지 않는다 (정의 보기는 다시 읽는다)
        match cache::cached_table_details(state, url, schema, name).filter(|d| !d.transient) {
            Some(d) => {
                out.details_cached_at = Some(d.loaded_at_ms);
                out.comment = d.comment;
                out.column_comments = Some(d.column_comments);
                out.indexes = Some(d.indexes);
            }
            None => out.details_pending = Some(DetailsRef { schema: schema.to_string(), name: name.to_string() }),
        }
        return;
    }
    match table_details(state, kind, url, schema, name).await {
        Ok((d, cached)) => {
            out.comment = d.comment;
            out.column_comments = Some(d.column_comments);
            out.indexes = Some(d.indexes);
            out.details_cached_at = cached.then_some(d.loaded_at_ms);
        }
        Err(e) => out.details_error = Some(e),
    }
}

fn eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 따옴표를 벗긴 이름. 따옴표가 없으면 Oracle 은 대문자로 저장되지만 캐시 비교는 대소문자를 무시하므로 그대로 둔다
pub(crate) fn unquote(s: &str) -> String {
    s.trim().trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']').to_string()
}

pub(crate) enum Found {
    Table(CachedTable),
    Routine(CachedRoutine),
    Sequence(SequenceMeta),
}

/// 캐시에서 찾는다. 스키마를 주면 그 스키마에서만, 아니면 기본 스키마 → 나머지 순서
pub(crate) fn find_in(schemas: &BTreeMap<String, SchemaEntry>, schema: Option<&str>, default_schema: Option<&str>, name: &str) -> Option<(String, Found)> {
    find_kinds(schemas, schema, default_schema, name, false)
}

/// find_in 과 같지만 routine_only 면 프로시저/함수만 본다
fn find_kinds(schemas: &BTreeMap<String, SchemaEntry>, schema: Option<&str>, default_schema: Option<&str>, name: &str, routine_only: bool) -> Option<(String, Found)> {
    let mut order: Vec<(&String, &SchemaEntry)> =
        schemas.iter().filter(|(k, e)| schema.is_none_or(|s| eq(k, s) || e.tables.first().is_some_and(|t| eq(&t.schema, s)))).collect();
    if let Some(d) = default_schema.filter(|_| schema.is_none()) {
        order.sort_by_key(|(k, _)| !eq(k, d));
    }
    for (key, e) in order.iter().filter(|_| !routine_only) {
        if let Some(t) = e.tables.iter().find(|t| eq(&t.name, name)) {
            let display = if t.schema.is_empty() { (*key).clone() } else { t.schema.clone() };
            return Some((display, Found::Table(t.clone())));
        }
    }
    for (key, e) in &order {
        if let Some(r) = e.routines.iter().flatten().find(|r| eq(&r.name, name)) {
            let display = if r.schema.is_empty() { (*key).clone() } else { r.schema.clone() };
            return Some((display, Found::Routine(r.clone())));
        }
    }
    for (key, e) in order.iter().filter(|_| !routine_only) {
        if let Some(s) = e.sequences.iter().flatten().find(|s| eq(&s.name, name)) {
            return Some(((*key).clone(), Found::Sequence(s.clone())));
        }
    }
    None
}

/// 시노님 (스키마를 주면 그 소유자의 것, 아니면 공용/기본 스키마 것 우선) → (OWNER.SYNONYM, 대상 스키마, 대상 이름)
pub(crate) fn find_synonym(schemas: &BTreeMap<String, SchemaEntry>, schema: Option<&str>, default_schema: Option<&str>, name: &str) -> Option<(String, String, String)> {
    let all = schemas.values().flat_map(|e| e.synonyms.iter().flatten()).filter(|s| eq(&s.name, name));
    // 스키마를 생략했으면 접속 사용자의 개인 시노님과 공용 시노님만 그 이름으로 보인다 (다른 사용자의 개인 시노님 제외)
    let visible = |owner: &str| match schema {
        Some(o) => eq(owner, o),
        None => eq(owner, "PUBLIC") || default_schema.is_none_or(|d| eq(owner, d)),
    };
    let mut list: Vec<_> = all.filter(|s| visible(&s.owner)).collect();
    list.sort_by_key(|s| (!default_schema.is_some_and(|d| eq(&s.owner, d)), !eq(&s.owner, "PUBLIC")));
    list.first().map(|s| (format!("{}.{}", s.owner, s.name), s.target_owner.clone(), s.target_name.clone()))
}

fn column_line(c: &CachedColumn) -> String {
    format!("  {} {}{}", c.name, c.type_name, if c.nullable { "" } else { " NOT NULL" })
}

/// 캐시된 컬럼으로 만든 테이블 정의 (제약은 PK 만)
pub fn table_text(schema: &str, t: &CachedTable) -> String {
    let mut lines: Vec<String> = t.columns.iter().map(column_line).collect();
    let pks: Vec<&str> = t.columns.iter().filter(|c| c.is_pk).map(|c| c.name.as_str()).collect();
    if !pks.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    let what = if t.is_view { "VIEW" } else { "TABLE" };
    if lines.is_empty() {
        return format!("-- {what} {schema}.{}: no columns cached", t.name);
    }
    // 뷰는 정의를 읽지 못했을 때만 여기 온다: 컬럼만 보여 준다
    let head = if t.is_view { format!("-- VIEW {schema}.{}: columns (definition not available)\n(", t.name) } else { format!("CREATE TABLE {schema}.{} (", t.name) };
    format!("{head}\n{}\n)", lines.join(",\n"))
}

/// 캐시된 속성으로 만든 시퀀스 정의
pub fn sequence_text(schema: &str, s: &SequenceMeta) -> String {
    let mut parts = vec![format!("CREATE SEQUENCE {schema}.{}", s.name), format!("  INCREMENT BY {}", s.increment_by)];
    if let Some(v) = &s.min_value {
        parts.push(format!("  MINVALUE {v}"));
    }
    if let Some(v) = &s.max_value {
        parts.push(format!("  MAXVALUE {v}"));
    }
    parts.push(if s.cycle { "  CYCLE".into() } else { "  NOCYCLE".into() });
    match s.cache_size.as_deref() {
        Some("0") => parts.push("  NOCACHE".into()),
        Some(n) => parts.push(format!("  CACHE {n}")),
        None => {}
    }
    let mut text = parts.join("\n");
    if let Some(v) = &s.last_value {
        text.push_str(&format!("\n-- last value: {v}"));
    }
    text
}

/// 파라미터만 아는 루틴의 머리 (정의를 읽지 못했을 때)
fn routine_signature(schema: &str, r: &CachedRoutine) -> String {
    let params = r.params.as_deref().unwrap_or(&[]);
    let args: Vec<String> = params.iter().filter(|p| p.mode != "RETURN").map(|p| format!("{} {} {}", p.name, p.mode, p.data_type)).collect();
    let ret = params.iter().find(|p| p.mode == "RETURN").map(|p| format!(" RETURN {}", p.data_type)).unwrap_or_default();
    format!("{} {schema}.{}({}){ret}", if r.is_function { "FUNCTION" } else { "PROCEDURE" }, r.name, args.join(", "))
}

pub(crate) fn default_schema(kind: DatabaseKind, url: &str) -> Option<String> {
    (kind == DatabaseKind::Oracle).then(|| db_drivers::oracle::parse_oracle_url(url).ok().map(|t| t.user.to_uppercase())).flatten()
}

/// 테이블/뷰의 코멘트·인덱스만 (캐시에 없으면 DB 에서 읽는다). 정의 보기가 정의를 먼저 보여 준 뒤 부른다
pub async fn table_details_api(State(state): State<AppState>, Json(req): Json<TableDetailsRequest>) -> Json<DescribeResponse> {
    let mut out = DescribeResponse::default();
    attach_details(&state, req.kind, &req.connection_url, &req.schema, &req.name, false, &mut out).await;
    Json(out)
}

pub async fn describe(State(state): State<AppState>, Json(req): Json<DescribeRequest>) -> Json<DescribeResponse> {
    let name = unquote(&req.name);
    let schema = req.schema.as_deref().map(unquote).filter(|s| !s.is_empty());
    let default = default_schema(req.kind, &req.connection_url);
    let url = req.connection_url.clone();

    // 1) 캐시: 오브젝트, 없으면 시노님을 따라 대상
    let (found, via) = cache::with_schemas(&state, req.kind, &url, |schemas| {
        if let Some(f) = find_kinds(schemas, schema.as_deref(), default.as_deref(), &name, req.routine) {
            return (Some(f), None);
        }
        if let Some((syn, owner, target)) = find_synonym(schemas, schema.as_deref(), default.as_deref(), &name) {
            return (find_kinds(schemas, Some(&owner), None, &target, req.routine), Some(syn));
        }
        (None, None)
    });

    let mut out = DescribeResponse { via_synonym: via, ..Default::default() };
    match found {
        Some((sch, Found::Table(t))) => {
            out.kind = Some(if t.is_view { "VIEW" } else { "TABLE" }.into());
            out.text = Some(if t.is_view {
                let work = async {
                    let mut p = state.factory.get_driver(req.kind)?.schema_provider(&url).await?;
                    p.get_view_source(&t.schema, &t.name).await
                };
                match tokio::time::timeout(LIVE_TIMEOUT, work).await {
                    Ok(Ok(src)) => src,
                    _ => table_text(&sch, &t),
                }
            } else {
                table_text(&sch, &t)
            });
            let real = if t.schema.is_empty() { sch.clone() } else { t.schema.clone() };
            attach_details(&state, req.kind, &url, &real, &t.name, req.defer_details, &mut out).await;
            out.schema = Some(sch);
            out.name = Some(t.name);
        }
        Some((sch, Found::Routine(r))) => {
            out.kind = Some(if r.is_function { "FUNCTION" } else { "PROCEDURE" }.into());
            if req.routine {
                // 이름만 알려 준다 (정의는 routine-source 로 연다)
                out.schema = Some(sch);
                out.name = Some(r.name);
                return Json(out);
            }
            let text = match r.source.clone() {
                Some(src) => src,
                None => {
                    let work = async {
                        let mut p = state.factory.get_driver(req.kind)?.schema_provider(&url).await?;
                        p.get_routine_source(&r.schema, &r.name, r.is_function).await
                    };
                    match tokio::time::timeout(LIVE_TIMEOUT, work).await {
                        Ok(Ok(src)) => src,
                        _ => routine_signature(&sch, &r),
                    }
                }
            };
            out.text = Some(text);
            out.schema = Some(sch);
            out.name = Some(r.name);
        }
        Some((sch, Found::Sequence(s))) => {
            out.kind = Some("SEQUENCE".into());
            out.text = Some(sequence_text(&sch, &s));
            out.schema = Some(sch);
            out.name = Some(s.name);
        }
        None if req.routine => {}
        None => {
            // 2) 캐시가 없거나 캐시에 없는 테이블: DB 에서 컬럼을 직접 읽어 본다
            let work = async {
                let mut p = state.factory.get_driver(req.kind)?.schema_provider(&url).await?;
                let sch = match (&schema, req.kind) {
                    (Some(s), DatabaseKind::Oracle) => s.to_uppercase(),
                    (Some(s), _) => s.clone(),
                    (None, DatabaseKind::Oracle) => default.clone().unwrap_or_default(),
                    (None, DatabaseKind::Sqlite) => "main".to_string(),
                    (None, _) => p.current_schema().await?.unwrap_or_default(),
                };
                let mut tname = if req.kind == DatabaseKind::Oracle && !req.name.trim().starts_with('"') { name.to_uppercase() } else { name.clone() };
                let mut sch = sch;
                let mut cols = p.get_columns(&sch, &tname).await?;
                // 자기 스키마에 없으면 시노님(개인 → 공용)이 가리키는 테이블
                if cols.is_empty() && schema.is_none() {
                    if let Some((owner, target)) = p.resolve_synonym(&tname).await? {
                        cols = p.get_columns(&owner, &target).await?;
                        (sch, tname) = (owner, target);
                    }
                }
                // 뷰면 정의를 읽는다 (테이블이면 오류 → 컬럼으로 만든 정의)
                let view = if cols.is_empty() { None } else { p.get_view_source(&sch, &tname).await.ok() };
                Ok::<_, db_core::DbError>((sch, tname, cols, view))
            };
            match tokio::time::timeout(LIVE_TIMEOUT, work).await {
                Ok(Ok((sch, tname, cols, view))) if !cols.is_empty() => {
                    let t = CachedTable { name: tname.clone(), schema: sch.clone(), is_view: view.is_some(), columns: cols.into_iter().map(CachedColumn::from).collect(), details: None };
                    out.kind = Some(if view.is_some() { "VIEW" } else { "TABLE" }.into());
                    out.text = Some(view.unwrap_or_else(|| table_text(&sch, &t)));
                    attach_details(&state, req.kind, &url, &sch, &tname, req.defer_details, &mut out).await;
                    out.schema = Some(sch);
                    out.name = Some(tname);
                }
                Ok(Err(e)) => out.error = Some(e.to_string()),
                Err(_) => out.error = Some(format!("timeout ({}s)", LIVE_TIMEOUT.as_secs())),
                _ => {}
            }
        }
    }
    Json(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, pk: bool, nullable: bool) -> CachedColumn {
        CachedColumn { name: name.into(), type_name: ty.into(), is_pk: pk, nullable }
    }

    fn schemas() -> BTreeMap<String, SchemaEntry> {
        let mut m = BTreeMap::new();
        m.insert(
            "HR".to_string(),
            SchemaEntry {
                tables: vec![CachedTable {
                    name: "EMP".into(),
                    schema: "HR".into(),
                    is_view: false,
                    columns: vec![col("ID", "NUMBER(10)", true, false), col("NAME", "VARCHAR2(50)", false, true)],
                    details: None,
                }],
                routines: Some(vec![CachedRoutine {
                    name: "GET_SAL".into(),
                    schema: "HR".into(),
                    is_function: true,
                    valid: true,
                    params: Some(vec![]),
                    last_ddl: None,
                    source: Some("CREATE OR REPLACE FUNCTION GET_SAL ...".into()),
                }]),
                synonyms: Some(vec![db_core::SynonymMeta { owner: "PUBLIC".into(), name: "STAFF".into(), target_owner: "HR".into(), target_name: "EMP".into() }]),
                packages: None,
                sequences: Some(vec![SequenceMeta {
                    schema: "HR".into(),
                    name: "SEQ_EMP".into(),
                    increment_by: "1".into(),
                    min_value: Some("1".into()),
                    max_value: None,
                    last_value: Some("21".into()),
                    cycle: false,
                    cache_size: Some("20".into()),
                }]),
                loaded_at_ms: 1,
                error: None,
            },
        );
        m
    }

    #[test]
    fn finds_tables_routines_sequences_and_synonyms() {
        let s = schemas();
        let Some((sch, Found::Table(t))) = find_in(&s, None, None, "emp") else { panic!("table") };
        assert_eq!(table_text(&sch, &t), "CREATE TABLE HR.EMP (\n  ID NUMBER(10) NOT NULL,\n  NAME VARCHAR2(50),\n  PRIMARY KEY (ID)\n)");
        assert!(matches!(find_in(&s, Some("hr"), None, "GET_SAL"), Some((_, Found::Routine(_)))));
        // 프로시저/함수만: 테이블·시퀀스는 건너뛴다
        assert!(matches!(find_kinds(&s, None, None, "get_sal", true), Some((_, Found::Routine(_)))));
        assert!(find_kinds(&s, None, None, "emp", true).is_none());
        assert!(find_kinds(&s, None, None, "seq_emp", true).is_none());
        let Some((sch, Found::Sequence(q))) = find_in(&s, None, None, "seq_emp") else { panic!("sequence") };
        assert_eq!(sequence_text(&sch, &q), "CREATE SEQUENCE HR.SEQ_EMP\n  INCREMENT BY 1\n  MINVALUE 1\n  NOCYCLE\n  CACHE 20\n-- last value: 21");
        assert!(find_in(&s, Some("SCOTT"), None, "EMP").is_none());
        assert_eq!(find_synonym(&s, None, None, "staff"), Some(("PUBLIC.STAFF".into(), "HR".into(), "EMP".into())));
        // 다른 사용자의 개인 시노님은 스키마 없이 보이지 않는다
        assert_eq!(find_synonym(&s, Some("SCOTT"), None, "staff"), None);
    }
}
