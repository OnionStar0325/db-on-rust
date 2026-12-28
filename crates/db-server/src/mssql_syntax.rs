//! SQL Server: sqlparser 가 모르는 DML 문법을 읽는다.
//!
//! - `OUTPUT` 절: 토큰에서 떼어 따로 읽고, 나머지 문장을 파서에 넘긴다. 안의 이름은 스키마 검사가 따로 본다.
//! - `DELETE` 머리: `DELETE t`, `DELETE FROM a FROM t a`, `DELETE TOP (n) FROM t` 를 파서가 아는 모양으로 바꾼다.
//! - `WITH ... DELETE`, `WITH ... MERGE`.
//! - `OPTION (힌트)`: 아는 힌트로만 된 문장 끝의 절을 떼어 낸다.
//! - `EXEC`: 매개변수의 `OUTPUT`, `EXEC (식)`, `@r = 프로시저`. `INSERT ... EXEC` 는 `INSERT ... SELECT 1; EXEC ...` 로 나눈다.
//! - `DECLARE @t TABLE (...)`, `DECLARE c CURSOR FOR ...`, `@x += 1`, `FETCH NEXT @n ROWS`.
//! - `ALTER TABLE ... ALTER COLUMN 열 형식`, `ALTER TABLE ... ADD 열, 열, ...`, `DROP INDEX ... ON 테이블`, 조인 힌트(`INNER HASH JOIN`).
//! - 제어문(`IF`, `WHILE`, `BEGIN ... END`, `TRY/CATCH`, `PRINT`, 트랜잭션), `GO` 줄, `;` 없이 이어 쓴 문장.
//!
//! 토큰은 자기 위치를 그대로 가지므로, 문장의 다른 구문 오류는 전과 같은 자리에 표시된다.

use sqlparser::ast::{
    AlterColumnOperation, AlterTableOperation, ColumnDef, DataType, ObjectName, ObjectType, Query, SelectItem, SetExpr, Statement, With,
};
use sqlparser::dialect::{Dialect, MsSqlDialect};
use sqlparser::keywords::Keyword;
use sqlparser::parser::{IsOptional, Parser, ParserError};
use sqlparser::tokenizer::{Token, TokenWithSpan, Tokenizer};
use std::any::TypeId;
use std::collections::HashSet;

/// `OUTPUT 항목, ... [INTO 테이블 [(컬럼, ...)]]`
pub(crate) struct Output {
    pub items: Vec<SelectItem>,
    pub into: Option<ObjectName>,
}

type Pos = (u64, u64);

fn pos(t: &TokenWithSpan) -> Pos {
    (t.span.start.line, t.span.start.column)
}

/// 따옴표 없는 단어 (대문자). 아니면 빈 문자열
fn word(t: Option<&TokenWithSpan>) -> String {
    match t.map(|t| &t.token) {
        Some(Token::Word(w)) if w.quote_style.is_none() => w.value.to_uppercase(),
        _ => String::new(),
    }
}

fn error_at(message: &str, t: &TokenWithSpan) -> ParserError {
    ParserError::ParserError(format!("{message} at Line: {}, Column: {}", t.span.start.line, t.span.start.column))
}

#[derive(Default)]
pub(crate) struct Parsed {
    pub statements: Vec<Statement>,
    /// 문장마다의 OUTPUT 절 (문장 번호, 절)
    pub outputs: Vec<(usize, Output)>,
    /// 제어문 안에 있어 실행되지 않을 수도 있는 문장 번호
    pub nested: HashSet<usize>,
}

pub(crate) fn parse(sql: &str, dialect: &dyn Dialect) -> Result<Parsed, ParserError> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location()?;
    let mut tokens: Vec<_> = tokens.into_iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    mark_go(&mut tokens);
    let (tokens, outputs, failed) = split(tokens, dialect);
    let parsed = parse_statements(dialect, tokens, outputs);
    match (parsed, failed) {
        // OUTPUT 절 안의 오류는 그 절보다 앞선 오류가 없을 때만 알린다
        (Err(e), Some((at, clause))) => Err(if location(&e).is_some_and(|p| p < at) { e } else { clause }),
        (Ok(_), Some((_, clause))) => Err(clause),
        (Err(ParserError::ParserError(m)), None) => Err(ParserError::ParserError(m.replace("found: \u{1d}", "found: GO"))),
        (parsed, None) => parsed,
    }
}

fn location(e: &ParserError) -> Option<Pos> {
    crate::validate::parse_location(&e.to_string())
}

/// sqlparser 의 SQL Server 방언에, 새 문장을 시작하는 예약어는 별칭이 아니라는 규칙을 더한 것 (`FROM users UPDATE ...`).
/// sqlparser 를 올리면 `MsSqlDialect` 가 재정의한 메서드가 아래에 모두 있는지 확인한다
#[derive(Debug)]
pub(crate) struct TSqlDialect(pub MsSqlDialect);

impl Dialect for TSqlDialect {
    /// 파서가 방언을 물으면 SQL Server 라고 답한다
    fn dialect(&self) -> TypeId {
        TypeId::of::<MsSqlDialect>()
    }
    fn is_select_item_alias(&self, explicit: bool, kw: &Keyword, parser: &mut Parser) -> bool {
        self.0.is_select_item_alias(explicit, kw, parser) && (explicit || !is_reserved_start(parser.get_current_token()))
    }
    fn is_table_factor_alias(&self, explicit: bool, kw: &Keyword, parser: &mut Parser) -> bool {
        self.0.is_table_factor_alias(explicit, kw, parser) && (explicit || !is_reserved_start(parser.get_current_token()))
    }
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        self.0.is_delimited_identifier_start(ch)
    }
    fn is_identifier_start(&self, ch: char) -> bool {
        self.0.is_identifier_start(ch)
    }
    fn is_identifier_part(&self, ch: char) -> bool {
        self.0.is_identifier_part(ch)
    }
    fn convert_type_before_value(&self) -> bool {
        self.0.convert_type_before_value()
    }
    fn supports_outer_join_operator(&self) -> bool {
        self.0.supports_outer_join_operator()
    }
    fn supports_connect_by(&self) -> bool {
        self.0.supports_connect_by()
    }
    fn supports_eq_alias_assignment(&self) -> bool {
        self.0.supports_eq_alias_assignment()
    }
    fn supports_try_convert(&self) -> bool {
        self.0.supports_try_convert()
    }
    fn supports_boolean_literals(&self) -> bool {
        self.0.supports_boolean_literals()
    }
    fn supports_named_fn_args_with_colon_operator(&self) -> bool {
        self.0.supports_named_fn_args_with_colon_operator()
    }
    fn supports_named_fn_args_with_expr_name(&self) -> bool {
        self.0.supports_named_fn_args_with_expr_name()
    }
    fn supports_named_fn_args_with_rarrow_operator(&self) -> bool {
        self.0.supports_named_fn_args_with_rarrow_operator()
    }
    fn supports_start_transaction_modifier(&self) -> bool {
        self.0.supports_start_transaction_modifier()
    }
    fn supports_end_transaction_modifier(&self) -> bool {
        self.0.supports_end_transaction_modifier()
    }
    fn supports_set_stmt_without_operator(&self) -> bool {
        self.0.supports_set_stmt_without_operator()
    }
    fn supports_timestamp_versioning(&self) -> bool {
        self.0.supports_timestamp_versioning()
    }
}

