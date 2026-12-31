//! SQL 구문/의미 검사. 에디터에 붉은 구불선으로 표시할 마커(라인/컬럼 범위)를 만든다.
//!
//! 1) sqlparser 로 구문 오류(위치에 맞지 않는 키워드 등)를 탐지
//! 2) 구문 오류가 있으면 키워드 오타("FORM" → FROM)를 별도 탐지
//! 3) 구문이 정상이면 스키마(테이블/컬럼) 존재 여부를 검증
//! 4) (선택) SQL Server: SELECT 의 테이블에 `WITH (NOLOCK)` 이 없으면 경고 (노란 구불선)

use serde::Serialize;
use sqlparser::ast::{
    AssignmentTarget, DateTimeField, Expr, ExtractSyntax, GroupByExpr, Ident, Insert, Interval, ObjectName, OnConflict, OnConflictAction, OnInsert,
    OrderBy, OrderByKind, Query, Select, SelectItem, SetExpr, Statement, TableFactor, TableObject, Visit, Visitor,
};
use sqlparser::dialect::{
    Dialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::keywords::{Keyword, ALL_KEYWORDS};
use sqlparser::parser::{Parser, ParserError};
use sqlparser::tokenizer::{Token, TokenWithSpan, Tokenizer};
use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use db_core::DatabaseKind;

use crate::{builtin_syntax, mssql_syntax, oracle_syntax};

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

/// 스키마 캐시에서 읽은, 테이블이 아닌 이름 (`x.y` 의 x 가 별칭이 아닐 때 무엇인지 판단한다). 모두 소문자
#[derive(Debug, Clone, Default)]
pub struct Names {
    /// 스키마(SQL Server/MySQL 은 DB 포함) 이름
    pub schemas: HashSet<String>,
    /// 독립 함수·프로시저 이름
    pub routines: HashSet<String>,
    /// 패키지 이름 -> 서브프로그램 이름 (Oracle)
    pub packages: HashMap<String, HashSet<String>>,
}

pub fn validate_with(sql: &str, kind: DatabaseKind, schema: Option<&Schema>, checks: Checks) -> Vec<Marker> {
    validate_full(sql, kind, schema, None, checks)
}

pub fn validate_full(sql: &str, kind: DatabaseKind, schema: Option<&Schema>, names: Option<&Names>, checks: Checks) -> Vec<Marker> {
    if sql.trim().is_empty() {
        return vec![];
    }
    // PL/SQL(프로시저/함수 정의, 익명 블록)은 SQL 파서가 이해하지 못해 잘못된 오류만 표시하므로 검사하지 않는다
    if kind == DatabaseKind::Oracle && contains_plsql(sql) {
        return vec![];
    }
    // MySQL 은 파서가 모르는 날짜 단위(`YEAR_MONTH` 등)를 더한 방언으로 검사한다
    let dialect: Box<dyn Dialect> = match kind {
        DatabaseKind::Mysql => Box::new(MySqlWithUnits(MySqlDialect {})),
        // SQL Server 는 문장을 시작하는 예약어를 별칭으로 읽지 않는 방언으로 검사한다
        DatabaseKind::Mssql => Box::new(mssql_syntax::TSqlDialect(MsSqlDialect {})),
        _ => dialect_for(kind),
    };
    // Oracle: q 따옴표와 `/` 줄을 파서가 아는 모양으로 바꾸고, 드문 문법이 든 문장은 공백으로 지운다 (줄/칸 위치는 그대로)
    let prepared = if kind == DatabaseKind::Oracle { oracle_syntax::prepare(sql) } else { None };
    let sql = prepared.as_deref().unwrap_or(sql);
    // SQL 파서가 모르는 시퀀스 DDL 은 공백으로 지우고 나머지 문장만 검사한다 (줄/칸 위치는 그대로)
    let masked = mask_sequence_ddl(sql, dialect.as_ref());
    let sql = masked.as_deref().unwrap_or(sql);
    // Oracle 외부 조인 표시 `(+)` 도 파서가 모르므로 지운다 (`a.id = b.id(+)` → `a.id = b.id   `)
    let outer = if kind == DatabaseKind::Oracle { mask_outer_join(sql, dialect.as_ref()) } else { None };
    let sql = outer.as_deref().unwrap_or(sql);
    // PostgreSQL: `(row).*` 는 파서가 모르므로 `.*` 를 지운다 (`(addr).*` → `(addr)  `)
    let pg = if kind == DatabaseKind::Postgres { mask_row_star(sql, dialect.as_ref()) } else { None };
    let sql = pg.as_deref().unwrap_or(sql);
    // SQL Server: 부분을 생략한 이름(`db..t`), `NEXT VALUE FOR` 는 파서가 모르므로 같은 길이로 바꾼다
    let mssql = if kind == DatabaseKind::Mssql { mask_mssql(sql, dialect.as_ref()) } else { None };
    let sql = mssql.as_deref().unwrap_or(sql);
    if sql.trim().is_empty() {
        return vec![];
    }
    // Oracle 계층 쿼리: 파서가 모르는 NOCYCLE / SIBLINGS / CONNECT_BY_ROOT / PRIOR 는 공백으로 지운다 (위치 유지)
    let hier = if kind == DatabaseKind::Oracle { mask_oracle_hierarchy(sql, dialect.as_ref()) } else { None };
    let sql = hier.as_deref().unwrap_or(sql);
    // START WITH 없는 CONNECT BY, 계층 절 뒤의 GROUP BY 는 정상 문법이지만 파서가 받지 않는다.
    // 파서가 받는 모양으로 바꿔 검사하고 마커 위치를 원래 SQL 로 되돌린다
    if kind == DatabaseKind::Oracle {
        if let Some((patched, pieces)) = rewrite_hierarchy(sql, dialect.as_ref()) {
            let markers = parse_and_check(&patched, dialect.as_ref(), kind, schema, names, checks);
            if let Some(mapped) = map_markers(markers, &patched, &pieces, sql) {
                return mapped;
            }
            // 넣은 글자에 걸린 오류(조건이 덜 쓰인 경우 등)는 원래 SQL 로 검사한다
        }
    }
    parse_and_check(sql, dialect.as_ref(), kind, schema, names, checks)
}

fn parse_and_check(sql: &str, dialect: &dyn Dialect, kind: DatabaseKind, schema: Option<&Schema>, names: Option<&Names>, checks: Checks) -> Vec<Marker> {
    // Oracle 고유 문법은 토큰을 파서가 받는 모양으로 바꿔 읽는다
    let mut known_words = if kind == DatabaseKind::Mssql { mssql_syntax::control_words() } else { HashSet::new() };
    let (mut outputs, mut nested) = (Vec::new(), HashSet::new());
    let parsed = if kind == DatabaseKind::Oracle {
        Tokenizer::new(dialect, sql).tokenize_with_location().map_err(ParserError::from).and_then(|tokens| {
            let r = oracle_syntax::rewrite(tokens);
            known_words = r.words;
            let dialect = if r.versioned { &oracle_syntax::OracleVersioned } else { dialect };
            Parser::new(dialect).with_tokens_with_locations(r.tokens).parse_statements()
        })
    } else if kind == DatabaseKind::Mssql {
        mssql_syntax::parse(sql, dialect).map(|parsed| {
            (outputs, nested) = (parsed.outputs, parsed.nested);
            parsed.statements
        })
    } else if kind == DatabaseKind::Sqlite {
        Tokenizer::new(dialect, sql).tokenize_with_location().map_err(ParserError::from).and_then(|mut tokens| {
            cut_insert_alias(&mut tokens);
            Parser::new(dialect).with_tokens_with_locations(tokens).parse_statements()
        })
    } else if kind == DatabaseKind::Postgres {
        Tokenizer::new(dialect, sql).tokenize_with_location().map_err(ParserError::from).and_then(|tokens| {
            let mut tokens = builtin_syntax::rewrite(tokens, kind);
            plain_lock_strengths(&mut tokens);
            Parser::new(dialect).with_tokens_with_locations(tokens).parse_statements()
        })
    } else if kind == DatabaseKind::Mysql {
        Tokenizer::new(dialect, sql)
            .tokenize_with_location()
            .map_err(ParserError::from)
            .and_then(|tokens| Parser::new(dialect).with_tokens_with_locations(builtin_syntax::rewrite(tokens, kind)).parse_statements())
    } else {
        Parser::parse_sql(dialect, sql)
    };
    match parsed {
        Ok(statements) => {
            // GenericDialect 는 ClickHouse 의 `LIMIT n BY expr` 를 받아 `FROM t conect BY x` 같은 오타도 통과시킨다.
            // Oracle 에는 이 문법이 없으므로 구문 오류로 본다
            if kind == DatabaseKind::Oracle {
                if let Some(err) = limit_by_error(sql, dialect, &statements) {
                    return syntax_markers(sql, dialect, &err, schema, &known_words);
                }
            }
            let mut markers = match schema {
                Some(schema) => check_schema(&statements, &outputs, &nested, schema, names.unwrap_or(&Names::default()), kind),
                None => vec![],
            };
            if checks.nolock && kind == DatabaseKind::Mssql {
                markers.extend(nolock_markers(&statements));
            }
            markers
        }
        Err(err) => syntax_markers(sql, dialect, &err.to_string(), schema, &known_words),
    }
}

// ---------------------------------------------------------------- PostgreSQL 잠금 절

/// 파서가 모르는 잠금 세기 `FOR NO KEY UPDATE`, `FOR KEY SHARE` 를 `FOR UPDATE`, `FOR SHARE` 로 바꾼다
fn plain_lock_strengths(tokens: &mut Vec<TokenWithSpan>) {
    tokens.retain(|t| !matches!(t.token, Token::Whitespace(_)));
    let is = |t: Option<&TokenWithSpan>, w: &str| matches!(t.map(|t| &t.token), Some(Token::Word(x)) if x.quote_style.is_none() && x.value.eq_ignore_ascii_case(w));
    let mut i = 0;
    while i < tokens.len() {
        let at = |k: usize| tokens.get(i + k);
        if is(at(0), "for") && is(at(1), "no") && is(at(2), "key") && is(at(3), "update") {
            tokens.drain(i + 1..i + 3);
        } else if is(at(0), "for") && is(at(1), "key") && is(at(2), "share") {
            tokens.remove(i + 1);
        }
        i += 1;
    }
}

// ---------------------------------------------------------------- SQLite INSERT 별칭

/// SQLite `INSERT INTO t AS x` 의 `t` 와 `AS x` 를 따옴표 없는 한 이름으로 합친다 (파서는 PostgreSQL 에서만 이 별칭을 안다).
/// 테이블 이름 토큰에 `이름\u{1}별칭` 을 넣고 [`split_insert_alias`] 로 나눈다. 별칭 뒤에 INSERT 의 다음 부분이 올 때만 바꾼다
fn cut_insert_alias(tokens: &mut Vec<TokenWithSpan>) {
    let solid: Vec<usize> = (0..tokens.len()).filter(|&i| !matches!(tokens[i].token, Token::Whitespace(_))).collect();
    let word = |n: usize| match solid.get(n).map(|&i| &tokens[i].token) {
        Some(Token::Word(w)) => Some(w),
        _ => None,
    };
    let is = |n: usize, names: &[&str]| word(n).is_some_and(|w| w.quote_style.is_none() && names.iter().any(|k| w.value.eq_ignore_ascii_case(k)));
    const NEXT: &[&str] = &["VALUES", "SELECT", "WITH", "DEFAULT"];
    // (테이블 이름 토큰, AS 토큰, 별칭 토큰, 별칭)
    let mut found = Vec::new();
    for n in 0..solid.len() {
        if !is(n, &["INTO"]) || word(n + 1).is_none() {
            continue;
        }
        let mut name = n + 1;
        while matches!(solid.get(name + 1).map(|&i| &tokens[i].token), Some(Token::Period)) && word(name + 2).is_some() {
            name += 2;
        }
        let followed = is(name + 3, NEXT) || matches!(solid.get(name + 3).map(|&i| &tokens[i].token), Some(Token::LParen));
        if let (true, true, false, Some(alias)) = (is(name + 1, &["AS"]), followed, is(name + 2, NEXT), word(name + 2)) {
            found.push((solid[name], solid[name + 1], solid[name + 2], alias.value.clone()));
        }
    }
    for (name, start, end, alias) in found.into_iter().rev() {
        if let Token::Word(w) = &mut tokens[name].token {
            w.value = format!("{}\u{1}{alias}", w.value);
        }
        tokens.drain(start..=end);
    }
}

/// [`cut_insert_alias`] 가 합친 이름을 (테이블, 별칭) 으로
fn split_insert_alias(name: &str) -> Option<(&str, &str)> {
    name.split_once('\u{1}')
}

// ---------------------------------------------------------------- MySQL 날짜 단위

/// 모든 자리에서 받는 단순 단위. `SQL_TSI_` 를 붙인 이름은 MICROSECOND 만 빼고 받는다
const MYSQL_UNITS: &[&str] = &[
    "microsecond", "second", "minute", "hour", "day", "week", "month", "quarter", "year", "sql_tsi_second", "sql_tsi_minute",
    "sql_tsi_hour", "sql_tsi_day", "sql_tsi_week", "sql_tsi_month", "sql_tsi_quarter", "sql_tsi_year",
];

/// `INTERVAL 식 단위` 와 `EXTRACT(단위 FROM 식)` 에서만 받는 복합 단위
const MYSQL_COMPOUND_UNITS: &[&str] = &[
    "second_microsecond", "minute_microsecond", "minute_second", "hour_microsecond", "hour_second", "hour_minute",
    "day_microsecond", "day_second", "day_minute", "day_hour", "year_month",
];

/// `INTERVAL` / `EXTRACT` 의 단위 가운데 파서가 모르는 것 (복합 단위와 `SQL_TSI_` 이름)
fn mysql_extra_unit(token: &Token) -> bool {
    let Token::Word(w) = token else { return false };
    let lower = w.value.to_lowercase();
    w.quote_style.is_none()
        && (MYSQL_COMPOUND_UNITS.contains(&lower.as_str()) || (lower.starts_with("sql_tsi_") && MYSQL_UNITS.contains(&lower.as_str())))
}

/// sqlparser 의 MySQL 방언에 복합 단위를 더한 것. 단위가 문법에 맞는 자리에 있을 때만 받고, 나머지는 모두 원래 방언에 맡긴다.
/// SQL 을 바꾸지 않으므로 같은 문장의 다른 구문 오류와 그 위치는 그대로다.
/// sqlparser 를 올리면 `MySqlDialect` 가 재정의한 메서드가 아래에 모두 있는지 확인한다
#[derive(Debug)]
struct MySqlWithUnits(MySqlDialect);

/// 대입 `:=` 은 우선순위가 가장 낮다 (`OR` 보다 아래)
const MYSQL_ASSIGNMENT: u8 = 2;

impl MySqlWithUnits {
    /// `EXTRACT(단위 FROM 식)`
    fn parse_extract(parser: &mut Parser) -> Result<Expr, ParserError> {
        parser.next_token();
        parser.expect_token(&Token::LParen)?;
        let field = DateTimeField::Custom(parser.parse_identifier()?);
        parser.expect_keyword(Keyword::FROM)?;
        let expr = Box::new(parser.parse_expr()?);
        parser.expect_token(&Token::RParen)?;
        Ok(Expr::Extract { field, syntax: ExtractSyntax::From, expr })
    }

    /// `INTERVAL 식 단위`. 단위가 파서가 아는 것이거나 없으면 None (원래 방언이 다시 읽는다)
    fn parse_interval(parser: &mut Parser) -> Result<Option<Expr>, ParserError> {
        parser.maybe_parse(|p| {
            p.next_token();
            let value = Box::new(p.parse_expr()?);
            if !mysql_extra_unit(&p.peek_token_ref().token) {
                return p.expected("compound unit", p.peek_token());
            }
            let unit = p.parse_identifier()?;
            Ok(Expr::Interval(Interval {
                value,
                leading_field: Some(DateTimeField::Custom(unit)),
                leading_precision: None,
                last_field: None,
                fractional_seconds_precision: None,
            }))
        })
    }
}

impl Dialect for MySqlWithUnits {
    /// 파서가 방언을 물으면 MySQL 이라고 답한다
    fn dialect(&self) -> TypeId {
        TypeId::of::<MySqlDialect>()
    }

    fn parse_prefix(&self, parser: &mut Parser) -> Option<Result<Expr, ParserError>> {
        let keyword = match &parser.peek_token_ref().token {
            Token::Word(w) => w.keyword,
            _ => return None,
        };
        match keyword {
            Keyword::EXTRACT => {
                let is_extra = parser.peek_nth_token_ref(1).token == Token::LParen
                    && mysql_extra_unit(&parser.peek_nth_token_ref(2).token)
                    && matches!(&parser.peek_nth_token_ref(3).token, Token::Word(w) if w.keyword == Keyword::FROM);
                is_extra.then(|| Self::parse_extract(parser))
            }
            Keyword::INTERVAL => Self::parse_interval(parser).transpose(),
            _ => None,
        }
    }

    fn is_identifier_start(&self, ch: char) -> bool {
        self.0.is_identifier_start(ch)
    }
    fn is_identifier_part(&self, ch: char) -> bool {
        self.0.is_identifier_part(ch)
    }
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        self.0.is_delimited_identifier_start(ch)
    }
    fn identifier_quote_style(&self, identifier: &str) -> Option<char> {
        self.0.identifier_quote_style(identifier)
    }
    fn supports_string_literal_backslash_escape(&self) -> bool {
        self.0.supports_string_literal_backslash_escape()
    }
    fn supports_numeric_prefix(&self) -> bool {
        self.0.supports_numeric_prefix()
    }
    fn parse_infix(&self, parser: &mut Parser, expr: &Expr, precedence: u8) -> Option<Result<Expr, ParserError>> {
        // `@x := 식`: 값은 오른쪽 식이다
        if parser.peek_token_ref().token == Token::Assignment {
            parser.next_token();
            return Some(parser.parse_subexpr(MYSQL_ASSIGNMENT - 1));
        }
        self.0.parse_infix(parser, expr, precedence)
    }
    fn get_next_precedence(&self, parser: &Parser) -> Option<Result<u8, ParserError>> {
        let assigns = parser.peek_token_ref().token == Token::Assignment
            && matches!(&parser.get_current_token().token, Token::Word(w) if w.value.starts_with('@') && !w.value.starts_with("@@"));
        assigns.then_some(Ok(MYSQL_ASSIGNMENT))
    }
    fn parse_statement(&self, parser: &mut Parser) -> Option<Result<Statement, ParserError>> {
        self.0.parse_statement(parser)
    }
    fn require_interval_qualifier(&self) -> bool {
        self.0.require_interval_qualifier()
    }
    fn supports_limit_comma(&self) -> bool {
        self.0.supports_limit_comma()
    }
    fn supports_create_table_select(&self) -> bool {
        self.0.supports_create_table_select()
    }
    fn supports_insert_set(&self) -> bool {
        self.0.supports_insert_set()
    }
    fn supports_user_host_grantee(&self) -> bool {
        self.0.supports_user_host_grantee()
    }
    fn is_table_factor_alias(&self, explicit: bool, kw: &Keyword, parser: &mut Parser) -> bool {
        self.0.is_table_factor_alias(explicit, kw, parser)
    }
    fn supports_table_hints(&self) -> bool {
        self.0.supports_table_hints()
    }
    fn requires_single_line_comment_whitespace(&self) -> bool {
        self.0.requires_single_line_comment_whitespace()
    }
    fn supports_match_against(&self) -> bool {
        self.0.supports_match_against()
    }
}

// ---------------------------------------------------------------- Oracle 계층 쿼리

/// Oracle 계층 쿼리에서 파서가 모르는 단어를 같은 길이의 공백으로 바꾼 SQL. 없으면 None.
/// - `CONNECT BY NOCYCLE` 의 NOCYCLE, `ORDER SIBLINGS BY` 의 SIBLINGS
/// - 단항 연산자 `CONNECT_BY_ROOT expr`, `PRIOR expr` (PRIOR 는 Oracle 예약어. CONNECT BY 밖의 select 목록에서도 쓴다)
///
/// CONNECT BY 가 있는 문장에서만 지운다.
fn mask_oracle_hierarchy(sql: &str, dialect: &dyn Dialect) -> Option<String> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    let solid: Vec<_> = tokens.iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    let is = |i: usize, w: &str| matches!(solid.get(i).map(|t| &t.token), Some(Token::Word(x)) if x.quote_style.is_none() && x.value.eq_ignore_ascii_case(w));
    // 문장 번호 (`;` 로 나눈다). CONNECT BY 가 있는 문장에서만 지운다 (다른 문장의 오타 `conect by prior` 등은 그대로 오류)
    let stmt: Vec<usize> = solid.iter().scan(0, |n, t| {
        let cur = *n;
        if matches!(t.token, Token::SemiColon) {
            *n += 1;
        }
        Some(cur)
    }).collect();
    let hierarchical: HashSet<usize> = (0..solid.len()).filter(|&i| is(i, "connect") && is(i + 1, "by")).map(|i| stmt[i]).collect();
    let ranges: Vec<TextRange> = (0..solid.len())
        .filter(|&i| hierarchical.contains(&stmt[i]))
        .filter(|&i| {
            (is(i, "nocycle") && i >= 2 && is(i - 2, "connect") && is(i - 1, "by"))
                || (is(i, "siblings") && i >= 1 && is(i - 1, "order") && is(i + 1, "by"))
                || ((is(i, "connect_by_root") || is(i, "prior")) && !matches!(solid.get(i + 1).map(|t| &t.token), None | Some(Token::EOF | Token::Comma | Token::RParen | Token::SemiColon | Token::Period)))
        })
        .map(|i| ((solid[i].span.start.line, solid[i].span.start.column), (solid[i].span.end.line, solid[i].span.end.column)))
        .collect();
    blank_ranges(sql, &ranges)
}

/// 바꾼 SQL 의 조각: 바꾼 SQL 의 [시작, 끝) 글자 위치와, 원래 SQL 에서 온 조각이면 원래 시작 위치 (넣은 글자면 None)
type Piece = (usize, usize, Option<usize>);

/// 넣는 START WITH (조건은 항상 참)
const START_WITH_FILLER: &str = " START WITH 1=1";

/// 파서가 받는 모양으로 바꾼 Oracle 계층 쿼리 절. 바꿀 것이 없으면 None.
/// - START WITH 없는 `CONNECT BY` 조건 뒤에 `START WITH 1=1` 을 넣는다
/// - 계층 절(START WITH / CONNECT BY) 뒤의 `GROUP BY` / `HAVING` 을 계층 절 앞으로 옮긴다 (파서는 계층 절이 HAVING 뒤에 와야 한다)
///
/// 같은 괄호 깊이에서 본다. 계층 절은 다음 절 키워드(ORDER, UNION 등), 닫는 괄호, `;`, 문서 끝에서 끝난다.
fn rewrite_hierarchy(sql: &str, dialect: &dyn Dialect) -> Option<(String, Vec<Piece>)> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    let solid: Vec<_> = tokens.iter().filter(|t| !matches!(t.token, Token::Whitespace(_) | Token::EOF)).collect();
    let word = |i: usize| match solid.get(i).map(|t| &t.token) {
        Some(Token::Word(w)) if w.quote_style.is_none() => Some(w.value.to_uppercase()),
        _ => None,
    };
    let is = |i: usize, w: &str| word(i).as_deref() == Some(w);
    // 줄·칸 → 글자 위치
    let mut line_starts = vec![0usize];
    for (i, c) in sql.chars().enumerate() {
        if c == '\n' {
            line_starts.push(i + 1);
        }
    }
    let off = |line: u64, col: u64| line_starts.get(line as usize - 1).map_or(usize::MAX, |s| s + col as usize - 1);
    let start_of = |i: usize| off(solid[i].span.start.line, solid[i].span.start.column);
    let end_of = |i: usize| off(solid[i].span.end.line, solid[i].span.end.column);
    let mut depth = Vec::with_capacity(solid.len());
    let mut d = 0i32;
    for t in &solid {
        if matches!(t.token, Token::RParen) {
            d -= 1;
        }
        depth.push(d);
        if matches!(t.token, Token::LParen) {
            d += 1;
        }
    }
    // 같은 깊이에서 i 부터 절이 끝나는 토큰 (ends 중 하나, 더 얕은 괄호, `;`, 끝)
    let clause_end = |i: usize, ends: &[&str]| {
        let mut k = i;
        while k < solid.len() && depth[k] >= depth[i] && !matches!(solid[k].token, Token::SemiColon) {
            if depth[k] == depth[i] && k > i && word(k).is_some_and(|w| ends.contains(&w.as_str())) {
                break;
            }
            k += 1;
        }
        k
    };
    const AFTER_HIERARCHY: &[&str] = &["GROUP", "HAVING", "ORDER", "UNION", "INTERSECT", "MINUS", "EXCEPT", "FETCH", "OFFSET", "FOR", "MODEL", "WINDOW", "LIMIT"];
    const AFTER_GROUP: &[&str] = &["ORDER", "UNION", "INTERSECT", "MINUS", "EXCEPT", "FETCH", "OFFSET", "FOR", "MODEL", "WINDOW", "LIMIT", "START", "CONNECT"];
    // (계층 절 시작, 끝(exclusive) 토큰, START WITH 넣을 토큰 위치(그 토큰 끝 뒤), GROUP/HAVING 끝 토큰(exclusive))
    let mut edits: Vec<(usize, usize, Option<usize>, Option<usize>)> = Vec::new();
    let mut i = 0;
    while i < solid.len() {
        let starts = (is(i, "START") && is(i + 1, "WITH")) || (is(i, "CONNECT") && is(i + 1, "BY"));
        // `WITH` 앞의 START 만: CTE 의 `WITH` 와 헷갈리지 않게 SELECT 안(앞에 FROM 이 있는)에서만 본다
        if !starts || !(0..i).rev().take_while(|&j| depth[j] >= depth[i]).any(|j| depth[j] == depth[i] && is(j, "FROM")) {
            i += 1;
            continue;
        }
        // 계층 절: START WITH 와 CONNECT BY 두 부분 (어느 쪽이 먼저든)
        let first_end = clause_end(i + 2, &[AFTER_HIERARCHY, &["START", "CONNECT"]].concat());
        let (h_end, start_with_at) = if first_end < solid.len() && depth[first_end] == depth[i] && (is(first_end, "START") || is(first_end, "CONNECT")) {
            (clause_end(first_end + 2, AFTER_HIERARCHY), None)
        } else if is(i, "CONNECT") {
            (first_end, Some(first_end - 1))
        } else {
            (first_end, None)
        };
        let group_end = (h_end < solid.len() && depth[h_end] == depth[i] && (is(h_end, "GROUP") || is(h_end, "HAVING")))
            .then(|| clause_end(h_end, AFTER_GROUP));
        if start_with_at.is_some() || group_end.is_some() {
            edits.push((i, h_end, start_with_at, group_end));
        }
        i = group_end.unwrap_or(h_end).max(i + 1);
    }
    if edits.is_empty() {
        return None;
    }
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut n = 0usize;
    let mut push = |out: &mut String, pieces: &mut Vec<Piece>, from: Option<usize>, text: &str| {
        let len = text.chars().count();
        if len > 0 {
            out.push_str(text);
            pieces.push((n, n + len, from));
            n += len;
        }
    };
    let orig = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let mut prev = 0usize;
    for (hs, he, sw, ge) in edits {
        let (h_from, h_to) = (start_of(hs), end_of(he - 1));
        push(&mut out, &mut pieces, Some(prev), &orig(prev, h_from));
        if let Some(ge) = ge {
            let (g_from, g_to) = (start_of(he), end_of(ge - 1));
            push(&mut out, &mut pieces, Some(g_from), &orig(g_from, g_to));
            push(&mut out, &mut pieces, None, " ");
        }
        push(&mut out, &mut pieces, Some(h_from), &orig(h_from, h_to));
        if sw.is_some() {
            push(&mut out, &mut pieces, None, START_WITH_FILLER);
        }
        prev = match ge {
            Some(ge) => end_of(ge - 1),
            None => h_to,
        };
    }
    push(&mut out, &mut pieces, Some(prev), &orig(prev, chars.len()));
    Some((out, pieces))
}

