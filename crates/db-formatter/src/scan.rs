//! DB 의 표기 규칙대로 만든 작은 토크나이저. 포맷터의 토크나이저(sqlparser)와 따로 두고 두 가지에 쓴다.
//!
//! - [`split`]: 문장이 아닌 줄(`GO`, Oracle 의 `/` 와 SQL*Plus 명령, MySQL 의 `DELIMITER`, psql 의 `\` 명령)에서 스크립트를
//!   나눈다. 나눈 조각만 따로 포맷팅하고 이 줄들은 제자리에 그대로 둔다.
//! - [`same_script`]: 포맷 전후를 비교한다. 포맷터가 토큰을 잘못 나누거나 빠뜨린 것도 찾아야 하므로 다른 토크나이저로 본다.

use crate::FormatMode;
use db_core::DatabaseKind;
use sqlparser::dialect::{Dialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};

/// 표기 규칙
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Db {
    /// 접속이 없는 탭 등. Oracle 의 규칙에 `$$` 인용을 더한 것
    Generic,
    Oracle,
    Mssql,
    Mysql,
    Postgres,
    Sqlite,
}

impl Db {
    pub(crate) fn of(dialect: &dyn Dialect, targets: &[DatabaseKind]) -> Self {
        if dialect.is::<MsSqlDialect>() {
            Self::Mssql
        } else if dialect.is::<MySqlDialect>() {
            Self::Mysql
        } else if dialect.is::<PostgreSqlDialect>() {
            Self::Postgres
        } else if dialect.is::<SQLiteDialect>() {
            Self::Sqlite
        } else if targets.contains(&DatabaseKind::Oracle) {
            Self::Oracle
        } else {
            Self::Generic
        }
    }
}

// ───────────────────────────── 토큰 ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Space,
    LineComment,
    BlockComment,
    Code,
}

#[derive(Debug, Clone, Copy)]
struct Tok {
    start: usize,
    end: usize,
    kind: Kind,
    /// 대소문자를 가리지 않고 비교하는 단어
    fold: bool,
}

const OPS: &[&str] = &[
    "->>", "<=>", ":=", "<>", "<=", ">=", "!=", "||", "&&", "<<", ">>", "->", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "!<", "!>",
    "==", "~=", "::", "=>", "**",
];
const PG_OPS: &str = "+-*/<>=~!@#%^&|`?";

fn at(c: &[char], i: usize) -> char {
    c.get(i).copied().unwrap_or('\0')
}

fn starts(c: &[char], i: usize, pat: &str) -> bool {
    pat.chars().enumerate().all(|(k, p)| c.get(i + k) == Some(&p))
}

/// `from` 뒤에서 `pat` 을 찾아 그 끝을 돌려준다
fn find(c: &[char], from: usize, pat: &[char]) -> Option<usize> {
    (from..c.len()).find(|&k| c[k..].starts_with(pat)).map(|k| k + pat.len())
}

/// `open` 에서 시작하는 인용의 끝. 닫히지 않았으면 `None`
fn quoted(c: &[char], open: usize, close: char, backslash: bool) -> Option<usize> {
    let mut k = open + 1;
    while k < c.len() {
        if (backslash && c[k] == '\\') || (c[k] == close && at(c, k + 1) == close) {
            k += 2;
        } else if c[k] == close {
            return Some(k + 1);
        } else {
            k += 1;
        }
    }
    None
}

fn is_name(ch: char, db: Db) -> bool {
    ch.is_alphanumeric()
        || matches!(ch, '_' | '$')
        || (ch == '#' && matches!(db, Db::Generic | Db::Oracle | Db::Mssql))
        || (ch == '@' && db == Db::Mssql)
}

/// `$tag$` 의 끝
fn dollar_tag(c: &[char], i: usize) -> Option<usize> {
    let end = (i + 1..c.len()).find(|&k| !(c[k].is_alphanumeric() || c[k] == '_'))?;
    (c[end] == '$' && !at(c, i + 1).is_ascii_digit()).then_some(end + 1)
}

