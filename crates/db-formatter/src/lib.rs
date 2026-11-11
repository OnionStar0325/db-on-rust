//! SQL 포맷터.
//!
//! 규칙 요약:
//! - 키워드·테이블·컬럼·함수명은 대문자. 문자열·인용 식별자·바인드 변수·주석은 원문 유지.
//! - 절(SELECT, FROM, JOIN, WHERE, GROUP BY, ORDER BY …)은 새 줄에서 시작.
//! - SELECT 목록 등은 한 줄에 한 항목, 둘째 항목부터 앞에 `, `를 두고 첫 항목 시작 열에 맞춤.
//! - 테이블 별칭의 AS는 생략, 결과 컬럼 별칭에는 AS를 붙임.
//! - JOIN 조건은 `ON` 다음 `AND`, WHERE 조건은 첫 줄 다음 `AND`로 오른쪽 정렬.
//! - 긴 함수식·조건·CASE·`||` 연결은 의미 단위로 줄을 나눔.
//! - SELECT/INSERT/UPDATE/DELETE/WITH 이외의 문장은 공백을 그대로 두고 대소문자만 정리.

mod lexer;

use lexer::{Kind, Token};

#[derive(Debug, Clone)]
pub struct FormatterConfig {
    pub uppercase_keywords: bool,
    /// 이어지는 줄·CTE 본문·CASE 분기·INSERT 목록의 들여쓰기 폭.
    pub indent_spaces: usize,
    pub lines_between_queries: usize,
    /// 이 폭을 넘는 식은 의미 단위로 줄을 나눈다.
    pub max_line_width: usize,
}

impl Default for FormatterConfig {
    fn default() -> Self {
        Self {
            uppercase_keywords: true,
            indent_spaces: 4,
            lines_between_queries: 2,
            max_line_width: 80,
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

    pub fn format(&self, sql: &str) -> String {
        let f = Fmt { cfg: &self.config };
        let nodes = build_tree(lexer::tokenize(sql));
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
                let mut b = f.statement(body);
                if semi {
                    if matches!(body.last(), Some(Node::Tok(t)) if t.kind == Kind::LineComment) {
                        b.push(";".into());
                    } else if let Some(last) = b.last_mut() {
                        last.push(';');
                    }
                }
                lines.extend(b);
            }
            if lines.is_empty() {
                continue;
            }
            let text: Vec<String> = lines.iter().map(|l| l.trim_end().to_string()).collect();
            parts.push(text.join("\n"));
        }

        parts.join(&"\n".repeat(self.config.lines_between_queries.max(1)))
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

fn is_query(nodes: &[Node]) -> bool {
    nodes
        .iter()
        .find(|n| !is_comment(n))
        .map_or(false, |n| is_word(n, "SELECT") || is_word(n, "WITH"))
}

/// 최상위 쉼표로 나눈다.
fn split_commas(nodes: &[Node]) -> Vec<Vec<Node>> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let mut out = vec![Vec::new()];
    for n in nodes {
        if matches!(n, Node::Tok(t) if t.kind == Kind::Comma) {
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

fn has_top_op(nodes: &[Node], op: &str) -> bool {
    nodes.iter().any(|n| matches!(n, Node::Tok(t) if t.kind == Kind::Op && t.text == op))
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
        if alias_next {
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
            Kind::Word => !RESERVED.contains(&last.text.to_uppercase().as_str()),
            Kind::Quoted => true,
            _ => false,
        };
    let prev_ok = match &item[n - 2] {
        Node::Group(_) => true,
        Node::Tok(p) => match p.kind {
            Kind::Quoted | Kind::Str | Kind::Num | Kind::Bind => true,
            Kind::Word => {
                let u = p.text.to_uppercase();
                matches!(u.as_str(), "END" | "NULL" | "TRUE" | "FALSE") || !RESERVED.contains(&u.as_str())
            }
            _ => false,
        },
    };
    let mut v = item.to_vec();
    if last_ok && prev_ok {
        v.insert(n - 1, Node::Tok(Token { kind: Kind::Word, text: "AS".into(), ws: " ".into() }));
    }
    v
}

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
    Quoted,
    Word(String),
    Comment,
    Semi,
}

fn space_tok(prev: &P, t: &Token) -> bool {
    if matches!(prev, P::None | P::Open | P::Dot | P::Cast | P::Unary) {
        return false;
    }
    !match t.kind {
        Kind::Comma | Kind::RParen | Kind::Dot | Kind::Semi => true,
        Kind::Op => t.text == "::",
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
        Kind::Str | Kind::Num | Kind::Bind => P::Val,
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
            } else if matches!(t.text.as_str(), "-" | "+" | "~") && unary_ctx {
                P::Unary
            } else {
                P::Op
            }
        }
    }
}

fn width(s: &str) -> usize {
    s.rsplit('\n').next().unwrap_or("").chars().count()
}

fn pad(n: usize) -> String {
    " ".repeat(n)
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
    header: String,
    start: usize,
    end: usize,
}

struct Fmt<'a> {
    cfg: &'a FormatterConfig,
}

