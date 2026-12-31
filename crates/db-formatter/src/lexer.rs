//! SQL 토크나이저. sqlparser 의 방언별 `Tokenizer`로 토큰을 나눈 뒤, 포맷팅에 필요한 만큼만
//! 종류를 구분한다. 토큰 원문과 앞 공백(`ws`)은 원본 SQL 에서 그대로 잘라 보존하므로,
//! 구조 분석이 불가능한 문장은 공백 그대로 되살릴 수 있다.
//!
//! sqlparser 가 하나의 토큰으로 보지 않는 바인드 변수(`#{x}`, `${x}`, `:name`, `&var`, `@p`)와
//! 식별자(`#temp`, `v$version`)는 붙어 있는 토큰을 합쳐 한 토큰으로 만든다.

use sqlparser::dialect::{Dialect, PostgreSqlDialect};
use sqlparser::tokenizer::{Token as SqlToken, Tokenizer, Whitespace};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Kind {
    #[default]
    Word,
    /// `"x"`, `` `x` ``, `[x]` — 내용은 절대 바꾸지 않는다.
    Quoted,
    Str,
    Num,
    /// `:name`, `?`, `$1`, `${x}`, `#{x}`, `@x`, `&x` — 원문 유지.
    Bind,
    Op,
    LParen,
    RParen,
    Comma,
    Semi,
    Dot,
    LineComment,
    BlockComment,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Token {
    pub kind: Kind,
    pub text: String,
    /// 토큰 앞의 원문 공백.
    pub ws: String,
    /// 이 토큰 앞에 붙은 블록 주석 (원문 앞 공백, 주석). 포맷팅 뒤 토큰 앞에 다시 쓴다.
    pub lead: Vec<(String, String)>,
    /// `lead` 주석이 원문에서 독립된 줄에 있었는지.
    pub own_line: bool,
    /// 이 토큰 뒤(같은 줄)에 붙은 블록 주석 (원문 앞 공백, 주석).
    pub trail: Vec<(String, String)>,
    /// 원문에서 앞 토큰에 붙어 있었고, 띄어 쓰면 뜻이 달라질 수 있다 (`emp@link`, `t_${x}`, `!<`).
    pub glue: bool,
    /// sqlparser 가 나눠 읽은 것을 합친 리터럴·이름 (`0.1f`, `U&"x"`). 구문 분석에는 자리표시자로 바꿔 넣는다.
    pub merged: bool,
    /// 이름이라서 대소문자를 쓴 그대로 둔다 (MySQL, SQL Server). [`crate::names`] 가 정한다.
    pub keep: bool,
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn kind_of(t: &SqlToken) -> Option<Kind> {
    Some(match t {
        SqlToken::EOF => return None,
        SqlToken::Whitespace(Whitespace::SingleLineComment { .. }) => Kind::LineComment,
        SqlToken::Whitespace(Whitespace::MultiLineComment(_)) => Kind::BlockComment,
        SqlToken::Whitespace(_) => return None,
        SqlToken::Word(w) if w.quote_style.is_some() => Kind::Quoted,
        SqlToken::Word(w) if w.value.starts_with('@') => Kind::Bind,
        SqlToken::Word(_) => Kind::Word,
        SqlToken::Number(..) => Kind::Num,
        SqlToken::SingleQuotedString(_)
        | SqlToken::DoubleQuotedString(_)
        | SqlToken::TripleSingleQuotedString(_)
        | SqlToken::TripleDoubleQuotedString(_)
        | SqlToken::DollarQuotedString(_)
        | SqlToken::SingleQuotedByteStringLiteral(_)
        | SqlToken::DoubleQuotedByteStringLiteral(_)
        | SqlToken::TripleSingleQuotedByteStringLiteral(_)
        | SqlToken::TripleDoubleQuotedByteStringLiteral(_)
        | SqlToken::SingleQuotedRawStringLiteral(_)
        | SqlToken::DoubleQuotedRawStringLiteral(_)
        | SqlToken::TripleSingleQuotedRawStringLiteral(_)
        | SqlToken::TripleDoubleQuotedRawStringLiteral(_)
        | SqlToken::NationalStringLiteral(_)
        | SqlToken::EscapedStringLiteral(_)
        | SqlToken::UnicodeStringLiteral(_)
        | SqlToken::HexStringLiteral(_) => Kind::Str,
        SqlToken::Placeholder(_) => Kind::Bind,
        SqlToken::Comma => Kind::Comma,
        SqlToken::SemiColon => Kind::Semi,
        SqlToken::LParen => Kind::LParen,
        SqlToken::RParen => Kind::RParen,
        SqlToken::Period => Kind::Dot,
        _ => Kind::Op,
    })
}

/// (line, column) → 문자 단위 오프셋. sqlparser 위치는 1부터 시작하며 열은 문자 수로 센다.
struct Offsets {
    line_starts: Vec<usize>,
}

impl Offsets {
    fn new(chars: &[char]) -> Self {
        let mut line_starts = vec![0];
        for (i, c) in chars.iter().enumerate() {
            if *c == '\n' {
                line_starts.push(i + 1);
            }
        }
        Self { line_starts }
    }

    fn at(&self, line: u64, column: u64) -> Option<usize> {
        let start = *self.line_starts.get((line as usize).checked_sub(1)?)?;
        Some(start + (column as usize).checked_sub(1)?)
    }
}

/// sqlparser 로 토큰화한다. 토큰화에 실패하면(닫히지 않은 문자열 등) `None`.
pub(crate) fn tokenize(src: &str, dialect: &dyn Dialect) -> Option<Vec<Token>> {
    tokenize_as(src, src, dialect)
}

/// `plain` 으로 토큰 자리를 정하고 글자는 `src` 에서 자른다. `plain` 은 `src` 와 글자 수와 줄이 같고,
/// sqlparser 가 모르는 리터럴(Oracle 의 q 따옴표)만 보통 문자열로 바꾼 것이다
pub(crate) fn tokenize_as(src: &str, plain: &str, dialect: &dyn Dialect) -> Option<Vec<Token>> {
    let masked = if dialect.is::<PostgreSqlDialect>() { mask_question(plain) } else { None };
    let spans = Tokenizer::new(dialect, masked.as_deref().unwrap_or(plain)).tokenize_with_location().ok()?;
    let chars: Vec<char> = src.chars().collect();
    let offsets = Offsets::new(&chars);
    let mut out: Vec<Token> = Vec::new();
    let mut prev_end = 0usize;

    for t in spans {
        let Some(kind) = kind_of(&t.token) else { continue };
        let start = offsets.at(t.span.start.line, t.span.start.column)?;
        let end = offsets.at(t.span.end.line, t.span.end.column)?.min(chars.len());
        if start < prev_end || end < start {
            return None;
        }
        let mut text: String = chars[start..end].iter().collect();
        if kind == Kind::LineComment {
            // sqlparser 는 줄 주석에 줄바꿈을 포함하므로 떼어 내 다음 토큰의 공백으로 돌린다
            text.truncate(text.trim_end_matches(['\r', '\n']).len());
        }
        // `0xFF` 는 문자열이 아니라 숫자다 (`0x1F_FF` 처럼 뒤가 더 붙을 수 있다). MySQL 방언은 `0b01` 을 이름으로 읽는다
        let digits = text.strip_prefix("0b").is_some_and(|r| !r.is_empty() && r.chars().all(|c| matches!(c, '0' | '1')));
        let kind = if (kind == Kind::Str && text.starts_with("0x")) || (kind == Kind::Word && digits) { Kind::Num } else { kind };
        let ws: String = chars[prev_end..start].iter().collect();
        prev_end = start + text.chars().count();
        out.push(Token { kind, text, ws, ..Default::default() });
    }
    let mut out = merge(out)?;
    for i in 1..out.len() {
        out[i].glue = out[i].ws.is_empty() && must_glue(&out[i - 1], &out[i]);
    }
    Some(out)
}

/// sqlparser 는 PostgreSQL 의 `?` 를 읽으면서 다음 글자까지 삼킨다 (`(?)` 의 괄호, `?'x'` 의 따옴표).
/// 그런 자리의 `?` 를 한 글자 토큰이 되는 다른 글자로 바꾼다. 글자는 원문에서 자르므로 결과에는 나오지 않는다.
fn mask_question(sql: &str) -> Option<String> {
    if !sql.contains('?') {
        return None;
    }
    let c: Vec<char> = sql.chars().collect();
    let part_of_op = |i: usize| {
        (i > 0 && "+-*/<>~!@#%^&|`?".contains(c[i - 1])) || c.get(i + 1).is_some_and(|n| "|&-#".contains(*n))
    };
    Some(c.iter().enumerate().map(|(i, &ch)| if ch == '?' && !part_of_op(i) { '\u{1}' } else { ch }).collect())
}

fn is_atom(t: &Token) -> bool {
    matches!(t.kind, Kind::Word | Kind::Quoted | Kind::Str | Kind::Num | Kind::Bind)
}

fn is_reserved(t: &Token) -> bool {
    t.kind == Kind::Word && crate::RESERVED.contains(&t.text.to_uppercase().as_str())
}

/// 원문에서 붙어 있는 두 토큰을 띄어 쓰면 뜻이 달라질 수 있는지.
fn must_glue(prev: &Token, t: &Token) -> bool {
    // 배열 첨자와 자료형 `a[1]`, `int[]`, `f(x)[1][2]`
    if t.text == "[" {
        return (is_atom(prev) && !is_reserved(prev)) || matches!(prev.text.as_str(), ")" | "]");
    }
    // MySQL 의 `t.1a` 는 `t` 와 `.1a` 로 나뉜다
    if t.text.starts_with('.') && t.kind != Kind::Dot {
        return is_atom(prev);
    }
    if prev.kind == Kind::Op && t.kind == Kind::Op {
        // `a=-1`, `a&~b`, `a=?` 는 연산자 둘이다. 나머지(`!<`, `+=`, `^=`)는 한 연산자일 수 있다
        let two = matches!(t.text.as_str(), "-" | "+" | "?")
            || prev.text == "?"
            || (t.text == "~" && matches!(prev.text.as_str(), "&" | "|" | "^"));
        return !two;
    }
    if !is_atom(prev) || !is_atom(t) || is_reserved(prev) || is_reserved(t) {
        return false;
    }
    match (prev.kind, t.kind) {
        // `emp@link`, `emp&suffix`, `$5.00`, `1.2.3`
        (_, Kind::Bind | Kind::Num) | (Kind::Num, _) => true,
        (Kind::Bind, Kind::Word) => true,
        // `_utf8'x'` 처럼 방언이 모르는 문자열 머리글자
        (Kind::Word, Kind::Str) => true,
        _ => false,
    }
}

/// sqlparser 가 여러 토큰으로 나누는 숫자·바인드 변수·식별자·대괄호 인용을 합친다. 안전하게 나눌 수 없으면 `None`.
fn merge(tokens: Vec<Token>) -> Option<Vec<Token>> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    let glued = |k: usize| tokens.get(k).is_some_and(|t| t.ws.is_empty());
    let first_char = |k: usize| tokens.get(k).and_then(|t| t.text.chars().next());

    while i < tokens.len() {
        let t = &tokens[i];
        let take = |kind: Kind, from: usize, to: usize| Token {
            kind,
            text: tokens[from..=to].iter().enumerate().fold(String::new(), |mut s, (n, x)| {
                if n > 0 {
                    s.push_str(&x.ws);
                }
                s.push_str(&x.text);
                s
            }),
            ws: tokens[from].ws.clone(),
            ..Default::default()
        };
        let closing = |open: &str, close: &str| -> Option<usize> {
            if !(glued(i + 1) && tokens[i + 1].text == open) {
                return None;
            }
            (i + 2..tokens.len()).find(|&k| tokens[k].text == close)
        };
        // `${x}_bak`: 뒤에 붙은 이름까지 한 덩어리
        let with_tail = |mut end: usize| {
            while glued(end + 1) && tokens[end + 1].kind == Kind::Word && !is_reserved(&tokens[end + 1]) {
                end += 1;
            }
            end
        };

        // `t_${suffix}`: 방언이 `$`·`#` 를 이름의 일부로 읽어 `t_$` `{` `suffix` `}` 로 나뉜다
        if t.kind == Kind::Word && t.text.ends_with(['$', '#']) {
            if let Some(end) = closing("{", "}").map(with_tail) {
                out.push(take(Kind::Bind, i, end));
                i = end + 1;
                continue;
            }
        }
        // MySQL 의 `--` 는 뒤에 공백 문자가 와야 주석이다. sqlparser 는 빈칸만 공백으로 본다
        if t.text == "-" && glued(i + 1) && tokens[i + 1].text == "-" {
            let ws = tokens.get(i + 2).map_or("\n", |n| n.ws.as_str());
            if ws.starts_with(|c: char| c.is_whitespace() && c != ' ') {
                if !ws.contains('\n') {
                    return None;
                }
                out.push(take(Kind::LineComment, i, i + 1));
                i += 2;
                continue;
            }
        }
        // 숫자에 붙은 글자: Oracle `0.1f`·`1e3d`, `0b01`, `0x1F_FF`, `1_000`. `1from` 의 키워드는 떼어 둔다
        if t.kind == Kind::Num {
            let end = with_tail(i);
            if end > i {
                out.push(Token { merged: true, ..take(Kind::Num, i, end) });
                i = end + 1;
                continue;
            }
        }
        // PostgreSQL `U&"d\0061t"`
        if t.text.eq_ignore_ascii_case("u") && glued(i + 1) && glued(i + 2) && tokens[i + 1].text == "&" && tokens[i + 2].kind == Kind::Quoted {
            out.push(Token { merged: true, ..take(Kind::Quoted, i, i + 2) });
            i += 3;
            continue;
        }
        // MySQL 사용자 변수 `` @`v w` ``, `@'v w'`
        if t.text == "@" && glued(i + 1) && matches!(tokens[i + 1].kind, Kind::Quoted | Kind::Str) {
            out.push(take(Kind::Bind, i, i + 1));
            i += 2;
            continue;
        }
        // SQL*Plus 치환 변수 `&1`. 앞에 값이 붙어 있으면(`a&1`) 비트 연산이다
        if matches!(t.text.as_str(), "&" | "&&")
            && glued(i + 1)
            && tokens[i + 1].kind == Kind::Num
            && !(t.ws.is_empty() && out.last().is_some_and(|p| is_atom(p) || p.kind == Kind::RParen))
        {
            out.push(take(Kind::Bind, i, i + 1));
            i += 2;
            continue;
        }
        // MyBatis `#{x}`, `${x}` — 방언에 따라 `#` `{` … 또는 `#{x` `}` 로 나뉜다
        if matches!(t.text.as_str(), "#" | "$") {
            if let Some(end) = closing("{", "}").map(with_tail) {
                out.push(take(Kind::Bind, i, end));
                i = end + 1;
                continue;
            }
        }
        if (t.text.starts_with("#{") || t.text.starts_with("${")) && !t.text.contains('}') {
            if let Some(end) = (i + 1..tokens.len()).find(|&k| tokens[k].text == "}").map(with_tail) {
                out.push(take(Kind::Bind, i, end));
                i = end + 1;
                continue;
            }
        }
        // MSSQL `[name]` (대괄호 인용을 따로 처리하지 않는 방언) 은 원문 그대로 한 토큰
        if t.text == "[" && !matches!(out.last(), Some(p) if p.ws.is_empty() && t.ws.is_empty() && matches!(p.kind, Kind::Word | Kind::Quoted | Kind::RParen))
        {
            if let Some(end) = (i + 1..tokens.len()).find(|&k| tokens[k].text == "]") {
                if tokens[i + 1..end].iter().all(|x| matches!(x.kind, Kind::Word | Kind::Num | Kind::Op | Kind::Dot)) {
                    out.push(take(Kind::Quoted, i, end));
                    i = end + 1;
                    continue;
                }
            }
        }
        // `:name`, `:1`, `&var`, `&&var`, `@p`, `@@version`
        let name_next = glued(i + 1) && first_char(i + 1).is_some_and(is_name_char);
        let word_next = glued(i + 1) && first_char(i + 1).is_some_and(is_name_start);
        if (t.text == ":" && name_next)
            || (matches!(t.text.as_str(), "&" | "&&") && word_next)
            || (matches!(t.text.as_str(), "@" | "@@") && name_next)
        {
            out.push(take(Kind::Bind, i, i + 1));
            i += 2;
            continue;
        }
        // PostgreSQL 의 `?` 는 jsonb 연산자지만 뒤에 값이 없으면 자리표시자다
        if t.kind == Kind::Op
            && t.text == "?"
            && tokens.get(i + 1).is_none_or(|n| matches!(n.kind, Kind::RParen | Kind::Comma | Kind::Semi) || is_reserved(n))
        {
            out.push(Token { kind: Kind::Bind, ..t.clone() });
            i += 1;
            continue;
        }
        // MSSQL 임시 테이블 `#temp`. 값 뒤의 `a #b` 는 PostgreSQL 의 XOR 이다
        if t.text == "#" && word_next && !out.last().is_some_and(|p| p.kind == Kind::RParen || (is_atom(p) && !is_reserved(p))) {
            out.push(take(Kind::Word, i, i + 1));
            i += 2;
            continue;
        }
        // Oracle `v$version` — 방언에 따라 `v` + `$version` 으로 나뉜다
        if t.kind == Kind::Word && glued(i + 1) && tokens[i + 1].kind == Kind::Bind && first_char(i + 1) == Some('$') {
            out.push(take(Kind::Word, i, i + 1));
            i += 2;
            continue;
        }
        out.push(t.clone());
        i += 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlparser::dialect::{GenericDialect, MsSqlDialect};

    fn kinds_with(sql: &str, d: &dyn Dialect) -> Vec<(Kind, String)> {
        tokenize(sql, d).expect("tokenize").into_iter().map(|t| (t.kind, t.text)).collect()
    }

    fn kinds(sql: &str) -> Vec<(Kind, String)> {
        kinds_with(sql, &GenericDialect {})
    }

    #[test]
    fn bind_variables_are_single_tokens() {
        let toks = kinds("a = :userId and b = #{status} and c = ${code} and d = ? and e = $1 and f = @p and g::int and h = &v");
        let binds: Vec<String> = toks.iter().filter(|(k, _)| *k == Kind::Bind).map(|(_, t)| t.clone()).collect();
        assert_eq!(binds, [":userId", "#{status}", "${code}", "?", "$1", "@p", "&v"]);
        assert!(toks.iter().any(|(k, t)| *k == Kind::Op && t == "::"));
    }

    #[test]
    fn postgres_binds_and_operators() {
        let toks = kinds_with("x = :id and j ->> 'k' = $1 and a @> b", &PostgreSqlDialect {});
        let binds: Vec<String> = toks.iter().filter(|(k, _)| *k == Kind::Bind).map(|(_, t)| t.clone()).collect();
        assert_eq!(binds, [":id", "$1"]);
        assert!(toks.iter().any(|(k, t)| *k == Kind::Op && t == "->>"));
        assert!(toks.iter().any(|(k, t)| *k == Kind::Op && t == "@>"));
    }

    #[test]
    fn strings_comments_and_quotes() {
        let toks = kinds("'it''s' N'x' $$a;b$$ \"Mixed\" [dbo] -- c\n/* b */ v$version");
        assert_eq!(toks[0], (Kind::Str, "'it''s'".into()));
        assert_eq!(toks[1], (Kind::Str, "N'x'".into()));
        assert_eq!(toks[2], (Kind::Str, "$$a;b$$".into()));
        assert_eq!(toks[3], (Kind::Quoted, "\"Mixed\"".into()));
        assert_eq!(toks[4], (Kind::Quoted, "[dbo]".into()));
        assert_eq!(toks[5], (Kind::LineComment, "-- c".into()));
        assert_eq!(toks[6], (Kind::BlockComment, "/* b */".into()));
        assert_eq!(toks[7], (Kind::Word, "v$version".into()));
    }

    #[test]
    fn mssql_brackets_and_temp_tables() {
        let toks = kinds_with("select [Order Id] from #tmp", &MsSqlDialect {});
        assert_eq!(toks[1], (Kind::Quoted, "[Order Id]".into()));
        assert_eq!(toks[3], (Kind::Word, "#tmp".into()));
    }

    #[test]
    fn whitespace_is_kept_and_multibyte_offsets_line_up() {
        let toks = tokenize("select '한글'\n  , b -- 주석\nfrom t", &GenericDialect {}).unwrap();
        let rebuilt: String = toks.iter().map(|t| format!("{}{}", t.ws, t.text)).collect();
        assert_eq!(rebuilt, "select '한글'\n  , b -- 주석\nfrom t");
    }

    #[test]
    fn unterminated_string_fails() {
        assert!(tokenize("select 'abc", &GenericDialect {}).is_none());
    }
}
