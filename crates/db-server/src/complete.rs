//! 문맥 인식 SQL 자동완성.
//!
//! 스키마 캐시(cache.rs)의 테이블/뷰/컬럼과 정적 키워드/함수 색인을 결합한다.
//!  - `alias.` / `table.` / `schema.` 뒤: 해당 테이블의 컬럼, 또는 스키마의 테이블
//!  - FROM / JOIN / UPDATE / INTO 뒤: 테이블/뷰/스키마
//!  - 그 외: 문장에서 참조한 테이블의 컬럼 → 테이블 → 키워드/함수

use axum::extract::{Json, State};
use db_core::{CompletionItem, CompletionKind, DatabaseKind};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

use crate::cache::{self, CachedTable, SchemaEntry};
use crate::AppState;

#[derive(Deserialize)]
pub struct CompleteRequest {
    pub kind: DatabaseKind,
    #[serde(default)]
    pub connection_url: Option<String>,
    /// 커서가 있는 문장 (전체 스크립트가 아니라 문장 하나)
    pub sql: String,
    /// 문장 안에서 커서 위치 (유니코드 문자 단위)
    pub offset: usize,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Suggestion {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: Option<String>,
    pub insert_text: Option<String>,
    /// 정렬 키 (작을수록 위)
    pub sort: String,
}

// ---------------------------------------------------------------- 문맥 분석

const NOT_ALIAS: &[&str] = &[
    "where", "on", "join", "left", "right", "inner", "outer", "full", "cross", "group", "order", "having", "union",
    "set", "values", "select", "using", "natural", "limit", "fetch", "connect", "start", "minus", "intersect", "and",
    "or", "when", "then", "else", "end", "offset", "for", "with", "returning",
];

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || c == '#'
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']').to_string()
}

#[derive(Debug, PartialEq, Eq)]
struct Cursor {
    /// 커서 앞의 입력 중인 단어
    prefix: String,
    /// `x.` 형태의 한정자 (마지막 식별자)
    qualifier: Option<String>,
    /// `schema.table.` 형태의 상위 한정자
    outer_qualifier: Option<String>,
    /// 입력 단어 시작 위치 이전 텍스트 (문자 벡터)
    before_prefix: String,
}

fn analyze_cursor(sql: &str, offset: usize) -> Cursor {
    let chars: Vec<char> = sql.chars().collect();
    let offset = offset.min(chars.len());

    let mut p = offset;
    while p > 0 && is_ident_char(chars[p - 1]) {
        p -= 1;
    }
    let prefix: String = chars[p..offset].iter().collect();

    let read_ident_back = |end: usize| -> (String, usize) {
        // end 직전까지의 식별자(따옴표 포함) 읽기
        let mut e = end;
        let quoted = e > 0 && matches!(chars[e - 1], '"' | '`' | ']');
        if quoted {
            let close = chars[e - 1];
            let open = if close == ']' { '[' } else { close };
            let mut s = e - 1;
            while s > 0 && chars[s - 1] != open {
                s -= 1;
            }
            let start = s.saturating_sub(1);
            let text: String = chars[start..e].iter().collect();
            return (unquote(&text), start);
        }
        while e > 0 && is_ident_char(chars[e - 1]) {
            e -= 1;
        }
        (chars[e..end].iter().collect(), e)
    };

    let (mut qualifier, mut outer) = (None, None);
    if p > 0 && chars[p - 1] == '.' {
        let (q, qs) = read_ident_back(p - 1);
        if !q.is_empty() {
            qualifier = Some(q);
            if qs > 0 && chars[qs - 1] == '.' {
                let (o, _) = read_ident_back(qs - 1);
                if !o.is_empty() {
                    outer = Some(o);
                }
            }
        }
    }

    Cursor { prefix, qualifier, outer_qualifier: outer, before_prefix: chars[..p].iter().collect() }
}

fn is_table_context(before: &str) -> bool {
    let re = Regex::new(r"(?i)\b(select|from|join|update|into|where|on|group\s+by|order\s+by|having|set|values|and|or|table|truncate)\b")
        .expect("valid regex");
    let Some(m) = re.find_iter(before).last() else { return false };
    let kw = m.as_str().to_lowercase();
    if !matches!(kw.as_str(), "from" | "join" | "update" | "into" | "table" | "truncate") {
        return false;
    }
    // `FROM users u ` 처럼 테이블명이 이미 입력된 뒤라면 별칭/키워드 자리 (테이블 문맥 아님).
    // 쉼표로 이어지는 목록(FROM a, b)은 새 테이블 자리.
    let tail = before[m.end()..].trim();
    tail.is_empty() || tail.ends_with(',')
}

