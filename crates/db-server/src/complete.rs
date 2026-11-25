//! 문맥 인식 SQL 자동완성.
//!
//! 스키마 캐시(cache.rs)의 테이블/뷰/컬럼/프로시저/함수/시노님/시퀀스와 정적 키워드/함수 색인을 결합한다.
//!  - `alias.` / `table.` / `schema.` 뒤: 해당 테이블의 컬럼, 또는 스키마의 테이블/프로시저/함수
//!  - FROM / JOIN / UPDATE / INTO 뒤: 테이블/뷰/시노님/스키마
//!  - 그 외: 문장에서 참조한 테이블의 컬럼 → 테이블/프로시저/함수/시퀀스 → 키워드/함수
//!  - Oracle `시퀀스.` 뒤: NEXTVAL / CURRVAL
//!  - 자동 완성에서 고른 항목은 가중치(고른 횟수, 오래될수록 감소)가 쌓여 같은 순위 묶음 안에서 위로 올라간다
//!  - 다른 스키마의 오브젝트는 `SCHEMA.NAME` 으로 넣되, 같은 이름으로 그 오브젝트를 가리키는
//!    공용(또는 접속 사용자의) 시노님이 있으면 스키마를 생략한다.

use axum::extract::{Json, State};
use db_core::{CompletionItem, CompletionKind, DatabaseKind};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::cache::{self, CachedRoutine, CachedTable, SchemaEntry};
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
    // 밑줄을 빼고 비교한 앞부분 일치: `TBABC`, `TBA` 로 `TB_ABC_DEF` 를 찾는다
    let squash = |s: &str| s.replace('_', "");
    if l.starts_with(&p) {
        Some(0)
    } else if squash(&l).starts_with(&squash(&p)) && !squash(&p).is_empty() {
        Some(1)
    } else if p.len() >= 2 && l.contains(&p) {
        Some(2)
    } else {
        None
    }
}

fn type_detail(t: &CachedTable, col_type: &str, nullable: bool) -> String {
    format!("{col_type}{} · {}", if nullable { "" } else { " NOT NULL" }, t.name)
}

/// 스니펫(`${1:x}`)에 넣을 글자 이스케이프
fn snippet_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('$', "\\$").replace('}', "\\}")
}

pub struct Context<'a> {
    pub kind: DatabaseKind,
    pub schemas: &'a BTreeMap<String, SchemaEntry>,
    /// 접속 사용자 스키마 등 "기본" 스키마 (이 스키마의 테이블은 스키마 접두사 없이 삽입)
    pub default_schema: Option<String>,
    pub keywords: Vec<CompletionItem>,
    /// 같은 이름의 시노님으로 스키마 없이 부를 수 있는 오브젝트 (대문자 `OWNER`, `NAME`)
    unqualified: HashSet<(String, String)>,
    /// 자동 완성 선택 가중치 ([`cache::usage_key`] → 가중치)
    weights: HashMap<String, f64>,
}

impl<'a> Context<'a> {
    pub fn new(
        kind: DatabaseKind,
        schemas: &'a BTreeMap<String, SchemaEntry>,
        default_schema: Option<String>,
        keywords: Vec<CompletionItem>,
    ) -> Self {
        let mut ctx = Context { kind, schemas, default_schema, keywords, unqualified: HashSet::new(), weights: HashMap::new() };
        ctx.unqualified = ctx
            .visible_synonyms()
            .filter(|s| eq(&s.name, &s.target_name))
            .map(|s| (s.target_owner.to_uppercase(), s.target_name.to_uppercase()))
            .collect();
        ctx
    }

    pub fn with_weights(mut self, weights: HashMap<String, f64>) -> Self {
        self.weights = weights;
        self
    }

