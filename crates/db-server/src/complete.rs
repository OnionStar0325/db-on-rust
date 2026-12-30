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
use db_core::{CompletionKind, DatabaseKind};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::cache::{self, CachedColumn, CachedRoutine, CachedTable, SchemaEntry};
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
    /// 목록에 바로 보이는 짧은 설명 (컬럼: PK, 인덱스와 그 안의 순서)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 컬럼의 키 정보 (목록의 PK·인덱스 아이콘과 그 위에 마우스를 올렸을 때의 상세)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keys: Option<KeyInfo>,
    /// 내장 함수 (화면이 함수 자료에서 설명을 찾아 보여 준다)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub builtin: bool,
    /// 폐기된 내장 함수
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
}

/// 컬럼이 기본 키인지, 그리고 이 컬럼이 들어 있는 인덱스들
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct KeyInfo {
    pub pk: bool,
    pub indexes: Vec<KeyIndex>,
}

/// 컬럼이 들어 있는 인덱스 하나: 이름, UNIQUE, 인덱스의 컬럼들, 그 안에서 이 컬럼의 순서(1부터)
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct KeyIndex {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub position: usize,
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

    // `.` 앞뒤의 공백은 무시한다 (Oracle·MySQL 은 `t . col` 도 같은 이름이다)
    let skip_ws = |mut e: usize| {
        while e > 0 && chars[e - 1].is_whitespace() {
            e -= 1;
        }
        e
    };
    let (mut qualifier, mut outer) = (None, None);
    let dot = skip_ws(p);
    if dot > 0 && chars[dot - 1] == '.' {
        let (q, qs) = read_ident_back(skip_ws(dot - 1));
        if !q.is_empty() {
            qualifier = Some(q);
            let dot2 = skip_ws(qs);
            if dot2 > 0 && chars[dot2 - 1] == '.' {
                let (o, _) = read_ident_back(skip_ws(dot2 - 1));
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

#[derive(Debug, PartialEq, Eq, Clone)]
struct TableRef {
    schema: Option<String>,
    table: String,
    alias: Option<String>,
}

/// `schema.table` 을 나눈다. 따옴표 이름 안의 `.` 은 이름의 일부다 (`"my.tbl"`), `.` 앞뒤 공백은 무시한다
fn split_ref(raw: &str) -> (Option<String>, String) {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut close: Option<char> = None;
    for c in raw.chars() {
        match close {
            Some(q) if c == q => close = None,
            Some(_) => cur.push(c),
            None => match c {
                '"' | '`' => close = Some(c),
                '[' => close = Some(']'),
                '.' => parts.push(std::mem::take(&mut cur)),
                c if c.is_whitespace() => {}
                c => cur.push(c),
            },
        }
    }
    parts.push(cur);
    let parts: Vec<String> = parts.into_iter().filter(|s| !s.is_empty()).collect();
    match parts.len() {
        0 => (None, String::new()),
        1 => (None, parts[0].clone()),
        n => (Some(parts[n - 2].clone()), parts[n - 1].clone()),
    }
}

/// SQL Server 테이블 힌트를 공백으로 지운 SQL: `t WITH (NOLOCK)`, 예전 문법 `t (NOLOCK)`.
/// 힌트가 남아 있으면 FROM 목록의 `테이블 별칭` 모양이 깨져 참조 테이블을 놓친다
fn strip_table_hints(sql: &str) -> String {
    // `WITH (NOLOCK, INDEX(ix))` 처럼 괄호가 한 단계 중첩될 수 있다
    let with_hints = Regex::new(r"(?i)\bwith\s*\((?:[^()]|\([^()]*\))*\)").expect("valid regex");
    let legacy = Regex::new(
        r"(?i)\(\s*(?:nolock|readuncommitted|readcommitted|readpast|repeatableread|serializable|holdlock|updlock|xlock|rowlock|paglock|tablock|tablockx|nowait)\b[^()]*\)",
    )
    .expect("valid regex");
    let blank = |m: &regex::Captures| " ".repeat(m[0].chars().count());
    let s = with_hints.replace_all(sql, blank);
    legacy.replace_all(&s, blank).into_owned()
}

/// 문장에서 참조한 테이블과 별칭 (FROM 목록, JOIN, UPDATE, INSERT INTO)
fn extract_refs(sql: &str) -> Vec<TableRef> {
    let sql = &strip_table_hints(sql);
    // 이름: 따옴표 이름(안에 `.`·공백 가능) 또는 일반 이름을 `.` 으로 잇는다 (`.` 앞뒤 공백 허용). 별칭도 따옴표로 쓸 수 있다
    let part = r#"(?:"[^"]*"|`[^`]*`|\[[^\]]*\]|[A-Za-z0-9_$#]+)"#;
    let name = format!(r"{part}(?:\s*\.\s*{part})*");
    let alias = r#"(?:"[^"]*"|`[^`]*`|\[[^\]]*\]|[A-Za-z_][A-Za-z0-9_$#]*)"#;
    let mut refs = Vec::new();
    let alias_ok = |a: &str| !a.is_empty() && !NOT_ALIAS.contains(&a.to_lowercase().as_str());

    // FROM a x, b y ...
    let from_re = Regex::new(r"(?is)\bfrom\b(.*?)(?:\bwhere\b|\bgroup\b|\border\b|\bhaving\b|\bunion\b|\bconnect\b|\bfetch\b|\blimit\b|\bjoin\b|\bleft\b|\bright\b|\binner\b|\bfull\b|\bcross\b|\bouter\b|\bapply\b|\bnatural\b|\bminus\b|\bexcept\b|\bintersect\b|\bstart\b|\bpivot\b|\bunpivot\b|;|\(|\)|$)")
        .expect("valid regex");
    let item_re = Regex::new(&format!(r"^\s*({name})(?:\s+(?:as\s+)?({alias}))?\s*$")).expect("valid regex");
    for cap in from_re.captures_iter(sql) {
        for item in cap[1].split(',') {
            if let Some(m) = item_re.captures(item) {
                let (schema, table) = split_ref(&m[1]);
                if table.is_empty() {
                    continue;
                }
                let alias = m.get(2).map(|a| unquote(a.as_str())).filter(|a| alias_ok(a));
                refs.push(TableRef { schema, table, alias });
            }
        }
    }

    // JOIN / UPDATE / INTO
    let join_re = Regex::new(&format!(r"(?i)\b(?:join|update|into)\s+({name})(?:\s+(?:as\s+)?({alias}))?"))
        .expect("valid regex");
    for cap in join_re.captures_iter(sql) {
        let (schema, table) = split_ref(&cap[1]);
        if table.is_empty() {
            continue;
        }
        let alias = cap.get(2).map(|a| unquote(a.as_str())).filter(|a| alias_ok(a));
        refs.push(TableRef { schema, table, alias });
    }
    refs
}

/// `excluded.`(PostgreSQL·SQLite 의 ON CONFLICT), `inserted.` / `deleted.`(SQL Server 의 OUTPUT) 가 가리키는 대상 테이블.
/// 대상을 별칭으로 부르면(`UPDATE a ... FROM t a`) 그 별칭의 테이블이다
fn pseudo_table(kind: DatabaseKind, qualifier: &str, sql: &str, refs: &[TableRef]) -> Option<TableRef> {
    let (names, clause): (&[&str], &str) = match kind {
        DatabaseKind::Postgres | DatabaseKind::Sqlite => (&["excluded"], r"(?i)\bon\s+conflict\b"),
        DatabaseKind::Mssql => (&["inserted", "deleted"], r"(?i)\boutput\b"),
        _ => return None,
    };
    if !names.iter().any(|n| eq(n, qualifier)) || !Regex::new(clause).expect("valid regex").is_match(sql) {
        return None;
    }
    let part = r#"(?:"[^"]*"|\[[^\]]*\]|[A-Za-z0-9_$#]+)"#;
    let target = Regex::new(&format!(r"(?i)\b(?:insert\s+into|replace\s+into|merge\s+into|insert|update|delete\s+from|delete|merge)\s+({part}(?:\s*\.\s*{part})*)")).expect("valid regex");
    let (schema, table) = split_ref(&target.captures(sql)?[1]);
    let aliased = refs.iter().find(|r| schema.is_none() && r.alias.as_deref().is_some_and(|a| eq(a, &table)));
    let (schema, table) = aliased.map_or((schema, table), |r| (r.schema.clone(), r.table.clone()));
    Some(TableRef { schema, table, alias: Some(qualifier.to_string()) })
}

// ---------------------------------------------------------------- 절(clause) 문맥

/// 커서가 있는 절
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clause {
    /// 문장(또는 서브쿼리) 맨 앞: 아직 절 키워드가 없음
    Start,
    Select,
    From,
    Join,
    On,
    Where,
    GroupBy,
    Having,
    OrderBy,
    Update,
    Set,
    Into,
    Values,
    /// 함수 호출/컬럼 목록 괄호 안, PL/SQL 블록 등 그 밖의 자리
    Other,
}

#[derive(Debug)]
struct ClauseInfo {
    clause: Clause,
    /// 값(컬럼/식/테이블)을 넣을 자리: 절 키워드·쉼표·연산자 바로 뒤.
    /// false 면 식이 끝난 뒤라 다음 키워드(AND, WHERE, ORDER BY ...) 자리
    expects_value: bool,
    /// `AS` 바로 뒤 (별칭 이름을 짓는 자리: 제안하지 않음)
    after_as: bool,
    /// 바로 앞이 SELECT (DISTINCT 자리)
    after_select: bool,
    /// `IN (` 처럼 서브쿼리나 값 목록이 올 수 있는 괄호 안 맨 앞
    subquery_or_list: bool,
    /// 함수 호출·컬럼 목록·식의 괄호 안에서 첫 항목을 지난 자리 (`NVL(a, |`)
    in_call: bool,
    /// 같은 괄호 단계(UNION 등으로 나뉜 같은 쿼리 안)에 이미 있는, 한 번만 쓰는 절 키워드 (소문자, `group by` 처럼)
    seen: HashSet<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// 이름/키워드 (소문자, 따옴표 이름은 따옴표를 벗김)
    Word(String),
    Punct(char),
    /// 문자열/숫자 리터럴
    Lit,
}

struct Lexed {
    tok: Tok,
    /// 시작 위치 (문자 단위)
    start: usize,
}

fn lex(chars: &[char]) -> Vec<Lexed> {
    let mut out = Vec::new();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < n && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(n);
        } else if c == '\'' {
            let start = i;
            i += 1;
            while i < n {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(Lexed { tok: Tok::Lit, start });
        } else if matches!(c, '"' | '`' | '[') {
            let close = if c == '[' { ']' } else { c };
            let start = i;
            i += 1;
            let s = i;
            while i < n && chars[i] != close {
                i += 1;
            }
            let name: String = chars[s..i.min(n)].iter().collect();
            i = (i + 1).min(n);
            out.push(Lexed { tok: Tok::Word(name.to_lowercase()), start });
        } else if c.is_ascii_digit() {
            let start = i;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                i += 1;
            }
            out.push(Lexed { tok: Tok::Lit, start });
        } else if is_ident_char(c) {
            let start = i;
            while i < n && is_ident_char(chars[i]) {
                i += 1;
            }
            let w: String = chars[start..i].iter().collect();
            out.push(Lexed { tok: Tok::Word(w.to_lowercase()), start });
        } else {
            out.push(Lexed { tok: Tok::Punct(c), start: i });
            i += 1;
        }
    }
    out
}

/// 한 번만 쓰는 절 키워드 (같은 쿼리에 이미 있으면 다시 제안하지 않음)
const ONCE: &[&str] = &["select", "from", "where", "group by", "having", "order by", "set", "values", "limit"];

/// 그 자리 다음에 값(식)이 와야 하는 단어
const VALUE_AFTER: &[&str] = &[
    "select", "distinct", "from", "join", "on", "where", "and", "or", "not", "in", "like", "between", "is", "case", "when",
    "then", "else", "by", "exists", "any", "all", "some", "escape", "having", "set", "values", "update", "into", "table",
    "truncate", "return", "returning", "using",
];

/// sql 의 pos(입력 중인 단어의 시작, 문자 단위) 자리의 절 문맥
/// 커서(pos)와 같은 괄호 단계에서 UNION/INTERSECT/EXCEPT/MINUS 로 나뉜 다른 쿼리의 범위 (문자 단위, [시작, 끝)).
/// 가지마다 FROM 이 따로라 다른 가지의 테이블·별칭은 이 자리에서 보이지 않는다
fn other_set_branches(chars: &[char], pos: usize) -> Vec<(usize, usize)> {
    let toks = lex(chars);
    let mut stack: Vec<usize> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.start >= pos {
            break;
        }
        match t.tok {
            Tok::Punct('(') => stack.push(i),
            Tok::Punct(')') => {
                stack.pop();
            }
            _ => {}
        }
    }
    let open = stack.last().copied();
    let lo = open.map(|o| toks[o].start + 1).unwrap_or(0);
    let mut hi = chars.len();
    let mut ops: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    for t in toks.iter().skip(open.map(|o| o + 1).unwrap_or(0)) {
        match &t.tok {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => {
                if depth == 0 {
                    hi = t.start;
                    break;
                }
                depth -= 1;
            }
            Tok::Word(w) if depth == 0 && matches!(w.as_str(), "union" | "intersect" | "except" | "minus") => ops.push(t.start),
            _ => {}
        }
    }
    let bounds: Vec<usize> = std::iter::once(lo).chain(ops).chain(std::iter::once(hi)).collect();
    bounds
        .windows(2)
        .map(|w| (w[0], w[1]))
        .filter(|&(s, e)| !(pos >= s && (pos < e || (e == hi && pos <= e))))
        .collect()
}

fn analyze_clause(chars: &[char], pos: usize) -> ClauseInfo {
    let toks = lex(chars);
    // 커서를 감싸는 괄호 (닫히지 않은 가장 안쪽 `(`)
    let mut stack: Vec<usize> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.start >= pos {
            break;
        }
        match t.tok {
            Tok::Punct('(') => stack.push(i),
            Tok::Punct(')') => {
                stack.pop();
            }
            _ => {}
        }
    }
    let open = stack.last().copied();
    let group_start = open.map(|o| o + 1).unwrap_or(0);
    // 같은 괄호 단계의 토큰 (중첩 괄호는 `(` `)` 만 남긴다)
    let mut level: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate().skip(group_start) {
        match t.tok {
            Tok::Punct('(') => {
                if depth == 0 {
                    level.push(i);
                }
                depth += 1;
            }
            Tok::Punct(')') => {
                if depth == 0 {
                    break; // 이 괄호 단계의 끝
                }
                depth -= 1;
                if depth == 0 {
                    level.push(i);
                }
            }
            _ if depth == 0 => level.push(i),
            _ => {}
        }
    }
    let word = |i: usize| match &toks[i].tok {
        Tok::Word(w) => Some(w.as_str()),
        _ => None,
    };
    // UNION/INTERSECT/EXCEPT/MINUS 로 나뉜 쿼리 중 커서가 있는 것
    let is_set_op = |i: usize| matches!(word(i), Some("union" | "intersect" | "except" | "minus"));
    let cur = level.iter().position(|&i| toks[i].start >= pos).unwrap_or(level.len());
    let seg_start = level[..cur].iter().rposition(|&i| is_set_op(i)).map(|k| k + 1).unwrap_or(0);
    let seg_end = level[cur..].iter().position(|&i| is_set_op(i)).map(|k| cur + k).unwrap_or(level.len());
    let seg = &level[seg_start..seg_end];

    // 절 키워드 (두 단어짜리 `group by` / `order by` 포함). 지금 입력 중인 단어(pos 에서 시작)는 빼고 본다
    let clause_word = |k: usize| -> Option<&'static str> {
        let i = seg[k];
        let next = seg.get(k + 1).and_then(|&j| word(j));
        Some(match word(i)? {
            "select" => "select",
            "from" => "from",
            "where" => "where",
            "having" => "having",
            "set" => "set",
            "values" => "values",
            "limit" => "limit",
            "group" if next == Some("by") => "group by",
            "order" if next == Some("by") => "order by",
            "join" => "join",
            "on" => "on",
            "into" => "into",
            "update" => "update",
            _ => return None,
        })
    };
    let mut seen = HashSet::new();
    for k in 0..seg.len() {
        if toks[seg[k]].start == pos {
            continue;
        }
        if let Some(w) = clause_word(k).filter(|w| ONCE.contains(w)) {
            seen.insert(w);
        }
    }

    // 커서 앞의 마지막 절 키워드와 마지막 토큰
    let before: Vec<usize> = (0..seg.len()).filter(|&k| toks[seg[k]].start < pos).collect();
    let last_clause = before.iter().rev().find_map(|&k| clause_word(k).map(|w| (k, w)));
    let clause = match last_clause.map(|(_, w)| w) {
        Some("select") => Clause::Select,
        Some("from") => Clause::From,
        Some("join") => Clause::Join,
        Some("on") => Clause::On,
        Some("where") => Clause::Where,
        Some("group by") => Clause::GroupBy,
        Some("having") => Clause::Having,
        Some("order by") => Clause::OrderBy,
        Some("update") => Clause::Update,
        Some("set") => Clause::Set,
        Some("into") => Clause::Into,
        Some("values") => Clause::Values,
        Some(_) => Clause::Other,
        None => Clause::Start,
    };
    // 괄호 안 맨 앞: 괄호 앞 단어로 서브쿼리 자리인지 함수 호출/컬럼 목록인지 가른다
    let opener = open.and_then(|o| o.checked_sub(1)).and_then(|p| word(p).map(String::from));
    let paren_head = open.is_some() && before.is_empty();
    // `NVL(a, |`: 괄호 안에 절 키워드가 없으면 새 문장이 아니라 인자 자리. `(WITH x AS (…) |` 와 `FROM (a |` 는 그대로 둔다
    let in_call = open.is_some()
        && !paren_head
        && last_clause.is_none()
        && !matches!(opener.as_deref(), Some("exists" | "from" | "join" | "as"))
        && before.first().and_then(|&k| word(seg[k])) != Some("with");
    let (clause, subquery_or_list) = if in_call {
        (Clause::Other, false)
    } else if paren_head {
        match opener.as_deref() {
            // `EXISTS (` `FROM (` `JOIN (` `AS (`(CTE) `(` 만 있는 경우: 서브쿼리
            Some("exists" | "from" | "join" | "as") | None => (Clause::Start, false),
            Some("in") => (Clause::Other, true),
            _ => (Clause::Other, false),
        }
    } else {
        (clause, false)
    };

    let last = before.last().map(|&k| seg[k]);
    let prev = before.len().checked_sub(2).map(|k| seg[before[k]]);
    let (expects_value, after_as) = match last.map(|i| &toks[i].tok) {
        None => (true, false),
        Some(Tok::Word(w)) if w == "as" => (false, true),
        Some(Tok::Word(w)) if w == "by" => (true, false),
        Some(Tok::Word(w)) => (VALUE_AFTER.contains(&w.as_str()), false),
        Some(Tok::Lit) => (false, false),
        Some(Tok::Punct(')')) => (false, false),
        // `SELECT *` / `a.*` / `, *` 의 * 는 컬럼 자리를 채운 것, 그 밖의 * 는 곱셈 연산자
        Some(Tok::Punct('*')) => {
            let star_column = match prev.map(|i| &toks[i].tok) {
                Some(Tok::Word(w)) => w == "select" || w == "distinct",
                Some(Tok::Punct(',' | '.')) | None => true,
                _ => false,
            };
            (!star_column, false)
        }
        Some(Tok::Punct(_)) => (true, false),
    };
    let after_select = last.and_then(word) == Some("select");
    ClauseInfo { clause, expects_value, after_as, after_select, subquery_or_list, in_call, seen }
}