/// `GO` 줄. 파서가 받는 곳이 없는 토큰이라 앞 문장은 반드시 여기서 끝난다
const GO: Token = Token::Char('\u{1d}');

/// 혼자 한 줄을 쓰는 `GO [횟수]` 를 [`GO`] 토큰으로 바꾼다
fn mark_go(tokens: &mut Vec<TokenWithSpan>) {
    let line = |t: &TokenWithSpan| t.span.start.line;
    let mut i = 0;
    while i < tokens.len() {
        let first = i == 0 || tokens[i - 1].span.end.line < line(&tokens[i]);
        if first && word(tokens.get(i)) == "GO" {
            let count = tokens.get(i + 1).is_some_and(|n| matches!(n.token, Token::Number(..)) && line(n) == line(&tokens[i]));
            let next = i + 1 + count as usize;
            if tokens.get(next).is_none_or(|n| n.token == Token::EOF || line(n) > line(&tokens[i])) {
                tokens[i].token = GO;
                tokens.drain(i + 1..next);
            }
        }
        i += 1;
    }
}

/// 문장들을 차례로 읽는다. `Parser::parse_statements` 에 T-SQL 의 제어문과 `;` 없이 이어 쓴 문장, `GO` 를 더한 것
fn parse_statements(dialect: &dyn Dialect, tokens: Vec<TokenWithSpan>, outputs: Vec<(Pos, Output)>) -> Result<Parsed, ParserError> {
    let mut parser = Parser::new(dialect).with_tokens_with_locations(tokens);
    let mut script = Script { dialect, outputs: outputs.into_iter().peekable(), parsed: Parsed::default(), depth: 0 };
    let mut before = Before::Delimiter;
    loop {
        while parser.consume_token(&Token::SemiColon) || parser.consume_token(&GO) {
            before = Before::Delimiter;
        }
        if parser.peek_token_ref().token == Token::EOF {
            return Ok(script.parsed);
        }
        before.check(&parser)?;
        before = script.statement(&mut parser)?;
    }
}

/// 앞 문장이 어떻게 끝났는지
#[derive(Clone, Copy, PartialEq)]
enum Before {
    /// `;` 이나 `GO`, 묶음의 처음
    Delimiter,
    /// `;` 없이 다음 문장이 와도 되는 문장
    Statement,
    /// 그 가운데 `WITH` 도 바로 올 수 있는 문장 (DECLARE)
    Declare,
    /// `;` 이 꼭 있어야 하는 문장 (MERGE)
    Merge,
}

impl Before {
    /// 다음 문장이 올 수 있는 자리인지
    fn check(self, parser: &Parser) -> Result<(), ParserError> {
        let next = parser.peek_token_ref();
        // `WITH` 앞의 문장은 DECLARE 말고는 `;` 으로 끝나야 한다 (Msg 319)
        let follows = match self {
            Self::Delimiter => true,
            Self::Statement | Self::Declare if is_label(parser) => true,
            Self::Statement => starts_statement(next) && word(Some(next)) != "WITH",
            Self::Declare => starts_statement(next),
            Self::Merge => false,
        };
        if follows {
            return Ok(());
        }
        parser.expected("end of statement", parser.peek_token())
    }
}

/// 여러 문장을 차례로 읽는다. 제어문(`IF`, `WHILE`, `BEGIN ... END`, `TRY/CATCH`)은 안에 든 문장과 조건식만 남긴다
struct Script<'a> {
    dialect: &'a dyn Dialect,
    outputs: std::iter::Peekable<std::vec::IntoIter<(Pos, Output)>>,
    parsed: Parsed,
    depth: usize,
}

/// 파서처럼 너무 깊은 글은 읽지 않는다
const MAX_DEPTH: usize = 30;