/// 바꾼 SQL 의 마커를 원래 SQL 위치로. 넣은 글자에 걸린 마커가 있으면 None
fn map_markers(markers: Vec<Marker>, patched: &str, pieces: &[Piece], sql: &str) -> Option<Vec<Marker>> {
    let starts = |text: &str| {
        let mut v = vec![0usize];
        v.extend(text.chars().enumerate().filter(|(_, c)| *c == '\n').map(|(i, _)| i + 1));
        v
    };
    let (p_lines, o_lines) = (starts(patched), starts(sql));
    let to_orig = |at: usize| pieces.iter().find(|p| at >= p.0 && at < p.1).and_then(|p| p.2.map(|o| o + at - p.0));
    let line_col = |at: usize| {
        let line = o_lines.partition_point(|&s| s <= at);
        (line as u64, (at - o_lines[line - 1] + 1) as u64)
    };
    markers
        .into_iter()
        .map(|m| {
            let base = *p_lines.get(m.line as usize - 1)?;
            let s = to_orig(base + m.start_col as usize - 1)?;
            let width = m.end_col.saturating_sub(m.start_col).max(1) as usize;
            let e = to_orig(base + m.start_col as usize - 1 + width - 1).filter(|&e| e >= s).map_or(s + 1, |e| e + 1);
            let (line, start_col) = line_col(s);
            let (end_line, end_col) = line_col(e - 1);
            Some(Marker { line, start_col, end_col: if end_line == line { end_col + 1 } else { start_col + 1 }, ..m })
        })
        .collect()
}