/// 식이 끝난 뒤(다음 키워드 자리)에 올 수 있는 키워드 (나오는 순서대로)
fn next_keywords(kind: DatabaseKind, clause: Clause) -> Vec<&'static str> {
    let joins = ["JOIN", "LEFT JOIN", "RIGHT JOIN", "INNER JOIN", "FULL JOIN", "CROSS JOIN"];
    let conditions = ["AND", "OR", "NOT", "IN", "LIKE", "BETWEEN", "IS NULL", "IS NOT NULL"];
    let set_ops = ["UNION", "UNION ALL"];
    let limit: &[&'static str] = match kind {
        DatabaseKind::Postgres | DatabaseKind::Mysql | DatabaseKind::Sqlite => &["LIMIT", "OFFSET"],
        DatabaseKind::Oracle => &["FETCH FIRST", "OFFSET"],
        DatabaseKind::Mssql => &["OFFSET"],
        _ => &["LIMIT"],
    };
    let mut v: Vec<&'static str> = Vec::new();
    match clause {
        Clause::Select => v.extend(["AS", "FROM"]),
        Clause::From => {
            v.extend(joins);
            v.extend(["WHERE", "GROUP BY", "ORDER BY"]);
            v.extend(set_ops);
            v.extend(limit);
        }
        Clause::Join => {
            v.extend(["ON", "USING"]);
            v.extend(joins);
            v.extend(["WHERE", "GROUP BY", "ORDER BY"]);
        }
        Clause::On => {
            v.extend(conditions);
            v.extend(joins);
            v.extend(["WHERE", "GROUP BY", "ORDER BY"]);
            v.extend(set_ops);
            v.extend(limit);
        }
        Clause::Where => {
            v.extend(conditions);
            v.extend(["GROUP BY", "ORDER BY"]);
            v.extend(set_ops);
            v.extend(limit);
        }
        Clause::GroupBy => {
            v.extend(["HAVING", "ORDER BY"]);
            v.extend(set_ops);
            v.extend(limit);
        }
        Clause::Having => {
            v.extend(conditions);
            v.extend(["ORDER BY"]);
            v.extend(set_ops);
            v.extend(limit);
        }
        Clause::OrderBy => {
            v.extend(["ASC", "DESC", "NULLS FIRST", "NULLS LAST"]);
            v.extend(limit);
        }
        Clause::Update => v.push("SET"),
        Clause::Set => v.push("WHERE"),
        Clause::Into => v.extend(["VALUES", "SELECT"]),
        Clause::Values | Clause::Start | Clause::Other => {}
    }
    v
}

// ---------------------------------------------------------------- 인라인 뷰

/// FROM/JOIN 의 인라인 뷰 `( SELECT ... ) [AS] 별칭` 하나: 별칭(없을 수 있음)과 SELECT 목록에서 읽은 컬럼
#[derive(Debug, PartialEq, Clone)]
struct InlineView {
    /// 괄호 범위 [start, end] (문자 위치)
    start: usize,
    end: usize,
    alias: Option<String>,
    /// (별칭 또는 컬럼 이름, 원문 그대로의 삽입 문자열). 따옴표 없이 쓴 이름은 그대로 넣는다
    /// (Oracle 에서 `"col1"` 로 감싸면 대소문자를 구분해 `COL1` 컬럼을 찾지 못한다)
    columns: Vec<(String, String)>,
    /// `*` / `t.*` 가 펼칠 안쪽 SQL (안쪽 FROM 의 테이블 컬럼으로 채운다)
    star_sql: Option<String>,
    /// `t.*` 만 있으면 그 한정자들 (그 테이블의 컬럼만 펼친다). 비어 있으면 `*` 로 모든 테이블
    star_only: Vec<String>,
    /// FROM 에서 참조한 CTE (설명에 `CTE` 로 보인다)
    cte: bool,
}