impl Script<'_> {
    fn push(&mut self, parser: &Parser, statement: Statement) {
        let next = parser.peek_token();
        while let Some((_, o)) = self.outputs.next_if(|(at, _)| next.token == Token::EOF || *at < pos(&next)) {
            self.parsed.outputs.push((self.parsed.statements.len(), o));
        }
        if self.depth > 1 {
            self.parsed.nested.insert(self.parsed.statements.len());
        }
        self.parsed.statements.push(statement);
    }

    /// 조건식과 `PRINT`, `RETURN` 의 식: `SELECT ... WHERE 식` 으로 남겨 안의 서브쿼리를 검사한다
    #[inline(never)]
    fn expression(&mut self, parser: &mut Parser) -> Result<(), ParserError> {
        let expr = parser.parse_expr()?;
        let mut select = Parser::parse_sql(self.dialect, "SELECT 1")?;
        if let Some(Statement::Query(q)) = select.first_mut() {
            if let SetExpr::Select(s) = q.body.as_mut() {
                s.projection.clear();
                s.selection = Some(expr);
            }
        }
        select.into_iter().for_each(|s| self.push(parser, s));
        Ok(())
    }

    fn statement(&mut self, parser: &mut Parser) -> Result<Before, ParserError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(ParserError::RecursionLimitExceeded);
        }
        let r = self.statement_inner(parser);
        self.depth -= 1;
        r
    }

    /// 안에 다른 문장을 담는 문장. 문장마다 다시 부르므로 스택을 적게 쓰게 나머지는 [`Self::simple`] 에 둔다
    fn statement_inner(&mut self, parser: &mut Parser) -> Result<Before, ParserError> {
        let first = word(Some(parser.peek_token_ref()));
        match first.as_str() {
            "WHILE" => {
                parser.next_token();
                self.expression(parser)?;
                self.body(parser)
            }
            "IF" => loop {
                parser.next_token();
                self.expression(parser)?;
                let end = self.body(parser)?;
                // `ELSE` 앞의 문장은 `;` 으로 끝나도 된다
                let skip = (0..).find(|&k| parser.peek_nth_token_ref(k).token != Token::SemiColon).unwrap_or(0);
                if word(Some(parser.peek_nth_token_ref(skip))) != "ELSE" || (skip == 0 && end == Before::Merge) {
                    return Ok(end);
                }
                (0..=skip).for_each(|_| drop(parser.next_token()));
                // `ELSE IF ...` 는 몇 번이든 이어 쓴다
                if word(Some(parser.peek_token_ref())) != "IF" {
                    return self.body(parser);
                }
            },
            "BEGIN" => match word(Some(parser.peek_nth_token_ref(1))).as_str() {
                "TRAN" | "TRANSACTION" | "DISTRIBUTED" | "DIALOG" | "CONVERSATION" | "ATOMIC" => self.simple(parser, &first),
                "TRY" => {
                    self.block(parser, "TRY")?;
                    if word(Some(parser.peek_token_ref())) != "BEGIN" || word(Some(parser.peek_nth_token_ref(1))) != "CATCH" {
                        return parser.expected("BEGIN CATCH", parser.peek_token());
                    }
                    self.block(parser, "CATCH")?;
                    Ok(Before::Statement)
                }
                _ => self.block(parser, "").map(|()| Before::Statement),
            },
            _ => self.simple(parser, &first),
        }
    }

    /// 다른 문장을 담지 않는 문장
    #[inline(never)]
    fn simple(&mut self, parser: &mut Parser, first: &str) -> Result<Before, ParserError> {
        let second = word(Some(parser.peek_nth_token_ref(1)));
        if is_label(parser) {
            parser.next_token();
            parser.next_token();
            return Ok(Before::Delimiter);
        }
        match first {
            "ELSE" | "END" => return parser.expected("a statement", parser.peek_token()),
            "BEGIN" if matches!(second.as_str(), "TRAN" | "TRANSACTION" | "DISTRIBUTED") => transaction(parser)?,
            "COMMIT" | "ROLLBACK" | "SAVE" => transaction(parser)?,
            "BEGIN" => skip_statement(parser),
            "BREAK" | "CONTINUE" => drop(parser.next_token()),
            "PRINT" => {
                parser.next_token();
                self.expression(parser)?;
            }
            "RETURN" => {
                parser.next_token();
                if !ends_statement(parser.peek_token_ref()) && !is_label(parser) {
                    self.expression(parser)?;
                }
            }
            "RAISERROR" | "THROW" | "WAITFOR" | "GOTO" | "OPEN" | "CLOSE" | "FETCH" | "DEALLOCATE" => skip_statement(parser),
            "UPDATE" if second == "STATISTICS" => skip_statement(parser),
            // 본문이 `GO` 까지 이어지는 정의는 읽지 않는다
            "CREATE" | "ALTER" if defines_routine(parser) => {
                while !(parser.peek_token_ref().token == GO || parser.peek_token_ref().token == Token::EOF) {
                    parser.next_token();
                }
            }
            "EXEC" | "EXECUTE" => {
                let s = parse_exec(parser)?;
                self.push(parser, s);
            }
            "DECLARE" => {
                let s = parse_declare(parser)?;
                self.push(parser, s);
                return Ok(Before::Declare);
            }
            _ => {
                let own = match (first, second.as_str()) {
                    ("ALTER", "TABLE") => parse_alter_table(parser)?,
                    ("DROP", "INDEX") => parse_drop_index(parser)?,
                    _ => parse_with_dml(parser)?,
                };
                let s = match own {
                    Some(s) => s,
                    None => parser.parse_statement()?,
                };
                let merge = matches!(&s, Statement::Merge { .. })
                    || matches!(&s, Statement::Query(q) if matches!(q.body.as_ref(), SetExpr::Update(Statement::Merge { .. })));
                self.push(parser, s);
                if merge {
                    return Ok(Before::Merge);
                }
            }
        }
        Ok(Before::Statement)
    }

    /// `IF`, `ELSE`, `WHILE` 뒤의 한 문장
    fn body(&mut self, parser: &mut Parser) -> Result<Before, ParserError> {
        if matches!(parser.peek_token_ref().token, Token::SemiColon | Token::EOF) || parser.peek_token_ref().token == GO {
            return parser.expected("a statement", parser.peek_token());
        }
        self.statement(parser)
    }

    /// `BEGIN [TRY | CATCH] 문장들 END [TRY | CATCH]`
    fn block(&mut self, parser: &mut Parser, kind: &str) -> Result<(), ParserError> {
        (0..1 + !kind.is_empty() as usize).for_each(|_| drop(parser.next_token()));
        let (mut before, mut empty) = (Before::Delimiter, true);
        loop {
            while parser.consume_token(&Token::SemiColon) {
                before = Before::Delimiter;
            }
            if parser.peek_token_ref().token == Token::EOF || parser.peek_token_ref().token == GO {
                return parser.expected("END", parser.peek_token());
            }
            if word(Some(parser.peek_token_ref())) == "END" && before != Before::Merge && !(empty && kind != "CATCH") {
                break;
            }
            before.check(parser)?;
            before = self.statement(parser)?;
            empty = false;
        }
        parser.next_token();
        if !kind.is_empty() && word(Some(parser.peek_token_ref())) != kind {
            return parser.expected(kind, parser.peek_token());
        }
        if !kind.is_empty() {
            parser.next_token();
        }
        Ok(())
    }
}

/// `BEGIN | COMMIT | ROLLBACK | SAVE TRAN [이름] [WITH ...]`, `COMMIT WORK`
fn transaction(parser: &mut Parser) -> Result<(), ParserError> {
    let first = word(Some(&parser.next_token()));
    if first == "BEGIN" && word(Some(parser.peek_token_ref())) == "DISTRIBUTED" {
        parser.next_token();
    }
    let next = word(Some(parser.peek_token_ref()));
    if next == "WORK" && matches!(first.as_str(), "COMMIT" | "ROLLBACK") {
        parser.next_token();
        return Ok(());
    }
    if !matches!(next.as_str(), "TRAN" | "TRANSACTION") {
        return if matches!(first.as_str(), "COMMIT" | "ROLLBACK") { Ok(()) } else { parser.expected("TRANSACTION", parser.peek_token()) };
    }
    parser.next_token();
    let named = |t: &TokenWithSpan| matches!(t.token, Token::Word(_)) && !is_reserved_start(t);
    if named(parser.peek_token_ref()) {
        parser.next_token();
    } else if first == "SAVE" {
        return parser.expected("a savepoint name", parser.peek_token());
    }
    // `WITH MARK ['설명']`, `WITH (DELAYED_DURABILITY = ON)`
    let with = word(Some(parser.peek_nth_token_ref(1)));
    if word(Some(parser.peek_token_ref())) == "WITH" && (with == "MARK" || parser.peek_nth_token_ref(1).token == Token::LParen) {
        parser.next_token();
        if with == "MARK" {
            parser.next_token();
            if matches!(parser.peek_token_ref().token, Token::SingleQuotedString(_) | Token::NationalStringLiteral(_)) {
                parser.next_token();
            }
        } else {
            skip_parens(parser)?;
        }
    }
    Ok(())
}

/// 검사하지 않는 문장: 다음 문장이 시작하거나 `;` 이 나올 때까지 지난다
fn skip_statement(parser: &mut Parser) {
    parser.next_token();
    let mut depth = 0i32;
    loop {
        let t = parser.peek_token_ref();
        match t.token {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            _ => {}
        }
        // `RAISERROR (...) WITH NOWAIT`
        if t.token == Token::EOF || depth <= 0 && ends_statement(t) && word(Some(t)) != "WITH" {
            return;
        }
        parser.next_token();
    }
}

/// `CREATE [OR ALTER] | ALTER` 다음이 본문을 가진 정의인지
fn defines_routine(parser: &Parser) -> bool {
    let k = if word(Some(parser.peek_nth_token_ref(1))) == "OR" { 3 } else { 1 };
    matches!(word(Some(parser.peek_nth_token_ref(k))).as_str(), "PROC" | "PROCEDURE" | "FUNCTION" | "TRIGGER")
}

/// 식이나 이름으로 읽힐 수 없는, 문장의 첫 단어들 (SQL Server 의 예약어). `ELSE` 와 `END` 는 문장을 끝낸다
const RESERVED_STARTS: &[&str] = &[
    "ALTER", "BEGIN", "BREAK", "BULK", "CLOSE", "COMMIT", "CONTINUE", "CREATE", "DBCC", "DEALLOCATE", "DECLARE", "DELETE", "DENY", "DROP", "ELSE",
    "END", "EXEC", "EXECUTE", "FETCH", "GOTO", "GRANT", "IF", "INSERT", "KILL", "MERGE", "OPEN", "PRINT", "RAISERROR", "RETURN", "REVOKE",
    "ROLLBACK", "SAVE", "SELECT", "SET", "TRUNCATE", "UPDATE", "USE", "WAITFOR", "WHILE", "WITH",
];

