//! SQL 토크나이저. sqlparser 의 방언별 `Tokenizer`로 토큰을 나눈 뒤, 포맷팅에 필요한 만큼만
//! 종류를 구분한다. 토큰 원문과 앞 공백(`ws`)은 원본 SQL 에서 그대로 잘라 보존하므로,
//! 구조 분석이 불가능한 문장은 공백 그대로 되살릴 수 있다.
//!
//! sqlparser 가 하나의 토큰으로 보지 않는 바인드 변수(`#{x}`, `${x}`, `:name`, `&var`, `@p`)와
//! 식별자(`#temp`, `v$version`)는 붙어 있는 토큰을 합쳐 한 토큰으로 만든다.

use sqlparser::dialect::Dialect;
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
    let spans = Tokenizer::new(dialect, plain).tokenize_with_location().ok()?;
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
        let ws: String = chars[prev_end..start].iter().collect();
        prev_end = start + text.chars().count();
        out.push(Token { kind, text, ws, ..Default::default() });
    }
    Some(merge(out))
}

/// sqlparser 가 여러 토큰으로 나누는 바인드 변수·식별자·대괄호 인용을 합친다.
fn merge(tokens: Vec<Token>) -> Vec<Token> {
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

        // MyBatis `#{x}`, `${x}` — 방언에 따라 `#` `{` … 또는 `#{x` `}` 로 나뉜다
        if matches!(t.text.as_str(), "#" | "$") {
            if let Some(end) = closing("{", "}") {
                out.push(take(Kind::Bind, i, end));
                i = end + 1;
                continue;
            }
        }
        if (t.text.starts_with("#{") || t.text.starts_with("${")) && !t.text.contains('}') {
            if let Some(end) = (i + 1..tokens.len()).find(|&k| tokens[k].text == "}") {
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
        // MSSQL 임시 테이블 `#temp`
        if t.text == "#" && word_next {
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlparser::dialect::{GenericDialect, MsSqlDialect, PostgreSqlDialect};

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
