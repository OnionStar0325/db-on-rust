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

    // 2) 일반 구문 오류: "... at Line: 1, Column: 5"
    let (line, col) = parse_location(err_msg).unwrap_or((1, 1));
    let (start, end) = word_range_at(sql, line, col);
    let message = err_msg
        .trim_start_matches("sql parser error: ")
        .split(" at Line:")
        .next()
        .unwrap_or(err_msg)
        .to_string();
    vec![Marker { line, start_col: start, end_col: end, message, severity: None }]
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

    let mut out = Vec::new();
    let mut prev_is_dot = false;
    for tok in &tokens {
        let is_dot = matches!(tok.token, Token::Period);
        if let Token::Word(w) = &tok.token {
            if w.quote_style.is_none() && !prev_is_dot && w.value.len() >= 3 {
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

fn span_key(id: &Ident) -> (u64, u64) {
    (id.span.start.line, id.span.start.column)
}

#[derive(Default)]
struct Collector {
    /// 테이블 힌트(`WITH (NOLOCK, INDEX(ix))`) 안 식별자의 위치: 컬럼 검사에서 뺀다
    hint_idents: HashSet<(u64, u64)>,
    /// 쿼리 내 CTE 이름
    ctes: HashSet<String>,
    /// SELECT 별칭 (ORDER BY 등에서 참조 가능)
    select_aliases: HashSet<String>,
    /// (alias_or_name, Some(table)) — 실제 테이블 참조
    scope: Vec<(String, Option<String>)>,
    /// 서브쿼리/CTE/테이블 함수 등 컬럼 해석이 불가능한 소스 존재 여부
    unresolved: bool,
    tables: Vec<ObjectName>,
    idents: Vec<Vec<Ident>>,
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
            }
        }
        collect_aliases(&query.body, &mut self.select_aliases);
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
                if let Some(id) = last_ident(name) {
                    let table = id.value.to_lowercase();
                    let key = alias
                        .as_ref()
                        .map(|a| a.name.value.to_lowercase())
                        .unwrap_or_else(|| table.clone());
                    self.scope.push((key, Some(table)));
                }
            }
            other => {
                self.unresolved = true;
                // 별칭은 스코프에 등록 (a.col 검증은 건너뜀)
                if let TableFactor::Derived { alias: Some(a), .. } = other {
                    self.scope.push((a.name.value.to_lowercase(), None));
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
            Expr::Identifier(id) => self.idents.push(vec![id.clone()]),
            Expr::CompoundIdentifier(ids) => self.idents.push(ids.clone()),
            _ => {}
        }
        ControlFlow::Continue(())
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
            if c.ctes.contains(&lower) {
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

        // 2) 존재하지 않는 컬럼
        let known_scope: Vec<&(String, Option<String>)> =
            c.scope.iter().filter(|(_, t)| t.is_some()).collect();

        for ids in &c.idents {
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
                if c.unresolved || known_scope.is_empty() || c.select_aliases.contains(&lname) {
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
                let Some((_, table)) = c.scope.iter().find(|(k, _)| *k == qual) else {
                    // 정의되지 않은 별칭/테이블 한정자 (서브쿼리가 있으면 건너뜀)
                    if !c.unresolved && !c.ctes.contains(&qual) {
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
}