/// 오타로 보지 않을 제어문 단어 (소문자)
pub(crate) fn control_words() -> HashSet<String> {
    RESERVED_STARTS.iter().chain(&["TRY", "CATCH", "TRAN", "THROW", "GO"]).map(|w| w.to_lowercase()).collect()
}

fn is_reserved_start(t: &TokenWithSpan) -> bool {
    RESERVED_STARTS.contains(&word(Some(t)).as_str())
}

/// 다음 문장의 첫 단어인지. `THROW` 는 예약어가 아니라 별칭일 수도 있다
fn starts_statement(t: &TokenWithSpan) -> bool {
    is_reserved_start(t) || word(Some(t)) == "THROW"
}

/// `GOTO` 가 가는 자리 `이름:` 인지
fn is_label(parser: &Parser) -> bool {
    let name = parser.peek_token_ref();
    !word(Some(name)).is_empty() && !is_variable(name) && parser.peek_nth_token_ref(1).token == Token::Colon
}

/// 앞 문장이 여기서 끝나는지
fn ends_statement(t: &TokenWithSpan) -> bool {
    matches!(t.token, Token::SemiColon | Token::EOF) || t.token == GO || is_reserved_start(t)
}

/// 문장 안에서도 쓰는 문장 시작 단어: 앞뒤 단어를 보고 i 가 정말 새 문장인지 본다 (토큰을 손볼 때만 쓴다)
fn begins_statement(tokens: &[TokenWithSpan], i: usize, kind: &str) -> bool {
    let (w, before, after) = (word(tokens.get(i)), if i > 0 { word(tokens.get(i - 1)) } else { String::new() }, tokens.get(i + 1).map(|t| &t.token));
    let within = match w.as_str() {
        "SELECT" => matches!(before.as_str(), "ALL" | "UNION" | "EXCEPT" | "INTERSECT") || kind == "INSERT",
        // 트리거와 외래 키, 커서의 `ON DELETE`, `FOR UPDATE`, `IF UPDATE(열)`, 조인 힌트
        "INSERT" | "UPDATE" | "DELETE" => matches!(before.as_str(), "ON" | "FOR" | "AFTER" | "OF" | "GRANT" | "REVOKE" | "DENY") || after == Some(&Token::LParen) && w == "UPDATE",
        "MERGE" => matches!(after, Some(Token::Word(n)) if n.keyword == Keyword::JOIN),
        "SET" => kind == "UPDATE" || kind == "MERGE",
        "EXEC" | "EXECUTE" => kind == "INSERT",
        "FETCH" => matches!(before.as_str(), "ROW" | "ROWS"),
        "WITH" => true,
        _ => false,
    };
    let named = i > 0 && matches!(tokens[i - 1].token, Token::Period | Token::Comma) || before == "AS";
    kind != "MERGE" && !within && !named && is_reserved_start(&tokens[i])
}

fn is_variable(t: &TokenWithSpan) -> bool {
    word(Some(t)).starts_with('@')
}

