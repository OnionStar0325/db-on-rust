//! SQL 포맷터.
//!
//! 규칙 요약:
//! - 키워드·테이블·컬럼·함수명은 대문자. 문자열·인용 식별자·바인드 변수·주석은 원문 유지.
//!   이름의 대소문자를 구분하는 DB(MySQL, SQL Server)의 이름은 원문 유지 ([`names`]).
//! - 절(SELECT, FROM, JOIN, WHERE, GROUP BY, ORDER BY …)은 새 줄에서 시작.
//! - SELECT 목록 등은 한 줄에 한 항목, 둘째 항목부터 앞에 `, `를 두고 첫 항목 시작 열에 맞춤.
//! - 테이블 별칭의 AS는 생략, 결과 컬럼 별칭에는 AS를 붙임.
//! - JOIN 조건은 `ON` 다음 `AND`, WHERE 조건은 첫 줄 다음 `AND`로 오른쪽 정렬.
//! - 긴 함수식·조건·CASE·`||` 연결은 의미 단위로 줄을 나눔.
//! - 절 키워드는 첫 단어의 오른쪽 끝을 맞춘다(river). `SELECT` / `  FROM` / ` WHERE` / `   AND` / ` GROUP BY`.
//! - 블록 주석(`/* … */`)은 이웃 토큰에 붙였다가 포맷팅 뒤 그 토큰 옆에 다시 쓴다.
//! - SELECT/INSERT/UPDATE/DELETE/WITH 이외의 문장은 공백을 그대로 두고 대소문자만 정리.
//!
//! `GO` 처럼 문장이 아닌 줄은 그대로 두고 그 사이의 문장들만 정리한다 ([`scan::split`]). 결과의 토큰이 원문과 하나라도
//! 다르면 원문을 돌려준다 ([`scan`]). 끝나지 않았거나 잘못된 SQL 에서도 글이 사라지지 않게 하는 안전장치다.
//!
//! 토큰화는 sqlparser 의 방언별 `Tokenizer`가 맡는다. [`FormatMode::Ast`]는 각 문장을
//! sqlparser 로 구문 분석해 AST 로 다시 출력(정규화)한 뒤 같은 레이아웃 규칙으로 줄을 나눈다.

mod comments;
mod lexer;
mod names;
#[doc(hidden)]
pub mod scan;

pub use names::keeps_name_case;

use db_core::DatabaseKind;
use lexer::{Kind, Token};
use sqlparser::dialect::{Dialect, GenericDialect, SQLiteDialect};
use scan::{LineKind, Part, Rules};
use sqlparser::parser::Parser;

/// 포맷팅 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatMode {
    /// 원문 토큰(주석 포함)을 유지한 채 줄 배치만 바꾼다.
    #[default]
    Layout,
    /// 문장을 구문 분석해 AST 로 다시 출력한 뒤 줄을 나눈다. 키워드·공백·연산자 표기가 정규화된다.
    /// 블록 주석은 원래 이웃 토큰 옆에 다시 넣는다. 구문 분석에 실패하거나 줄 주석이 있는 문장은 `Layout`으로 처리한다.
    Ast,
}

#[derive(Debug, Clone)]
pub struct FormatterConfig {
    pub uppercase_keywords: bool,
    /// 이어지는 줄·CTE 본문·CASE 분기·INSERT 목록의 들여쓰기 폭.
    pub indent_spaces: usize,
    pub lines_between_queries: usize,
    /// 이 폭을 넘는 식은 의미 단위로 줄을 나눈다.
    pub max_line_width: usize,
    pub mode: FormatMode,
}

impl Default for FormatterConfig {
    fn default() -> Self {
        Self {
            uppercase_keywords: true,
            indent_spaces: 4,
            lines_between_queries: 2,
            max_line_width: 80,
            mode: FormatMode::Layout,
        }
    }
}

pub struct SqlFormatter {
    config: FormatterConfig,
}

impl SqlFormatter {
    pub fn new(config: FormatterConfig) -> Self {
        Self { config }
    }

    /// 범용 방언과 설정의 모드로 포맷팅한다.
    pub fn format(&self, sql: &str) -> String {
        self.format_with(sql, &GenericDialect {}, self.config.mode)
    }

    /// 지정한 방언·모드로 포맷팅한다. 토큰화할 수 없거나(닫히지 않은 문자열 등) 토큰이 달라지는 SQL 은 그대로 돌려준다.
    pub fn format_with(&self, sql: &str, dialect: &dyn Dialect, mode: FormatMode) -> String {
        self.format_as(sql, sql, dialect, mode)
    }

    /// `plain` 으로 토큰을 나눠 `sql` 을 포맷팅한다. `plain` 은 `sql` 과 글자 수와 줄이 같고, sqlparser 가 모르는
    /// 리터럴(Oracle 의 `q'[It's]'`)만 보통 문자열로 바꾼 것이다. 결과에는 `sql` 의 글자가 그대로 나온다.
    pub fn format_as(&self, sql: &str, plain: &str, dialect: &dyn Dialect, mode: FormatMode) -> String {
        self.format_for(sql, plain, dialect, mode, &[])
    }

    /// [`Self::format_as`] 와 같고, 문장을 실행할 DB(`targets`) 가운데 MySQL 이나 SQL Server 가 있으면 이름을 쓴 그대로 둔다.
    /// `GO` 나 Oracle 의 `/` 처럼 문장이 아닌 줄도 `targets` 를 보고 정한다.
    pub fn format_for(&self, sql: &str, plain: &str, dialect: &dyn Dialect, mode: FormatMode, targets: &[DatabaseKind]) -> String {
        self.try_format(sql, plain, dialect, mode, targets)
            .or_else(|| (mode == FormatMode::Ast).then(|| self.try_format(sql, plain, dialect, FormatMode::Layout, targets)).flatten())
            .unwrap_or_else(|| sql.to_string())
    }

    /// 포맷팅한 결과. 토큰으로 나눌 수 없거나 결과의 토큰이 원문과 다르면 `None` (포맷터의 잘못이 원문 뒤에 가려지지 않게 시험에서도 쓴다)
    #[doc(hidden)]
    pub fn try_format(&self, sql: &str, plain: &str, dialect: &dyn Dialect, mode: FormatMode, targets: &[DatabaseKind]) -> Option<String> {
        let rules = Rules::new(dialect, targets);
        let chars: Vec<char> = sql.chars().collect();
        let plain: Vec<char> = plain.chars().collect();
        if plain.len() != chars.len() {
            return None;
        }
        let parts = scan::split(&chars, rules)?;
        let gap = "\n".repeat(self.config.lines_between_queries.max(1));
        let mut out = String::new();
        for (k, part) in parts.iter().enumerate() {
            let (from, to) = part.range();
            let text: String = chars[from..to].iter().collect();
            if k > 0 {
                let prev = &parts[k - 1];
                out.push_str(match (prev, part) {
                    (_, Part::Line { kind: LineKind::Inline, .. }) => " ",
                    (_, Part::Line { kind: LineKind::End, .. }) => "\n",
                    (Part::Code { .. } | Part::Line { kind: LineKind::End, .. }, Part::Code { .. }) => &gap,
                    _ if scan::blank_line_before(&chars, part) => "\n\n",
                    _ => "\n",
                });
            }
            match part {
                Part::Line { .. } => out.push_str(&text),
                Part::Code { delimiter, .. } => {
                    let plain: String = plain[from..to].iter().collect();
                    out.push_str(&self.format_code(&text, &plain, dialect, mode, targets)?);
                    if let Some((space, d)) = delimiter {
                        out.push_str(space);
                        out.push_str(d);
                    }
                }
            }
        }
        scan::same_script(&chars, &parts, &out, rules, mode).then_some(out)
    }