#[derive(Debug, PartialEq, Eq)]
struct TableRef {
    schema: Option<String>,
    table: String,
    alias: Option<String>,
}

fn split_ref(raw: &str) -> (Option<String>, String) {
    let parts: Vec<String> = raw.split('.').map(unquote).filter(|s| !s.is_empty()).collect();
    match parts.len() {
        0 => (None, String::new()),
        1 => (None, parts[0].clone()),
        n => (Some(parts[n - 2].clone()), parts[n - 1].clone()),
    }
}

/// 문장에서 참조한 테이블과 별칭 (FROM 목록, JOIN, UPDATE, INSERT INTO)
fn extract_refs(sql: &str) -> Vec<TableRef> {
    let mut refs = Vec::new();
    let alias_ok = |a: &str| !a.is_empty() && !NOT_ALIAS.contains(&a.to_lowercase().as_str());

    // FROM a x, b y ...
    let from_re = Regex::new(r"(?is)\bfrom\b(.*?)(?:\bwhere\b|\bgroup\b|\border\b|\bhaving\b|\bunion\b|\bconnect\b|\bfetch\b|\blimit\b|\bjoin\b|\bleft\b|\bright\b|\binner\b|\bfull\b|\bcross\b|;|\)|$)")
        .expect("valid regex");
    let item_re = Regex::new(r#"^\s*([A-Za-z0-9_$#."`\[\]]+)(?:\s+(?:as\s+)?([A-Za-z_][A-Za-z0-9_$#]*))?\s*$"#).expect("valid regex");
    for cap in from_re.captures_iter(sql) {
        for part in cap[1].split(',') {
            if let Some(m) = item_re.captures(part) {
                let (schema, table) = split_ref(&m[1]);
                if table.is_empty() {
                    continue;
                }
                let alias = m.get(2).map(|a| a.as_str().to_string()).filter(|a| alias_ok(a));
                refs.push(TableRef { schema, table, alias });
            }
        }
    }

    // JOIN / UPDATE / INTO
    let join_re = Regex::new(r#"(?i)\b(?:join|update|into)\s+([A-Za-z0-9_$#."`\[\]]+)(?:\s+(?:as\s+)?([A-Za-z_][A-Za-z0-9_$#]*))?"#)
        .expect("valid regex");
    for cap in join_re.captures_iter(sql) {
        let (schema, table) = split_ref(&cap[1]);
        if table.is_empty() {
            continue;
        }
        let alias = cap.get(2).map(|a| a.as_str().to_string()).filter(|a| alias_ok(a));
        refs.push(TableRef { schema, table, alias });
    }
    refs
}

// ---------------------------------------------------------------- 후보 생성

fn eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 식별자 삽입 형태 (필요하면 따옴표)
fn ident_for(kind: DatabaseKind, name: &str) -> String {
    let plain = match kind {
        DatabaseKind::Oracle => {
            let mut ch = name.chars();
            ch.next().map(|c| c.is_ascii_uppercase()).unwrap_or(false)
                && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '$' | '#'))
        }
        _ => name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true),
    };
    if plain {
        return name.to_string();
    }
    match kind {
        DatabaseKind::Mysql => format!("`{name}`"),
        DatabaseKind::Mssql => format!("[{name}]"),
        _ => format!("\"{name}\""),
    }
}

fn matches_prefix(label: &str, prefix: &str) -> Option<u8> {
    if prefix.is_empty() {
        return Some(0);
    }
    let (l, p) = (label.to_lowercase(), prefix.to_lowercase());
    if l.starts_with(&p) {
        Some(0)
    } else if p.len() >= 2 && l.contains(&p) {
        Some(1)
    } else {
        None
    }
}

fn type_detail(t: &CachedTable, col_type: &str, nullable: bool) -> String {
    format!("{col_type}{} · {}", if nullable { "" } else { " NOT NULL" }, t.name)
}

pub struct Context<'a> {
    pub kind: DatabaseKind,
    pub schemas: &'a BTreeMap<String, SchemaEntry>,
    /// 접속 사용자 스키마 등 "기본" 스키마 (이 스키마의 테이블은 스키마 접두사 없이 삽입)
    pub default_schema: Option<String>,
    pub keywords: Vec<CompletionItem>,
}

