//! SQL 구문/의미 검사. 에디터에 붉은 구불선으로 표시할 마커(라인/컬럼 범위)를 만든다.
//!
//! 1) sqlparser 로 구문 오류(위치에 맞지 않는 키워드 등)를 탐지
//! 2) 구문 오류가 있으면 키워드 오타("FORM" → FROM)를 별도 탐지
//! 3) 구문이 정상이면 스키마(테이블/컬럼) 존재 여부를 검증
//! 4) (선택) SQL Server: SELECT 의 테이블에 `WITH (NOLOCK)` 이 없으면 경고 (노란 구불선)

use serde::Serialize;
use sqlparser::ast::{
    Expr, Ident, ObjectName, Query, SelectItem, SetExpr, Statement, TableFactor, Visit, Visitor,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::keywords::ALL_KEYWORDS;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Token, Tokenizer};
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use db_core::DatabaseKind;

/// 테이블명(소문자) → 컬럼명 목록(소문자)
pub type Schema = HashMap<String, HashSet<String>>;

#[derive(Debug, Clone, Serialize)]
pub struct Marker {
    pub line: u64,
    pub start_col: u64,
    /// exclusive
    pub end_col: u64,
    pub message: String,
    /// "warning" 이면 경고(노란 구불선). 없으면 오류
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<&'static str>,
}

/// 기본 검사(구문/스키마) 외에 켜는 검사
#[derive(Debug, Clone, Copy, Default)]
pub struct Checks {
    /// SQL Server: SELECT 의 테이블에 WITH (NOLOCK) 이 없으면 경고
    pub nolock: bool,
}

const KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "GROUP", "ORDER", "HAVING", "LIMIT", "OFFSET", "JOIN", "INNER",
    "LEFT", "RIGHT", "OUTER", "CROSS", "UNION", "DISTINCT", "INSERT", "INTO", "VALUES", "UPDATE",
    "DELETE", "CREATE", "TABLE", "BETWEEN", "LIKE", "NULL", "EXISTS", "WITH",
];

pub fn dialect_for(kind: DatabaseKind) -> Box<dyn Dialect> {
    match kind {
        DatabaseKind::Sqlite => Box::new(SQLiteDialect {}),
        DatabaseKind::Postgres => Box::new(PostgreSqlDialect {}),
        DatabaseKind::Mysql => Box::new(MySqlDialect {}),
        DatabaseKind::Mssql => Box::new(MsSqlDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

pub fn validate(sql: &str, kind: DatabaseKind, schema: Option<&Schema>) -> Vec<Marker> {
    validate_with(sql, kind, schema, Checks::default())
}

pub fn validate_with(sql: &str, kind: DatabaseKind, schema: Option<&Schema>, checks: Checks) -> Vec<Marker> {
    if sql.trim().is_empty() {
        return vec![];
    }
    // PL/SQL(프로시저/함수 정의, 익명 블록)은 SQL 파서가 이해하지 못해 잘못된 오류만 표시하므로 검사하지 않는다
    if kind == DatabaseKind::Oracle && contains_plsql(sql) {
        return vec![];
    }
    let dialect = dialect_for(kind);
    // SQL 파서가 모르는 시퀀스 DDL 은 공백으로 지우고 나머지 문장만 검사한다 (줄/칸 위치는 그대로)
    let masked = mask_sequence_ddl(sql, dialect.as_ref());
    let sql = masked.as_deref().unwrap_or(sql);
    // Oracle 외부 조인 표시 `(+)` 도 파서가 모르므로 지운다 (`a.id = b.id(+)` → `a.id = b.id   `)
    let outer = if kind == DatabaseKind::Oracle { mask_outer_join(sql, dialect.as_ref()) } else { None };
    let sql = outer.as_deref().unwrap_or(sql);
    if sql.trim().is_empty() {
        return vec![];
    }

    match Parser::parse_sql(dialect.as_ref(), sql) {
        Ok(statements) => {
            let mut markers = match schema {
                Some(schema) => check_schema(&statements, schema, kind),
                None => vec![],
            };
            if checks.nolock && kind == DatabaseKind::Mssql {
                markers.extend(nolock_markers(&statements));
            }
            markers
        }
        Err(err) => syntax_markers(sql, dialect.as_ref(), &err.to_string(), schema),
    }
}

// ---------------------------------------------------------------- SQL Server NOLOCK 경고

/// NOLOCK 과 같은 효과의 힌트 (READUNCOMMITTED 는 NOLOCK 과 같다)
const NOLOCK_HINTS: &[&str] = &["nolock", "readuncommitted"];

/// SELECT(서브쿼리·CTE 본문·INSERT ... SELECT 의 원본 포함) 안의 테이블 참조마다 NOLOCK 힌트가 있는지 본다.
/// CTE 이름, 테이블 변수(@t), 임시 테이블(#t), 파생 테이블·테이블 함수는 건너뛴다. INSERT/UPDATE/DELETE 의 대상은 보지 않는다.
#[derive(Default)]
struct NolockCheck {
    /// 지금 SELECT(쿼리) 안인지 (중첩 깊이)
    depth: usize,
    ctes: HashSet<String>,
    found: Vec<ObjectName>,
}

impl Visitor for NolockCheck {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        self.depth += 1;
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                self.ctes.insert(cte.alias.name.value.to_lowercase());
            }
        }
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _query: &Query) -> ControlFlow<()> {
        self.depth -= 1;
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, tf: &TableFactor) -> ControlFlow<()> {
        let TableFactor::Table { name, with_hints, args, .. } = tf else { return ControlFlow::Continue(()) };
        if self.depth == 0 {
            return ControlFlow::Continue(());
        }
        let Some(id) = last_ident(name) else { return ControlFlow::Continue(()) };
        let lower = id.value.to_lowercase();
        if lower.starts_with('#') || lower.starts_with('@') || (name.0.len() == 1 && self.ctes.contains(&lower)) {
            return ControlFlow::Continue(());
        }
        let is_hint = |e: &Expr| matches!(e, Expr::Identifier(h) if NOLOCK_HINTS.contains(&h.value.to_lowercase().as_str()));
        // `t WITH (NOLOCK)` 또는 예전 문법 `t (NOLOCK)`
        let hinted = with_hints.iter().any(is_hint)
            || args.as_ref().is_some_and(|a| {
                a.args.iter().any(|arg| {
                    matches!(arg, sqlparser::ast::FunctionArg::Unnamed(sqlparser::ast::FunctionArgExpr::Expr(e)) if is_hint(e))
                })
            });
        // 진짜 테이블 함수(인자가 힌트가 아닌 것)는 건너뛴다
        let table_function = args.as_ref().is_some_and(|a| !a.args.is_empty()) && !hinted;
        if !hinted && !table_function {
            self.found.push(name.clone());
        }
        ControlFlow::Continue(())
    }
}

fn nolock_markers(statements: &[Statement]) -> Vec<Marker> {
    let mut markers = Vec::new();
    for stmt in statements {
        let mut c = NolockCheck::default();
        let _ = stmt.visit(&mut c);
        for name in &c.found {
            let (Some(first), Some(last)) = (name.0.first().and_then(|p| p.as_ident()), last_ident(name)) else { continue };
            if first.span.start.line == 0 {
                continue;
            }
            // 한 줄에 있으면 schema.table 전체에, 아니면 테이블 이름에 표시
            let start = if first.span.start.line == last.span.start.line { first.span.start.column } else { last.span.start.column };
            markers.push(Marker {
                line: last.span.start.line,
                start_col: start,
                end_col: last.span.end.column,
                message: format!("SELECT reads '{name}' without WITH (NOLOCK)"),
                severity: Some("warning"),
            });
        }
    }
    markers
}