    /// 문장이 아닌 줄이 없는 SQL 을 포맷팅한다. 토큰으로 나눌 수 없으면 `None`
    fn format_code(&self, sql: &str, plain: &str, dialect: &dyn Dialect, mode: FormatMode, targets: &[DatabaseKind]) -> Option<String> {
        let f = Fmt { cfg: &self.config, dml_alias_as: dialect.is::<SQLiteDialect>() };
        let mut tokens = lexer::tokenize_as(sql, plain, dialect)?;
        names::mark(&mut tokens, targets);
        let nodes = build_tree(comments::attach(tokens));
        let mut parts: Vec<String> = Vec::new();

        for (stmt, semi) in split_statements(nodes) {
            let body_start = stmt.iter().position(|n| !is_comment(n)).unwrap_or(stmt.len());
            let mut lines: Vec<String> = stmt[..body_start]
                .iter()
                .filter_map(|n| match n {
                    Node::Tok(t) => Some(t.text.clone()),
                    Node::Group(_) => None,
                })
                .collect();
            let body = &stmt[body_start..];
            if !body.is_empty() {
                let canonical = match mode {
                    FormatMode::Ast => canonical_body(body, dialect),
                    FormatMode::Layout => None,
                };
                let mut b = match &canonical {
                    Some(c) => f.statement(c),
                    None => f.statement(body),
                };
                let body = canonical.as_deref().unwrap_or(body);
                if semi {
                    if matches!(body.last(), Some(Node::Tok(t)) if t.kind == Kind::LineComment) {
                        b.push(";".into());
                    } else if let Some(last) = b.last_mut() {
                        last.push(';');
                    }
                }
                lines.extend(b);
            } else if semi {
                // 빈 문장의 `;`
                let comment = stmt.last().map(|n| ends_in_comment(std::slice::from_ref(n)));
                match (comment, lines.last_mut(), parts.last_mut()) {
                    (Some(false), Some(last), _) => last.push(';'),
                    (None, _, Some(last)) => last.push(';'),
                    _ => lines.push(";".into()),
                }
            }
            if lines.is_empty() {
                continue;
            }
            let text: Vec<String> = lines.iter().map(|l| l.trim_end().to_string()).collect();
            parts.push(text.join("
"));
        }

        // 닫히지 않은 괄호는 닫는 줄이 비어 있다
        Some(parts.join(&"\n".repeat(self.config.lines_between_queries.max(1))).trim_end().to_string())
    }
}

// ───────────────────────────── AST 정규화 ─────────────────────────────

/// 문장 하나를 sqlparser 로 구문 분석해 AST 출력으로 바꾼 토큰 트리.
/// 주석이 있거나, 문장이 하나로 분석되지 않거나, 다시 토큰화할 수 없으면 `None`.
fn canonical_body(body: &[Node], dialect: &dyn Dialect) -> Option<Vec<Node>> {
    if contains_comment(body) {
        return None;
    }
    // sqlparser 가 모르는 바인드 변수는 자리표시자로 바꿔 분석하고 출력 뒤 되돌린다
    let mut binds: Vec<String> = Vec::new();
    let mut src = String::new();
    write_nodes(body, &mut src, &mut binds);
    let statements = Parser::parse_sql(dialect, &src).ok()?;
    let [stmt] = statements.as_slice() else { return None };
    let printed = stmt.to_string();
    let mut tokens = lexer::tokenize(&printed, dialect)?;
    for t in &mut tokens {
        if let Some(n) = t.text.strip_prefix(BIND_MARK).and_then(|n| n.parse::<usize>().ok()) {
            t.text = binds.get(n)?.clone();
            t.kind = Kind::Bind;
        }
    }
    if tokens.iter().any(|t| t.text.starts_with(BIND_MARK)) {
        return None;
    }
    // 원문 토큰에 붙어 있던 블록 주석을 다시 출력한 토큰으로 옮긴다
    let mut orig: Vec<&Token> = Vec::new();
    flatten(body, &mut orig);
    if !same_tokens(&orig, &tokens) {
        return None;
    }
    copy_names(&orig, &mut tokens);
    comments::transfer(&orig, &mut tokens)?;
    Some(build_tree(tokens))
}

/// 생략할 수 있어서 AST 출력에서 생기거나 없어질 수 있는 키워드
fn optional(t: &Token) -> bool {
    t.kind == Kind::Word && ["AS", "INNER", "OUTER"].iter().any(|w| t.text.eq_ignore_ascii_case(w))
}

/// 이름으로 정한 단어를 원문 글자로 되돌린다. [`same_tokens`] 로 확인한 두 토큰열은 [`optional`] 을 빼면 차례가 같다.
fn copy_names(orig: &[&Token], printed: &mut [Token]) {
    for (o, p) in orig.iter().filter(|t| !optional(t)).zip(printed.iter_mut().filter(|t| !optional(t))) {
        if o.keep {
            p.text = o.text.clone();
            p.keep = true;
        }
    }
}

/// AST 출력이 원문과 같은 토큰인지. sqlparser 는 `0xFF` 를 `X'FF'` 로, `'it\'s'` 를 `'it''s'` 로 쓰는 등 그 DB 에서 뜻이 다르거나
/// 없는 표기로 바꾸기도 하므로, 정규화로 인정하는 것(대소문자, `!=`, 생략할 수 있는 키워드) 말고 다른 것이 있으면 쓰지 않는다.
fn same_tokens(orig: &[&Token], printed: &[Token]) -> bool {
    fn key(t: &Token) -> Option<String> {
        let upper = t.text.to_uppercase();
        match t.kind {
            Kind::Word => (!optional(t)).then_some(upper),
            Kind::Op if t.text == "!=" => Some("<>".into()),
            _ => Some(t.text.clone()),
        }
    }
    orig.iter().filter_map(|t| key(t)).eq(printed.iter().filter_map(key))
}

fn flatten<'a>(nodes: &'a [Node], out: &mut Vec<&'a Token>) {
    for n in nodes {
        match n {
            Node::Tok(t) => out.push(t),
            Node::Group(g) => {
                out.push(&g.open);
                flatten(&g.children, out);
                if let Some(c) = &g.close {
                    out.push(c);
                }
            }
        }
    }
}

const BIND_MARK: &str = ":__omd_bind_";

fn contains_comment(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Tok(_) => is_comment(n),
        Node::Group(g) => contains_comment(&g.children),
    })
}

fn write_nodes(nodes: &[Node], out: &mut String, binds: &mut Vec<String>) {
    for n in nodes {
        match n {
            Node::Tok(t) => write_tok(t, out, binds),
            Node::Group(g) => {
                write_tok(&g.open, out, binds);
                write_nodes(&g.children, out, binds);
                if let Some(c) = &g.close {
                    write_tok(c, out, binds);
                }
            }
        }
    }
}

fn write_tok(t: &Token, out: &mut String, binds: &mut Vec<String>) {
    out.push_str(if t.ws.is_empty() { "" } else { " " });
    // `?`·`$1`·`:name` 은 sqlparser 가 자리표시자로 이해하지만, 나머지 형태는 바꿔 넣는다
    let plain = t.text == "?"
        || t.text.strip_prefix('$').is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()))
        || t.text.strip_prefix(':').is_some_and(|r| r.chars().all(|c| c.is_alphanumeric() || c == '_'));
    // q 따옴표(`q'[...]'`)는 sqlparser 가 `q` 와 문자열로 나눠 읽는다
    // `0.1f` 도 `0.1` 과 별칭 `f` 로 나눠 읽는다
    let q_quote = t.kind == Kind::Str && t.text.trim_start_matches(['n', 'N']).starts_with(['q', 'Q']);
    if (t.kind == Kind::Bind && !plain) || q_quote || t.merged {
        out.push_str(&format!("{BIND_MARK}{}", binds.len()));
        binds.push(t.text.clone());
    } else {
        out.push_str(&t.text);
    }
}

// ───────────────────────────── 토큰 트리 ─────────────────────────────

#[derive(Debug, Clone)]
enum Node {
    Tok(Token),
    Group(Group),
}

#[derive(Debug, Clone)]
struct Group {
    open: Token,
    children: Vec<Node>,
    close: Option<Token>,
}

fn build_tree(tokens: Vec<Token>) -> Vec<Node> {
    let mut stack: Vec<(Token, Vec<Node>)> = Vec::new();
    let mut cur: Vec<Node> = Vec::new();
    for t in tokens {
        match t.kind {
            Kind::LParen => stack.push((t, std::mem::take(&mut cur))),
            Kind::RParen => {
                if let Some((open, parent)) = stack.pop() {
                    let children = std::mem::replace(&mut cur, parent);
                    cur.push(Node::Group(Group { open, children, close: Some(t) }));
                } else {
                    cur.push(Node::Tok(t));
                }
            }
            _ => cur.push(Node::Tok(t)),
        }
    }
    while let Some((open, parent)) = stack.pop() {
        let children = std::mem::replace(&mut cur, parent);
        cur.push(Node::Group(Group { open, children, close: None }));
    }
    cur
}

fn split_statements(nodes: Vec<Node>) -> Vec<(Vec<Node>, bool)> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for n in nodes {
        if matches!(&n, Node::Tok(t) if t.kind == Kind::Semi) {
            out.push((std::mem::take(&mut cur), true));
        } else {
            cur.push(n);
        }
    }
    if !cur.is_empty() {
        out.push((cur, false));
    }
    out
}

fn word_upper(n: &Node) -> Option<String> {
    match n {
        Node::Tok(t) if t.kind == Kind::Word => Some(t.text.to_uppercase()),
        _ => None,
    }
}

fn is_word(n: &Node, w: &str) -> bool {
    matches!(n, Node::Tok(t) if t.kind == Kind::Word && t.text.eq_ignore_ascii_case(w))
}

fn is_comment(n: &Node) -> bool {
    matches!(n, Node::Tok(t) if matches!(t.kind, Kind::LineComment | Kind::BlockComment))
}