impl Fmt<'_> {
    fn ind(&self) -> usize {
        self.cfg.indent_spaces.max(2)
    }

    fn max(&self) -> usize {
        self.cfg.max_line_width
    }

    fn text(&self, t: &Token) -> String {
        if t.kind == Kind::Word && self.cfg.uppercase_keywords {
            t.text.to_uppercase()
        } else {
            t.text.clone()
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

    /// 원문 공백을 유지한 채 대소문자만 정리.
    fn raw(&self, nodes: &[Node], out: &mut String) {
        for n in nodes {
            match n {
                Node::Tok(t) => {
                    out.push_str(&t.ws);
                    out.push_str(&self.text(t));
                }
                Node::Group(g) => {
                    out.push_str(&g.open.ws);
                    out.push('(');
                    self.raw(&g.children, out);
                    if let Some(c) = &g.close {
                        out.push_str(&c.ws);
                        out.push(')');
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
                let header = nodes[i..i + len]
                    .iter()
                    .filter_map(|n| match n {
                        Node::Tok(t) => Some(self.text(t)),
                        Node::Group(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push(Clause { key, header, start: i + len, end: nodes.len() });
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
        let mut lines = Vec::new();
        for c in cs {
            let body = &nodes[c.start..c.end];
            let h = c.header.as_str();
            let new = match c.key.as_str() {
                "WITH" => self.with_clause(h, body, base),
                "SELECT" => self.select_clause(h, body, base),
                "FROM" => {
                    let items: Vec<Vec<Node>> = split_commas(body).iter().map(|i| strip_as(i)).collect();
                    self.list(h, &items, base)
                }
                "JOIN" => self.join_clause(h, body, base),
                "WHERE" | "HAVING" | "START WITH" | "CONNECT BY" => self.conditions(h, width(h), body, base),
                "GROUP BY" | "ORDER BY" | "SET" | "RETURNING" | "ON DUPLICATE KEY UPDATE" => {
                    self.list(h, &split_commas(body), base)
                }
                "INSERT" | "INSERT INTO" => self.insert_clause(h, body, base),
                "VALUES" => self.values_clause(h, body, base),
                "UPDATE" | "DELETE" | "DELETE FROM" => self.simple(h, &strip_as(body), base),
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
        let col = width(header) + 1;
        let mut lines = Vec::new();
        for (k, item) in items.iter().enumerate() {
            let prefix = if k == 0 { format!("{header} ") } else { format!("{}, ", pad(col.saturating_sub(2))) };
            push_block(&mut lines, &prefix, self.expr(item, base + col));
        }
        lines
    }

    /// 첫 조건은 `kw` 줄에, 이후는 AND/OR를 `end` 열에 오른쪽 정렬.
    fn conditions(&self, kw: &str, end: usize, nodes: &[Node], base: usize) -> Vec<String> {
        if nodes.is_empty() {
            return vec![format!("{}{kw}", pad(end.saturating_sub(width(kw))))];
        }
        let mut lines = Vec::new();
        for (k, (conn, seg)) in self.split_conditions(nodes).into_iter().enumerate() {
            let word = if k == 0 { kw.to_string() } else { conn };
            let prefix = format!("{}{word} ", pad(end.saturating_sub(width(&word))));
            push_block(&mut lines, &prefix, self.expr(&seg, base + width(&prefix)));
        }
        lines
    }

    /// 최상위 AND/OR로 나눈다. BETWEEN … AND 와 CASE 내부는 나누지 않는다.
    fn split_conditions(&self, nodes: &[Node]) -> Vec<(String, Vec<Node>)> {
        let mut out: Vec<(String, Vec<Node>)> = vec![(String::new(), Vec::new())];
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
                        out.push((self.text(t), Vec::new()));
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
        loop {
            let Some(n) = body.get(i) else { break };
            let u = word_upper(n).unwrap_or_default();
            if is_comment(n) && matches!(n, Node::Tok(t) if t.kind == Kind::BlockComment) {
                head = format!("{head} {}", self.inline(&body[i..=i]));
                i += 1;
            } else if matches!(u.as_str(), "DISTINCT" | "ALL" | "UNIQUE" | "SQL_CALC_FOUND_ROWS" | "SQL_NO_CACHE" | "STRAIGHT_JOIN") {
                let mut j = i + 1;
                if u == "DISTINCT" && body.get(j).map_or(false, |x| is_word(x, "ON")) && matches!(body.get(j + 1), Some(Node::Group(_))) {
                    j += 2;
                }
                head = format!("{head} {}", self.inline(&body[i..j]));
                i = j;
            } else if u == "TOP" {
                let mut j = (i + 2).min(body.len());
                if body.get(j).map_or(false, |x| is_word(x, "PERCENT")) {
                    j += 1;
                }
                if body.get(j).map_or(false, |x| is_word(x, "WITH")) && body.get(j + 1).map_or(false, |x| is_word(x, "TIES")) {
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

    fn join_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        let split = body.iter().position(|n| is_word(n, "ON") || is_word(n, "USING"));
        let table = &body[..split.unwrap_or(body.len())];
        let mut lines = self.simple(header, &strip_as(table), base);
        if let Some(k) = split {
            let rest = &body[k + 1..];
            let Node::Tok(kw) = &body[k] else { unreachable!() };
            let kw = self.text(kw);
            if is_word(&body[k], "ON") {
                lines.extend(self.conditions(&kw, 4, rest, base));
            } else {
                lines.extend(self.simple(&format!("  {kw}"), rest, base));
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
                    lines.push(format!("{lead}{} (", self.inline(&cte[..g])));
                    for l in self.query(&grp.children, base + ind) {
                        lines.push(format!("{}{l}", pad(ind)));
                    }
                    let tail = &cte[g + 1..];
                    let close = if grp.close.is_some() { ")" } else { "" };
                    lines.push(if tail.is_empty() { close.to_string() } else { format!("{close} {}", self.inline(tail)) });
                }
                _ => lines.push(format!("{lead}{}", self.inline(cte))),
            }
        }
        lines
    }

    fn insert_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        if let Some(Node::Group(g)) = body.last() {
            if body.len() >= 2 && !is_query(&g.children) {
                let head = format!("{header} {}", self.inline(&body[..body.len() - 1]));
                return self.paren_list(&head, &split_commas(&g.children), g.close.is_some(), base);
            }
        }
        self.simple(header, body, base)
    }

    fn values_clause(&self, header: &str, body: &[Node], base: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for (k, row) in split_commas(body).iter().enumerate() {
            let lead = if k == 0 { header.to_string() } else { ",".to_string() };
            match row.as_slice() {
                [Node::Group(g)] => lines.extend(self.paren_list(&lead, &split_commas(&g.children), g.close.is_some(), base)),
                _ => lines.extend(self.simple(&lead, row, base)),
            }
        }
        if lines.is_empty() {
            lines.push(header.to_string());
        }
        lines
    }

    /// `head (` / 한 줄에 한 항목 / `)` — INSERT 컬럼과 VALUES 값을 줄 단위로 대응시킨다.
    fn paren_list(&self, head: &str, items: &[Vec<Node>], closed: bool, base: usize) -> Vec<String> {
        let close = if closed { ")" } else { "" };
        if items.is_empty() {
            return vec![format!("{head} ({close}")];
        }
        let ind = self.ind();
        let mut lines = vec![format!("{head} (")];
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
        if g.close.is_some() {
            out.put(")", false);
        }
        out.prev = P::Close;
    }

    fn group_brk(&self, out: &mut Out, g: &Group) {
        let sp = space_group(&out.prev);
        let close = if g.close.is_some() { ")" } else { "" };

        if is_query(&g.children) {
            out.put("(", sp);
            let b = self.query(&g.children, out.abs());
            out.block(b, false);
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
                if k + 1 < n {
                    out.put(",", false);
                }
            }
            out.newline(base);
        } else {
            // 괄호 조건식: AND/OR를 괄호 안쪽 열에 맞춘다.
            let start = out.abs() - out.col;
            for (k, (conn, seg)) in self.split_conditions(&g.children).into_iter().enumerate() {
                if k > 0 {
                    out.newline(start);
                    out.put(&conn, false);
                }
                let sp2 = k > 0;
                let b = self.expr(&seg, out.start_col(sp2));
                out.block(b, sp2);
            }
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
            if matches!(t.kind, Kind::Comma | Kind::Dot) || (t.kind == Kind::Op && t.text != "*"))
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
        "VALUES" if prev_key.map_or(false, |k| k.starts_with("INSERT")) => one("VALUES"),
        "GROUP" | "ORDER" | "CONNECT" if is(1, "BY") => Some((2, format!("{w0} BY"))),
        "START" if is(1, "WITH") => Some((2, "START WITH".into())),
        "UNION" | "INTERSECT" | "EXCEPT" | "MINUS" => {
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
            "SELECT A\nFROM T1\nUNION ALL\nSELECT A\nFROM T2"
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
            "UPDATE USERS U\nSET NAME = ?\n  , AGE = $1\nWHERE ID = @id"
        );
        assert_eq!(fmt("delete from users where id = :id"), "DELETE FROM USERS\nWHERE ID = :id");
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
            "SELECT CASE WHEN A > 0 THEN 1 ELSE 0 END AS FLAG\nFROM T"
        );
    }

    #[test]
    fn line_comment_inside_query_keeps_following_tokens_on_new_line() {
        let out = fmt("select a -- first\n, b from t");
        assert!(out.contains("-- first\n"), "{out}");
        assert!(out.ends_with("FROM T"), "{out}");
    }
}