/// 쿼리에 `... BY expr`(ClickHouse LIMIT BY)가 있으면 그 BY 위치의 구문 오류 메시지
fn limit_by_error(sql: &str, dialect: &dyn Dialect, statements: &[Statement]) -> Option<String> {
    struct Find(Option<(u64, u64)>);
    impl Visitor for Find {
        type Break = ();
        fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<()> {
            if let Some(e) = q.limit_by.first() {
                let s = sqlparser::ast::Spanned::span(e).start;
                self.0 = Some((s.line, s.column));
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        }
    }
    let mut f = Find(None);
    for s in statements {
        if s.visit(&mut f).is_break() {
            break;
        }
    }
    let at = f.0?;
    // 첫 식 앞의 마지막 BY
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    let by = tokens
        .iter()
        .filter(|t| matches!(&t.token, Token::Word(w) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case("by")))
        .rfind(|t| (t.span.start.line, t.span.start.column) < at)
        .map(|t| (t.span.start.line, t.span.start.column))
        .unwrap_or(at);
    Some(format!("Expected: end of statement, found: BY at Line: {}, Column: {}", by.0, by.1))
}

// ---------------------------------------------------------------- SQL Server NOLOCK 경고

/// NOLOCK 과 같은 효과의 힌트 (READUNCOMMITTED 는 NOLOCK 과 같다)
const NOLOCK_HINTS: &[&str] = &["nolock", "readuncommitted"];

/// SELECT(서브쿼리·CTE 본문·INSERT ... SELECT 의 원본 포함) 안의 테이블 참조마다 NOLOCK 힌트가 있는지 본다.
/// CTE 이름, 테이블 변수(@t), 임시 테이블(#t), 파생 테이블·테이블 함수는 건너뛴다. INSERT/UPDATE/DELETE 의 대상은 보지 않는다.
#[derive(Default)]
struct NolockCheck {
    /// `WITH ... DELETE / MERGE` 의 바깥 깊이: 대상과 FROM 은 SELECT 가 아니다
    outer: Vec<usize>,
    /// 지금 SELECT(쿼리) 안인지 (중첩 깊이)
    depth: usize,
    ctes: HashSet<String>,
    found: Vec<ObjectName>,
}

impl Visitor for NolockCheck {
    type Break = ();

    fn pre_visit_statement(&mut self, stmt: &Statement) -> ControlFlow<()> {
        if matches!(stmt, Statement::Delete(_) | Statement::Merge { .. }) {
            self.outer.push(std::mem::take(&mut self.depth));
        }
        ControlFlow::Continue(())
    }

    fn post_visit_statement(&mut self, stmt: &Statement) -> ControlFlow<()> {
        if matches!(stmt, Statement::Delete(_) | Statement::Merge { .. }) {
            self.depth = self.outer.pop().unwrap_or(0);
        }
        ControlFlow::Continue(())
    }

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

/// PostgreSQL `(expr).*` 의 `.*` 를 공백으로 (복합 값의 모든 필드: 파서가 모른다)
fn mask_row_star(sql: &str, dialect: &dyn Dialect) -> Option<String> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    let solid: Vec<_> = tokens.iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    let ranges: Vec<TextRange> = solid
        .windows(3)
        .filter(|w| matches!((&w[0].token, &w[1].token, &w[2].token), (Token::RParen, Token::Period, Token::Mul)))
        .map(|w| ((w[1].span.start.line, w[1].span.start.column), (w[2].span.end.line, w[2].span.end.column)))
        .collect();
    blank_ranges(sql, &ranges)
}

/// SQL Server 에서 파서가 모르는 이름 형태를 같은 길이로 바꾼다 (마커 위치 유지):
/// - 생략한 부분 `db..t`, `srv...t`, `srv..dbo.t` → 둘째 이후 `.` 을 공백으로 (`db. t` = `db.t`, 마지막 부분인 테이블 이름은 그대로)
/// - `NEXT VALUE FOR [db.][schema.]seq` → `NULL` + 공백 (값 자리 식)
fn mask_mssql(sql: &str, dialect: &dyn Dialect) -> Option<String> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location().ok()?;
    let solid: Vec<_> = tokens.iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    let word = |i: usize, w: &str| matches!(solid.get(i).map(|t| &t.token), Some(Token::Word(x)) if x.value.eq_ignore_ascii_case(w) && x.quote_style.is_none());
    let pos = |i: usize| (solid[i].span.start.line, solid[i].span.start.column);
    let end = |i: usize| (solid[i].span.end.line, solid[i].span.end.column);
    let mut blanks: Vec<TextRange> = Vec::new();
    let mut nulls: Vec<(u64, u64)> = Vec::new();
    let mut i = 0;
    while i < solid.len() {
        if matches!(solid[i].token, Token::Word(_)) && matches!(solid.get(i + 1).map(|t| &t.token), Some(Token::Period)) {
            let mut j = i + 2;
            while matches!(solid.get(j).map(|t| &t.token), Some(Token::Period)) {
                blanks.push((pos(j), end(j)));
                j += 1;
            }
            i = j;
            continue;
        }
        if word(i, "next") && word(i + 1, "value") && word(i + 2, "for") && matches!(solid.get(i + 3).map(|t| &t.token), Some(Token::Word(_))) {
            let mut j = i + 3;
            while matches!(solid.get(j + 1).map(|t| &t.token), Some(Token::Period)) && matches!(solid.get(j + 2).map(|t| &t.token), Some(Token::Word(_))) {
                j += 2;
            }
            nulls.push(pos(i));
            blanks.push((end(i), end(j)));
            i = j + 1;
            continue;
        }
        i += 1;
    }
    if blanks.is_empty() && nulls.is_empty() {
        return None;
    }
    let blanked = blank_ranges(sql, &blanks).unwrap_or_else(|| sql.to_string());
    // NEXT(4글자) 자리에 NULL
    let mut out = String::with_capacity(blanked.len());
    let (mut line, mut col) = (1u64, 1u64);
    let mut left = 0usize;
    for c in blanked.chars() {
        if nulls.contains(&(line, col)) {
            left = 4;
        }
        out.push(if left > 0 { "NULL".as_bytes()[4 - left] as char } else { c });
        left = left.saturating_sub(1);
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    Some(out)
}

/// 문서 안의 범위: ((시작 줄, 시작 칸), (끝 줄, 끝 칸 exclusive)). 줄·칸은 1부터
pub(crate) type TextRange = ((u64, u64), (u64, u64));

/// [시작, 끝) 범위의 글자를 공백으로 바꾼 SQL (줄바꿈은 남겨 다른 문장의 마커 위치를 지킨다). 범위가 없으면 None
pub(crate) fn blank_ranges(sql: &str, ranges: &[TextRange]) -> Option<String> {
    if ranges.is_empty() {
        return None;
    }
    // (줄, 칸) 은 1부터, 끝은 다음 글자 위치(exclusive)
    let mut ranges = ranges.to_vec();
    ranges.sort_unstable();
    let mut next = 0;
    let mut out = String::with_capacity(sql.len());
    let (mut line, mut col) = (1u64, 1u64);
    for c in sql.chars() {
        while next < ranges.len() && (line, col) >= ranges[next].1 {
            next += 1;
        }
        let inside = next < ranges.len() && (line, col) >= ranges[next].0;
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
    known_words: &HashSet<String>,
) -> Vec<Marker> {
    // 1) 키워드 오타 우선 탐지
    let typos = keyword_typos(sql, dialect, schema, known_words);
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

pub(crate) fn parse_location(msg: &str) -> Option<(u64, u64)> {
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

/// known_words: 문법으로 인정한 단어 (소문자). 오타로 보지 않는다
fn keyword_typos(sql: &str, dialect: &dyn Dialect, schema: Option<&Schema>, known_words: &HashSet<String>) -> Vec<Marker> {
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
                if !KEYWORDS.contains(&upper.as_str()) && !is_sql_keyword && !known.contains(&lower) && !known_words.contains(&lower) {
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

/// 날짜 부분 표: (이름, 그 이름을 첫째 인수로 받는 함수)
type Dateparts = &'static [(&'static [&'static str], &'static [&'static str])];

/// SQL Server 날짜 부분: (전체 이름과 약어, 받는 함수). Microsoft Learn 의 함수별 datepart 표를 따른다
/// (https://learn.microsoft.com/sql/t-sql/functions/datepart-transact-sql 등). 표에 없는 조합은 지금처럼 컬럼으로 본다
/// (DATETRUNC 의 weekday 등). DATEPART 의 w 와 DATEDIFF_BIG 의 weekday·dw·w 는 문서 표에 없지만 서버가 받으므로 넣었다
/// (SQL Server 2025 에서 함수와 날짜 부분의 모든 조합을 실행해 확인). 편집기의 `MSSQL_DATEPARTS`(frontend/src/utils/sqlDateparts.ts)와 같게 유지한다
const MSSQL_DATEPARTS: Dateparts = &[
    (
        &[
            "year", "yy", "yyyy", "quarter", "qq", "q", "month", "mm", "m", "day", "dd", "d", "week", "wk", "ww", "hour", "hh",
            "minute", "mi", "n", "second", "ss", "s", "millisecond", "ms",
        ],
        &["dateadd", "datediff", "datediff_big", "datename", "datepart", "datetrunc", "date_bucket"],
    ),
    (
        &["dayofyear", "dy", "y", "microsecond", "mcs"],
        &["dateadd", "datediff", "datediff_big", "datename", "datepart", "datetrunc"],
    ),
    (&["nanosecond", "ns"], &["dateadd", "datediff", "datediff_big", "datename", "datepart"]),
    (&["weekday", "dw", "w"], &["dateadd", "datediff", "datediff_big", "datename", "datepart"]),
    (&["iso_week", "isowk", "isoww"], &["datename", "datepart", "datetrunc"]),
    (&["tzoffset", "tz"], &["datename", "datepart"]),
];

/// MySQL 날짜 함수의 첫째 인수에 쓰는 단위와 날짜 형식. MySQL 설명서를 따르고
/// (https://dev.mysql.com/doc/refman/8.4/en/date-and-time-functions.html) MySQL 26.10 에서 모든 조합을 실행해 확인했다.
/// `SQL_TSI_MICROSECOND` 와 복합 단위(`DAY_HOUR` 등)는 서버가 거절하므로 지금처럼 컬럼으로 본다.
/// 편집기의 `MYSQL_DATEPARTS`(frontend/src/utils/sqlDateparts.ts)와 같게 유지한다
const MYSQL_DATEPARTS: Dateparts = &[
    (MYSQL_UNITS, &["timestampdiff", "timestampadd"]),
    (&["date", "time", "datetime", "timestamp"], &["get_format"]),
];

/// DB 종류별 날짜 부분 표
fn dateparts_for(kind: DatabaseKind) -> Dateparts {
    match kind {
        DatabaseKind::Mssql => MSSQL_DATEPARTS,
        DatabaseKind::Mysql => MYSQL_DATEPARTS,
        _ => &[],
    }
}

/// 날짜 함수의 첫째 인수에 쓴 날짜 부분 (`DATEADD(day, 1, x)`, `TIMESTAMPDIFF(DAY, a, b)` 의 day). 컬럼이 아니라 키워드다.
/// 스키마를 붙인 함수(`dbo.DATEADD`), 따옴표를 쓴 이름(`[day]`), 한정자가 붙은 이름(`t.day`)은 아니다
fn datepart(f: &sqlparser::ast::Function, dateparts: Dateparts) -> Option<&Ident> {
    use sqlparser::ast::{FunctionArg, FunctionArgExpr, FunctionArguments};
    let [name] = f.name.0.as_slice() else { return None };
    let name = name.as_ident().filter(|i| i.quote_style.is_none())?.value.to_lowercase();
    let FunctionArguments::List(list) = &f.args else { return None };
    let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Identifier(part)))) = list.args.first() else { return None };
    let lower = part.value.to_lowercase();
    let known = part.quote_style.is_none()
        && dateparts.iter().any(|(parts, functions)| parts.contains(&lower.as_str()) && functions.contains(&name.as_str()));
    known.then_some(part)
}

/// Oracle `VALUE(e)`, `REF(e)` 의 하나뿐인 인수
fn row_argument(f: &sqlparser::ast::Function) -> Option<&Ident> {
    use sqlparser::ast::{FunctionArg, FunctionArgExpr, FunctionArguments};
    let [name] = f.name.0.as_slice() else { return None };
    let name = &name.as_ident()?.value;
    let FunctionArguments::List(list) = &f.args else { return None };
    match list.args.as_slice() {
        [FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::Identifier(id)))] if name.eq_ignore_ascii_case("value") || name.eq_ignore_ascii_case("ref") => Some(id),
        _ => None,
    }
}

/// `[schema.]t@link[.domain]` 의 t (DB 링크를 붙인 이름이 아니면 None)
fn db_link(name: &ObjectName) -> Option<&str> {
    name.0.iter().filter_map(|p| p.as_ident()).filter(|i| i.quote_style.is_none()).find_map(|i| i.value.split_once('@')).map(|(table, _)| table)
}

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
    /// INSERT 의 `ON CONFLICT DO UPDATE` / `ON DUPLICATE KEY UPDATE` / `RETURNING` 의 범위.
    /// 한정자를 붙인 이름만 검사한다
    insert_clause: bool,
    /// SQL Server `OUTPUT` 절의 범위. 컬럼에는 한정자가 꼭 있어야 한다
    output: bool,
}

struct Collector {
    /// 검사하는 DB
    kind: Option<DatabaseKind>,
    /// Oracle `VALUE(e)`, `REF(e)` 의 e 위치: 컬럼이 아니라 테이블 별칭일 수 있다
    row_idents: HashSet<(u64, u64)>,
    /// Oracle `e.x.extract('/a').getStringVal()`: 파서가 e 하나만 식별자로 읽는다. e 의 위치 -> 컬럼 x
    method_columns: HashMap<(u64, u64), Ident>,
    /// 테이블 힌트(`WITH (NOLOCK, INDEX(ix))`) 안 식별자의 위치: 컬럼 검사에서 뺀다
    hint_idents: HashSet<(u64, u64)>,
    /// 검사하는 DB 의 날짜 부분 표
    dateparts: Dateparts,
    /// 날짜 함수의 날짜 부분(`DATEADD(day, ...)` 의 day) 위치: 컬럼 검사에서 뺀다
    datepart_idents: HashSet<(u64, u64)>,
    /// `SET x = DEFAULT` 의 DEFAULT 위치: 컬럼이 아니라 기본값이다
    default_idents: HashSet<(u64, u64)>,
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
    /// 식별자 위치 -> 그 식별자를 감싼 SELECT 들의 (절, SELECT 번호), 바깥 SELECT 부터.
    /// SELECT 별칭을 그 절에서 쓸 수 있는지(DBMS 마다 다르다) 판단한다
    alias_uses: HashMap<(u64, u64), Vec<(Clause, usize)>>,
    /// GROUP BY / ORDER BY 의 항목 자체가 식별자 하나인 위치 (식 안이 아님)
    alias_bare: HashSet<(u64, u64)>,
    /// SELECT 번호별 별칭
    select_alias_sets: Vec<HashSet<String>>,
    /// ON 절에서 그 JOIN 에 참여하지 않은 같은 FROM 의 테이블을 가리킨 한정자
    /// (뒤에 나오는 테이블, 쉼표로 나뉜 다른 항목, 괄호 JOIN 바깥의 테이블)
    hidden_on_refs: Vec<Ident>,
    /// SELECT 번호별 FROM 의 이름과 USING / NATURAL JOIN 정보 (Oracle 은 그 컬럼에 한정자를 붙일 수 없다)
    select_joins: Vec<SelectJoins>,
    /// MySQL `INSERT ... SELECT ... ON DUPLICATE KEY UPDATE`: SELECT 의 시작 위치와, 그 FROM 도 보이는 갱신 절의 범위
    insert_source: Option<(Pos, usize)>,
    /// MySQL `VALUES (...) AS new(a, b)`: 행 별칭과 그 컬럼들
    row_alias: Option<(String, HashSet<String>)>,
    /// SQL Server: `UPDATE a SET ... FROM t a` 의 대상 a 위치. 테이블이 아니라 FROM 의 별칭이다
    alias_targets: HashSet<Pos>,
    /// SQL Server: OUTPUT 절이 볼 INSERT / UPDATE / DELETE / MERGE
    dml: Option<Dml>,
}

/// SQL Server 의 DML 과 그 대상
struct Dml {
    /// FROM 범위를 가진 쿼리
    frame: usize,
    /// 문장이 대상을 부르는 이름
    target: String,
    /// 대상 테이블. 인라인 뷰나 CTE 면 None (컬럼을 모름)
    table: Option<String>,
    inserted: bool,
    deleted: bool,
}

#[derive(Default)]
struct SelectJoins {
    /// FROM 에 올린 이름
    names: HashSet<String>,
    /// (테이블 이름, 컬럼): USING 으로 합친 컬럼
    using: HashSet<(String, String)>,
    /// NATURAL JOIN: (왼쪽 이름들, 오른쪽 이름)
    natural: Vec<(HashSet<String>, HashSet<String>)>,
}

/// SELECT 안에서 식별자가 나온 절
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Clause {
    Select,
    From,
    Where,
    GroupBy,
    Having,
    OrderBy,
}

impl Clause {
    fn name(self) -> &'static str {
        match self {
            Clause::Select => "the SELECT list",
            Clause::From => "the FROM clause",
            Clause::Where => "the WHERE clause",
            Clause::GroupBy => "GROUP BY",
            Clause::Having => "HAVING",
            Clause::OrderBy => "ORDER BY",
        }
    }
}

/// SELECT 목록의 컬럼 별칭을 그 절에서 쓸 수 있는지.
/// bare: GROUP BY / ORDER BY 항목이 별칭 하나뿐인지, nested: 그 절 안의 서브쿼리에서 썼는지.
/// 각 DB 에서 실행해 확인한 결과 (Oracle 26ai, SQL Server 2025, PostgreSQL 18, MySQL, SQLite 3.50):
/// - SQL Server: ORDER BY 에 단독으로 쓸 때만
/// - PostgreSQL: GROUP BY·ORDER BY 에 단독으로 쓸 때만 (HAVING 불가)
/// - Oracle: GROUP BY(단독, 23ai 부터)·HAVING·ORDER BY(식 안 포함). 서브쿼리 안은 불가
/// - MySQL: WHERE 와 같은 SELECT 목록만 불가 (SELECT 목록의 서브쿼리 안은 가능)
/// - SQLite: 같은 SELECT 목록만 불가 (WHERE 도 가능)
fn alias_allowed(kind: DatabaseKind, clause: Clause, bare: bool, nested: bool) -> bool {
    match kind {
        DatabaseKind::Mssql => clause == Clause::OrderBy && bare && !nested,
        DatabaseKind::Postgres => matches!(clause, Clause::GroupBy | Clause::OrderBy) && bare && !nested,
        DatabaseKind::Oracle => {
            !nested
                && match clause {
                    Clause::GroupBy => bare,
                    Clause::Having | Clause::OrderBy => true,
                    _ => false,
                }
        }
        DatabaseKind::Mysql => match clause {
            Clause::Where | Clause::From => false,
            Clause::Select => nested,
            _ => true,
        },
        DatabaseKind::Sqlite => clause != Clause::Select,
        _ => true,
    }
}

impl Default for Collector {
    fn default() -> Self {
        Collector {
            kind: None,
            row_idents: HashSet::new(),
            method_columns: HashMap::new(),
            hint_idents: HashSet::new(),
            dateparts: &[],
            datepart_idents: HashSet::new(),
            default_idents: HashSet::new(),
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
            alias_uses: HashMap::new(),
            alias_bare: HashSet::new(),
            select_alias_sets: Vec::new(),
            hidden_on_refs: Vec::new(),
            select_joins: Vec::new(),
            insert_source: None,
            row_alias: None,
            alias_targets: HashSet::new(),
            dml: None,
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

    /// SELECT 의 절마다 식별자 위치를 기록한다 (별칭을 쓸 수 있는 절인지 판단용)
    fn register_select(&mut self, sel: &Select, order_by: Option<&OrderBy>) {
        let n = self.select_alias_sets.len();
        let mut aliases = HashSet::new();
        for item in &sel.projection {
            if let SelectItem::ExprWithAlias { alias, .. } = item {
                aliases.insert(alias.value.to_lowercase());
            }
        }
        self.select_alias_sets.push(aliases);
        let mut mark = |node: &dyn VisitDyn, clause: Clause| {
            let mut ids = HashSet::new();
            node.visit_dyn(&mut HintIdents(&mut ids));
            for p in ids {
                self.alias_uses.entry(p).or_default().push((clause, n));
            }
        };
        for item in &sel.projection {
            mark(item, Clause::Select);
        }
        for twj in &sel.from {
            mark(twj, Clause::From);
        }
        let mut all = HashSet::new();
        for twj in &sel.from {
            twj_aliases(twj, &mut all);
        }
        let mut joins = SelectJoins::default();
        for twj in &sel.from {
            check_on_visibility(twj, &all, &mut self.hidden_on_refs, &mut joins);
        }
        joins.names = all;
        self.select_joins.push(joins);
        if let Some(w) = &sel.selection {
            mark(w, Clause::Where);
        }
        mark(&sel.group_by, Clause::GroupBy);
        if let Some(h) = &sel.having {
            mark(h, Clause::Having);
        }
        if let Some(ob) = order_by {
            mark(ob, Clause::OrderBy);
            if let OrderByKind::Expressions(items) = &ob.kind {
                self.alias_bare.extend(items.iter().filter_map(|o| match &o.expr {
                    Expr::Identifier(id) => Some(span_key(id)),
                    _ => None,
                }));
            }
        }
        if let GroupByExpr::Expressions(items, _) = &sel.group_by {
            self.alias_bare.extend(items.iter().filter_map(|e| match e {
                Expr::Identifier(id) => Some(span_key(id)),
                _ => None,
            }));
        }
    }

    /// SQL Server DML 의 대상을 찾는다. UPDATE 와 DELETE 는 대상 이름을 먼저 FROM 의 별칭에서 찾는다
    fn register_dml(&mut self, stmt: &Statement) {
        use sqlparser::ast::{FromTable, UpdateTableFromKind};
        // (이름, 부르는 이름이 따로 있으면 그것, FROM, inserted, deleted)
        let (factor, name, alias, from, inserted, deleted) = match stmt {
            Statement::Insert(Insert { table: TableObject::TableName(name), .. }) => (None, name, None, &[][..], true, false),
            Statement::Update { table, from, .. } => {
                let TableFactor::Table { name, alias, .. } = &table.relation else { return };
                let from = match from {
                    Some(UpdateTableFromKind::BeforeSet(f) | UpdateTableFromKind::AfterSet(f)) => f.as_slice(),
                    None => &[],
                };
                (Some(&table.relation), name, alias.as_ref(), from, true, true)
            }
            Statement::Delete(delete) => {
                let (FromTable::WithFromKeyword(from) | FromTable::WithoutKeyword(from)) = &delete.from;
                match (delete.tables.first(), from.first().map(|t| &t.relation)) {
                    (Some(name), _) => (None, name, None, from.as_slice(), false, true),
                    (None, Some(f @ TableFactor::Table { name, alias, .. })) => (Some(f), name, alias.as_ref(), &[][..], false, true),
                    _ => return,
                }
            }
            Statement::Merge { table: f @ TableFactor::Table { name, alias, .. }, .. } => (Some(f), name, alias.as_ref(), &[][..], true, true),
            _ => return,
        };
        let Some(id) = last_ident(name) else { return };
        // `UPDATE TOP (1) t SET ...` 를 파서는 별칭이 t 인 함수 TOP 으로 읽는다
        let top = alias.filter(|_| id.value.eq_ignore_ascii_case("top") && matches!(factor, Some(TableFactor::Table { args: Some(_), .. })));
        let id = top.map_or(id, |a| &a.name);
        let written = id.value.to_lowercase();
        let hit = (name.0.len() == 1 && (alias.is_none() || top.is_some()))
            .then(|| from.iter().find_map(|t| find_factor(t, &written)))
            .flatten();
        let table = match hit {
            Some(TableFactor::Table { name, args: None, .. }) => last_ident(name).map(|t| (t.value.to_lowercase(), name.0.len() == 1)),
            Some(_) => None,
            None => Some((written.clone(), name.0.len() == 1)),
        };
        if matches!(hit, Some(TableFactor::Table { alias: Some(_), .. })) || matches!(hit, Some(f) if !matches!(f, TableFactor::Table { .. })) {
            self.alias_targets.insert(span_key(id));
        }
        // `DELETE x FROM t a` 의 x 는 파서가 관계로 방문하지 않는다
        if hit.is_none() && matches!(stmt, Statement::Delete(d) if !d.tables.is_empty()) && !written.starts_with(['@', '#']) {
            self.tables.push(name.clone());
        }
        self.dml = Some(Dml {
            frame: self.current(None),
            target: top.or(alias).map_or(written, |a| a.name.value.to_lowercase()),
            table: table.filter(|(t, bare)| !(*bare && self.ctes.contains(t))).map(|(t, _)| t),
            inserted,
            deleted,
        });
    }

    /// SQL Server OUTPUT 절을 방문한다. 보이는 이름은 `inserted`, `deleted` 와 대상이 아닌 FROM (MERGE 는 USING) 의 테이블이다.
    /// SQL Server 2025 에서 확인: 대상 자신의 이름·별칭과 한정자 없는 컬럼은 쓸 수 없고, INSERT 에는 deleted, DELETE 에는 inserted 가 없다
    fn visit_output(&mut self, output: &mssql_syntax::Output) {
        let Some(dml) = self.dml.take() else { return };
        let from = &self.frames[dml.frame];
        let mut scope: Vec<_> = from.scope.iter().filter(|(name, _)| *name != dml.target).cloned().collect();
        for (name, _) in [("inserted", dml.inserted), ("deleted", dml.deleted)].iter().filter(|(_, visible)| *visible) {
            scope.insert(0, (name.to_string(), dml.table.clone()));
        }
        let opaque = from.opaque;
        self.frames.push(Frame { scope, opaque, output: true, ..Frame::default() });
        self.stack.push(self.frames.len() - 1);
        for item in &output.items {
            let _ = item.visit(self);
        }
        self.stack.pop();
        // 테이블 변수와 임시 테이블은 스키마 캐시에 없다
        self.tables.extend(output.into.iter().filter(|n| last_ident(n).is_some_and(|i| !i.value.starts_with(['@', '#']))).cloned());
        self.dml = Some(dml);
    }

    /// INSERT 의 갱신 절과 RETURNING 에서 쓸 수 있는 이름의 범위를 만든다. INSERT 의 다른 부분에서는 보이지 않는다.
    /// 각 DB 에서 실행해 확인한 결과 (PostgreSQL 18, SQLite 3.50, MySQL 26.10):
    /// - 갱신 절: 대상 테이블(별칭이 있으면 별칭만)과 `excluded`. MySQL 은 대상 테이블, 행 별칭, 원본 SELECT 의 FROM
    /// - RETURNING: `excluded` 는 쓸 수 없다. SQLite 는 별칭 대신 테이블 이름을, PostgreSQL 은 `old` 와 `new` 도 받는다
    fn register_insert(&mut self, insert: &Insert, kind: DatabaseKind) {
        let TableObject::TableName(name) = &insert.table else { return };
        let Some(id) = last_ident(name) else { return };
        let (table, alias) = match split_insert_alias(&id.value) {
            Some((t, a)) => (t.to_lowercase(), Some(a.to_lowercase())),
            None => (id.value.to_lowercase(), insert.table_alias.as_ref().map(|a| a.value.to_lowercase())),
        };
        let known = |name: &str| (name.to_string(), Some(table.clone()));
        let target = alias.as_deref().unwrap_or(&table);
        let q = self.current(None);
        let mut clauses = Vec::new();
        let assignments = match &insert.on {
            Some(OnInsert::OnConflict(OnConflict { action: OnConflictAction::DoUpdate(update), .. })) => &update.assignments,
            Some(OnInsert::DuplicateKeyUpdate(assignments)) => assignments,
            _ => &vec![],
        };
        let first = assignments.first().and_then(|a| match &a.target {
            AssignmentTarget::ColumnName(n) => n.0.first(),
            AssignmentTarget::Tuple(names) => names.first().and_then(|n| n.0.first()),
        });
        if let Some(start) = first.and_then(|p| p.as_ident()).map(span_key) {
            let mut scope = vec![known(target)];
            match (kind, &insert.insert_alias) {
                (DatabaseKind::Mysql, Some(row)) => {
                    let columns = row.col_aliases.as_deref().unwrap_or(&[]);
                    if let Some(row) = last_ident(&row.row_alias).map(|r| r.value.to_lowercase()) {
                        scope.push((row.clone(), columns.is_empty().then(|| table.clone())));
                        self.row_alias = (!columns.is_empty()).then(|| (row, columns.iter().map(|c| c.value.to_lowercase()).collect()));
                    }
                }
                (DatabaseKind::Mysql, None) => {}
                _ => scope.push(known("excluded")),
            }
            clauses.push((start, scope));
            if let (DatabaseKind::Mysql, Some(source)) = (kind, &insert.source) {
                if matches!(*source.body, SetExpr::Select(_)) {
                    self.insert_source = body_start(&source.body).map(|p| (p, self.frames.len()));
                }
            }
        }
        if let Some(start) = insert.returning.as_ref().and_then(first_position) {
            let scope = match kind {
                DatabaseKind::Postgres => vec![known(target), known("old"), known("new")],
                _ => vec![known(&table)],
            };
            clauses.push((start, scope));
        }
        for (start, scope) in clauses {
            self.frames.push(Frame { scope, insert_clause: true, ..Frame::default() });
            let f = self.frames.len() - 1;
            self.branches.entry(q).or_default().push((start, f));
        }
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

/// UPDATE 의 대입 값에서 기본값을 뜻하는 `DEFAULT` 들. 식의 일부(`DEFAULT + 1`)나 WHERE 에는 쓸 수 없다.
/// SQL Server·MySQL 은 값 전체가 DEFAULT 일 때만, PostgreSQL 은 괄호와 행 `(DEFAULT, 1)`, `ROW(DEFAULT, 1)` 에서도 받는다.
/// SQLite 는 받지 않고, Oracle 은 `oracle_syntax` 가 토큰에서 처리한다
fn default_values<'a>(value: &'a Expr, kind: DatabaseKind, out: &mut Vec<&'a Ident>) {
    use sqlparser::ast::{FunctionArg, FunctionArgExpr, FunctionArguments};
    let postgres = kind == DatabaseKind::Postgres;
    match value {
        Expr::Identifier(id) if id.quote_style.is_none() && id.value.eq_ignore_ascii_case("default") => {
            if matches!(kind, DatabaseKind::Mssql | DatabaseKind::Mysql | DatabaseKind::Postgres) {
                out.push(id);
            }
        }
        Expr::Nested(e) if postgres => default_values(e, kind, out),
        Expr::Tuple(items) if postgres => items.iter().for_each(|e| default_values(e, kind, out)),
        Expr::Function(f) if postgres && matches!(f.name.0.as_slice(), [n] if n.as_ident().is_some_and(|n| n.value.eq_ignore_ascii_case("row"))) => {
            if let FunctionArguments::List(list) = &f.args {
                for arg in &list.args {
                    if let FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) = arg {
                        default_values(e, kind, out);
                    }
                }
            }
        }
        _ => {}
    }
}

impl Visitor for Collector {
    type Break = ();

    fn pre_visit_statement(&mut self, stmt: &Statement) -> ControlFlow<()> {
        if let (Statement::Update { assignments, .. }, Some(kind)) = (stmt, self.kind) {
            let mut found = Vec::new();
            assignments.iter().for_each(|a| default_values(&a.value, kind, &mut found));
            self.default_idents.extend(found.into_iter().map(span_key));
        }
        if let (Statement::Insert(insert), Some(kind)) = (stmt, self.kind) {
            self.register_insert(insert, kind);
        }
        if self.kind == Some(DatabaseKind::Mssql) {
            self.register_dml(stmt);
        }
        ControlFlow::Continue(())
    }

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
        register_selects(self, &query.body, query.order_by.as_ref());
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
        if let Some((_, clause)) = self.insert_source.filter(|(p, _)| Some(*p) == start) {
            self.frames[clause].parent = Some(q);
            self.insert_source = None;
        }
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
                if let Some(id) = last_ident(name).filter(|id| !self.alias_targets.contains(&span_key(id))) {
                    let pos = Some(span_key(id));
                    let table = id.value.to_lowercase();
                    // `FROM emp@remote`: 별칭이 없으면 emp 로 부른다
                    let link = if self.kind == Some(DatabaseKind::Oracle) { db_link(name) } else { None };
                    let key = alias
                        .as_ref()
                        .map(|a| a.name.value.to_lowercase())
                        .unwrap_or_else(|| link.map_or_else(|| table.clone(), str::to_lowercase));
                    // CTE 를 가리키는 이름(스키마 없이 쓴 이름)은 같은 이름의 실제 테이블이 있어도 CTE 다:
                    // CTE 의 컬럼은 정의(첫 SELECT 의 컬럼 이름)에서 정해지므로 검사하지 않는다
                    let cte = name.0.len() == 1 && self.ctes.contains(&table);
                    // SQL Server 의 테이블 변수와 임시 테이블은 컬럼을 알 수 없다
                    let local = self.kind == Some(DatabaseKind::Mssql) && is_mssql_local_table(id);
                    if function || cte || local {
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
        if !last_ident(name).is_some_and(|id| self.alias_targets.contains(&span_key(id))) {
            self.tables.push(name.clone());
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match expr {
            // `(e.addr).city` (PostgreSQL 복합 타입 필드), `a['k'].b`: `.` 뒤의 이름은 컬럼이 아니라 필드다
            Expr::CompoundFieldAccess { access_chain, root } => {
                if let (Some(DatabaseKind::Oracle), Expr::Identifier(id), Some(sqlparser::ast::AccessExpr::Dot(Expr::Identifier(column)))) =
                    (self.kind, root.as_ref(), access_chain.first())
                {
                    self.method_columns.insert(span_key(id), column.clone());
                }
                for a in access_chain {
                    if let sqlparser::ast::AccessExpr::Dot(e) = a {
                        match e {
                            Expr::Identifier(id) => {
                                self.hint_idents.insert(span_key(id));
                            }
                            Expr::CompoundIdentifier(ids) => {
                                if let Some(id) = ids.first() {
                                    self.hint_idents.insert(span_key(id));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Expr::Function(f) => {
                if let Some(id) = datepart(f, self.dateparts) {
                    self.datepart_idents.insert(span_key(id));
                }
                if self.kind == Some(DatabaseKind::Oracle) {
                    self.row_idents.extend(row_argument(f).map(span_key));
                }
            }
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

/// FROM 항목(테이블, 인라인 뷰, 괄호 JOIN)이 범위에 올리는 이름
fn factor_aliases(tf: &TableFactor, out: &mut HashSet<String>) {
    match tf {
        TableFactor::NestedJoin { table_with_joins, alias } => {
            match alias {
                Some(a) => {
                    out.insert(a.name.value.to_lowercase());
                }
                None => twj_aliases(table_with_joins, out),
            }
        }
        TableFactor::Table { name, alias, .. } => {
            if let Some(n) = alias.as_ref().map(|a| &a.name).or_else(|| last_ident(name)) {
                out.insert(n.value.to_lowercase());
            }
        }
        TableFactor::Derived { alias, .. }
        | TableFactor::TableFunction { alias, .. }
        | TableFactor::Function { alias, .. }
        | TableFactor::UNNEST { alias, .. }
        | TableFactor::JsonTable { alias, .. } => {
            if let Some(a) = alias {
                out.insert(a.name.value.to_lowercase());
            }
        }
        _ => {}
    }
}

fn twj_aliases(twj: &sqlparser::ast::TableWithJoins, out: &mut HashSet<String>) {
    factor_aliases(&twj.relation, out);
    for j in &twj.joins {
        factor_aliases(&j.relation, out);
    }
}

/// FROM 항목에서 그 이름으로 부르는 테이블이나 인라인 뷰
fn find_factor<'a>(twj: &'a sqlparser::ast::TableWithJoins, name: &str) -> Option<&'a TableFactor> {
    std::iter::once(&twj.relation).chain(twj.joins.iter().map(|j| &j.relation)).find_map(|tf| match tf {
        TableFactor::NestedJoin { table_with_joins, alias: None } => find_factor(table_with_joins, name),
        _ => {
            let mut names = HashSet::new();
            factor_aliases(tf, &mut names);
            names.contains(name).then_some(tf)
        }
    })
}

/// ON 절은 그 JOIN 의 양쪽(지금까지 JOIN 한 테이블과 오른쪽 테이블)만 본다.
/// 같은 FROM 의 다른 이름(뒤의 JOIN, 쉼표 뒤·앞 항목, 괄호 JOIN 바깥)을 가리키면 기록한다.
/// Oracle·SQL Server·PostgreSQL·MySQL 에서 실행해 확인 (SQLite 는 허용)
fn check_on_visibility(twj: &sqlparser::ast::TableWithJoins, all: &HashSet<String>, out: &mut Vec<Ident>, joins: &mut SelectJoins) {
    use sqlparser::ast::{JoinConstraint, JoinOperator as J};
    let nested = |tf: &TableFactor, out: &mut Vec<Ident>, joins: &mut SelectJoins| {
        if let TableFactor::NestedJoin { table_with_joins, .. } = tf {
            check_on_visibility(table_with_joins, all, out, joins);
        }
    };
    let mut visible = HashSet::new();
    factor_aliases(&twj.relation, &mut visible);
    nested(&twj.relation, out, joins);
    for j in &twj.joins {
        let left = visible.clone();
        let mut right = HashSet::new();
        factor_aliases(&j.relation, &mut right);
        visible.extend(right.iter().cloned());
        nested(&j.relation, out, joins);
        let c = match &j.join_operator {
            J::Join(c) | J::Inner(c) | J::Left(c) | J::LeftOuter(c) | J::Right(c) | J::RightOuter(c) | J::FullOuter(c)
            | J::Semi(c) | J::LeftSemi(c) | J::RightSemi(c) | J::Anti(c) | J::LeftAnti(c) | J::RightAnti(c) => c,
            J::AsOf { constraint, .. } => constraint,
            _ => continue,
        };
        let expr = match c {
            JoinConstraint::On(expr) => expr,
            JoinConstraint::Using(cols) => {
                for col in cols.iter().filter_map(last_ident) {
                    joins.using.extend(visible.iter().map(|n| (n.clone(), col.value.to_lowercase())));
                }
                continue;
            }
            JoinConstraint::Natural => {
                joins.natural.push((left, right));
                continue;
            }
            JoinConstraint::None => continue,
        };
        let mut q = OnQualifiers::default();
        let _ = expr.visit(&mut q);
        for id in q.quals {
            let l = id.value.to_lowercase();
            if all.contains(&l) && !visible.contains(&l) && !q.inner.contains(&l) {
                out.push(id);
            }
        }
    }
}

/// ON 식의 한정자(`x.col` 의 x). ON 안 서브쿼리가 정의한 이름은 따로 모은다 (그 이름은 서브쿼리의 것)
#[derive(Default)]
struct OnQualifiers {
    quals: Vec<Ident>,
    inner: HashSet<String>,
}

impl Visitor for OnQualifiers {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        if let Expr::CompoundIdentifier(ids) = expr {
            if ids.len() >= 2 {
                self.quals.push(ids[0].clone());
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, tf: &TableFactor) -> ControlFlow<()> {
        factor_aliases(tf, &mut self.inner);
        ControlFlow::Continue(())
    }
}

/// Oracle: USING / NATURAL JOIN 으로 합친 컬럼에는 한정자를 붙일 수 없다 (ORA-25154, ORA-25155).
/// `qual.col` 의 qual 을 FROM 에 둔 SELECT(가장 안쪽부터)를 찾아 그 SELECT 의 JOIN 을 본다
fn oracle_join_column_qualifier(c: &Collector, chain: &[usize], ids: &[Ident], qual: &str, col: &str, schema: &Tables) -> Option<Marker> {
    let uses = c.alias_uses.get(&span_key(&ids[0]))?;
    let joins = uses.iter().rev().map(|(_, n)| &c.select_joins[*n]).find(|j| j.names.contains(qual))?;
    if joins.using.contains(&(qual.to_string(), col.to_string())) {
        return marker_for(&ids[0], format!("Column '{}' is part of a USING clause and cannot have a qualifier; write '{}' alone", ids[1].value, ids[1].value));
    }
    // NATURAL: 양쪽 테이블에 모두 있는 컬럼
    let table_of = |name: &str| chain.iter().find_map(|&f| c.frames[f].scope.iter().find(|(k, _)| k == name)).and_then(|(_, t)| t.as_ref()).and_then(|t| schema.get(t));
    let has = |names: &HashSet<String>| names.iter().any(|n| table_of(n).is_some_and(|cols| cols.contains(col)));
    for (left, right) in &joins.natural {
        let other = if right.contains(qual) { left } else if left.contains(qual) { right } else { continue };
        if table_of(qual).is_some_and(|cols| cols.contains(col)) && has(other) {
            return marker_for(&ids[0], format!("Column '{}' is used in a NATURAL join and cannot have a qualifier; write '{}' alone", ids[1].value, ids[1].value));
        }
    }
    None
}

/// Visit 을 dyn 으로 부르기 위한 래퍼 (절마다 타입이 다르다)
trait VisitDyn {
    fn visit_dyn(&self, v: &mut HintIdents<'_>);
}

impl<T: Visit> VisitDyn for T {
    fn visit_dyn(&self, v: &mut HintIdents<'_>) {
        let _ = self.visit(v);
    }
}

/// 쿼리 본문의 SELECT 들을 등록한다. ORDER BY 는 본문이 SELECT 하나일 때만 그 SELECT 의 것이다
/// (집합 연산의 ORDER BY 는 결과 컬럼 이름을 가리킨다)
fn register_selects(c: &mut Collector, body: &SetExpr, order_by: Option<&OrderBy>) {
    match body {
        SetExpr::Select(sel) => c.register_select(sel, order_by),
        SetExpr::SetOperation { left, right, .. } => {
            register_selects(c, left, None);
            register_selects(c, right, None);
        }
        _ => {}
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

/// 노드 안에서 가장 앞에 있는 이름이나 서브쿼리의 위치
fn first_position<T: Visit>(node: &T) -> Option<Pos> {
    struct Find(Option<Pos>);
    impl Find {
        fn add(&mut self, p: Pos) {
            if p.0 > 0 && self.0.is_none_or(|q| p < q) {
                self.0 = Some(p);
            }
        }
    }
    impl Visitor for Find {
        type Break = ();
        fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<()> {
            if let Some(p) = body_start(&q.body) {
                self.add(p);
            }
            ControlFlow::Continue(())
        }
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            match expr {
                Expr::Identifier(id) => self.add(span_key(id)),
                Expr::CompoundIdentifier(ids) => ids.first().into_iter().for_each(|id| self.add(span_key(id))),
                _ => {}
            }
            ControlFlow::Continue(())
        }
    }
    let mut f = Find(None);
    let _ = node.visit(&mut f);
    f.0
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

/// DB 의 시스템 카탈로그 오브젝트인지 (parts: 소문자 이름 부분, 마지막이 오브젝트)
fn is_system_object(kind: DatabaseKind, parts: &[String]) -> bool {
    let Some(name) = parts.last().map(String::as_str) else { return false };
    let schema = parts.len().checked_sub(2).map(|i| parts[i].as_str());
    match kind {
        // 데이터 딕셔너리 뷰(ALL_/USER_/DBA_/CDB_), 동적 성능 뷰(V$/GV$), SYS·SYSTEM 소유
        DatabaseKind::Oracle => {
            matches!(schema, Some("sys" | "system"))
                || ["all_", "user_", "dba_", "cdb_", "v$", "gv$", "v_$", "gv_$", "nls_", "session_"].iter().any(|p| name.starts_with(p))
                || matches!(name, "dict" | "dictionary" | "tab" | "cat" | "global_name" | "product_component_version")
        }
        // sys 카탈로그 뷰, INFORMATION_SCHEMA, 예전 호환 뷰(sysobjects 등)
        DatabaseKind::Mssql => matches!(schema, Some("sys" | "information_schema")) || (schema.is_none() && name.starts_with("sys")),
        DatabaseKind::Postgres => matches!(schema, Some("pg_catalog" | "information_schema")) || (schema.is_none() && name.starts_with("pg_")),
        DatabaseKind::Mysql => matches!(schema, Some("information_schema" | "performance_schema" | "mysql" | "sys")),
        DatabaseKind::Sqlite => name.starts_with("sqlite_"),
        _ => false,
    }
}

/// Oracle 제공 패키지 이름의 접두사와 이름 (SYS 등 캐시하지 않는 스키마의 패키지)
const ORACLE_SUPPLIED_PACKAGE_PREFIXES: &[&str] = &["dbms_", "utl_", "owa_", "apex_", "sdo_", "ctx_", "wpg_"];
const ORACLE_SUPPLIED_PACKAGES: &[&str] = &["htp", "htf", "owa", "standard"];

/// (괄호 없이 쓰는 내장 함수는 DBMS 마다 다르므로 함수 자료에서 본다: [`db_core::is_bare_builtin`])
const BUILTIN_IDENTS: &[&str] = &["true", "false", "null", "rowid", "rownum"];

/// Oracle 계층 쿼리(CONNECT BY) 의사 컬럼
const ORACLE_HIERARCHY_IDENTS: &[&str] = &["level", "connect_by_isleaf", "connect_by_iscycle"];

/// Oracle 의사 컬럼: 테이블 별칭을 붙여도 된다 (`e.ORA_ROWSCN`)
const ORACLE_PSEUDO_COLUMNS: &[&str] = &["ora_rowscn", "object_value"];

/// Oracle 의 이름으로 쓴 숫자 (컬럼이 아니다)
const ORACLE_NUMBER_NAMES: &[&str] = &["binary_float_nan", "binary_float_infinity", "binary_double_nan", "binary_double_infinity"];

/// PostgreSQL: 모든 테이블에 있는 시스템 컬럼
const PG_SYSTEM_COLUMNS: &[&str] = &["ctid", "xmin", "xmax", "cmin", "cmax", "tableoid"];

/// SQL Server: `OUTPUT` 에서 컬럼 이름이 아니어도 쓸 수 있는 단어 (괄호 없는 함수)
const MSSQL_OUTPUT_FUNCTIONS: &[&str] = &["current_timezone"];

/// SQL Server 테이블 변수(`@t`)나 임시 테이블(`#t`, `##t`)인지. 스키마 캐시에 없다
fn is_mssql_local_table(id: &Ident) -> bool {
    id.value.starts_with('#') || (id.quote_style.is_none() && id.value.starts_with('@'))
}

/// 스키마 캐시에, 같은 글의 앞 문장이 만들거나 바꾼 테이블을 더한 것
struct Tables<'a> {
    cached: &'a Schema,
    /// 앞 문장이 만들거나 바꾼 테이블과 뷰. 컬럼을 모르면 빈 목록 (컬럼을 검사하지 않는다)
    made: Schema,
    /// 앞 문장이 지운 이름: 다시 만들면 새 컬럼만 있다
    dropped: HashSet<String>,
}

/// 스키마까지만 붙인 테이블 이름. 다른 DB 의 테이블(3 부분 이상)과 임시 테이블(`#t`)은 이름만으로 검사하지 않는다
fn local_name(name: &ObjectName) -> Option<String> {
    last_ident(name).filter(|id| name.0.len() < 3 && !id.value.starts_with('#')).map(|id| id.value.to_lowercase())
}

impl Tables<'_> {
    fn get(&self, table: &str) -> Option<&HashSet<String>> {
        self.made.get(table).or_else(|| self.cached.get(table))
    }

    /// 테이블을 만든다. 지우지 않은 같은 이름이 이미 있으면(`IF NOT EXISTS`, 다른 스키마 등) 어느 쪽인지 모르므로 컬럼을 합친다
    fn make(&mut self, name: &ObjectName, mut columns: HashSet<String>) {
        let Some(table) = local_name(name) else { return };
        if !self.dropped.remove(&table) {
            match self.get(&table) {
                Some(old) if old.is_empty() => columns.clear(),
                Some(old) if !columns.is_empty() => columns.extend(old.iter().cloned()),
                _ => {}
            }
        }
        self.made.insert(table, columns);
    }

    /// 문장이 만들거나 바꾼 테이블을 다음 문장들이 알게 한다. `nested` 면 실행되지 않을 수도 있는 문장이다
    fn follow(&mut self, stmt: &Statement, nested: bool, kind: DatabaseKind) {
        use sqlparser::ast::{AlterTableOperation, ObjectType};
        let lower = |id: &Ident| id.value.to_lowercase();
        match stmt {
            Statement::CreateTable(t) => {
                let known = t.query.is_none() && t.like.is_none() && t.clone.is_none();
                self.make(&t.name, t.columns.iter().filter(|_| known).map(|c| lower(&c.name)).collect());
            }
            Statement::CreateView { name, .. } | Statement::CreateVirtualTable { name, .. } => self.make(name, HashSet::new()),
            // `SELECT ... INTO t`: 이름은 첫 가지에 적는다
            Statement::Query(q) => {
                let mut body = q.body.as_ref();
                while let SetExpr::SetOperation { left, .. } = body {
                    body = left;
                }
                if let SetExpr::Select(s) = body {
                    s.into.iter().for_each(|into| self.make(&into.name, HashSet::new()));
                }
            }
            Statement::AlterTable { name, operations, .. } => {
                let Some(table) = local_name(name) else { return };
                let Some(mut columns) = self.get(&table).cloned() else { return };
                let known = !columns.is_empty();
                // 이 글에서 만든 테이블이면 지운 컬럼도 안다. 캐시에도 있으면 같은 이름의 다른 테이블일 수 있어 그대로 둔다
                let drops = kind == DatabaseKind::Mssql && !nested && !self.cached.contains_key(&table);
                for op in operations {
                    match op {
                        AlterTableOperation::AddColumn { column_def, .. } if known => drop(columns.insert(lower(&column_def.name))),
                        AlterTableOperation::DropColumn { column_name, .. } if drops => drop(columns.remove(&lower(column_name))),
                        AlterTableOperation::RenameColumn { new_column_name: new, .. } | AlterTableOperation::ChangeColumn { new_name: new, .. } if known => {
                            columns.insert(lower(new));
                        }
                        AlterTableOperation::RenameTable { table_name } => self.make(table_name, columns.clone()),
                        _ => {}
                    }
                }
                self.made.insert(table, columns);
            }
            Statement::RenameTable(pairs) => {
                for p in pairs {
                    let columns = local_name(&p.old_name).and_then(|t| self.get(&t).cloned()).unwrap_or_default();
                    self.make(&p.new_name, columns);
                }
            }
            Statement::Drop { object_type: ObjectType::Table | ObjectType::View, names, .. } => {
                for table in names.iter().filter_map(local_name) {
                    if !nested {
                        self.made.remove(&table);
                    }
                    self.dropped.insert(table);
                }
            }
            _ => {}
        }
    }
}

fn check_schema(
    statements: &[Statement],
    outputs: &[(usize, mssql_syntax::Output)],
    nested: &HashSet<usize>,
    schema: &Schema,
    names: &Names,
    kind: DatabaseKind,
) -> Vec<Marker> {
    let mut markers = Vec::new();
    let mut schema = Tables { cached: schema, made: Schema::new(), dropped: HashSet::new() };

    for (n, stmt) in statements.iter().enumerate() {
        // 이 문장이 만드는 테이블은 다음 문장부터 안다
        if let Some(previous) = n.checked_sub(1) {
            schema.follow(&statements[previous], nested.contains(&previous), kind);
        }
        let schema = &schema;
        let outputs = || outputs.iter().filter(move |(at, _)| *at == n).map(|(_, o)| o);
        // SQL Server 의 MERGE 는 OUTPUT 절만 검사한다
        let output_only = kind == DatabaseKind::Mssql && matches!(stmt, Statement::Merge { .. }) && outputs().next().is_some();
        // DDL 은 새 테이블/컬럼을 만들 수 있으므로 검증 대상에서 제외
        let dml = matches!(stmt, Statement::Query(_) | Statement::Insert(_) | Statement::Update { .. } | Statement::Delete(_));
        if !(dml || output_only || (kind == DatabaseKind::Oracle && matches!(stmt, Statement::Merge { .. }))) {
            continue;
        }

        let mut c = Collector { kind: Some(kind), dateparts: dateparts_for(kind), ..Collector::default() };
        let _ = stmt.visit(&mut c);
        if output_only {
            c.tables.clear();
            c.idents.clear();
            c.hidden_on_refs.clear();
        }
        outputs().for_each(|o| c.visit_output(o));

        // 1) 존재하지 않는 테이블
        for name in &c.tables {
            let Some(id) = last_ident(name) else { continue };
            let shown = split_insert_alias(&id.value).map_or(id.value.as_str(), |(t, _)| t);
            let lower = shown.to_lowercase();
            // DB 링크의 테이블 (`emp@remote`): 다른 DB 라 있는지 알 수 없다
            if kind == DatabaseKind::Oracle && db_link(name).is_some() {
                continue;
            }
            if c.ctes.contains(&lower) || c.function_names.contains(&span_key(id)) || (kind == DatabaseKind::Mssql && is_mssql_local_table(id)) {
                continue;
            }
            // DUAL: Oracle(SYS.DUAL, 공용 시노님)·MySQL 의 한 행짜리 의사 테이블. 스키마 캐시에는 없다
            if lower == "dual" && matches!(kind, DatabaseKind::Oracle | DatabaseKind::Mysql) {
                continue;
            }
            let mut parts: Vec<String> = name.0.iter().filter_map(|p| p.as_ident()).map(|i| i.value.to_lowercase()).collect();
            if let Some(last) = parts.last_mut() {
                last.clone_from(&lower);
            }
            // 시스템 카탈로그 (스키마 캐시에 없다): 컬럼도 검사하지 않는다
            if is_system_object(kind, &parts) {
                continue;
            }
            // 서버·DB 를 붙인 이름(3 부분 이상)과 캐시하지 않은 스키마의 테이블은 있는지 알 수 없다
            if parts.len() >= 3 || (parts.len() == 2 && !names.schemas.is_empty() && !names.schemas.contains(&parts[0])) {
                continue;
            }
            if schema.get(&lower).is_none() {
                if let Some(m) = marker_for(id, format!("Unknown table '{shown}'")) {
                    markers.push(m);
                }
            }
        }

        // 2) ON 절이 볼 수 없는 같은 FROM 의 테이블 (SQLite 는 허용)
        if kind != DatabaseKind::Sqlite {
            for id in &c.hidden_on_refs {
                if let Some(m) = marker_for(id, format!("Table or alias '{}' is not visible in this ON clause; it is not part of this join", id.value)) {
                    markers.push(m);
                }
            }
        }

        // 3) 존재하지 않는 컬럼: 식별자가 나온 쿼리의 범위부터 바깥 쪽으로 찾는다
        for (ids, frame) in &c.idents {
            let chain = c.chain(*frame);
            let in_scope = |name: &str| chain.iter().any(|&f| c.frames[f].scope.iter().any(|(k, _)| k == name));
            // 메서드를 부른 `별칭.컬럼` 은 두 부분 이름으로 검사한다
            let method = match ids.as_slice() {
                [id] if in_scope(&id.value.to_lowercase()) => c.method_columns.get(&span_key(id)).map(|column| vec![id.clone(), column.clone()]),
                _ => None,
            };
            let ids = method.as_ref().unwrap_or(ids);
            let unresolved = chain.iter().any(|&f| c.frames[f].unresolved);
            let opaque = chain.iter().any(|&f| c.frames[f].opaque);
            let known_scope: Vec<&(String, Option<String>)> =
                chain.iter().flat_map(|&f| c.frames[f].scope.iter()).filter(|(_, t)| t.is_some()).collect();
            let Some(last) = ids.last() else { continue };
            if ids.first().is_some_and(|id| c.hint_idents.contains(&span_key(id))) {
                continue;
            }
            if ids.first().is_some_and(|id| c.datepart_idents.contains(&span_key(id)) || c.default_idents.contains(&span_key(id))) {
                continue;
            }
            // 따옴표 식별자는 문자열 리터럴일 수 있어 제외 (SQLite/MySQL)
            if last.quote_style == Some('"') && matches!(kind, DatabaseKind::Sqlite | DatabaseKind::Mysql) {
                continue;
            }
            let lname = last.value.to_lowercase();
            // MySQL 변수 `@x`, `@@session.sql_mode`
            if kind == DatabaseKind::Mysql && ids.first().is_some_and(|id| id.quote_style.is_none() && id.value.starts_with('@')) {
                continue;
            }
            // SQL Server 변수 `@x`, 시스템 함수 `@@ROWCOUNT`
            if kind == DatabaseKind::Mssql
                && ids.len() == 1
                && last.quote_style.is_none()
                && lname.starts_with('@')
            {
                continue;
            }
            // 괄호 없는 내장 함수 `SYSDATE`, `CURRENT_USER`
            if ids.len() == 1 && last.quote_style.is_none() && db_core::is_bare_builtin(kind, &lname) {
                continue;
            }
            if BUILTIN_IDENTS.contains(&lname.as_str())
                || (kind == DatabaseKind::Oracle
                    && (ORACLE_PSEUDO_COLUMNS.contains(&lname.as_str())
                        || (ids.len() == 1
                            && (ORACLE_HIERARCHY_IDENTS.contains(&lname.as_str())
                                || (last.quote_style.is_none() && ORACLE_NUMBER_NAMES.contains(&lname.as_str()))
                                || (c.row_idents.contains(&span_key(last)) && in_scope(&lname))))))
            {
                continue;
            }

            if ids.len() == 1 {
                if c.frames[*frame].insert_clause {
                    continue;
                }
                // OUTPUT 의 컬럼에는 한정자가 꼭 있어야 한다 (Msg 207). 한정자가 없는 것은 변수와 함수뿐이다
                if c.frames[*frame].output {
                    if !MSSQL_OUTPUT_FUNCTIONS.contains(&lname.as_str()) {
                        markers.extend(marker_for(last, format!("Unknown column '{}'", last.value)));
                    }
                    continue;
                }
                if unresolved || known_scope.is_empty() {
                    continue;
                }
                // PostgreSQL: 테이블 이름·별칭만 쓰면 그 행 전체 (`row_to_json(e)`, `SELECT e FROM emp e`)
                if kind == DatabaseKind::Postgres && chain.iter().any(|&f| c.frames[f].scope.iter().any(|(k, _)| *k == lname)) {
                    continue;
                }
                let found = known_scope.iter().any(|(_, t)| {
                    t.as_ref()
                        .and_then(|t| schema.get(t))
                        .map(|cols| cols.is_empty() || cols.contains(&lname))
                        .unwrap_or(true) // 스키마에 없는 테이블은 위에서 이미 보고됨
                });
                if found {
                    continue;
                }
                // SELECT 목록의 컬럼 별칭: 별칭을 정의한 가장 안쪽 SELECT 의 어느 절에서 썼는지로 판단한다
                let key = span_key(last);
                let uses = c.alias_uses.get(&key).map(Vec::as_slice).unwrap_or(&[]);
                let hit = uses.iter().enumerate().rev().find(|(_, (_, s))| c.select_alias_sets[*s].contains(&lname));
                let message = match hit {
                    Some((i, &(clause, _))) => {
                        let nested = i + 1 < uses.len();
                        let bare = !nested && c.alias_bare.contains(&key);
                        if alias_allowed(kind, clause, bare, nested) {
                            continue;
                        }
                        let place = if nested {
                            "in a subquery in"
                        } else if matches!(clause, Clause::GroupBy | Clause::OrderBy) && !bare && alias_allowed(kind, clause, true, false) {
                            "in an expression in"
                        } else {
                            "in"
                        };
                        format!("Column alias '{}' cannot be used {} {}", last.value, place, clause.name())
                    }
                    // 집합 연산의 ORDER BY 등 절을 모르는 곳: 별칭이면 넘어간다
                    None if c.select_aliases.contains(&lname) => continue,
                    None => format!("Unknown column '{}'", last.value),
                };
                if let Some(m) = marker_for(last, message) {
                    markers.push(m);
                }
            } else if ids.len() == 2 {
                let qual = ids[0].value.to_lowercase();
                // 가장 안쪽 쿼리의 같은 별칭이 먼저다
                let Some((_, table)) = chain.iter().find_map(|&f| c.frames[f].scope.iter().find(|(k, _)| *k == qual)) else {
                    // Oracle 패키지: `pkg.f` 는 괄호 없이 부른 서브프로그램. 상수·변수는 SQL 에서 쓸 수 없다 (ORA-06553 PLS-221)
                    if let Some(members) = names.packages.get(&qual) {
                        if !members.contains(&lname) {
                            if let Some(m) = marker_for(last, format!("Unknown function '{}' in package '{}'", last.value, ids[0].value)) {
                                markers.push(m);
                            }
                        }
                        continue;
                    }
                    // 스키마 이름: `schema.f` (괄호 없는 함수 호출), `schema.seq` 등 테이블이 아닌 오브젝트
                    if names.schemas.contains(&qual) {
                        continue;
                    }
                    // Oracle 제공 패키지 (SYS 소유, 공용 시노님으로 부른다: `DBMS_RANDOM.VALUE`). 캐시하지 않는 스키마라 이름으로 본다
                    if kind == DatabaseKind::Oracle && (ORACLE_SUPPLIED_PACKAGE_PREFIXES.iter().any(|p| qual.starts_with(p)) || ORACLE_SUPPLIED_PACKAGES.contains(&qual.as_str())) {
                        continue;
                    }
                    // 정의되지 않은 별칭/테이블 한정자. 인라인 뷰·CTE 는 별칭으로 범위에 있으므로,
                    // 별칭 없는 소스가 있을 때와 시퀀스(`seq.NEXTVAL`)만 건너뛴다
                    if !opaque && !c.ctes.contains(&qual) && !matches!(lname.as_str(), "nextval" | "currval") {
                        if let Some(m) = marker_for(&ids[0], format!("Unknown table or alias '{}'", ids[0].value)) {
                            markers.push(m);
                        }
                    }
                    continue;
                };
                let Some(table) = table else {
                    if c.row_alias.as_ref().is_some_and(|(alias, columns)| *alias == qual && !columns.contains(&lname)) {
                        markers.extend(marker_for(last, format!("Unknown column '{}' in row alias '{}'", last.value, ids[0].value)));
                    }
                    continue;
                };
                if kind == DatabaseKind::Oracle {
                    if let Some(m) = oracle_join_column_qualifier(&c, &chain, ids, &qual, &lname, schema) {
                        markers.push(m);
                        continue;
                    }
                }
                // PostgreSQL: `t.f` 는 함수 `f(t)` 호출과 같다 (컬럼이 없으면 그 이름의 함수)
                if kind == DatabaseKind::Postgres && names.routines.contains(&lname) {
                    continue;
                }
                // `RETURNING (t.xmax = 0) AS inserted`. excluded 에는 시스템 컬럼이 없다
                if kind == DatabaseKind::Postgres && c.frames[*frame].insert_clause && qual != "excluded" && PG_SYSTEM_COLUMNS.contains(&lname.as_str()) {
                    continue;
                }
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
            } else {
                // 3 부분 이상
                let find = |key: &str| chain.iter().find_map(|&f| c.frames[f].scope.iter().find(|(k, _)| k == key));
                let unknown_col = |id: &Ident, table: &str| {
                    let cols = schema.get(table)?;
                    if cols.is_empty() || cols.contains(&id.value.to_lowercase()) {
                        return None;
                    }
                    marker_for(id, format!("Unknown column '{}' in table '{}'", id.value, table))
                };
                let first = ids[0].value.to_lowercase();
                if let Some((_, table)) = find(&first) {
                    // `alias.col.attr...`: Oracle 객체 속성·JSON 점 표기 (별칭이 필수). 둘째 부분만 컬럼으로 본다
                    if let Some(m) = table.as_deref().and_then(|t| unknown_col(&ids[1], t)) {
                        markers.push(m);
                    }
                } else if let Some((_, table)) = find(&ids[ids.len() - 2].value.to_lowercase()) {
                    // `schema.table.col`, SQL Server `db.schema.table.col`: FROM 에 별칭 없이 쓴 테이블
                    if let Some(m) = table.as_deref().and_then(|t| unknown_col(last, t)) {
                        markers.push(m);
                    } else if kind == DatabaseKind::Mssql {
                        // SQL Server: 3·4 부분 컬럼 이름은 deprecated (표준은 2 부분)
                        let s = ids[0].span;
                        if s.start.line > 0 && s.start.line == last.span.end.line {
                            markers.push(Marker {
                                line: s.start.line,
                                start_col: s.start.column,
                                end_col: last.span.end.column,
                                message: "More than two-part column name is deprecated; use table.column or alias.column".to_string(),
                                severity: Some("warning"),
                            });
                        }
                    }
                } else if ids.len() == 3 && names.schemas.contains(&first) {
                    // `schema.pkg.f` (괄호 없는 패키지 함수)
                    let pkg = ids[1].value.to_lowercase();
                    if names.packages.get(&pkg).is_some_and(|members| !members.contains(&lname)) {
                        if let Some(m) = marker_for(last, format!("Unknown function '{}' in package '{}'", last.value, ids[1].value)) {
                            markers.push(m);
                        }
                    }
                }
                // 그 밖(`schema.seq.NEXTVAL`, 캐시하지 않은 DB·스키마의 이름 등)은 무엇인지 알 수 없어 검사하지 않는다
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

    fn marks(sql: &str, kind: DatabaseKind) -> Vec<String> {
        validate(sql, kind, Some(&schema())).into_iter().map(|m| format!("{}:{} {}", m.line, m.start_col, m.message)).collect()
    }

    /// 내장 함수의 특별한 인자 문법에 거짓 오류를 내지 않는다 (모양은 builtins/*.json 의 공식 문서 문법)
    #[test]
    fn builtin_special_syntax() {
        use DatabaseKind::{Mssql, Mysql, Oracle, Postgres, Sqlite};
        let cases: &[(DatabaseKind, &[&str])] = &[
            (Oracle, &[
                "SELECT LISTAGG(name, ',' ON OVERFLOW TRUNCATE '...' WITH COUNT) WITHIN GROUP (ORDER BY id) FROM users",
                "SELECT LISTAGG(DISTINCT name, ',') WITHIN GROUP (ORDER BY name) OVER (PARTITION BY id) FROM users",
                "SELECT TRIM(LEADING 'x' FROM name), TRIM(BOTH FROM name) FROM users",
                "SELECT EXTRACT(YEAR FROM SYSDATE), CAST(name AS NUMBER DEFAULT 0 ON CONVERSION ERROR) FROM users",
                "SELECT j.a FROM users u, JSON_TABLE(u.name, '$' COLUMNS (a NUMBER PATH '$.a' NULL ON ERROR, NESTED PATH '$.b[*]' COLUMNS (c VARCHAR2(10) PATH '$'))) j",
                "SELECT x.a FROM users u, XMLTABLE('/r' PASSING XMLTYPE(u.name) COLUMNS a NUMBER PATH 'a') x",
                "SELECT JSON_OBJECT('a' VALUE id, KEY 'b' VALUE name ABSENT ON NULL RETURNING CLOB) FROM users",
                "SELECT JSON_OBJECT(*) FROM users",
                "SELECT JSON_VALUE(name, '$.a' RETURNING NUMBER DEFAULT 0 ON ERROR) FROM users",
                "SELECT JSON_QUERY(name, '$.a' WITH CONDITIONAL WRAPPER) FROM users",
                "SELECT JSON_TRANSFORM(name, SET '$.a' = 1, REMOVE '$.b') FROM users",
                "SELECT JSON_ARRAYAGG(name ORDER BY id NULL ON NULL) FROM users",
                "SELECT MAX(name) KEEP (DENSE_RANK FIRST ORDER BY id) FROM users",
                "SELECT FIRST_VALUE(name IGNORE NULLS) OVER (ORDER BY id), LAG(name, 1, 'x') IGNORE NULLS OVER (ORDER BY id) FROM users",
                "SELECT DATEADD(DAY, 1, SYSDATE), DATEDIFF(MONTH, SYSDATE, SYSDATE), TIMESTAMPDIFF(HOUR, SYSDATE, SYSDATE) FROM users",
                "SELECT TO_VECTOR(name, 3, FLOAT32), TO_VECTOR(name, 3, FLOAT32, DENSE) FROM users",
                "SELECT VECTOR_DISTANCE(name, name, COSINE) FROM users",
                "SELECT TIME_BUCKET(SYSDATE, INTERVAL '5' MINUTE, SYSDATE, START), TIME_BUCKET(SYSDATE, INTERVAL '1' MONTH, SYSDATE ON OVERFLOW ROUND) FROM users",
                "SELECT FUZZY_MATCH(LEVENSHTEIN, name, 'x', EDIT_TOLERANCE 2), PHONIC_ENCODE(DOUBLE_METAPHONE, name) FROM users",
                "SELECT XMLELEMENT(\"a\", XMLATTRIBUTES(id AS \"i\"), name), XMLFOREST(id AS \"x\", name) FROM users",
                "SELECT XMLSERIALIZE(CONTENT XMLTYPE(name) AS CLOB INDENT SIZE = 2) FROM users",
                "SELECT XMLAGG(XMLELEMENT(\"a\", name) ORDER BY id) FROM users",
                "SELECT PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY id) FROM users",
                "SELECT TREAT(name AS JSON), VALIDATE_CONVERSION(name AS NUMBER) FROM users",
                "SELECT SYSTIMESTAMP, SESSIONTIMEZONE, DBTIMEZONE, UID, USER, CURRENT_DATE, LOCALTIMESTAMP FROM users",
                "SELECT GROUPING SETS_X FROM (SELECT GROUPING(id) SETS_X FROM users GROUP BY ROLLUP(id))",
                "SELECT ANY_VALUE(name), BIT_AND_AGG(id), CHECKSUM(id), SKEWNESS_POP(DISTINCT id) FROM users",
                "SELECT NVL2(name, 'a', 'b'), DECODE(id, 1, 'x', 'y'), TRANSLATE(name USING NCHAR_CS), CHR(65 USING NCHAR_CS) FROM users",
                "SELECT CLUSTER_ID(m USING *), PREDICTION(m USING id, name) FROM users",
            ]),
            (Mssql, &[
                "SELECT STRING_AGG(name, ',') WITHIN GROUP (ORDER BY id DESC) FROM users",
                "SELECT TRIM('x' FROM name), TRIM(LEADING 'x' FROM name) FROM users",
                "SELECT CAST(name AS int), TRY_CAST(name AS decimal(10,2)), CONVERT(varchar(10), id, 120), TRY_CONVERT(date, name), PARSE(name AS date USING 'en-US') FROM users",
                "SELECT JSON_OBJECT('a': id, 'b': name ABSENT ON NULL), JSON_ARRAY(id, name NULL ON NULL) FROM users",
                "SELECT j.a FROM users u CROSS APPLY OPENJSON(u.name) WITH (a int '$.a', b nvarchar(max) AS JSON) j",
                "SELECT s.value FROM users u CROSS APPLY STRING_SPLIT(u.name, ',') s",
                "SELECT value FROM GENERATE_SERIES(1, 10)",
                "SELECT IIF(id > 1, 'a', 'b'), CHOOSE(id, 'a', 'b'), GREATEST(id, 1), DATETRUNC(day, GETDATE()) FROM users",
                "SELECT FIRST_VALUE(name) IGNORE NULLS OVER (ORDER BY id) FROM users",
                "SELECT APPROX_PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY id) FROM users",
                "SELECT PERCENTILE_DISC(0.5) WITHIN GROUP (ORDER BY id) OVER (PARTITION BY name) FROM users",
                "SELECT CURRENT_TIMESTAMP, CURRENT_USER, SESSION_USER, SYSTEM_USER, USER, CURRENT_DATE, @@SPID FROM users",
                "SELECT NEXT VALUE FOR dbo.seq FROM users",
                "SELECT VECTOR_DISTANCE('cosine', CAST(name AS vector(3)), CAST(name AS vector(3))) FROM users",
                "SELECT id FROM users WHERE CONTAINS(name, 'x') AND FREETEXT(name, 'y') AND REGEXP_LIKE(name, 'z')",
                "SELECT k.[KEY] FROM CONTAINSTABLE(users, name, 'x') k",
                "SELECT c.chunk FROM users u CROSS APPLY AI_GENERATE_CHUNKS(SOURCE = u.name, CHUNK_TYPE = FIXED, CHUNK_SIZE = 10) c",
                "SELECT AI_GENERATE_EMBEDDINGS(name USE MODEL m) FROM users",
                "SELECT JSON_ARRAYAGG(name ORDER BY id), JSON_OBJECTAGG(name : id) FROM users",
                "SELECT JSON_VALUE(name, '$.a' RETURNING int) FROM users",
                "SELECT PRODUCT(DISTINCT id), CHECKSUM(*), COUNT_BIG(*) FROM users",
            ]),
            (Mysql, &[
                "SELECT GROUP_CONCAT(DISTINCT name ORDER BY id DESC SEPARATOR '; ') FROM users",
                "SELECT TRIM(LEADING 'x' FROM name), TRIM(BOTH FROM name), SUBSTRING(name FROM 2 FOR 3), POSITION('a' IN name) FROM users",
                "SELECT CAST(id AS CHAR(10)), CONVERT(name USING utf8mb4), CONVERT(id, SIGNED), CHAR(65, 66 USING utf8mb4) FROM users",
                "SELECT DATE_ADD(NOW(), INTERVAL 1 DAY), ADDDATE(NOW(), 3), EXTRACT(YEAR_MONTH FROM NOW()), TIMESTAMPDIFF(DAY, NOW(), NOW()) FROM users",
                "SELECT id FROM users WHERE MATCH (name) AGAINST ('x' IN BOOLEAN MODE)",
                "SELECT j.a FROM users u, JSON_TABLE(u.name, '$[*]' COLUMNS (n FOR ORDINALITY, a INT PATH '$.a' DEFAULT '0' ON EMPTY, NESTED PATH '$.b[*]' COLUMNS (c INT PATH '$'))) AS j",
                "SELECT JSON_VALUE(name, '$.a' RETURNING SIGNED NULL ON EMPTY) FROM users",
                "SELECT GET_FORMAT(DATE, 'USA'), WEIGHT_STRING(name AS CHAR(4)), INTERVAL(id, 1, 2), DEFAULT(name) FROM users",
                "SELECT CURRENT_DATE, CURRENT_TIME, CURRENT_TIMESTAMP(3), UTC_DATE, UTC_TIME, UTC_TIMESTAMP, LOCALTIME, LOCALTIMESTAMP, CURRENT_USER FROM users",
                "SELECT NTH_VALUE(name, 2) FROM FIRST RESPECT NULLS OVER (ORDER BY id) FROM users",
                "SELECT COUNT(DISTINCT id, name), ANY_VALUE(name), DISTANCE(name, name, 'DOT'), ETAG(id, name) FROM users",
                "INSERT INTO users (id, name) VALUES (1, 'a') ON DUPLICATE KEY UPDATE name = VALUES(name)",
            ]),
            (Postgres, &[
                "SELECT string_agg(name, ',' ORDER BY id) FILTER (WHERE id > 1), array_agg(DISTINCT name) FROM users",
                "SELECT trim(both 'x' from name), substring(name from 2 for 3), substring(name similar 'a' escape '#'), overlay(name placing 'x' from 2 for 1), position('a' in name) FROM users",
                "SELECT extract(epoch FROM now()), normalize(name, NFC), name IS NFC NORMALIZED FROM users",
                "SELECT j.a FROM users u, JSON_TABLE(u.name::jsonb, '$[*]' COLUMNS (n FOR ORDINALITY, a int PATH '$.a')) j",
                "SELECT x.a FROM users u, XMLTABLE('/r' PASSING u.name::xml COLUMNS a int PATH 'a') x",
                "SELECT json_object('a' VALUE id, 'b' : name ABSENT ON NULL RETURNING jsonb), json_array(id, name), json_arrayagg(name ORDER BY id) FROM users",
                "SELECT JSON_VALUE(name::jsonb, '$.a' RETURNING int DEFAULT 0 ON ERROR), JSON_QUERY(name::jsonb, '$.a' WITH WRAPPER), JSON_EXISTS(name::jsonb, '$.a') FROM users",
                "SELECT xmlelement(name foo, xmlattributes(id AS bar), name), xmlforest(id AS a), xmlserialize(CONTENT name::xml AS text), xmlparse(DOCUMENT name) FROM users",
                "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY id), mode() WITHIN GROUP (ORDER BY name) FROM users",
                "SELECT g FROM generate_series(1, 3) g",
                "SELECT u.id, t.v, t.ord FROM users u, unnest(ARRAY[1, 2]) WITH ORDINALITY AS t(v, ord)",
                "SELECT current_date, current_time, current_timestamp(3), localtime, localtimestamp, current_user, session_user, user, current_role, current_catalog, current_schema, system_user FROM users",
                "SELECT COLLATION FOR (name), error_on_null(name), uuidv7(), any_value(name) FROM users",
                "SELECT make_interval(days => 3), CAST(name AS int) FROM users",
                "SELECT lag(name) IGNORE NULLS OVER (ORDER BY id) FROM users",
            ]),
            (Sqlite, &[
                "SELECT group_concat(name, ',' ORDER BY id), string_agg(name, ','), iif(id > 1, 'a', 'b') FROM users",
                "SELECT e.value, e.key FROM users u, json_each(u.name) e",
                "SELECT value FROM json_each('[1,2]')",
                "SELECT CURRENT_DATE, CURRENT_TIME, CURRENT_TIMESTAMP, CAST(id AS TEXT) FROM users",
                "SELECT count(*) FILTER (WHERE id > 1), row_number() OVER (ORDER BY id), strftime('%Y', 'now') FROM users",
            ]),
        ];
        let mut wrong = Vec::new();
        for (kind, sqls) in cases {
            for sql in *sqls {
                for m in marks(sql, *kind) {
                    wrong.push(format!("{kind:?}: {sql}\n    {m}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// 문법이 틀렸거나 컬럼이 없으면 특별한 인자 안에서도 계속 알린다
    #[test]
    fn builtin_special_syntax_still_checks() {
        use DatabaseKind::{Mssql, Mysql, Oracle, Postgres};
        for (kind, sql, want) in [
            (Mssql, "SELECT PARSE(nope AS date USING 'en-US') FROM users", "Unknown column 'nope'"),
            (Mssql, "SELECT JSON_VALUE(nope, '$.a' RETURNING int) FROM users", "Unknown column 'nope'"),
            (Mysql, "SELECT JSON_VALUE(name, '$.a' DEFAULT nope ON EMPTY) FROM users", "Unknown column 'nope'"),
            (Mysql, "SELECT CHAR(nope USING utf8mb4) FROM users", "Unknown column 'nope'"),
            (Postgres, "SELECT xmlelement(name foo, nope) FROM users", "Unknown column 'nope'"),
            (Postgres, "SELECT make_interval(days => nope) FROM users", "Unknown column 'nope'"),
            (Postgres, "SELECT normalize(nope, NFC) FROM users", "Unknown column 'nope'"),
            (Oracle, "SELECT DATEADD(DAY, nope, SYSDATE) FROM users", "Unknown column 'nope'"),
            (Oracle, "SELECT DATEADD(DAYS, 1, SYSDATE) FROM users", "Unknown column 'DAYS'"),
        ] {
            assert!(marks(sql, kind).iter().any(|m| m.ends_with(want)), "{sql}: {:?}", marks(sql, kind));
        }
        for (kind, sql) in [
            (Mssql, "SELECT PARSE(name date) FROM users"),
            (Mysql, "SELECT CHAR(65 USING) FROM users"),
            (Postgres, "SELECT xmlelement(name foo bar) FROM users"),
            (Oracle, "SELECT TIME_BUCKET() + FUZZY_MATCH( FROM users"),
        ] {
            assert!(!marks(sql, kind).is_empty(), "{sql}");
        }
    }

    /// 단위나 키워드를 받는다고 적은 함수는 모두 함수 자료에 있다
    #[test]
    fn datepart_functions_exist_in_the_data() {
        for (kind, table) in [(DatabaseKind::Mssql, MSSQL_DATEPARTS), (DatabaseKind::Mysql, MYSQL_DATEPARTS)] {
            for f in table.iter().flat_map(|(_, names)| names.iter()) {
                assert!(db_core::builtins(kind).unwrap().get(f).is_some(), "{kind:?} {f}");
            }
        }
        for f in crate::oracle_syntax::keyword_arg_functions() {
            assert!(db_core::builtins(DatabaseKind::Oracle).unwrap().get(f).is_some(), "{f}");
        }
    }

    /// 괄호 없이 쓰는 함수는 그 DBMS 에서만 받아들인다
    #[test]
    fn bare_builtins_per_database() {
        use DatabaseKind::{Mssql, Mysql, Oracle, Postgres, Sqlite};
        for (kind, ok, bad) in [
            (Oracle, "sysdate", "utc_date"),
            (Mssql, "system_user", "sysdate"),
            (Mysql, "utc_timestamp", "sysdate"),
            (Postgres, "current_role", "sysdate"),
            (Sqlite, "current_time", "sysdate"),
        ] {
            assert!(marks(&format!("SELECT {ok} FROM users"), kind).is_empty(), "{kind:?} {ok}");
            assert_eq!(marks(&format!("SELECT {bad} FROM users"), kind), [format!("1:8 Unknown column '{bad}'")], "{kind:?}");
        }
    }

    #[test]
    fn on_conflict_names() {
        use DatabaseKind::{Mysql, Postgres, Sqlite};
        const INS: &str = "INSERT INTO users (id, name) VALUES (1, 'a') ON CONFLICT (id) DO UPDATE SET";
        const ALIASED: &str = "INSERT INTO users AS u (id, name) VALUES (1, 'a') ON CONFLICT (id) DO UPDATE SET";
        for kind in [Postgres, Sqlite] {
            for sql in [
                format!("{INS} name = excluded.name, email = users.email || excluded.email WHERE users.id < excluded.id"),
                format!("{ALIASED} name = excluded.name || u.name WHERE u.id > 0"),
                format!("{INS} (name, email) = (SELECT excluded.name, z.email FROM users z WHERE z.id = excluded.id AND z.id = users.id)"),
                format!("{INS} name = name || 'x' RETURNING users.id, name"),
                "INSERT INTO users (id) VALUES (1) RETURNING users.id".into(),
                "INSERT INTO users (id) VALUES (1) ON CONFLICT DO NOTHING".into(),
                "INSERT INTO users (id) SELECT u.id FROM users u WHERE true ON CONFLICT (id) DO UPDATE SET name = excluded.name".into(),
            ] {
                assert_eq!(marks(&sql, kind), Vec::<String>::new(), "{kind:?} {sql}");
            }
            for (sql, expected) in [
                (format!("{INS} name = excluded.nope"), "Unknown column 'nope' in table 'users'"),
                (format!("{INS} name = users.nope"), "Unknown column 'nope' in table 'users'"),
                (format!("{INS} name = 'x' WHERE excluded.nope > 0"), "Unknown column 'nope' in table 'users'"),
                (format!("{ALIASED} name = u.nope"), "Unknown column 'nope' in table 'users'"),
                // 별칭이 있으면 원래 이름은 쓸 수 없다
                (format!("{ALIASED} name = users.name"), "Unknown table or alias 'users'"),
                (format!("{INS} name = zz.name"), "Unknown table or alias 'zz'"),
                (format!("{INS} name = (SELECT z.nope FROM users z)"), "Unknown column 'nope' in table 'users'"),
                (format!("{INS} name = (SELECT nope FROM users z)"), "Unknown column 'nope'"),
                (format!("{INS} name = 'x' RETURNING excluded.id"), "Unknown table or alias 'excluded'"),
                (format!("{INS} name = 'x' RETURNING users.nope"), "Unknown column 'nope' in table 'users'"),
                // ON CONFLICT 밖
                ("SELECT excluded.id FROM users".into(), "Unknown table or alias 'excluded'"),
                ("UPDATE users SET name = excluded.name".into(), "Unknown table or alias 'excluded'"),
                ("INSERT INTO users (id) SELECT excluded.id FROM users WHERE true ON CONFLICT (id) DO UPDATE SET name = excluded.name".into(), "Unknown table or alias 'excluded'"),
                ("INSERT INTO nope AS u (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET name = u.name".into(), "Unknown table 'nope'"),
            ] {
                let found = marks(&sql, kind);
                assert_eq!(found.len(), 1, "{kind:?} {sql} {found:?}");
                assert!(found[0].ends_with(expected), "{kind:?} {sql} {found:?}");
            }
        }
        // RETURNING 의 이름은 DB 마다 다르다
        assert_eq!(marks(&format!("{ALIASED} name = 'x' RETURNING u.id, old.name, new.name, (u.xmax = 0) AS inserted"), Postgres), Vec::<String>::new());
        assert_eq!(marks(&format!("{ALIASED} name = 'x' RETURNING users.id"), Sqlite), Vec::<String>::new());
        assert_eq!(marks(&format!("{ALIASED} name = 'x' RETURNING users.id"), Postgres).len(), 1);
        assert_eq!(marks(&format!("{ALIASED} name = 'x' RETURNING u.id"), Sqlite).len(), 1);
        assert_eq!(marks(&format!("{INS} name = excluded.xmax"), Postgres).len(), 1);
        assert_eq!(marks("WITH up AS (INSERT INTO users (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET name = excluded.name RETURNING users.id) SELECT id FROM up", Postgres), Vec::<String>::new());
        // 위치는 그대로다. AS 가 다른 뜻이면 전과 같은 구문 오류다
        assert_eq!(marks("INSERT INTO users AS u (id)\nVALUES (1) ON CONFLICT (id) DO UPDATE SET name = u.nope", Sqlite), ["2:52 Unknown column 'nope' in table 'users'"]);
        for sql in ["INSERT INTO users AS SELECT 1", "INSERT INTO users u VALUES (1)", "INSERT INTO users AS u", "SELECT 1 INTO users AS u (id)"] {
            assert_eq!(marks(sql, Sqlite).len(), 1, "{sql}");
        }

        for sql in [
            "INSERT INTO users (id, name) VALUES (1, 'a') ON DUPLICATE KEY UPDATE name = VALUES(name), email = users.email",
            "INSERT INTO users (id, name) VALUES (1, 'a') AS new ON DUPLICATE KEY UPDATE name = CONCAT(new.name, users.name)",
            "INSERT INTO users (id, name) VALUES (1, 'a') AS new(a, b) ON DUPLICATE KEY UPDATE name = CONCAT(new.b, a)",
            "INSERT INTO users (id, name) SELECT s.id, s.name FROM users s ON DUPLICATE KEY UPDATE name = s.name",
            "INSERT INTO users (id, name) SELECT d.id, d.x FROM (SELECT id, name AS x FROM users) d ON DUPLICATE KEY UPDATE name = d.x",
        ] {
            assert_eq!(marks(sql, Mysql), Vec::<String>::new(), "{sql}");
        }
        for sql in [
            "INSERT INTO users (id) VALUES (1) AS new ON DUPLICATE KEY UPDATE name = new.nope",
            "INSERT INTO users (id) VALUES (1) AS new(a) ON DUPLICATE KEY UPDATE name = new.id",
            "INSERT INTO users (id) VALUES (1) ON DUPLICATE KEY UPDATE name = users.nope",
            "INSERT INTO users (id) VALUES (1) ON DUPLICATE KEY UPDATE name = excluded.name",
            "INSERT INTO users (id) SELECT s.id FROM users s ON DUPLICATE KEY UPDATE name = s.nope",
        ] {
            assert_eq!(marks(sql, Mysql).len(), 1, "{sql}");
        }
    }

    fn mssql_marks(sql: &str) -> Vec<String> {
        let mut s = schema();
        s.insert("log".into(), ["id", "output"].iter().map(|c| c.to_string()).collect());
        validate(sql, DatabaseKind::Mssql, Some(&s)).into_iter().map(|m| format!("{}:{} {}", m.line, m.start_col, m.message)).collect()
    }

    #[test]
    fn mssql_targets_named_by_a_from_alias() {
        for sql in [
            "UPDATE a SET a.name = 'x' FROM users a WHERE a.id = 1",
            "UPDATE [a] SET name = l.id FROM log l INNER JOIN users AS A WITH (ROWLOCK) ON l.id = a.id",
            "UPDATE a SET name = 'x' FROM log l JOIN (users a LEFT JOIN log m ON m.id = a.id) ON l.id = a.id",
            "UPDATE a SET a.n = 1 FROM (SELECT id, name AS n FROM users) a WHERE a.id = 1",
            "WITH c AS (SELECT id FROM users) UPDATE x SET id = 1 FROM c x JOIN log l ON l.id = x.id",
            "UPDATE TOP (5) a SET name = 'x' FROM users a",
            "DELETE a FROM users a WHERE a.id = 1",
            "DELETE FROM a FROM users a JOIN log l ON l.id = a.id",
            "DELETE FROM a WITH (ROWLOCK) FROM users a",
            "DELETE users WHERE id = 1",
            "DELETE users",
            "DELETE TOP (10) FROM users WHERE id = 1",
            "DELETE TOP (@n) PERCENT users",
            "WITH c AS (SELECT id, ROW_NUMBER() OVER (ORDER BY id) AS n FROM users) DELETE FROM c WHERE n > 1",
            "WITH c AS (SELECT id FROM users) DELETE a FROM users a JOIN c ON c.id = a.id",
            "WITH c AS (SELECT id FROM users) MERGE users t USING c s ON t.id = s.id WHEN MATCHED THEN DELETE;",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("UPDATE a SET name = 'x' FROM users b", "1:8 Unknown table 'a'"),
            ("UPDATE a SET name = 'x'", "1:8 Unknown table 'a'"),
            ("UPDATE dbo.a SET name = 'x' FROM users a", "1:12 Unknown table 'a'"),
            ("UPDATE a SET name = 'x' FROM nope a", "1:30 Unknown table 'nope'"),
            ("UPDATE a SET name = a.nope FROM users a", "1:23 Unknown column 'nope' in table 'users'"),
            ("DELETE FROM a FROM users a WHERE a.nope = 1", "1:36 Unknown column 'nope' in table 'users'"),
            ("DELETE FROM a FROM users b", "1:13 Unknown table 'a'"),
            ("DELETE nope WHERE id = 1", "1:8 Unknown table 'nope'"),
            ("DELETE users WHERE nope = 1", "1:20 Unknown column 'nope'"),
            ("WITH c AS (SELECT nope FROM users) DELETE FROM c", "1:19 Unknown column 'nope'"),
            // 다른 구문 오류는 같은 자리에
            ("DELETE a FROM users a WHERE a.id = = 1", "1:36 Expected: an expression, found: ="),
            ("WITH c AS (SELECT id FROM users) DELETE FROM c WHERE (id = 1", "1:60 Expected: ), found: EOF"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
        assert_eq!(mssql_marks("DELETE FRM users WHERE id = 1").len(), 1);
        // 다른 DB 는 이 문법을 받지 않는다
        for kind in [DatabaseKind::Postgres, DatabaseKind::Mysql, DatabaseKind::Sqlite] {
            assert_eq!(marks("UPDATE a SET name = 'x' FROM users a", kind).len(), 1, "{kind:?}");
            assert_eq!(marks("UPDATE users SET name = 'x' OUTPUT inserted.id", kind).len(), 1, "{kind:?}");
        }
    }

    #[test]
    fn mssql_output_clause() {
        for sql in [
            "INSERT INTO users (id) OUTPUT inserted.id, inserted.name AS n VALUES (1)",
            "INSERT users OUTPUT inserted.* DEFAULT VALUES",
            "INSERT INTO users (id) OUTPUT inserted.id INTO @t SELECT id FROM log",
            "INSERT INTO users (id) OUTPUT inserted.id INTO log (id) VALUES (1), (2)",
            "INSERT INTO users (id) OUTPUT inserted.id INTO @t (SELECT id FROM log)",
            "UPDATE users SET name = 'x' OUTPUT deleted.name, INSERTED.name, [inserted].[id] + 1, 'k', GETDATE(), @v, SYSTEM_USER WHERE id = 1",
            "UPDATE a SET name = 'x' OUTPUT l.id, inserted.id INTO #t FROM users a JOIN log l ON l.id = a.id",
            "UPDATE users SET name = 'x' OUTPUT inserted.id INTO log (id) OUTPUT deleted.id WHERE id = 1",
            "UPDATE TOP (1) users SET name = 'x' OUTPUT inserted.id",
            "DELETE FROM users OUTPUT deleted.id WHERE id = 1",
            "DELETE users OUTPUT deleted.id",
            "DELETE TOP (1) FROM users WITH (ROWLOCK, READPAST) OUTPUT deleted.* INTO @t",
            "DELETE FROM a OUTPUT deleted.id, l.id FROM users a JOIN log l ON l.id = a.id WHERE a.id = 1",
            "WITH c AS (SELECT id AS x FROM users) UPDATE c SET x = 1 OUTPUT inserted.x",
            "WITH c AS (SELECT id AS x FROM users) DELETE FROM c OUTPUT deleted.x WHERE x > 1",
            "MERGE INTO users AS t USING log AS s ON t.id = s.id WHEN MATCHED THEN UPDATE SET name = 'x' WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id) OUTPUT $action, inserted.id, deleted.name, s.id;",
            "MERGE users t USING log s ON t.id = s.id WHEN MATCHED THEN DELETE OUTPUT deleted.id INTO @t (id);",
            "UPDATE users SET name = 'x' OUTPUT inserted.id; DELETE users OUTPUT deleted.id; SELECT id FROM users",
            // 이름이 output 인 컬럼, 테이블 별칭, 컬럼 별칭
            "SELECT output, l.output o FROM log l WHERE output = 1 ORDER BY output",
            "UPDATE log SET output = output OUTPUT inserted.output WHERE output = 1",
            "UPDATE log SET output = CASE WHEN id = 1 THEN output END WHERE id = 1 AND output IS NULL",
            "INSERT INTO log (output) OUTPUT inserted.output VALUES (1)",
            "UPDATE output SET id = 1 FROM log output",
            "DELETE output FROM log output WHERE output.id = 1",
            "SELECT id output FROM log",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("INSERT INTO users (id) OUTPUT inserted.nope VALUES (1)", "1:40 Unknown column 'nope' in table 'users'"),
            ("INSERT INTO users (id) OUTPUT deleted.id VALUES (1)", "1:31 Unknown table or alias 'deleted'"),
            ("DELETE users OUTPUT inserted.id", "1:21 Unknown table or alias 'inserted'"),
            ("UPDATE a SET name = 'x'\nOUTPUT inserted.id,\n  deleted.nope FROM users a", "3:11 Unknown column 'nope' in table 'users'"),
            ("UPDATE a SET name = 'x' OUTPUT a.id FROM users a", "1:32 Unknown table or alias 'a'"),
            ("UPDATE users SET name = 'x' OUTPUT name", "1:36 Unknown column 'name'"),
            ("UPDATE a SET name = 'x' OUTPUT l.nope FROM users a JOIN log l ON l.id = a.id", "1:34 Unknown column 'nope' in table 'log'"),
            ("UPDATE users SET name = 'x' OUTPUT inserted.id INTO nope", "1:53 Unknown table 'nope'"),
            ("MERGE users t USING log s ON t.id = s.id WHEN MATCHED THEN DELETE OUTPUT deleted.nope;", "1:82 Unknown column 'nope' in table 'users'"),
            ("UPDATE users SET name = inserted.name OUTPUT inserted.id", "1:25 Unknown table or alias 'inserted'"),
            ("SELECT inserted.id FROM users", "1:8 Unknown table or alias 'inserted'"),
            ("SELECT id FROM users; UPDATE users SET name = 'x' OUTPUT inserted.nope; SELECT id FROM users", "1:67 Unknown column 'nope' in table 'users'"),
            // 구문 오류는 있는 자리에
            ("UPDATE users SET name = 'x' OUTPUT inserted.id WHERE id = = 1", "1:59 Expected: an expression, found: ="),
            ("UPDATE users SET name = = 'x' OUTPUT inserted.id,", "1:25 Expected: an expression, found: ="),
            ("UPDATE users SET name = 'x' OUTPUT inserted.id nope zz WHERE id = 1", "1:53 Expected: end of statement, found: zz"),
            ("UPDATE users SET name = 'x' WHERE id = 1 OUTPUT inserted.id", "1:42 Expected: end of statement, found: OUTPUT"),
            ("UPDATE users SET name = 'x' OUTPUT WHERE id = 1", "1:29 Expected: end of statement, found: OUTPUT"),
            ("UPDATE users SET name = 'x' OUTPUT (SELECT 1) WHERE id = 1", "1:37 Subqueries are not allowed in the OUTPUT clause"),
            ("UPDATE users SET name = 'x' OUTPUT n = inserted.id", "1:38 Expected: AS for a column alias in the OUTPUT clause, found: ="),
            ("SELECT id OUTPUT inserted.id FROM users", "1:18 Expected: end of statement, found: inserted"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
    }

    #[test]
    fn mssql_variables_and_local_tables() {
        for sql in [
            "SELECT id FROM users WHERE id = @x AND name LIKE @y + '%' AND id < @@SPID",
            "SELECT @x = @x + id, @y = name FROM users WHERE id > 1",
            "SELECT @x += id FROM users; SET @x += 5; UPDATE users SET id += 1, name += @y WHERE id = 1",
            "UPDATE users SET name = SYSTEM_USER WHERE id = @@IDENTITY",
            "SELECT @@ROWCOUNT AS n, SYSTEM_USER, USER, CURRENT_USER, id FROM users",
            "SELECT TOP (@x) id FROM users ORDER BY id OFFSET @x ROWS FETCH NEXT @y ROWS ONLY",
            "SELECT id FROM users ORDER BY id OFFSET 0 ROWS FETCH FIRST (@y) ROWS ONLY",
            // `;` 없이 이어 쓴 선언과 대입
            "DECLARE @x INT = 1, @y NVARCHAR(20) = N'a'\nSET @x = 2\nSELECT id, @y FROM users WHERE id = @x",
            "DECLARE @x INT\nUPDATE users SET name = 'x' OUTPUT inserted.id WHERE id = @x",
            // 테이블 변수와 임시 테이블의 컬럼은 알 수 없다
            "DECLARE @t TABLE (id INT IDENTITY(1,1) PRIMARY KEY CLUSTERED, n NVARCHAR(20) NOT NULL DEFAULT 'x', UNIQUE (n))\nINSERT INTO @t (n) SELECT name FROM users",
            "SELECT t.bar, zz, u.id FROM @t AS t JOIN users u ON u.id = t.id",
            "INSERT INTO @t (id, bar) VALUES (1, 2); UPDATE @t SET bar = 1 WHERE bar = 2; DELETE FROM @t WHERE bar = 1",
            "UPDATE t SET bar = 1 FROM @t t WHERE t.bar = 2",
            "DELETE t FROM @t t JOIN users u ON u.id = t.id WHERE t.bar = 1",
            "CREATE TABLE #t (id INT, v INT); INSERT INTO #t VALUES (1, 2); SELECT id, v FROM #t; DROP TABLE #t",
            "SELECT #t.zz, u.id FROM #t JOIN users u ON u.id = #t.id",
            "SELECT id INTO #x FROM users; SELECT id FROM ##g; SELECT id FROM tempdb..#x",
            "SELECT x.id FROM users x WHERE x.id IN (SELECT id FROM #t WHERE foo = x.id)",
            "MERGE INTO @t AS t USING users AS s ON t.id = s.id WHEN MATCHED THEN UPDATE SET bar = s.name OUTPUT $action, deleted.bar;",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("SELECT nope FROM users WHERE id = @x", "1:8 Unknown column 'nope'"),
            ("SELECT id FROM nope WHERE id = @x", "1:16 Unknown table 'nope'"),
            ("SELECT u.nope, t.id FROM users u JOIN #t t ON t.id = u.id", "1:10 Unknown column 'nope' in table 'users'"),
            ("SELECT id FROM users u WHERE EXISTS (SELECT 1 FROM #t t WHERE t.id = u.nope)", "1:72 Unknown column 'nope' in table 'users'"),
            ("SELECT id FROM users UNION ALL SELECT nope FROM users UNION ALL SELECT zz FROM #t", "1:39 Unknown column 'nope'"),
            ("SET @x = 1 SET @y = 2 SELECT nope FROM users WHERE id = @x", "1:30 Unknown column 'nope'"),
            ("DECLARE @x INT; SELECT id FROM users WHERE id = = @x", "1:49 Expected: an expression, found: ="),
            ("DECLARE @x INT zz", "1:16 Expected: end of statement, found: zz"),
            ("DECLARE @t TABLE (id INT PRIMRY KEY)", "1:26 Expected: ',' or ')' after column definition, found: PRIMRY"),
            ("SELECT id FROM users WHERE id += 1", "1:32 Expected: an expression, found: ="),
            // 따옴표로 쓴 이름은 변수가 아니다
            ("SELECT [@x] FROM users", "1:8 Unknown column '@x'"),
            ("SELECT id FROM [@t]", "1:16 Unknown table '@t'"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
        // 다른 DB 는 그대로다
        assert_eq!(marks("SELECT id FROM #t", DatabaseKind::Postgres).len(), 1);
        assert_eq!(marks("SELECT system_user FROM users", DatabaseKind::Mysql), ["1:8 Unknown column 'system_user'"]);
    }

    #[test]
    fn mssql_control_flow() {
        for sql in [
            "IF 1 = 1 SELECT id FROM users; ELSE SELECT name FROM users",
            "IF @@ROWCOUNT = 0 PRINT 'none' ELSE IF 1 = 2 PRINT N'b' ELSE BEGIN PRINT 'c'; SELECT id FROM users END",
            "DECLARE @i INT = 0\nWHILE @i < 3\nBEGIN\n SET @i += 1\n IF @i = 2 CONTINUE\n IF @i > 5 BREAK\n UPDATE users SET name = 'x' WHERE id = @i\n PRINT 'row ' + CAST(@i AS VARCHAR(10))\nEND\nSELECT id FROM users",
            "BEGIN TRY\n BEGIN TRAN\n UPDATE users SET name = 'x' WHERE id = 1\n DELETE FROM log WHERE id = 1\n COMMIT TRAN\nEND TRY\nBEGIN CATCH\n IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;\n DECLARE @m NVARCHAR(4000) = ERROR_MESSAGE()\n RAISERROR(@m, 16, 1) WITH NOWAIT;\n THROW;\nEND CATCH\nSELECT id FROM users",
            "BEGIN TRY SELECT 1 END TRY BEGIN CATCH END CATCH",
            "BEGIN TRAN t1 WITH MARK 'x' SAVE TRAN s SELECT 1 ROLLBACK TRAN s COMMIT TRANSACTION t1 WITH (DELAYED_DURABILITY = ON)",
            "BEGIN TRANSACTION; UPDATE users SET name = 'x'; COMMIT; BEGIN DISTRIBUTED TRAN COMMIT WORK",
            "IF 1 = 1 WITH c AS (SELECT id FROM users) DELETE c OUTPUT deleted.id; ELSE RETURN",
            "IF 1 = 1 MERGE users t USING log s ON t.id = s.id WHEN MATCHED THEN DELETE; ELSE SELECT 1",
            "DECLARE c CURSOR LOCAL FAST_FORWARD FOR SELECT id FROM users\nOPEN c\nFETCH NEXT FROM c INTO @id\nWHILE @@FETCH_STATUS = 0\nBEGIN\n PRINT @id\n FETCH NEXT FROM c INTO @id\nEND\nCLOSE c DEALLOCATE c",
            "lbl: SELECT 1 WAITFOR DELAY '00:00:01' GOTO lbl",
            "UPDATE users SET name = 'a' IF @@ERROR <> 0 GOTO err COMMIT RETURN\nerr:\nROLLBACK other: SELECT 1",
            // `GO` 와 배치 전체를 쓰는 정의
            "CREATE PROCEDURE p @a INT AS BEGIN SELECT 1; IF @a = 1 RETURN 1 END\nGO\nSELECT id FROM users\ngo 5",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            // 안에 든 문장과 조건식은 그대로 검사한다
            ("IF 1 = 1 SELECT nope FROM users", "1:17 Unknown column 'nope'"),
            ("IF 1 = 2 PRINT 'x' ELSE SELECT id FROM nope", "1:40 Unknown table 'nope'"),
            ("IF EXISTS (SELECT 1 FROM users WHERE nope = 1) PRINT 'x'", "1:38 Unknown column 'nope'"),
            ("WHILE (SELECT COUNT(*) FROM nope) > 0\nBEGIN\n DELETE FROM users\nEND", "1:29 Unknown table 'nope'"),
            ("BEGIN TRY\n UPDATE users SET name = 'x' WHERE nope = 1\nEND TRY\nBEGIN CATCH\n THROW\nEND CATCH", "2:36 Unknown column 'nope'"),
            ("BEGIN TRY SELECT 1 END TRY BEGIN CATCH DELETE FROM log WHERE nope = 1 END CATCH", "1:62 Unknown column 'nope'"),
            ("BEGIN TRAN UPDATE users SET name = 'x' OUTPUT inserted.nope COMMIT", "1:56 Unknown column 'nope' in table 'users'"),
            ("PRINT 'a' SELECT nope FROM users", "1:18 Unknown column 'nope'"),
            ("DECLARE c CURSOR FOR SELECT nope FROM users OPEN c", "1:29 Unknown column 'nope'"),
            ("SELECT 1\nGO\nSELECT nope FROM users", "3:8 Unknown column 'nope'"),
            // 구문 오류
            ("IF 1 = 1 SELECT id FROM users WHERE id = = 1", "1:42 Expected: an expression, found: ="),
            ("IF = 1 SELECT 1", "1:4 Expected: an expression, found: ="),
            ("IF 1 = 1; SELECT 1", "1:9 Expected: a statement, found: ;"),
            ("IF 1 = 1 SELECT 1 SELECT 2 ELSE SELECT 3", "1:28 Expected: a statement, found: ELSE"),
            ("WHILE 1 = 1 BEGIN SELECT 1", "1:26 Expected: END, found: EOF"),
            ("BEGIN END", "1:7 Expected: a statement, found: END"),
            ("SELECT 1 END", "1:10 Expected: a statement, found: END"),
            ("BEGIN TRY SELECT 1 END TRY; BEGIN CATCH END CATCH", "1:27 Expected: BEGIN CATCH, found: ;"),
            ("BEGIN SELECT 1\nGO\nEND", "2:1 Expected: END, found: GO"),
            ("SAVE TRAN", "1:6 Expected: a savepoint name, found: EOF"),
            ("COMMIT foo", "1:8 Expected: end of statement, found: foo"),
            ("PRINT", "1:1 Expected: an expression, found: EOF"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
        // 깊은 글도 스택을 넘지 않는다. `ELSE IF` 는 깊이로 세지 않는다
        let nested = |n: usize| format!("{}SELECT {}1{}{}", "IF 1 = 1 BEGIN ".repeat(n), "(".repeat(20), ")".repeat(20), " END".repeat(n));
        assert_eq!(mssql_marks(&nested(12)), Vec::<String>::new());
        assert_eq!(mssql_marks(&format!("{}SELECT 1", "IF 1 = 1 PRINT 'a' ELSE ".repeat(500))), Vec::<String>::new());
        let deep = nested(5000);
        assert_eq!(mssql_marks(&deep).len(), 1);
    }

    #[test]
    fn mssql_statements_without_semicolons() {
        for sql in [
            "SELECT id FROM users u UPDATE users SET name = 'x' DELETE FROM users WHERE id = 1 INSERT INTO users (id) VALUES (1) SELECT 1",
            "INSERT INTO users (id) SELECT id FROM log UNION ALL SELECT id FROM users SELECT 1",
            "INSERT INTO users (id) SELECT id FROM log INSERT INTO users DEFAULT VALUES INSERT INTO users (id) EXEC p SELECT 1",
            "UPDATE users SET name = 'x' OUTPUT inserted.id SELECT 1",
            "UPDATE users SET name = 'x' OUTPUT inserted.id UPDATE log SET id = 1 OUTPUT deleted.id INTO @t (id) SELECT id FROM log",
            "UPDATE users SET name = 'x' OUTPUT CASE WHEN inserted.id = 1 THEN 1 ELSE 2 END AS c WHERE id = 1 SELECT id FROM log",
            "DELETE users OUTPUT deleted.id WHERE id = 1 DELETE u FROM users u JOIN log l ON l.id = u.id DELETE log DECLARE @a INT",
            "UPDATE users SET name = 'x' OPTION (RECOMPILE) SELECT id FROM users OPTION (MAXDOP 1) DELETE FROM log",
            "DECLARE @x INT WITH c AS (SELECT id FROM users) SELECT id FROM c SET NOCOUNT ON SELECT 1",
            "CREATE TABLE #t (id INT) INSERT INTO #t VALUES (1) SELECT id FROM #t DROP TABLE #t TRUNCATE TABLE users SELECT 1",
            "SELECT id FROM users ORDER BY id OFFSET 0 ROWS FETCH NEXT 5 ROWS ONLY SELECT 1 FETCH NEXT FROM c",
            "ALTER TABLE users ADD CONSTRAINT fk FOREIGN KEY (id) REFERENCES log (id) ON DELETE CASCADE ON UPDATE NO ACTION SELECT 1",
            "SELECT id AS [update], name AS \"delete\" FROM users AS [merge]",
            "SELECT CASE WHEN id = 1 THEN 'a' ELSE 'b' END FROM users SELECT u.id FROM users u WITH (NOLOCK) SELECT 1",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("SELECT id FROM users SELECT nope FROM users", "1:29 Unknown column 'nope'"),
            ("SELECT nope FROM users UPDATE users SET name = 'x'", "1:8 Unknown column 'nope'"),
            ("SELECT id FROM users DELETE FROM nope", "1:34 Unknown table 'nope'"),
            ("SELECT id FROM users zz yy SELECT 1", "1:25 Expected: end of statement, found: yy"),
            ("SELECT id FROM users WHRE id = 1 SELECT 1", "1:22 Unknown keyword 'WHRE'. Did you mean WHERE?"),
            // `;` 이 꼭 있어야 하는 자리 (Msg 319, 10713)
            ("SELECT 1 WITH c AS (SELECT 1 AS a) SELECT a FROM c", "1:10 Expected: end of statement, found: WITH"),
            ("MERGE users t USING log s ON t.id = s.id WHEN MATCHED THEN DELETE SELECT 1", "1:67 Expected: WHEN, found: SELECT"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
        // 다른 DB 는 그대로다
        assert_eq!(marks("SELECT id FROM users SELECT 1", DatabaseKind::Postgres).len(), 1);
    }

    #[test]
    fn mssql_alter_table_drop_index_and_join_hints() {
        for sql in [
            "ALTER TABLE users ALTER COLUMN name NVARCHAR(50) NOT NULL",
            "ALTER TABLE dbo.users ALTER COLUMN [name] VARCHAR(MAX) COLLATE Korean_Wansung_CI_AS NULL WITH (ONLINE = ON)",
            "ALTER TABLE users ALTER COLUMN id BIGINT UPDATE users SET id = 1",
            "ALTER TABLE users ALTER COLUMN name ADD MASKED WITH (FUNCTION = 'default()')",
            "ALTER TABLE users ALTER COLUMN name DROP SPARSE",
            "ALTER TABLE users ADD a INT NOT NULL DEFAULT 0, b NVARCHAR(10) NULL",
            "ALTER TABLE users ADD a INT CONSTRAINT df_a DEFAULT (1) WITH VALUES, CONSTRAINT ck CHECK (a > 0), c AS (a * 2) PERSISTED",
            "ALTER TABLE users ADD CONSTRAINT df DEFAULT 'x' FOR name, CONSTRAINT uq UNIQUE (email)",
            "ALTER TABLE users ADD CONSTRAINT fk FOREIGN KEY (id) REFERENCES users (id) ON DELETE CASCADE, d INT",
            "IF 1 = 1 ALTER TABLE users ADD a INT, b INT SELECT id FROM users",
            "ALTER TABLE users ADD CONSTRAINT pk PRIMARY KEY CLUSTERED (id ASC, name DESC) WITH (FILLFACTOR = 80) ON [PRIMARY], UNIQUE (email)",
            "DROP INDEX ix ON users",
            "DROP INDEX IF EXISTS ix ON dbo.users WITH (ONLINE = OFF), ix2 ON users; SELECT 1",
            "DROP INDEX users.ix",
            "SELECT u.id FROM users u INNER HASH JOIN users v ON u.id = v.id",
            "SELECT u.id FROM users u LEFT OUTER MERGE JOIN users v ON u.id = v.id RIGHT LOOP JOIN users w ON w.id = u.id",
            "SELECT 1 WHERE EXISTS (SELECT 1 FROM users u INNER REMOTE JOIN users v ON u.id = v.id)",
            "UPDATE u SET name = 'x' FROM users u INNER LOOP JOIN users v ON u.id = v.id",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("SELECT u.id FROM users u INNER HASH JOIN nope v ON u.id = v.id", "1:42 Unknown table 'nope'"),
            ("SELECT u.id FROM users u\nINNER MERGE JOIN users v ON u.id = v.nope", "2:38 Unknown column 'nope' in table 'users'"),
            ("SELECT u.id FROM users u INNER HAHS JOIN users v ON u.id = v.id", "1:32 "),
            ("SELECT u.id FROM users u INNER HASH users v ON u.id = v.id", "1:32 "),
            ("ALTER TABLE users ALTER COLUMN name", "1:32 "),
            ("ALTER TABLE users ALTER COLUMN name INT NOT", "1:41 "),
            ("ALTER TABLE users ALTER COLUMN name INT, id INT", "1:40 "),
            ("ALTER TABLE users ADD a INT, ", "1:28 "),
            ("ALTER TABLE users ADD a INT b INT", "1:29 "),
            ("ALTER TABLE users ADD a INT, b", "1:30 "),
            ("ALTER TABLE users ADD CONSTRAINT pk PRIMARY KEY (id ASK)", "1:53 "),
            ("DROP INDEX ix ON", "1:15 "),
            ("DROP INDEX ix ON users users2", "1:24 "),
        ] {
            let found = mssql_marks(sql);
            assert!(found.len() == 1 && found[0].starts_with(expected), "{sql}: {found:?}");
        }
    }

    /// SSMS 의 "테이블 스크립팅" 이 만드는 스크립트
    const SSMS_SCRIPT: &str = r#"USE [Shop]
GO
/****** Object:  Table [dbo].[customers]    Script Date: 2026-12-29 ******/
SET ANSI_NULLS ON
GO
SET QUOTED_IDENTIFIER ON
GO
CREATE TABLE [dbo].[customers](
	[id] [int] IDENTITY(1,1) NOT NULL,
	[name] [nvarchar](100) COLLATE Korean_Wansung_CI_AS NOT NULL,
	[memo] [nvarchar](max) NULL,
 CONSTRAINT [PK_customers] PRIMARY KEY CLUSTERED 
(
	[id] ASC
)WITH (PAD_INDEX = OFF, STATISTICS_NORECOMPUTE = OFF, IGNORE_DUP_KEY = OFF, ALLOW_ROW_LOCKS = ON, ALLOW_PAGE_LOCKS = ON, OPTIMIZE_FOR_SEQUENTIAL_KEY = OFF) ON [PRIMARY]
) ON [PRIMARY] TEXTIMAGE_ON [PRIMARY]
GO
/****** Object:  Table [dbo].[orders]    Script Date: 2026-12-29 ******/
SET ANSI_NULLS ON
GO
SET QUOTED_IDENTIFIER ON
GO
CREATE TABLE [dbo].[orders](
	[id] [int] IDENTITY(1,1) NOT NULL,
	[customer_id] [int] NOT NULL,
	[amount] [decimal](18, 2) NOT NULL,
	[tax]  AS ([amount]*(0.1)) PERSISTED,
	[status] [char](1) NOT NULL,
	[created_at] [datetime2](7) NOT NULL,
	[row_id] [uniqueidentifier] ROWGUIDCOL  NOT NULL,
 CONSTRAINT [PK_orders] PRIMARY KEY CLUSTERED 
(
	[id] ASC
)WITH (PAD_INDEX = OFF, STATISTICS_NORECOMPUTE = OFF, IGNORE_DUP_KEY = OFF, ALLOW_ROW_LOCKS = ON, ALLOW_PAGE_LOCKS = ON, OPTIMIZE_FOR_SEQUENTIAL_KEY = OFF) ON [PRIMARY],
 CONSTRAINT [UQ_orders] UNIQUE NONCLUSTERED 
(
	[customer_id] ASC,
	[created_at] DESC
)WITH (PAD_INDEX = OFF, STATISTICS_NORECOMPUTE = OFF, IGNORE_DUP_KEY = OFF, ALLOW_ROW_LOCKS = ON, ALLOW_PAGE_LOCKS = ON, FILLFACTOR = 90) ON [PRIMARY]
) ON [PRIMARY]
GO
SET ANSI_PADDING ON
GO
/****** Object:  Index [IX_orders]    Script Date: 2026-12-29 ******/
CREATE NONCLUSTERED INDEX [IX_orders] ON [dbo].[orders]
(
	[status] ASC,
	[created_at] DESC
)
INCLUDE([amount]) 
WHERE ([status]<>'X')
WITH (PAD_INDEX = OFF, STATISTICS_NORECOMPUTE = OFF, SORT_IN_TEMPDB = OFF, DROP_EXISTING = OFF, ONLINE = OFF, ALLOW_ROW_LOCKS = ON, ALLOW_PAGE_LOCKS = ON, OPTIMIZE_FOR_SEQUENTIAL_KEY = OFF) ON [PRIMARY]
GO
ALTER TABLE [dbo].[orders] ADD  CONSTRAINT [DF_status]  DEFAULT ('N') FOR [status]
GO
ALTER TABLE [dbo].[orders] ADD  CONSTRAINT [DF_created]  DEFAULT (sysdatetime()) FOR [created_at]
GO
ALTER TABLE [dbo].[orders] ADD  CONSTRAINT [DF_row]  DEFAULT (newid()) FOR [row_id]
GO
ALTER TABLE [dbo].[orders]  WITH CHECK ADD  CONSTRAINT [FK_orders] FOREIGN KEY([customer_id])
REFERENCES [dbo].[customers] ([id])
ON UPDATE CASCADE
ON DELETE CASCADE
GO
ALTER TABLE [dbo].[orders] CHECK CONSTRAINT [FK_orders]
GO
ALTER TABLE [dbo].[orders]  WITH NOCHECK ADD  CONSTRAINT [CK_orders] CHECK  (([status]='D' OR [status]='N'))
GO
ALTER TABLE [dbo].[orders] CHECK CONSTRAINT [CK_orders]
GO
EXEC sys.sp_addextendedproperty @name=N'MS_Description', @value=N'주문 번호' , @level0type=N'SCHEMA',@level0name=N'dbo', @level1type=N'TABLE',@level1name=N'orders', @level2type=N'COLUMN',@level2name=N'id'
GO
"#;

    #[test]
    fn mssql_script_made_by_ssms() {
        assert_eq!(mssql_marks(SSMS_SCRIPT), Vec::<String>::new());
        // 스크립트가 만든 테이블과 컬럼은 뒤에서 알고, 없는 것은 그대로 표시한다
        let last = SSMS_SCRIPT.lines().count() + 1;
        for (sql, expected) in [
            ("SELECT o.tax, o.row_id, c.memo FROM dbo.orders o JOIN customers c ON c.id = o.customer_id", ""),
            ("SELECT o.nope FROM dbo.orders o", ":10 Unknown column 'nope' in table 'orders'"),
            ("INSERT INTO customers (id) SELECT id FROM customer", ":43 Unknown table 'customer'"),
        ] {
            let expected: Vec<String> = (!expected.is_empty()).then(|| format!("{last}{expected}")).into_iter().collect();
            assert_eq!(mssql_marks(&format!("{SSMS_SCRIPT}{sql}")), expected, "{sql}");
        }
        // 스크립트 안의 구문 오류는 그 자리에 표시한다
        assert_eq!(mssql_marks(&SSMS_SCRIPT.replace("\t[status] ASC,", "\t[status] ASK,")), ["47:11 Expected: ), found: ASK"]);
    }

    #[test]
    fn mssql_ddl() {
        for sql in [
            "CREATE TABLE t (id INT NOT NULL CONSTRAINT pk PRIMARY KEY CLUSTERED WITH FILLFACTOR = 80, n INT NULL UNIQUE NONCLUSTERED) ON ps(id)",
            "CREATE TABLE t (id INT IDENTITY(-1, 1) NOT FOR REPLICATION, x XML(CONTENT dbo.c), s NVARCHAR(9) SPARSE NULL, c AS id + 1 PERSISTED NOT NULL,)",
            "CREATE TABLE t (id INT, a INT FOREIGN KEY REFERENCES users (id) ON DELETE SET NULL ON UPDATE CASCADE, CHECK NOT FOR REPLICATION (a > 0))",
            "CREATE TABLE t (id INT, INDEX i1 UNIQUE CLUSTERED (id DESC) WITH (FILLFACTOR = 70), INDEX i2 (id) INCLUDE (id) WHERE id > 0) WITH (DATA_COMPRESSION = PAGE)",
            "CREATE TABLE t (id INT PRIMARY KEY, a DATETIME2 GENERATED ALWAYS AS ROW START HIDDEN NOT NULL, b DATETIME2 GENERATED ALWAYS AS ROW END NOT NULL, PERIOD FOR SYSTEM_TIME (a, b)) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.th))",
            "DECLARE @t TABLE (a INT PRIMARY KEY CLUSTERED WITH (IGNORE_DUP_KEY = ON), b INT, UNIQUE (b DESC, a)) SELECT 1",
            "CREATE TYPE dbo.tt AS TABLE (a INT NOT NULL PRIMARY KEY CLUSTERED (a ASC)) CREATE TYPE ty FROM NVARCHAR(20) NOT NULL",
            "CREATE UNIQUE CLUSTERED INDEX ix ON users (id DESC) ON ps(id) CREATE INDEX ix ON users (id) WITH FILLFACTOR = 80, PAD_INDEX SELECT 1",
            "CREATE INDEX ix ON users (id) WHERE id > 0 WITH (ONLINE = ON (WAIT_AT_LOW_PRIORITY (MAX_DURATION = 1 MINUTES, ABORT_AFTER_WAIT = SELF)), MAXDOP = 2) ON fg",
            "CREATE CLUSTERED COLUMNSTORE INDEX cci ON users WITH (DROP_EXISTING = ON) CREATE NONCLUSTERED COLUMNSTORE INDEX n ON users (id) WHERE id > 0",
            "ALTER TABLE users DROP COLUMN email, name ALTER TABLE users DROP COLUMN IF EXISTS email",
            "ALTER TABLE users DROP CONSTRAINT a, b, COLUMN name, status; ALTER TABLE users DROP CONSTRAINT IF EXISTS pk WITH (ONLINE = ON)",
            "ALTER TABLE users WITH NOCHECK ADD CONSTRAINT fk FOREIGN KEY (id) REFERENCES log (id) ON UPDATE SET NULL ON DELETE CASCADE, CHECK (id > 0)",
            "ALTER TABLE users NOCHECK CONSTRAINT ALL ALTER TABLE users WITH CHECK CHECK CONSTRAINT a, b SELECT 1",
            "ALTER TABLE users REBUILD ALTER TABLE users REBUILD PARTITION = ALL WITH (DATA_COMPRESSION = PAGE ON PARTITIONS (1 TO 3))",
            "ALTER TABLE users SWITCH PARTITION 3 TO dbo.log PARTITION $PARTITION.pf(10) ALTER TABLE users SWITCH TO log",
            "ALTER TABLE users SET (LOCK_ESCALATION = TABLE) ALTER TABLE users DISABLE TRIGGER a, b ALTER TABLE users ENABLE CHANGE_TRACKING",
            "ALTER INDEX ALL ON users REBUILD WITH (FILLFACTOR = 80) ALTER INDEX ix ON users REORGANIZE ALTER INDEX ix ON users DISABLE",
            "CREATE OR ALTER VIEW v (a) WITH SCHEMABINDING AS SELECT id FROM dbo.users WITH CHECK OPTION\nGO\nALTER VIEW v WITH ENCRYPTION AS SELECT 1 AS a",
            "TRUNCATE TABLE users WITH (PARTITIONS (1, 3 TO 5)) SET STATISTICS IO, TIME ON SELECT 1",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("CREATE TABLE t (a INT, PRIMARY KEY CLUSTERED (a ASK))", "1:49 Expected: ), found: ASK"),
            ("CREATE TABLE t (a INT PRIMARY KEY CLUSTERD)", "1:35 Expected: ',' or ')' after column definition, found: CLUSTERD"),
            ("CREATE TABLE t (a INT b INT)", "1:23 Expected: ',' or ')' after column definition, found: b"),
            ("CREATE TABLE t (a INT, PRIMARY KEY (a) WITH (PAD_INDX = OFF))", "1:46 Expected: an option, found: PAD_INDX"),
            ("CREATE TABLE t (a INT) ON PRIMARY", "1:27 Expected: a filegroup name such as [PRIMARY], found: PRIMARY"),
            ("CREATE TABLE t (a INT) garbage", "1:24 Expected: end of statement, found: garbage"),
            ("CREATE CLUSTERD INDEX ix ON users (id)", "1:8 Expected: an object type after CREATE, found: CLUSTERD"),
            ("CREATE NONCLUSTERED INDEX ON users (id)", "1:27 Expected: a name, found: ON"),
            ("CREATE NONCLUSTERED INDEX ix ON users (id,)", "1:43 Expected: a name, found: )"),
            ("CREATE INDEX ix ON users (id) WITH (FILLFACTOR = 80) WHERE id > 0", "1:54 Expected: end of statement, found: WHERE"),
            ("ALTER TABLE users DROP COLUMN a b", "1:33 Expected: end of statement, found: b"),
            ("ALTER TABLE users DROP COLUMN a, SELECT 1", "1:34 Expected: a name, found: SELECT"),
            ("ALTER TABLE users WITH CHECKK ADD CHECK (id > 0)", "1:24 Expected: CHECK or NOCHECK, found: CHECKK"),
            ("ALTER TABLE users CHECK fk", "1:25 Expected: CONSTRAINT, found: fk"),
            ("ALTER TABLE users REBUILD x", "1:27 Expected: end of statement, found: x"),
            ("ALTER TABLE users SWITCH log", "1:26 Expected: TO, found: log"),
            ("CREATE VIEW v WITH SCHEMABINDIN AS SELECT 1 AS a", "1:20 Expected: SCHEMABINDING or ENCRYPTION or VIEW_METADATA, found: SCHEMABINDIN"),
            // 읽은 문장의 다음 문장은 그대로 검사한다
            ("ALTER TABLE users REBUILD SELECT nope FROM users", "1:34 Unknown column 'nope'"),
            ("ALTER TABLE users SWITCH TO log SELECT = 1", "1:40 Expected: an expression, found: ="),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
    }

    /// 드문 문장은 그 문장만 건너뛴다
    #[test]
    fn mssql_rare_statements_are_skipped() {
        for sql in [
            "CREATE LOGIN l WITH PASSWORD = N'x', CHECK_POLICY = OFF",
            "CREATE USER u FOR LOGIN l WITH DEFAULT_SCHEMA = dbo",
            "ALTER DATABASE d SET SINGLE_USER WITH ROLLBACK IMMEDIATE",
            "CREATE DATABASE d CONTAINMENT = NONE ON PRIMARY (NAME = N'd', FILENAME = N'/x/d.mdf', SIZE = 8192KB) LOG ON (NAME = N'l')",
            "CREATE PARTITION FUNCTION pf (INT) AS RANGE RIGHT FOR VALUES (1, 10)",
            "ALTER PARTITION FUNCTION pf() MERGE RANGE (5)",
            "CREATE STATISTICS st ON users (id) WHERE id > 0 WITH FULLSCAN",
            "DENY SELECT, DELETE ON SCHEMA::dbo TO u",
            "GRANT SELECT ON OBJECT::dbo.users TO u WITH GRANT OPTION",
            "GRANT VIEW DEFINITION ON users TO u",
            "DROP SYNONYM IF EXISTS s",
            "DISABLE TRIGGER ALL ON users",
            "ALTER SCHEMA s TRANSFER dbo.users",
            "BACKUP DATABASE d TO DISK = N'x' WITH INIT, COMPRESSION",
            "DBCC CHECKIDENT ('users', RESEED, 0)",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
            for next in ["\nSELECT nope FROM users", ";\nSELECT nope FROM users", "\nGO\nSELECT nope FROM users"] {
                let line = next.lines().count();
                assert_eq!(mssql_marks(&format!("{sql}{next}")), [format!("{line}:8 Unknown column 'nope'")], "{sql}");
            }
        }
        assert_eq!(mssql_marks("DROP LOGIN").len(), 1);
        assert_eq!(mssql_marks("ALTER DATABASE d SET (x").len(), 1);
        // 다른 DB 는 그대로다
        for kind in [DatabaseKind::Mysql, DatabaseKind::Postgres, DatabaseKind::Sqlite] {
            for sql in ["ALTER TABLE users REBUILD", "CREATE TABLE t (a INT) ON [PRIMARY]", "CREATE NONCLUSTERED INDEX ix ON users (id)", "DBCC FREEPROCCACHE"] {
                assert_eq!(marks(sql, kind).len(), 1, "{kind:?} {sql}");
            }
        }
    }

    /// 같은 글에서 만들거나 바꾼 테이블은 그 뒤의 문장에서 안다. 컬럼도 알 수 있으면 검사한다
    #[test]
    fn tables_made_earlier_in_the_same_text() {
        use DatabaseKind::{Mssql, Mysql, Oracle, Postgres, Sqlite};
        for kind in [Mssql, Mysql, Oracle, Postgres, Sqlite] {
            for sql in [
                "CREATE TABLE t (a INT, b INT); INSERT INTO t (a) VALUES (1); SELECT x.b FROM t x WHERE a = 1",
                "CREATE TABLE t (a INT); DROP TABLE t; CREATE TABLE t (b INT); SELECT b FROM t",
                "CREATE TABLE t (a INT); CREATE TABLE t (b INT); SELECT a, b FROM t",
                "DROP TABLE users; CREATE TABLE users (a INT); SELECT a FROM users",
                "CREATE VIEW v AS SELECT id AS x FROM users; SELECT x FROM v",
                "ALTER TABLE users ADD zip INT; SELECT zip, id FROM users",
            ] {
                assert_eq!(marks(sql, kind), Vec::<String>::new(), "{kind:?} {sql}");
            }
            for (sql, expected) in [
                ("SELECT a FROM t; CREATE TABLE t (a INT)", "1:15 Unknown table 't'"),
                ("CREATE TABLE t (a INT); SELECT b FROM t", "1:32 Unknown column 'b'"),
                ("CREATE TABLE t (a INT);\nSELECT x.b FROM t x", "2:10 Unknown column 'b' in table 't'"),
                ("CREATE TABLE t (a INT); SELECT a FROM t2", "1:39 Unknown table 't2'"),
                ("CREATE TABLE t (a INT); DROP TABLE t; SELECT a FROM t", "1:53 Unknown table 't'"),
                ("DROP TABLE users; CREATE TABLE users (a INT); SELECT id FROM users", "1:54 Unknown column 'id'"),
                ("CREATE TABLE users (a INT); SELECT nope FROM users", "1:36 Unknown column 'nope'"),
            ] {
                assert_eq!(marks(sql, kind), [expected], "{kind:?} {sql}");
            }
        }
        for (kind, sql) in [
            (Mssql, "SELECT id AS x INTO t FROM users; SELECT x, whatever FROM t"),
            (Mssql, "IF OBJECT_ID('t') IS NULL CREATE TABLE t (a INT) INSERT t VALUES (1) SELECT a FROM t"),
            (Mssql, "CREATE TABLE t (a INT) IF 1 = 0 DROP TABLE t SELECT a FROM t"),
            (Mssql, "CREATE TABLE dbo.t (a INT)\nGO\nALTER TABLE t ADD b INT, c INT\nGO\nSELECT a, b, c FROM dbo.t"),
            (Mysql, "CREATE TABLE t LIKE users; SELECT id FROM t"),
            (Mysql, "CREATE TABLE a (x INT); RENAME TABLE a TO b; SELECT x FROM b"),
            (Postgres, "CREATE TABLE t AS SELECT id AS x FROM users; SELECT x FROM t"),
            (Postgres, "ALTER TABLE users RENAME COLUMN id TO key1; SELECT key1 FROM users; ALTER TABLE users RENAME TO people; SELECT name FROM people"),
            (Sqlite, "CREATE TEMP TABLE IF NOT EXISTS users (a INT); SELECT a, id FROM users"),
            (Sqlite, "CREATE VIRTUAL TABLE t USING fts5(x); SELECT x FROM t"),
        ] {
            assert_eq!(marks(sql, kind), Vec::<String>::new(), "{kind:?} {sql}");
        }
        assert_eq!(marks("ALTER TABLE users ADD a INT, b INT; SELECT a, b, c FROM users", Mssql), ["1:50 Unknown column 'c'"]);
        // SQL Server: 이 글에서 만든 테이블은 지운 컬럼도 안다. 캐시에 있던 테이블은 그대로 둔다
        for (sql, expected) in [
            ("CREATE TABLE t (a INT, b INT, c INT) ON [PRIMARY] ALTER TABLE t DROP COLUMN a, b SELECT c, b FROM t", vec!["1:92 Unknown column 'b'"]),
            ("CREATE TABLE t (a INT, b INT) IF 1 = 0 ALTER TABLE t DROP COLUMN b SELECT b FROM t", vec![]),
            ("CREATE TABLE t (a INT) ALTER TABLE t WITH CHECK ADD b INT, CHECK (b > 0) SELECT a, b, x FROM t", vec!["1:87 Unknown column 'x'"]),
            ("ALTER TABLE users DROP COLUMN email SELECT email FROM users", vec![]),
            ("CREATE SYNONYM s FOR dbo.users SELECT x FROM s", vec![]),
            ("CREATE TABLE t (a INT, INDEX ix (a), CONSTRAINT pk PRIMARY KEY (a)) SELECT ix FROM t", vec!["1:76 Unknown column 'ix'"]),
        ] {
            assert_eq!(marks(sql, Mssql), expected, "{sql}");
        }
        assert_eq!(marks("CREATE TABLE t (a INT, b INT); ALTER TABLE t DROP COLUMN b; SELECT b FROM t", Postgres), Vec::<String>::new());
    }

    #[test]
    fn postgres_lock_strengths_and_mysql_assignments() {
        use DatabaseKind::{Mysql, Postgres};
        for (sql, kind) in [
            ("SELECT id FROM users FOR NO KEY UPDATE; SELECT id FROM users u FOR KEY SHARE OF u SKIP LOCKED", Postgres),
            ("WITH a AS (SELECT id FROM users FOR NO KEY UPDATE NOWAIT) SELECT id FROM a FOR UPDATE", Postgres),
            ("SELECT @x := id FROM users", Mysql),
            ("SELECT @x := @x + 1 AS n, (@y := id > 1 OR name = 'x'), IF(@a := 1, 2, 3) FROM users WHERE (@z := id) > 1", Mysql),
            ("SELECT @a := @b := 1", Mysql),
            ("SELECT @x, @@sql_mode, @@session.sql_mode FROM users WHERE id > @x", Mysql),
        ] {
            assert_eq!(marks(sql, kind), Vec::<String>::new(), "{sql}");
        }
        for (sql, kind, expected) in [
            ("SELECT nope FROM users FOR NO KEY UPDATE", Postgres, "1:8 Unknown column 'nope'"),
            ("SELECT id FROM nope FOR KEY SHARE", Postgres, "1:16 Unknown table 'nope'"),
            ("SELECT id FROM users FOR NO UPDATE", Postgres, "1:26 Expected: one of UPDATE or SHARE, found: NO"),
            ("SELECT id FROM users FOR KEY UPDATE", Postgres, "1:26 Expected: one of UPDATE or SHARE, found: KEY"),
            ("SELECT @x := nope FROM users", Mysql, "1:14 Unknown column 'nope'"),
            ("SELECT @x := = id FROM users", Mysql, "1:14 Expected: an expression, found: ="),
            ("SELECT id := 1 FROM users", Mysql, "1:11 Expected: end of statement, found: :="),
        ] {
            assert_eq!(marks(sql, kind), [expected], "{sql}");
        }
    }

    #[test]
    fn mssql_query_hints() {
        for sql in [
            "UPDATE users SET name = 'x' WHERE id = 1 OPTION (RECOMPILE, MAXDOP 1); SELECT id FROM users",
            "UPDATE a SET name = 'x' FROM users a JOIN log l ON l.id = a.id OPTION (HASH JOIN, OPTIMIZE FOR (@x = 1, @y UNKNOWN), USE HINT ('A', 'B'))",
            "DELETE a FROM users a OPTION (LOOP JOIN)",
            "INSERT INTO users (id) SELECT id FROM log OPTION (RECOMPILE)",
            "SELECT id FROM users ORDER BY id OPTION (MAXDOP 1, FAST 10)",
            "WITH c AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM c WHERE n < 10) SELECT n FROM c OPTION (MAXRECURSION 0)",
            "MERGE users t USING log s ON t.id = s.id WHEN MATCHED THEN DELETE OPTION (RECOMPILE);",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("UPDATE users SET name = 'x' WHERE nope = 1 OPTION (RECOMPILE)", "1:35 Unknown column 'nope'"),
            ("UPDATE users SET name = = 'x' OPTION (RECOMPILE)", "1:25 Expected: an expression, found: ="),
            ("UPDATE users SET name = 'x' OPTION (RECOMPILE) WHERE id = 1", "1:29 Expected: end of statement, found: OPTION"),
            ("UPDATE users SET name = 'x' WHERE id = 1 OPTION (RECOMPIL)", "1:50 Expected: a query hint, found: RECOMPIL"),
            ("UPDATE users SET name = 'x' WHERE id = 1 OPTION (RECOMPILE,)", "1:60 Expected: a query hint, found: )"),
            ("UPDATE users SET name = 'x' WHERE id = 1 OPTION (RECOMPILE", "1:42 Expected: end of statement, found: OPTION"),
            ("UPDATE users SET name = 'x' WHERE id = 1 OPTION RECOMPILE", "1:42 Expected: end of statement, found: OPTION"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
        assert_eq!(marks("UPDATE users SET name = 'x' OPTION (RECOMPILE)", DatabaseKind::Postgres).len(), 1);
    }

    #[test]
    fn mssql_execute() {
        for sql in [
            "EXEC p; EXEC dbo.p 1, 'a'; EXECUTE p @x OUTPUT",
            "EXEC p @a = 1, @x = @x OUTPUT, @y = @z OUT",
            "EXECUTE @r = dbo.p @a = 1, @b = DEFAULT, @c = NULL, @d = -1",
            "DECLARE @x INT\nEXEC p 1, @x OUTPUT\nSELECT @x",
            "EXEC sp_executesql N'SELECT @n = COUNT(*) FROM users', N'@n INT OUTPUT', @n = @x OUTPUT",
            "EXEC ('SELECT 1'); EXEC (@sql); EXEC (N'SELECT ' + @c) AS USER = 'u'; EXEC ('SELECT ?', @x OUTPUT) AT srv",
            "EXEC p WITH RECOMPILE; EXEC p 1 WITH RESULT SETS ((id INT)); EXEC p WITH RESULT SETS NONE",
            "INSERT INTO users EXEC p; INSERT INTO users (id, name) EXEC dbo.p 1, @x",
            "INSERT INTO #t EXEC p @x OUTPUT; SELECT id FROM users",
            "INSERT INTO @t (id) EXECUTE sp_executesql N'SELECT 1'; INSERT users EXEC ('SELECT 1, 2')",
        ] {
            assert_eq!(mssql_marks(sql), Vec::<String>::new(), "{sql}");
        }
        for (sql, expected) in [
            ("EXEC p @x OUTPUT; SELECT nope FROM users", "1:26 Unknown column 'nope'"),
            ("INSERT INTO nope EXEC p", "1:13 Unknown table 'nope'"),
            ("EXEC p 1 2", "1:10 Expected: end of statement, found: 2"),
            ("EXEC p 1,", "1:9 Expected: an expression, found: EOF"),
            ("EXEC p @x OUTPUT OUTPUT", "1:18 Expected: end of statement, found: OUTPUT"),
            ("EXEC ('SELECT 1'", "1:16 Expected: ), found: EOF"),
            ("INSERT INTO users (id) EXEC p 1 2", "1:33 Expected: end of statement, found: 2"),
            // OUTPUT 절과 INSERT ... EXEC 는 함께 쓸 수 없다 (Msg 483)
            ("INSERT INTO users OUTPUT inserted.id EXEC p", "1:38 Expected: SELECT, VALUES, or a subquery in the query body, found: EXEC"),
        ] {
            assert_eq!(mssql_marks(sql), [expected], "{sql}");
        }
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
    fn oracle_values_without_parentheses_are_not_columns() {
        let check = |kind: DatabaseKind, sql: &str| validate(sql, kind, Some(&schema())).into_iter().map(|m| m.message).collect::<Vec<_>>();
        for name in ["SYSTIMESTAMP", "sessiontimezone", "DBTIMEZONE", "UID", "ORA_INVOKING_USER", "ORA_INVOKING_USERID", "ORA_ROWSCN", "OBJECT_VALUE", "BINARY_FLOAT_NAN", "binary_double_infinity"] {
            let sql = format!("SELECT id FROM users WHERE name = {name}");
            assert!(check(DatabaseKind::Oracle, &sql).is_empty(), "{name}");
            for kind in [DatabaseKind::Mssql, DatabaseKind::Mysql, DatabaseKind::Postgres, DatabaseKind::Sqlite] {
                assert_eq!(check(kind, &sql), [format!("Unknown column '{name}'")], "{kind:?}");
            }
        }
        // 의사 컬럼만 별칭을 붙일 수 있다
        assert!(check(DatabaseKind::Oracle, "SELECT u.ORA_ROWSCN FROM users u").is_empty());
        assert_eq!(check(DatabaseKind::Oracle, "SELECT u.systimestamp FROM users u"), ["Unknown column 'systimestamp' in table 'users'"]);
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

    /// day, month 등 날짜 부분과 이름이 같은 컬럼이 있는 테이블(cal)과 없는 테이블(ev)로 검사한 메시지
    fn marked(kind: DatabaseKind, sql: &str) -> Vec<String> {
        let mut s = schema();
        s.insert("cal".into(), ["id", "day", "month", "d", "n", "y", "at"].iter().map(|c| c.to_string()).collect());
        s.insert("ev".into(), ["id", "at", "until"].iter().map(|c| c.to_string()).collect());
        validate(sql, kind, Some(&s)).into_iter().map(|m| m.message).collect()
    }

    /// 모든 함수가 받는 날짜 부분
    const YEAR_TO_MS: &str = "year yy yyyy quarter qq q month mm m day dd d week wk ww hour hh minute mi n second ss s millisecond ms";

    /// SQL Server 날짜 부분 전부 (전체 이름과 약어 40개)
    const ALL_DATEPARTS: &str = "year yy yyyy quarter qq q month mm m dayofyear dy y day dd d week wk ww weekday dw w hour hh minute mi n second ss s millisecond ms microsecond mcs nanosecond ns tzoffset tz iso_week isowk isoww";

    /// 함수가 받는 날짜 부분은 오류가 없고, 받지 않는 것은 없는 컬럼으로 나온다 (SQL Server 2025 에서 확인한 조합)
    #[test]
    fn mssql_dateparts_accepted_by_each_function() {
        let cases = [
            ("DATEADD", "dayofyear dy y weekday dw w microsecond mcs nanosecond ns", ", 1, at"),
            ("DATEDIFF", "dayofyear dy y weekday dw w microsecond mcs nanosecond ns", ", at, until"),
            ("DATEDIFF_BIG", "dayofyear dy y weekday dw w microsecond mcs nanosecond ns", ", at, until"),
            ("DATENAME", "dayofyear dy y weekday dw w microsecond mcs nanosecond ns tzoffset tz iso_week isowk isoww", ", at"),
            ("DATEPART", "dayofyear dy y weekday dw w microsecond mcs nanosecond ns tzoffset tz iso_week isowk isoww", ", at"),
            ("DATETRUNC", "dayofyear dy y microsecond mcs iso_week isowk isoww", ", at"),
            ("DATE_BUCKET", "", ", 1, at"),
        ];
        for (f, extra, rest) in cases {
            let accepted: Vec<&str> = YEAR_TO_MS.split(' ').chain(extra.split(' ')).collect();
            for part in ALL_DATEPARTS.split(' ') {
                for name in [part.to_string(), part.to_uppercase()] {
                    let sql = format!("SELECT {f}({name}{rest}) FROM ev");
                    let want = if accepted.contains(&part) { vec![] } else { vec![format!("Unknown column '{name}'")] };
                    assert_eq!(marked(DatabaseKind::Mssql, &sql), want, "{sql}");
                }
            }
        }
    }

    #[test]
    fn mssql_dateparts_in_any_clause_and_layout() {
        for sql in [
            "SELECT DATEADD(day, DATEDIFF(day, 0, at), 0) FROM ev",
            "SELECT dateAdd (\n  /* unit */ Mi -- minutes\n , 1, at) FROM ev",
            "SELECT e.id FROM ev e WHERE DATEDIFF(hour, e.at, e.until) > 1 ORDER BY DATEPART(dw, e.at)",
            "SELECT e.id FROM ev e JOIN cal c ON c.at = DATEADD(dd, 1, e.at)",
            "WITH x AS (SELECT DATEADD(mi, 1, at) AS t FROM ev) SELECT DATEPART(hh, x.t) FROM x",
            "SELECT id FROM ev WHERE EXISTS (SELECT 1 FROM cal c WHERE DATEDIFF(ss, c.at, ev.at) = 0)",
            "SELECT DATEPART(week, at), COUNT(*) FROM ev GROUP BY DATEPART(week, at) HAVING MIN(DATEPART(week, at)) > 1",
            "SELECT DATEPART(day, at) AS day FROM ev WHERE DATEPART(day, at) = 1",
            "UPDATE ev SET at = DATEADD(day, 1, at) WHERE DATEDIFF(day, at, until) = 0",
            "DELETE FROM ev WHERE at < DATEADD(year, -1, GETDATE())",
            "SELECT id FROM ev UNION ALL SELECT DATEPART(y, at) FROM ev",
        ] {
            assert_eq!(marked(DatabaseKind::Mssql, sql), Vec::<String>::new(), "{sql}");
        }
    }

    #[test]
    fn mssql_dateparts_do_not_hide_other_unknown_columns() {
        for (sql, want) in [
            ("SELECT DATEADD(day, 1, at) FROM ev WHERE day = 1", vec!["Unknown column 'day'"]),
            ("SELECT DATEADD(day, day, at) FROM cal", vec![]),
            ("SELECT DATEADD(day, day, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT DATEDIFF(day, at, nope) FROM ev", vec!["Unknown column 'nope'"]),
            ("SELECT DATEDIFF(day, nope, at) FROM ev", vec!["Unknown column 'nope'"]),
        ] {
            assert_eq!(marked(DatabaseKind::Mssql, sql), want, "{sql}");
        }
    }

    #[test]
    fn mssql_datepart_names_elsewhere_are_still_columns() {
        for (sql, want) in [
            // 진짜 컬럼과 없는 컬럼
            ("SELECT day, month, d, n, y FROM cal WHERE day = 1 ORDER BY month", vec![]),
            ("SELECT day FROM ev", vec!["Unknown column 'day'"]),
            // 따옴표·한정자·식은 날짜 부분이 아니다
            ("SELECT DATEADD([day], 1, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT DATEADD(\"day\", 1, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT DATEADD(ev.day, 1, at) FROM ev", vec!["Unknown column 'day' in table 'ev'"]),
            ("SELECT DATEADD((day), 1, at) FROM ev", vec!["Unknown column 'day'"]),
            // 모르는 이름과 그 함수가 받지 않는 날짜 부분
            ("SELECT DATEADD(foo, 1, at) FROM ev", vec!["Unknown column 'foo'"]),
            ("SELECT DATEADD(iso_week, 1, at) FROM ev", vec!["Unknown column 'iso_week'"]),
            ("SELECT DATETRUNC(weekday, at) FROM ev", vec!["Unknown column 'weekday'"]),
            ("SELECT DATE_BUCKET(dayofyear, 1, at) FROM ev", vec!["Unknown column 'dayofyear'"]),
            // 다른 함수
            ("SELECT DAY(at), MONTH(at), YEAR(at) FROM ev", vec![]),
            ("SELECT DAY(day) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT dbo.DATEADD(day, 1, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT my_diff(day, at) FROM ev", vec!["Unknown column 'day'"]),
        ] {
            assert_eq!(marked(DatabaseKind::Mssql, sql), want, "{sql}");
        }
    }

    #[test]
    fn dateparts_of_other_databases_are_unchanged() {
        // Oracle 26ai 의 DATEDIFF 는 단위를 받는다
        assert_eq!(marked(DatabaseKind::Oracle, "SELECT DATEDIFF(day, at) FROM ev"), Vec::<String>::new());
        assert_eq!(marked(DatabaseKind::Oracle, "SELECT DATEDIFF(foo, at) FROM ev"), vec!["Unknown column 'foo'"]);
        for kind in [DatabaseKind::Mysql, DatabaseKind::Postgres, DatabaseKind::Sqlite] {
            assert_eq!(marked(kind, "SELECT DATEDIFF(day, at) FROM ev"), vec!["Unknown column 'day'"], "{kind:?}");
            assert_eq!(marked(kind, "SELECT DATEDIFF(day, at) FROM cal"), Vec::<String>::new(), "{kind:?}");
        }
    }

    /// TIMESTAMPDIFF, TIMESTAMPADD 가 받는 단위와 받지 않는 단위 (MySQL 26.10 에서 확인한 조합)
    const MYSQL_UNITS: &str = "microsecond second minute hour day week month quarter year sql_tsi_second sql_tsi_minute sql_tsi_hour sql_tsi_day sql_tsi_week sql_tsi_month sql_tsi_quarter sql_tsi_year";
    const MYSQL_COMPOUND: &str = "second_microsecond minute_microsecond minute_second hour_microsecond hour_second hour_minute day_microsecond day_second day_minute day_hour year_month";
    const MYSQL_NOT_UNITS: &str = "sql_tsi_microsecond sql_tsi_frac_second sql_tsi_day_hour frac_second month_day year_day dayofyear_x foo";

    fn my(sql: &str) -> Vec<String> {
        marked(DatabaseKind::Mysql, sql)
    }

    /// (줄, 시작 칸, 끝 칸)
    fn my_at(sql: &str) -> Vec<(u64, u64, u64)> {
        validate(sql, DatabaseKind::Mysql, None).into_iter().map(|m| (m.line, m.start_col, m.end_col)).collect()
    }

    /// 서버에서 확인한 자리: 세 DB 는 `SET x = DEFAULT`, PostgreSQL 은 괄호와 행에서도 받는다
    #[test]
    fn default_in_update_is_not_a_column() {
        use DatabaseKind::{Mssql, Mysql, Postgres, Sqlite};
        let schema = Schema::from([("emp".to_string(), ["id", "sal", "comm"].map(String::from).into_iter().collect())]);
        let check = |sql: &str, kind| -> Vec<String> {
            validate_full(sql, kind, Some(&schema), None, Default::default()).into_iter().map(|m| m.message).collect()
        };
        let unknown = |name: &str| vec![format!("Unknown column '{name}'")];
        for sql in ["UPDATE emp SET sal = DEFAULT", "UPDATE emp SET comm = 1, sal = default WHERE id = 1"] {
            for kind in [Mssql, Mysql, Postgres] {
                assert_eq!(check(sql, kind), [""; 0], "{kind:?} {sql}");
            }
            assert_eq!(check(sql, Sqlite).len(), 1, "{sql}");
        }
        let rows = ["UPDATE emp SET sal = (DEFAULT)", "UPDATE emp SET (sal, comm) = (DEFAULT, 1)", "UPDATE emp SET (sal, comm) = ROW(1, DEFAULT)",
            "WITH u AS (UPDATE emp SET sal = DEFAULT RETURNING id) SELECT id FROM u"];
        for sql in rows {
            assert_eq!(check(sql, Postgres), [""; 0], "{sql}");
        }
        for sql in &rows[..3] {
            for kind in [Mssql, Mysql, Sqlite] {
                assert_eq!(check(sql, kind), unknown("DEFAULT"), "{kind:?} {sql}");
            }
        }
        // 받지 않는 자리와 같은 문장의 다른 오류는 그대로 표시한다
        for kind in [Mssql, Mysql, Postgres, Sqlite] {
            for sql in ["UPDATE emp SET sal = DEFAULT + 1", "UPDATE emp SET sal = 1 WHERE sal = DEFAULT", "SELECT DEFAULT FROM emp",
                "UPDATE emp SET sal = CASE WHEN 1 = 1 THEN DEFAULT END", "DELETE FROM emp WHERE sal = DEFAULT",
                "UPDATE emp SET sal = (SELECT DEFAULT FROM emp)"] {
                assert_eq!(check(sql, kind), unknown("DEFAULT"), "{kind:?} {sql}");
            }
            assert_eq!(check("UPDATE emp SET sal = emp.DEFAULT", kind), ["Unknown column 'DEFAULT' in table 'emp'"]);
        }
        for kind in [Mssql, Mysql, Postgres] {
            assert_eq!(check("UPDATE emp SET sal = DEFAULT, comm = nope", kind), unknown("nope"));
        }
        for (sql, kind) in [("\"default\"", Mssql), ("[default]", Mssql), ("\"default\"", Postgres), ("`default`", Mysql)] {
            assert_eq!(check(&format!("UPDATE emp SET sal = {sql}"), kind), unknown("default"), "{kind:?} {sql}");
        }
        // INSERT 의 값은 전과 같이 표시가 없다
        for kind in [Mssql, Mysql, Postgres] {
            assert_eq!(check("INSERT INTO emp (id, sal) VALUES (1, DEFAULT)", kind), [""; 0]);
        }
        assert_eq!(check("INSERT INTO emp (id) SELECT id FROM emp ON CONFLICT (id) DO UPDATE SET sal = DEFAULT", Postgres), [""; 0]);
        assert_eq!(check("INSERT INTO emp (id) SELECT id FROM emp ON DUPLICATE KEY UPDATE sal = DEFAULT", Mysql), [""; 0]);
    }

    #[test]
    fn mysql_units_accepted_by_each_function() {
        let formats = "date time datetime timestamp";
        let all: Vec<&str> = [MYSQL_UNITS, MYSQL_COMPOUND, MYSQL_NOT_UNITS, formats].iter().flat_map(|s| s.split(' ')).collect();
        for (f, accepted, rest) in [
            ("TIMESTAMPDIFF", MYSQL_UNITS, "at, until"),
            ("TIMESTAMPADD", MYSQL_UNITS, "1, at"),
            ("GET_FORMAT", formats, "'ISO'"),
        ] {
            for unit in &all {
                for name in [unit.to_string(), unit.to_uppercase()] {
                    let sql = format!("SELECT {f}({name}, {rest}) FROM ev");
                    let want = if accepted.split(' ').any(|u| u == *unit) { vec![] } else { vec![format!("Unknown column '{name}'")] };
                    assert_eq!(my(&sql), want, "{sql}");
                }
            }
        }
    }

    #[test]
    fn mysql_units_in_interval_and_extract() {
        for unit in MYSQL_UNITS.split(' ').chain(MYSQL_COMPOUND.split(' ')) {
            for u in [unit.to_string(), unit.to_uppercase()] {
                for e in [
                    format!("EXTRACT({u} FROM at)"),
                    format!("DATE_ADD(at, INTERVAL 1 {u})"),
                    format!("DATE_SUB(at, INTERVAL '1:1' {u})"),
                    format!("ADDDATE(at, INTERVAL id {u})"),
                    format!("SUBDATE(at, INTERVAL -1 {u})"),
                    format!("at + INTERVAL (1 + 1) {u}"),
                    format!("at - INTERVAL 1 + 1 {u} - INTERVAL 1 {u}"),
                    format!("INTERVAL 1 {u} + at"),
                    format!("COUNT(*) OVER (ORDER BY at RANGE BETWEEN INTERVAL 1 {u} PRECEDING AND INTERVAL 2 {u} FOLLOWING)"),
                ] {
                    let sql = format!("SELECT {e} FROM ev");
                    assert_eq!(my(&sql), Vec::<String>::new(), "{sql}");
                }
            }
        }
        for unit in MYSQL_NOT_UNITS.split(' ') {
            for sql in [format!("SELECT EXTRACT({unit} FROM at) FROM ev"), format!("SELECT at + INTERVAL 1 {unit} FROM ev")] {
                assert_eq!(my(&sql).len(), 1, "{sql}");
            }
        }
    }

    #[test]
    fn mysql_units_in_any_clause_and_layout() {
        for sql in [
            "SELECT timestampDiff (\n  /* unit */ Minute -- c\n , at, until) FROM ev",
            "SELECT extract(\n  /* unit */ Year_Month # c\n FROM at) FROM ev",
            "SELECT at + INTERVAL\n '1 2' /* c */\n day_hour AS t FROM ev",
            "SELECT TIMESTAMPADD(DAY, TIMESTAMPDIFF(DAY, at, until), DATE_ADD(at, INTERVAL EXTRACT(DAY_HOUR FROM until) HOUR_MINUTE)) FROM ev",
            "SELECT DATE_ADD(at, INTERVAL CASE WHEN id = 1 THEN '1:1' ELSE '2:2' END HOUR_MINUTE) FROM ev",
            "SELECT DATE_ADD(at, INTERVAL (SELECT MAX(c.day) FROM cal c) YEAR_MONTH) FROM ev",
            "SELECT e.id FROM ev e WHERE TIMESTAMPDIFF(HOUR, e.at, e.until) > 1 AND e.at > NOW() - INTERVAL '1 1' DAY_HOUR ORDER BY EXTRACT(YEAR_MONTH FROM e.at)",
            "SELECT e.id FROM ev e JOIN cal c ON c.at = TIMESTAMPADD(DAY, 1, e.at) AND EXTRACT(YEAR_MONTH FROM c.at) = 202601",
            "WITH x AS (SELECT TIMESTAMPADD(MINUTE, 1, at) AS t FROM ev) SELECT TIMESTAMPDIFF(DAY, x.t, NOW()), EXTRACT(DAY_HOUR FROM x.t) FROM x",
            "SELECT id FROM ev WHERE EXISTS (SELECT 1 FROM cal c WHERE TIMESTAMPDIFF(SECOND, c.at, ev.at) = EXTRACT(DAY_SECOND FROM ev.at))",
            "SELECT EXTRACT(YEAR_MONTH FROM at), COUNT(*) FROM ev GROUP BY EXTRACT(YEAR_MONTH FROM at) HAVING MIN(TIMESTAMPDIFF(DAY, at, until)) > 1",
            "SELECT DATE_FORMAT(at, GET_FORMAT(DATE, 'EUR')) FROM ev UNION ALL SELECT at FROM ev",
            "UPDATE ev SET at = at + INTERVAL '1:1' HOUR_MINUTE WHERE TIMESTAMPDIFF(DAY, at, until) = 0",
            "DELETE FROM ev WHERE at < NOW() - INTERVAL '1-1' YEAR_MONTH",
            "INSERT INTO ev (id, at) SELECT id, at + INTERVAL '1 1' DAY_HOUR FROM ev",
            "INSERT INTO ev (id, at) VALUES (1, NOW() + INTERVAL '1 1' DAY_HOUR)",
            "CREATE VIEW v AS SELECT EXTRACT(YEAR_MONTH FROM at) AS ym FROM ev",
            "CREATE TABLE n (at DATETIME, ym INT GENERATED ALWAYS AS (EXTRACT(YEAR_MONTH FROM at)) STORED, CHECK (at > '2020-01-01' + INTERVAL '1-1' YEAR_MONTH))",
        ] {
            assert_eq!(my(sql), Vec::<String>::new(), "{sql}");
        }
    }

    #[test]
    fn mysql_unit_names_elsewhere_are_still_columns() {
        for (sql, want) in [
            // 진짜 컬럼과 없는 컬럼
            ("SELECT day, month FROM cal WHERE day = 1 ORDER BY month", vec![]),
            ("SELECT minute FROM ev", vec!["Unknown column 'minute'"]),
            ("SELECT TIMESTAMPDIFF(DAY, at, until) FROM ev WHERE day = 1", vec!["Unknown column 'day'"]),
            ("SELECT TIMESTAMPADD(DAY, day, at) FROM cal", vec![]),
            ("SELECT TIMESTAMPADD(DAY, day, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT TIMESTAMPDIFF(DAY, nope, nada) FROM ev", vec!["Unknown column 'nope'", "Unknown column 'nada'"]),
            ("SELECT at + INTERVAL day DAY_HOUR FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT EXTRACT(YEAR_MONTH FROM nope) FROM ev", vec!["Unknown column 'nope'"]),
            ("SELECT year_month FROM ev", vec!["Unknown column 'year_month'"]),
            // 따옴표·한정자·식은 단위가 아니다
            ("SELECT TIMESTAMPDIFF(`minute`, at, until) FROM ev", vec!["Unknown column 'minute'"]),
            ("SELECT TIMESTAMPDIFF(ev.day, at, until) FROM ev", vec!["Unknown column 'day' in table 'ev'"]),
            ("SELECT TIMESTAMPDIFF((day), at, until) FROM ev", vec!["Unknown column 'day'"]),
            // 모르는 단위, 다른 함수
            ("SELECT TIMESTAMPDIFF(foo, at, until) FROM ev", vec!["Unknown column 'foo'"]),
            ("SELECT DATEDIFF(day, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT DATEADD(day, 1, at) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT x.TIMESTAMPDIFF(day, at, until) FROM ev", vec!["Unknown column 'day'"]),
            ("SELECT DATE(date), DAY(day) FROM ev", vec!["Unknown column 'date'", "Unknown column 'day'"]),
        ] {
            assert_eq!(my(sql), want, "{sql}");
        }
    }

    #[test]
    fn mysql_compound_units_do_not_hide_syntax_errors() {
        // 복합 단위가 있는 문장의 다른 구문 오류: 같은 자리에 DAY 를 쓴 문장과 같은 오류가 원래 위치에 나온다
        for (sql, at) in [
            ("SELECT EXTRACT(YEAR_MONTH FROM at),\n  FROM ev WHERE", (2, 8, 10)),
            ("SELECT EXTRACT(YEAR_MONTH FROM at until) FROM ev", (1, 35, 40)),
            ("SELECT at + INTERVAL 1 DAY_HOUR\nFROM ev WHERE id = = 1", (2, 20, 21)),
            ("SELECT DATE_ADD(at, INTERVAL 1 DAY_HOUR 5) FROM ev", (1, 41, 42)),
            ("SELECT DATE_ADD(at, INTERVAL (id id) DAY_HOUR) FROM ev", (1, 34, 36)),
            ("SELECT at + INTERVAL EXTRACT(DAY_HOUR FROM at at) DAY_HOUR FROM ev", (1, 47, 49)),
        ] {
            assert_eq!(my_at(sql), vec![at], "{sql}");
            let all = |s: &str| validate(s, DatabaseKind::Mysql, None).into_iter().map(|m| (m.line, m.start_col, m.end_col, m.message)).collect::<Vec<_>>();
            assert_eq!(all(sql), all(&sql.replace("YEAR_MONTH", "DAY       ").replace("DAY_HOUR", "DAY     ")), "{sql}");
        }
        // 단위 자리가 아니거나 문법에 맞지 않는 복합 단위는 그대로 오류 (구문 오류 또는 없는 컬럼)
        for sql in [
            "SELECT EXTRACT(YEAR_MONTH, at) FROM ev",
            "SELECT EXTRACT(`year_month` FROM at) FROM ev",
            "SELECT at + INTERVAL 1 `day_hour` FROM ev",
            "SELECT at + INTERVAL 1 DAY_HOUR(2) FROM ev",
            "SELECT at + INTERVAL 1 SECOND_MICROSECOND(2) FROM ev",
            "SELECT at + INTERVAL 1 DAY_HOUR TO DAY FROM ev",
            "SELECT at + INTERVAL DAY_HOUR FROM ev",
            "SELECT at + INTERVAL 1 FROM ev",
            "SELECT DATE_ADD(at, 1 DAY_HOUR) FROM ev",
            "SELECT at + INTERVAL 1 foo FROM ev",
        ] {
            assert_eq!(my(sql).len(), 1, "{sql}");
        }
        // 뒤에 오는 문장의 위치도 그대로
        assert_eq!(my_at("SELECT NOW() + INTERVAL '1 1' DAY_HOUR;\nSELECT 1 +;"), my_at("SELECT NOW() + INTERVAL '1 1' DAY     ;\nSELECT 1 +;"));
    }

    #[test]
    fn mysql_dialect_with_units_parses_like_the_original() {
        for sql in [
            "SELECT `a b`, 'it\\'s', \"x\", @v, 1st FROM t # c\n WHERE a DIV 2 = 1 AND b REGEXP 'x' LIMIT 1, 2",
            "SELECT * FROM t USE INDEX (ix) STRAIGHT_JOIN u ON t.id = u.id WHERE MATCH (a) AGAINST ('x' IN BOOLEAN MODE)",
            "LOCK TABLES t READ, u AS v WRITE; UNLOCK TABLES",
            "INSERT INTO t SET a = 1, b = 2 ON DUPLICATE KEY UPDATE a = 3",
            "CREATE TABLE t2 (id INT AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB SELECT 1 AS id",
            "GRANT SELECT ON d.* TO 'u'@'%'",
            "SELECT 1--1, a--b\nFROM t",
            "SELECT NOW() + INTERVAL 1 + 1 DAY, EXTRACT(DAY FROM a), INTERVAL '1' SECOND (2, 3), MAX(`interval`) FROM t",
            "SELECT a + INTERVAL b + INTERVAL 1 DAY HOUR FROM t",
            // 구문 오류: 메시지와 위치도 같다
            "SELECT NOW() + INTERVAL 1 foo",
            "SELECT NOW() + INTERVAL",
            "SELECT INTERVAL(1, 2, 3)",
            "SELECT DATE_ADD(a, INTERVAL (1 2) DAY)",
            "SELECT EXTRACT(foo FROM a)",
            "SELECT EXTRACT(DAY a)",
            "SELECT * FROM t WHERE",
            "SELECT * FROM t STRAIGHT_JOIN",
        ] {
            let parse = |d: &dyn Dialect| Parser::parse_sql(d, sql).map_err(|e| e.to_string());
            assert_eq!(parse(&MySqlWithUnits(MySqlDialect {})), parse(&MySqlDialect {}), "{sql}");
        }
    }

    #[test]
    fn mysql_units_leave_other_databases_unchanged() {
        for kind in [DatabaseKind::Oracle, DatabaseKind::Mssql, DatabaseKind::Postgres, DatabaseKind::Sqlite] {
            for (f, unit) in [("TIMESTAMPDIFF", "day"), ("TIMESTAMPADD", "day"), ("GET_FORMAT", "date")] {
                // Oracle 26ai 에도 TIMESTAMPDIFF 가 있다
                if (kind, f) == (DatabaseKind::Oracle, "TIMESTAMPDIFF") {
                    continue;
                }
                let sql = format!("SELECT {f}({unit}, at) FROM ev");
                assert_eq!(marked(kind, &sql), vec![format!("Unknown column '{unit}'")], "{kind:?}");
            }
        }
        for kind in [DatabaseKind::Mssql, DatabaseKind::Sqlite] {
            assert_eq!(marked(kind, "SELECT EXTRACT(YEAR_MONTH FROM at) FROM ev").len(), 1, "{kind:?}");
            assert_eq!(marked(kind, "SELECT at + INTERVAL '1' DAY_HOUR + 1 FROM ev").len(), 1, "{kind:?}");
        }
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
    fn oracle_connect_by_without_start_with() {
        use DatabaseKind::Oracle;
        let mut schema = emp_dept();
        schema.insert("org".into(), ["id", "mgr_id", "name"].iter().map(|s| s.to_string()).collect());
        let at = |sql: &str| -> Vec<(u64, String)> {
            validate(sql, Oracle, Some(&schema))
                .into_iter()
                .map(|m| (m.line, sql.lines().nth(m.line as usize - 1).unwrap().chars().skip(m.start_col as usize - 1).take((m.end_col - m.start_col) as usize).collect()))
                .collect()
        };
        for sql in [
            "select *
    from dual 
connect by level <= 2;",
            "select * from dual start with 1=1 connect by level <= 2",
            "select * from dual connect by level <= 2 start with 1=1",
            "select level, o.name from org o connect by prior o.id = o.mgr_id",
            "select x.n from (select level n from dual connect by level <= 3) x where x.n > 1",
            "select level from dual connect by level <= 3 union all select 1 from dual",
            "select level from dual connect by level <= 3 order by 1;
select level from dual connect by level <= 2",
            "select level, connect_by_isleaf, connect_by_iscycle from org start with mgr_id is null connect by prior id = mgr_id",
        ] {
            assert!(at(sql).is_empty(), "{sql}: {:?}", at(sql));
        }
        // 넣은 글자 뒤 같은 줄의 오류도 원래 위치에 표시
        assert_eq!(at("select * from org connect by level <= 2 order by nope"), vec![(1, "nope".to_string())]);
        assert_eq!(at("select nope from org connect by level <= 2"), vec![(1, "nope".to_string())]);
        // 조건이 빠진 CONNECT BY 는 여전히 오류
        assert!(!at("select * from dual connect by;").is_empty());
        // 계층 쿼리 문법: NOCYCLE, ORDER SIBLINGS BY, CONNECT_BY_ROOT, select 목록의 PRIOR, 계층 절 뒤의 GROUP BY / HAVING
        for sql in [
            "select level, name from org connect by nocycle prior id = mgr_id start with mgr_id is null",
            "select level, name from org start with mgr_id is null connect by nocycle prior id = mgr_id",
            "select name from org connect by prior id = mgr_id order siblings by name desc",
            "select connect_by_root name, connect_by_root name as r, connect_by_root(name) r2 from org connect by prior id = mgr_id",
            "select prior name, name, sys_connect_by_path(name, '/') from org start with mgr_id is null connect by prior id = mgr_id",
            "select level, count(*) from org start with mgr_id is null connect by prior id = mgr_id group by level having count(*) > 0",
            "select level, count(*) from org
connect by prior id = mgr_id
group by level
having count(*) > 0
order by 1",
        ] {
            assert!(at(sql).is_empty(), "{sql}: {:?}", at(sql));
        }
        // 옮기거나 지운 절 안의 오류도 원래 위치에
        assert_eq!(at("select level, count(*) from org
connect by prior id = mgr_id
group by level
having max(nope) > 0"), vec![(4, "nope".to_string())]);
        assert_eq!(at("select level from org connect by prior id = mgr_id group by nope"), vec![(1, "nope".to_string())]);
        assert_eq!(at("select level from org start with nope is null connect by nocycle prior id = mgr_id"), vec![(1, "nope".to_string())]);
        assert_eq!(at("select prior nope from org connect by prior id = mgr_id"), vec![(1, "nope".to_string())]);
        // CONNECT BY 가 없는 문장의 SIBLINGS / PRIOR, CONNECT 오타는 오류
        assert!(!at("select name from org order siblings by name").is_empty());
        assert!(!at("select name from org conect by prior id = mgr_id").is_empty());
        assert_eq!(at("select name from org conect by id = mgr_id"), vec![(1, "by".to_string())]);
        // 다른 DB 에서 level 은 의사 컬럼이 아니다
        assert_eq!(check(DatabaseKind::Postgres, "SELECT level FROM emp"), vec!["Unknown column 'level'"]);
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
    fn mssql_multipart_names_methods_and_next_value_for() {
        let mut s = Schema::new();
        s.insert("emp".into(), ["emp_id", "sal", "x", "g"].iter().map(|c| c.to_string()).collect());
        let ms = |sql: &str| validate(sql, DatabaseKind::Mssql, Some(&s)).into_iter().map(|m| (m.message, m.severity)).collect::<Vec<_>>();
        for sql in [
            "SELECT t.sal FROM db1..emp t",
            "SELECT t.sal FROM srv.db1.dbo.emp t",
            "SELECT t.sal FROM srv..dbo.emp t",
            "SELECT t.sal FROM srv...emp t",
            "SELECT t.x.value('(/a)[1]', 'int'), x.value('.', 'int') FROM emp t",
            "SELECT t.g.STArea(), t.g.STSrid FROM emp t",
            "SELECT geometry::STGeomFromText('POINT(1 1)', 0)",
            "SELECT n.c.value('.', 'int') FROM emp t CROSS APPLY t.x.nodes('/a') n(c)",
            "SELECT NEXT VALUE FOR db1.dbo.seq_a, t.sal FROM emp t",
            "INSERT INTO emp (emp_id) VALUES (NEXT VALUE FOR seq_a)",
            "SELECT '..' AS a FROM emp",
        ] {
            assert_eq!(ms(sql), vec![], "{sql}");
        }
        // 생략한 이름이어도 없는 테이블·컬럼은 그대로 잡는다
        assert_eq!(ms("SELECT t.nope FROM db1..emp t"), vec![("Unknown column 'nope' in table 'emp'".to_string(), None)]);
        assert_eq!(ms("SELECT 1 FROM db1..empx"), vec![("Unknown table 'empx'".to_string(), None)]);
        // 3·4 부분 컬럼 이름은 deprecated 경고
        assert_eq!(
            ms("SELECT db1.dbo.emp.sal FROM db1.dbo.emp"),
            vec![("More than two-part column name is deprecated; use table.column or alias.column".to_string(), Some("warning"))]
        );
    }

    #[test]
    fn postgres_field_selection_and_functional_notation() {
        let mut s = Schema::new();
        s.insert("emp".into(), ["emp_id", "sal", "addr"].iter().map(|c| c.to_string()).collect());
        let mut names = Names::default();
        names.routines.insert("full_name".into());
        let pg = |sql: &str| validate_full(sql, DatabaseKind::Postgres, Some(&s), Some(&names), Checks::default()).into_iter().map(|m| m.message).collect::<Vec<_>>();
        for sql in [
            "SELECT (e.addr).city FROM emp e",
            "SELECT (addr).city, (addr).* FROM emp",
            "SELECT (e.addr).zip FROM emp e WHERE (e.addr).city = 'x'",
            "SELECT e.full_name, full_name(e), row_to_json(e), e FROM emp e",
            "SELECT mydb.public.emp.sal FROM mydb.public.emp",
        ] {
            assert_eq!(pg(sql), Vec::<String>::new(), "{sql}");
        }
        // 컬럼·함수가 아닌 이름, 복합 컬럼 이름 오타는 그대로 잡는다
        assert_eq!(pg("SELECT e.nope FROM emp e"), ["Unknown column 'nope' in table 'emp'"]);
        assert_eq!(pg("SELECT (e.adr).city FROM emp e"), ["Unknown column 'adr' in table 'emp'"]);
        assert_eq!(pg("SELECT zz FROM emp e"), ["Unknown column 'zz'"]);
    }

    #[test]
    fn system_catalogs_and_uncached_schemas_are_not_unknown_tables() {
        let mut s = Schema::new();
        s.insert("emp".into(), ["emp_id"].iter().map(|c| c.to_string()).collect());
        let mut names = Names::default();
        names.schemas.insert("hr".into());
        let check = |kind: DatabaseKind, sql: &str| validate_full(sql, kind, Some(&s), Some(&names), Checks::default()).into_iter().map(|m| m.message).collect::<Vec<_>>();
        for (kind, sql) in [
            (DatabaseKind::Oracle, "SELECT t.table_name, v.sid FROM all_tables t, v$session v, sys.obj$ o, user_objects u, dictionary d"),
            (DatabaseKind::Mssql, "SELECT o.name FROM sys.objects o JOIN INFORMATION_SCHEMA.COLUMNS c ON 1 = 1, sysobjects s"),
            (DatabaseKind::Postgres, "SELECT c.relname FROM pg_catalog.pg_class c, pg_stat_activity a, information_schema.tables t"),
            (DatabaseKind::Mysql, "SELECT t.table_name FROM information_schema.tables t, performance_schema.threads p, mysql.user u"),
            (DatabaseKind::Sqlite, "SELECT name FROM sqlite_master"),
            // 캐시하지 않은 스키마, DB·서버를 붙인 이름
            (DatabaseKind::Oracle, "SELECT x.a FROM scott.whatever x"),
            (DatabaseKind::Mssql, "SELECT x.a FROM otherdb.dbo.whatever x"),
        ] {
            assert_eq!(check(kind, sql), Vec::<String>::new(), "{kind:?} {sql}");
        }
        // 캐시한 스키마의 없는 테이블, 스키마 없는 없는 테이블은 그대로 잡는다
        assert_eq!(check(DatabaseKind::Oracle, "SELECT 1 FROM hr.empx"), ["Unknown table 'empx'"]);
        assert_eq!(check(DatabaseKind::Oracle, "SELECT 1 FROM empx"), ["Unknown table 'empx'"]);
    }

    #[test]
    fn column_alias_scope_per_clause_and_dbms() {
        use DatabaseKind::*;
        let mut s = Schema::new();
        s.insert("emp".into(), ["a"].iter().map(|c| c.to_string()).collect());
        let check = |kind: DatabaseKind, sql: &str| validate(sql, kind, Some(&s)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        let cases = [
            ("SELECT a+1 x FROM emp WHERE x = 2", "in the WHERE clause"),
            ("SELECT a+1 x FROM emp GROUP BY x", "in GROUP BY"),
            ("SELECT a+1 x FROM emp GROUP BY x*2", "in an expression in GROUP BY"),
            ("SELECT a x, COUNT(*) c FROM emp GROUP BY a HAVING x = 1", "in HAVING"),
            ("SELECT a+1 x FROM emp ORDER BY x", "in ORDER BY"),
            ("SELECT a+1 x FROM emp ORDER BY x*2", "in an expression in ORDER BY"),
            ("SELECT a+1 x FROM emp WHERE EXISTS (SELECT 1 FROM emp q WHERE q.a = x)", "in a subquery in the WHERE clause"),
            ("SELECT a+1 x, x+1 y FROM emp", "in the SELECT list"),
            ("SELECT a+1 x, (SELECT x FROM emp q) y FROM emp", "in a subquery in the SELECT list"),
            ("SELECT a+1 x FROM emp ORDER BY (SELECT x FROM emp q)", "in a subquery in ORDER BY"),
        ];
        // 각 DB 에서 실행한 결과 (true = 실행됨)
        let ok: [(DatabaseKind, [bool; 10]); 5] = [
            (Oracle, [false, true, false, true, true, true, false, false, false, false]),
            (Mssql, [false, false, false, false, true, false, false, false, false, false]),
            (Postgres, [false, true, false, false, true, false, false, false, false, false]),
            (Mysql, [false, true, true, true, true, true, false, false, true, true]),
            (Sqlite, [true, true, true, true, true, true, true, false, false, true]),
        ];
        for (kind, row) in ok {
            for ((sql, place), good) in cases.iter().zip(row) {
                // SQL Server 는 GROUP BY 에 단독으로도 못 쓰므로 "식 안" 이라고 하지 않는다
                let place = if kind == Mssql && sql.contains("GROUP BY x*2") { "in GROUP BY" } else { place };
                let want = if good { vec![] } else { vec![format!("Column alias 'x' cannot be used {place}")] };
                assert_eq!(check(kind, sql), want, "{kind:?} {sql}");
            }
        }
        // 같은 이름의 실제 컬럼이 있으면 컬럼이다
        assert_eq!(check(Postgres, "SELECT a+1 a FROM emp WHERE a = 2"), Vec::<String>::new());
        // 별칭도 컬럼도 아니면 그대로 Unknown column
        assert_eq!(check(Postgres, "SELECT a+1 x FROM emp WHERE y = 2"), ["Unknown column 'y'"]);
        // 집합 연산의 ORDER BY 는 결과 컬럼 이름
        assert_eq!(check(Mssql, "SELECT a x FROM emp UNION SELECT a FROM emp ORDER BY x"), Vec::<String>::new());
    }

    #[test]
    fn on_clause_sees_only_its_join() {
        use DatabaseKind::*;
        let mut s = Schema::new();
        s.insert("emp".into(), ["a"].iter().map(|c| c.to_string()).collect());
        let check = |kind: DatabaseKind, sql: &str| validate(sql, kind, Some(&s)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        let hidden = |x: &str| vec![format!("Table or alias '{x}' is not visible in this ON clause; it is not part of this join")];
        let none = Vec::<String>::new();
        let cases = [
            ("SELECT 1 FROM emp s JOIN emp s2 ON s3.a = 1 JOIN emp s3 ON 1 = 1", hidden("s3")),
            ("SELECT 1 FROM emp s, emp s2 JOIN emp s3 ON s.a = s3.a", hidden("s")),
            ("SELECT 1 FROM emp s JOIN emp s2 ON s3.a = s.a, emp s3", hidden("s3")),
            ("SELECT 1 FROM emp s JOIN (emp s2 JOIN emp s3 ON s.a = s3.a) ON s.a = s2.a", hidden("s")),
            ("SELECT 1 FROM emp s JOIN emp s2 ON EXISTS (SELECT 1 FROM emp q WHERE q.a = s3.a) JOIN emp s3 ON 1 = 1", hidden("s3")),
            ("SELECT 1 FROM emp s JOIN (emp s2 JOIN emp s3 ON s2.a = s3.a) ON s.a = s3.a", none.clone()),
            ("SELECT 1 FROM emp s JOIN emp s2 ON s.a = s2.a LEFT JOIN emp s3 ON s3.a = s.a AND s2.a = 1", none.clone()),
            // ON 안 서브쿼리가 같은 이름을 다시 정의하면 그 이름이다. 바깥 쿼리의 이름도 보인다
            ("SELECT 1 FROM emp s JOIN emp s2 ON EXISTS (SELECT 1 FROM emp s3 WHERE s3.a = s.a) JOIN emp s3 ON 1 = 1", none.clone()),
            ("SELECT (SELECT 1 FROM emp i JOIN emp j ON j.a = o.a) FROM emp o", none.clone()),
        ];
        for kind in [Oracle, Mssql, Postgres, Mysql] {
            for (sql, want) in &cases {
                assert_eq!(&check(kind, sql), want, "{kind:?} {sql}");
            }
        }
        // Oracle: USING / NATURAL JOIN 컬럼의 한정자 (ORA-25154, ORA-25155)
        let mut s2 = Schema::new();
        s2.insert("emp".into(), ["a", "b"].iter().map(|c| c.to_string()).collect());
        s2.insert("dept".into(), ["a", "d"].iter().map(|c| c.to_string()).collect());
        let ora = |sql: &str| validate(sql, Oracle, Some(&s2)).into_iter().map(|m| m.message).collect::<Vec<_>>();
        let using = vec!["Column 'a' is part of a USING clause and cannot have a qualifier; write 'a' alone".to_string()];
        let natural = vec!["Column 'a' is used in a NATURAL join and cannot have a qualifier; write 'a' alone".to_string()];
        assert_eq!(ora("SELECT s.a FROM emp s JOIN emp s2 USING (a)"), using);
        assert_eq!(ora("SELECT 1 FROM emp s JOIN emp s2 USING (a) WHERE s2.a = 1"), using);
        assert_eq!(ora("SELECT 1 FROM emp s JOIN emp s2 USING (a) JOIN emp s3 ON s3.a = s.a"), using);
        assert_eq!(ora("SELECT (SELECT s.a FROM dual) FROM emp s JOIN emp s2 USING (a)"), using);
        assert_eq!(ora("SELECT 1 FROM emp s JOIN emp s2 USING (a) ORDER BY s.a"), using);
        assert_eq!(ora("SELECT s.a FROM emp s NATURAL JOIN dept d"), natural);
        assert_eq!(ora("SELECT s.b, s3.a FROM emp s JOIN emp s2 USING (a), emp s3"), none);
        assert_eq!(ora("SELECT s.b, d.d FROM emp s NATURAL JOIN dept d"), none);
        // 다른 DB 는 한정자를 붙여도 된다
        assert_eq!(validate("SELECT s.a FROM emp s JOIN emp s2 USING (a)", Postgres, Some(&s2)).len(), 0);
        // SQLite 는 ON 이 뒤의 테이블·쉼표 항목도 본다
        assert_eq!(check(Sqlite, cases[0].0), none);
        assert_eq!(check(Sqlite, cases[1].0), none);
    }

    #[test]
    fn names_with_three_or_more_parts() {
        let mut s = Schema::new();
        s.insert("emp".into(), ["emp_id", "sal", "addr", "doc"].iter().map(|c| c.to_string()).collect());
        let mut names = Names::default();
        names.schemas.insert("hr".into());
        names.packages.insert("pay_pkg".into(), ["calc"].iter().map(|c| c.to_string()).collect());
        let check = |kind: DatabaseKind, sql: &str| validate_full(sql, kind, Some(&s), Some(&names), Checks::default()).into_iter().map(|m| m.message).collect::<Vec<_>>();
        let ora = |sql: &str| check(DatabaseKind::Oracle, sql);
        // 객체 속성·JSON 점 표기: 별칭 다음 컬럼만 검사하고 그 뒤 경로는 보지 않는다
        assert!(ora("SELECT e.addr.city, e.doc.items.qty FROM emp e").is_empty());
        assert_eq!(ora("SELECT e.adr.city FROM emp e"), ["Unknown column 'adr' in table 'emp'"]);
        // schema.table.col
        assert!(ora("SELECT hr.emp.sal FROM hr.emp").is_empty());
        assert_eq!(ora("SELECT hr.emp.salary FROM hr.emp"), ["Unknown column 'salary' in table 'emp'"]);
        assert_eq!(check(DatabaseKind::Mssql, "SELECT db1.dbo.emp.salary FROM db1.dbo.emp"), ["Unknown column 'salary' in table 'emp'"]);
        // schema.pkg.f, schema.seq.NEXTVAL
        assert!(ora("SELECT hr.pay_pkg.calc, hr.seq_a.NEXTVAL FROM emp e").is_empty());
        assert_eq!(ora("SELECT hr.pay_pkg.rate FROM emp e"), ["Unknown function 'rate' in package 'pay_pkg'"]);
    }

    #[test]
    fn package_and_schema_qualifiers() {
        let mut s = Schema::new();
        s.insert("emp".into(), ["emp_id", "sal"].iter().map(|c| c.to_string()).collect());
        let mut names = Names::default();
        names.schemas.insert("hr".into());
        names.packages.insert("pay_pkg".into(), ["calc", "bonus"].iter().map(|c| c.to_string()).collect());
        let check = |sql: &str| validate_full(sql, DatabaseKind::Oracle, Some(&s), Some(&names), Checks::default()).into_iter().map(|m| m.message).collect::<Vec<_>>();
        // 괄호 없는 패키지 함수, 스키마 함수, Oracle 제공 패키지
        assert!(check("SELECT pay_pkg.calc, e.sal FROM emp e").is_empty());
        assert!(check("SELECT hr.fn_x, e.sal FROM emp e WHERE e.sal > hr.min_sal").is_empty());
        assert!(check("SELECT dbms_random.value, htp.x FROM emp e").is_empty());
        // 패키지 상수·변수, 없는 서브프로그램은 SQL 에서 쓸 수 없다 (ORA-06553 PLS-221)
        assert_eq!(check("SELECT pay_pkg.c_rate FROM emp e"), ["Unknown function 'c_rate' in package 'pay_pkg'"]);
        // 별칭 오타는 그대로 잡는다 (ord, orders 는 Oracle 제공 패키지가 아니다)
        assert_eq!(check("SELECT ordr.sal FROM emp e"), ["Unknown table or alias 'ordr'"]);
        // 이름 정보가 없으면 예전처럼 별칭 오류
        assert_eq!(validate("SELECT pay_pkg.calc FROM emp e", DatabaseKind::Oracle, Some(&s)).into_iter().map(|m| m.message).collect::<Vec<_>>(), ["Unknown table or alias 'pay_pkg'"]);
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
