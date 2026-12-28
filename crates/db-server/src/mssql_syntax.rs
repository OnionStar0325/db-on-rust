//! SQL Server: sqlparser 가 모르는 DML 문법을 읽는다.
//!
//! - `OUTPUT` 절: 토큰에서 떼어 따로 읽고, 나머지 문장을 파서에 넘긴다. 안의 이름은 스키마 검사가 따로 본다.
//! - `DELETE` 머리: `DELETE t`, `DELETE FROM a FROM t a`, `DELETE TOP (n) FROM t` 를 파서가 아는 모양으로 바꾼다.
//! - `WITH ... DELETE`, `WITH ... MERGE`.
//! - `OPTION (힌트)`: 아는 힌트로만 된 문장 끝의 절을 떼어 낸다.
//! - `EXEC`: 매개변수의 `OUTPUT`, `EXEC (식)`, `@r = 프로시저`. `INSERT ... EXEC` 는 `INSERT ... SELECT 1; EXEC ...` 로 나눈다.
//! - `DECLARE @t TABLE (...)`, `@x += 1`, `FETCH NEXT @n ROWS`. `DECLARE`, `SET`, `EXEC` 뒤에는 `;` 없이 다음 문장이 와도 된다.
//!
//! 토큰은 자기 위치를 그대로 가지므로, 문장의 다른 구문 오류는 전과 같은 자리에 표시된다.

use sqlparser::ast::{ObjectName, Query, SelectItem, SetExpr, Statement, With};
use sqlparser::dialect::Dialect;
use sqlparser::keywords::Keyword;
use sqlparser::parser::{IsOptional, Parser, ParserError};
use sqlparser::tokenizer::{Token, TokenWithSpan, Tokenizer};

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

/// 문장들과, 문장마다의 OUTPUT 절 (문장 번호, 절)
pub(crate) fn parse(sql: &str, dialect: &dyn Dialect) -> Result<(Vec<Statement>, Vec<(usize, Output)>), ParserError> {
    let tokens = Tokenizer::new(dialect, sql).tokenize_with_location()?;
    let tokens: Vec<_> = tokens.into_iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    let (tokens, outputs, failed) = split(tokens, dialect);
    let parsed = parse_statements(dialect, tokens, outputs);
    match (parsed, failed) {
        // OUTPUT 절 안의 오류는 그 절보다 앞선 오류가 없을 때만 알린다
        (Err(e), Some((at, clause))) => Err(if location(&e).is_some_and(|p| p < at) { e } else { clause }),
        (Ok(_), Some((_, clause))) => Err(clause),
        (parsed, None) => parsed,
    }
}

fn location(e: &ParserError) -> Option<Pos> {
    crate::validate::parse_location(&e.to_string())
}

/// `Parser::parse_statements` 와 같고, `WITH ... DELETE / MERGE` 를 더 받는다
fn parse_statements(
    dialect: &dyn Dialect,
    tokens: Vec<TokenWithSpan>,
    outputs: Vec<(Pos, Output)>,
) -> Result<(Vec<Statement>, Vec<(usize, Output)>), ParserError> {
    let mut parser = Parser::new(dialect).with_tokens_with_locations(tokens);
    let mut outputs = outputs.into_iter().peekable();
    let (mut statements, mut found) = (Vec::new(), Vec::new());
    let mut delimited = true;
    loop {
        while parser.consume_token(&Token::SemiColon) {
            delimited = true;
        }
        match &parser.peek_token_ref().token {
            Token::EOF => break,
            Token::Word(w) if !delimited && w.keyword == Keyword::END => break,
            _ if !delimited => return parser.expected("end of statement", parser.peek_token()),
            _ => {}
        }
        let first = word(Some(parser.peek_token_ref()));
        let statement = match first.as_str() {
            "EXEC" | "EXECUTE" => parse_exec(&mut parser)?,
            "DECLARE" => parse_declare(&mut parser)?,
            _ => match parse_with_dml(&mut parser)? {
                Some(s) => s,
                None => parser.parse_statement()?,
            },
        };
        let next = parser.peek_token();
        while let Some((_, o)) = outputs.next_if(|(at, _)| next.token == Token::EOF || *at < pos(&next)) {
            found.push((statements.len(), o));
        }
        statements.push(statement);
        delimited = BATCH.contains(&first.as_str()) && starts_statement(&next);
    }
    Ok((statements, found))
}

/// `;` 없이 다음 문장을 이어 쓰는 일이 많고, 어디서 끝나는지 분명한 문장의 첫 단어
const BATCH: &[&str] = &["DECLARE", "SET", "EXEC", "EXECUTE"];

/// 식이나 이름으로 읽힐 수 없는, 문장의 첫 단어인지
fn starts_statement(t: &TokenWithSpan) -> bool {
    const FIRST: &[&str] = &[
        "SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "WITH", "DECLARE", "SET", "EXEC", "EXECUTE", "IF", "WHILE", "BEGIN", "END", "PRINT", "RETURN",
        "CREATE", "ALTER", "DROP", "TRUNCATE",
    ];
    FIRST.contains(&word(Some(t)).as_str())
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
        if !matches!(next.token, Token::SemiColon | Token::EOF) && !starts_statement(next) {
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

/// `DECLARE @t [AS] TABLE (컬럼, ...)` 의 괄호 안은 CREATE TABLE 과 같다 (파서는 제약 조건을 모른다). 다른 DECLARE 는 파서가 읽는다
fn parse_declare(parser: &mut Parser) -> Result<Statement, ParserError> {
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
    if tokens[end - 1].token != Token::RParen || next.is_some_and(|t| !matches!(t.token, Token::SemiColon | Token::EOF)) {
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
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        match t.token {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            Token::SemiColon => (depth, dml, open) = (0, None, false),
            _ => {}
        }
        // `PRIMARY KEY CLUSTERED`: 파서가 모르는 인덱스 종류
        if matches!(word(Some(t)).as_str(), "CLUSTERED" | "NONCLUSTERED") && i > 0 && matches!(word(tokens.get(i - 1)).as_str(), "KEY" | "UNIQUE") {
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
        if dml.as_deref() == Some("BATCH") && matches!(w.as_str(), "SELECT" | "WITH") {
            dml = None;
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
                b if BATCH.contains(&b) => "BATCH".into(),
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
                "WHERE" | "OPTION" | "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "MERGE" => break,
                _ if matches!(t.token, Token::SemiColon | Token::EOF) => break,
                _ => k = if t.token == Token::LParen { after_parens(tokens, k) } else { k + 1 },
            }
        }
    }
    if second.is_some() {
        out.extend_from_slice(&tokens[name..end]);
        return rest;
    }
    let ends = matches!(word(tokens.get(rest)).as_str(), "WHERE" | "OUTPUT" | "OPTION")
        || matches!(tokens.get(rest).map(|t| &t.token), None | Some(Token::SemiColon | Token::EOF));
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
    while end < tokens.len() {
        let t = &tokens[end];
        let w = word(Some(t));
        let named = matches!(tokens[end - 1].token, Token::Period);
        if matches!(t.token, Token::SemiColon | Token::EOF) || (!named && AFTER_ITEMS.contains(&w.as_str())) {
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
        let stop = (end..tokens.len()).find(|&k| tokens[k].token == Token::SemiColon).unwrap_or(tokens.len());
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