impl<'a> Context<'a> {
    fn find_tables(&self, schema: Option<&str>, name: &str) -> Vec<(&'a str, &'a CachedTable)> {
        self.schemas
            .iter()
            .filter(|(s, _)| schema.map(|q| eq(s, q)).unwrap_or(true))
            .flat_map(|(s, e)| e.tables.iter().map(move |t| (s.as_str(), t)))
            .filter(|(_, t)| eq(&t.name, name))
            .collect()
    }

    fn table_item(&self, schema: &str, t: &CachedTable, rank: u8) -> Suggestion {
        let is_default = self.default_schema.as_deref().map(|d| eq(d, schema)).unwrap_or(self.schemas.len() <= 1);
        let name = ident_for(self.kind, &t.name);
        Suggestion {
            label: t.name.clone(),
            kind: if t.is_view { CompletionKind::View } else { CompletionKind::Table },
            detail: Some(format!("{} · {}", if t.is_view { "VIEW" } else { "TABLE" }, schema)),
            insert_text: Some(if is_default { name } else { format!("{}.{}", ident_for(self.kind, schema), name) }),
            sort: format!("{rank}{}", t.name.to_lowercase()),
        }
    }
}

pub fn build(ctx: &Context, sql: &str, offset: usize, limit: usize) -> Vec<Suggestion> {
    let cur = analyze_cursor(sql, offset);
    let refs = extract_refs(sql);
    let mut out: Vec<Suggestion> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |s: Suggestion, out: &mut Vec<Suggestion>| {
        if seen.insert(format!("{:?}:{}:{}", s.kind, s.label, s.insert_text.clone().unwrap_or_default())) {
            out.push(s);
        }
    };

    let columns_of = |matched: Vec<(&str, &CachedTable)>, rank: u8, with_table: bool, out: &mut Vec<Suggestion>, push: &mut dyn FnMut(Suggestion, &mut Vec<Suggestion>)| {
        for (_, t) in matched {
            for c in &t.columns {
                if let Some(m) = matches_prefix(&c.name, &cur.prefix) {
                    push(
                        Suggestion {
                            label: c.name.clone(),
                            kind: CompletionKind::Column,
                            detail: Some(if with_table { type_detail(t, &c.type_name, c.nullable) } else { c.type_name.clone() }),
                            insert_text: Some(ident_for(ctx.kind, &c.name)),
                            sort: format!("{}{}{}", rank, m, c.name.to_lowercase()),
                        },
                        out,
                    );
                }
            }
        }
    };

    if let Some(q) = &cur.qualifier {
        // 1) 별칭 또는 참조된 테이블명
        let mut matched: Vec<(&str, &CachedTable)> = Vec::new();
        for r in refs.iter().filter(|r| r.alias.as_deref().map(|a| eq(a, q)).unwrap_or(false) || (r.alias.is_none() && eq(&r.table, q))) {
            matched.extend(ctx.find_tables(r.schema.as_deref(), &r.table));
        }
        // 2) 상위 한정자가 있으면 schema.table.
        if matched.is_empty() {
            if let Some(o) = &cur.outer_qualifier {
                matched = ctx.find_tables(Some(o), q);
            }
        }
        if !matched.is_empty() {
            columns_of(matched, 0, false, &mut out, &mut push);
        } else if let Some((schema, entry)) = ctx.schemas.iter().find(|(s, _)| eq(s, q)) {
            // 3) 스키마 이름 → 그 스키마의 테이블/뷰
            for t in &entry.tables {
                if let Some(m) = matches_prefix(&t.name, &cur.prefix) {
                    let mut s = ctx.table_item(schema, t, 0);
                    s.insert_text = Some(ident_for(ctx.kind, &t.name)); // 이미 스키마를 입력함
                    s.sort = format!("0{m}{}", t.name.to_lowercase());
                    push(s, &mut out);
                }
            }
        } else {
            // 4) 참조되지 않은 테이블명을 직접 한정자로 쓴 경우
            columns_of(ctx.find_tables(None, q), 0, false, &mut out, &mut push);
        }
    } else if is_table_context(&cur.before_prefix) {
        for (schema, entry) in ctx.schemas.iter() {
            for t in &entry.tables {
                if let Some(m) = matches_prefix(&t.name, &cur.prefix) {
                    let mut s = ctx.table_item(schema, t, 0);
                    s.sort = format!("0{m}{}", t.name.to_lowercase());
                    push(s, &mut out);
                }
            }
        }
        // 스키마 이름 (선택하면 `SCHEMA.` 를 넣고 이어서 테이블 제안)
        if ctx.schemas.len() > 1 || ctx.default_schema.is_none() {
            for schema in ctx.schemas.keys() {
                if let Some(m) = matches_prefix(schema, &cur.prefix) {
                    push(
                        Suggestion {
                            label: schema.clone(),
                            kind: CompletionKind::Schema,
                            detail: Some("SCHEMA".to_string()),
                            insert_text: Some(format!("{}.", ident_for(ctx.kind, schema))),
                            sort: format!("1{m}{}", schema.to_lowercase()),
                        },
                        &mut out,
                    );
                }
            }
        }
    } else {
        // 컬럼 문맥: 참조된 테이블의 컬럼 → 테이블 → 키워드
        let mut matched: Vec<(&str, &CachedTable)> = Vec::new();
        for r in &refs {
            matched.extend(ctx.find_tables(r.schema.as_deref(), &r.table));
        }
        columns_of(matched, 0, true, &mut out, &mut push);

        // 별칭 (예: `e` → `e.`)
        for r in &refs {
            if let Some(a) = &r.alias {
                if let Some(m) = matches_prefix(a, &cur.prefix) {
                    push(
                        Suggestion {
                            label: a.clone(),
                            kind: CompletionKind::Schema,
                            detail: Some(format!("alias · {}", r.table)),
                            insert_text: Some(format!("{a}.")),
                            sort: format!("1{m}{}", a.to_lowercase()),
                        },
                        &mut out,
                    );
                }
            }
        }
        if cur.prefix.len() >= 1 {
            for (schema, entry) in ctx.schemas.iter() {
                for t in &entry.tables {
                    if let Some(m) = matches_prefix(&t.name, &cur.prefix) {
                        let mut s = ctx.table_item(schema, t, 2);
                        s.sort = format!("2{m}{}", t.name.to_lowercase());
                        push(s, &mut out);
                    }
                }
            }
        }
    }

    // 키워드/함수 (한정자 뒤에서는 제외)
    if cur.qualifier.is_none() {
        for k in &ctx.keywords {
            if let Some(m) = matches_prefix(&k.label, &cur.prefix) {
                push(
                    Suggestion {
                        label: k.label.clone(),
                        kind: k.kind,
                        detail: k.detail.clone(),
                        insert_text: k.insert_text.clone(),
                        sort: format!("3{m}{}", k.label.to_lowercase()),
                    },
                    &mut out,
                );
            }
        }
    }

    out.sort_by(|a, b| a.sort.cmp(&b.sort));
    out.truncate(limit);
    out
}