/// `WITH 이름 [(컬럼, ...)] AS ( SELECT ... )` 하나
#[derive(Debug, PartialEq)]
struct Cte {
    name: String,
    /// 본문 괄호 범위 [start, end] (문자 위치)
    start: usize,
    end: usize,
    /// 컬럼 목록이 있으면 그 이름, 없으면 첫 SELECT 의 목록 (UNION 이면 첫 SELECT 의 이름이 CTE 의 컬럼 이름이다)
    columns: Vec<(String, String)>,
    star_sql: Option<String>,
    star_only: Vec<String>,
}

fn tok_word(toks: &[Lexed], i: usize) -> Option<&str> {
    match toks.get(i).map(|t| &t.tok) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    }
}

/// 괄호 짝: 여는 괄호 토큰 인덱스 → 닫는 괄호 토큰 인덱스
fn paren_pairs(toks: &[Lexed]) -> Vec<Option<usize>> {
    let mut close_of = vec![None; toks.len()];
    let mut stack = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.tok {
            Tok::Punct('(') => stack.push(i),
            Tok::Punct(')') => {
                if let Some(o) = stack.pop() {
                    close_of[o] = Some(i);
                }
            }
            _ => {}
        }
    }
    close_of
}

/// `( SELECT ...` 의 SELECT 목록 (open: 여는 괄호 토큰, end: 닫는 괄호 토큰): 괄호 단계 0 의 항목을 FROM(또는 끝)까지 쉼표로 나눈다.
/// 반환: (이름, 원문 삽입 문자열) 목록과 `*` 를 펼칠 안쪽 SQL
fn select_list(chars: &[char], toks: &[Lexed], open: usize, end: usize) -> (Vec<(String, String)>, Option<String>, Vec<String>) {
    let word = |i: usize| tok_word(toks, i);
    let mut items: Vec<Vec<usize>> = vec![Vec::new()];
    let mut depth = 0usize;
    let mut j = open + 2;
    // DISTINCT / ALL / TOP n
    while matches!(word(j), Some("distinct" | "all")) {
        j += 1;
    }
    if word(j) == Some("top") {
        j += 2;
    }
    while j < end {
        match toks[j].tok {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth = depth.saturating_sub(1),
            Tok::Word(ref w) if depth == 0 && w == "from" => break,
            Tok::Punct(',') if depth == 0 => {
                items.push(Vec::new());
                j += 1;
                continue;
            }
            _ => {}
        }
        if depth == 0 || matches!(toks[j].tok, Tok::Punct('(')) {
            items.last_mut().unwrap().push(j);
        }
        j += 1;
    }
    let mut columns = Vec::new();
    let mut star = false;
    let mut bare_star = false;
    let mut star_only: Vec<String> = Vec::new();
    for item in items.iter().filter(|x| !x.is_empty()) {
        let last = *item.last().unwrap();
        match &toks[last].tok {
            Tok::Punct('*') => {
                star = true;
                // `b.*`: 한정자 b 의 컬럼만
                let n = item.len();
                if n >= 3 && toks[item[n - 2]].tok == Tok::Punct('.') && matches!(toks[item[n - 3]].tok, Tok::Word(_)) {
                    star_only.push(ident_text(chars, toks[item[n - 3]].start));
                } else {
                    bare_star = true;
                }
            }
            Tok::Word(_) => columns.push((ident_text(chars, toks[last].start), ident_source(chars, toks[last].start))),
            _ => {}
        }
    }
    let star_sql = star.then(|| {
        let from = toks[open].start + 1;
        let to = toks.get(end).map(|t| t.start).unwrap_or(chars.len());
        chars[from..to].iter().collect::<String>()
    });
    if bare_star {
        star_only.clear();
    }
    (columns, star_sql, star_only)
}

/// 문장의 CTE 정의들 (`WITH a AS (...), b (x, y) AS (...)`)
fn ctes(sql: &str) -> Vec<Cte> {
    let chars: Vec<char> = sql.chars().collect();
    let toks = lex(&chars);
    let close_of = paren_pairs(&toks);
    let word = |i: usize| tok_word(&toks, i);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.tok != Tok::Punct('(') || word(i + 1) != Some("select") {
            continue;
        }
        // `AS [NOT] [MATERIALIZED] (`
        let mut k = i.checked_sub(1);
        if k.is_some_and(|k| word(k) == Some("materialized")) {
            k = k.and_then(|k| k.checked_sub(1));
            if k.is_some_and(|k| word(k) == Some("not")) {
                k = k.and_then(|k| k.checked_sub(1));
            }
        }
        let Some(as_at) = k.filter(|&k| word(k) == Some("as")) else { continue };
        let Some(mut n) = as_at.checked_sub(1) else { continue };
        // 컬럼 목록 `이름 (a, b) AS`
        let mut listed: Vec<(String, String)> = Vec::new();
        if toks[n].tok == Tok::Punct(')') {
            let Some(open) = (0..n).rev().find(|&o| close_of[o] == Some(n)) else { continue };
            listed = (open + 1..n).filter(|&x| matches!(toks[x].tok, Tok::Word(_))).map(|x| (ident_text(&chars, toks[x].start), ident_source(&chars, toks[x].start))).collect();
            let Some(before) = open.checked_sub(1) else { continue };
            n = before;
        }
        if word(n).is_none() {
            continue;
        }
        // 이름 앞: WITH / RECURSIVE / 앞 CTE 뒤의 쉼표
        let head_ok = n.checked_sub(1).is_some_and(|b| matches!(word(b), Some("with" | "recursive")) || toks[b].tok == Tok::Punct(','));
        if !head_ok {
            continue;
        }
        let end = close_of[i].unwrap_or(toks.len());
        let (columns, star_sql, star_only) = select_list(&chars, &toks, i, end);
        let range_end = toks.get(end).map(|t| t.start).unwrap_or(chars.len());
        let columns = if listed.is_empty() { columns } else { listed };
        out.push(Cte { name: ident_text(&chars, toks[n].start), start: t.start, end: range_end, columns, star_sql, star_only });
    }
    out
}

/// pos(문자 위치)에서 시작하는 이름의 원문 (따옴표 이름은 따옴표를 벗김)
fn ident_text(chars: &[char], pos: usize) -> String {
    let c = chars[pos];
    if matches!(c, '"' | '`' | '[') {
        let close = if c == '[' { ']' } else { c };
        let end = chars[pos + 1..].iter().position(|&x| x == close).map(|k| pos + 1 + k).unwrap_or(chars.len());
        return chars[pos + 1..end].iter().collect();
    }
    let mut end = pos;
    while end < chars.len() && is_ident_char(chars[end]) {
        end += 1;
    }
    chars[pos..end].iter().collect()
}

/// pos(문자 위치)에서 시작하는 이름의 원문 그대로 (따옴표 포함)
fn ident_source(chars: &[char], pos: usize) -> String {
    let c = chars[pos];
    if matches!(c, '"' | '`' | '[') {
        let close = if c == '[' { ']' } else { c };
        let end = chars[pos + 1..].iter().position(|&x| x == close).map(|k| pos + 2 + k).unwrap_or(chars.len());
        return chars[pos..end].iter().collect();
    }
    ident_text(chars, pos)
}

/// 문장의 인라인 뷰들 (FROM / JOIN / 쉼표 / APPLY / LATERAL 뒤의 `( SELECT`)
fn inline_views(sql: &str) -> Vec<InlineView> {
    let chars: Vec<char> = sql.chars().collect();
    let toks = lex(&chars);
    let word = |i: usize| tok_word(&toks, i);
    let close_of = paren_pairs(&toks);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.tok != Tok::Punct('(') || word(i + 1) != Some("select") {
            continue;
        }
        let in_from = match i.checked_sub(1).map(|p| &toks[p].tok) {
            Some(Tok::Word(w)) => matches!(w.as_str(), "from" | "join" | "apply" | "lateral"),
            Some(Tok::Punct(',')) => true,
            _ => false,
        };
        if !in_from {
            continue;
        }
        let end = close_of[i].unwrap_or(toks.len());
        // 별칭: `) v` / `) AS v` (절 키워드면 별칭 없음)
        let mut k = end + 1;
        if word(k) == Some("as") {
            k += 1;
        }
        let alias = word(k)
            .filter(|w| !NOT_ALIAS.contains(w) && *w != "as")
            .map(|_| ident_text(&chars, toks[k].start));
        let (columns, star_sql, star_only) = select_list(&chars, &toks, i, end);
        let range_end = toks.get(end).map(|t| t.start).unwrap_or(chars.len());
        out.push(InlineView { start: t.start, end: range_end, alias, columns, star_sql, star_only, cte: false });
    }
    out
}

/// 문장(서브쿼리) 맨 앞에 오는 키워드
const STATEMENT_KEYWORDS: &[&str] = &[
    "SELECT", "INSERT INTO", "UPDATE", "DELETE FROM", "WITH", "MERGE INTO", "CREATE TABLE", "CREATE VIEW", "CREATE INDEX",
    "ALTER TABLE", "DROP TABLE", "TRUNCATE TABLE", "COMMIT", "ROLLBACK",
];

/// 키워드 후보를 거른다: 같은 쿼리에 이미 있는 한 번만 쓰는 절, 그리고 이미 끝까지 친 단어와 똑같은 키워드는 빼고 접두사로 고른다
fn keyword_suggestions(words: &[&'static str], prefix: &str, seen: &HashSet<&'static str>, rank: u8) -> Vec<Suggestion> {
    words
        .iter()
        .enumerate()
        .filter(|(_, w)| !seen.contains(w.to_lowercase().as_str()))
        .filter(|(_, w)| !eq(w, prefix))
        .filter_map(|(idx, w)| {
            // 키워드는 밑줄을 뺀 중간 일치(이름 검색용)는 쓰지 않는다
            let m = matches_prefix(w, prefix).filter(|m| *m < 3)?;
            Some(Suggestion {
                label: (*w).to_string(),
                kind: CompletionKind::Keyword,
                detail: Some("SQL Keyword".to_string()),
                insert_text: None,
                sort: format!("{rank}{m}{idx:03}"),
                note: None,
                keys: None,
                builtin: false,
                deprecated: false,
            })
        })
        .collect()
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
    } else if squash(&p).chars().count() >= 2 && squash(&l).contains(&squash(&p)) {
        // 밑줄을 빼고 중간부터 일치: `abch` 로 `TB_SOM_ABC_HISTORY` 를 찾는다
        Some(3)
    } else {
        None
    }
}

fn type_detail(t: &CachedTable, col_type: &str, nullable: bool) -> String {
    format!("{col_type}{} · {}", if nullable { "" } else { " NOT NULL" }, t.name)
}