/// `i` 에서 시작하는 토큰. 공백은 한 글자씩. 닫히지 않은 인용이나 주석이면 `None`
fn next(c: &[char], i: usize, db: Db) -> Option<Tok> {
    let start = i;
    let ch = c[i];
    let tok = |end: usize, kind: Kind, fold: bool| Some(Tok { start, end, kind, fold });
    if ch.is_whitespace() {
        return tok(i + 1, Kind::Space, false);
    }
    let comment = ch == '-' && at(c, i + 1) == '-' && (db != Db::Mysql || at(c, i + 2).is_whitespace() || i + 2 >= c.len());
    if comment || (ch == '#' && db == Db::Mysql && at(c, i + 1) != '{') {
        let end = (i..c.len()).find(|&k| c[k] == '\n').unwrap_or(c.len());
        return tok(end, Kind::LineComment, false);
    }
    if ch == '/' && at(c, i + 1) == '*' {
        let nested = matches!(db, Db::Postgres | Db::Mssql);
        let (mut k, mut depth) = (i + 2, 1);
        while k < c.len() {
            if starts(c, k, "*/") {
                k += 2;
                depth -= 1;
                if depth == 0 {
                    return tok(k, Kind::BlockComment, false);
                }
            } else if nested && starts(c, k, "/*") {
                k += 2;
                depth += 1;
            } else {
                k += 1;
            }
        }
        return None;
    }
    let code = |end: usize| tok(end, Kind::Code, false);
    match ch {
        '\'' | '"' => return code(quoted(c, i, ch, db == Db::Mysql)?),
        '`' if db != Db::Postgres => return code(quoted(c, i, '`', false)?),
        '[' if matches!(db, Db::Mssql | Db::Sqlite) => return code(quoted(c, i, ']', false)?),
        '$' | '#' if at(c, i + 1) == '{' => return code(find(c, i, &['}']).unwrap_or(i + 1)),
        '$' if matches!(db, Db::Postgres | Db::Generic) => {
            if let Some(tag) = dollar_tag(c, i) {
                return code(find(c, tag, &c[i..tag])?);
            }
        }
        _ => {}
    }
    let second = at(c, i + 1);
    if ch.is_ascii_digit() || (matches!(ch, '.' | '$') && second.is_ascii_digit()) {
        // 숫자에 붙은 글자는 모두 그 숫자의 일부로 본다 (0.1f, 0xFF, 1_000, 0b01). MySQL 의 1a 는 이름이다
        let radix = ch == '0' && matches!(second, 'x' | 'X' | 'b' | 'B');
        let mut k = i;
        while k < c.len() && (is_name(c[k], db) || c[k] == '.' || (matches!(c[k], '+' | '-') && k > i && matches!(c[k - 1], 'e' | 'E') && !radix)) {
            k += 1;
        }
        return tok(k, Kind::Code, db == Db::Mysql && !radix);
    }
    let bind = matches!(ch, ':' | '@') || (ch == '&' && matches!(db, Db::Oracle | Db::Generic));
    if bind && (is_name(second, db) || (ch == '@' && matches!(second, '\'' | '"' | '`'))) {
        let end = match second {
            '\'' | '"' | '`' => quoted(c, i + 1, second, false)?,
            _ => (i + 1..c.len()).find(|&k| !is_name(c[k], db)).unwrap_or(c.len()),
        };
        // Oracle 의 `@` 뒤는 DB 링크 이름
        return tok(end, Kind::Code, ch == '@' && matches!(db, Db::Oracle | Db::Generic));
    }
    if is_name(ch, db) {
        let (mut k, mut fold) = (i, true);
        while k < c.len() {
            if matches!(c[k], '$' | '#') && at(c, k + 1) == '{' {
                let Some(end) = find(c, k, &['}']) else { break };
                (k, fold) = (end, false);
            } else if is_name(c[k], db) {
                k += 1;
            } else {
                break;
            }
        }
        // `$` 하나나 닫히지 않은 `#{`
        let k = k.max(i + 1);
        if at(c, k) == '\'' && k - i <= 2 {
            let head: String = c[i..k].iter().collect::<String>().to_uppercase();
            let prefix = match db {
                Db::Generic | Db::Oracle => matches!(head.as_str(), "N" | "Q" | "NQ"),
                Db::Mssql => head == "N",
                Db::Mysql => matches!(head.as_str(), "N" | "X" | "B"),
                Db::Postgres => matches!(head.as_str(), "E" | "X" | "B" | "N"),
                Db::Sqlite => head == "X",
            };
            if prefix && head.ends_with('Q') {
                let close = match at(c, k + 1) {
                    '[' => ']',
                    '{' => '}',
                    '(' => ')',
                    '<' => '>',
                    other => other,
                };
                return code(find(c, k + 2, &[close, '\''])?);
            }
            if prefix {
                return code(quoted(c, k, '\'', db == Db::Mysql || head == "E")?);
            }
        }
        if db == Db::Postgres && k == i + 1 && matches!(ch, 'u' | 'U') && at(c, k) == '&' && matches!(at(c, k + 1), '\'' | '"') {
            return code(quoted(c, k + 1, at(c, k + 1), false)?);
        }
        return tok(k, Kind::Code, fold);
    }
    if db == Db::Postgres && PG_OPS.contains(ch) {
        let mut k = i;
        while k < c.len() && PG_OPS.contains(c[k]) && !(k > i && (starts(c, k, "--") || starts(c, k, "/*"))) {
            k += 1;
        }
        // 여러 글자 연산자는 ~!@#%^&|`? 가 있을 때만 + - 로 끝날 수 있다
        while k - i > 1 && matches!(c[k - 1], '+' | '-') && !c[i..k].iter().any(|x| "~!@#%^&|`?".contains(*x)) {
            k -= 1;
        }
        return code(k);
    }
    code(i + OPS.iter().find(|op| starts(c, i, op)).map_or(1, |op| op.len()))
}