/// `EXEC [@r =] 이름 [[@p =] 값 [OUTPUT], ...] [WITH ...]`, `EXEC (식, ...) [AS USER = '...'] [AT 서버]`
fn parse_exec(parser: &mut Parser) -> Result<Statement, ParserError> {
    parser.next_token();
    if is_variable(parser.peek_token_ref()) && parser.peek_nth_token_ref(1).token == Token::Eq {
        parser.next_token();
        parser.next_token();
    }
    let argument = |p: &mut Parser| {
        let value = p.parse_expr()?;
        if matches!(word(Some(p.peek_token_ref())).as_str(), "OUTPUT" | "OUT") {
            p.next_token();
        }
        Ok(value)
    };
    let mut name = None;
    if parser.consume_token(&Token::LParen) {
        parser.parse_comma_separated(argument)?;
        parser.expect_token(&Token::RParen)?;
        if parser.parse_keyword(Keyword::AS) {
            parser.expect_one_of_keywords(&[Keyword::USER, Keyword::LOGIN])?;
            parser.expect_token(&Token::Eq)?;
            parser.parse_literal_string()?;
        }
        if parser.parse_keyword(Keyword::AT) {
            parser.parse_identifier()?;
        }
    } else {
        name = Some(parser.parse_object_name(false)?);
        let next = parser.peek_token_ref();
        if !ends_statement(next) && !starts_statement(next) {
            parser.parse_comma_separated(argument)?;
        }
        if word(Some(parser.peek_token_ref())) == "WITH" {
            match word(Some(parser.peek_nth_token_ref(1))).as_str() {
                "RECOMPILE" => drop((parser.next_token(), parser.next_token())),
                "RESULT" if word(Some(parser.peek_nth_token_ref(2))) == "SETS" => {
                    (0..3).for_each(|_| drop(parser.next_token()));
                    if parser.peek_token_ref().token == Token::LParen {
                        skip_parens(parser)?;
                    } else {
                        parser.parse_identifier()?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(Statement::Execute { name, parameters: vec![], has_parentheses: false, immediate: false, into: vec![], using: vec![] })
}

/// `ALTER TABLE t ALTER COLUMN 열 형식 ...` 과 `ALTER TABLE t ADD 항목, ...`. 다른 모양이면 읽지 않고 None (파서가 읽는다)
fn parse_alter_table(parser: &mut Parser) -> Result<Option<Statement>, ParserError> {
    // 이름의 다음 자리
    let mut k = 3;
    while parser.peek_nth_token_ref(k).token == Token::Period {
        k += 2;
    }
    let next = word(Some(parser.peek_nth_token_ref(k + 1)));
    let add = match word(Some(parser.peek_nth_token_ref(k))).as_str() {
        "ALTER" if next == "COLUMN" => false,
        "ADD" if !matches!(next.as_str(), "COLUMN" | "IF" | "PARTITION" | "PROJECTION") => true,
        _ => return Ok(None),
    };
    (0..2).for_each(|_| drop(parser.next_token()));
    let name = parser.parse_object_name(false)?;
    parser.next_token();
    let operations = if add {
        parser.parse_comma_separated(parse_added)?.into_iter().flatten().collect()
    } else {
        parser.next_token();
        parse_alter_column(parser)?.into_iter().collect()
    };
    Ok(Some(Statement::AlterTable { name, if_exists: false, only: false, operations, location: None, on_cluster: None }))
}

/// `ALTER COLUMN` 뒤: `열 형식 [COLLATE 이름] [NULL | NOT NULL] [SPARSE] [WITH (...)]`, `열 ADD | DROP 속성`
fn parse_alter_column(parser: &mut Parser) -> Result<Option<AlterTableOperation>, ParserError> {
    let column_name = parser.parse_identifier()?;
    if matches!(word(Some(parser.peek_token_ref())).as_str(), "ADD" | "DROP") {
        parser.next_token();
        match word(Some(parser.peek_token_ref())).as_str() {
            "ROWGUIDCOL" | "PERSISTED" | "SPARSE" | "HIDDEN" => drop(parser.next_token()),
            "MASKED" => skip_masked(parser)?,
            "NOT" => {
                parser.next_token();
                parser.expect_keywords(&[Keyword::FOR, Keyword::REPLICATION])?;
            }
            _ => return parser.expected("a column property", parser.peek_token()),
        }
        return Ok(None);
    }
    let data_type = parser.parse_data_type()?;
    loop {
        match word(Some(parser.peek_token_ref())).as_str() {
            "COLLATE" => {
                parser.next_token();
                parser.parse_object_name(false)?;
            }
            "NOT" => {
                parser.next_token();
                parser.expect_keyword(Keyword::NULL)?;
            }
            "NULL" | "SPARSE" => drop(parser.next_token()),
            "MASKED" => skip_masked(parser)?,
            "WITH" if parser.peek_nth_token_ref(1).token == Token::LParen => {
                parser.next_token();
                skip_parens(parser)?;
            }
            _ => break,
        }
    }
    Ok(Some(AlterTableOperation::AlterColumn { column_name, op: AlterColumnOperation::SetDataType { data_type, using: None } }))
}

/// `MASKED [WITH (FUNCTION = '...')]`
fn skip_masked(parser: &mut Parser) -> Result<(), ParserError> {
    parser.next_token();
    if word(Some(parser.peek_token_ref())) == "WITH" && parser.peek_nth_token_ref(1).token == Token::LParen {
        parser.next_token();
        skip_parens(parser)?;
    }
    Ok(())
}

/// `ALTER TABLE ... ADD` 의 항목 하나: 열, 계산된 열, 제약 조건, `[CONSTRAINT 이름] DEFAULT 값 FOR 열`
fn parse_added(parser: &mut Parser) -> Result<Option<AlterTableOperation>, ParserError> {
    let first = word(Some(parser.peek_token_ref()));
    let default = if first == "CONSTRAINT" { 2 } else { 0 };
    if word(Some(parser.peek_nth_token_ref(default))) == "DEFAULT" {
        (0..=default).for_each(|_| drop(parser.next_token()));
        parser.parse_expr()?;
        parser.expect_keyword(Keyword::FOR)?;
        parser.parse_identifier()?;
        skip_with_values(parser);
        return Ok(None);
    }
    if matches!(word(Some(parser.peek_nth_token_ref(default))).as_str(), "PRIMARY" | "UNIQUE") {
        (0..default).for_each(|_| drop(parser.next_token()));
        skip_key(parser)?;
        return Ok(None);
    }
    if matches!(first.as_str(), "CONSTRAINT" | "FOREIGN" | "CHECK") {
        return match parser.parse_optional_table_constraint()? {
            Some(c) => Ok(Some(AlterTableOperation::AddConstraint(c))),
            None => parser.expected("a constraint", parser.peek_token()),
        };
    }
    let column_def = if word(Some(parser.peek_nth_token_ref(1))) == "AS" {
        let name = parser.parse_identifier()?;
        parser.next_token();
        parser.parse_expr()?;
        if word(Some(parser.peek_token_ref())) == "PERSISTED" {
            parser.next_token();
            if parser.parse_keyword(Keyword::NOT) {
                parser.expect_keyword(Keyword::NULL)?;
            }
        }
        ColumnDef { name, data_type: DataType::Unspecified, options: vec![] }
    } else {
        parser.parse_column_def()?
    };
    skip_with_values(parser);
    Ok(Some(AlterTableOperation::AddColumn { column_keyword: false, if_not_exists: false, column_def, column_position: None }))
}

/// `PRIMARY KEY | UNIQUE (열 [ASC | DESC], ...) [WITH (...)] [ON 파일 그룹 [(열)]]`. CLUSTERED 는 이미 지웠다
fn skip_key(parser: &mut Parser) -> Result<(), ParserError> {
    if !parser.parse_keyword(Keyword::UNIQUE) {
        parser.expect_keywords(&[Keyword::PRIMARY, Keyword::KEY])?;
    }
    parser.expect_token(&Token::LParen)?;
    parser.parse_comma_separated(|p| {
        p.parse_identifier()?;
        let _ = p.parse_one_of_keywords(&[Keyword::ASC, Keyword::DESC]);
        Ok(())
    })?;
    parser.expect_token(&Token::RParen)?;
    if word(Some(parser.peek_token_ref())) == "WITH" && parser.peek_nth_token_ref(1).token == Token::LParen {
        parser.next_token();
        skip_parens(parser)?;
    }
    if parser.parse_keyword(Keyword::ON) {
        parser.parse_identifier()?;
        if parser.peek_token_ref().token == Token::LParen {
            skip_parens(parser)?;
        }
    }
    Ok(())
}

/// 기본값을 이미 있는 행에도 넣는 `WITH VALUES`
fn skip_with_values(parser: &mut Parser) {
    if word(Some(parser.peek_token_ref())) == "WITH" && word(Some(parser.peek_nth_token_ref(1))) == "VALUES" {
        (0..2).for_each(|_| drop(parser.next_token()));
    }
}

/// `DROP INDEX [IF EXISTS] 인덱스 ON 테이블 [WITH (...)], ...`. `ON` 이 없는 예전 모양이면 읽지 않고 None
fn parse_drop_index(parser: &mut Parser) -> Result<Option<Statement>, ParserError> {
    let if_exists = word(Some(parser.peek_nth_token_ref(2))) == "IF" && word(Some(parser.peek_nth_token_ref(3))) == "EXISTS";
    let at = if if_exists { 4 } else { 2 };
    if word(Some(parser.peek_nth_token_ref(at + 1))) != "ON" {
        return Ok(None);
    }
    (0..at).for_each(|_| drop(parser.next_token()));
    let names = parser.parse_comma_separated(|p| {
        let index = p.parse_object_name(false)?;
        // 목록의 다른 항목은 예전 모양 `테이블.인덱스` 일 수 있다
        if index.0.len() == 1 || word(Some(p.peek_token_ref())) == "ON" {
            p.expect_keyword(Keyword::ON)?;
            p.parse_object_name(false)?;
            if word(Some(p.peek_token_ref())) == "WITH" && p.peek_nth_token_ref(1).token == Token::LParen {
                p.next_token();
                skip_parens(p)?;
            }
        }
        Ok(index)
    })?;
    Ok(Some(Statement::Drop { object_type: ObjectType::Index, if_exists, names, cascade: false, restrict: false, purge: false, temporary: false }))
}

/// i 가 조인 힌트(`INNER HASH JOIN` 의 HASH)인지. 힌트는 조인 종류를 적었을 때만 쓴다
fn is_join_hint(tokens: &[TokenWithSpan], i: usize) -> bool {
    let kind = i.checked_sub(1).map(|k| word(tokens.get(k))).unwrap_or_default();
    let hint = match word(tokens.get(i)).as_str() {
        "HASH" | "LOOP" | "MERGE" => matches!(kind.as_str(), "INNER" | "LEFT" | "RIGHT" | "FULL" | "OUTER"),
        "REMOTE" => kind == "INNER",
        _ => false,
    };
    hint && word(tokens.get(i + 1)) == "JOIN"
}

/// 괄호 묶음을 읽지 않고 지난다
fn skip_parens(parser: &mut Parser) -> Result<(), ParserError> {
    let mut depth = 0;
    loop {
        match parser.peek_token_ref().token {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            Token::EOF => return parser.expected(")", parser.peek_token()),
            _ => {}
        }
        parser.next_token();
        if depth == 0 {
            return Ok(());
        }
    }
}

/// `DECLARE c [SCROLL ...] CURSOR [LOCAL ...] FOR 조회 [FOR UPDATE [OF 컬럼, ...]]`: 조회문으로 검사한다
fn parse_cursor(parser: &mut Parser) -> Result<Option<Statement>, ParserError> {
    let is_cursor = !is_variable(parser.peek_nth_token_ref(1)) && (2..5).any(|k| word(Some(parser.peek_nth_token_ref(k))) == "CURSOR");
    let Some(query) = (2..14).find(|&k| word(Some(parser.peek_nth_token_ref(k))) == "FOR").filter(|_| is_cursor) else { return Ok(None) };
    (0..=query).for_each(|_| drop(parser.next_token()));
    let query = parser.parse_query()?;
    while !ends_statement(parser.peek_token_ref()) || matches!(word(Some(parser.peek_token_ref())).as_str(), "UPDATE") && word(Some(parser.get_current_token())) == "FOR" {
        parser.next_token();
    }
    Ok(Some(Statement::Query(query)))
}

/// `DECLARE @t [AS] TABLE (컬럼, ...)` 의 괄호 안은 CREATE TABLE 과 같다 (파서는 제약 조건을 모른다). 다른 DECLARE 는 파서가 읽는다
fn parse_declare(parser: &mut Parser) -> Result<Statement, ParserError> {
    if let Some(cursor) = parse_cursor(parser)? {
        return Ok(cursor);
    }
    let table = 2 + (word(Some(parser.peek_nth_token_ref(2))) == "AS") as usize;
    if !is_variable(parser.peek_nth_token_ref(1)) || word(Some(parser.peek_nth_token_ref(table))) != "TABLE" {
        return parser.parse_statement();
    }
    (0..=table).for_each(|_| drop(parser.next_token()));
    if parser.peek_token_ref().token != Token::LParen {
        return parser.expected("(", parser.peek_token());
    }
    parser.parse_columns()?;
    Ok(Statement::Declare { stmts: vec![] })
}

/// `OPTION (힌트, ...)` 에 쓰는 힌트의 첫 단어들
const QUERY_HINTS: &[&str] = &[
    "HASH", "ORDER", "CONCAT", "MERGE", "LOOP", "DISABLE_OPTIMIZED_PLAN_FORCING", "EXPAND", "FAST", "FORCE", "DISABLE", "KEEP", "KEEPFIXED",
    "IGNORE_NONCLUSTERED_COLUMNSTORE_INDEX", "MAX_GRANT_PERCENT", "MIN_GRANT_PERCENT", "MAXDOP", "MAXRECURSION", "NO_PERFORMANCE_SPOOL", "OPTIMIZE",
    "PARAMETERIZATION", "QUERYTRACEON", "RECOMPILE", "ROBUST", "USE", "TABLE", "LABEL",
];

/// i 의 `OPTION` 이 문장 끝의 힌트 절이면 절 다음 자리를, 모르는 힌트가 있으면 그 오류를 돌려준다. 다른 모양이면 None
fn option_clause(tokens: &[TokenWithSpan], i: usize) -> Option<Result<usize, ParserError>> {
    if tokens.get(i + 1)?.token != Token::LParen {
        return None;
    }
    let end = after_parens(tokens, i + 1);
    let next = tokens.get(end);
    if tokens[end - 1].token != Token::RParen || next.is_some_and(|t| !ends_statement(t)) {
        return None;
    }
    let mut k = i + 2;
    loop {
        if !QUERY_HINTS.contains(&word(tokens.get(k)).as_str()) {
            return Some(Err(error_at(&format!("Expected: a query hint, found: {}", tokens[k].token), &tokens[k])));
        }
        while k < end - 1 && tokens[k].token != Token::Comma {
            k = if tokens[k].token == Token::LParen { after_parens(tokens, k) } else { k + 1 };
        }
        if k >= end - 1 {
            return Some(Ok(end));
        }
        k += 1;
    }
}

/// i 의 연산자가 대입 `+=` 의 앞 글자인지. 대입할 수 있는 자리(`SET a`, `SELECT @x`)에서만 본다
fn is_compound_assignment(tokens: &[TokenWithSpan], i: usize, in_set: bool) -> bool {
    use Token::{Ampersand, Caret, Div, Minus, Mod, Mul, Pipe, Plus};
    if i < 2 || !matches!(tokens[i].token, Plus | Minus | Mul | Div | Mod | Ampersand | Pipe | Caret) {
        return false;
    }
    let joined = tokens.get(i + 1).is_some_and(|t| t.token == Token::Eq && t.span.start == tokens[i].span.end);
    let after_select = || {
        let before = &tokens[i - 2];
        matches!(word(Some(before)).as_str(), "SELECT" | "SET") || matches!(before.token, Token::Comma | Token::RParen)
    };
    joined && matches!(tokens[i - 1].token, Token::Word(_)) && (in_set || is_variable(&tokens[i - 1]) && after_select())
}

/// `WITH ... DELETE / MERGE`. 다른 문장이면 읽지 않고 None
fn parse_with_dml(parser: &mut Parser) -> Result<Option<Statement>, ParserError> {
    let with = parser.maybe_parse(|p| {
        p.expect_keyword(Keyword::WITH)?;
        let with_token = p.get_current_token().clone().into();
        let cte_tables = p.parse_comma_separated(Parser::parse_cte)?;
        match &p.peek_token_ref().token {
            Token::Word(w) if matches!(w.keyword, Keyword::DELETE | Keyword::MERGE) => Ok(With { with_token, recursive: false, cte_tables }),
            _ => p.expected("DELETE or MERGE", p.peek_token()),
        }
    })?;
    let Some(with) = with else { return Ok(None) };
    let query = Query {
        with: Some(with),
        body: Box::new(SetExpr::Update(parser.parse_statement()?)),
        order_by: None,
        limit: None,
        limit_by: vec![],
        offset: None,
        fetch: None,
        locks: vec![],
        for_clause: None,
        settings: None,
        format_clause: None,
    };
    Ok(Some(Statement::Query(Box::new(query))))
}

/// OUTPUT 의 항목 목록이 끝나는 단어
const AFTER_ITEMS: &[&str] = &["INTO", "FROM", "WHERE", "VALUES", "SELECT", "DEFAULT", "EXEC", "EXECUTE", "OPTION", "WITH", "OUTPUT", "SET", "WHEN"];

/// 식이나 이름의 끝이 아닌 단어: 바로 뒤의 `output` 은 이름이다 (`SET x = CASE WHEN a THEN output END`)
const NOT_AN_END: &[&str] = &[
    "SET", "AND", "OR", "NOT", "CASE", "WHEN", "THEN", "ELSE", "BETWEEN", "LIKE", "ESCAPE", "IN", "IS", "FROM", "INTO", "INSERT", "UPDATE",
    "MERGE", "TOP", "AS", "COLLATE", "USING", "ON", "BY", "SELECT", "DISTINCT", "ALL", "ANY", "SOME", "EXISTS",
];

/// 토큰에서 OUTPUT 절을 떼고 DELETE 의 머리를 고친다. 읽지 못한 OUTPUT 절은 그대로 두고 그 오류를 돌려준다
#[allow(clippy::type_complexity)]
fn split(tokens: Vec<TokenWithSpan>, dialect: &dyn Dialect) -> (Vec<TokenWithSpan>, Vec<(Pos, Output)>, Option<(Pos, ParserError)>) {
    let mut out: Vec<TokenWithSpan> = Vec::with_capacity(tokens.len());
    let mut outputs = Vec::new();
    let mut failed = None;
    let mut depth = 0i32;
    // 지금 문장: 첫 단어를 기다리는 중이면 None. DML 이 아니면 빈 문자열
    let mut dml: Option<String> = None;
    // 지금 자리에 OUTPUT 이 올 수 있는지
    let mut open = false;
    let mut cases = 0;
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        match t.token {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            Token::SemiColon | GO => (depth, dml, open, cases) = (0, None, false, 0),
            _ => {}
        }
        // `PRIMARY KEY CLUSTERED`: 파서가 모르는 인덱스 종류
        if matches!(word(Some(t)).as_str(), "CLUSTERED" | "NONCLUSTERED") && i > 0 && matches!(word(tokens.get(i - 1)).as_str(), "KEY" | "UNIQUE") {
            i += 1;
            continue;
        }
        if is_join_hint(&tokens, i) {
            i += 1;
            continue;
        }
        let w = if depth == 0 { word(Some(t)) } else { String::new() };
        if w.is_empty() {
            // 대입하는 식은 그대로 검사하도록 `a += 1` 을 `a = 1` 로 바꾼다
            if depth != 0 || !is_compound_assignment(&tokens, i, open && dml.as_deref() == Some("UPDATE")) {
                out.push(t.clone());
            }
            i += 1;
            continue;
        }
        // `DECLARE @x INT UPDATE ...`: `;` 없이 새 문장이 시작한다
        match w.as_str() {
            "CASE" => cases += 1,
            "END" if cases > 0 => cases -= 1,
            "ELSE" if cases > 0 => {}
            _ => {
                let kind = dml.as_deref().unwrap_or("");
                if kind == "BATCH" && matches!(w.as_str(), "SELECT" | "WITH") || kind != "WITH" && begins_statement(&tokens, i, kind) {
                    (dml, open) = (None, false);
                }
            }
        }
        // 파서는 조회 뒤의 `FETCH` 를 그 조회의 절로 읽는다
        if w == "FETCH" && dml.is_none() && i > 0 && tokens[i - 1].token != Token::SemiColon {
            out.push(TokenWithSpan { token: Token::SemiColon, span: t.span });
        }
        // 뒤에 바로 새 문장이 오는 단어
        if cases == 0 && matches!(w.as_str(), "BEGIN" | "TRY" | "CATCH" | "ELSE" | "END") {
            out.push(t.clone());
            i += 1;
            continue;
        }
        let waiting = dml.as_deref().is_none_or(|d| d == "WITH" || d == "BATCH");
        if waiting && matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE") {
            open = matches!(w.as_str(), "INSERT" | "DELETE");
            out.push(t.clone());
            i += 1;
            if w != "UPDATE" {
                i = skip_top(&tokens, i);
            }
            if w == "DELETE" {
                i = delete_head(&tokens, i, &mut out);
            }
            dml = Some(w);
            continue;
        }
        let kind = dml
            .get_or_insert_with(|| match w.as_str() {
                "WITH" => w.clone(),
                "DECLARE" | "SET" | "EXEC" | "EXECUTE" | "IF" | "WHILE" => "BATCH".into(),
                _ => String::new(),
            })
            .clone();
        if w == "OPTION" && kind != "BATCH" {
            match option_clause(&tokens, i) {
                Some(Ok(next)) => {
                    i = next;
                    continue;
                }
                // 조회의 모르는 힌트는 전처럼 파서에 맡긴다
                Some(Err(e)) if !kind.is_empty() && kind != "WITH" => {
                    failed.get_or_insert((pos(t), e));
                }
                _ => {}
            }
        }
        // `INSERT INTO t [(컬럼)] EXEC ...`. OUTPUT 절과는 함께 쓸 수 없다 (Msg 483)
        if kind == "INSERT" && open && matches!(w.as_str(), "EXEC" | "EXECUTE") && !matches!(word(tokens.get(i - 1)).as_str(), "INSERT" | "INTO") {
            let here = |token| TokenWithSpan { token, span: t.span };
            out.extend([here(Token::make_keyword("SELECT")), here(Token::Number("1".into(), false)), here(Token::SemiColon)]);
            (dml, open) = (Some("BATCH".into()), false);
        }
        if w == "OUTPUT" && open && is_clause(&tokens, i, &kind) {
            match parse_output(&tokens, i, dialect) {
                Ok((o, next)) => {
                    outputs.push((pos(t), o));
                    // INSERT 의 OUTPUT 뒤에는 EXEC 가 올 수 없다
                    open &= kind != "INSERT";
                    i = next;
                    continue;
                }
                Err(e) => {
                    failed.get_or_insert((pos(t), e));
                }
            }
        }
        match (kind.as_str(), w.as_str()) {
            ("WITH", "SELECT") => dml = Some(String::new()),
            ("UPDATE", "SET") | ("MERGE", "THEN") => open = true,
            ("INSERT", "VALUES" | "SELECT" | "EXEC" | "EXECUTE" | "DEFAULT") => open = false,
            ("UPDATE", "FROM" | "WHERE") | ("DELETE", "WHERE") => open = false,
            // DELETE 의 머리는 `delete_head` 가 지났다: 여기 오는 FROM 은 조인을 쓰는 둘째 FROM 이다
            ("DELETE", "FROM") => open = false,
            _ => {}
        }
        out.push(t.clone());
        i += 1;
        // `FETCH NEXT @n ROWS`: 파서는 숫자만 받는다
        if matches!(w.as_str(), "NEXT" | "FIRST") && i > 1 && word(tokens.get(i - 2)) == "FETCH" {
            let end = match tokens.get(i) {
                Some(n) if is_variable(n) => i + 1,
                Some(n) if n.token == Token::LParen => after_parens(&tokens, i),
                _ => i,
            };
            if end > i && matches!(word(tokens.get(end)).as_str(), "ROW" | "ROWS") {
                out.push(TokenWithSpan { token: Token::Number("1".into(), false), span: tokens[i].span });
                i = end;
            }
        }
    }
    (out, outputs, failed)
}

/// `TOP (n) [PERCENT]` 을 지난 자리. n 이 숫자나 변수가 아니면 그대로 (식은 파서가 봐야 한다)
fn skip_top(tokens: &[TokenWithSpan], i: usize) -> usize {
    let simple = match tokens.get(i + 2).map(|t| &t.token) {
        Some(Token::Number(..)) => true,
        Some(Token::Word(w)) => w.value.starts_with('@'),
        _ => false,
    };
    let is = |k: usize, t: Token| tokens.get(k).is_some_and(|x| x.token == t);
    if word(tokens.get(i)) != "TOP" || !is(i + 1, Token::LParen) || !simple || !is(i + 3, Token::RParen) {
        return i;
    }
    if word(tokens.get(i + 4)) == "PERCENT" { i + 5 } else { i + 4 }
}

/// 괄호 묶음의 다음 자리 (i 는 여는 괄호)
fn after_parens(tokens: &[TokenWithSpan], i: usize) -> usize {
    let mut depth = 0;
    for (k, t) in tokens.iter().enumerate().skip(i) {
        match t.token {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return k + 1;
        }
    }
    tokens.len()
}

/// DELETE 뒤의 `[FROM] 이름 [WITH (힌트)]` 를 파서가 아는 모양으로 넣고 다음 자리를 돌려준다.
/// - 뒤에 (OUTPUT 절 다음이라도) FROM 이 또 있으면 이름은 그 FROM 의 별칭이나 테이블이다: `DELETE 이름 FROM ...`
/// - 없으면 `DELETE FROM 이름 ...`
fn delete_head(tokens: &[TokenWithSpan], start: usize, out: &mut Vec<TokenWithSpan>) -> usize {
    let from = word(tokens.get(start)) == "FROM";
    let name = start + from as usize;
    let mut end = name;
    if !matches!(tokens.get(end).map(|t| &t.token), Some(Token::Word(_))) {
        return start;
    }
    end += 1;
    while matches!(tokens.get(end).map(|t| &t.token), Some(Token::Period)) && matches!(tokens.get(end + 1).map(|t| &t.token), Some(Token::Word(_))) {
        end += 2;
    }
    let hinted = word(tokens.get(end)) == "WITH" && tokens.get(end + 1).is_some_and(|t| t.token == Token::LParen);
    let rest = if hinted { after_parens(tokens, end + 1) } else { end };
    // 같은 깊이에서 WHERE 나 문장 끝보다 먼저 오는 FROM
    let mut second = None;
    if matches!(word(tokens.get(rest)).as_str(), "FROM" | "OUTPUT") {
        let mut k = rest;
        while let Some(t) = tokens.get(k) {
            match word(Some(t)).as_str() {
                "FROM" => {
                    second = Some(k);
                    break;
                }
                "WHERE" | "OPTION" => break,
                _ if ends_statement(t) => break,
                _ => k = if t.token == Token::LParen { after_parens(tokens, k) } else { k + 1 },
            }
        }
    }
    if second.is_some() {
        out.extend_from_slice(&tokens[name..end]);
        return rest;
    }
    let ends = matches!(word(tokens.get(rest)).as_str(), "WHERE" | "OUTPUT" | "OPTION")
        || tokens.get(rest).is_none_or(ends_statement);
    if from {
        out.extend_from_slice(&tokens[start..end]);
        return end;
    }
    if !ends {
        return start;
    }
    out.push(TokenWithSpan { token: Token::make_keyword("FROM"), span: tokens[name].span });
    name
}

/// i 의 `OUTPUT` 이 절의 시작인지 (이름이 output 인 테이블, 별칭, 컬럼이 아닌지)
fn is_clause(tokens: &[TokenWithSpan], i: usize, kind: &str) -> bool {
    let before = match i.checked_sub(1).map(|k| &tokens[k]) {
        Some(p) => match &p.token {
            Token::Word(w) if w.quote_style.is_none() => {
                let w = w.value.to_uppercase();
                // `WHEN MATCHED THEN DELETE OUTPUT ...`
                !NOT_AN_END.contains(&w.as_str()) && (w != "DELETE" || kind == "MERGE")
            }
            Token::Word(_) | Token::RParen | Token::Number(..) | Token::SingleQuotedString(_) | Token::NationalStringLiteral(_)
            | Token::HexStringLiteral(_) | Token::Placeholder(_) => true,
            _ => false,
        },
        None => false,
    };
    let after = match tokens.get(i + 1).map(|t| &t.token) {
        Some(Token::Word(w)) => w.quote_style.is_some() || !AFTER_ITEMS.contains(&w.value.to_uppercase().as_str()),
        Some(Token::Number(..) | Token::SingleQuotedString(_) | Token::NationalStringLiteral(_) | Token::HexStringLiteral(_)) => true,
        Some(Token::Placeholder(_) | Token::LParen | Token::Minus | Token::Plus) => true,
        _ => false,
    };
    before && after
}

/// i 의 OUTPUT 절을 읽고 절 다음 자리를 돌려준다
fn parse_output(tokens: &[TokenWithSpan], i: usize, dialect: &dyn Dialect) -> Result<(Output, usize), ParserError> {
    // 항목 목록의 끝
    let mut end = i + 1;
    let mut item_start = true;
    let mut cases = 0;
    while end < tokens.len() {
        let t = &tokens[end];
        let w = word(Some(t));
        let named = matches!(tokens[end - 1].token, Token::Period);
        let in_case = cases > 0 && matches!(w.as_str(), "WHEN" | "ELSE" | "END");
        cases += (w == "CASE") as i32 - (in_case && w == "END") as i32;
        if !named && !in_case && (ends_statement(t) || AFTER_ITEMS.contains(&w.as_str())) {
            break;
        }
        if item_start && matches!(t.token, Token::Word(_)) && tokens.get(end + 1).is_some_and(|t| t.token == Token::Eq) {
            return Err(error_at("Expected: AS for a column alias in the OUTPUT clause, found: =", &tokens[end + 1]));
        }
        item_start = t.token == Token::Comma;
        let next = if t.token == Token::LParen { after_parens(tokens, end) } else { end + 1 };
        if let Some(s) = tokens[end..next].iter().find(|t| word(Some(t)) == "SELECT") {
            return Err(error_at("Subqueries are not allowed in the OUTPUT clause", s));
        }
        end = next;
    }
    let mut items_tokens = tokens[i + 1..end].to_vec();
    if let Some(t) = tokens.get(end) {
        // 별칭으로 읽힐 수 있는 단어(VALUES 등)는 문장 끝으로 바꿔 목록을 끝낸다
        let reserved = matches!(word(Some(t)).as_str(), "" | "INTO" | "FROM" | "WHERE" | "SELECT" | "WITH");
        items_tokens.push(if reserved { t.clone() } else { TokenWithSpan { token: Token::SemiColon, span: t.span } });
    }
    let mut p = Parser::new(dialect).with_tokens_with_locations(items_tokens);
    let items = p.parse_comma_separated(Parser::parse_select_item)?;
    // 목록 뒤에 남은 토큰은 문장에 그대로 두어 파서가 그 자리에서 오류를 내게 한다
    let left = p.peek_token();
    let mut next = (i + 1..end).find(|&k| tokens[k].span == left.span).unwrap_or(end);
    let mut into = None;
    if next == end && word(tokens.get(end)) == "INTO" {
        let stop = (end..tokens.len()).find(|&k| matches!(tokens[k].token, Token::SemiColon | GO)).unwrap_or(tokens.len());
        let mut p = Parser::new(dialect).with_tokens_with_locations(tokens[end + 1..stop].to_vec());
        into = Some(p.parse_object_name(false)?);
        let query = matches!(p.peek_nth_token_ref(1).token, Token::Word(ref w) if matches!(w.keyword, Keyword::SELECT | Keyword::WITH));
        if p.peek_token_ref().token == Token::LParen && !query {
            p.parse_parenthesized_column_list(IsOptional::Mandatory, false)?;
        }
        let left = p.peek_token();
        next = (end + 1..stop).find(|&k| tokens[k].span == left.span).unwrap_or(stop);
    }
    Ok((Output { items, into }, next))
}