/// 컬럼의 키 표시: `PK`, 그리고 이 컬럼이 들어 있는 인덱스마다 이름과 그 안의 순서 (`IX_EMP_DEPT#1`)
fn key_note(t: &CachedTable, c: &CachedColumn) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if c.is_pk {
        parts.push("PK".to_string());
    }
    if let Some(d) = &t.details {
        let idx: Vec<String> = d.column_positions(&c.name).into_iter().map(|(name, pos)| format!("{name}#{pos}")).collect();
        if !idx.is_empty() {
            parts.push(format!("IDX {}", idx.join(", ")));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// 컬럼의 키 정보 (PK, 이 컬럼이 들어 있는 인덱스). 둘 다 없으면 None
fn key_info(t: &CachedTable, c: &CachedColumn) -> Option<KeyInfo> {
    let indexes: Vec<KeyIndex> = t
        .details
        .as_ref()
        .map(|d| {
            d.column_positions(&c.name)
                .into_iter()
                .filter_map(|(name, position)| {
                    d.indexes.iter().find(|i| i.name == name).map(|i| KeyIndex { name: i.name.clone(), unique: i.unique, columns: i.columns.clone(), position })
                })
                .collect()
        })
        .unwrap_or_default();
    (c.is_pk || !indexes.is_empty()).then_some(KeyInfo { pk: c.is_pk, indexes })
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
    /// 같은 이름의 시노님으로 스키마 없이 부를 수 있는 오브젝트 (대문자 `OWNER`, `NAME`)
    unqualified: HashSet<(String, String)>,
    /// 자동 완성 선택 가중치 ([`cache::usage_key`] → 가중치)
    weights: HashMap<String, f64>,
    /// 컬럼을 제안했지만 인덱스 정보가 캐시에 없는 테이블 (실제 스키마, 이름). complete 가 읽어 다시 만든다
    missing_details: std::cell::RefCell<Vec<(String, String)>>,
}

impl<'a> Context<'a> {
    pub fn new(
        kind: DatabaseKind,
        schemas: &'a BTreeMap<String, SchemaEntry>,
        default_schema: Option<String>,
    ) -> Self {
        let mut ctx = Context {
            kind,
            schemas,
            default_schema,
            unqualified: HashSet::new(),
            weights: HashMap::new(),
            missing_details: Default::default(),
        };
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
            note: None,
            keys: None,
            builtin: false,
            deprecated: false,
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
            note: None,
            keys: None,
            builtin: false,
            deprecated: false,
        }
    }

    fn sequence_item(&self, schema: &str, s: &db_core::SequenceMeta, rank: u8, qualify: bool) -> Suggestion {
        Suggestion {
            label: s.name.clone(),
            kind: CompletionKind::Sequence,
            detail: Some(format!("SEQUENCE · {schema} · INCREMENT BY {}", s.increment_by)),
            insert_text: Some(if qualify { self.qualified(schema, &s.name) } else { ident_for(self.kind, &s.name) }),
            sort: format!("{rank}{}", s.name.to_lowercase()),
            note: None,
            keys: None,
            builtin: false,
            deprecated: false,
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
                    note: None,
                    keys: None,
                    builtin: false,
                    deprecated: false,
                });
            }
        }
        out
    }
}

/// 내장 함수 제안. `in_from` 이면 테이블 함수만.
/// 글자를 치기 전에는 자주 쓰는 것만 낸다 (수백 개가 목록을 채우지 않게).
/// 관리용 함수와 폐기된 함수는 키워드보다 뒤로 보낸다
fn builtin_items(kind: DatabaseKind, prefix: &str, in_from: bool) -> Vec<Suggestion> {
    // `@@ROWCOUNT`: `@` 는 입력 중인 단어에 들어가지 않으므로 떼고 견준다
    let matches = |name: &str| matches_prefix(name.trim_start_matches('@'), prefix);
    let Some(set) = db_core::builtins(kind) else {
        // 접속이 없으면 어느 DBMS 인지 모른다: 어디서나 쓰는 함수만
        return db_core::COMMON_FUNCTIONS
            .iter()
            .filter(|_| !in_from)
            .filter_map(|name| {
                let m = matches(name)?;
                Some(Suggestion {
                    label: name.to_string(),
                    kind: CompletionKind::Function,
                    detail: None,
                    insert_text: Some(if *name == "CURRENT_TIMESTAMP" { name.to_string() } else { format!("{name}($0)") }),
                    sort: format!("3{m}{}", name.to_lowercase()),
                    note: None,
                    keys: None,
                    builtin: true,
                    deprecated: false,
                })
            })
            .collect();
    };
    set.functions
        .iter()
        .filter(|f| if in_from { f.table } else { !prefix.is_empty() || db_core::COMMON_FUNCTIONS.contains(&f.name.as_str()) })
        .filter_map(|f| {
            let m = matches(&f.name)?;
            let rank = if f.deprecated { 5 } else if f.minor { 4 } else { 3 };
            Some(Suggestion {
                label: f.name.clone(),
                kind: CompletionKind::Function,
                detail: f.forms.first().cloned(),
                insert_text: Some(f.snippet()),
                sort: format!("{rank}{m}{}", f.name.to_lowercase()),
                note: match (&f.until, &f.since) {
                    (Some(v), _) => Some(format!("≤ {v}")),
                    (None, Some(v)) if v.starts_with(|c: char| c.is_ascii_digit()) => Some(format!("≥ {v}")),
                    // `Azure` 처럼 제품 이름이면 그대로
                    (None, Some(v)) => Some(v.clone()),
                    _ => None,
                },
                keys: None,
                builtin: true,
                deprecated: f.deprecated,
            })
        })
        .collect()
}

