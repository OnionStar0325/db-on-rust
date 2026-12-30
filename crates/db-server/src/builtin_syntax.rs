//! 내장 함수의 특별한 인자 문법 (SQL Server, MySQL, PostgreSQL).
//!
//! `PARSE(x AS date USING 'en-US')`, `JSON_VALUE(d, '$.a' RETURNING int)`, `XMLELEMENT(NAME a, ...)` 처럼 쉼표 대신 단어로
//! 인자를 나누는 함수 중 sqlparser 가 모르는 것이 있다. 파서가 받는 모양으로 토큰을 바꿔 거짓 오류를 막는다.
//! 토큰은 원래 줄·칸을 그대로 가지고, 안의 식은 인수로 남겨 없는 컬럼을 계속 찾는다.
//! 모양이 다르면 손대지 않으므로 파서가 원래대로 오류를 낸다. (Oracle 은 oracle_syntax.rs)

use db_core::DatabaseKind;
use sqlparser::tokenizer::{Token, TokenWithSpan};

const JSON_FUNCTIONS: &[&str] = &[
    "JSON_VALUE", "JSON_QUERY", "JSON_EXISTS", "JSON_OBJECT", "JSON_ARRAY", "JSON_OBJECTAGG", "JSON_ARRAYAGG", "JSON_SERIALIZE", "JSON",
];

struct Edits<'a> {
    t: &'a [TokenWithSpan],
    drop: Vec<bool>,
    set: Vec<(usize, Token)>,
}

