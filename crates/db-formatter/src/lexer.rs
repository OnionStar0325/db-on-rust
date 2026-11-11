//! SQL 토크나이저. 포맷팅에 필요한 만큼만 구분하며, 원문 공백(`ws`)을 보존해
//! 구조 분석이 불가능한 문장은 공백 그대로 되살릴 수 있게 한다.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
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

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub kind: Kind,
    pub text: String,
    /// 토큰 앞의 원문 공백.
    pub ws: String,
}

const MULTI_OPS: &[&str] = &[
    "->>", "#>>", "!~*", "->", "#>", "<>", "!=", "<=", ">=", "||", "::", ":=", "=>", "@>", "<@", "&&", "<<",
    ">>", "**", "!~", "~*", "^=",
];

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || c == '#'
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `q`로 시작한 인용 구간의 끝(닫는 따옴표 다음 위치)을 찾는다. 같은 문자 두 번은 이스케이프.
fn scan_quoted(c: &[char], i: usize, q: char) -> usize {
    let mut k = i + 1;
    while k < c.len() {
        if c[k] == q {
            if c.get(k + 1) == Some(&q) {
                k += 2;
                continue;
            }
            return k + 1;
        }
        k += 1;
    }
    c.len()
}

fn scan_until(c: &[char], from: usize, end: char) -> usize {
    let mut k = from;
    while k < c.len() {
        if c[k] == end {
            return k + 1;
        }
        k += 1;
    }
    c.len()
}

fn scan_while(c: &[char], from: usize, f: impl Fn(char) -> bool) -> usize {
    let mut k = from;
    while k < c.len() && f(c[k]) {
        k += 1;
    }
    k
}

pub(crate) fn tokenize(src: &str) -> Vec<Token> {
    let c: Vec<char> = src.chars().collect();
    let n = c.len();
    let mut i = 0;
    let mut out: Vec<Token> = Vec::new();

    while i < n {
        let ws_start = i;
        i = scan_while(&c, i, char::is_whitespace);
        if i >= n {
            break;
        }
        let ws: String = c[ws_start..i].iter().collect();
        let start = i;
        let ch = c[i];
        let nx = c.get(i + 1).copied();
        let nx_is = |f: fn(char) -> bool| nx.map_or(false, f);

        let kind = if ch == '-' && nx == Some('-') {
            i = scan_while(&c, i, |x| x != '\n');
            Kind::LineComment
        } else if ch == '/' && nx == Some('*') {
            i += 2;
            while i < n && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(n);
            Kind::BlockComment
        } else if ch == '\'' {
            i = scan_quoted(&c, i, '\'');
            Kind::Str
        } else if ch == '"' || ch == '`' {
            i = scan_quoted(&c, i, ch);
            Kind::Quoted
        } else if ch == '[' {
            i = scan_until(&c, i + 1, ']');
            Kind::Quoted
        } else if ch == '$' {
            if nx == Some('{') {
                i = scan_until(&c, i + 2, '}');
                Kind::Bind
            } else {
                let j = scan_while(&c, i + 1, is_name_char);
                let numeric = j > i + 1 && c[i + 1].is_ascii_digit();
                if j < n && c[j] == '$' && !numeric {
                    // PostgreSQL 달러 인용 문자열: $$...$$, $tag$...$tag$
                    let tag = &c[i..=j];
                    let mut k = j + 1;
                    loop {
                        if k + tag.len() > n {
                            k = n;
                            break;
                        }
                        if &c[k..k + tag.len()] == tag {
                            k += tag.len();
                            break;
                        }
                        k += 1;
                    }
                    i = k;
                    Kind::Str
                } else if j > i + 1 {
                    i = j;
                    Kind::Bind
                } else {
                    i += 1;
                    Kind::Op
                }
            }
        } else if ch == '#' && nx == Some('{') {
            i = scan_until(&c, i + 2, '}');
            Kind::Bind
        } else if ch == '#' && nx_is(is_name_char) {
            // MSSQL 임시 테이블 #temp
            i = scan_while(&c, i + 1, is_word_char);
            Kind::Word
        } else if ch == ':' && nx_is(is_name_char) {
            i = scan_while(&c, i + 1, is_name_char);
            Kind::Bind
        } else if ch == '?' {
            i += 1;
            Kind::Bind
        } else if ch == '@' && (nx_is(is_name_char) || nx == Some('@')) {
            i = scan_while(&c, i + 1, |x| x == '@');
            i = scan_while(&c, i, is_name_char);
            Kind::Bind
        } else if ch == '&' && (nx_is(is_word_start) || (nx == Some('&') && c.get(i + 2).map_or(false, |x| is_word_start(*x)))) {
            // Oracle 치환 변수 &var, &&var
            i = scan_while(&c, i + 1, |x| x == '&');
            i = scan_while(&c, i, is_name_char);
            Kind::Bind
        } else if ch.is_ascii_digit()
            || (ch == '.'
                && nx_is(|x| x.is_ascii_digit())
                && !(ws.is_empty()
                    && matches!(out.last(), Some(t) if matches!(t.kind, Kind::Word | Kind::Quoted | Kind::RParen))))
        {
            i += 1;
            while i < n {
                let d = c[i];
                if (d == 'e' || d == 'E')
                    && matches!(c.get(i + 1), Some('+' | '-'))
                    && c.get(i + 2).map_or(false, |x| x.is_ascii_digit())
                {
                    i += 3;
                } else if d.is_alphanumeric() || d == '.' || d == '_' {
                    i += 1;
                } else {
                    break;
                }
            }
            Kind::Num
        } else if is_word_start(ch) {
            i = scan_while(&c, i, is_word_char);
            let w: String = c[start..i].iter().collect::<String>().to_uppercase();
            if c.get(i) == Some(&'\'') && matches!(w.as_str(), "N" | "E" | "B" | "X") {
                // N'..', E'..', B'..', X'..' 접두 문자열
                i = scan_quoted(&c, i, '\'');
                Kind::Str
            } else {
                Kind::Word
            }
        } else {
            match ch {
                '(' => {
                    i += 1;
                    Kind::LParen
                }
                ')' => {
                    i += 1;
                    Kind::RParen
                }
                ',' => {
                    i += 1;
                    Kind::Comma
                }
                ';' => {
                    i += 1;
                    Kind::Semi
                }
                '.' => {
                    i += 1;
                    Kind::Dot
                }
                _ => {
                    let rest: String = c[i..(i + 3).min(n)].iter().collect();
                    let len = MULTI_OPS
                        .iter()
                        .find(|op| rest.starts_with(*op))
                        .map_or(1, |op| op.chars().count());
                    i += len;
                    Kind::Op
                }
            }
        };

        let mut text: String = c[start..i].iter().collect();
        if kind == Kind::LineComment {
            text = text.trim_end_matches('\r').to_string();
        }
        out.push(Token { kind, text, ws });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(sql: &str) -> Vec<(Kind, String)> {
        tokenize(sql).into_iter().map(|t| (t.kind, t.text)).collect()
    }

    #[test]
    fn bind_variables_are_single_tokens() {
        let toks = kinds("a = :userId and b = #{status} and c = ${code} and d = ? and e = $1 and f = @p and g::int");
        let binds: Vec<String> = toks.iter().filter(|(k, _)| *k == Kind::Bind).map(|(_, t)| t.clone()).collect();
        assert_eq!(binds, [":userId", "#{status}", "${code}", "?", "$1", "@p"]);
        assert!(toks.iter().any(|(k, t)| *k == Kind::Op && t == "::"));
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
}