pub fn build(ctx: &Context, sql: &str, offset: usize, limit: usize) -> Vec<Suggestion> {
    let cur = analyze_cursor(sql, offset);
    let chars: Vec<char> = sql.chars().collect();
    let pos0 = offset.min(chars.len()).saturating_sub(cur.prefix.chars().count());
    // 인라인 뷰: 커서가 그 안에 있지 않으면 안쪽 FROM 의 테이블은 이 자리에서 참조할 수 없다 (안쪽을 지우고 참조 테이블을 읽는다).
    // 커서를 감싼 인라인 뷰 자신의 SELECT 목록도 제안하지 않는다
    let all_views: Vec<InlineView> = inline_views(sql);
    // CTE: 커서가 본문 안에 있지 않은 CTE 의 본문도 인라인 뷰처럼 지운다 (그 안의 테이블·인라인 뷰는 이 자리에서 보이지 않는다)
    let all_ctes = ctes(sql);
    let inside = |start: usize, end: usize| offset > start && offset <= end;
    let other_ctes: Vec<&Cte> = all_ctes.iter().filter(|c| !inside(c.start, c.end)).collect();
    // `SELECT a.x FROM t1 a UNION ALL SELECT a.| FROM t2 a`: 커서가 없는 집합 연산 가지의 FROM 은 보지 않는다
    let other_branches = other_set_branches(&chars, pos0);
    // `( SELECT ... )` 괄호 (여는 괄호, 닫는 괄호 문자 위치, 종류).
    // 종류: Sub = WHERE / SELECT 목록의 서브쿼리와 LATERAL/APPLY (바깥 쿼리가 모두 보인다),
    // Derived = FROM 의 인라인 뷰 (그 FROM 의 다른 테이블은 보이지 않지만 더 바깥 쿼리는 보인다), Cte = CTE 본문 (문장의 FROM 이 보이지 않는다)
    #[derive(Clone, Copy, PartialEq)]
    enum Group {
        Sub,
        Derived,
        Cte,
    }
    let groups: Vec<(usize, usize, Group)> = {
        let toks = lex(&chars);
        let close_of = paren_pairs(&toks);
        let mut out = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            if t.tok != Tok::Punct('(') || tok_word(&toks, i + 1) != Some("select") {
                continue;
            }
            let end = close_of[i].and_then(|e| toks.get(e)).map(|e| e.start).unwrap_or(chars.len());
            let prev = i.checked_sub(1).and_then(|p| tok_word(&toks, p));
            let lateral = matches!(prev, Some("lateral" | "apply"));
            let derived = matches!(prev, Some("from" | "join"))
                || (i > 0 && toks[i - 1].tok == Tok::Punct(',') && analyze_clause(&chars, t.start).clause == Clause::From);
            let kind = if all_ctes.iter().any(|c| c.start == t.start) {
                Group::Cte
            } else if derived && !lateral {
                Group::Derived
            } else {
                Group::Sub
            };
            out.push((t.start, end, kind));
        }
        out
    };
    // 커서에서 보이는 쿼리 단계 (안쪽부터): (시작, 끝, 이 단계 안쪽의 한 단계 범위 — 그 FROM 은 안쪽 단계 몫이라 뺀다).
    // 인라인 뷰를 둔 단계는 건너뛰고, CTE 본문에서 멈춘다
    type Level = (usize, usize, Option<(usize, usize)>);
    let levels: Vec<Level> = {
        let mut containing: Vec<&(usize, usize, Group)> = groups.iter().filter(|g| inside(g.0, g.1)).collect();
        containing.sort_by_key(|g| std::cmp::Reverse(g.0));
        let mut all: Vec<(usize, usize, Option<Group>)> = containing.iter().map(|g| (g.0 + 1, g.1, Some(g.2))).collect();
        all.push((0, chars.len(), None));
        let mut out = Vec::new();
        let mut skip = false;
        let mut inner: Option<(usize, usize)> = None;
        for (lo, hi, kind) in all {
            if !skip {
                out.push((lo, hi, inner));
            }
            inner = Some((lo, hi));
            match kind {
                Some(Group::Cte) => break,
                Some(Group::Derived) => skip = true,
                _ => skip = false,
            }
        }
        out
    };
    // 커서가 없는 서브쿼리·인라인 뷰·CTE 본문은 안쪽을 지운다 (괄호와 인라인 뷰 별칭은 남긴다)
    let hidden: Vec<(usize, usize)> = groups
        .iter()
        .filter(|g| !inside(g.0, g.1))
        .map(|g| (g.0 + 1, g.1))
        .chain(other_branches.iter().copied())
        .collect();
    let hidden_mask: Vec<bool> = {
        let mut m = vec![false; chars.len()];
        for &(s, e) in &hidden {
            for x in m.iter_mut().take(e).skip(s) {
                *x = true;
            }
        }
        m
    };
    let hidden_at = |p: usize| hidden_mask.get(p).copied().unwrap_or(false);
    // 한 단계 [lo, hi) 에서 보이는 (테이블 참조, CTE 참조, 인라인 뷰·CTE 뷰). 안쪽 단계(inner)는 지우고 본다
    let level_refs = |masked: &str| {
        let mut refs = extract_refs(masked);
        refs.extend(cur.qualifier.as_deref().and_then(|q| pseudo_table(ctx.kind, q, masked, &refs)));
        refs
    };
    let scan = |(lo, hi, inner): (usize, usize, Option<(usize, usize)>)| -> (Vec<TableRef>, Vec<TableRef>, Vec<InlineView>) {
        let out_of = |i: usize| i < lo || i >= hi || hidden_at(i) || inner.is_some_and(|(s, e)| i >= s && i < e);
        let masked: String = chars.iter().enumerate().map(|(i, &c)| if c != '\n' && out_of(i) { ' ' } else { c }).collect();
        let (cte_refs, table_refs): (Vec<TableRef>, Vec<TableRef>) =
            level_refs(&masked).into_iter().partition(|r| r.schema.is_none() && other_ctes.iter().any(|c| eq(&c.name, &r.table)));
        let mut views: Vec<InlineView> = all_views.iter().filter(|v| !inside(v.start, v.end) && !out_of(v.start)).cloned().collect();
        views.extend(cte_refs.iter().filter_map(|r| {
            let c = other_ctes.iter().find(|c| eq(&c.name, &r.table))?;
            Some(InlineView {
                start: c.start,
                end: c.end,
                alias: Some(r.alias.clone().unwrap_or_else(|| c.name.clone())),
                columns: c.columns.clone(),
                star_sql: c.star_sql.clone(),
                star_only: c.star_only.clone(),
                cte: true,
            })
        }));
        (table_refs, cte_refs, views)
    };
    let scans: Vec<(Vec<TableRef>, Vec<TableRef>, Vec<InlineView>)> = levels.iter().map(|&l| scan(l)).collect();
    // 보이는 모든 단계의 참조 (접두어 없는 컬럼 제안)
    let refs: Vec<TableRef> = scans.iter().flat_map(|s| s.0.iter().cloned()).collect();
    let cte_refs: Vec<TableRef> = scans.iter().flat_map(|s| s.1.iter().cloned()).collect();
    let views: Vec<&InlineView> = scans.iter().flat_map(|s| s.2.iter()).collect();
    // `별칭.`: 안쪽 쿼리의 같은 별칭이 먼저다 (상관 서브쿼리 안의 `e.` 는 바깥의 e 가 아니라 서브쿼리의 e)
    let qualifier_scan = cur.qualifier.as_deref().and_then(|q| {
        scans.iter().find(|(rs, _, vs)| {
            vs.iter().any(|v| v.alias.as_deref().is_some_and(|a| eq(a, q)))
                || rs.iter().any(|r| r.alias.as_deref().map(|a| eq(a, q)).unwrap_or(false) || (r.alias.is_none() && eq(&r.table, q)))
        })
    });
    let (qrefs, qviews): (&[TableRef], Vec<&InlineView>) = match qualifier_scan {
        Some((rs, _, vs)) => (rs, vs.iter().collect()),
        None => (&refs, views.clone()),
    };
    let info = analyze_clause(&chars, offset.min(chars.len()).saturating_sub(cur.prefix.chars().count()));
    // 인라인 뷰의 컬럼 (별칭 또는 컬럼 이름, `*` 는 안쪽 FROM 의 테이블 컬럼)
    // (이름, 삽입 문자열, 설명)
    let view_columns = |v: &InlineView| -> Vec<(String, String, String)> {
        let kind = if v.cte { "CTE" } else { "inline view" };
        let label = v.alias.as_ref().map(|a| format!("{a} ({kind})")).unwrap_or_else(|| kind.to_string());
        let mut cols: Vec<(String, String, String)> = v.columns.iter().map(|(n, src)| (n.clone(), src.clone(), label.clone())).collect();
        if let Some(inner) = &v.star_sql {
            let wanted = |r: &TableRef| {
                v.star_only.is_empty() || v.star_only.iter().any(|q| r.alias.as_deref().map(|a| eq(a, q)).unwrap_or_else(|| eq(&r.table, q)))
            };
            for r in extract_refs(inner).into_iter().filter(wanted) {
                for (_, t) in ctx.find_tables(r.schema.as_deref(), &r.table) {
                    cols.extend(t.columns.iter().map(|c| (c.name.clone(), ident_for(ctx.kind, &c.name), label.clone())));
                }
            }
        }
        cols
    };
    let view_column_item = |name: &str, insert: &str, view: &str, rank: u8, m: u8| Suggestion {
        label: name.to_string(),
        kind: CompletionKind::Column,
        detail: Some(view.to_string()),
        insert_text: Some(insert.to_string()),
        sort: format!("{rank}{m}{}", name.to_lowercase()),
        note: None,
        keys: None,
        builtin: false,
        deprecated: false,
    };
    let mut out: Vec<Suggestion> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |s: Suggestion, out: &mut Vec<Suggestion>| {
        if seen.insert(format!("{:?}:{}:{}", s.kind, s.label, s.insert_text.clone().unwrap_or_default())) {
            out.push(s);
        }
    };

    let columns_of = |matched: Vec<(&str, &CachedTable)>, rank: u8, with_table: bool, out: &mut Vec<Suggestion>, push: &mut dyn FnMut(Suggestion, &mut Vec<Suggestion>)| {
        for (_, t) in matched {
            // 인덱스 정보가 없거나 오래된 테이블: complete 가 DB 에서 읽고 다시 만든다 (뷰는 인덱스가 없다)
            if !t.is_view && t.details.is_none() {
                let key = (t.schema.clone(), t.name.clone());
                let mut missing = ctx.missing_details.borrow_mut();
                if !missing.contains(&key) {
                    missing.push(key);
                }
            }
            for c in &t.columns {
                if let Some(m) = matches_prefix(&c.name, &cur.prefix) {
                    push(
                        Suggestion {
                            label: c.name.clone(),
                            kind: CompletionKind::Column,
                            detail: Some(if with_table { type_detail(t, &c.type_name, c.nullable) } else { c.type_name.clone() }),
                            insert_text: Some(ident_for(ctx.kind, &c.name)),
                            sort: format!("{}{}{}", rank, m, c.name.to_lowercase()),
                            note: key_note(t, c),
                            keys: key_info(t, c),
                            builtin: false,
                            deprecated: false,
                        },
                        out,
                    );
                }
            }
        }
    };

    let view_for_qualifier = cur.qualifier.as_deref().and_then(|q| qviews.iter().copied().find(|v| v.alias.as_deref().is_some_and(|a| eq(a, q))));
    if let Some(v) = view_for_qualifier {
        // 인라인 뷰 별칭 `v.`: 그 뷰의 SELECT 목록
        for (name, insert, view) in view_columns(v) {
            if let Some(m) = matches_prefix(&name, &cur.prefix) {
                push(view_column_item(&name, &insert, &view, 0, m), &mut out);
            }
        }
    } else if let Some(q) = &cur.qualifier {
        // 1) 별칭 또는 참조된 테이블명
        let mut matched: Vec<(&str, &CachedTable)> = Vec::new();
        for r in qrefs.iter().filter(|r| r.alias.as_deref().map(|a| eq(a, q)).unwrap_or(false) || (r.alias.is_none() && eq(&r.table, q))) {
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
                            note: None,
                            keys: None,
                            builtin: false,
                            deprecated: false,
                        },
                        &mut out,
                    );
                }
            }
        } else if let Some(p) = ctx
            .schemas
            .iter()
            .filter(|(s, _)| cur.outer_qualifier.as_deref().is_none_or(|o| eq(s, o)))
            .flat_map(|(_, e)| e.packages.iter().flatten())
            .find(|p| eq(&p.name, q))
        {
            // 6) Oracle 패키지 `PKG.` 의 서브프로그램 (상수·변수는 SQL 에서 쓸 수 없어 제안하지 않는다)
            for m in &p.members {
                if let Some(rank) = matches_prefix(m, &cur.prefix) {
                    push(
                        Suggestion {
                            label: m.clone(),
                            kind: CompletionKind::Function,
                            detail: Some(format!("PACKAGE · {}", p.name)),
                            insert_text: Some(ident_for(ctx.kind, m)),
                            sort: format!("0{rank}{}", m.to_lowercase()),
                            note: None,
                            keys: None,
                            builtin: false,
                            deprecated: false,
                        },
                        &mut out,
                    );
                }
            }
        } else {
            // 4) 참조되지 않은 테이블명을 직접 한정자로 쓴 경우
            columns_of(ctx.find_tables(None, q), 0, false, &mut out, &mut push);
        }
    } else if info.after_as {
        // `AS` 뒤: 별칭 이름을 짓는 자리
    } else if is_table_context(&cur.before_prefix) {
        // 테이블 자리 (FROM / JOIN / UPDATE / INTO / TABLE 뒤): 테이블·뷰·시노님·스키마만 (키워드 없음)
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
        // 이 문장의 CTE 이름 (커서가 본문 안에 있는 CTE 자신은 빼고)
        for c in &other_ctes {
            if let Some(m) = matches_prefix(&c.name, &cur.prefix) {
                push(
                    Suggestion {
                        label: c.name.clone(),
                        kind: CompletionKind::Table,
                        detail: Some("CTE".to_string()),
                        insert_text: Some(c.name.clone()),
                        sort: format!("0{m}{}", c.name.to_lowercase()),
                        note: None,
                        keys: None,
                        builtin: false,
                        deprecated: false,
                    },
                    &mut out,
                );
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
                            note: None,
                            keys: None,
                            builtin: false,
                            deprecated: false,
                        },
                        &mut out,
                    );
                }
            }
        }
        // 테이블 함수: 글자를 친 뒤에만, 테이블과 스키마 다음에
        if !cur.prefix.is_empty() && matches!(info.clause, Clause::From | Clause::Join) {
            for s in builtin_items(ctx.kind, &cur.prefix, true) {
                push(s, &mut out);
            }
        }
    } else if !info.expects_value && !matches!(info.clause, Clause::Start | Clause::Other) {
        // 식이 끝난 뒤: 그 절 다음에 올 키워드만. 스페이스만 친 자리에서는 띄우지 않는다 (글자를 칠 때 제안)
        if !cur.prefix.is_empty() {
            for s in keyword_suggestions(&next_keywords(ctx.kind, info.clause), &cur.prefix, &info.seen, 0) {
                push(s, &mut out);
            }
        }
    } else if info.in_call && !info.expects_value {
        // `NVL(a |`: 인자가 끝났다. 쉼표나 닫는 괄호가 올 자리라 제안하지 않는다
    } else {
        // 값 자리: 절에 맞춰 컬럼 → 별칭 → 오브젝트 → 함수/키워드
        let clause = info.clause;
        let columns_here = !matches!(clause, Clause::Start | Clause::Values);
        let mut matched: Vec<(&str, &CachedTable)> = Vec::new();
        for r in &refs {
            matched.extend(ctx.find_tables(r.schema.as_deref(), &r.table));
        }
        if columns_here {
            columns_of(matched, 0, true, &mut out, &mut push);
            // 인라인 뷰의 컬럼
            for v in views.iter().copied() {
                for (name, insert, view) in view_columns(v) {
                    if let Some(m) = matches_prefix(&name, &cur.prefix) {
                        push(view_column_item(&name, &insert, &view, 0, m), &mut out);
                    }
                }
            }
            // 아직 FROM 을 쓰지 않아 참조할 테이블을 모를 때만(SELECT 목록) 글자를 친 뒤 캐시된 모든 테이블의 컬럼에서 고른다.
            // FROM 이 있으면(인라인 뷰만 있거나 테이블을 캐시에서 찾지 못해도) 캐시 전체를 제안하지 않는다
            if refs.is_empty() && views.is_empty() && !info.seen.contains("from") && !cur.prefix.is_empty() {
                let all: Vec<(&str, &CachedTable)> = ctx.schemas.iter().flat_map(|(s, e)| e.tables.iter().map(move |t| (s.as_str(), t))).collect();
                columns_of(all, 1, true, &mut out, &mut push);
            }
        }

        // 별칭 (예: `e` → `e.`)
        if columns_here && clause != Clause::Set {
            for r in refs.iter().chain(cte_refs.iter()) {
                if let Some(a) = &r.alias {
                    if let Some(m) = matches_prefix(a, &cur.prefix) {
                        push(
                            Suggestion {
                                label: a.clone(),
                                kind: CompletionKind::Schema,
                                detail: Some(format!("alias · {}", r.table)),
                                insert_text: Some(format!("{a}.")),
                                sort: format!("1{m}{}", a.to_lowercase()),
                                note: None,
                                keys: None,
                                builtin: false,
                                deprecated: false,
                            },
                            &mut out,
                        );
                    }
                }
            }
        }
        if !cur.prefix.is_empty() && !matches!(clause, Clause::Set | Clause::GroupBy | Clause::OrderBy) {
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

        // 내장 함수 (문장 맨 앞 제외)
        if clause != Clause::Start {
            for s in builtin_items(ctx.kind, &cur.prefix, false) {
                push(s, &mut out);
            }
        }
        // 그 자리에 맞는 키워드
        let words: Vec<&'static str> = match clause {
            Clause::Start => STATEMENT_KEYWORDS.to_vec(),
            Clause::Select if info.after_select => vec!["DISTINCT", "CASE"],
            Clause::Select | Clause::GroupBy | Clause::OrderBy | Clause::Set | Clause::Values => vec!["CASE"],
            Clause::Where | Clause::On | Clause::Having => vec!["NOT", "EXISTS", "CASE", "NULL"],
            Clause::Other if info.subquery_or_list => vec!["SELECT"],
            _ => vec![],
        };
        for s in keyword_suggestions(&words, &cur.prefix, &info.seen, 3) {
            push(s, &mut out);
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

    let Some(url) = req.connection_url.as_deref() else {
        let empty = BTreeMap::new();
        let ctx = Context::new(req.kind, &empty, None);
        return Json(build(&ctx, &req.sql, req.offset, limit));
    };

    // 캐시가 비어 있으면 백그라운드 적재를 시작하고, 이번에는 키워드와 내장 함수만 돌려준다
    let default_schema = if req.kind == DatabaseKind::Oracle {
        db_drivers::oracle::parse_oracle_url(url).ok().map(|t| t.user.to_uppercase())
    } else {
        None
    };
    let weights = cache::usage_weights(&state, url);
    let run = |weights: HashMap<String, f64>| {
        cache::with_schemas(&state, req.kind, url, |schemas| {
            let ctx = Context::new(req.kind, schemas, default_schema.clone()).with_weights(weights);
            let out = build(&ctx, &req.sql, req.offset, limit);
            (out, ctx.missing_details.take())
        })
    };
    let (suggestions, missing) = run(weights.clone());
    // 제안한 컬럼의 테이블 중 인덱스 정보가 없는 것: DB 에서 읽기 시작하고 잠깐 기다린다.
    // 늦으면 이번 목록은 인덱스 없이 보내고, 읽기는 계속해 다음 입력의 목록에 반영한다
    let started: Vec<_> = missing.into_iter().take(DETAILS_PER_REQUEST).filter_map(|(schema, name)| start_details(&state, req.kind, url, schema, name)).collect();
    if started.is_empty() {
        return Json(suggestions);
    }
    let _ = tokio::time::timeout(DETAILS_WAIT, futures::future::join_all(started)).await;
    Json(run(weights).0)
}

/// 그 DBMS 의 내장 함수 자료 (글자 색, 설명, 인자 도움말, 사용자 함수 구별에 쓴다).
/// 접속이 없으면(custom) 모든 DBMS 의 이름만
pub async fn builtin_functions(axum::extract::Path(kind): axum::extract::Path<DatabaseKind>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let body = match db_core::builtins_json(kind) {
        Some(json) => std::borrow::Cow::Borrowed(json),
        None => std::borrow::Cow::Owned(all_builtin_names()),
    };
    ([(axum::http::header::CONTENT_TYPE, "application/json; charset=utf-8")], body).into_response()
}

fn all_builtin_names() -> String {
    let kinds = [DatabaseKind::Oracle, DatabaseKind::Mssql, DatabaseKind::Mysql, DatabaseKind::Postgres, DatabaseKind::Sqlite];
    // 이름 → 그 이름이 있는 모든 DBMS 에서 괄호 없이 쓰는지
    let mut names = BTreeMap::new();
    for f in kinds.into_iter().filter_map(db_core::builtins).flat_map(|s| &s.functions).filter(|f| !f.nocall) {
        *names.entry(f.name.as_str()).or_insert(true) &= f.bare;
    }
    let functions: Vec<_> =
        names.into_iter().map(|(name, bare)| serde_json::json!({ "name": name, "kind": "", "bare": bare, "minor": true, "url": "" })).collect();
    serde_json::json!({ "db": "custom", "version": "", "base": "", "functions": functions }).to_string()
}

/// 자동 완성 한 번에 인덱스 정보를 읽기 시작하는 테이블 수
const DETAILS_PER_REQUEST: usize = 4;
/// 자동 완성이 인덱스 정보를 기다리는 시간
const DETAILS_WAIT: std::time::Duration = std::time::Duration::from_millis(400);

/// 지금 읽고 있는 테이블 상세 정보 (접속 URL, 스키마, 이름). 같은 테이블을 겹쳐 읽지 않는다
static DETAILS_INFLIGHT: std::sync::LazyLock<std::sync::Mutex<HashSet<(String, String, String)>>> = std::sync::LazyLock::new(Default::default);

/// 테이블 상세 정보 읽기를 백그라운드로 시작한다 (이미 읽는 중이면 None)
fn start_details(state: &AppState, kind: DatabaseKind, url: &str, schema: String, name: String) -> Option<tokio::task::JoinHandle<()>> {
    let key = (cache::ukey(url), schema.clone(), name.clone());
    if !DETAILS_INFLIGHT.lock().unwrap().insert(key.clone()) {
        return None;
    }
    let (state, url) = (state.clone(), url.to_string());
    Some(tokio::spawn(async move {
        if let Err(e) = crate::describe::table_details(&state, kind, &url, &schema, &name).await {
            tracing::debug!("could not read the indexes of {schema}.{name}: {e}");
        }
        DETAILS_INFLIGHT.lock().unwrap().remove(&key);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{CachedColumn, CachedIndex, TableDetails};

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
                        details: Some(TableDetails {
                            comment: Some("employees".into()),
                            column_comments: vec![],
                            indexes: vec![
                                CachedIndex { name: "PK_EMP".into(), unique: true, columns: vec!["EMP_ID".into()] },
                                CachedIndex { name: "IX_EMP_DEPT".into(), unique: false, columns: vec!["DEPT_ID".into(), "EMP_NAME DESC".into()] },
                            ],
                            loaded_at_ms: 1,
                        }),
                    },
                    CachedTable {
                        name: "SAMPLE_DEPT".into(),
                        schema: "TEST".into(),
                        is_view: false,
                        columns: vec![col("DEPT_ID", "NUMBER(10)", true), col("DEPT_NAME", "VARCHAR2(50)", false)],
                        details: None,
                    },
                ],
                routines: Some(vec![
                    routine("TEST", "CALC_BONUS", true, vec![param("", "NUMBER", "RETURN", false), param("P_EMP_ID", "NUMBER", "IN", false), param("P_RATE", "NUMBER", "IN", true)]),
                    routine("TEST", "RESET_ALL", false, vec![]),
                ]),
                synonyms: Some(vec![]),
                packages: None,
                sequences: Some(vec![seq("TEST", "SEQ_EMP_ID")]),
                loaded_at_ms: 1,
                error: None,
            },
        );
        m.insert(
            "HR".to_string(),
            SchemaEntry {
                tables: vec![
                    CachedTable { name: "EMPLOYEES".into(), schema: "HR".into(), is_view: false, columns: vec![col("EMPLOYEE_ID", "NUMBER", true)], details: None },
                    CachedTable { name: "JOBS".into(), schema: "HR".into(), is_view: false, columns: vec![col("JOB_ID", "VARCHAR2(10)", true)], details: None },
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
                packages: None,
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
        let base = || Context::new(DatabaseKind::Oracle, &schemas, Some("TEST".into()));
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

    fn run(sql_with_cursor: &str) -> Vec<Suggestion> {
        let offset = sql_with_cursor.find('|').expect("cursor marker");
        let sql = sql_with_cursor.replacen('|', "", 1);
        let schemas = schemas();
        let ctx = Context::new(DatabaseKind::Oracle, &schemas, Some("TEST".into()));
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
        // 중간부터: 그대로 포함하면 2, 밑줄을 빼고 포함하면 3 (앞부분 일치보다 아래)
        assert_eq!(matches_prefix("TB_SOM_ABC_HISTORY", "abc_h"), Some(2));
        assert_eq!(matches_prefix("TB_SOM_ABC_HISTORY", "abch"), Some(3));
        assert_eq!(matches_prefix("TB_SOM_ABC_HISTORY", "abcx"), None);
        assert_eq!(matches_prefix("TB_SOM_ABC_HISTORY", "h"), None);
        assert_eq!(labels(&run("SELECT * FROM sampleemp|")), vec!["SAMPLE_EMP"]);
        // 이름 중간부터, 밑줄을 건너뛰어도 테이블/컬럼을 찾는다
        assert_eq!(labels(&run("SELECT * FROM leemp|")), vec!["SAMPLE_EMP"]);
        assert_eq!(run("SELECT pname| FROM sample_emp")[0].label, "EMP_NAME");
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
    fn union_branches_use_their_own_alias() {
        let r = run("SELECT e.emp_id FROM sample_emp e UNION ALL SELECT e.| FROM sample_dept e");
        assert_eq!(labels(&r), vec!["DEPT_ID", "DEPT_NAME"]);
        let r = run("SELECT e.| FROM sample_emp e UNION ALL SELECT e.dept_id FROM sample_dept e");
        assert_eq!(labels(&r), vec!["DEPT_ID", "EMP_ID", "EMP_NAME"]);
        let r = run("SELECT x.k FROM (SELECT e.emp_id k FROM sample_emp e UNION SELECT e.| FROM sample_dept e) x");
        assert_eq!(labels(&r), vec!["DEPT_ID", "DEPT_NAME"]);
    }

    #[test]
    fn cte_star_columns_in_inline_view_function_args_and_outer_apply() {
        // CTE c = a JOIN b, `b.*` 는 b 의 컬럼만. 상관 서브쿼리 안 인라인 뷰의 테이블 함수 인자, OUTER APPLY(UNION) 의 WHERE 에서 바깥 cc 가 보인다
        let q = "WITH c AS (SELECT d.dept_name, e.* FROM sample_dept d JOIN sample_emp e ON e.dept_id = d.dept_id) SELECT CASE WHEN cc.emp_id > 0 THEN (SELECT MAX(x.v) FROM (SELECT t.v FROM TABLE(fn_list(cc.@, 1)) t WHERE t.v > 0) x) END v FROM c cc OUTER APPLY (SELECT d.dept_id FROM sample_dept d WHERE d.dept_id = cc.emp_id UNION ALL SELECT d.dept_id FROM sample_dept d WHERE d.dept_name = cc.#) o";
        let want = vec!["DEPT_ID", "dept_name", "EMP_ID", "EMP_NAME"];
        assert_eq!(labels(&run(&q.replace('@', "|").replace('#', "x"))), want);
        assert_eq!(labels(&run(&q.replace('@', "x").replace('#', "|"))), want);
        // 인라인 뷰를 둔 FROM 의 다른 테이블은 보이지 않는다
        let r = run("SELECT * FROM sample_dept d, (SELECT e.emp_id FROM sample_emp e WHERE d.|) v");
        assert!(labels(&r).is_empty(), "{:?}", labels(&r));
    }

    #[test]
    fn nested_scopes_see_only_their_own_from() {
        // 바깥 FROM: sample_dept d, 인라인 뷰 v. 상관 서브쿼리에서는 안쪽의 같은 별칭(d = sample_emp)이 먼저
        let q = "SELECT d.dept_name FROM sample_dept d, (SELECT e.emp_id, e.dept_id FROM sample_emp e WHERE e.@) v WHERE EXISTS (SELECT 1 FROM sample_emp d WHERE d.#)";
        let run_at = |a: &str, b: &str| run(&q.replace('@', a).replace('#', b));
        // 인라인 뷰 안: 바깥의 d, v 는 보이지 않는다
        assert_eq!(labels(&run_at("|", "emp_id")), vec!["DEPT_ID", "EMP_ID", "EMP_NAME"]);
        assert!(labels(&run(&q.replace("e.@", "d.|").replace('#', "emp_id"))).is_empty());
        // 상관 서브쿼리 안의 d. 는 서브쿼리의 sample_emp
        assert_eq!(labels(&run_at("emp_id", "|")), vec!["DEPT_ID", "EMP_ID", "EMP_NAME"]);
        // CTE 본문 안: 바깥 FROM 의 테이블 컬럼이 섞이지 않는다
        let r = run("WITH c AS (SELECT | FROM sample_emp) SELECT * FROM c, sample_dept x");
        assert!(!labels(&r).contains(&"DEPT_NAME"), "{:?}", labels(&r));
        // 바깥 WHERE 에서는 EXISTS 서브쿼리 안의 테이블이 보이지 않는다
        let r = run("SELECT * FROM sample_dept d WHERE | AND EXISTS (SELECT 1 FROM sample_emp e)");
        assert!(!labels(&r).contains(&"EMP_NAME"), "{:?}", labels(&r));
    }

    #[test]
    fn dots_with_spaces_and_quoted_names() {
        let emp = vec!["DEPT_ID", "EMP_ID", "EMP_NAME"];
        // `.` 앞뒤 공백 (Oracle·MySQL 은 같은 이름으로 본다)
        assert_eq!(labels(&run("SELECT e . | FROM sample_emp e")), emp);
        assert_eq!(labels(&run("SELECT e.| FROM TEST . sample_emp e")), emp);
        assert_eq!(labels(&run("SELECT e.| FROM sample_emp e JOIN TEST . sample_dept d ON 1 = 1")), emp);
        // 따옴표 별칭, 따옴표 테이블 이름
        assert_eq!(labels(&run("SELECT \"e\".| FROM sample_emp \"e\"")), emp);
        assert_eq!(labels(&run("SELECT x.| FROM \"TEST\".\"SAMPLE_EMP\" x")), emp);
        // 따옴표 이름 안의 `.` 은 이름의 일부
        assert_eq!(split_ref("\"my.tbl\""), (None, "my.tbl".to_string()));
        assert_eq!(split_ref("hr . \"a.b\""), (Some("hr".to_string()), "a.b".to_string()));
        assert_eq!(split_ref("[db].[dbo].[t]"), (Some("dbo".to_string()), "t".to_string()));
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

    fn has(r: &[Suggestion], label: &str) -> bool {
        r.iter().any(|s| s.label == label)
    }

    #[test]
    fn column_items_show_primary_key_and_index_positions() {
        let r = run("SELECT e.| FROM sample_emp e");
        let note = |n: &str| r.iter().find(|s| s.label == n).and_then(|s| s.note.clone());
        assert_eq!(note("EMP_ID").as_deref(), Some("PK · IDX PK_EMP#1"));
        // 두 번째 컬럼 (내림차순 표시는 떼고 비교)
        assert_eq!(note("EMP_NAME").as_deref(), Some("IDX IX_EMP_DEPT#2"));
        assert_eq!(note("DEPT_ID").as_deref(), Some("IDX IX_EMP_DEPT#1"));
        // 아이콘·상세용 키 정보: PK 여부와 인덱스(이름, UNIQUE, 컬럼, 순서)
        let keys = |n: &str| r.iter().find(|s| s.label == n).and_then(|s| s.keys.clone()).unwrap();
        let k = keys("EMP_ID");
        assert!(k.pk);
        assert_eq!((k.indexes[0].name.as_str(), k.indexes[0].unique, k.indexes[0].position), ("PK_EMP", true, 1));
        let k = keys("EMP_NAME");
        assert!(!k.pk);
        assert_eq!((k.indexes[0].name.as_str(), k.indexes[0].position, k.indexes[0].columns.len()), ("IX_EMP_DEPT", 2, 2));
        // 인덱스 정보가 없는 테이블: PK 만
        let r = run("SELECT d.| FROM sample_dept d");
        assert_eq!(r.iter().find(|s| s.label == "DEPT_ID").and_then(|s| s.note.as_deref()), Some("PK"));
        assert_eq!(r.iter().find(|s| s.label == "DEPT_NAME").and_then(|s| s.note.as_deref()), None);
        assert_eq!(r.iter().find(|s| s.label == "DEPT_ID").and_then(|s| s.keys.clone()), Some(KeyInfo { pk: true, indexes: vec![] }));
        assert_eq!(r.iter().find(|s| s.label == "DEPT_NAME").and_then(|s| s.keys.clone()), None);
    }

    #[test]
    fn missing_index_details_are_reported_once_per_table() {
        let s = schemas();
        let ctx = Context::new(DatabaseKind::Oracle, &s, Some("TEST".into()));
        let sql = "SELECT e.emp_id, d. FROM sample_emp e JOIN sample_dept d ON d.dept_id = e.dept_id";
        build(&ctx, sql, sql.find("d. ").unwrap() + 2, 100);
        assert_eq!(ctx.missing_details.take(), vec![("TEST".to_string(), "SAMPLE_DEPT".to_string())]);
    }

    #[test]
    fn clause_keywords_follow_the_clause() {
        // 절이 끝난 뒤 스페이스만 쳤으면 띄우지 않는다
        assert!(run("SELECT * FROM sample_emp |").is_empty());
        assert!(run("SELECT * FROM sample_emp WHERE emp_id = 1 |").is_empty());
        // 글자를 치면 그 절 다음에 올 키워드
        let r = run("SELECT * FROM sample_emp w|");
        assert_eq!(r[0].label, "WHERE");
        assert!(!has(&r, "FROM") && !has(&r, "SELECT"));
        let r = run("SELECT * FROM sample_emp e JOIN sample_dept d o|");
        assert_eq!(r[0].label, "ON");
        let r = run("SELECT * FROM sample_emp WHERE emp_id = 1 o|");
        assert_eq!(labels(&r), vec!["OR", "ORDER BY", "OFFSET"]);
        let r = run("SELECT dept_id FROM sample_emp GROUP BY dept_id h|");
        assert_eq!(labels(&r), vec!["HAVING"]);
        let r = run("SELECT * FROM sample_emp ORDER BY emp_id d|");
        assert_eq!(labels(&r), vec!["DESC"]);
        let r = run("UPDATE sample_emp s|");
        assert_eq!(labels(&r), vec!["SET"]);
    }

    #[test]
    fn typed_or_existing_clause_keywords_are_not_offered_again() {
        // 끝까지 친 키워드와 똑같은 제안은 없다
        assert!(!has(&run("SELECT * from|"), "FROM"));
        assert!(!has(&run("SELECT * FROM sample_emp where|"), "WHERE"));
        // 같은 쿼리에 이미 있는 절 (커서 뒤에 있어도)
        let r = run("SELECT * FROM sample_emp WHERE emp_id = 1 AND dept_id = 2 |ORDER BY 1");
        assert!(r.is_empty());
        let r = run("SELECT * FROM sample_emp WHERE emp_id = 1 or| ORDER BY 1");
        assert!(!has(&r, "ORDER BY") && !has(&r, "OR"));
        let r = run("SELECT * FROM sample_emp WHERE emp_id = 1 o| ORDER BY 1");
        assert_eq!(labels(&r), vec!["OR", "OFFSET"]);
        // 서브쿼리는 따로 센다
        let r = run("SELECT * FROM sample_emp WHERE dept_id IN (SELECT dept_id FROM sample_dept w|)");
        assert_eq!(r[0].label, "WHERE");
        // UNION 뒤 쿼리도 따로
        let r = run("SELECT emp_id FROM sample_emp UNION SELECT dept_id f|");
        assert!(has(&r, "FROM"));
    }

    #[test]
    fn value_slots_get_columns_functions_and_fitting_keywords() {
        // SELECT 바로 뒤: 참조 테이블 컬럼, DISTINCT, 함수. FROM/WHERE 같은 절 키워드는 없다
        let r = run("SELECT | FROM sample_emp WHERE emp_id = 1");
        assert_eq!(r[0].label, "DEPT_ID");
        assert!(has(&r, "DISTINCT") && has(&r, "COUNT"));
        assert!(!has(&r, "FROM") && !has(&r, "WHERE") && !has(&r, "SELECT"));
        // 조건 자리: 컬럼 + NOT/EXISTS
        let r = run("SELECT * FROM sample_emp WHERE emp_id = 1 AND |");
        assert_eq!(r[0].label, "DEPT_ID");
        assert!(has(&r, "EXISTS") && !has(&r, "WHERE"));
        // UPDATE ... SET: 그 테이블의 컬럼
        let r = run("UPDATE sample_emp SET |");
        assert_eq!(labels(&r)[..3], ["DEPT_ID", "EMP_ID", "EMP_NAME"]);
        // FROM 앞이라 참조 테이블을 모르면 글자를 친 뒤 캐시된 컬럼에서
        let r = run("SELECT emp_n|");
        assert!(r.iter().any(|s| s.label == "EMP_NAME" && s.kind == CompletionKind::Column));
        assert!(!run("SELECT |").iter().any(|s| s.kind == CompletionKind::Column));
        // 테이블 자리에는 키워드가 없다
        assert!(run("SELECT * FROM |").iter().all(|s| s.kind != CompletionKind::Keyword));
        // AS 뒤(별칭 이름)는 제안하지 않는다
        assert!(run("SELECT emp_id AS |").is_empty());
        // 문장 맨 앞과 서브쿼리 맨 앞
        assert!(has(&run("sel|"), "SELECT"));
        assert!(has(&run("SELECT * FROM sample_emp WHERE EXISTS (|"), "SELECT"));
    }

    #[test]
    fn pseudo_tables_name_the_target() {
        let target = |kind, q: &str, sql: &str| pseudo_table(kind, q, sql, &extract_refs(sql)).map(|r| r.table);
        let upsert = "INSERT INTO emp AS e (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET id = excluded.";
        assert_eq!(target(DatabaseKind::Postgres, "excluded", upsert).as_deref(), Some("emp"));
        assert_eq!(target(DatabaseKind::Mysql, "excluded", upsert), None);
        assert_eq!(target(DatabaseKind::Postgres, "excluded", "INSERT INTO emp SELECT excluded."), None);
        assert_eq!(target(DatabaseKind::Mssql, "inserted", "UPDATE a SET id = 1 OUTPUT inserted. FROM emp a").as_deref(), Some("emp"));
        assert_eq!(target(DatabaseKind::Mssql, "deleted", "DELETE FROM dbo.emp OUTPUT deleted.").as_deref(), Some("emp"));
        assert_eq!(target(DatabaseKind::Mssql, "inserted", "SELECT inserted. FROM emp"), None);
    }

    fn columns(r: &[Suggestion]) -> Vec<&str> {
        r.iter().filter(|s| s.kind == CompletionKind::Column).map(|s| s.label.as_str()).collect()
    }

    #[test]
    fn table_hints_do_not_hide_the_from_tables() {
        // SQL Server: `WITH (NOLOCK)` / `(NOLOCK)` 가 붙어도 FROM 테이블의 컬럼만 (캐시 전체가 아니라)
        for sql in [
            "SELECT * FROM sample_emp WITH (NOLOCK) WHERE |",
            "SELECT * FROM sample_emp e WITH (NOLOCK, INDEX(ix)) WHERE |",
            "SELECT * FROM sample_emp (NOLOCK) WHERE |",
            "SELECT * FROM sample_emp e WITH (NOLOCK) JOIN sample_dept d WITH (NOLOCK) ON d.dept_id = e.dept_id WHERE |",
        ] {
            let r = run(sql);
            assert!(columns(&r).contains(&"EMP_NAME"), "{sql}: {:?}", columns(&r));
            assert!(!columns(&r).contains(&"EMPLOYEE_ID"), "{sql}: other cached tables leaked: {:?}", columns(&r));
        }
        let r = run("SELECT * FROM sample_emp e WITH (NOLOCK) WHERE e.|");
        assert_eq!(columns(&r), vec!["DEPT_ID", "EMP_ID", "EMP_NAME"]);
    }

    #[test]
    fn inline_view_columns_are_suggested() {
        // 별칭 없는 인라인 뷰 (예: select * from (select '1' col1, '2' col2) where col1)
        let r = run("select * from (select '1' col1, '2' col2) where col|");
        assert_eq!(columns(&r), vec!["col1", "col2"]);
        // 별칭, AS, 한정자
        let r = run("select * from (select emp_id AS id, e.emp_name, count(*) cnt from sample_emp e group by emp_id, e.emp_name) v where |");
        assert_eq!(columns(&r)[..3], ["cnt", "emp_name", "id"]);
        let r = run("select * from (select '1' col1, '2' col2) v where v.|");
        assert_eq!(columns(&r), vec!["col1", "col2"]);
        // Oracle: 따옴표 없이 쓴 별칭은 그대로(`"col1"` 로 감싸지 않음), 따옴표 이름은 따옴표째
        assert_eq!(r[0].insert_text.as_deref(), Some("col1"));
        let r = run("select * from (select 1 \"Mixed Col\", 2 Upper_X from dual) v where v.|");
        let ins: Vec<_> = r.iter().map(|s| s.insert_text.as_deref().unwrap_or("")).collect();
        assert_eq!(ins, vec!["\"Mixed Col\"", "Upper_X"]);
        // `*` 는 안쪽 FROM 테이블의 컬럼
        let r = run("select * from (select * from sample_dept) d where d.|");
        assert_eq!(columns(&r), vec!["DEPT_ID", "DEPT_NAME"]);
        // 인라인 뷰만 있는 FROM 에서는 캐시 전체를 제안하지 않는다
        assert!(!columns(&run("select * from (select '1' col1) where e|")).iter().any(|c| c.starts_with("EMP")));
        // FROM 앞(SELECT 목록)에서는 그대로 캐시 전체에서
        assert!(columns(&run("SELECT emp_n|")).contains(&"EMP_NAME"));
        // 커서가 인라인 뷰 안이면 안쪽 FROM 테이블의 컬럼 (바깥에서는 안쪽 테이블 컬럼이 나오지 않는다)
        assert_eq!(columns(&run("select * from (select | from sample_dept) v")), vec!["DEPT_ID", "DEPT_NAME"]);
        assert!(columns(&run("select * from (select dept_id x from sample_dept) v where |")) == vec!["x"]);
    }

    #[test]
    fn cte_columns_are_suggested() {
        // UNION 으로 묶은 CTE: 첫 SELECT 의 이름이 컬럼 (안쪽 테이블 컬럼은 바깥에서 보이지 않는다)
        let cte = "WITH u AS (SELECT e.emp_id AS c1, NVL(e.emp_name, 'x') c2 FROM sample_emp e UNION ALL SELECT d.dept_id, d.dept_name FROM sample_dept d) ";
        assert_eq!(columns(&run(&format!("{cte}SELECT | FROM u"))), vec!["c1", "c2"]);
        assert_eq!(columns(&run(&format!("{cte}SELECT u.| FROM u"))), vec!["c1", "c2"]);
        assert_eq!(columns(&run(&format!("{cte}SELECT x.| FROM u x"))), vec!["c1", "c2"]);
        let r = run(&format!("{cte}SELECT x.c1 FROM u x WHERE c|"));
        assert_eq!(r.iter().find(|s| s.label == "c2").and_then(|s| s.detail.as_deref()), Some("x (CTE)"));
        // 실제 테이블과 섞인 조인: 테이블 컬럼과 CTE 컬럼 모두
        let joined = run(&format!("{cte}SELECT * FROM u JOIN sample_dept d ON d.dept_id = u.c1 WHERE |"));
        let r = columns(&joined);
        assert!(r.contains(&"c1") && r.contains(&"DEPT_NAME") && !r.contains(&"EMP_NAME"), "{r:?}");
        // 컬럼 목록 `u (a, b)`, 앞 CTE 를 쓰는 CTE, 같은 이름의 실제 테이블보다 CTE 가 먼저
        assert_eq!(columns(&run("WITH u (a, b) AS (SELECT emp_id, emp_name FROM sample_emp) SELECT u.| FROM u")), vec!["a", "b"]);
        assert_eq!(columns(&run(&format!("{cte}, v AS (SELECT c1 AS k FROM u) SELECT v.| FROM v"))), vec!["k"]);
        assert_eq!(columns(&run("WITH sample_dept AS (SELECT 1 AS z FROM dual) SELECT sample_dept.| FROM sample_dept")), vec!["z"]);
        // 커서가 CTE 본문 안이면 그 안의 테이블 컬럼, 앞 CTE 의 컬럼
        assert_eq!(columns(&run("WITH u AS (SELECT | FROM sample_dept) SELECT * FROM u")), vec!["DEPT_ID", "DEPT_NAME"]);
        assert_eq!(columns(&run(&format!("{cte}, v AS (SELECT u.| FROM u) SELECT * FROM v"))), vec!["c1", "c2"]);
        // FROM 자리에서 CTE 이름 제안
        assert!(labels(&run(&format!("{cte}SELECT * FROM |"))).contains(&"u"));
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

    fn run_kind(kind: DatabaseKind, sql_with_cursor: &str) -> Vec<Suggestion> {
        let offset = sql_with_cursor.find('|').expect("cursor marker");
        let sql = sql_with_cursor.replacen('|', "", 1);
        let schemas = schemas();
        build(&Context::new(kind, &schemas, Some("TEST".into())), &sql, sql[..offset].chars().count(), 300)
    }

    #[test]
    fn builtin_functions_follow_the_database() {
        use DatabaseKind::{Custom, Mssql, Mysql, Oracle, Postgres, Sqlite};
        let find = |kind, sql: &str, name: &str| run_kind(kind, sql).into_iter().find(|s| s.builtin && s.label == name);
        for (kind, prefix, name, insert) in [
            (Oracle, "nv", "NVL", "NVL($0)"),
            (Oracle, "sysd", "SYSDATE", "SYSDATE"),
            (Mssql, "getd", "GETDATE", "GETDATE()"),
            (Mssql, "rowc", "@@ROWCOUNT", "@@ROWCOUNT"),
            (Mysql, "date_f", "DATE_FORMAT", "DATE_FORMAT($0)"),
            (Postgres, "string_a", "STRING_AGG", "STRING_AGG($0)"),
            (Postgres, "current_d", "CURRENT_DATE", "CURRENT_DATE"),
            (Sqlite, "strf", "STRFTIME", "STRFTIME($0)"),
        ] {
            let s = find(kind, &format!("SELECT {prefix}| FROM x"), name).unwrap_or_else(|| panic!("{kind:?} {name}"));
            assert_eq!(s.insert_text.as_deref(), Some(insert));
            assert!(s.detail.is_some_and(|d| d.to_uppercase().contains(name)), "{name}");
        }
        // 다른 DBMS 의 함수는 내지 않는다
        for (kind, prefix, name) in [(Oracle, "now", "NOW"), (Oracle, "substri", "SUBSTRING"), (Mssql, "now", "NOW"), (Sqlite, "now", "NOW"), (Postgres, "getd", "GETDATE")] {
            assert!(find(kind, &format!("SELECT {prefix}| FROM x"), name).is_none(), "{kind:?} {name}");
        }
        // 접속이 없으면 어디서나 쓰는 함수만
        assert!(find(Custom, "SELECT cou| FROM x", "COUNT").is_some());
        assert!(find(Custom, "SELECT nv| FROM x", "NVL").is_none());
    }

    #[test]
    fn builtin_functions_stay_below_columns_and_tables() {
        // 컬럼 → 테이블 → 함수
        let r = run("SELECT emp| FROM sample_emp");
        let at = |f: &dyn Fn(&Suggestion) -> bool| r.iter().position(f);
        let (column, table, function) = (at(&|s| s.kind == CompletionKind::Column), at(&|s| s.kind == CompletionKind::Table), at(&|s| s.builtin));
        assert!(column.is_some() && column < table && table < function, "{column:?} {table:?} {function:?}");
        // 글자를 치기 전에는 자주 쓰는 것만
        let r = run("SELECT | FROM sample_emp");
        assert!(r.iter().any(|s| s.label == "COUNT") && !r.iter().any(|s| s.label == "ACOS"));
        // 폐기된 함수는 표시하고 키워드보다도 뒤로
        let r = run("SELECT ex| FROM sample_emp");
        let old = r.iter().position(|s| s.label == "EXTRACTVALUE").unwrap();
        assert!(r[old].deprecated && r.iter().position(|s| s.label == "EXTRACT").unwrap() < old);
        // 필요한 버전
        assert_eq!(run("SELECT vector_dist| FROM sample_emp")[0].note.as_deref(), Some("≥ 23ai"));
    }

    #[test]
    fn table_functions_in_from() {
        let find = |kind, sql: &str, name: &str| run_kind(kind, sql).iter().any(|s| s.label == name);
        assert!(find(DatabaseKind::Oracle, "SELECT * FROM json_t|", "JSON_TABLE"));
        assert!(find(DatabaseKind::Mssql, "SELECT * FROM a CROSS APPLY string_s|", "STRING_SPLIT") || find(DatabaseKind::Mssql, "SELECT * FROM string_s|", "STRING_SPLIT"));
        assert!(find(DatabaseKind::Postgres, "SELECT * FROM generate_s|", "GENERATE_SERIES"));
        assert!(find(DatabaseKind::Sqlite, "SELECT * FROM t, json_e|", "JSON_EACH"));
        // 값을 돌려주는 함수와, 글자를 치기 전
        assert!(!find(DatabaseKind::Oracle, "SELECT * FROM nv|", "NVL"));
        assert!(run_kind(DatabaseKind::Oracle, "SELECT * FROM |").iter().all(|s| !s.builtin));
        // UPDATE / INSERT 의 대상에는 테이블만
        assert!(run_kind(DatabaseKind::Oracle, "INSERT INTO json|").iter().all(|s| !s.builtin));
    }

    #[test]
    fn later_arguments_of_a_call() {
        // 둘째 인자부터도 첫 인자처럼 컬럼과 함수. 새 문장의 키워드는 아니다
        for sql in ["SELECT NVL(id, |) FROM sample_emp", "SELECT NVL(id, NVL(1, |)) FROM sample_emp", "SELECT * FROM sample_emp WHERE id IN (1, |)"] {
            let r = run(sql);
            assert!(!r.iter().any(|s| s.label == "INSERT INTO"), "{sql}");
            assert!(r.iter().any(|s| s.kind == CompletionKind::Column) && r.iter().any(|s| s.builtin), "{sql} {:?}", labels(&r));
        }
        assert!(run("SELECT NVL(id, subst|) FROM sample_emp").iter().any(|s| s.label == "SUBSTR"));
        // 인자가 끝난 자리
        assert!(run("SELECT NVL(id |) FROM sample_emp").is_empty());
        // 서브쿼리와 CTE 뒤는 전과 같이 문장 키워드
        assert!(run("SELECT * FROM (WITH x AS (SELECT 1 FROM dual) |)").iter().any(|s| s.label == "SELECT"));
        assert!(run("SELECT * FROM (|)").iter().any(|s| s.label == "SELECT"));
    }

    #[test]
    fn names_for_unknown_database_cover_every_list() {
        let v: serde_json::Value = serde_json::from_str(&all_builtin_names()).unwrap();
        let names: HashSet<&str> = v["functions"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
        for n in ["NVL", "GETDATE", "GROUP_CONCAT", "GENERATE_SERIES", "JSON_EXTRACT"] {
            assert!(names.contains(n), "{n}");
        }
    }
}