impl Edits<'_> {
    fn word(&self, i: usize) -> Option<&str> {
        match self.t.get(i).map(|t| &t.token) {
            Some(Token::Word(w)) if w.quote_style.is_none() => Some(&w.value),
            _ => None,
        }
    }

    fn is(&self, i: usize, w: &str) -> bool {
        self.word(i).is_some_and(|x| x.eq_ignore_ascii_case(w))
    }

    fn one_of(&self, i: usize, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(i, w))
    }

    fn sym(&self, i: usize, token: &Token) -> bool {
        self.t.get(i).is_some_and(|t| t.token == *token)
    }

    fn cut(&mut self, from: usize, to: usize) {
        self.drop[from..to].fill(true);
    }

    fn comma(&mut self, i: usize) {
        self.set.push((i, Token::Comma));
    }

    fn literal(&mut self, i: usize) {
        self.set.push((i, Token::SingleQuotedString(String::new())));
    }

    /// 여는 괄호 o 의 짝
    fn close(&self, o: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (i, t) in self.t.iter().enumerate().skip(o) {
            match t.token {
                Token::LParen => depth += 1,
                Token::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                Token::SemiColon => return None,
                _ => {}
            }
        }
        None
    }

    /// 괄호 (o, c) 바로 안의 토큰 번호 (더 안쪽 괄호의 내용은 뺀다)
    fn top(&self, o: usize, c: usize) -> Vec<usize> {
        let mut depth = 0usize;
        let mut out = Vec::new();
        for i in o + 1..c {
            match self.t[i].token {
                Token::LParen => {
                    if depth == 0 {
                        out.push(i);
                    }
                    depth += 1;
                }
                Token::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        out.push(i);
                    }
                }
                _ if depth == 0 => out.push(i),
                _ => {}
            }
        }
        out
    }

    /// 앞 토큰이 식의 끝인지 (이 자리의 단어가 컬럼 이름이 아니라 절의 시작인지)
    fn after_operand(&self, i: usize) -> bool {
        i > 0
            && !matches!(
                self.t[i - 1].token,
                Token::LParen | Token::Comma | Token::Period | Token::Colon | Token::Eq | Token::Plus | Token::Minus | Token::Mul | Token::Div | Token::StringConcat
            )
    }

    fn call(&mut self, kind: DatabaseKind, name: &str, o: usize, c: usize) {
        use DatabaseKind::{Mssql, Mysql, Postgres};
        let top = self.top(o, c);
        let find = |e: &Self, w: &str| top.iter().copied().find(|&i| e.is(i, w) && e.after_operand(i));
        match (kind, name) {
            // `PARSE(x AS date [USING 'en-US'])` → `PARSE(x [, 'en-US'])`
            (Mssql, "PARSE" | "TRY_PARSE") => {
                let Some(a) = find(self, "AS") else { return };
                match find(self, "USING") {
                    Some(u) if u > a => {
                        self.comma(a);
                        self.cut(a + 1, u + 1);
                    }
                    _ => self.cut(a, c),
                }
            }
            // `AI_GENERATE_EMBEDDINGS(x USE MODEL m [PARAMETERS p])`
            (Mssql, "AI_GENERATE_EMBEDDINGS") => {
                let Some(u) = find(self, "USE").filter(|&u| self.is(u + 1, "MODEL")) else { return };
                match find(self, "PARAMETERS") {
                    Some(p) if p > u => {
                        self.cut(u, p);
                        self.comma(p);
                    }
                    _ => self.cut(u, c),
                }
            }
            (Mysql, "TRIM") if self.one_of(o + 1, &["BOTH", "LEADING", "TRAILING"]) && self.is(o + 2, "FROM") => self.cut(o + 1, o + 3),
            // 비교 함수 `INTERVAL(n, n1, n2)`: 파서는 구간 `INTERVAL (1) DAY` 로만 읽는다
            (Mysql, "INTERVAL") if top.iter().any(|&i| self.sym(i, &Token::Comma)) => self.set.push((o - 1, Token::make_word("interval_position", None))),
            // `CHAR(65, 66 USING utf8mb4)`
            (Mysql, "CHAR") => {
                if let Some(u) = find(self, "USING").filter(|&u| u + 2 == c) {
                    self.cut(u, c);
                }
            }
            // `WEIGHT_STRING(x AS CHAR(4))`
            (Mysql, "WEIGHT_STRING") => {
                if let Some(a) = find(self, "AS") {
                    self.cut(a, c);
                }
            }
            // `NTH_VALUE(x, 2) FROM FIRST RESPECT NULLS OVER (...)`
            (Mysql, "NTH_VALUE") if self.is(c + 1, "FROM") && self.one_of(c + 2, &["FIRST", "LAST"]) && self.one_of(c + 3, &["RESPECT", "IGNORE", "OVER"]) => {
                self.cut(c + 1, c + 3)
            }
            // `SUBSTRING(x SIMILAR p ESCAPE e)`
            (Postgres, "SUBSTRING") => {
                if let (Some(s), Some(e)) = (find(self, "SIMILAR"), find(self, "ESCAPE")) {
                    if s < e {
                        self.comma(s);
                        self.comma(e);
                    }
                }
            }
            (Postgres, "NORMALIZE") if c >= o + 4 && self.sym(c - 2, &Token::Comma) && self.one_of(c - 1, &["NFC", "NFD", "NFKC", "NFKD"]) => self.literal(c - 1),
            // `COLLATION FOR (x)`
            (Postgres, "FOR") if o >= 2 && self.is(o - 2, "COLLATION") => self.cut(o - 1, o),
            (Postgres, "XMLELEMENT" | "XMLPI") if self.is(o + 1, "NAME") && o + 2 < c => {
                let end = if self.sym(o + 3, &Token::Comma) { o + 4 } else { o + 3 };
                if end <= c {
                    self.cut(o + 1, end);
                }
            }
            // `XMLFOREST(a AS x, b)`
            (Postgres, "XMLATTRIBUTES" | "XMLFOREST") => {
                for &a in &top {
                    if self.is(a, "AS") && self.after_operand(a) && (a + 2 == c || self.sym(a + 2, &Token::Comma)) {
                        self.cut(a, a + 2);
                    }
                }
            }
            (Postgres, "XMLSERIALIZE" | "XMLPARSE") if self.one_of(o + 1, &["DOCUMENT", "CONTENT"]) => {
                self.cut(o + 1, o + 2);
                let tail = find(self, "AS").or_else(|| find(self, "PRESERVE")).or_else(|| find(self, "STRIP"));
                if let Some(a) = tail.filter(|&a| a > o + 2) {
                    self.cut(a, c);
                }
            }
            (Postgres, "XMLROOT") => {
                if let Some(v) = top.iter().copied().find(|&i| self.is(i, "VERSION") && self.sym(i - 1, &Token::Comma)) {
                    self.cut(v - 1, c);
                }
            }
            // `XMLTABLE([XMLNAMESPACES(...),] row PASSING doc COLUMNS ...)`: 컬럼 정의는 지우고 식만 남긴다
            (Postgres, "XMLTABLE") => {
                let (Some(p), Some(e)) = (find(self, "PASSING"), find(self, "COLUMNS")) else { return };
                if p < e {
                    self.comma(p);
                    if self.is(p + 1, "BY") {
                        self.cut(p + 1, p + 3);
                    }
                    self.cut(e, c);
                    if self.is(e - 2, "BY") {
                        self.cut(e - 2, e);
                    }
                }
                if self.is(o + 1, "XMLNAMESPACES") {
                    if let Some(n) = self.close(o + 2).filter(|&n| self.sym(n + 1, &Token::Comma)) {
                        self.cut(o + 1, n + 2);
                    }
                }
            }
            // `JSON_TABLE(x, path [AS name] [PASSING ...] COLUMNS (...) [ERROR ON ERROR])`
            (Postgres, "JSON_TABLE") => {
                let Some(k) = find(self, "COLUMNS") else { return };
                if let Some(p) = find(self, "PASSING").or_else(|| find(self, "AS")).filter(|&p| p < k) {
                    let from = find(self, "AS").map_or(p, |a| a.min(p));
                    self.cut(from, k);
                }
                if let Some(e) = self.close(k + 1).filter(|&e| self.one_of(e + 1, &["ERROR", "EMPTY"])) {
                    self.cut(e + 1, c);
                }
            }
            (_, n) if JSON_FUNCTIONS.contains(&n) => self.json(&top, c),
            _ => {}
        }
    }

    /// JSON 함수의 절을 지운다. `DEFAULT 식`, `PASSING 식` 은 인수로 남긴다
    fn json(&mut self, top: &[usize], c: usize) {
        const STARTS: &[&str] = &[
            "RETURNING", "DEFAULT", "PASSING", "NULL", "ERROR", "EMPTY", "TRUE", "FALSE", "UNKNOWN", "WITH", "WITHOUT", "KEEP", "OMIT", "ABSENT",
        ];
        let mut n = 0;
        let mut passing = false;
        while n < top.len() {
            let i = top[n];
            // 이 절이 어디까지인지 (다음 절의 시작 또는 닫는 괄호)
            let next = |e: &Self, from: usize| top.iter().copied().find(|&k| k >= from && e.one_of(k, STARTS)).unwrap_or(c);
            let end = if !self.after_operand(i) {
                None
            } else if self.is(i, "RETURNING") {
                Some(next(self, i + 2))
            } else if self.is(i, "FORMAT") && self.is(i + 1, "JSON") {
                Some(if self.is(i + 2, "ENCODING") { i + 4 } else { i + 2 })
            } else if self.one_of(i, &["NULL", "ERROR", "EMPTY", "TRUE", "FALSE", "UNKNOWN"]) {
                let on = if self.one_of(i + 1, &["ARRAY", "OBJECT"]) { i + 2 } else { i + 1 };
                (self.is(on, "ON") && self.one_of(on + 1, &["ERROR", "EMPTY"])).then_some(on + 2)
            } else if self.one_of(i, &["WITH", "WITHOUT"]) {
                let last = (i + 1..(i + 4).min(c)).find(|&k| self.one_of(k, &["WRAPPER", "UNIQUE"]));
                last.map(|k| if self.is(k, "UNIQUE") && self.is(k + 1, "KEYS") { k + 2 } else { k + 1 })
            } else if self.one_of(i, &["KEEP", "OMIT"]) && self.is(i + 1, "QUOTES") {
                Some(if self.is(i + 2, "ON") { i + 5 } else { i + 2 })
            } else if self.is(i, "DEFAULT") {
                let on = top.iter().copied().find(|&k| k > i + 1 && self.is(k, "ON") && self.one_of(k + 1, &["ERROR", "EMPTY"]));
                if let Some(on) = on {
                    self.comma(i);
                    self.cut(on, on + 2);
                }
                None
            } else if self.is(i, "PASSING") {
                self.comma(i);
                passing = true;
                None
            } else if passing && self.is(i, "AS") {
                Some(i + 2)
            } else {
                None
            };
            match end.filter(|&e| e <= c) {
                Some(e) => {
                    self.cut(i, e);
                    while n < top.len() && top[n] < e {
                        n += 1;
                    }
                }
                None => n += 1,
            }
        }
    }
}