/// 어느 줄이든 PL/SQL 단위 정의(`CREATE ... PROCEDURE` 등)나 `DECLARE` / `BEGIN` 블록으로 시작하는지
fn contains_plsql(sql: &str) -> bool {
    let re = regex::Regex::new(
        r"(?im)^\s*(create\s+(or\s+replace\s+)?((non)?editionable\s+)?(procedure|function|package|trigger|type|library)\b|declare\b|begin\b)",
    )
    .expect("valid regex");
    re.is_match(sql)
}

// ---------------------------------------------------------------- 시퀀스 DDL

/// `ALTER SEQUENCE` / `CREATE [OR REPLACE] SEQUENCE` 문을 공백으로 바꾼 SQL. 해당 문장이 없으면 None.
///
/// sqlparser 는 ALTER SEQUENCE 를 지원하지 않고, CREATE SEQUENCE 의 DB 고유 옵션(Oracle NOCACHE/NOORDER 등)도
/// 모르므로 정상 문장을 오류로 표시한다. 문장 끝 `;` 까지 지우고 줄바꿈은 남겨 다른 문장의 마커 위치를 지킨다.
/// (DROP SEQUENCE 와 `SEQ.NEXTVAL` 은 파서가 이해하므로 그대로 검사한다)
fn mask_sequence_ddl(sql: &str, dialect: &dyn Dialect) -> Option<String> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    // 지울 문장의 (시작 위치, 끝 위치(exclusive))
    let mut ranges: Vec<((u64, u64), (u64, u64))> = Vec::new();
    let mut start: Option<(u64, u64)> = None;
    let mut words: Vec<String> = Vec::new();
    let mut last_end = (1, 1);
    let close = |start: &mut Option<(u64, u64)>, words: &mut Vec<String>, end: (u64, u64), ranges: &mut Vec<_>| {
        let w: Vec<&str> = words.iter().map(String::as_str).collect();
        let is_seq = matches!(w.as_slice(), ["ALTER", "SEQUENCE", ..] | ["CREATE", "SEQUENCE", ..] | ["CREATE", "OR", "REPLACE", "SEQUENCE", ..]);
        if let (true, Some(s)) = (is_seq, *start) {
            ranges.push((s, end));
        }
        *start = None;
        words.clear();
    };
    for t in &tokens {
        let (from, to) = ((t.span.start.line, t.span.start.column), (t.span.end.line, t.span.end.column));
        match &t.token {
            Token::Whitespace(_) => continue,
            Token::SemiColon => {
                // `;` 까지 지운다 (빈 문장 `;;` 이 남지 않게)
                close(&mut start, &mut words, to, &mut ranges);
                continue;
            }
            Token::Word(w) if words.len() < 4 => words.push(w.value.to_uppercase()),
            _ => {}
        }
        start.get_or_insert(from);
        last_end = to;
    }
    close(&mut start, &mut words, last_end, &mut ranges);
    blank_ranges(sql, &ranges)
}

/// Oracle 외부 조인 표시 `(+)` 를 공백으로 바꾼 SQL. 없으면 None (문자열·주석 안의 `(+)` 는 그대로)
fn mask_outer_join(sql: &str, dialect: &dyn Dialect) -> Option<String> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    let solid: Vec<_> = tokens.iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    let ranges: Vec<TextRange> = solid
        .windows(3)
        .filter(|w| matches!((&w[0].token, &w[1].token, &w[2].token), (Token::LParen, Token::Plus, Token::RParen)))
        .map(|w| ((w[0].span.start.line, w[0].span.start.column), (w[2].span.end.line, w[2].span.end.column)))
        .collect();
    blank_ranges(sql, &ranges)
}

/// 문서 안의 범위: ((시작 줄, 시작 칸), (끝 줄, 끝 칸 exclusive)). 줄·칸은 1부터
type TextRange = ((u64, u64), (u64, u64));