/// 공백을 뺀 토큰들
struct Toks<'a> {
    c: &'a [char],
    i: usize,
    db: Db,
    /// 토큰으로 나눌 수 없는 글자를 만났다
    failed: bool,
}

impl<'a> Toks<'a> {
    fn new(c: &'a [char], db: Db) -> Self {
        Self { c, i: 0, db, failed: false }
    }
}

impl Iterator for Toks<'_> {
    type Item = Tok;

    fn next(&mut self) -> Option<Tok> {
        while !self.failed && self.i < self.c.len() {
            let Some(t) = next(self.c, self.i, self.db) else {
                self.failed = true;
                break;
            };
            self.i = t.end;
            if t.kind != Kind::Space {
                return Some(t);
            }
        }
        None
    }
}

/// 공백을 뺀 토큰. 따옴표 없는 단어는 대문자로 바꾸고 줄 주석은 끝 공백을 뗀다. 나눌 수 없으면 `None` (시험용)
#[doc(hidden)]
pub fn tokens(sql: &str, db: Db) -> Option<Vec<String>> {
    let c: Vec<char> = sql.chars().collect();
    let mut toks = Toks::new(&c, db);
    let out = toks
        .by_ref()
        .map(|t| {
            let s: String = c[t.start..t.end].iter().collect();
            match t.kind {
                Kind::LineComment => s.trim_end().to_string(),
                _ if t.fold => s.to_uppercase(),
                _ => s,
            }
        })
        .collect();
    (!toks.failed).then_some(out)
}

/// 두 문장의 토큰이 같은지. 공백, 따옴표 없는 단어의 대소문자, 포맷터가 넣고 빼는 `AS` 만 다를 수 있고,
/// `Ast` 방식에서는 정규화하는 표기(`INNER`, `OUTER`, `!=`)도 다를 수 있다. 나눌 수 없으면 다른 것으로 본다
fn same_tokens(a: &[char], b: &[char], db: Db, mode: FormatMode) -> bool {
    let is = |c: &[char], t: &Tok, w: &str| t.fold && t.end - t.start == w.len() && c[t.start..t.end].iter().zip(w.chars()).all(|(x, y)| x.eq_ignore_ascii_case(&y));
    let ast = mode == FormatMode::Ast;
    let skip = |c: &[char], t: &Tok| is(c, t, "AS") || (ast && (is(c, t, "INNER") || is(c, t, "OUTER")));
    let same = |x: &Tok, y: &Tok| {
        let (mut s, mut t) = (&a[x.start..x.end], &b[y.start..y.end]);
        if x.kind != y.kind {
            return false;
        }
        if x.kind == Kind::LineComment {
            (s, t) = (trim_end(s), trim_end(t));
        }
        s == t
            || (x.fold && y.fold && s.iter().flat_map(|ch| ch.to_uppercase()).eq(t.iter().flat_map(|ch| ch.to_uppercase())))
            || (ast && x.kind == Kind::Code && [s, t].iter().all(|o| matches!(o, ['!', '='] | ['<', '>'])))
    };
    let (mut ta, mut tb) = (Toks::new(a, db), Toks::new(b, db));
    loop {
        match (ta.find(|t| !skip(a, t)), tb.find(|t| !skip(b, t))) {
            (Some(x), Some(y)) if same(&x, &y) => {}
            (None, None) => return !ta.failed && !tb.failed,
            _ => return false,
        }
    }
}