/// 내장 함수의 특별한 인자 문법을 파서가 받는 모양으로 바꾼다. 공백·주석 토큰은 지운다
pub(crate) fn rewrite(tokens: Vec<TokenWithSpan>, kind: DatabaseKind) -> Vec<TokenWithSpan> {
    let tokens: Vec<_> = tokens.into_iter().filter(|t| !matches!(t.token, Token::Whitespace(_))).collect();
    let mut e = Edits { t: &tokens, drop: vec![false; tokens.len()], set: Vec::new() };
    for i in 0..tokens.len() {
        // 이름을 붙인 인자 `make_interval(days => 3)`: 이름은 컬럼이 아니다
        if kind == DatabaseKind::Postgres && e.sym(i + 1, &Token::RArrow) && e.word(i).is_some() && i > 0 && (e.sym(i - 1, &Token::LParen) || e.sym(i - 1, &Token::Comma)) {
            e.cut(i, i + 2);
            continue;
        }
        if !e.sym(i + 1, &Token::LParen) || (i > 0 && e.sym(i - 1, &Token::Period)) {
            continue;
        }
        let Some(name) = e.word(i).map(str::to_ascii_uppercase) else { continue };
        if let Some(c) = e.close(i + 1) {
            e.call(kind, &name, i + 1, c);
        }
    }
    if e.set.is_empty() && !e.drop.contains(&true) {
        return tokens;
    }
    let (drop, set) = (e.drop, e.set);
    let mut tokens = tokens;
    for (i, token) in set {
        tokens[i].token = token;
    }
    let mut keep = drop.iter().map(|d| !d);
    tokens.retain(|_| keep.next().unwrap());
    tokens
}