// ---------------------------------------------------------------- API

pub async fn complete(State(state): State<AppState>, Json(req): Json<CompleteRequest>) -> Json<Vec<Suggestion>> {
    let limit = req.limit.unwrap_or(300).clamp(1, 2000);

    // 정적 키워드/함수 (접두사 필터는 build 에서)
    let keywords = state.autocomplete.lock().unwrap().search("", 1000);

    let Some(url) = req.connection_url.as_deref() else {
        let empty = BTreeMap::new();
        let ctx = Context { kind: req.kind, schemas: &empty, default_schema: None, keywords };
        return Json(build(&ctx, &req.sql, req.offset, limit));
    };

    // 캐시가 비어 있으면 백그라운드 적재를 시작하고, 이번에는 키워드만 돌려준다
    let default_schema = if req.kind == DatabaseKind::Oracle {
        db_drivers::oracle::parse_oracle_url(url).ok().map(|t| t.user.to_uppercase())
    } else {
        None
    };
    let suggestions = cache::with_schemas(&state, req.kind, url, |schemas| {
        let ctx = Context { kind: req.kind, schemas, default_schema: default_schema.clone(), keywords };
        build(&ctx, &req.sql, req.offset, limit)
    });
    Json(suggestions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CachedColumn;

    fn col(name: &str, ty: &str, pk: bool) -> CachedColumn {
        CachedColumn { name: name.into(), type_name: ty.into(), is_pk: pk, nullable: !pk }
    }

    fn schemas() -> BTreeMap<String, SchemaEntry> {
        let mut m = BTreeMap::new();
        m.insert(
            "TEST".to_string(),
            SchemaEntry {
                tables: vec![
                    CachedTable {
                        name: "SAMPLE_EMP".into(),
                        schema: "TEST".into(),
                        is_view: false,
                        columns: vec![col("EMP_ID", "NUMBER(10)", true), col("EMP_NAME", "VARCHAR2(50)", false), col("DEPT_ID", "NUMBER(10)", false)],
                    },
                    CachedTable {
                        name: "SAMPLE_DEPT".into(),
                        schema: "TEST".into(),
                        is_view: false,
                        columns: vec![col("DEPT_ID", "NUMBER(10)", true), col("DEPT_NAME", "VARCHAR2(50)", false)],
                    },
                ],
                loaded_at_ms: 1,
                error: None,
            },
        );
        m.insert(
            "HR".to_string(),
            SchemaEntry {
                tables: vec![CachedTable { name: "EMPLOYEES".into(), schema: "HR".into(), is_view: false, columns: vec![col("EMPLOYEE_ID", "NUMBER", true)] }],
                loaded_at_ms: 1,
                error: None,
            },
        );
        m
    }

    fn kw() -> Vec<CompletionItem> {
        ["SELECT", "FROM", "WHERE"]
            .iter()
            .map(|k| CompletionItem { label: k.to_string(), kind: CompletionKind::Keyword, detail: None, insert_text: None })
            .collect()
    }

    fn run(sql_with_cursor: &str) -> Vec<Suggestion> {
        let offset = sql_with_cursor.find('|').expect("cursor marker");
        let sql = sql_with_cursor.replacen('|', "", 1);
        let schemas = schemas();
        let ctx = Context { kind: DatabaseKind::Oracle, schemas: &schemas, default_schema: Some("TEST".into()), keywords: kw() };
        build(&ctx, &sql, sql[..offset].chars().count(), 100)
    }

    fn labels(s: &[Suggestion]) -> Vec<&str> {
        s.iter().map(|x| x.label.as_str()).collect()
    }

    #[test]
    fn tables_after_from() {
        let r = run("SELECT * FROM sam|");
        assert_eq!(labels(&r), vec!["SAMPLE_DEPT", "SAMPLE_EMP"]);
        assert_eq!(r[0].insert_text.as_deref(), Some("SAMPLE_DEPT")); // 기본 스키마는 접두사 없음
    }

    #[test]
    fn other_schema_tables_get_prefix_and_schemas_listed() {
        let r = run("SELECT * FROM |");
        let emp = r.iter().find(|s| s.label == "EMPLOYEES").unwrap();
        assert_eq!(emp.insert_text.as_deref(), Some("HR.EMPLOYEES"));
        assert!(r.iter().any(|s| s.label == "HR" && s.kind == CompletionKind::Schema && s.insert_text.as_deref() == Some("HR.")));
    }

    #[test]
    fn columns_by_alias() {
        let r = run("SELECT e.| FROM sample_emp e");
        assert_eq!(labels(&r), vec!["DEPT_ID", "EMP_ID", "EMP_NAME"]);
        let r = run("SELECT e.emp_n| FROM sample_emp e");
        assert_eq!(labels(&r), vec!["EMP_NAME"]);
    }

    #[test]
    fn columns_by_table_name_and_join_alias() {
        let r = run("SELECT sample_dept.| FROM sample_dept");
        assert_eq!(labels(&r), vec!["DEPT_ID", "DEPT_NAME"]);
        let r = run("SELECT d.| FROM sample_emp e JOIN sample_dept d ON e.dept_id = d.dept_id");
        assert_eq!(labels(&r), vec!["DEPT_ID", "DEPT_NAME"]);
    }

    #[test]
    fn schema_qualifier_lists_tables() {
        let r = run("SELECT * FROM hr.|");
        assert_eq!(labels(&r), vec!["EMPLOYEES"]);
        assert_eq!(r[0].insert_text.as_deref(), Some("EMPLOYEES"));
    }

    #[test]
    fn schema_table_qualifier_lists_columns() {
        let r = run("SELECT hr.employees.| FROM hr.employees");
        assert_eq!(labels(&r), vec!["EMPLOYEE_ID"]);
    }

    #[test]
    fn columns_first_in_select_and_where() {
        let r = run("SELECT emp_| FROM sample_emp");
        assert_eq!(r[0].label, "EMP_ID");
        assert_eq!(r[1].label, "EMP_NAME");
        let r = run("SELECT * FROM sample_emp e WHERE dept|");
        assert_eq!(r[0].label, "DEPT_ID");
    }

    #[test]
    fn comma_separated_from_list() {
        let r = run("SELECT x.| FROM sample_emp e, sample_dept x");
        assert_eq!(labels(&r), vec!["DEPT_ID", "DEPT_NAME"]);
    }

    #[test]
    fn keywords_still_offered() {
        let r = run("sel|");
        assert!(labels(&r).contains(&"SELECT"));
    }

    #[test]
    fn no_refs_in_select_list_still_suggests_tables_by_prefix() {
        let r = run("SELECT sample_e|");
        assert!(r.iter().any(|s| s.label == "SAMPLE_EMP" && s.kind == CompletionKind::Table));
    }
}