fn trim_end(c: &[char]) -> &[char] {
    &c[..c.iter().rposition(|ch| !ch.is_whitespace()).map_or(0, |k| k + 1)]
}

fn trim_start(c: &[char]) -> &[char] {
    &c[c.iter().position(|ch| !ch.is_whitespace()).unwrap_or(c.len())..]
}

// ───────────────────────────── 문장이 아닌 줄 ─────────────────────────────

/// 어떤 줄에서 스크립트를 나눌지. 문장을 실행할 수 있는 DB 가운데 하나라도 그 줄을 쓰면 나눈다
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rules {
    db: Db,
    go: bool,
    slash: bool,
    delimiter: bool,
    psql: bool,
    /// SQL*Plus 명령. T-SQL 의 `SET`·`PRINT` 와 헷갈리지 않게 Oracle 에만 실행할 때만
    sqlplus: bool,
}

impl Rules {
    pub(crate) fn new(dialect: &dyn Dialect, targets: &[DatabaseKind]) -> Self {
        let db = Db::of(dialect, targets);
        let has = |kind: DatabaseKind| targets.contains(&kind);
        Self {
            db,
            go: db == Db::Mssql || has(DatabaseKind::Mssql),
            slash: has(DatabaseKind::Oracle),
            delimiter: db == Db::Mysql || has(DatabaseKind::Mysql),
            psql: db == Db::Postgres || has(DatabaseKind::Postgres),
            sqlplus: db == Db::Oracle && targets.iter().all(|k| *k == DatabaseKind::Oracle),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    /// 앞 문장을 끝내는 줄: `GO`, `/`
    End,
    /// 클라이언트 명령: `DELIMITER`, `PROMPT`, `\d`
    Command,
    /// 문장과 같은 줄에 이어 쓴 psql 명령: `SELECT 1 \gset`
    Inline,
}

/// 스크립트의 조각. 범위는 글자 번호
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    /// 문장들. `delimiter` 는 `DELIMITER` 로 바꾼 구분자와 그 앞에 둘 공백
    Code { from: usize, to: usize, delimiter: Option<(&'static str, String)> },
    Line { from: usize, to: usize, kind: LineKind },
}

impl Part {
    pub(crate) fn range(&self) -> (usize, usize) {
        match self {
            Self::Code { from, to, .. } | Self::Line { from, to, .. } => (*from, *to),
        }
    }
}

/// `i` 가 있는 줄의 끝 (줄바꿈 제외)
fn line_end(c: &[char], i: usize) -> usize {
    (i..c.len()).find(|&k| c[k] == '\n').unwrap_or(c.len())
}

/// `GO`, `GO 5`, `GO -- 주석`. 실행할 때(frontend/src/utils/sqlStatements.ts)의 `GO` 줄에, 편집기 검사(mssql_syntax.rs)와
/// SSMS 가 받는 횟수와 뒤의 주석을 더한 것
fn is_go(c: &[char], i: usize, db: Db) -> bool {
    let line = &c[i..line_end(c, i)];
    let toks = Toks::new(line, db);
    let mut words = toks.filter(|t| t.kind == Kind::Code).map(|t| &line[t.start..t.end]);
    let go = matches!(words.next(), Some(['g' | 'G', 'o' | 'O']));
    let count = words.next();
    let rest = words.next();
    // 줄을 넘는 주석이면 줄만 떼어 볼 수 없다
    let mut all = Toks::new(line, db);
    all.by_ref().for_each(drop);
    go && !all.failed && rest.is_none() && count.is_none_or(|n| n.iter().all(char::is_ascii_digit))
}

/// `DELIMITER $$` 줄의 구분자. 실행할 때와 같은 규칙
fn delimiter_of(c: &[char], i: usize) -> Option<String> {
    let line: String = c[i..line_end(c, i)].iter().collect();
    let mut words = line.split_whitespace();
    let named = words.next()?.eq_ignore_ascii_case("delimiter");
    let value = words.next()?;
    (named && words.next().is_none()).then(|| value.to_string())
}

/// `i` 의 단어를 대문자로 (`n` 번째까지)
fn head_words(c: &[char], i: usize, n: usize) -> Vec<String> {
    let mut toks = Toks::new(&c[i..c.len().min(i + 400)], Db::Oracle);
    toks.by_ref().filter(|t| t.kind == Kind::Code).take(n).map(|t| c[i + t.start..i + t.end].iter().collect::<String>().to_uppercase()).collect()
}

/// 안의 `;` 뒤에 SQL*Plus 명령이 올 수 없는 문장 (`/` 줄까지 이어진다)
fn is_plsql(c: &[char], i: usize) -> bool {
    let words = head_words(c, i, 6);
    let word = |k: usize| words.get(k).map_or("", String::as_str);
    match word(0) {
        "BEGIN" | "DECLARE" | "<" | "<<" => true,
        "WITH" => matches!(word(1), "FUNCTION" | "PROCEDURE"),
        "CREATE" => words[1..].iter().find(|w| !matches!(w.as_str(), "OR" | "REPLACE" | "EDITIONABLE" | "NONEDITIONABLE")).is_some_and(|w| {
            matches!(w.as_str(), "PROCEDURE" | "FUNCTION" | "PACKAGE" | "TRIGGER" | "TYPE" | "LIBRARY")
        }),
        _ => false,
    }
}

/// 문장이 시작할 자리의 SQL*Plus 명령인지. SQL 문장이나 그 일부로도 쓰는 `SET ROLE`, `START WITH`, `CONNECT BY` 는 아니다.
/// `EXEC` 는 앱이 여러 줄로 실행하므로 넣지 않는다
fn is_sqlplus(c: &[char], i: usize) -> bool {
    if c[i] == '@' {
        return true;
    }
    let line = &c[i..line_end(c, i)];
    let word = |s: &[char]| -> (String, usize) {
        let from = s.iter().position(|ch| !ch.is_whitespace()).unwrap_or(s.len());
        let len = s[from..].iter().position(|ch| !ch.is_alphanumeric() && *ch != '_').unwrap_or(s.len() - from);
        (s[from..from + len].iter().collect::<String>().to_uppercase(), from + len)
    };
    let (first, end) = word(line);
    let rest = &line[end..];
    if rest.first().is_some_and(|ch| !ch.is_whitespace() && *ch != ';') {
        return false;
    }
    match first.as_str() {
        "SET" => {
            let (name, end) = word(rest);
            let assigns = trim_start(&rest[end..]).first().is_some_and(|ch| matches!(ch, '=' | '.' | ','));
            !name.is_empty() && !assigns && !matches!(name.as_str(), "TRANSACTION" | "ROLE" | "CONSTRAINT" | "CONSTRAINTS")
        }
        "START" => word(rest).0 != "WITH",
        "CONNECT" => word(rest).0 != "BY",
        "PROMPT" | "PRO" | "REM" | "REMARK" | "SPOOL" | "SPO" | "WHENEVER" | "COLUMN" | "COL" | "DEFINE" | "DEF" | "UNDEFINE" | "UNDEF"
        | "ACCEPT" | "ACC" | "SHOW" | "SHO" | "TTITLE" | "BTITLE" | "BREAK" | "BRE" | "CLEAR" | "COMPUTE" | "HOST" | "PAUSE" | "VARIABLE"
        | "VAR" | "PRINT" | "CONN" | "DISCONNECT" | "DISC" | "EXIT" | "QUIT" | "DESCRIBE" | "DESC" | "TIMING" => true,
        _ => false,
    }
}

/// 문장이 아닌 줄에서 스크립트를 나눈다. 빈 조각은 넣지 않는다. 닫히지 않은 인용이 있거나 `COPY` 자료(`\.`)가 있어 나눌 수 없으면 `None`
pub(crate) fn split(c: &[char], rules: Rules) -> Option<Vec<Part>> {
    let mut parts: Vec<Part> = Vec::new();
    let push = |parts: &mut Vec<Part>, from: usize, to: usize, delimiter: Option<(&'static str, String)>| {
        let body = trim_end(&c[from..to]);
        let lead = body.len() - trim_start(body).len();
        if lead < body.len() || delimiter.is_some() {
            parts.push(Part::Code { from: from + lead, to: from + body.len(), delimiter });
        }
    };
    let (mut i, mut from, mut line_start) = (0, 0, 0);
    // 줄에서 지금까지 나온 것: 공백뿐인지, 공백과 이 줄에서 시작한 주석뿐인지
    let (mut blank, mut clean) = (true, true);
    // 지금 문장에 주석이 아닌 것이 있는지, PL/SQL 인지
    let (mut has_code, mut in_block) = (false, false);
    let mut delimiter: Option<String> = None;

    while i < c.len() {
        let ch = c[i];
        // 줄 하나를 통째로 쓰는 것
        let mut line: Option<(usize, LineKind)> = None;
        if clean && !ch.is_whitespace() {
            if rules.go && matches!(ch, 'g' | 'G') && is_go(c, i, rules.db) {
                line = Some((line_start, LineKind::End));
            } else if rules.slash && ch == '/' && i == line_start && c[i + 1..line_end(c, i)].iter().all(|x| x.is_whitespace()) {
                line = Some((i, LineKind::End));
            } else if rules.delimiter && blank && matches!(ch, 'd' | 'D') {
                if let Some(d) = delimiter_of(c, i) {
                    delimiter = (d != ";").then_some(d);
                    line = Some((i, LineKind::Command));
                }
            } else if rules.sqlplus && blank && !has_code && !in_block && is_sqlplus(c, i) {
                line = Some((i, LineKind::Command));
            }
        }
        if rules.psql && ch == '\\' && line.is_none() {
            if at(c, i + 1) == '.' && blank {
                return None;
            }
            line = Some((i, if blank { LineKind::Command } else { LineKind::Inline }));
        }
        if let Some((start, kind)) = line {
            push(&mut parts, from, start, None);
            let mut end = line_end(c, i);
            // SQL*Plus 명령은 `-` 로 끝나면 다음 줄로 이어진다
            while rules.sqlplus && kind == LineKind::Command && end < c.len() && trim_end(&c[start..end]).ends_with(&['-']) {
                end = line_end(c, end + 1);
            }
            let text = trim_end(&c[start..end]);
            let lead = text.len() - trim_start(text).len();
            parts.push(Part::Line { from: start + lead, to: start + text.len(), kind });
            (i, from, line_start) = (end, end, end);
            // `DELIMITER` 줄은 문장을 끝내지만, psql 명령(`\echo`)은 문장 가운데에도 올 수 있다. 어느 쪽이든 따로 포맷팅한다
            (has_code, in_block) = (false, false);
            (blank, clean) = (false, false);
            continue;
        }
        if let Some(d) = delimiter.as_deref().filter(|d| starts(c, i, d)) {
            let body = trim_end(&c[from..i]);
            let gap = &c[from + body.len()..i];
            let gap = if trim_start(body).is_empty() || gap.is_empty() {
                ""
            } else if gap.contains(&'\n') {
                "\n"
            } else {
                " "
            };
            let len = d.chars().count();
            let d = d.to_string();
            push(&mut parts, from, i, Some((gap, d)));
            i += len;
            from = i;
            (blank, clean) = (false, false);
            continue;
        }
        let t = next(c, i, rules.db)?;
        i = t.end;
        match t.kind {
            Kind::Space => {
                if ch == '\n' {
                    line_start = i;
                    (blank, clean) = (true, true);
                }
            }
            Kind::LineComment | Kind::BlockComment => {
                blank = false;
                clean &= !c[t.start..t.end].contains(&'\n');
            }
            Kind::Code => {
                (blank, clean) = (false, false);
                if ch == ';' {
                    has_code = false;
                } else if !has_code {
                    has_code = true;
                    in_block |= rules.sqlplus && is_plsql(c, t.start);
                }
            }
        }
    }
    push(&mut parts, from, c.len(), None);
    Some(parts)
}

/// 포맷 전후가 같은 스크립트인지: 문장이 아닌 줄이 같은 자리에 그대로 있고, 그 사이 문장들의 토큰이 같다
pub(crate) fn same_script(before: &[char], parts: &[Part], after: &str, rules: Rules, mode: FormatMode) -> bool {
    let after: Vec<char> = after.chars().collect();
    let Some(out) = split(&after, rules) else { return false };
    out.len() == parts.len()
        && parts.iter().zip(&out).all(|(p, o)| {
            let ((a, b), (x, y)) = (p.range(), o.range());
            match (p, o) {
                (Part::Code { delimiter: d, .. }, Part::Code { delimiter: e, .. }) => {
                    d.as_ref().map(|d| &d.1) == e.as_ref().map(|e| &e.1) && same_tokens(&before[a..b], &after[x..y], rules.db, mode)
                }
                (Part::Line { kind, .. }, Part::Line { kind: k, .. }) => kind == k && before[a..b] == after[x..y],
                _ => false,
            }
        })
}

/// `part` 바로 앞에 빈 줄이 있는지
pub(crate) fn blank_line_before(c: &[char], part: &Part) -> bool {
    c[..part.range().0].iter().rev().take_while(|ch| ch.is_whitespace()).filter(|ch| **ch == '\n').count() > 1
}