/// [시작, 끝) 범위의 글자를 공백으로 바꾼 SQL (줄바꿈은 남겨 다른 문장의 마커 위치를 지킨다). 범위가 없으면 None
fn blank_ranges(sql: &str, ranges: &[TextRange]) -> Option<String> {
    if ranges.is_empty() {
        return None;
    }
    // (줄, 칸) 은 1부터, 끝은 다음 글자 위치(exclusive)
    let mut out = String::with_capacity(sql.len());
    let (mut line, mut col) = (1u64, 1u64);
    for c in sql.chars() {
        let inside = ranges.iter().any(|&(s, e)| (line, col) >= s && (line, col) < e);
        out.push(if inside && c != '\n' && c != '\r' { ' ' } else { c });
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- 구문 오류

fn syntax_markers(
    sql: &str,
    dialect: &dyn Dialect,
    err_msg: &str,
    schema: Option<&Schema>,
) -> Vec<Marker> {
    // 1) 키워드 오타 우선 탐지
    let typos = keyword_typos(sql, dialect, schema);
    if !typos.is_empty() {
        return typos;
    }

    // 2) 일반 구문 오류: "... at Line: 1, Column: 5".
    // 문장이 덜 끝난 경우(`found: EOF`)는 위치가 없다: 문서 처음이 아니라 마지막 단어에 표시한다
    let (start, end, line) = match parse_location(err_msg) {
        Some((line, col)) => {
            let (s, e) = word_range_at(sql, line, col);
            (s, e, line)
        }
        None => last_word_range(sql),
    };
    let message = err_msg
        .trim_start_matches("sql parser error: ")
        .split(" at Line:")
        .next()
        .unwrap_or(err_msg)
        .to_string();
    vec![Marker { line, start_col: start, end_col: end, message, severity: None }]
}

/// 문서의 마지막 단어(공백·`;` 제외 마지막 글자가 속한 단어) 범위 (start, end, line). 내용이 없으면 1행 1칸
fn last_word_range(sql: &str) -> (u64, u64, u64) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    for (idx, text) in sql.lines().enumerate().collect::<Vec<_>>().into_iter().rev() {
        let chars: Vec<char> = text.chars().collect();
        let Some(last) = chars.iter().rposition(|c| !c.is_whitespace() && *c != ';') else { continue };
        let mut first = last;
        if is_word(chars[last]) {
            while first > 0 && is_word(chars[first - 1]) {
                first -= 1;
            }
        }
        return (first as u64 + 1, last as u64 + 2, idx as u64 + 1);
    }
    (1, 2, 1)
}

fn parse_location(msg: &str) -> Option<(u64, u64)> {
    let re = regex::Regex::new(r"Line: (\d+), Column: (\d+)").ok()?;
    let caps = re.captures(msg)?;
    Some((caps[1].parse().ok()?, caps[2].parse().ok()?))
}

/// (line, col) 위치의 단어 범위를 [start, end) 로 반환. 단어가 아니면 1글자.
fn word_range_at(sql: &str, line: u64, col: u64) -> (u64, u64) {
    let text = sql.lines().nth(line.saturating_sub(1) as usize).unwrap_or("");
    let chars: Vec<char> = text.chars().collect();
    let start = (col.saturating_sub(1)) as usize;
    if start >= chars.len() {
        return (col.max(1), col.max(1) + 1);
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut end = start;
    if is_word(chars[start]) {
        while end < chars.len() && is_word(chars[end]) {
            end += 1;
        }
    } else {
        end += 1;
    }
    (start as u64 + 1, end as u64 + 1)
}

fn keyword_typos(sql: &str, dialect: &dyn Dialect, schema: Option<&Schema>) -> Vec<Marker> {
    let Ok(tokens) = Tokenizer::new(dialect, sql).tokenize_with_location() else {
        return vec![];
    };

    let known: HashSet<String> = schema
        .map(|s| {
            s.iter()
                .flat_map(|(t, cols)| std::iter::once(t.clone()).chain(cols.iter().cloned()))
                .collect()
        })
        .unwrap_or_default();

    // 별칭/이름으로 쓰인 단어는 오타가 아니다: 문장 어디서든 `이름.` 한정자로 쓰였거나 `AS` 뒤에 온 단어
    // (`FROM EMP P_FORM ... P_FORM.ID` 의 P_FORM)
    let solid: Vec<&Token> = tokens.iter().map(|t| &t.token).filter(|t| !matches!(t, Token::Whitespace(_))).collect();
    let mut names: HashSet<String> = HashSet::new();
    for (i, t) in solid.iter().enumerate() {
        if let Token::Word(w) = t {
            let qualifier = matches!(solid.get(i + 1), Some(Token::Period));
            let after_as = i > 0 && matches!(solid[i - 1], Token::Word(p) if p.value.eq_ignore_ascii_case("as"));
            if qualifier || after_as {
                names.insert(w.value.to_lowercase());
            }
        }
    }

    let mut out = Vec::new();
    let mut prev_is_dot = false;
    for tok in &tokens {
        let is_dot = matches!(tok.token, Token::Period);
        if let Token::Word(w) = &tok.token {
            // 키워드는 영문자만으로 이뤄진다: 밑줄·숫자·$·# 가 든 단어(P_FROM, TBL2)는 이름이지 키워드 오타가 아니다
            let letters_only = w.value.chars().all(|c| c.is_ascii_alphabetic());
            if w.quote_style.is_none() && !prev_is_dot && w.value.len() >= 3 && letters_only && !names.contains(&w.value.to_lowercase()) {
                let upper = w.value.to_uppercase();
                let lower = w.value.to_lowercase();
                // NULLS, ROWS 처럼 sqlparser 가 아는 SQL 키워드는 오타가 아니다
                let is_sql_keyword = ALL_KEYWORDS.binary_search(&upper.as_str()).is_ok();
                if !KEYWORDS.contains(&upper.as_str()) && !is_sql_keyword && !known.contains(&lower) {
                    let max_dist = if w.value.len() <= 4 { 1 } else { 2 };
                    let best = KEYWORDS
                        .iter()
                        .map(|k| (*k, levenshtein(&upper, k)))
                        .filter(|(_, d)| *d > 0 && *d <= max_dist)
                        .min_by_key(|(_, d)| *d);
                    if let Some((kw, _)) = best {
                        out.push(Marker {
                            line: tok.span.start.line,
                            start_col: tok.span.start.column,
                            end_col: tok.span.end.column,
                            message: format!("Unknown keyword '{}'. Did you mean {}?", w.value, kw),
                            severity: None,
                        });
                    }
                }
            }
        }
        if !matches!(tok.token, Token::Whitespace(_)) {
            prev_is_dot = is_dot;
        }
    }
    out
}

/// 인접 문자 전치(FORM ↔ FROM)를 1회로 치는 편집 거리 (optimal string alignment)
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

// ---------------------------------------------------------------- 스키마 검증

/// MSSQL 테이블 힌트 이름 (`t (NOLOCK)` 처럼 WITH 없이 쓰면 파서가 테이블 함수 인자로 읽는다)
const MSSQL_TABLE_HINTS: &[&str] = &[
    "nolock", "readuncommitted", "readcommitted", "readcommittedlock", "readpast", "repeatableread", "serializable",
    "holdlock", "rowlock", "paglock", "tablock", "tablockx", "updlock", "xlock", "nowait", "noexpand", "forceseek",
    "forcescan", "keepidentity", "keepdefaults", "ignore_constraints", "ignore_triggers", "snapshot",
];

/// 식 안의 식별자 위치를 모은다 (테이블 힌트 안의 이름은 컬럼이 아니다)
struct HintIdents<'a>(&'a mut HashSet<(u64, u64)>);

impl Visitor for HintIdents<'_> {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match expr {
            Expr::Identifier(id) => {
                self.0.insert(span_key(id));
            }
            Expr::CompoundIdentifier(ids) => {
                if let Some(id) = ids.first() {
                    self.0.insert(span_key(id));
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// 소스 위치 (줄, 열)
type Pos = (u64, u64);

fn span_key(id: &Ident) -> (u64, u64) {
    (id.span.start.line, id.span.start.column)
}

/// 쿼리(최상위 문장, 서브쿼리, 인라인 뷰, CTE 본문) 하나의 FROM 범위
#[derive(Default)]
struct Frame {
    /// 바깥 쿼리 (상관 서브쿼리의 이름은 바깥 범위에서도 찾는다)
    parent: Option<usize>,
    /// (별칭 또는 테이블 이름, Some(테이블)) — 실제 테이블. None 이면 인라인 뷰·테이블 함수 (컬럼을 모름)
    scope: Vec<(String, Option<String>)>,
    /// 인라인 뷰/테이블 함수 등 컬럼을 알 수 없는 소스가 있는지
    unresolved: bool,
    /// 별칭 없이 쓴, 컬럼을 알 수 없는 소스가 있는지 (어떤 한정자가 그 소스를 가리킬지 모른다)
    opaque: bool,
}

struct Collector {
    /// 테이블 힌트(`WITH (NOLOCK, INDEX(ix))`) 안 식별자의 위치: 컬럼 검사에서 뺀다
    hint_idents: HashSet<(u64, u64)>,
    /// 쿼리 내 CTE 이름
    ctes: HashSet<String>,
    /// SELECT 별칭 (ORDER BY 등에서 참조 가능)
    select_aliases: HashSet<String>,
    /// 쿼리별 범위 (0 = 문장)
    frames: Vec<Frame>,
    /// 지금 방문 중인 쿼리 (frames 의 인덱스)
    stack: Vec<usize>,
    tables: Vec<ObjectName>,
    /// FROM 의 테이블 함수 이름 위치: 없는 테이블로 보지 않는다
    function_names: HashSet<(u64, u64)>,
    /// 식별자와 그 식별자가 나온 쿼리
    idents: Vec<(Vec<Ident>, usize)>,
    /// 집합 연산(UNION 등) 쿼리의 가지: 쿼리 frame -> (가지 시작 위치, 가지 frame).
    /// 가지마다 FROM 범위가 따로라 같은 별칭을 다른 테이블에 써도 섞이지 않는다
    branches: HashMap<usize, Vec<(Pos, usize)>>,
    /// 집합 연산 쿼리의 ORDER BY 식별자 위치 -> 쿼리 frame (마지막 가지가 아니라 결과 전체를 가리킨다)
    order_idents: HashMap<(u64, u64), usize>,
    /// CTE 본문의 시작 위치: 본문에서는 문장의 FROM 이 보이지 않는다
    isolated: HashSet<(u64, u64)>,
    /// LATERAL/APPLY 가 아닌 인라인 뷰 본문의 시작 위치: 같은 FROM 의 다른 테이블은 보이지 않지만,
    /// 그 FROM 을 가진 쿼리가 상관 서브쿼리면 더 바깥 쿼리의 별칭은 보인다
    /// (`SELECT (SELECT .. FROM (SELECT .. FROM fn(o.x)) v) FROM outer_t o` 의 o)
    derived: HashSet<(u64, u64)>,
    /// CROSS/OUTER APPLY 의 인라인 뷰 본문 시작 위치 (바깥 FROM 이 보인다)
    applied: HashSet<(u64, u64)>,
}

impl Default for Collector {
    fn default() -> Self {
        Collector {
            hint_idents: HashSet::new(),
            ctes: HashSet::new(),
            select_aliases: HashSet::new(),
            frames: vec![Frame::default()],
            stack: vec![0],
            tables: Vec::new(),
            function_names: HashSet::new(),
            idents: Vec::new(),
            branches: HashMap::new(),
            order_idents: HashMap::new(),
            isolated: HashSet::new(),
            derived: HashSet::new(),
            applied: HashSet::new(),
        }
    }
}

impl Collector {
    /// 위치 pos 가 속한 지금 쿼리의 범위 (집합 연산이면 그 위치의 가지)
    fn current(&self, pos: Option<(u64, u64)>) -> usize {
        let q = *self.stack.last().unwrap_or(&0);
        if let Some(f) = pos.and_then(|p| self.order_idents.get(&p)) {
            return *f;
        }
        let (Some(pos), Some(branches)) = (pos.filter(|p| p.0 > 0), self.branches.get(&q)) else { return q };
        branches.iter().rev().find(|(start, _)| *start <= pos).map(|(_, f)| *f).unwrap_or(q)
    }

    fn frame_at(&mut self, pos: Option<(u64, u64)>) -> &mut Frame {
        let i = self.current(pos);
        &mut self.frames[i]
    }

    /// 쿼리 f 에서 보이는 범위 (자기 범위부터 바깥 쪽으로)
    fn chain(&self, f: usize) -> Vec<usize> {
        let mut out = vec![f];
        let mut cur = f;
        while let Some(p) = self.frames[cur].parent {
            out.push(p);
            cur = p;
        }
        out
    }
}

fn last_ident(name: &ObjectName) -> Option<&Ident> {
    name.0.last().and_then(|p| p.as_ident())
}

impl Visitor for Collector {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                self.ctes.insert(cte.alias.name.value.to_lowercase());
                // CTE 본문에서는 바깥 쿼리의 FROM 이 보이지 않는다
                if let Some(p) = body_start(&cte.query.body) {
                    self.isolated.insert(p);
                }
            }
        }
        collect_aliases(&query.body, &mut self.select_aliases);
        collect_applied(&query.body, &mut self.applied);
        // 서브쿼리·인라인 뷰마다 별칭 범위를 따로 둔다 (같은 별칭을 안팎에서 써도 섞이지 않게).
        // 상관 서브쿼리는 바깥 범위도 보지만, CTE 본문은 바깥 FROM 을 보지 않고 인라인 뷰는 자기를 둔 FROM 을 건너뛴다
        let start = body_start(&query.body);
        let known = start.filter(|p| p.0 > 0 && !self.applied.contains(p));
        let parent = if known.is_some_and(|p| self.isolated.contains(&p)) {
            None
        } else if known.is_some_and(|p| self.derived.contains(&p)) {
            self.frames[self.current(start)].parent
        } else {
            Some(self.current(start))
        };
        self.frames.push(Frame { parent, ..Frame::default() });
        let q = self.frames.len() - 1;
        self.stack.push(q);
        // UNION / INTERSECT / EXCEPT: SELECT 가지마다 범위를 따로 둔다
        // (`SELECT a.x FROM t1 a UNION ALL SELECT a.y FROM t2 a` 의 두 번째 a 는 t2)
        if matches!(*query.body, SetExpr::SetOperation { .. }) {
            let mut starts = Vec::new();
            leaf_starts(&query.body, &mut starts);
            let mut branches = Vec::new();
            for (start, select) in starts {
                let f = if select {
                    self.frames.push(Frame { parent: Some(q), ..Frame::default() });
                    self.frames.len() - 1
                } else {
                    q
                };
                branches.push((start, f));
            }
            branches.sort_by_key(|(s, _)| *s);
            self.branches.insert(q, branches);
            if let Some(order_by) = &query.order_by {
                let mut ids = HashSet::new();
                let _ = order_by.visit(&mut HintIdents(&mut ids));
                self.order_idents.extend(ids.into_iter().map(|p| (p, q)));
            }
        }
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _query: &Query) -> ControlFlow<()> {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, tf: &TableFactor) -> ControlFlow<()> {
        match tf {
            TableFactor::Table { name, alias, with_hints, args, .. } => {
                for h in with_hints {
                    let _ = h.visit(&mut HintIdents(&mut self.hint_idents));
                }
                // `t (NOLOCK)`: 인자가 힌트 이름 하나뿐인 경우만 (진짜 테이블 함수 인자는 그대로 검사)
                if let Some(a) = args {
                    for arg in &a.args {
                        if let sqlparser::ast::FunctionArg::Unnamed(sqlparser::ast::FunctionArgExpr::Expr(Expr::Identifier(id))) = arg {
                            if MSSQL_TABLE_HINTS.contains(&id.value.to_lowercase().as_str()) {
                                self.hint_idents.insert(span_key(id));
                            }
                        }
                    }
                }
                // 인자가 힌트뿐이 아니면 테이블 반환 함수 (`FROM my_func(1) f`, `generate_series(1, 3)`, `dbo.fn(x)`):
                // 없는 테이블로 보지 않고, 별칭의 컬럼은 검사하지 않는다
                let is_hint = |arg: &sqlparser::ast::FunctionArg| {
                    matches!(arg, sqlparser::ast::FunctionArg::Unnamed(sqlparser::ast::FunctionArgExpr::Expr(Expr::Identifier(id)))
                        if MSSQL_TABLE_HINTS.contains(&id.value.to_lowercase().as_str()))
                };
                let function = args.as_ref().is_some_and(|a| a.args.is_empty() || !a.args.iter().all(is_hint));
                if let Some(id) = last_ident(name) {
                    let pos = Some(span_key(id));
                    let table = id.value.to_lowercase();
                    let key = alias
                        .as_ref()
                        .map(|a| a.name.value.to_lowercase())
                        .unwrap_or_else(|| table.clone());
                    // CTE 를 가리키는 이름(스키마 없이 쓴 이름)은 같은 이름의 실제 테이블이 있어도 CTE 다:
                    // CTE 의 컬럼은 정의(첫 SELECT 의 컬럼 이름)에서 정해지므로 검사하지 않는다
                    let cte = name.0.len() == 1 && self.ctes.contains(&table);
                    if function || cte {
                        if function {
                            self.function_names.insert(span_key(id));
                        }
                        let frame = self.frame_at(pos);
                        frame.unresolved = true;
                        frame.scope.push((key, None));
                    } else {
                        self.frame_at(pos).scope.push((key, Some(table)));
                    }
                }
            }
            other => {
                if let TableFactor::Derived { lateral: false, subquery, .. } = other {
                    if let Some(p) = body_start(&subquery.body) {
                        self.derived.insert(p);
                    }
                }
                // 인라인 뷰·테이블 함수의 별칭은 범위에 등록한다 (a.col 의 컬럼은 검사하지 않음)
                let alias = match other {
                    TableFactor::Derived { alias, .. }
                    | TableFactor::TableFunction { alias, .. }
                    | TableFactor::Function { alias, .. }
                    | TableFactor::UNNEST { alias, .. }
                    | TableFactor::JsonTable { alias, .. }
                    | TableFactor::NestedJoin { alias, .. } => alias.as_ref(),
                    _ => None,
                };
                let frame = self.frame_at(alias.map(|a| span_key(&a.name)));
                frame.unresolved = true;
                frame.opaque |= alias.is_none();
                if let Some(a) = alias {
                    frame.scope.push((a.name.value.to_lowercase(), None));
                }
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_relation(&mut self, name: &ObjectName) -> ControlFlow<()> {
        self.tables.push(name.clone());
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match expr {
            Expr::Identifier(id) => self.idents.push((vec![id.clone()], self.current(Some(span_key(id))))),
            Expr::CompoundIdentifier(ids) => {
                let f = self.current(ids.first().map(span_key));
                self.idents.push((ids.clone(), f))
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// 이 쿼리 단계의 CROSS/OUTER APPLY 인라인 뷰 본문 시작 위치
fn collect_applied(body: &SetExpr, out: &mut HashSet<(u64, u64)>) {
    match body {
        SetExpr::Select(sel) => {
            for twj in &sel.from {
                for j in &twj.joins {
                    if matches!(j.join_operator, sqlparser::ast::JoinOperator::CrossApply | sqlparser::ast::JoinOperator::OuterApply) {
                        if let TableFactor::Derived { subquery, .. } = &j.relation {
                            if let Some(p) = body_start(&subquery.body) {
                                out.insert(p);
                            }
                        }
                    }
                }
            }
        }
        SetExpr::SetOperation { left, right, .. } => {
            collect_applied(left, out);
            collect_applied(right, out);
        }
        _ => {}
    }
}

/// 쿼리 본문이 시작하는 위치 (첫 SELECT 키워드)
fn body_start(body: &SetExpr) -> Option<(u64, u64)> {
    match body {
        SetExpr::Select(s) => {
            let p = s.select_token.0.span.start;
            Some((p.line, p.column))
        }
        SetExpr::Query(q) => body_start(&q.body),
        SetExpr::SetOperation { left, .. } => body_start(left),
        _ => None,
    }
}

/// 집합 연산의 가지 시작 위치. true 면 SELECT 가지(자기 FROM 범위를 가짐), false 면 괄호 쿼리 등
fn leaf_starts(body: &SetExpr, out: &mut Vec<((u64, u64), bool)>) {
    match body {
        SetExpr::SetOperation { left, right, .. } => {
            leaf_starts(left, out);
            leaf_starts(right, out);
        }
        SetExpr::Select(_) => {
            if let Some(p) = body_start(body).filter(|p| p.0 > 0) {
                out.push((p, true));
            }
        }
        other => {
            if let Some(p) = body_start(other).filter(|p| p.0 > 0) {
                out.push((p, false));
            }
        }
    }
}

fn collect_aliases(body: &SetExpr, out: &mut HashSet<String>) {
    match body {
        SetExpr::Select(sel) => {
            for item in &sel.projection {
                if let SelectItem::ExprWithAlias { alias, .. } = item {
                    out.insert(alias.value.to_lowercase());
                }
            }
        }
        SetExpr::SetOperation { left, right, .. } => {
            collect_aliases(left, out);
            collect_aliases(right, out);
        }
        _ => {}
    }
}

fn marker_for(id: &Ident, message: String) -> Option<Marker> {
    let s = id.span;
    if s.start.line == 0 {
        return None;
    }
    Some(Marker {
        line: s.start.line,
        start_col: s.start.column,
        end_col: s.end.column,
        message,
        severity: None,
    })
}

const BUILTIN_IDENTS: &[&str] = &[
    "true", "false", "null", "current_date", "current_time", "current_timestamp", "localtime",
    "localtimestamp", "current_user", "session_user", "sysdate", "rowid", "rownum",
];

fn check_schema(statements: &[Statement], schema: &Schema, kind: DatabaseKind) -> Vec<Marker> {
    let mut markers = Vec::new();

    for stmt in statements {
        // DDL 은 새 테이블/컬럼을 만들 수 있으므로 검증 대상에서 제외
        if !matches!(
            stmt,
            Statement::Query(_) | Statement::Insert(_) | Statement::Update { .. } | Statement::Delete(_)
        ) {
            continue;
        }

        let mut c = Collector::default();
        let _ = stmt.visit(&mut c);

        // 1) 존재하지 않는 테이블
        for name in &c.tables {
            let Some(id) = last_ident(name) else { continue };
            let lower = id.value.to_lowercase();
            if c.ctes.contains(&lower) || c.function_names.contains(&span_key(id)) {
                continue;
            }
            // DUAL: Oracle(SYS.DUAL, 공용 시노님)·MySQL 의 한 행짜리 의사 테이블. 스키마 캐시에는 없다
            if lower == "dual" && matches!(kind, DatabaseKind::Oracle | DatabaseKind::Mysql) {
                continue;
            }
            if !schema.contains_key(&lower) {
                if let Some(m) = marker_for(id, format!("Unknown table '{}'", id.value)) {
                    markers.push(m);
                }
            }
        }

        // 2) 존재하지 않는 컬럼: 식별자가 나온 쿼리의 범위부터 바깥 쪽으로 찾는다
        for (ids, frame) in &c.idents {
            let chain = c.chain(*frame);
            let unresolved = chain.iter().any(|&f| c.frames[f].unresolved);
            let opaque = chain.iter().any(|&f| c.frames[f].opaque);
            let known_scope: Vec<&(String, Option<String>)> =
                chain.iter().flat_map(|&f| c.frames[f].scope.iter()).filter(|(_, t)| t.is_some()).collect();
            let Some(last) = ids.last() else { continue };
            if ids.first().is_some_and(|id| c.hint_idents.contains(&span_key(id))) {
                continue;
            }
            // 따옴표 식별자는 문자열 리터럴일 수 있어 제외 (SQLite/MySQL)
            if last.quote_style == Some('"') && matches!(kind, DatabaseKind::Sqlite | DatabaseKind::Mysql) {
                continue;
            }
            let lname = last.value.to_lowercase();
            if BUILTIN_IDENTS.contains(&lname.as_str()) {
                continue;
            }

            if ids.len() == 1 {
                if unresolved || known_scope.is_empty() || c.select_aliases.contains(&lname) {
                    continue;
                }
                let found = known_scope.iter().any(|(_, t)| {
                    t.as_ref()
                        .and_then(|t| schema.get(t))
                        .map(|cols| cols.is_empty() || cols.contains(&lname))
                        .unwrap_or(true) // 스키마에 없는 테이블은 위에서 이미 보고됨
                });
                if !found {
                    if let Some(m) = marker_for(last, format!("Unknown column '{}'", last.value)) {
                        markers.push(m);
                    }
                }
            } else if ids.len() == 2 {
                let qual = ids[0].value.to_lowercase();
                // 가장 안쪽 쿼리의 같은 별칭이 먼저다
                let Some((_, table)) = chain.iter().find_map(|&f| c.frames[f].scope.iter().find(|(k, _)| *k == qual)) else {
                    // 정의되지 않은 별칭/테이블 한정자. 인라인 뷰·CTE 는 별칭으로 범위에 있으므로,
                    // 별칭 없는 소스가 있을 때와 시퀀스(`seq.NEXTVAL`)만 건너뛴다
                    if !opaque && !c.ctes.contains(&qual) && !matches!(lname.as_str(), "nextval" | "currval") {
                        if let Some(m) = marker_for(&ids[0], format!("Unknown table or alias '{}'", ids[0].value)) {
                            markers.push(m);
                        }
                    }
                    continue;
                };
                let Some(table) = table else { continue };
                if let Some(cols) = schema.get(table) {
                    if !cols.is_empty() && !cols.contains(&lname) {
                        if let Some(m) = marker_for(
                            last,
                            format!("Unknown column '{}' in table '{}'", last.value, table),
                        ) {
                            markers.push(m);
                        }
                    }
                }
            }
        }
    }

    // 중복 제거
    let mut seen = HashSet::new();
    markers.retain(|m| seen.insert((m.line, m.start_col, m.end_col)));
    markers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Schema {
        let mut s = Schema::new();
        s.insert(
            "users".into(),
            ["id", "name", "email", "status"].iter().map(|c| c.to_string()).collect(),
        );
        s
    }

    fn msgs(sql: &str) -> Vec<String> {
        validate(sql, DatabaseKind::Sqlite, Some(&schema()))
            .into_iter()
            .map(|m| m.message)
            .collect()
    }

    fn nolock(sql: &str) -> Vec<String> {
        validate_with(sql, DatabaseKind::Mssql, None, Checks { nolock: true })
            .into_iter()
            .map(|m| {
                assert_eq!(m.severity, Some("warning"));
                sql.lines().nth(m.line as usize - 1).unwrap().chars().skip(m.start_col as usize - 1).take((m.end_col - m.start_col) as usize).collect()
            })
            .collect()
    }

    #[test]
    fn nolock_warns_for_each_table_without_the_hint() {
        assert_eq!(nolock("SELECT * FROM dbo.users u JOIN orders o WITH (NOLOCK) ON o.uid = u.id"), ["dbo.users"]);
        assert!(nolock("SELECT * FROM users WITH (NOLOCK)").is_empty());
        assert!(nolock("SELECT * FROM users WITH (READUNCOMMITTED, INDEX(ix))").is_empty());
        assert!(nolock("SELECT * FROM users (NOLOCK)").is_empty(), "legacy hint syntax");
        // 서브쿼리, CTE 본문, INSERT ... SELECT 의 원본도 본다
        assert_eq!(nolock("SELECT * FROM a WITH (NOLOCK) WHERE id IN (SELECT id FROM b)"), ["b"]);
        assert_eq!(nolock("WITH c AS (SELECT * FROM t) SELECT * FROM c"), ["t"]);
        assert_eq!(nolock("INSERT INTO x SELECT * FROM y"), ["y"]);
    }

    #[test]
    fn nolock_skips_temp_tables_variables_targets_and_other_kinds() {
        assert!(nolock("SELECT * FROM #tmp").is_empty());
        assert!(nolock("SELECT * FROM @t").is_empty());
        assert!(nolock("UPDATE t SET a = 1 WHERE id = 2").is_empty());
        assert!(nolock("DELETE FROM t WHERE id = 2").is_empty());
        assert!(nolock("INSERT INTO t (a) VALUES (1)").is_empty());
        assert!(nolock("SELECT 1").is_empty());
        // 옵션이 꺼져 있거나 SQL Server 가 아니면 검사하지 않는다
        assert!(validate("SELECT * FROM users", DatabaseKind::Mssql, None).is_empty());
        assert!(validate_with("SELECT * FROM users", DatabaseKind::Postgres, None, Checks { nolock: true }).is_empty());
    }

    #[test]
    fn mssql_table_hints_are_not_columns() {
        let ms = |sql: &str| validate(sql, DatabaseKind::Mssql, Some(&schema())).into_iter().map(|m| m.message).collect::<Vec<_>>();
        for sql in [
            "SELECT * FROM users WITH (NOLOCK)",
            "SELECT * FROM users u WITH (nolock) WHERE u.id = 1",
            "SELECT * FROM users (NOLOCK)",
            "SELECT * FROM users u WITH (NOLOCK, INDEX(ix_a)) JOIN users v WITH (READPAST) ON u.id = v.id",
            "UPDATE users WITH (ROWLOCK) SET name = 'a' WHERE id = 1",
            "DELETE FROM users WITH (TABLOCK) WHERE id = 1",
        ] {
            assert_eq!(ms(sql), Vec::<String>::new(), "{sql}");
        }
        // 힌트가 있어도 진짜 컬럼 오류는 그대로 잡는다
        assert_eq!(ms("SELECT nme FROM users WITH (NOLOCK)"), vec!["Unknown column 'nme'"]);
        assert_eq!(ms("SELECT * FROM userz WITH (NOLOCK)"), vec!["Unknown table 'userz'"]);
    }

    #[test]
    fn oracle_plsql_is_not_validated() {
        let src = "CREATE OR REPLACE EDITIONABLE FUNCTION \"TEST\".\"F\" (p IN NUMBER) RETURN NUMBER AS\nBEGIN\n  RETURN p;\nEND;\n/\n";
        assert!(validate(src, DatabaseKind::Oracle, None).is_empty());
        assert!(validate("SELECT 1 FROM dual;\nBEGIN\n  NULL;\nEND;\n/", DatabaseKind::Oracle, None).is_empty());
        // 일반 SQL 은 계속 검사
        assert!(!validate("SELEC 1 FROM dual", DatabaseKind::Oracle, None).is_empty());
    }

    #[test]
    fn sequence_ddl_is_not_a_syntax_error() {
        for kind in [DatabaseKind::Oracle, DatabaseKind::Postgres, DatabaseKind::Mssql] {
            for sql in [
                "ALTER SEQUENCE seq_a INCREMENT BY 1",
                "alter sequence hr.seq_a restart start with 100",
                "ALTER SEQUENCE seq_a MAXVALUE 999 CYCLE CACHE 20;",
                "CREATE SEQUENCE seq_a START WITH 1 INCREMENT BY 1 NOCACHE NOORDER",
                "CREATE OR REPLACE SEQUENCE seq_a",
            ] {
                assert!(validate(sql, kind, None).is_empty(), "{kind:?}: {sql}");
            }
        }
    }

    #[test]
    fn statements_around_sequence_ddl_are_still_checked_at_the_same_position() {
        let sql = "SELECT 1 FROM dual;\nALTER SEQUENCE seq_a\n  INCREMENT BY 1;\nSELECT 2 FORM dual";
        let m = validate(sql, DatabaseKind::Oracle, None);
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!((m[0].line, m[0].start_col), (4, 10), "{m:?}");
        assert!(validate("SELECT 1 FROM dual;\nALTER SEQUENCE seq_a INCREMENT BY 1;\nSELECT 2 FROM dual", DatabaseKind::Oracle, None).is_empty());
        // 다른 ALTER 오류와 시퀀스 사용은 그대로 검사한다
        assert!(!validate("ALTER TABLE", DatabaseKind::Oracle, None).is_empty());
        assert!(validate("SELECT seq_a.NEXTVAL FROM dual", DatabaseKind::Oracle, None).is_empty());
        assert!(validate("DROP SEQUENCE seq_a", DatabaseKind::Oracle, None).is_empty());
        // 문자열 안의 ALTER SEQUENCE 는 문장이 아니다
        assert!(!validate("SELECT 'ALTER SEQUENCE x' FORM dual", DatabaseKind::Oracle, None).is_empty());
    }

    #[test]
    fn valid_query_has_no_markers() {
        assert!(msgs("SELECT id, name FROM users u WHERE u.status = 'A' ORDER BY id").is_empty());
    }

    #[test]
    fn keyword_typo() {
        let m = msgs("SELECT id FORM users");
        assert!(m[0].contains("FROM"), "{m:?}");
    }

    #[test]
    fn real_keywords_are_not_typos() {
        // Oracle 외부 조인 (+) 때문에 구문 분석이 실패해도 NULLS 를 NULL 오타로 보지 않는다
        let m = validate(
            "select a from t, u where t.id = u.id(+) order by a desc nulls last",
            DatabaseKind::Oracle,
            None,
        );
        assert!(m.iter().all(|m| !m.message.contains("nulls")), "{m:?}");
    }

    #[test]
    fn aliases_that_look_like_keywords_are_not_typos() {
        // 다른 구문 오류(`= =`)가 있어도 별칭 P_FROM / P_SELECT 를 FROM / SELECT 오타로 보지 않는다
        let m = msgs("SELECT P_FROM.ID, P_SELECT.X FROM EMP P_FROM, DEPT P_SELECT WHERE P_FROM.ID = = 1");
        assert!(m.iter().all(|m| !m.contains("Unknown keyword")), "{m:?}");
        assert!(!m.is_empty(), "the real syntax error is still reported");
        // 한정자로 쓰인 별칭 FORM, AS 뒤 별칭 WHER 도 이름이다
        let m = msgs("SELECT FORM.ID AS WHER FROM EMP FORM WHERE FORM.ID = = 1");
        assert!(m.iter().all(|m| !m.contains("Unknown keyword")), "{m:?}");
        // Oracle 외부 조인 (+) 는 오류가 아니다
        assert!(validate("select a from t, u where t.id = u.id(+) and u.x(+) = 'A';", DatabaseKind::Oracle, None).is_empty());
        assert!(validate("select '(+)' from t -- (+)", DatabaseKind::Oracle, None).is_empty());
        // 덜 끝난 문장의 EOF 오류는 그 문장의 마지막 단어에 표시한다 (문서 첫 칸이 아니라)
        let m = validate("select 1 from p_from where 1=2;
select * from", DatabaseKind::Oracle, None);
        assert_eq!((m[0].line, m[0].start_col, m[0].end_col), (2, 10, 14), "{m:?}");
        // 진짜 오타는 그대로 잡는다
        assert!(msgs("SELECT P_FROM.ID FORM EMP P_FROM")[0].contains("Did you mean FROM"));
        // 에디터는 문서 전체를 검사한다: 다른 문장의 구문 오류 때문에 오류 없는 문장의 테이블 p_from 이 오타로 잡히지 않는다
        for other in ["select * from dual where x = = 1;", "select * from"] {
            let m = validate(&format!("select 1 from p_from where 1=2;
{other}"), DatabaseKind::Oracle, None);
            assert!(m.iter().all(|m| !m.message.contains("p_from")), "{m:?}");
        }
    }

    #[test]
    fn misplaced_keyword() {
        assert!(!msgs("SELECT FROM WHERE users").is_empty());
    }

    #[test]
    fn unknown_table_and_column() {
        assert_eq!(msgs("SELECT id FROM userz"), vec!["Unknown table 'userz'"]);
        assert_eq!(msgs("SELECT nme FROM users"), vec!["Unknown column 'nme'"]);
        assert_eq!(msgs("SELECT u.nme FROM users u"), vec!["Unknown column 'nme' in table 'users'"]);
    }

    #[test]
    fn dual_is_not_an_unknown_table() {
        let s = schema();
        for sql in [
            "SELECT 1 FROM dual",
            "SELECT SYSDATE, dummy FROM DUAL",
            "SELECT seq_a.NEXTVAL FROM dual",
            "SELECT u.id FROM users u, dual d WHERE d.dummy = 'X'",
            "SELECT 1 FROM sys.dual",
        ] {
            let m = validate(sql, DatabaseKind::Oracle, Some(&s));
            assert!(m.iter().all(|m| !m.message.contains("'dual'") && !m.message.contains("'DUAL'")), "{sql}: {m:?}");
        }
        assert!(validate("SELECT 1 FROM dual", DatabaseKind::Mysql, Some(&s)).is_empty());
        // SQLite 에는 DUAL 이 없다
        assert_eq!(msgs("SELECT 1 FROM dual"), vec!["Unknown table 'dual'"]);
    }

    #[test]
    fn marker_position() {
        let m = validate("SELECT nme\nFROM users", DatabaseKind::Sqlite, Some(&schema()));
        assert_eq!((m[0].line, m[0].start_col, m[0].end_col), (1, 8, 11));
    }

    #[test]
    fn alias_and_subquery_ok() {
        assert!(msgs("SELECT cnt FROM (SELECT count(*) AS cnt FROM users) t").is_empty());
        assert!(msgs("SELECT name AS n FROM users ORDER BY n").is_empty());
    }

    fn emp_dept() -> Schema {
        let mut schema = Schema::new();
        schema.insert("emp".into(), ["id", "name", "dept_id"].iter().map(|s| s.to_string()).collect());
        schema.insert("dept".into(), ["dept_id", "dname"].iter().map(|s| s.to_string()).collect());
        schema
    }

    fn check(kind: DatabaseKind, sql: &str) -> Vec<String> {
        validate(sql, kind, Some(&emp_dept())).into_iter().map(|m| m.message).collect()
    }

    #[test]
    fn inline_view_aliases_are_scoped_per_query() {
        use DatabaseKind::Oracle;
        for sql in [
            "SELECT v.cnt, v.dept_id FROM (SELECT dept_id, COUNT(*) cnt FROM emp GROUP BY dept_id) v",
            "SELECT e.name, v.cnt FROM emp e JOIN (SELECT dept_id, COUNT(*) cnt FROM emp GROUP BY dept_id) v ON v.dept_id = e.dept_id WHERE v.cnt > 1",
            "SELECT x.emp_no FROM (SELECT e.id emp_no FROM emp e) x WHERE x.emp_no = 1 ORDER BY x.emp_no",
            // 안팎에서 같은 별칭: 가장 안쪽 쿼리의 별칭이 먼저
            "SELECT a.dname, b.cnt FROM dept a, (SELECT a.dept_id, COUNT(*) cnt FROM emp a GROUP BY a.dept_id) b WHERE b.dept_id = a.dept_id",
            "SELECT x.name FROM emp x WHERE x.dept_id IN (SELECT x.dept_id FROM dept x WHERE x.dname = 'A')",
            // 상관 서브쿼리는 바깥 별칭을 본다
            "SELECT e.name FROM emp e WHERE EXISTS (SELECT 1 FROM dept d WHERE d.dept_id = e.dept_id AND e.name = d.dname)",
        ] {
            assert!(check(Oracle, sql).is_empty(), "{sql}: {:?}", check(Oracle, sql));
        }
        // 진짜 오류는 그대로
        assert_eq!(check(Oracle, "SELECT v.cnt FROM (SELECT e.nope FROM emp e) v"), vec!["Unknown column 'nope' in table 'emp'"]);
        assert_eq!(check(Oracle, "SELECT x.name FROM emp x WHERE x.dept_id IN (SELECT x.name FROM dept x)"), vec!["Unknown column 'name' in table 'dept'"]);
        assert_eq!(check(Oracle, "SELECT z.id FROM emp e"), vec!["Unknown table or alias 'z'"]);
    }

    #[test]
    fn table_functions_in_from_are_not_unknown_tables() {
        use DatabaseKind::*;
        for (kind, sql) in [
            (Oracle, "SELECT t.column_value FROM TABLE(my_pkg.my_func(1)) t"),
            (Oracle, "SELECT f.a FROM my_func(1) f"),
            (Postgres, "SELECT g.n FROM generate_series(1, 3) g(n)"),
            (Postgres, "SELECT e.name, f.x FROM emp e JOIN my_func(e.id) f ON true"),
            (Postgres, "SELECT * FROM now_rows()"),
            (Mssql, "SELECT e.name, f.a FROM emp e CROSS APPLY dbo.fn_items(e.id) f"),
            (Mysql, "SELECT j.a FROM JSON_TABLE('[]', '$[*]' COLUMNS (a INT PATH '$')) j"),
        ] {
            assert!(check(kind, sql).is_empty(), "{kind:?} {sql}: {:?}", check(kind, sql));
        }
        // 함수 인자 안의 컬럼은 검사한다, 테이블 힌트 `t (NOLOCK)` 는 테이블 그대로
        assert_eq!(check(Postgres, "SELECT * FROM emp e JOIN my_func(e.nope) f ON true"), vec!["Unknown column 'nope' in table 'emp'"]);
        assert_eq!(check(Mssql, "SELECT * FROM nosuch (NOLOCK)"), vec!["Unknown table 'nosuch'"]);
    }
}

#[cfg(test)]
mod cte_name_tests {
    use super::*;

    #[test]
    fn cte_named_like_a_table_uses_its_own_columns() {
        let mut s = Schema::new();
        s.insert("sales".into(), ["sid", "x"].iter().map(|c| c.to_string()).collect());
        s.insert("sales_a".into(), ["id", "amt"].iter().map(|c| c.to_string()).collect());
        s.insert("sales_b".into(), ["id", "amt"].iter().map(|c| c.to_string()).collect());
        let check = |sql: &str| validate(sql, DatabaseKind::Oracle, Some(&s)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        // CTE 이름이 실제 테이블(sales)과 같아도 CTE 의 컬럼(첫 SELECT 의 c1, c2)을 쓴다
        let cte = "WITH sales AS (SELECT a.id AS c1, a.amt * 2 AS c2 FROM sales_a a UNION ALL SELECT b.id, b.amt FROM sales_b b)";
        assert!(check(&format!("{cte} SELECT sales.c1, c2 FROM sales")).is_empty());
        assert!(check(&format!("{cte} SELECT s.c1 FROM sales s WHERE s.c2 > 0")).is_empty());
        // 스키마를 붙인 이름은 실제 테이블이다
        assert_eq!(check(&format!("{cte} SELECT t.c1 FROM hr.sales t")), ["Unknown column 'c1' in table 'sales'"]);
    }

    #[test]
    fn union_branches_have_their_own_aliases() {
        let mut s = Schema::new();
        s.insert("tbl_a".into(), ["col1", "col2"].iter().map(|c| c.to_string()).collect());
        s.insert("tbl_b".into(), ["b_col1", "b_col2"].iter().map(|c| c.to_string()).collect());
        s.insert("tbl_c".into(), ["c1"].iter().map(|c| c.to_string()).collect());
        let check = |sql: &str| validate(sql, DatabaseKind::Oracle, Some(&s)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        let u = "select a.col1, a.col2
  from tbl_a a
union all
select a.b_col1, a.b_col2
  from tbl_b a";
        assert!(check(u).is_empty(), "{:?}", check(u));
        // 세 가지, 조건절, 별칭 없는 컬럼, 상관 서브쿼리도 자기 가지의 테이블로 본다
        assert!(check("SELECT a.col1 FROM tbl_a a WHERE a.col2 = 1 UNION SELECT a.b_col1 FROM tbl_b a WHERE b_col2 = 2 UNION SELECT a.c1 FROM tbl_c a WHERE EXISTS (SELECT 1 FROM tbl_a x WHERE x.col1 = a.c1)").is_empty());
        // ORDER BY 는 첫 SELECT 의 이름
        assert!(check("SELECT a.col1 FROM tbl_a a UNION ALL SELECT a.b_col1 FROM tbl_b a ORDER BY col1").is_empty());
        // 틀린 컬럼은 그 가지의 테이블로 알린다
        assert_eq!(check("SELECT a.col1 FROM tbl_a a UNION ALL SELECT a.col1 FROM tbl_b a"), ["Unknown column 'col1' in table 'tbl_b'"]);
        assert_eq!(check("SELECT a.b_col1 FROM tbl_a a UNION ALL SELECT a.b_col1 FROM tbl_b a"), ["Unknown column 'b_col1' in table 'tbl_a'"]);
        // 괄호로 묶은 가지, CTE 본문의 UNION
        assert!(check("(SELECT a.col1 FROM tbl_a a) UNION (SELECT a.b_col1 FROM tbl_b a)").is_empty());
        assert!(check("WITH w AS (SELECT a.col1 k FROM tbl_a a UNION ALL SELECT a.b_col1 FROM tbl_b a) SELECT w.k FROM w").is_empty());
    }

    #[test]
    fn inline_views_in_correlated_subqueries_see_outer_queries() {
        let mut s = Schema::new();
        s.insert("tbl_a".into(), ["id", "a_nm"].iter().map(|c| c.to_string()).collect());
        s.insert("tbl_b".into(), ["a_id", "tbl_b_column", "b_col2"].iter().map(|c| c.to_string()).collect());
        s.insert("tbl_d".into(), ["k"].iter().map(|c| c.to_string()).collect());
        // CTE c = a JOIN b (b.*). 스칼라 서브쿼리 안 인라인 뷰의 테이블 함수 인자, OUTER APPLY(UNION) 의 WHERE 에서 바깥 c / cc 를 쓴다
        let cte = "WITH c AS (SELECT a.id, b.* FROM tbl_a a JOIN tbl_b b ON b.a_id = a.id) ";
        for (kind, sql) in [
            (DatabaseKind::Oracle, format!("{cte}SELECT c.id, CASE WHEN c.id > 0 THEN (SELECT MAX(x.column_value) FROM (SELECT t.column_value FROM TABLE(fn_list(c.tbl_b_column, 1)) t WHERE t.column_value > c.b_col2) x) END v, o.k FROM c OUTER APPLY (SELECT d.k FROM tbl_d d WHERE d.k = c.tbl_b_column UNION ALL SELECT e.k FROM tbl_d e WHERE e.k = c.b_col2) o")),
            (DatabaseKind::Oracle, format!("{cte}SELECT cc.id, CASE WHEN cc.id > 0 THEN (SELECT MAX(x.column_value) FROM (SELECT t.column_value FROM TABLE(fn_list(cc.tbl_b_column, 1)) t WHERE t.column_value > cc.b_col2) x) END v, o.k FROM c cc OUTER APPLY (SELECT d.k FROM tbl_d d WHERE d.k = cc.tbl_b_column UNION ALL SELECT e.k FROM tbl_d e WHERE e.k = cc.b_col2) o")),
            (DatabaseKind::Mssql, format!("{cte}SELECT cc.id, CASE WHEN cc.id > 0 THEN (SELECT MAX(x.v) FROM (SELECT t.v FROM dbo.fn_list(cc.tbl_b_column, 1) t WHERE t.v > cc.b_col2) x) END v, o.k FROM c cc OUTER APPLY (SELECT d.k FROM tbl_d d WHERE d.k = cc.tbl_b_column UNION ALL SELECT e.k FROM tbl_d e WHERE e.k = cc.b_col2) o")),
        ] {
            let m: Vec<String> = validate(&sql, kind, Some(&s)).into_iter().map(|m| m.message).collect();
            assert!(m.is_empty(), "{kind:?}: {m:?}");
        }
    }

    #[test]
    fn cte_and_inline_view_bodies_do_not_see_the_outer_from() {
        let mut s = Schema::new();
        s.insert("emp".into(), ["emp_id", "dept_id", "sal"].iter().map(|c| c.to_string()).collect());
        s.insert("dept".into(), ["dept_id", "dept_name"].iter().map(|c| c.to_string()).collect());
        let check = |kind: DatabaseKind, sql: &str| validate(sql, kind, Some(&s)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        let ora = |sql: &str| check(DatabaseKind::Oracle, sql);
        // 바깥 FROM 의 별칭(v, d)은 CTE 본문·인라인 뷰 안에서 보이지 않는다
        assert_eq!(ora("WITH c AS (SELECT e.emp_id FROM emp e WHERE v.x = 1) SELECT * FROM c, (SELECT 1 x FROM dual) v"), ["Unknown table or alias 'v'"]);
        assert_eq!(ora("SELECT d.dept_id FROM dept d, (SELECT e.sal FROM emp e WHERE e.dept_id = d.dept_id) v"), ["Unknown table or alias 'd'"]);
        // 인라인 뷰가 있어도 안쪽 범위의 별칭은 바깥에서 보이지 않는다
        assert_eq!(ora("SELECT x.sal FROM (SELECT x.sal FROM emp x) v"), ["Unknown table or alias 'x'"]);
        // 인라인 뷰 안에서는 바깥에 인라인 뷰가 있어도 접두어 없는 컬럼을 검사한다
        assert_eq!(ora("SELECT v.sal FROM (SELECT sal, zz FROM emp) v, (SELECT 1 k FROM dual) w"), ["Unknown column 'zz'"]);
        // 상관 서브쿼리(WHERE, SELECT 목록)는 바깥 별칭이 보인다. 안쪽의 같은 별칭이 먼저다
        assert!(ora("SELECT d.dept_name, (SELECT MAX(e.sal) FROM emp e WHERE e.dept_id = d.dept_id) m FROM dept d, (SELECT 1 k FROM dual) v WHERE EXISTS (SELECT 1 FROM emp d WHERE d.sal > 0)").is_empty());
        // LATERAL / CROSS APPLY 는 바깥(왼쪽) 별칭이 보인다
        assert!(check(DatabaseKind::Postgres, "SELECT d.dept_id, x.sal FROM dept d CROSS JOIN LATERAL (SELECT e.sal FROM emp e WHERE e.dept_id = d.dept_id) x").is_empty());
        assert!(check(DatabaseKind::Mssql, "SELECT d.dept_id, x.sal FROM dept d CROSS APPLY (SELECT e.sal FROM emp e WHERE e.dept_id = d.dept_id) x").is_empty());
        // 시퀀스는 별칭이 아니다
        assert!(ora("SELECT seq_a.NEXTVAL, e.sal FROM emp e").is_empty());
    }
}