/// 줄 주석으로 끝나는지. 뒤에 이어 쓰면 주석에 먹히므로 줄을 바꿔야 한다.
fn ends_in_comment(nodes: &[Node]) -> bool {
    matches!(nodes.last(), Some(Node::Tok(t)) if t.kind == Kind::LineComment)
}

fn is_query(nodes: &[Node]) -> bool {
    nodes
        .iter()
        .find(|n| !is_comment(n))
        .is_some_and(|n| is_word(n, "SELECT") || is_word(n, "WITH"))
}

/// 최상위 쉼표로 나눈다. 대괄호 안(`array[1, 2]`)은 나누지 않는다.
fn split_commas(nodes: &[Node]) -> Vec<Vec<Node>> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let mut out = vec![Vec::new()];
    let mut depth = 0usize;
    for n in nodes {
        if let Node::Tok(t) = n {
            match (t.kind, t.text.as_str()) {
                (Kind::Op, "[") => depth += 1,
                (Kind::Op, "]") => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth == 0 && matches!(n, Node::Tok(t) if t.kind == Kind::Comma) {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push(n.clone());
        }
    }
    out
}

/// CASE … END 내부를 제외한 최상위 연산자 `op`으로 나눈다.
fn split_on_op(nodes: &[Node], op: &str) -> Vec<Vec<Node>> {
    let mut out = vec![Vec::new()];
    let mut depth = 0usize;
    for n in nodes {
        if is_word(n, "CASE") {
            depth += 1;
        } else if is_word(n, "END") {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && matches!(n, Node::Tok(t) if t.kind == Kind::Op && t.text == op) {
            out.push(Vec::new());
            continue;
        }
        out.last_mut().unwrap().push(n.clone());
    }
    out
}

/// `split_on_op` 이 둘 이상으로 나누는지. CASE 안에만 있는 연산자는 세지 않는다 (나눠도 그대로여서 끝없이 되풀이된다)
fn has_top_op(nodes: &[Node], op: &str) -> bool {
    split_on_op(nodes, op).len() > 1
}

/// nodes[i]의 CASE와 짝이 맞는 END 위치.
fn case_end(nodes: &[Node], i: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, n) in nodes.iter().enumerate().skip(i) {
        if is_word(n, "CASE") {
            depth += 1;
        } else if is_word(n, "END") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

/// 서브쿼리나 WHEN이 2개 이상인 CASE가 있으면 무조건 여러 줄로 쓴다.
fn needs_break(nodes: &[Node]) -> bool {
    let mut stack: Vec<usize> = Vec::new();
    for n in nodes {
        match n {
            Node::Group(g) => {
                if is_query(&g.children) || needs_break(&g.children) {
                    return true;
                }
            }
            Node::Tok(_) => {
                if is_word(n, "CASE") {
                    stack.push(0);
                } else if is_word(n, "WHEN") {
                    if let Some(c) = stack.last_mut() {
                        *c += 1;
                        if *c >= 2 {
                            return true;
                        }
                    }
                } else if is_word(n, "END") {
                    stack.pop();
                }
            }
        }
    }
    false
}

/// 테이블 참조의 `AS alias`에서 AS를 뺀다.
fn strip_as(nodes: &[Node]) -> Vec<Node> {
    let mut v = nodes.to_vec();
    if let Some(k) = (1..v.len()).rev().find(|&k| is_word(&v[k], "AS")) {
        let alias_next = match v.get(k + 1) {
            Some(Node::Tok(t)) => (t.kind == Kind::Word && !t.text.eq_ignore_ascii_case("OF")) || t.kind == Kind::Quoted,
            _ => false,
        };
        let commented = matches!(&v[k], Node::Tok(t) if comments::has_comments(t));
        if alias_next && !commented {
            v.remove(k);
        }
    }
    v
}

/// 결과 컬럼 별칭 앞에 AS가 없으면 붙인다.
fn add_as(item: &[Node]) -> Vec<Node> {
    let n = item.len();
    if n < 2 || item.iter().any(|x| is_comment(x) || is_word(x, "AS")) {
        return item.to_vec();
    }
    let Node::Tok(last) = &item[n - 1] else {
        return item.to_vec();
    };
    let last_ok = !last.ws.is_empty()
        && match last.kind {
            Kind::Word => !RESERVED.contains(&last.text.to_uppercase().as_str()) && !continues_expr(item),
            Kind::Quoted => true,
            _ => false,
        };
    let prev_ok = match &item[n - 2] {
        // PostgreSQL `a operator(pg_catalog.+) b`
        Node::Group(_) => !(n >= 3 && is_word(&item[n - 3], "OPERATOR")),
        Node::Tok(p) => match p.kind {
            Kind::Quoted | Kind::Str | Kind::Num | Kind::Bind => true,
            Kind::Word => {
                let u = p.text.to_uppercase();
                matches!(u.as_str(), "END" | "NULL" | "TRUE" | "FALSE") || !(RESERVED.contains(&u.as_str()) || WORD_OPS.contains(&u.as_str()))
            }
            _ => false,
        },
    };
    let mut v = item.to_vec();
    if last_ok && prev_ok {
        v.insert(n - 1, Node::Tok(Token { kind: Kind::Word, text: "AS".into(), ws: " ".into(), ..Default::default() }));
    }
    v
}

/// 마지막 단어가 별칭이 아니라 식의 일부인지: `a ISNULL`, `x::double precision`, `interval 1 week`.
fn continues_expr(item: &[Node]) -> bool {
    let n = item.len();
    let Some(last) = word_upper(&item[n - 1]) else { return false };
    let cast = n >= 3 && matches!(&item[n - 3], Node::Tok(t) if t.text == "::");
    match last.as_str() {
        "ISNULL" | "NOTNULL" => true,
        "PRECISION" | "VARYING" => cast,
        _ => {
            (last.contains('_') || matches!(last.as_str(), "WEEK" | "QUARTER" | "MICROSECOND"))
                && INTERVAL_UNITS.contains(&last.as_str())
                && item.iter().any(|x| is_word(x, "INTERVAL"))
        }
    }
}

/// MySQL `INTERVAL 식 단위` 의 단위 가운데 [`RESERVED`] 에 없는 것.
const INTERVAL_UNITS: &[&str] = &[
    "WEEK", "QUARTER", "MICROSECOND", "SECOND_MICROSECOND", "MINUTE_MICROSECOND", "MINUTE_SECOND", "HOUR_MICROSECOND", "HOUR_SECOND",
    "HOUR_MINUTE", "DAY_MICROSECOND", "DAY_SECOND", "DAY_MINUTE", "DAY_HOUR", "YEAR_MONTH",
];

/// 뒤에 피연산자가 오는 단어. 이 뒤의 단어는 별칭이 아니다.
const WORD_OPS: &[&str] = &[
    "DIV", "MOD", "XOR", "REGEXP", "RLIKE", "GLOB", "MATCH", "BINARY", "CONNECT_BY_ROOT", "TO", "OF", "OVERLAPS", "MULTISET", "BULK",
    "DISTINCTROW", "HIGH_PRIORITY", "SQL_SMALL_RESULT", "SQL_BIG_RESULT", "SQL_BUFFER_RESULT",
];

/// 별칭이나 단항 연산자 판단에 쓰는 예약어.
const RESERVED: &[&str] = &[
    "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "IN", "IS", "NULL", "LIKE", "ILIKE", "BETWEEN", "EXISTS", "AS",
    "ON", "USING", "JOIN", "INNER", "LEFT", "RIGHT", "FULL", "OUTER", "CROSS", "NATURAL", "GROUP", "BY", "ORDER",
    "HAVING", "LIMIT", "OFFSET", "FETCH", "FIRST", "NEXT", "ROWS", "ROW", "ONLY", "UNION", "ALL", "DISTINCT",
    "CASE", "WHEN", "THEN", "ELSE", "END", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "WITH",
    "RETURNING", "OVER", "PARTITION", "ASC", "DESC", "NULLS", "LAST", "ANY", "SOME", "LATERAL", "INTERVAL",
    "FILTER", "WITHIN", "RANGE", "PRECEDING", "FOLLOWING", "CURRENT", "UNBOUNDED", "TRUE", "FALSE", "COLLATE",
    "ESCAPE", "DAY", "MONTH", "YEAR", "HOUR", "MINUTE", "SECOND", "ZONE", "TIME", "TIMESTAMP", "DATE", "AT", "FOR",
    "PRIOR", "INTERSECT", "EXCEPT", "MINUS", "RECURSIVE", "TOP", "PERCENT", "TIES", "UNIQUE",
];

/// 뒤에 오는 `(` 앞에 공백을 두는 키워드(함수 호출이 아닌 것).
const SPACE_KW: &[&str] = &[
    "AND", "OR", "NOT", "IN", "EXISTS", "ON", "AS", "FROM", "JOIN", "WHERE", "SELECT", "VALUES", "USING", "OVER",
    "INTO", "THEN", "ELSE", "WHEN", "CASE", "BETWEEN", "IS", "LIKE", "ILIKE", "UNION", "INTERSECT", "EXCEPT", "MINUS",
    "ALL", "ANY", "SOME", "BY", "WITH", "SET", "HAVING", "LATERAL", "DISTINCT", "RETURNING", "FILTER", "WITHIN",
    "RECURSIVE", "MATERIALIZED", "APPLY", "UPDATE", "TABLE", "PIVOT", "UNPIVOT", "TOP",
];

// ───────────────────────────── 줄 조립 ─────────────────────────────

/// 직전 출력 요소 — 공백 판단용.
#[derive(Clone, Debug, PartialEq)]
enum P {
    None,
    Open,
    Close,
    Comma,
    Dot,
    Cast,
    Unary,
    Op,
    Val,
    Str,
    Quoted,
    Word(String),
    Comment,
    Semi,
}

fn space_tok(prev: &P, t: &Token) -> bool {
    if matches!(prev, P::None | P::Open | P::Dot | P::Cast) || t.glue {
        return false;
    }
    if *prev == P::Unary {
        // `- -1` 을 붙이면 주석이, `- @a` 를 붙이면 다른 연산자가 된다
        let symbol = t.text.starts_with(|c| "+-*/<>=~!@#%^&|`?".contains(c));
        return t.text.starts_with('-') || (symbol && !t.ws.is_empty() && t.kind != Kind::Quoted) || t.kind == Kind::BlockComment;
    }
    !match t.kind {
        Kind::Comma | Kind::RParen | Kind::Dot | Kind::Semi => true,
        Kind::Op => matches!(t.text.as_str(), "::" | "]" | "}"),
        Kind::Quoted => t.text.starts_with('[') && t.ws.is_empty(),
        _ => false,
    }
}

fn space_group(prev: &P) -> bool {
    match prev {
        P::None | P::Open | P::Dot | P::Cast | P::Unary | P::Quoted => false,
        P::Word(w) => SPACE_KW.contains(&w.as_str()),
        _ => true,
    }
}

fn classify(t: &Token, prev: &P) -> P {
    match t.kind {
        Kind::Word => P::Word(t.text.to_uppercase()),
        Kind::Quoted => P::Quoted,
        Kind::Str => P::Str,
        Kind::Num | Kind::Bind => P::Val,
        Kind::Comma => P::Comma,
        Kind::Dot => P::Dot,
        Kind::Semi => P::Semi,
        Kind::LParen => P::Open,
        Kind::RParen => P::Close,
        Kind::LineComment | Kind::BlockComment => P::Comment,
        Kind::Op => {
            let unary_ctx = matches!(prev, P::None | P::Open | P::Comma | P::Op | P::Unary | P::Cast)
                || matches!(prev, P::Word(w) if RESERVED.contains(&w.as_str()));
            if t.text == "::" {
                P::Cast
            } else if matches!(t.text.as_str(), "[" | "{") {
                P::Open
            } else if matches!(t.text.as_str(), "]" | "}") {
                P::Close
            } else if matches!(t.text.as_str(), "-" | "+" | "~") && unary_ctx {
                P::Unary
            } else {
                P::Op
            }
        }
    }
}

/// 토큰 사이의 원문 공백을 쓴다
fn push_ws(ws: &str, out: &mut String) {
    out.extend(ws.chars().filter(|c| *c != '\r'));
}

fn width(s: &str) -> usize {
    s.rsplit('\n').next().unwrap_or("").chars().count()
}

fn pad(n: usize) -> String {
    " ".repeat(n)
}

/// 블록 주석을 뺀 머리글 폭 — 목록 항목 정렬 기준. 앞 공백은 센다.
fn keyword_width(header: &str) -> usize {
    let lead = header.chars().take_while(|c| *c == ' ').count();
    let mut rest = header.trim_start().to_string();
    while let Some(a) = rest.find("/*") {
        let b = rest[a..].find("*/").map_or(rest.len(), |b| a + b + 2);
        rest.replace_range(a..b, "");
    }
    lead + width(&rest.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// `prefix`를 붙인 첫 줄 뒤로, 나머지 줄을 prefix 폭만큼 들여 붙인다.
fn push_block(lines: &mut Vec<String>, prefix: &str, block: Vec<String>) {
    let w = width(prefix);
    let mut it = block.into_iter();
    lines.push(format!("{prefix}{}", it.next().unwrap_or_default()));
    for l in it {
        lines.push(format!("{}{l}", pad(w)));
    }
}

/// 여러 줄 출력 버퍼. 줄은 `col` 기준 상대 위치로 저장한다.
struct Out {
    lines: Vec<String>,
    col: usize,
    prev: P,
    /// 줄 주석 뒤 다음 출력 전에 넣을 줄바꿈 들여쓰기.
    nl: Option<usize>,
}

impl Out {
    fn new(col: usize) -> Self {
        Self { lines: vec![String::new()], col, prev: P::None, nl: None }
    }

    fn last(&self) -> &String {
        self.lines.last().unwrap()
    }

    fn abs(&self) -> usize {
        self.col + width(self.last())
    }

    fn line_indent(&self) -> usize {
        self.last().chars().take_while(|c| *c == ' ').count()
    }

    /// 다음 출력이 시작될 절대 열.
    fn start_col(&self, space: bool) -> usize {
        if let Some(ind) = self.nl {
            return self.col + ind;
        }
        self.abs() + usize::from(space && !self.last().trim().is_empty())
    }

    fn newline(&mut self, rel: usize) {
        self.nl = None;
        self.lines.push(pad(rel));
    }

    fn put(&mut self, s: &str, space: bool) {
        if s.is_empty() {
            return;
        }
        if let Some(ind) = self.nl.take() {
            self.lines.push(pad(ind));
        }
        let last = self.lines.last_mut().unwrap();
        if space && !last.trim().is_empty() {
            last.push(' ');
        }
        last.push_str(s);
    }

    /// 방금 쓴 `nodes` 가 줄 주석으로 끝났으면 다음 출력 전에 줄을 바꾼다.
    fn break_after_comment(&mut self, nodes: &[Node]) {
        if ends_in_comment(nodes) {
            self.nl = Some(self.line_indent());
        }
    }

    fn block(&mut self, b: Vec<String>, space: bool) {
        let mut it = b.into_iter();
        let first = it.next().unwrap_or_default();
        self.put(&first, space);
        let p = width(self.last()).saturating_sub(width(&first));
        for l in it {
            self.lines.push(format!("{}{l}", pad(p)));
        }
    }
}

struct Clause {
    key: String,
    /// 절 키워드 (첫 토큰 앞 주석은 `above`로 뺐다).
    header: String,
    /// 첫 키워드 단어 폭 — 오른쪽 정렬 기준.
    first_w: usize,
    /// 절 앞에 따로 줄로 쓸 주석.
    above: Vec<String>,
    start: usize,
    end: usize,
}

struct Fmt<'a> {
    cfg: &'a FormatterConfig,
    /// UPDATE·DELETE 의 테이블 별칭에 AS 를 꼭 써야 한다 (SQLite).
    dml_alias_as: bool,
}

impl Fmt<'_> {
    fn ind(&self) -> usize {
        self.cfg.indent_spaces.max(2)
    }

    fn max(&self) -> usize {
        self.cfg.max_line_width
    }

    /// 토큰 본문 (붙은 주석 제외).
    fn core(&self, t: &Token) -> String {
        if t.kind == Kind::Word && self.cfg.uppercase_keywords && !t.keep {
            t.text.to_uppercase()
        } else {
            t.text.clone()
        }
    }

    /// 토큰 본문과 붙은 블록 주석.
    fn text(&self, t: &Token) -> String {
        let mut s = String::new();
        for (_, c) in &t.lead {
            s.push_str(c);
            s.push(' ');
        }
        s.push_str(&self.core(t));
        self.push_trail(t, &mut s);
        s
    }

    /// 닫는 괄호와 그 뒤에 붙은 블록 주석. 닫히지 않은 괄호면 빈 문자열.
    fn close_text(&self, g: &Group) -> String {
        g.close.as_ref().map_or(String::new(), |c| {
            let mut s = ")".to_string();
            self.push_trail(c, &mut s);
            s
        })
    }

    fn push_trail(&self, t: &Token, s: &mut String) {
        for (_, c) in &t.trail {
            s.push(' ');
            s.push_str(c);
        }
    }

    // ── 문장 / 절 ──

    fn statement(&self, body: &[Node]) -> Vec<String> {
        match self.clauses(body) {
            Some(cs) => self.render(body, &cs, 0),
            None => {
                let mut s = String::new();
                self.raw(body, &mut s);
                vec![s.trim_start().to_string()]
            }
        }
    }

    /// 원문 공백을 유지한 채 대소문자만 정리. 줄바꿈은 다른 문장처럼 `\n` 으로 맞춘다.
    fn raw(&self, nodes: &[Node], out: &mut String) {
        for n in nodes {
            match n {
                Node::Tok(t) => {
                    for (ws, c) in &t.lead {
                        push_ws(ws, out);
                        out.push_str(c);
                    }
                    push_ws(&t.ws, out);
                    out.push_str(&self.core(t));
                    for (ws, c) in &t.trail {
                        push_ws(ws, out);
                        out.push_str(c);
                    }
                }
                Node::Group(g) => {
                    push_ws(&g.open.ws, out);
                    out.push('(');
                    self.raw(&g.children, out);
                    if let Some(c) = &g.close {
                        push_ws(&c.ws, out);
                        out.push(')');
                        for (ws, cm) in &c.trail {
                            push_ws(ws, out);
                            out.push_str(cm);
                        }
                    }
                }
            }
        }
    }

    fn query(&self, nodes: &[Node], base: usize) -> Vec<String> {
        match self.clauses(nodes) {
            Some(cs) => self.render(nodes, &cs, base),
            None => vec![self.inline(nodes)],
        }
    }

    fn clauses(&self, nodes: &[Node]) -> Option<Vec<Clause>> {
        let first = word_upper(nodes.first()?)?;
        if !matches!(first.as_str(), "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE") {
            return None;
        }
        let mut out: Vec<Clause> = Vec::new();
        let mut i = 0;
        while i < nodes.len() {
            let prev_key = out.last().map(|c| c.key.clone());
            if let Some((len, key)) = match_clause(nodes, i, prev_key.as_deref(), &first) {
                if let Some(last) = out.last_mut() {
                    last.end = i;
                }
                let mut above = Vec::new();
                let mut first_w = 0;
                let header = nodes[i..i + len]
                    .iter()
                    .enumerate()
                    .filter_map(|(k, n)| match n {
                        Node::Tok(t) if k == 0 => {
                            above.extend(t.lead.iter().map(|(_, c)| c.clone()));
                            let mut s = self.core(t);
                            first_w = width(&s);
                            self.push_trail(t, &mut s);
                            Some(s)
                        }
                        Node::Tok(t) => Some(self.text(t)),
                        Node::Group(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push(Clause { key, header, first_w, above, start: i + len, end: nodes.len() });
                i += len;
            } else {
                if out.is_empty() {
                    return None;
                }
                i += 1;
            }
        }
        Some(out)
    }

    fn render(&self, nodes: &[Node], cs: &[Clause], base: usize) -> Vec<String> {
        // 절 키워드 첫 단어의 오른쪽 끝을 맞출 열. WITH 와 집합 연산자(INTERSECT 등)는 기준에서 뺀다.
        let river = cs
            .iter()
            .filter(|c| !matches!(c.key.as_str(), "WITH" | "SETOP"))
            .map(|c| c.first_w)
            .max()
            .unwrap_or(0);
        let mut lines = Vec::new();
        for c in cs {
            let body = &nodes[c.start..c.end];
            let indent = if c.key == "WITH" { 0 } else { river.saturating_sub(c.first_w) };
            lines.extend(c.above.iter().map(|a| format!("{}{a}", pad(indent))));
            let padded = format!("{}{}", pad(indent), c.header);
            let h = padded.as_str();
            let new = match c.key.as_str() {
                "WITH" => self.with_clause(h, body, base),
                "SELECT" => self.select_clause(h, body, base),
                "FROM" => {
                    let items: Vec<Vec<Node>> = split_commas(body).iter().map(|i| strip_as(i)).collect();
                    self.list(h, &items, base)
                }
                "JOIN" => self.join_clause(h, body, base, river),
                "WHERE" | "HAVING" | "START WITH" | "CONNECT BY" => self.conditions(h, river, body, base),
                "GROUP BY" | "ORDER BY" | "SET" | "RETURNING" | "ON DUPLICATE KEY UPDATE" => {
                    self.list(h, &split_commas(body), base)
                }
                "INSERT" | "INSERT INTO" => self.insert_clause(h, body, base),
                "VALUES" => self.values_clause(h, body, base),
                "UPDATE" | "DELETE" | "DELETE FROM" if !self.dml_alias_as => self.simple(h, &strip_as(body), base),
                _ => self.simple(h, body, base),
            };
            lines.extend(new);
        }
        lines
    }

    fn simple(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        if body.is_empty() {
            return vec![header.to_string()];
        }
        let prefix = format!("{header} ");
        let mut lines = Vec::new();
        push_block(&mut lines, &prefix, self.expr(body, base + width(&prefix)));
        lines
    }

    /// 머리글 다음에 첫 항목, 이후 항목은 `, `로 시작해 첫 항목 열에 맞춘다.
    fn list(&self, header: &str, items: &[Vec<Node>], base: usize) -> Vec<String> {
        if items.is_empty() {
            return vec![header.to_string()];
        }
        let col = keyword_width(header) + 1;
        let mut lines = Vec::new();
        for (k, item) in items.iter().enumerate() {
            let prefix = if k == 0 { format!("{header} ") } else { format!("{}, ", pad(col.saturating_sub(2))) };
            push_block(&mut lines, &prefix, self.expr(item, base + col));
        }
        lines
    }

    /// 첫 조건은 이미 정렬된 `head` 줄에, 이후는 AND/OR의 끝을 `end` 열에 맞춘다.
    /// AND/OR 앞에 붙은 블록 주석은 그 위 줄에 쓴다.
    fn conditions(&self, head: &str, end: usize, nodes: &[Node], base: usize) -> Vec<String> {
        if nodes.is_empty() {
            return vec![head.to_string()];
        }
        let mut lines = Vec::new();
        for (conn, seg) in self.split_conditions(nodes) {
            let prefix = match conn {
                None => format!("{head} "),
                Some(t) => {
                    let mut word = self.core(&t);
                    let indent = pad(end.saturating_sub(width(&word)));
                    lines.extend(t.lead.iter().map(|(_, c)| format!("{indent}{c}")));
                    self.push_trail(&t, &mut word);
                    format!("{indent}{word} ")
                }
            };
            push_block(&mut lines, &prefix, self.expr(&seg, base + width(&prefix)));
        }
        lines
    }

    /// 최상위 AND/OR로 나눈다. BETWEEN … AND 와 CASE 내부는 나누지 않는다.
    fn split_conditions(&self, nodes: &[Node]) -> Vec<(Option<Token>, Vec<Node>)> {
        let mut out: Vec<(Option<Token>, Vec<Node>)> = vec![(None, Vec::new())];
        let mut case_depth = 0usize;
        let mut between = false;
        for n in nodes {
            if let (Node::Tok(t), Some(u)) = (n, word_upper(n)) {
                match u.as_str() {
                    "CASE" => case_depth += 1,
                    "END" => case_depth = case_depth.saturating_sub(1),
                    "BETWEEN" if case_depth == 0 => between = true,
                    "AND" if case_depth == 0 && between => between = false,
                    "AND" | "OR" if case_depth == 0 => {
                        out.push((Some(t.clone()), Vec::new()));
                        continue;
                    }
                    _ => {}
                }
            }
            out.last_mut().unwrap().1.push(n.clone());
        }
        out
    }

    fn select_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        let mut head = header.to_string();
        let mut i = 0;
        while let Some(n) = body.get(i) {
            let u = word_upper(n).unwrap_or_default();
            if is_comment(n) && matches!(n, Node::Tok(t) if t.kind == Kind::BlockComment) {
                head = format!("{head} {}", self.inline(&body[i..=i]));
                i += 1;
            } else if matches!(u.as_str(), "DISTINCT" | "ALL" | "UNIQUE" | "SQL_CALC_FOUND_ROWS" | "SQL_NO_CACHE" | "STRAIGHT_JOIN") {
                let mut j = i + 1;
                if u == "DISTINCT" && body.get(j).is_some_and(|x| is_word(x, "ON")) && matches!(body.get(j + 1), Some(Node::Group(_))) {
                    j += 2;
                }
                head = format!("{head} {}", self.inline(&body[i..j]));
                i = j;
            } else if u == "TOP" && !matches!(body.get(i + 1), Some(x) if is_comment(x)) {
                let mut j = (i + 2).min(body.len());
                if body.get(j).is_some_and(|x| is_word(x, "PERCENT")) {
                    j += 1;
                }
                if body.get(j).is_some_and(|x| is_word(x, "WITH")) && body.get(j + 1).is_some_and(|x| is_word(x, "TIES")) {
                    j += 2;
                }
                head = format!("{head} {}", self.inline(&body[i..j]));
                i = j;
            } else {
                break;
            }
        }
        let items: Vec<Vec<Node>> = split_commas(&body[i..]).iter().map(|it| add_as(it)).collect();
        self.list(&head, &items, base)
    }

    fn join_clause(&self, header: &str, body: &[Node], base: usize, river: usize) -> Vec<String> {
        let split = body.iter().position(|n| is_word(n, "ON") || is_word(n, "USING"));
        let table = &body[..split.unwrap_or(body.len())];
        let mut lines = self.simple(header, &strip_as(table), base);
        if let Some(k) = split {
            let rest = &body[k + 1..];
            let Node::Tok(kw) = &body[k] else { unreachable!() };
            let indent = pad(river.saturating_sub(width(&self.core(kw))));
            let head = format!("{indent}{}", self.text(kw));
            if is_word(&body[k], "ON") {
                lines.extend(self.conditions(&head, river, rest, base));
            } else {
                lines.extend(self.simple(&head, rest, base));
            }
        }
        lines
    }

    fn with_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        let mut head = header.to_string();
        let mut rest = body;
        if let Some(n @ Node::Tok(t)) = body.first() {
            if is_word(n, "RECURSIVE") {
                head = format!("{head} {}", self.text(t));
                rest = &body[1..];
            }
        }
        let ind = self.ind();
        let mut lines = Vec::new();
        for (k, cte) in split_commas(rest).iter().enumerate() {
            let lead = if k == 0 { format!("{head} ") } else { ", ".to_string() };
            let gi = cte.iter().rposition(|n| matches!(n, Node::Group(_)));
            match gi.map(|g| (g, &cte[g])) {
                Some((g, Node::Group(grp))) if is_query(&grp.children) => {
                    lines.push(self.open_paren(&format!("{lead}{}", self.inline(&cte[..g])), &cte[..g]));
                    for l in self.query(&grp.children, base + ind) {
                        lines.push(format!("{}{l}", pad(ind)));
                    }
                    let tail = &cte[g + 1..];
                    let close = self.close_text(grp);
                    lines.push(if tail.is_empty() { close.to_string() } else { format!("{close} {}", self.inline(tail)) });
                }
                _ => lines.push(format!("{lead}{}", self.inline(cte))),
            }
        }
        if lines.is_empty() {
            lines.push(head);
        }
        lines
    }

    /// `head (`. `head` 가 줄 주석으로 끝나면 괄호를 다음 줄에 쓴다.
    fn open_paren(&self, head: &str, nodes: &[Node]) -> String {
        format!("{head}{}(", if ends_in_comment(nodes) { "\n" } else { " " })
    }

    fn insert_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        if let Some(Node::Group(g)) = body.last() {
            if body.len() >= 2 && !is_query(&g.children) {
                let table = &body[..body.len() - 1];
                let head = self.open_paren(&format!("{header} {}", self.inline(table)), table);
                return self.paren_list(&head, &split_commas(&g.children), &self.close_text(g), base);
            }
        }
        self.simple(header, body, base)
    }

    fn values_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for (k, row) in split_commas(body).iter().enumerate() {
            let lead = if k == 0 { header.to_string() } else { ",".to_string() };
            match row.as_slice() {
                [Node::Group(g)] => lines.extend(self.paren_list(&format!("{lead} ("), &split_commas(&g.children), &self.close_text(g), base)),
                _ => lines.extend(self.simple(&lead, row, base)),
            }
        }
        if lines.is_empty() {
            lines.push(header.to_string());
        }
        lines
    }

    /// `head`(여는 괄호까지) / 한 줄에 한 항목 / `)` — INSERT 컬럼과 VALUES 값을 줄 단위로 대응시킨다.
    fn paren_list(&self, head: &str, items: &[Vec<Node>], close: &str, base: usize) -> Vec<String> {
        if items.is_empty() {
            return vec![format!("{head}{close}")];
        }
        let ind = self.ind();
        let mut lines = vec![head.to_string()];
        for (k, item) in items.iter().enumerate() {
            let prefix = if k == 0 { pad(ind) } else { format!("{}, ", pad(ind - 2)) };
            push_block(&mut lines, &prefix, self.expr(item, base + ind));
        }
        lines.push(close.to_string());
        lines
    }

    // ── 식 ──

    fn inline(&self, nodes: &[Node]) -> String {
        let mut o = Out::new(0);
        self.walk(&mut o, nodes, false);
        o.lines.join("\n")
    }

    /// `col` 열에서 시작하는 식. 반환 줄은 `col` 기준 상대 위치.
    fn expr(&self, nodes: &[Node], col: usize) -> Vec<String> {
        let flat = self.inline(nodes);
        let fits = col + width(&flat) <= self.max();
        if fits && !flat.contains('\n') && !needs_break(nodes) {
            return vec![flat];
        }
        if !fits && has_top_op(nodes, "||") {
            return self.concat(nodes, col);
        }
        let mut o = Out::new(col);
        self.walk(&mut o, nodes, true);
        o.lines
    }

    /// 긴 문자열 연결: `||`를 이어지는 줄 앞에 둔다.
    fn concat(&self, nodes: &[Node], col: usize) -> Vec<String> {
        let mut o = Out::new(col);
        for (k, seg) in split_on_op(nodes, "||").iter().enumerate() {
            if k > 0 {
                o.newline(self.ind());
                o.put("||", false);
            }
            let sp = k > 0;
            let b = self.expr(seg, o.start_col(sp));
            o.block(b, sp);
        }
        o.lines
    }

    fn tok(&self, out: &mut Out, t: &Token) {
        let sp = space_tok(&out.prev, t);
        // PostgreSQL 은 줄이 바뀐 문자열만 이어 붙인다 (`'a'` 줄바꿈 `'b'`)
        if t.kind == Kind::Str && out.prev == P::Str && t.ws.contains('\n') {
            out.nl = Some(out.line_indent());
        }
        out.put(&self.text(t), sp);
        out.prev = classify(t, &out.prev);
        if t.kind == Kind::LineComment {
            out.nl = Some(out.line_indent());
        }
    }

    fn walk(&self, out: &mut Out, nodes: &[Node], brk: bool) {
        let mut i = 0;
        while i < nodes.len() {
            match &nodes[i] {
                Node::Tok(t) => {
                    if brk && is_word(&nodes[i], "CASE") {
                        if let Some(j) = case_end(nodes, i) {
                            let sp = space_tok(&out.prev, t);
                            let b = self.case_expr(&nodes[i..=j], out.start_col(sp));
                            out.block(b, sp);
                            out.prev = P::Word("END".into());
                            i = j + 1;
                            continue;
                        }
                    }
                    self.tok(out, t);
                }
                Node::Group(g) => {
                    if brk {
                        self.group_brk(out, g);
                    } else {
                        self.group_inline(out, g);
                    }
                }
            }
            i += 1;
        }
    }

    fn group_inline(&self, out: &mut Out, g: &Group) {
        out.put("(", space_group(&out.prev));
        out.prev = P::Open;
        self.walk(out, &g.children, false);
        out.put(&self.close_text(g), false);
        out.prev = P::Close;
    }

    fn group_brk(&self, out: &mut Out, g: &Group) {
        let sp = space_group(&out.prev);
        let close = self.close_text(g);
        let close = close.as_str();

        if is_query(&g.children) {
            out.put("(", sp);
            let b = self.query(&g.children, out.abs());
            out.block(b, false);
            out.break_after_comment(&g.children);
            out.put(close, false);
            out.prev = P::Close;
            return;
        }

        let mut probe = Out::new(0);
        probe.prev = out.prev.clone();
        self.group_inline(&mut probe, g);
        let flat = probe.lines.join("\n");
        if !needs_break(&g.children) && !flat.contains('\n') && out.start_col(sp) + width(&flat) <= self.max() {
            out.put(&flat, sp);
            out.prev = P::Close;
            return;
        }

        let is_list = match &out.prev {
            P::Word(w) => !SPACE_KW.contains(&w.as_str()) || w == "IN" || w == "VALUES",
            P::Quoted => true,
            _ => false,
        };
        out.put("(", sp);
        out.prev = P::Open;
        if is_list {
            // 함수 인자·IN 목록: 인자마다 한 줄, 쉼표는 뒤에.
            let base = out.line_indent();
            let args = split_commas(&g.children);
            let n = args.len();
            for (k, arg) in args.iter().enumerate() {
                out.newline(base + self.ind());
                let b = self.expr(arg, out.abs());
                out.block(b, false);
                out.break_after_comment(arg);
                if k + 1 < n {
                    out.put(",", false);
                }
            }
            out.newline(base);
        } else {
            // 괄호 조건식: AND/OR를 괄호 안쪽 열에 맞춘다.
            let start = out.abs() - out.col;
            for (k, (conn, seg)) in self.split_conditions(&g.children).into_iter().enumerate() {
                if let Some(t) = conn.filter(|_| k > 0) {
                    out.newline(start);
                    out.put(&self.text(&t), false);
                }
                let sp2 = k > 0;
                let b = self.expr(&seg, out.start_col(sp2));
                out.block(b, sp2);
            }
            out.break_after_comment(&g.children);
        }
        out.put(close, false);
        out.prev = P::Close;
    }

    /// CASE … END. 짧으면 한 줄, 길거나 WHEN이 둘 이상이면 구조대로 여러 줄.
    fn case_expr(&self, nodes: &[Node], col: usize) -> Vec<String> {
        let flat = self.inline(nodes);
        let inner = &nodes[1..nodes.len() - 1];
        if !flat.contains('\n') && col + width(&flat) <= self.max() && !needs_break(nodes) {
            return vec![flat];
        }
        let mut operand: Vec<Node> = Vec::new();
        let mut segs: Vec<Vec<Node>> = Vec::new();
        let mut depth = 0usize;
        for n in inner {
            if is_word(n, "CASE") {
                depth += 1;
            } else if is_word(n, "END") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && (is_word(n, "WHEN") || is_word(n, "ELSE")) {
                segs.push(Vec::new());
            }
            match segs.last_mut() {
                Some(s) => s.push(n.clone()),
                None => operand.push(n.clone()),
            }
        }
        let ind = self.ind();
        let tok_text = |n: &Node| match n {
            Node::Tok(t) => self.text(t),
            Node::Group(_) => String::new(),
        };
        let mut head = tok_text(&nodes[0]);
        if !operand.is_empty() {
            head = format!("{head} {}", self.inline(&operand));
        }
        let mut lines = vec![head];
        for seg in &segs {
            for l in self.case_branch(seg, col + ind) {
                lines.push(format!("{}{l}", pad(ind)));
            }
        }
        lines.push(tok_text(&nodes[nodes.len() - 1]));
        lines
    }

    /// `WHEN … THEN …` 한 분기. 넘치면 THEN을 다음 줄로 내린다.
    fn case_branch(&self, seg: &[Node], col: usize) -> Vec<String> {
        let flat = self.inline(seg);
        if !flat.contains('\n') && col + width(&flat) <= self.max() && !needs_break(seg) {
            return vec![flat];
        }
        let mut depth = 0usize;
        let mut then_at = None;
        for (k, n) in seg.iter().enumerate() {
            if is_word(n, "CASE") {
                depth += 1;
            } else if is_word(n, "END") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && k > 0 && is_word(n, "THEN") {
                then_at = Some(k);
                break;
            }
        }
        match then_at {
            Some(t) => {
                let ind = self.ind();
                let mut lines = self.expr(&seg[..t], col);
                for l in self.expr(&seg[t..], col + ind) {
                    lines.push(format!("{}{l}", pad(ind)));
                }
                lines
            }
            None => self.expr(seg, col),
        }
    }
}

/// nodes[i]에서 시작하는 절 키워드를 찾는다. (길이, 정규화 키)
fn match_clause(nodes: &[Node], i: usize, prev_key: Option<&str>, stmt: &str) -> Option<(usize, String)> {
    let w = |k: usize| nodes.get(i + k).and_then(word_upper);
    let w0 = w(0)?;
    // 쉼표·점·연산자 옆의 단어는 컬럼명으로 본다.
    if i > 0
        && matches!(&nodes[i - 1], Node::Tok(t)
            if matches!(t.kind, Kind::Comma | Kind::Dot) || (t.kind == Kind::Op && !matches!(t.text.as_str(), "*" | "]" | "}")))
    {
        return None;
    }
    if matches!(nodes.get(i + 1), Some(Node::Tok(t)) if matches!(t.kind, Kind::Comma | Kind::Dot)) {
        return None;
    }
    let prev_word = if i > 0 { word_upper(&nodes[i - 1]) } else { None };
    let is = |k: usize, s: &str| w(k).as_deref() == Some(s);
    let one = |key: &str| Some((1, key.to_string()));

    match w0.as_str() {
        "WITH" if i == 0 => one("WITH"),
        "SELECT" => one("SELECT"),
        "INSERT" if i == 0 => if is(1, "INTO") { Some((2, "INSERT INTO".into())) } else { one("INSERT") },
        "UPDATE" if i == 0 => one("UPDATE"),
        "DELETE" if i == 0 => if is(1, "FROM") { Some((2, "DELETE FROM".into())) } else { one("DELETE") },
        "FROM" if prev_word.as_deref() != Some("DISTINCT") => one("FROM"),
        "WHERE" | "HAVING" | "LIMIT" | "OFFSET" | "FETCH" | "RETURNING" | "SET" => one(&w0),
        "FOR" if prev_word.as_deref() != Some("VALUE") => one("FOR"),
        "INTO" if prev_key == Some("SELECT") => one("INTO"),
        "VALUES" if prev_key.is_some_and(|k| k.starts_with("INSERT")) => one("VALUES"),
        "GROUP" | "ORDER" | "CONNECT" if is(1, "BY") => Some((2, format!("{w0} BY"))),
        "START" if is(1, "WITH") => Some((2, "START WITH".into())),
        "UNION" | "INTERSECT" | "EXCEPT" | "MINUS" if prev_word.as_deref() != Some("MULTISET") => {
            let len = if is(1, "ALL") || is(1, "DISTINCT") { 2 } else { 1 };
            Some((len, "SETOP".into()))
        }
        "ON" if stmt == "INSERT" && is(1, "CONFLICT") => Some((2, "ON CONFLICT".into())),
        "ON" if stmt == "INSERT" && is(1, "DUPLICATE") && is(2, "KEY") && is(3, "UPDATE") => {
            Some((4, "ON DUPLICATE KEY UPDATE".into()))
        }
        _ => {
            let mut k = 0;
            if is(k, "NATURAL") {
                k += 1;
            }
            match w(k).as_deref() {
                Some("LEFT" | "RIGHT" | "FULL") => {
                    k += 1;
                    if is(k, "OUTER") {
                        k += 1;
                    }
                }
                Some("INNER" | "CROSS") => k += 1,
                Some("OUTER") if is(k + 1, "APPLY") => k += 1,
                _ => {}
            }
            if is(k, "JOIN") || (k > 0 && is(k, "APPLY")) {
                Some((k + 1, "JOIN".into()))
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(sql: &str) -> String {
        SqlFormatter::new(FormatterConfig::default()).format(sql)
    }

    #[test]
    fn full_select_layout() {
        let sql = "with active as (select id, name from users where status = :status) \
                   select u.id, u.name user_name, count(o.id) as order_cnt, \
                   case when sum(o.amount) > 1000 then 'VIP' when sum(o.amount) > 100 then 'GOLD' else 'NORMAL' end grade \
                   from active as u left join orders as o on o.user_id = u.id and o.deleted = 0 \
                   where u.id > :minId and u.name like 'A%' group by u.id, u.name \
                   order by order_cnt desc fetch first 1 rows only";
        let expected = "\
WITH ACTIVE AS (
    SELECT ID
         , NAME
      FROM USERS
     WHERE STATUS = :status
)
SELECT U.ID
     , U.NAME AS USER_NAME
     , COUNT(O.ID) AS ORDER_CNT
     , CASE
           WHEN SUM(O.AMOUNT) > 1000 THEN 'VIP'
           WHEN SUM(O.AMOUNT) > 100 THEN 'GOLD'
           ELSE 'NORMAL'
       END AS GRADE
  FROM ACTIVE U
  LEFT JOIN ORDERS O
    ON O.USER_ID = U.ID
   AND O.DELETED = 0
 WHERE U.ID > :minId
   AND U.NAME LIKE 'A%'
 GROUP BY U.ID
        , U.NAME
 ORDER BY ORDER_CNT DESC
 FETCH FIRST 1 ROWS ONLY";
        assert_eq!(fmt(sql), expected);
    }

    #[test]
    fn insert_columns_and_values_line_up() {
        let sql = "insert into users (id, name, created_at) values (:id, #{name}, now());";
        let expected = "\
INSERT INTO USERS (
    ID
  , NAME
  , CREATED_AT
)
VALUES (
    :id
  , #{name}
  , NOW()
);";
        assert_eq!(fmt(sql), expected);
    }

    #[test]
    fn union_all_on_own_line() {
        assert_eq!(
            fmt("select a from t1 union all select a from t2"),
            "SELECT A\n  FROM T1\n UNION ALL\nSELECT A\n  FROM T2"
        );
    }

    #[test]
    fn long_concat_puts_pipes_first() {
        let sql = "select u.first_name || ' ' || u.middle_name || ' ' || u.last_name || ' <' || u.email_address || '>' full_label from users u";
        let expected = "\
SELECT U.FIRST_NAME
           || ' '
           || U.MIDDLE_NAME
           || ' '
           || U.LAST_NAME
           || ' <'
           || U.EMAIL_ADDRESS
           || '>' AS FULL_LABEL
  FROM USERS U";
        assert_eq!(fmt(sql), expected);
    }

    /// CASE 안에만 `||` 가 있는 긴 식에서 끝없이 되풀이되어 스택이 넘쳤다
    #[test]
    fn long_case_with_concat_inside_terminates() {
        let long = "a_long_column_name || '-' || another_long_column_name";
        let out = fmt(&format!("select case when a = 1 then {long} else {long} end from t"));
        assert_eq!(
            out,
            "SELECT CASE\n           WHEN A = 1 THEN A_LONG_COLUMN_NAME || '-' || ANOTHER_LONG_COLUMN_NAME\n           ELSE A_LONG_COLUMN_NAME || '-' || ANOTHER_LONG_COLUMN_NAME\n       END\n  FROM T"
        );
    }

    #[test]
    fn long_function_args_break_with_inner_commas() {
        let sql = "select coalesce(customer_primary_email_address, customer_secondary_email_address, 'none') as email from customers";
        let expected = "\
SELECT COALESCE(
           CUSTOMER_PRIMARY_EMAIL_ADDRESS,
           CUSTOMER_SECONDARY_EMAIL_ADDRESS,
           'none'
       ) AS EMAIL
  FROM CUSTOMERS";
        assert_eq!(fmt(sql), expected);
    }

    #[test]
    fn subquery_and_paren_conditions() {
        let sql = "select * from (select id from t where a = 1) x where x.id in (select id from u) and (x.a = 1 or x.b between 1 and 2)";
        let expected = "\
SELECT *
  FROM (SELECT ID
          FROM T
         WHERE A = 1) X
 WHERE X.ID IN (SELECT ID
                  FROM U)
   AND (X.A = 1 OR X.B BETWEEN 1 AND 2)";
        assert_eq!(fmt(sql), expected);
    }

    #[test]
    fn update_and_delete() {
        assert_eq!(
            fmt("update users u set name = ?, age = $1 where id = @id"),
            "UPDATE USERS U\n   SET NAME = ?\n     , AGE = $1\n WHERE ID = @id"
        );
        assert_eq!(fmt("delete from users where id = :id"), "DELETE FROM USERS\n WHERE ID = :id");
    }

    #[test]
    fn literals_quotes_and_comments_preserved() {
        let sql = "-- Quick Query: users\nselect \"MixedCase\", 'abc''d' txt, x::int from dual;\nselect 1";
        let expected = "\
-- Quick Query: users
SELECT \"MixedCase\"
     , 'abc''d' AS TXT
     , X::INT
  FROM DUAL;

SELECT 1";
        assert_eq!(fmt(sql), expected);
    }

    #[test]
    fn unknown_statements_keep_whitespace() {
        assert_eq!(fmt("create table t (\n  id int\n)"), "CREATE TABLE T (\n  ID INT\n)");
    }

    #[test]
    fn short_case_stays_inline() {
        assert_eq!(
            fmt("select case when a > 0 then 1 else 0 end flag from t"),
            "SELECT CASE WHEN A > 0 THEN 1 ELSE 0 END AS FLAG\n  FROM T"
        );
    }

    #[test]
    fn line_comment_inside_query_keeps_following_tokens_on_new_line() {
        let out = fmt("select a -- first\n, b from t");
        assert!(out.contains("-- first\n"), "{out}");
        assert!(out.ends_with("  FROM T"), "{out}");
    }
}
#[cfg(test)]
mod ast_tests {
    use super::*;
    use sqlparser::dialect::{MsSqlDialect, PostgreSqlDialect};

    fn ast(sql: &str) -> String {
        SqlFormatter::new(FormatterConfig::default()).format_with(sql, &GenericDialect {}, FormatMode::Ast)
    }

    #[test]
    fn normalizes_operators_and_restores_binds() {
        assert_eq!(
            ast("select a,b c from t where x != 1 and y = #{name} and z = :id and w = ${v}"),
            "SELECT A\n     , B AS C\n  FROM T\n WHERE X <> 1\n   AND Y = #{name}\n   AND Z = :id\n   AND W = ${v}"
        );
    }

    #[test]
    fn multiple_statements_and_ddl() {
        assert_eq!(
            ast("update t set a=1 where b<>2; create table x (id int primary key,name varchar(10))"),
            "UPDATE T\n   SET A = 1\n WHERE B <> 2;\n\nCREATE TABLE X (ID INT PRIMARY KEY, NAME VARCHAR(10))"
        );
    }

    #[test]
    fn line_comments_and_unparsable_statements_fall_back_to_layout() {
        let layout = SqlFormatter::new(FormatterConfig::default());
        for sql in ["select a -- keep\nfrom t", "-- head\nselect a from t, u where t.id = u.id(+)"] {
            assert_eq!(ast(sql), layout.format(sql));
        }
    }

    #[test]
    fn block_comments_return_to_their_tokens_after_normalizing() {
        assert_eq!(
            ast("select /*+ index(t ix) */ a, /* c1 */ b from t where x != 1 /* c3 */ and y = 2"),
            "SELECT /*+ index(t ix) */ A\n     , /* c1 */ B\n  FROM T\n WHERE X <> 1 /* c3 */\n   AND Y = 2"
        );
    }

    #[test]
    fn oracle_q_quotes_are_one_literal() {
        let sql = "select q'[It's; from x]' s, nq'!a :b!' t from emp where ename = Q'{y}'; select 1 from dual";
        let plain = "select '_[It_s; from x]' s, 'q_!a :b!' t from emp where ename = '_{y}'; select 1 from dual";
        for mode in [FormatMode::Layout, FormatMode::Ast] {
            let out = SqlFormatter::new(FormatterConfig::default()).format_as(sql, plain, &GenericDialect {}, mode);
            for part in ["q'[It's; from x]' AS S", "nq'!a :b!' AS T", "ENAME = Q'{y}';", "SELECT 1"] {
                assert!(out.contains(part), "{mode:?}: {part} in {out}");
            }
            assert_eq!(out.matches(';').count(), 2, "{out}");
        }
    }

    #[test]
    fn dialect_specific_syntax() {
        let f = SqlFormatter::new(FormatterConfig::default());
        let pg = f.format_with("select data->>'k' from t where id = $1", &PostgreSqlDialect {}, FormatMode::Ast);
        assert_eq!(pg, "SELECT DATA ->> 'k'\n  FROM T\n WHERE ID = $1");
        let ms = f.format_with("select top 10 [Order Id] from #tmp", &MsSqlDialect {}, FormatMode::Layout);
        assert_eq!(ms, "SELECT TOP 10 [Order Id]\n  FROM #TMP");
    }

    #[test]
    fn untokenizable_input_is_returned_unchanged() {
        assert_eq!(ast("select 'open"), "select 'open");
    }
}

#[cfg(test)]
mod comment_tests {
    use super::*;

    fn fmt(sql: &str) -> String {
        SqlFormatter::new(FormatterConfig::default()).format(sql)
    }

    #[test]
    fn hint_stays_after_select_and_list_keeps_river() {
        assert_eq!(fmt("select /*+ index(t ix) */ a, b from t"), "SELECT /*+ index(t ix) */ A\n     , B\n  FROM T");
    }

    #[test]
    fn inline_comments_follow_their_neighbor_tokens() {
        assert_eq!(
            fmt("select a, /* c1 */ b from t /* c2 */ where x = 1 /* c3 */ and y = 2 group /* g */ by a"),
            "SELECT A\n     , /* c1 */ B\n  FROM T /* c2 */\n WHERE X = 1 /* c3 */\n   AND Y = 2\n GROUP /* g */ BY A"
        );
    }

    #[test]
    fn own_line_comments_before_clauses_and_conditions_stay_on_their_line() {
        assert_eq!(
            fmt("select a from t\n/* filter */\nwhere x = 1\n/* second */\nand y = 2"),
            "SELECT A\n  FROM T\n /* filter */\n WHERE X = 1\n   /* second */\n   AND Y = 2"
        );
    }

    #[test]
    fn comments_after_closing_parens_and_inside_lists() {
        assert_eq!(
            fmt("select count(/* empty */) from t join u using (id) /* j */ where a in (1 /* one */, 2)"),
            "SELECT COUNT(/* empty */)\n  FROM T\n  JOIN U\n USING (ID) /* j */\n WHERE A IN (1 /* one */, 2)"
        );
        assert_eq!(
            fmt("insert into t (a /* x */, b) /* cols */ values (1, /* y */ 2)"),
            "INSERT INTO T (\n    A /* x */\n  , B\n) /* cols */\nVALUES (\n    1\n  , /* y */ 2\n)"
        );
    }

    #[test]
    fn statement_leading_and_unknown_statement_comments_are_kept() {
        assert_eq!(fmt("/* head */\nselect 1 from dual"), "/* head */\nSELECT 1\n  FROM DUAL");
        assert_eq!(fmt("create table t (\n  id int /* pk */\n)"), "CREATE TABLE T (\n  ID INT /* pk */\n)");
    }

    #[test]
    fn river_aligns_to_longest_clause_keyword() {
        assert_eq!(
            fmt("select a from t start with p is null connect by prior id = p order by a nulls last"),
            " SELECT A\n   FROM T\n  START WITH P IS NULL\nCONNECT BY PRIOR ID = P\n  ORDER BY A NULLS LAST"
        );
    }
}