    /// 스키마 없이 이름만으로 쓸 수 있는 시노님 (공용 또는 접속 사용자 소유)
    fn visible_synonyms(&self) -> impl Iterator<Item = &'a db_core::SynonymMeta> + '_ {
        self.schemas
            .values()
            .flat_map(|e| e.synonyms.iter().flatten())
            .filter(|s| eq(&s.owner, "PUBLIC") || self.default_schema.as_deref().is_some_and(|d| eq(d, &s.owner)))
    }

    fn is_default(&self, schema: &str) -> bool {
        self.default_schema.as_deref().map(|d| eq(d, schema)).unwrap_or(self.schemas.len() <= 1)
    }

    /// 오브젝트 삽입 문자열: 기본 스키마이거나 같은 이름의 시노님이 있으면 이름만, 아니면 `SCHEMA.NAME`
    fn qualified(&self, schema: &str, name: &str) -> String {
        let ident = ident_for(self.kind, name);
        if self.is_default(schema) || self.unqualified.contains(&(schema.to_uppercase(), name.to_uppercase())) {
            ident
        } else {
            format!("{}.{}", ident_for(self.kind, schema), ident)
        }
    }

    fn find_tables(&self, schema: Option<&str>, name: &str) -> Vec<(&'a str, &'a CachedTable)> {
        let direct: Vec<(&'a str, &'a CachedTable)> = self
            .schemas
            .iter()
            .filter(|(s, _)| schema.map(|q| eq(s, q)).unwrap_or(true))
            .flat_map(|(s, e)| e.tables.iter().map(move |t| (s.as_str(), t)))
            .filter(|(_, t)| eq(&t.name, name))
            .collect();
        if !direct.is_empty() {
            return direct;
        }
        // 시노님이면 가리키는 테이블/뷰 (`FROM EMP` → HR.EMPLOYEES)
        let target = match schema {
            Some(owner) => self
                .schemas
                .values()
                .flat_map(|e| e.synonyms.iter().flatten())
                .find(|s| eq(&s.owner, owner) && eq(&s.name, name)),
            None => self.visible_synonyms().find(|s| eq(&s.name, name)),
        };
        match target {
            Some(s) if !(eq(&s.target_owner, schema.unwrap_or("")) && eq(&s.target_name, name)) => self
                .schemas
                .iter()
                .filter(|(k, _)| eq(k, &s.target_owner))
                .flat_map(|(k, e)| e.tables.iter().map(move |t| (k.as_str(), t)))
                .filter(|(_, t)| eq(&t.name, &s.target_name))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn table_item(&self, schema: &str, t: &CachedTable, rank: u8) -> Suggestion {
        Suggestion {
            label: t.name.clone(),
            kind: if t.is_view { CompletionKind::View } else { CompletionKind::Table },
            detail: Some(format!("{} · {}", if t.is_view { "VIEW" } else { "TABLE" }, schema)),
            insert_text: Some(self.qualified(schema, &t.name)),
            sort: format!("{rank}{}", t.name.to_lowercase()),
        }
    }

    /// 프로시저/함수: 기본값 없는 파라미터를 스니펫 자리로 넣는다 (`GET_SAL(${1:P_EMP_ID})`)
    fn routine_item(&self, schema: &str, r: &CachedRoutine, rank: u8, qualify: bool) -> Suggestion {
        let params = r.params.as_deref().unwrap_or(&[]);
        let args: Vec<&db_core::RoutineParam> = params.iter().filter(|p| p.mode != "RETURN").collect();
        let required: Vec<String> = args
            .iter()
            .filter(|p| !p.has_default)
            .enumerate()
            .map(|(i, p)| format!("${{{}:{}}}", i + 1, snippet_escape(&p.name)))
            .collect();
        let name = if qualify { self.qualified(schema, &r.name) } else { ident_for(self.kind, &r.name) };
        let signature = args.iter().map(|p| format!("{} {}", p.name, p.data_type)).collect::<Vec<_>>().join(", ");
        let ret = params.iter().find(|p| p.mode == "RETURN").map(|p| format!(" RETURN {}", p.data_type)).unwrap_or_default();
        Suggestion {
            label: r.name.clone(),
            kind: if r.is_function { CompletionKind::Function } else { CompletionKind::Procedure },
            detail: Some(format!(
                "{} · {schema}({signature}){ret}{}",
                if r.is_function { "FUNCTION" } else { "PROCEDURE" },
                if r.valid { "" } else { " · INVALID" }
            )),
            // MSSQL 프로시저는 괄호 없이 인자를 나열한다 (`EXEC dbo.p @a, @b`)
            insert_text: Some(if self.kind == DatabaseKind::Mssql && !r.is_function {
                if required.is_empty() { snippet_escape(&name) } else { format!("{} {}", snippet_escape(&name), required.join(", ")) }
            } else {
                format!("{}({})", snippet_escape(&name), required.join(", "))
            }),
            sort: format!("{rank}{}", r.name.to_lowercase()),
        }
    }

    fn sequence_item(&self, schema: &str, s: &db_core::SequenceMeta, rank: u8, qualify: bool) -> Suggestion {
        Suggestion {
            label: s.name.clone(),
            kind: CompletionKind::Sequence,
            detail: Some(format!("SEQUENCE · {schema} · INCREMENT BY {}", s.increment_by)),
            insert_text: Some(if qualify { self.qualified(schema, &s.name) } else { ident_for(self.kind, &s.name) }),
            sort: format!("{rank}{}", s.name.to_lowercase()),
        }
    }

    /// 이름(스키마를 주면 그 스키마에서)이 같은 시퀀스
    fn find_sequence(&self, schema: Option<&str>, name: &str) -> Option<&'a db_core::SequenceMeta> {
        self.schemas
            .iter()
            .filter(|(k, _)| schema.is_none_or(|s| eq(k, s)))
            .flat_map(|(_, e)| e.sequences.iter().flatten())
            .find(|s| eq(&s.name, name))
    }

    /// 테이블 자리에 넣을 시노님 (스키마 없이 쓸 수 있는 것은 이름만, 다른 스키마 소유는 `OWNER.NAME`)
    fn synonym_items(&self, prefix: &str, rank: u8) -> Vec<Suggestion> {
        let mut out = Vec::new();
        for (schema, entry) in self.schemas.iter() {
            for s in entry.synonyms.iter().flatten() {
                let Some(m) = matches_prefix(&s.name, prefix) else { continue };
                let visible = eq(&s.owner, "PUBLIC") || self.default_schema.as_deref().is_some_and(|d| eq(d, &s.owner));
                // 다른 사용자의 개인 시노님은 그 사용자가 캐시 대상일 때만 (owner = 그 스키마)
                if !visible && !eq(&s.owner, schema) {
                    continue;
                }
                let target = self
                    .schemas
                    .iter()
                    .find(|(k, _)| eq(k, &s.target_owner))
                    .and_then(|(_, e)| e.tables.iter().find(|t| eq(&t.name, &s.target_name)));
                out.push(Suggestion {
                    label: s.name.clone(),
                    kind: if target.is_some_and(|t| t.is_view) { CompletionKind::View } else { CompletionKind::Table },
                    detail: Some(format!("SYNONYM · {}.{}", s.target_owner, s.target_name)),
                    insert_text: Some(if visible { ident_for(self.kind, &s.name) } else { self.qualified(&s.owner, &s.name) }),
                    sort: format!("{rank}{m}{}", s.name.to_lowercase()),
                });
            }
        }
        out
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
            for r in entry.routines.iter().flatten() {
                if let Some(m) = matches_prefix(&r.name, &cur.prefix) {
                    let mut s = ctx.routine_item(schema, r, 1, false);
                    s.sort = format!("1{m}{}", r.name.to_lowercase());
                    push(s, &mut out);
                }
            }
            // 시퀀스는 테이블 자리(`FROM HR.`)가 아닐 때만
            let before_qualifier = cur.before_prefix.trim_end_matches('.').trim_end_matches(is_ident_char);
            for q in entry.sequences.iter().flatten().filter(|_| !is_table_context(before_qualifier)) {
                if let Some(m) = matches_prefix(&q.name, &cur.prefix) {
                    let mut s = ctx.sequence_item(schema, q, 1, false);
                    s.sort = format!("1{m}{}", q.name.to_lowercase());
                    push(s, &mut out);
                }
            }
        } else if ctx.kind == DatabaseKind::Oracle && ctx.find_sequence(cur.outer_qualifier.as_deref(), q).is_some() {
            // 5) Oracle 시퀀스 의사 컬럼 (`SEQ.NEXTVAL`)
            for (rank, word) in ["NEXTVAL", "CURRVAL"].into_iter().enumerate() {
                if let Some(m) = matches_prefix(word, &cur.prefix) {
                    push(
                        Suggestion {
                            label: word.to_string(),
                            kind: CompletionKind::Keyword,
                            detail: Some(format!("SEQUENCE · {q}")),
                            insert_text: Some(word.to_string()),
                            sort: format!("0{m}{rank}"),
                        },
                        &mut out,
                    );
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
        for s in ctx.synonym_items(&cur.prefix, 0) {
            push(s, &mut out);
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
        if !cur.prefix.is_empty() {
            for (schema, entry) in ctx.schemas.iter() {
                for t in &entry.tables {
                    if let Some(m) = matches_prefix(&t.name, &cur.prefix) {
                        let mut s = ctx.table_item(schema, t, 2);
                        s.sort = format!("2{m}{}", t.name.to_lowercase());
                        push(s, &mut out);
                    }
                }
                for r in entry.routines.iter().flatten() {
                    if let Some(m) = matches_prefix(&r.name, &cur.prefix) {
                        let mut s = ctx.routine_item(schema, r, 2, true);
                        s.sort = format!("2{m}{}", r.name.to_lowercase());
                        push(s, &mut out);
                    }
                }
                for q in entry.sequences.iter().flatten() {
                    if let Some(m) = matches_prefix(&q.name, &cur.prefix) {
                        let mut s = ctx.sequence_item(schema, q, 2, true);
                        s.sort = format!("2{m}{}", q.name.to_lowercase());
                        push(s, &mut out);
                    }
                }
            }
            for s in ctx.synonym_items(&cur.prefix, 2) {
                push(s, &mut out);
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

    apply_weights(&mut out, &ctx.weights);
    out.sort_by(|a, b| a.sort.cmp(&b.sort));
    out.truncate(limit);
    out
}

fn kind_name(kind: CompletionKind) -> String {
    serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// 가중치가 있는 항목을 같은 순위 묶음(정렬 키 앞의 순위·일치 정도 숫자) 안에서 앞으로 보낸다.
/// 문맥 순위(컬럼 → 테이블 → 키워드)는 바꾸지 않는다
fn apply_weights(items: &mut [Suggestion], weights: &HashMap<String, f64>) {
    if weights.is_empty() {
        return;
    }
    for s in items.iter_mut() {
        let w = weights.get(&cache::usage_key(&kind_name(s.kind), &s.label)).copied().unwrap_or(0.0);
        // 정렬 키 맨 앞의 숫자(순위, 일치 정도)는 그대로 두고 그 뒤에 가중치 순서를 끼운다 (클수록 앞)
        let head = s.sort.chars().take_while(|c| c.is_ascii_digit()).take(2).count();
        let (prefix, rest) = s.sort.split_at(head);
        let inv = 99_999_999u64.saturating_sub((w * 1000.0).round().clamp(0.0, 99_999_999.0) as u64);
        s.sort = format!("{prefix}{inv:08}{rest}");
    }
}

#[derive(Deserialize)]
pub struct AcceptRequest {
    pub connection_url: Option<String>,
    /// 항목 종류 (Table, Column, ...)
    pub kind: String,
    pub label: String,
}

/// 자동 완성에서 항목을 골랐다: 그 접속의 가중치를 올린다
pub async fn accept(State(state): State<AppState>, Json(req): Json<AcceptRequest>) -> axum::http::StatusCode {
    if let Some(url) = req.connection_url.as_deref().filter(|u| !u.is_empty()) {
        if !req.label.trim().is_empty() {
            cache::record_usage(&state, url, &req.kind, &req.label);
        }
    }
    axum::http::StatusCode::NO_CONTENT
}

// ---------------------------------------------------------------- API

pub async fn complete(State(state): State<AppState>, Json(req): Json<CompleteRequest>) -> Json<Vec<Suggestion>> {
    let limit = req.limit.unwrap_or(300).clamp(1, 2000);

    // 정적 키워드/함수 (접두사 필터는 build 에서)
    let keywords = state.autocomplete.lock().unwrap().search("", 1000);

    let Some(url) = req.connection_url.as_deref() else {
        let empty = BTreeMap::new();
        let ctx = Context::new(req.kind, &empty, None, keywords);
        return Json(build(&ctx, &req.sql, req.offset, limit));
    };

    // 캐시가 비어 있으면 백그라운드 적재를 시작하고, 이번에는 키워드만 돌려준다
    let default_schema = if req.kind == DatabaseKind::Oracle {
        db_drivers::oracle::parse_oracle_url(url).ok().map(|t| t.user.to_uppercase())
    } else {
        None
    };
    let weights = cache::usage_weights(&state, url);
    let suggestions = cache::with_schemas(&state, req.kind, url, |schemas| {
        let ctx = Context::new(req.kind, schemas, default_schema.clone(), keywords).with_weights(weights);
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
                routines: Some(vec![
                    routine("TEST", "CALC_BONUS", true, vec![param("", "NUMBER", "RETURN", false), param("P_EMP_ID", "NUMBER", "IN", false), param("P_RATE", "NUMBER", "IN", true)]),
                    routine("TEST", "RESET_ALL", false, vec![]),
                ]),
                synonyms: Some(vec![]),
                sequences: Some(vec![seq("TEST", "SEQ_EMP_ID")]),
                loaded_at_ms: 1,
                error: None,
            },
        );
        m.insert(
            "HR".to_string(),
            SchemaEntry {
                tables: vec![
                    CachedTable { name: "EMPLOYEES".into(), schema: "HR".into(), is_view: false, columns: vec![col("EMPLOYEE_ID", "NUMBER", true)] },
                    CachedTable { name: "JOBS".into(), schema: "HR".into(), is_view: false, columns: vec![col("JOB_ID", "VARCHAR2(10)", true)] },
                ],
                routines: Some(vec![
                    routine("HR", "GET_SAL", true, vec![param("", "NUMBER", "RETURN", false), param("P_ID", "NUMBER", "IN", false)]),
                    routine("HR", "HR_ONLY", false, vec![param("P_X", "VARCHAR2", "IN", false)]),
                ]),
                synonyms: Some(vec![
                    // 같은 이름의 공용 시노님 → 스키마 생략
                    syn("PUBLIC", "EMPLOYEES", "HR", "EMPLOYEES"),
                    syn("PUBLIC", "GET_SAL", "HR", "GET_SAL"),
                    // 이름이 다른 공용 시노님 → 시노님으로 제안, 컬럼은 대상 테이블
                    syn("PUBLIC", "STAFF", "HR", "EMPLOYEES"),
                    // 다른 사용자의 개인 시노님은 스키마 생략 근거가 아님
                    syn("SCOTT", "JOBS", "HR", "JOBS"),
                ]),
                sequences: Some(vec![seq("HR", "SEQ_JOB")]),
                loaded_at_ms: 1,
                error: None,
            },
        );
        m
    }

    fn param(name: &str, ty: &str, mode: &str, has_default: bool) -> db_core::RoutineParam {
        db_core::RoutineParam { name: name.into(), data_type: ty.into(), mode: mode.into(), has_default }
    }

    fn routine(schema: &str, name: &str, is_function: bool, params: Vec<db_core::RoutineParam>) -> CachedRoutine {
        CachedRoutine { name: name.into(), schema: schema.into(), is_function, valid: true, params: Some(params), last_ddl: None, source: None }
    }

    fn syn(owner: &str, name: &str, target_owner: &str, target_name: &str) -> db_core::SynonymMeta {
        db_core::SynonymMeta { owner: owner.into(), name: name.into(), target_owner: target_owner.into(), target_name: target_name.into() }
    }

    fn seq(schema: &str, name: &str) -> db_core::SequenceMeta {
        db_core::SequenceMeta {
            schema: schema.into(),
            name: name.into(),
            increment_by: "1".into(),
            min_value: Some("1".into()),
            max_value: None,
            last_value: None,
            cycle: false,
            cache_size: Some("20".into()),
        }
    }

    #[test]
    fn chosen_items_rise_within_their_rank_group() {
        let schemas = schemas();
        let base = || Context::new(DatabaseKind::Oracle, &schemas, Some("TEST".into()), kw());
        let sql = "SELECT * FROM sample";
        let off = sql.chars().count();
        assert_eq!(labels(&build(&base(), sql, off, 100)), vec!["SAMPLE_DEPT", "SAMPLE_EMP"]);
        // SAMPLE_EMP 를 여러 번 골랐으면 위로
        let w = HashMap::from([(cache::usage_key("Table", "SAMPLE_EMP"), 3.0)]);
        assert_eq!(labels(&build(&base().with_weights(w), sql, off, 100)), vec!["SAMPLE_EMP", "SAMPLE_DEPT"]);
        // 컬럼 문맥: 가중치가 커도 테이블(순위 2)은 컬럼(순위 0)보다 위로 가지 않는다
        let w = HashMap::from([(cache::usage_key("Table", "SAMPLE_DEPT"), 50.0), (cache::usage_key("Column", "DEPT_ID"), 1.0)]);
        let sql = "SELECT d FROM sample_emp";
        let r = labels(&build(&base().with_weights(w), sql, 8, 100)).into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(r[0], "DEPT_ID");
        let col_pos = r.iter().position(|x| x == "DEPT_ID").unwrap();
        assert!(r.iter().position(|x| x == "SAMPLE_DEPT").map_or(true, |p| p > col_pos), "{r:?}");
    }

    #[test]
    fn sequences_and_oracle_pseudo_columns() {
        // 컬럼 문맥: 기본 스키마는 이름만, 다른 스키마는 `HR.SEQ_JOB`
        let r = run("SELECT seq| FROM dual");
        let own = r.iter().find(|s| s.label == "SEQ_EMP_ID").unwrap();
        assert_eq!((own.kind, own.insert_text.as_deref()), (CompletionKind::Sequence, Some("SEQ_EMP_ID")));
        assert_eq!(r.iter().find(|s| s.label == "SEQ_JOB").unwrap().insert_text.as_deref(), Some("HR.SEQ_JOB"));
        // 스키마 한정자 뒤
        assert!(labels(&run("SELECT HR.seq| FROM dual")).contains(&"SEQ_JOB"));
        // 시퀀스 뒤: NEXTVAL / CURRVAL
        assert_eq!(labels(&run("SELECT SEQ_EMP_ID.| FROM dual")), vec!["NEXTVAL", "CURRVAL"]);
        assert_eq!(labels(&run("SELECT HR.SEQ_JOB.curr| FROM dual")), vec!["CURRVAL"]);
        // FROM 뒤(테이블 자리)에는 시퀀스를 제안하지 않는다
        assert!(!labels(&run("SELECT * FROM seq|")).contains(&"SEQ_EMP_ID"));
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
        let ctx = Context::new(DatabaseKind::Oracle, &schemas, Some("TEST".into()), kw());
        build(&ctx, &sql, sql[..offset].chars().count(), 100)
    }

    fn labels(s: &[Suggestion]) -> Vec<&str> {
        s.iter().map(|x| x.label.as_str()).collect()
    }

    #[test]
    fn prefix_ignores_underscores() {
        // `TBABC` / `TBA` 로 `TB_ABC_DEF` 를 찾는다
        assert_eq!(matches_prefix("TB_ABC_DEF", "TBABC"), Some(1));
        assert_eq!(matches_prefix("TB_ABC_DEF", "tba"), Some(1));
        assert_eq!(matches_prefix("TB_ABC_DEF", "TB_ABC"), Some(0));
        assert_eq!(matches_prefix("TB_ABC_DEF", "TBX"), None);
        assert_eq!(labels(&run("SELECT * FROM sampleemp|")), vec!["SAMPLE_EMP"]);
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
        let jobs = r.iter().find(|s| s.label == "JOBS").unwrap();
        assert_eq!(jobs.insert_text.as_deref(), Some("HR.JOBS"));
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
        // 테이블 먼저, 이어서 프로시저/함수
        assert_eq!(labels(&r), vec!["EMPLOYEES", "JOBS", "GET_SAL", "HR_ONLY"]);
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

    #[test]
    fn same_name_public_synonym_omits_schema() {
        let r = run("SELECT * FROM emp|");
        let emp: Vec<_> = r.iter().filter(|s| s.label == "EMPLOYEES").collect();
        assert_eq!(emp.len(), 1, "table and synonym collapse into one item");
        assert_eq!(emp[0].insert_text.as_deref(), Some("EMPLOYEES"));
        // 다른 사용자(SCOTT)의 개인 시노님은 근거가 아님
        let r = run("SELECT * FROM job|");
        assert!(r.iter().any(|s| s.label == "JOBS" && s.insert_text.as_deref() == Some("HR.JOBS")));
    }

    #[test]
    fn synonyms_in_table_context_and_columns_through_synonym() {
        let r = run("SELECT * FROM sta|");
        let staff = r.iter().find(|s| s.label == "STAFF").unwrap();
        assert_eq!(staff.insert_text.as_deref(), Some("STAFF"));
        assert_eq!(staff.detail.as_deref(), Some("SYNONYM · HR.EMPLOYEES"));
        let r = run("SELECT s.| FROM staff s");
        assert_eq!(labels(&r), vec!["EMPLOYEE_ID"]);
    }

    #[test]
    fn routines_are_suggested_with_parameter_snippets() {
        let r = run("SELECT calc|");
        let f = r.iter().find(|s| s.label == "CALC_BONUS").unwrap();
        assert_eq!(f.kind, CompletionKind::Function);
        // 기본값 있는 P_RATE 는 자리에서 뺀다
        assert_eq!(f.insert_text.as_deref(), Some("CALC_BONUS(${1:P_EMP_ID})"));
        assert_eq!(f.detail.as_deref(), Some("FUNCTION · TEST(P_EMP_ID NUMBER, P_RATE NUMBER) RETURN NUMBER"));

        let r = run("BEGIN reset|");
        let p = r.iter().find(|s| s.label == "RESET_ALL").unwrap();
        assert_eq!((p.kind, p.insert_text.as_deref()), (CompletionKind::Procedure, Some("RESET_ALL()")));

        // 다른 스키마: 같은 이름 공용 시노님이 있으면 생략, 없으면 스키마 접두사
        let r = run("SELECT get_s|");
        assert_eq!(r.iter().find(|s| s.label == "GET_SAL").unwrap().insert_text.as_deref(), Some("GET_SAL(${1:P_ID})"));
        let r = run("BEGIN hr_o|");
        assert_eq!(r.iter().find(|s| s.label == "HR_ONLY").unwrap().insert_text.as_deref(), Some("HR.HR_ONLY(${1:P_X})"));
        // 스키마 한정자 뒤
        let r = run("BEGIN hr.|");
        assert_eq!(r.iter().find(|s| s.label == "HR_ONLY").unwrap().insert_text.as_deref(), Some("HR_ONLY(${1:P_X})"));
    }
}
