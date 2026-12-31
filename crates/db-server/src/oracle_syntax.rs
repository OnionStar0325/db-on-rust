//! Oracle 구문 검사 보조. sqlparser 에는 Oracle 방언이 없어 올바른 문법도 구문 오류가 된다.
//!
//! - 자주 쓰는 문법: 파서가 받는 모양으로 토큰을 바꾼다 ([`rewrite`]). 토큰은 원래 줄·칸을 그대로 가지므로
//!   오류 위치가 어긋나지 않고, 안의 식(KEEP 의 ORDER BY, MERGE 의 WHERE 등)은 남아 없는 컬럼을 계속 찾는다.
//! - 드문 문법: 그 문장만 공백으로 지운다 ([`prepare`]). 앞뒤 문장은 그대로 검사한다.
//!
//! 둘 다 문법의 모양이 토큰으로 확인될 때만 한다. 모양이 다르면 손대지 않으므로 파서가 원래대로 오류를 낸다.
//! 문자열·주석·따옴표 이름은 토큰이 달라 걸리지 않는다.

use sqlparser::dialect::{Dialect, GenericDialect};
use sqlparser::ast::Expr;
use sqlparser::parser::{Parser, ParserError};
use sqlparser::tokenizer::{Span, Token, TokenWithSpan, Tokenizer};
use std::any::TypeId;
use std::collections::{HashMap, HashSet};

use crate::validate::{blank_ranges, TextRange};
use db_core::plain_q_quotes;

// ---------------------------------------------------------------- 문장

const NONE: usize = usize::MAX;

/// 한 문장의 토큰 (공백·주석 제외)과 괄호 짝
struct Stmt<'a> {
    t: Vec<&'a TokenWithSpan>,
    /// 여는 괄호 → 닫는 괄호 (없으면 문장 끝), 그 밖은 NONE
    close: Vec<usize>,
    /// 토큰을 감싼 가장 안쪽 여는 괄호 (괄호 토큰은 그 바깥 괄호). 없으면 NONE
    outer: Vec<usize>,
}

impl<'a> Stmt<'a> {
    fn new(t: Vec<&'a TokenWithSpan>) -> Self {
        let n = t.len();
        let mut close = vec![NONE; n];
        let mut outer = vec![NONE; n];
        let mut stack: Vec<usize> = Vec::new();
        for i in 0..n {
            match t[i].token {
                Token::LParen => {
                    outer[i] = stack.last().copied().unwrap_or(NONE);
                    close[i] = n;
                    stack.push(i);
                }
                Token::RParen => {
                    if let Some(o) = stack.pop() {
                        close[o] = i;
                    }
                    outer[i] = stack.last().copied().unwrap_or(NONE);
                }
                _ => outer[i] = stack.last().copied().unwrap_or(NONE),
            }
        }
        Stmt { t, close, outer }
    }

    fn len(&self) -> usize {
        self.t.len()
    }

    fn tok(&self, i: usize) -> Option<&Token> {
        self.t.get(i).map(|t| &t.token)
    }

    /// 따옴표 없는 단어 (원래 글자)
    fn word(&self, i: usize) -> Option<&str> {
        match self.tok(i) {
            Some(Token::Word(w)) if w.quote_style.is_none() => Some(&w.value),
            _ => None,
        }
    }

    fn is(&self, i: usize, w: &str) -> bool {
        self.word(i).is_some_and(|x| x.eq_ignore_ascii_case(w))
    }

    fn one_of(&self, i: usize, words: &[&str]) -> bool {
        self.word(i).is_some_and(|x| words.iter().any(|w| x.eq_ignore_ascii_case(w)))
    }

    /// i 부터 단어들이 차례로 나오는지
    fn seq(&self, i: usize, words: &[&str]) -> bool {
        words.iter().enumerate().all(|(k, w)| self.is(i + k, w))
    }

    fn sym(&self, i: usize, t: &Token) -> bool {
        self.tok(i) == Some(t)
    }

    fn open(&self, i: usize) -> bool {
        self.sym(i, &Token::LParen)
    }

    /// 짝이 있는 여는 괄호의 닫는 괄호
    fn closed(&self, i: usize) -> Option<usize> {
        (self.open(i) && self.close[i] < self.len()).then(|| self.close[i])
    }

    fn any_word(&self, i: usize) -> bool {
        matches!(self.tok(i), Some(Token::Word(_)))
    }

    fn string(&self, i: usize) -> bool {
        matches!(self.tok(i), Some(Token::SingleQuotedString(_) | Token::NationalStringLiteral(_)))
    }

    fn number(&self, i: usize) -> bool {
        matches!(self.tok(i), Some(Token::Number(..)))
    }

    fn after_dot(&self, i: usize) -> bool {
        i > 0 && self.sym(i - 1, &Token::Period)
    }

    /// i 가 값의 끝이 될 수 있는 토큰인지 (이름, 리터럴, 닫는 괄호)
    fn ends_operand(&self, i: usize) -> bool {
        const NOT_OPERAND: &[&str] = &[
            "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "ON", "BY", "SET", "IN", "IS", "LIKE", "BETWEEN", "CASE", "WHEN", "THEN", "ELSE",
            "HAVING", "VALUES", "INTO", "JOIN", "DISTINCT", "UNIQUE", "ALL", "AS", "PRIOR", "USING", "ESCAPE",
        ];
        match self.tok(i) {
            Some(Token::Word(w)) => w.quote_style.is_some() || !NOT_OPERAND.iter().any(|k| w.value.eq_ignore_ascii_case(k)),
            Some(Token::RParen) => true,
            _ => self.string(i) || self.number(i),
        }
    }

    /// i 부터 `[a.]b[.c]` 이름의 끝(exclusive). 이름이 아니면 None
    fn name_end(&self, i: usize) -> Option<usize> {
        if !self.any_word(i) {
            return None;
        }
        let mut k = i + 1;
        while self.sym(k, &Token::Period) && self.any_word(k + 1) {
            k += 2;
        }
        Some(k)
    }

    /// `(n)` 이면 그 뒤, 아니면 그대로
    fn skip_precision(&self, i: usize) -> usize {
        if self.open(i) && self.number(i + 1) && self.sym(i + 2, &Token::RParen) { i + 3 } else { i }
    }

    /// `DAY [(n)] TO SECOND [(n)]`, `YEAR [(n)] TO MONTH` 의 끝(exclusive)
    fn interval_qualifier(&self, i: usize) -> Option<usize> {
        let last = if self.is(i, "DAY") {
            "SECOND"
        } else if self.is(i, "YEAR") {
            "MONTH"
        } else {
            return None;
        };
        let k = self.skip_precision(i + 1);
        (self.is(k, "TO") && self.is(k + 1, last)).then(|| if last == "SECOND" { self.skip_precision(k + 2) } else { k + 2 })
    }

    /// i 부터 자료형의 끝(exclusive). 자료형 모양이 아니면 None
    fn type_end(&self, i: usize) -> Option<usize> {
        if self.is(i, "INTERVAL") {
            return self.interval_qualifier(i + 1);
        }
        let mut k = i;
        while self.one_of(k, &["REF", "NATIONAL", "LONG"]) && self.any_word(k + 1) {
            k += 1;
        }
        k = self.name_end(k)?;
        if self.one_of(k, &["PRECISION", "VARYING"]) {
            k += 1;
        }
        if let Some(c) = self.closed(k) {
            k = c + 1;
        }
        if self.seq(k, &["WITH", "TIME", "ZONE"]) {
            k += 3;
        } else if self.seq(k, &["WITH", "LOCAL", "TIME", "ZONE"]) {
            k += 4;
        }
        Some(k)
    }

    /// 같은 괄호 안(outer 가 o)에서 from.. 에 처음 나오는 단어의 위치
    fn find(&self, from: usize, to: usize, o: usize, words: &[&str]) -> Option<usize> {
        (from..to.min(self.len())).find(|&k| self.outer[k] == o && self.one_of(k, words) && !self.after_dot(k))
    }

    /// 괄호 o 안의 내용이 끝나는 위치 (o 가 NONE 이면 문장 끝)
    fn end_of(&self, o: usize) -> usize {
        if o == NONE { self.len() } else { self.close[o] }
    }

    /// `EXPLAIN PLAN [SET STATEMENT_ID = 's'] [INTO t] FOR` 머리의 끝(exclusive). 없으면 0
    fn explain_head(&self) -> usize {
        if !self.seq(0, &["EXPLAIN", "PLAN"]) {
            return 0;
        }
        let mut k = 2;
        if self.seq(k, &["SET", "STATEMENT_ID"]) && self.sym(k + 2, &Token::Eq) && self.string(k + 3) {
            k += 4;
        }
        if self.is(k, "INTO") {
            let Some(e) = self.name_end(k + 1) else { return 0 };
            k = e;
        }
        if self.is(k, "FOR") && k + 1 < self.len() { k + 1 } else { 0 }
    }
}

/// 토큰을 문장으로 나눈다: [시작, 끝) 토큰 번호 (`;` 제외). `WITH FUNCTION` 은 `END [이름];` 뒤의 SELECT 까지 한 문장.
/// 실행할 때의 `splitStatements`(frontend/src/utils/sqlStatements.ts)와 같은 자리에서 나눈다
fn statements(tokens: &[TokenWithSpan]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut from = 0;
    for (i, t) in tokens.iter().enumerate() {
        if t.token == Token::SemiColon {
            parts.push((from, i));
            from = i + 1;
        }
    }
    parts.push((from, tokens.len()));
    let words = |(a, b): (usize, usize)| -> Vec<&str> {
        tokens[a..b]
            .iter()
            .filter(|t| !matches!(t.token, Token::Whitespace(_)))
            .take(2)
            .map(|t| match &t.token {
                Token::Word(w) if w.quote_style.is_none() => w.value.as_str(),
                Token::LParen => "(",
                _ => "",
            })
            .collect()
    };
    let head = |p, k: usize, options: &[&str]| words(p).get(k).is_some_and(|w| options.iter().any(|o| w.eq_ignore_ascii_case(o)));
    // 함수 본문의 끝: `END` 나 `END 이름` (`END IF`, `END LOOP`, `END CASE` 는 아니다)
    let ends_block = |(a, b): (usize, usize)| {
        let mut last = tokens[a..b].iter().rev().filter(|t| !matches!(t.token, Token::Whitespace(_))).map(|t| match &t.token {
            Token::Word(w) if w.quote_style.is_none() => w.value.to_ascii_uppercase(),
            _ => String::new(),
        });
        let (name, end) = (last.next().unwrap_or_default(), last.next().unwrap_or_default());
        name == "END" || (end == "END" && !name.is_empty() && !matches!(name.as_str(), "IF" | "LOOP" | "CASE"))
    };
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(parts.len());
    let mut i = 0;
    while i < parts.len() {
        let mut part = parts[i];
        if head(part, 0, &["WITH"]) && head(part, 1, &["FUNCTION", "PROCEDURE"]) {
            if let Some(j) = (i + 1..parts.len()).find(|&j| head(parts[j], 0, &["SELECT", "WITH", "("]) && ends_block(parts[j - 1])) {
                part.1 = parts[j].1;
                i = j;
            }
        }
        out.push(part);
        i += 1;
    }
    out
}

fn solid(tokens: &[TokenWithSpan]) -> Vec<&TokenWithSpan> {
    tokens.iter().filter(|t| !matches!(t.token, Token::Whitespace(_) | Token::EOF)).collect()
}

// ---------------------------------------------------------------- 건너뛰기

/// 검사 전에 다듬은 SQL. 바꿀 것이 없으면 None. 길이와 줄바꿈은 그대로라 줄·칸이 어긋나지 않는다.
/// - q 따옴표를 보통 문자열로
/// - `0.1f`, `1e3d` 의 형식 글자를 공백으로
/// - `/` 만 있는 줄(실행할 때의 문장 끝, frontend/src/utils/sqlStatements.ts)을 `;` 로
/// - 드문 문법이 든 문장을 공백으로
pub fn prepare(sql: &str) -> Option<String> {
    let plain = plain_q_quotes(sql);
    let text = plain.as_deref().unwrap_or(sql);
    let numbers = blank_number_suffixes(text);
    let text = numbers.as_deref().unwrap_or(text);
    let slashed = slash_lines(text);
    let text = slashed.as_deref().unwrap_or(text);
    let blanked = Tokenizer::new(&GenericDialect {}, text).tokenize_with_location().ok().and_then(|tokens| {
        let ranges: Vec<TextRange> = statements(&tokens)
            .into_iter()
            .filter_map(|(a, b)| {
                let s = Stmt::new(solid(&tokens[a..b]));
                let (start, end) = (s.t.first()?.span.start, s.t.last()?.span.end);
                is_skipped(&s).then_some(((start.line, start.column), (end.line, end.column)))
            })
            .collect();
        blank_ranges(text, &ranges)
    });
    blanked.or(slashed).or(numbers).or(plain)
}

/// 숫자에 바로 붙은 형식 글자(`0.1f` BINARY_FLOAT, `1e3D` BINARY_DOUBLE)를 공백으로. 파서는 숫자와 이름으로 읽는다.
/// 떨어져 있거나(`1 f`) 글자가 더 있으면(`1fx`) 형식 글자가 아니다
fn blank_number_suffixes(sql: &str) -> Option<String> {
    let bytes = sql.as_bytes();
    if !bytes.windows(2).any(|w| matches!(w[0], b'0'..=b'9' | b'.') && matches!(w[1], b'f' | b'F' | b'd' | b'D')) {
        return None;
    }
    let tokens = Tokenizer::new(&GenericDialect {}, sql).tokenize_with_location().ok()?;
    let ranges: Vec<TextRange> = tokens
        .windows(2)
        .filter(|w| {
            matches!(w[0].token, Token::Number(_, false))
                && matches!(&w[1].token, Token::Word(x) if x.quote_style.is_none() && matches!(x.value.as_str(), "f" | "F" | "d" | "D"))
        })
        .map(|w| ((w[1].span.start.line, w[1].span.start.column), (w[1].span.end.line, w[1].span.end.column)))
        .collect();
    blank_ranges(sql, &ranges)
}

/// 문자열·주석 밖에서 `/` 만 있는 줄의 `/` 를 `;` 로. 실행할 때와 같이 줄 첫 칸의 `/` 만 본다
fn slash_lines(sql: &str) -> Option<String> {
    let is_slash = |line: &str| line.strip_prefix('/').is_some_and(|rest| rest.trim_matches([' ', '\t', '\r']).is_empty());
    if !sql.split('\n').any(is_slash) {
        return None;
    }
    let tokens = Tokenizer::new(&GenericDialect {}, sql).tokenize_with_location().ok()?;
    let slashes: HashSet<u64> = tokens.iter().filter(|t| t.token == Token::Div && t.span.start.column == 1).map(|t| t.span.start.line).collect();
    let lines: Vec<String> = sql
        .split('\n')
        .enumerate()
        .map(|(i, line)| if is_slash(line) && slashes.contains(&(i as u64 + 1)) { format!(";{}", &line[1..]) } else { line.to_string() })
        .collect();
    Some(lines.join("\n"))
}

/// 파서가 모르는 드문 문법이 든 문장인지
fn is_skipped(s: &Stmt) -> bool {
    let h = s.explain_head();
    is_skipped_kind(s, h) || (0..s.len()).any(|i| is_rare(s, i))
}

/// 문장 종류로 건너뛰는 것: 세션·관리 문장과 Oracle 고유 절이 든 DDL
fn is_skipped_kind(s: &Stmt, h: usize) -> bool {
    let Some(first) = s.word(h) else { return false };
    let first = first.to_ascii_uppercase();
    let at = h + 1;
    match first.as_str() {
        "ALTER" if s.one_of(at, &["SESSION", "SYSTEM", "USER"]) => true,
        "ALTER" if s.is(at, "TABLE") => s.name_end(at + 1).is_some_and(|k| {
            (s.one_of(k, &["ADD", "MODIFY"]) && s.open(k + 1))
                || s.is(k, "MOVE")
                || (s.one_of(k, &["TRUNCATE", "SPLIT", "EXCHANGE", "MERGE", "COALESCE"]) && s.one_of(k + 1, &["PARTITION", "SUBPARTITION", "PARTITIONS"]))
        }),
        "ALTER" if s.is(at, "INDEX") => {
            s.name_end(at + 1).is_some_and(|k| s.one_of(k, &["REBUILD", "COALESCE", "UNUSABLE", "VISIBLE", "INVISIBLE"]))
        }
        "LOCK" => s.is(at, "TABLE") && s.find(at, s.len(), NONE, &["MODE"]).is_some(),
        "PURGE" => s.one_of(at, &["TABLE", "INDEX", "RECYCLEBIN", "DBA_RECYCLEBIN", "TABLESPACE"]),
        "FLASHBACK" => s.one_of(at, &["TABLE", "DATABASE", "PLUGGABLE", "STANDBY"]),
        "RENAME" => s.any_word(at) && s.is(at + 1, "TO") && s.any_word(at + 2) && s.len() == at + 3,
        "ALTER" => is_skipped_alter(s, at),
        "GRANT" => is_role_grant(s, at, "TO") || is_directory_grant(s, at, "TO"),
        "REVOKE" => {
            is_role_grant(s, at, "FROM") || is_directory_grant(s, at, "FROM") || (s.len() > at + 5 && s.seq(s.len() - 2, &["CASCADE", "CONSTRAINTS"]))
        }
        "DROP" => (s.is(at, "TABLE") && (at..s.len()).any(|k| s.seq(k, &["CASCADE", "CONSTRAINTS"]))) || is_skipped_drop(s, at),
        "TRUNCATE" => s.is(at, "TABLE") && s.name_end(at + 1).is_some_and(|k| is_truncate_tail(s, k)),
        "SET" => s.one_of(at, &["CONSTRAINT", "CONSTRAINTS"]) && s.any_word(at + 1) && s.one_of(s.len() - 1, &["IMMEDIATE", "DEFERRED"]),
        "CREATE" => is_skipped_create(s, at),
        _ => false,
    }
}

/// 파서가 모르는 `DROP`: (오브젝트 종류, 이름 뒤에 올 수 있는 것). 이름만 있는 문장은 "" 로 적는다.
/// 적힌 모양과 끝까지 같을 때만 건너뛰므로 이름이 빠지거나 뒤가 틀린 문장은 오류로 남는다
const DROPS: &[(&str, &[&str])] = &[
    ("USER", &["", "CASCADE"]),
    ("PROFILE", &["", "CASCADE"]),
    ("SYNONYM", &["", "FORCE"]),
    ("PUBLIC SYNONYM", &["", "FORCE"]),
    ("DIRECTORY", &[""]),
    ("CONTEXT", &[""]),
    ("LIBRARY", &[""]),
    ("DATABASE LINK", &[""]),
    ("PUBLIC DATABASE LINK", &[""]),
    ("PACKAGE", &[""]),
    ("PACKAGE BODY", &[""]),
    ("TYPE BODY", &[""]),
    ("TYPE", &["FORCE", "VALIDATE"]),
    ("MATERIALIZED VIEW LOG ON", &[""]),
    ("MATERIALIZED VIEW", &["", "PRESERVE TABLE"]),
    ("VIEW", &["CASCADE CONSTRAINTS"]),
    ("INDEX", &["ONLINE", "FORCE", "ONLINE FORCE"]),
    (
        "TABLESPACE",
        &[
            "",
            "INCLUDING CONTENTS",
            "INCLUDING CONTENTS CASCADE CONSTRAINTS",
            "INCLUDING CONTENTS AND DATAFILES",
            "INCLUDING CONTENTS AND DATAFILES CASCADE CONSTRAINTS",
            "INCLUDING CONTENTS KEEP DATAFILES",
            "INCLUDING CONTENTS KEEP DATAFILES CASCADE CONSTRAINTS",
        ],
    ),
];

/// i 부터 공백으로 나눈 단어들이 차례로 나오면 그 끝(exclusive)
fn phrase_end(s: &Stmt, i: usize, phrase: &str) -> Option<usize> {
    let mut k = i;
    for w in phrase.split_whitespace() {
        if !s.is(k, w) {
            return None;
        }
        k += 1;
    }
    Some(k)
}

fn is_skipped_drop(s: &Stmt, at: usize) -> bool {
    DROPS.iter().any(|(kind, tails)| {
        let Some(mut k) = phrase_end(s, at, kind) else { return false };
        // `IF EXISTS` (23ai)
        k = phrase_end(s, k, "IF EXISTS").unwrap_or(k);
        s.name_end(k).is_some_and(|name| tails.iter().any(|t| phrase_end(s, name, t) == Some(s.len())))
    })
}

/// 파서가 모르는 `ALTER`: 관리 오브젝트와 다시 컴파일
fn is_skipped_alter(s: &Stmt, at: usize) -> bool {
    let named = |kind: &str| phrase_end(s, at, kind).and_then(|k| s.name_end(k));
    let then = |kind: &str, words: &[&str]| named(kind).is_some_and(|k| s.one_of(k, words));
    then("ROLE", &["IDENTIFIED", "NOT"])
        || then("PROFILE", &["LIMIT"])
        || then("DATABASE LINK", &["CONNECT"])
        || then("PUBLIC DATABASE LINK", &["CONNECT"])
        || then("TRIGGER", &["ENABLE", "DISABLE", "COMPILE", "RENAME"])
        || ["VIEW", "PROCEDURE", "FUNCTION", "PACKAGE", "TYPE"].iter().any(|kind| then(kind, &["COMPILE"]))
        || then("MATERIALIZED VIEW", &["REFRESH", "COMPILE", "ENABLE", "DISABLE", "CONSIDER", "PARALLEL", "NOPARALLEL", "CACHE", "NOCACHE"])
        || then("TABLESPACE", &["ADD", "DROP", "RENAME", "ONLINE", "OFFLINE", "READ", "BEGIN", "END", "RESIZE", "AUTOEXTEND", "COALESCE", "LOGGING", "NOLOGGING", "DEFAULT", "SHRINK", "RETENTION"])
        || (s.is(at, "DATABASE") && s.one_of(at + 1, &["OPEN", "MOUNT", "DATAFILE", "TEMPFILE", "DEFAULT", "ARCHIVELOG", "NOARCHIVELOG", "FLASHBACK", "BACKUP", "RECOVER", "ADD", "DROP", "RENAME", "CLOSE", "FORCE", "SET", "CHARACTER"]))
}

/// `{DROP [ALL] | REUSE} STORAGE [CASCADE]`, 앞에 `{PRESERVE | PURGE} MATERIALIZED VIEW LOG`. 문장 끝까지 맞아야 한다
fn is_truncate_tail(s: &Stmt, from: usize) -> bool {
    let log = ["PRESERVE MATERIALIZED VIEW LOG", "PURGE MATERIALIZED VIEW LOG"].iter().find_map(|p| phrase_end(s, from, p));
    let k = log.unwrap_or(from);
    let storage = ["DROP STORAGE", "DROP ALL STORAGE", "REUSE STORAGE"].iter().find_map(|p| phrase_end(s, k, p));
    let k = storage.unwrap_or(k);
    (log.is_some() || storage.is_some()) && (k == s.len() || phrase_end(s, k, "CASCADE") == Some(s.len()))
}

/// `GRANT READ, WRITE ON DIRECTORY d TO ...`
fn is_directory_grant(s: &Stmt, from: usize, to: &str) -> bool {
    let Some(on) = s.find(from, s.len(), NONE, &["ON"]).filter(|&on| s.is(on + 1, "DIRECTORY")) else { return false };
    let privileges = on > from && (from..on).all(|k| if (k - from) % 2 == 0 { s.one_of(k, &["READ", "WRITE", "EXECUTE", "ALL"]) } else { s.sym(k, &Token::Comma) });
    privileges && !s.sym(on - 1, &Token::Comma) && s.any_word(on + 2) && s.is(on + 3, to) && s.any_word(on + 4)
}

/// `GRANT 역할[, ...] TO ...`, `GRANT CREATE SESSION TO ...` (오브젝트 권한의 ON 이 없는 것)
fn is_role_grant(s: &Stmt, from: usize, to: &str) -> bool {
    const SYSTEM: &[&str] = &[
        "CREATE", "ALTER", "DROP", "SELECT", "INSERT", "UPDATE", "DELETE", "EXECUTE", "READ", "UNLIMITED", "DEBUG", "FLASHBACK", "ADMINISTER",
        "EXEMPT", "GRANT", "MANAGE", "BECOME", "ANALYZE", "COMMENT", "LOCK", "UNDER", "GLOBAL", "FORCE", "RESTRICTED",
    ];
    let Some(end) = s.find(from, s.len(), NONE, &[to]) else { return false };
    if s.find(from, end, NONE, &["ON"]).is_some() {
        return false;
    }
    let mut start = from;
    for k in from..=end {
        if k < end && !s.sym(k, &Token::Comma) {
            if !s.any_word(k) {
                return false;
            }
            continue;
        }
        if k == start || (k - start > 1 && !s.one_of(start, SYSTEM)) {
            return false;
        }
        start = k + 1;
    }
    true
}

fn is_skipped_create(s: &Stmt, at: usize) -> bool {
    let mut k = at;
    if s.seq(k, &["OR", "REPLACE"]) {
        k += 2;
    }
    let mods = k;
    while s.one_of(k, &["PUBLIC", "EDITIONABLE", "NONEDITIONABLE", "FORCE", "NOFORCE", "NO", "GLOBAL", "PRIVATE", "TEMPORARY", "UNIQUE", "BITMAP", "MATERIALIZED"]) {
        k += 1;
    }
    let has = |w: &str| (mods..k).any(|i| s.is(i, w));
    if s.is(k, "SYNONYM") || (k == at && s.is(k, "USER")) {
        return true;
    }
    // 관리 오브젝트: 이름과 그 뒤의 첫 단어까지 맞는 것만
    let then = |kind: &str, from: usize, words: &[&str]| phrase_end(s, from, kind).and_then(|e| s.name_end(e)).is_some_and(|e| s.one_of(e, words));
    let space = k + usize::from(s.one_of(k, &["BIGFILE", "SMALLFILE", "UNDO"]));
    if then("ROLE", k, &["IDENTIFIED", "NOT"])
        || then("PROFILE", k, &["LIMIT"])
        || then("DIRECTORY", k, &["AS", "SHARING"])
        || then("CONTEXT", k, &["USING"])
        || then("DATABASE LINK", k, &["CONNECT", "USING"])
        || then("TABLESPACE", space, &["DATAFILE", "TEMPFILE", "EXTENT", "BLOCKSIZE", "LOGGING", "NOLOGGING"])
    {
        return true;
    }
    if s.is(k, "VIEW") && has("MATERIALIZED") {
        if s.is(k + 1, "LOG") {
            return true;
        }
        let end = s.find(k, s.len(), NONE, &["AS"]).unwrap_or(s.len());
        return s.find(k + 2, end, NONE, &["REFRESH", "BUILD", "NEVER", "TABLESPACE", "PARALLEL", "NOPARALLEL", "ENABLE", "DISABLE", "CACHE", "NOCACHE"]).is_some();
    }
    if s.is(k, "VIEW") {
        return ["FORCE", "NOFORCE", "EDITIONABLE", "NONEDITIONABLE"].iter().any(|w| has(w));
    }
    if !s.one_of(k, &["TABLE", "INDEX"]) {
        return false;
    }
    // 컬럼 목록 안의 이름이 아니라 절로 쓴 것만: `TABLESPACE ts`, `PARTITION BY RANGE (...)`
    (k + 2..s.len()).any(|i| {
        let clause = !matches!(s.tok(i - 1), Some(Token::LParen | Token::Comma | Token::Period));
        clause
            && ((s.is(i, "TABLESPACE") && s.any_word(i + 1))
                || (s.seq(i, &["PARTITION", "BY"]) && s.one_of(i + 2, &["RANGE", "LIST", "HASH", "REFERENCE", "SYSTEM", "CONSISTENT", "PARTITIONSET"])))
    })
}

/// i 번째 토큰에서 시작하는, 파서가 모르는 드문 절이나 함수
fn is_rare(s: &Stmt, i: usize) -> bool {
    let Some(word) = s.word(i) else { return false };
    if s.after_dot(i) {
        return false;
    }
    let mut buf = [0u8; 32];
    let call = s.closed(i + 1);
    // 함수 호출의 인수 자리에 그 단어가 있는지
    let inside = |words: &[&str]| call.and_then(|c| s.find(i + 2, c, i + 1, words)).is_some();
    match upper(word, &mut buf) {
        "MODEL" => {
            let (o, end) = (s.outer[i], s.end_of(s.outer[i]));
            let clause = |w: &str, by: bool| {
                (i + 1..end).any(|k| s.outer[k] == o && s.is(k, w) && if by { s.is(k + 1, "BY") && s.open(k + 2) } else { s.open(k + 1) })
            };
            clause("DIMENSION", true) && clause("MEASURES", false)
        }
        "PIVOT" => (s.is(i + 1, "XML") && s.open(i + 2)) || call.is_some_and(|c| is_rare_pivot(s, i + 1, c)),
        "UNPIVOT" => (s.one_of(i + 1, &["INCLUDE", "EXCLUDE"]) && s.is(i + 2, "NULLS")) || call.is_some_and(|c| is_rare_unpivot(s, i + 1, c)),
        "JSON_TABLE" => call.is_some_and(|c| is_rare_json_table(s, i + 1, c)),
        "JSON_TRANSFORM" => call.is_some(),
        // `FROM t NESTED doc COLUMNS (...)`. JSON_TABLE 안의 `NESTED PATH '$' COLUMNS` 는 아니다
        "NESTED" => i > 0 && s.ends_operand(i - 1) && !s.is(i + 1, "PATH") && s.name_end(i + 1).is_some_and(|k| s.is(k, "COLUMNS")),
        "XMLTABLE" => inside(&["PASSING", "COLUMNS"]),
        "XMLQUERY" | "XMLEXISTS" => inside(&["PASSING"]),
        "XMLSERIALIZE" | "XMLPARSE" => call.is_some() && s.one_of(i + 2, &["CONTENT", "DOCUMENT"]),
        "XMLROOT" => inside(&["VERSION"]),
        "XMLPI" => call.is_some() && s.one_of(i + 2, &["NAME", "EVALNAME"]),
        "XMLCAST" => inside(&["AS"]),
        // 파티션 외부 조인: `t PARTITION BY (c) RIGHT OUTER JOIN u`
        "PARTITION" => {
            s.is(i + 1, "BY") && s.closed(i + 2).is_some_and(|c| s.one_of(c + 1, &["LEFT", "RIGHT", "FULL", "ON", "USING"])) && !s.one_of(0, &["CREATE", "ALTER"])
        }
        "EXCLUDE" => {
            i > 0
                && s.one_of(i - 1, &["ROW", "PRECEDING", "FOLLOWING"])
                && (s.seq(i + 1, &["CURRENT", "ROW"]) || s.one_of(i + 1, &["GROUP", "TIES"]) || s.seq(i + 1, &["NO", "OTHERS"]))
        }
        "FILTER" => i > 0 && s.sym(i - 1, &Token::RParen) && call.is_some() && s.is(i + 2, "WHERE"),
        "VERSIONS" => i > 0 && s.ends_operand(i - 1) && ((s.is(i + 1, "BETWEEN") && s.one_of(i + 2, &["SCN", "TIMESTAMP"])) || s.seq(i + 1, &["PERIOD", "FOR"])),
        "AS" => s.seq(i + 1, &["OF", "PERIOD", "FOR"]),
        "INTO" => i > 0 && s.is(i - 1, "INSERT") && s.open(i + 1) && s.one_of(i + 2, &["SELECT", "WITH"]),
        // 함수 본문의 `;` 와 그 뒤의 SELECT 까지 한 문장으로 묶인 것만 ([`statements`])
        "WITH" => i == s.explain_head() && s.one_of(i + 1, &["FUNCTION", "PROCEDURE"]) && s.any_word(i + 2) && s.t.iter().any(|t| t.token == Token::SemiColon),
        w if ["CLUSTER_", "FEATURE_", "PREDICTION"].iter().any(|p| w.starts_with(p)) => inside(&["USING"]),
        _ => false,
    }
}

/// 여는 괄호 o 안의 항목들: 쉼표로 나눈 [시작, 끝)
fn items(s: &Stmt, o: usize, c: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = o + 1;
    for k in o + 1..=c {
        if k == c || (s.outer[k] == o && s.sym(k, &Token::Comma)) {
            out.push((from, k));
            from = k + 1;
        }
    }
    out
}

/// `PIVOT (... FOR (a, b) IN ...)`, `IN (10 d10)` (AS 없는 별칭)
fn is_rare_pivot(s: &Stmt, o: usize, c: usize) -> bool {
    let Some(f) = s.find(o + 1, c, o, &["FOR"]) else { return false };
    if s.open(f + 1) {
        return true;
    }
    let Some(list) = s.find(f, c, o, &["IN"]).map(|k| k + 1) else { return false };
    let Some(end) = s.closed(list) else { return false };
    items(s, list, end).iter().any(|&(a, b)| b - a == 2 && (s.string(a) || s.number(a)) && s.any_word(a + 1))
}

/// `UNPIVOT ((a, b) FOR ...)`, `IN (sal AS 'S')`
fn is_rare_unpivot(s: &Stmt, o: usize, c: usize) -> bool {
    if s.open(o + 1) {
        return true;
    }
    let Some(list) = s.find(o + 1, c, o, &["IN"]).map(|k| k + 1) else { return false };
    let Some(end) = s.closed(list) else { return false };
    s.open(list + 1) || items(s, list, end).iter().any(|&(a, b)| b - a == 3 && s.is(a + 1, "AS") && (s.string(a + 2) || s.number(a + 2)))
}

/// 파서가 아는 컬럼 모양(`이름 자료형 [EXISTS] PATH '...' [값 ON EMPTY] [값 ON ERROR]`)을 벗어난 JSON_TABLE
fn is_rare_json_table(s: &Stmt, o: usize, c: usize) -> bool {
    let Some(columns) = s.find(o + 1, c, o, &["COLUMNS"]) else { return false };
    if !s.open(columns + 1) || (o + 1..columns).any(|k| s.outer[k] == o && (s.seq(k, &["FORMAT", "JSON"]) || s.is(k, "ON"))) {
        return true;
    }
    (columns..c).filter(|&k| s.is(k, "COLUMNS")).any(|k| {
        let Some(end) = s.closed(k + 1) else { return !s.open(k + 1) };
        items(s, k + 1, end).iter().any(|&(a, b)| {
            if a >= b || s.is(a, "NESTED") || s.seq(a + 1, &["FOR", "ORDINALITY"]) {
                return false;
            }
            let own = |w: &str| (a + 1..b).find(|&i| s.outer[i] == k + 1 && s.is(i, w));
            s.any_word(a)
                && match own("PATH") {
                    None => b - a == 1 || s.type_end(a + 1) == Some(b),
                    Some(p) => p == a + 1 || own("FORMAT").is_some() || own("WRAPPER").is_some() || own("SCALARS").is_some() || own("MISMATCH").is_some() || own("TRUNCATE").is_some(),
                }
        })
    })
}

/// 짧은 단어를 할당 없이 대문자로. 길거나 ASCII 가 아니면 빈 문자열
fn upper<'b>(word: &str, buf: &'b mut [u8; 32]) -> &'b str {
    let b = word.as_bytes();
    if b.len() > buf.len() || !word.is_ascii() {
        return "";
    }
    for (d, s) in buf.iter_mut().zip(b) {
        *d = s.to_ascii_uppercase();
    }
    std::str::from_utf8(&buf[..b.len()]).unwrap_or("")
}

// ---------------------------------------------------------------- 바꾸기

/// 끼워 넣는 것: 새 토큰이나, 옮겨 온 원래 토큰 범위
#[derive(Clone)]
enum Ins {
    Tok(Token, Span),
    Range(usize, usize),
}

/// 한 문장에 대한 편집. 번호는 모두 원래 토큰 번호다
struct Edits<'s, 'a> {
    s: &'s Stmt<'a>,
    drop: Vec<bool>,
    replace: HashMap<usize, Token>,
    /// 그 토큰 앞에 넣을 것 (문장 끝은 len)
    before: HashMap<usize, Vec<Ins>>,
    /// 제자리에서는 빼고 다른 곳에 넣은 범위: 시작 → 끝(exclusive)
    moved: HashMap<usize, usize>,
    changed: bool,
    /// 파서가 `AS OF` 를 읽게 바꿨는지
    versioned: bool,
}

/// [`rewrite`] 의 결과
pub struct Rewritten {
    pub tokens: Vec<TokenWithSpan>,
    /// `FOR SYSTEM_TIME AS OF` 를 받는 방언([`OracleVersioned`])이 필요한지
    pub versioned: bool,
    /// 문법으로 인정해 지우거나 바꾼 단어 (소문자): 키워드 오타로 보지 않는다
    pub words: HashSet<String>,
}

/// Oracle 고유 문법을 파서가 받는 모양으로 바꾼 토큰. 바꿀 것이 없으면 받은 토큰 그대로다.
pub fn rewrite(tokens: Vec<TokenWithSpan>) -> Rewritten {
    let mut out: Vec<TokenWithSpan> = Vec::new();
    let (mut versioned, mut words) = (false, HashSet::new());
    let mut copied = 0;
    for (a, b) in statements(&tokens) {
        let s = Stmt::new(solid(&tokens[a..b]));
        let mut e = Edits::new(&s);
        e.run();
        if !e.changed {
            continue;
        }
        versioned |= e.versioned;
        for i in (0..s.len()).filter(|&i| e.drop[i] || e.replace.contains_key(&i)) {
            if let Some(w) = s.word(i) {
                words.insert(w.to_lowercase());
            }
        }
        out.extend_from_slice(&tokens[copied..a]);
        e.emit(0, s.len(), true, &mut out);
        copied = b;
    }
    if copied == 0 && out.is_empty() {
        return Rewritten { tokens, versioned, words };
    }
    out.extend_from_slice(&tokens[copied..]);
    Rewritten { tokens: out, versioned, words }
}

/// 날짜 함수의 단위 (문서의 time_unit)
const TIME_UNITS: &[&str] =
    &["YEAR", "MONTH", "DAY", "WEEK", "QUARTER", "HOUR", "MINUTE", "SECOND", "MILLISECOND", "MICROSECOND", "NANOSECOND"];

/// 컬럼이 아니라 키워드인 인수: (함수, 몇째 인수, 받는 이름). 23ai 이후의 함수들.
/// 편집기의 `ORACLE_KEYWORD_ARGS`(frontend/src/utils/sqlDateparts.ts)와 같게 유지한다
const KEYWORD_ARGS: &[(&str, usize, &[&str])] = &[
    ("VECTOR_DISTANCE", 2, &["COSINE", "DOT", "EUCLIDEAN", "L2", "EUCLIDEAN_SQUARED", "L2_SQUARED", "HAMMING", "MANHATTAN", "L1", "JACCARD"]),
    ("TO_VECTOR", 2, &["FLOAT32", "FLOAT64", "INT8", "BINARY"]),
    ("TO_VECTOR", 3, &["DENSE", "SPARSE"]),
    ("TIME_BUCKET", 3, &["START", "END"]),
    ("FUZZY_MATCH", 0, &["LEVENSHTEIN", "DAMERAU_LEVENSHTEIN", "JARO_WINKLER", "BIGRAM", "TRIGRAM", "WHOLE_WORD_MATCH", "LONGEST_COMMON_SUBSTRING"]),
    ("FUZZY_MATCH", 3, &["UNSCALED", "RELATE_TO_SHORTER", "EDIT_TOLERANCE"]),
    ("PHONIC_ENCODE", 0, &["DOUBLE_METAPHONE", "DOUBLE_METAPHONE_ALT"]),
    ("DATEADD", 0, TIME_UNITS),
    ("DATEDIFF", 0, TIME_UNITS),
    ("TIMESTAMPDIFF", 0, TIME_UNITS),
];

#[cfg(test)]
pub(crate) fn keyword_arg_functions() -> impl Iterator<Item = &'static str> {
    KEYWORD_ARGS.iter().map(|(f, ..)| *f)
}

/// 다음 절을 시작하거나 끝내는 단어: 그 앞의 예약어 모양 단어는 이름이다 (`FROM emp limit WHERE`)
const AFTER_NAME: &[&str] = &[
    "FROM", "WHERE", "ON", "ORDER", "GROUP", "INNER", "CROSS", "NATURAL", "AND", "OR", "IS", "IN", "LIKE", "BETWEEN", "NOT", "AS", "DESC", "ASC",
    "UNION", "MINUS", "INTERSECT", "CONNECT",
];

const QUERY_END: &[&str] = &[
    "ORDER", "UNION", "INTERSECT", "MINUS", "EXCEPT", "FETCH", "OFFSET", "FOR", "HAVING", "CONNECT", "START", "MODEL", "WINDOW", "QUALIFY",
];

impl<'s, 'a> Edits<'s, 'a> {
    fn new(s: &'s Stmt<'a>) -> Self {
        Edits { s, drop: vec![false; s.len()], replace: HashMap::new(), before: HashMap::new(), moved: HashMap::new(), changed: false, versioned: false }
    }

    /// i 번째 토큰의 위치. 끝을 넘으면 마지막 토큰의 위치
    fn span(&self, i: usize) -> Span {
        self.s.t.get(i).or(self.s.t.last()).map_or(Span::empty(), |t| t.span)
    }

    fn drop(&mut self, from: usize, to: usize) {
        self.drop[from..to].fill(true);
        self.changed |= from < to;
    }

    fn set(&mut self, i: usize, token: Token) {
        self.replace.insert(i, token);
        self.changed = true;
    }

    fn insert(&mut self, at: usize, token: Token) {
        let span = self.span(at);
        self.before.entry(at).or_default().push(Ins::Tok(token, span));
        self.changed = true;
    }

    fn word(&mut self, at: usize, word: &str) {
        self.insert(at, Token::make_keyword(word));
    }

    /// [from, to) 를 at 앞에 넣는다
    fn copy(&mut self, at: usize, from: usize, to: usize) {
        self.before.entry(at).or_default().push(Ins::Range(from, to));
        self.changed = true;
    }

    /// [from, to) 를 제자리에서 뺀다 (다른 곳에 copy 한 범위)
    fn detach(&mut self, from: usize, to: usize) {
        self.moved.insert(from, to);
        self.changed = true;
    }

    /// 토큰 i 를 문자열로 (컬럼이 아닌 이름)
    fn literal(&mut self, i: usize) {
        self.set(i, Token::SingleQuotedString(String::new()));
    }

    fn emit(&self, from: usize, to: usize, inserts_at_end: bool, out: &mut Vec<TokenWithSpan>) {
        let insert = |k: usize, out: &mut Vec<TokenWithSpan>| {
            for ins in self.before.get(&k).into_iter().flatten() {
                match ins {
                    Ins::Tok(token, span) => out.push(TokenWithSpan { token: token.clone(), span: *span }),
                    Ins::Range(a, b) => self.emit(*a, *b, false, out),
                }
            }
        };
        let mut k = from;
        while k < to {
            if k > from || inserts_at_end {
                insert(k, out);
            }
            if let Some(&end) = self.moved.get(&k).filter(|_| k > from || inserts_at_end) {
                k = end;
                continue;
            }
            if !self.drop[k] {
                let t = self.s.t[k];
                out.push(TokenWithSpan { token: self.replace.get(&k).unwrap_or(&t.token).clone(), span: t.span });
            }
            k += 1;
        }
        if inserts_at_end {
            insert(to, out);
        }
    }

    fn run(&mut self) {
        let head = self.s.explain_head();
        self.drop(0, head);
        self.statement(head);
        for i in head..self.s.len() {
            self.token(i);
        }
    }

    // ------------------------------------------------------------ 문장 단위

    fn statement(&mut self, h: usize) {
        let s = self.s;
        let dml = s.one_of(h, &["INSERT", "UPDATE", "DELETE", "MERGE"]);
        if !dml {
            return self.for_update(h);
        }
        let mut end = s.len();
        if let Some(log) = self.log_errors(h, end) {
            self.drop(log, end);
            end = log;
        }
        if s.is(h, "INSERT") {
            if s.one_of(h + 1, &["ALL", "FIRST"]) {
                return self.insert_all(h, end);
            }
            let target = self.insert_target(h + 1);
            self.returning(h, end, target);
        } else {
            self.returning(h, end, None);
        }
        if s.one_of(h, &["UPDATE", "MERGE"]) {
            self.defaults(h, end);
        }
        if s.is(h, "MERGE") {
            self.merge(h, end);
        }
    }

    /// 문장 끝의 `LOG ERRORS [INTO t] [('tag')] [REJECT LIMIT n]` 의 시작
    fn log_errors(&self, h: usize, end: usize) -> Option<usize> {
        let s = self.s;
        let log = (h..end).rev().find(|&k| s.outer[k] == NONE && s.seq(k, &["LOG", "ERRORS"]))?;
        let mut k = log + 2;
        if s.is(k, "INTO") {
            k = s.name_end(k + 1)?;
        }
        if s.open(k) {
            k = s.closed(k)? + 1;
        }
        if s.seq(k, &["REJECT", "LIMIT"]) && (s.is(k + 2, "UNLIMITED") || s.number(k + 2)) {
            k += 3;
        }
        (k == end).then_some(log)
    }

    /// `INTO t [PARTITION (p)] [별칭] [(a.c, ...)]` 에서 파서가 모르는 부분을 지운다. 돌려주는 값은 (테이블 이름 범위, 별칭)
    fn insert_target(&mut self, into: usize) -> Option<(usize, usize, Option<usize>)> {
        let s = self.s;
        if !s.is(into, "INTO") {
            return None;
        }
        let name = s.name_end(into + 1)?;
        let mut k = name;
        if s.one_of(k, &["PARTITION", "SUBPARTITION"]) {
            if let Some(c) = s.closed(k + 1) {
                self.drop(k, c + 1);
                k = c + 1;
            }
        }
        const NOT_ALIAS: &[&str] = &["VALUES", "SELECT", "WITH", "SET", "DEFAULT", "PARTITION", "SUBPARTITION", "AS", "BY", "RETURNING", "RETURN", "LOG", "OVERRIDING"];
        let alias = s.any_word(k) && !s.one_of(k, NOT_ALIAS) && (s.open(k + 1) || s.one_of(k + 1, &["VALUES", "SELECT", "WITH"]));
        // `INSERT INTO t (c)` 의 t 는 별칭이 아니다. 별칭 뒤 괄호가 컬럼 목록인지는 VALUES/SELECT 가 이어지는지로 본다
        let list = if alias { k + 1 } else { k };
        let after = s.closed(list).map_or(list, |c| c + 1);
        if !s.one_of(after, &["VALUES", "SELECT", "WITH"]) && !s.open(after) {
            return Some((into + 1, name, None));
        }
        if alias {
            // 지운 별칭은 오타 검사의 '아는 단어'가 되지 않게 옮긴 것으로 처리한다
            self.detach(k, k + 1);
        }
        if let Some(c) = s.closed(list) {
            self.unqualify(list, c);
        }
        Some((into + 1, name, alias.then_some(k)))
    }

    /// 컬럼 목록 `(e.a, e.b)` 의 한정자를 지운다
    fn unqualify(&mut self, o: usize, c: usize) {
        for (a, b) in items(self.s, o, c) {
            if b - a == 3 && self.s.any_word(a) && self.s.sym(a + 1, &Token::Period) {
                self.drop(a, a + 2);
            }
        }
    }

    /// `RETURNING 식, ... INTO :a, ...`: INTO 부터 지운다. INSERT 는 파서가 대상 테이블을 식의 범위로 보지 않으므로
    /// 식을 `SELECT 식 FROM 대상` 으로 따로 검사한다
    fn returning(&mut self, h: usize, end: usize, insert: Option<(usize, usize, Option<usize>)>) {
        let s = self.s;
        let Some(r) = s.find(h + 1, end, NONE, &["RETURNING", "RETURN"]) else { return };
        let Some(into) = s.find(r + 1, end, NONE, &["INTO"]) else { return };
        let list = if into >= 2 && s.seq(into - 2, &["BULK", "COLLECT"]) { into - 2 } else { into };
        let targets = (into + 1..end).all(|k| {
            let comma = s.sym(k, &Token::Comma);
            comma || matches!(s.tok(k), Some(Token::Word(_) | Token::Number(..) | Token::Period | Token::Colon | Token::Placeholder(_)))
        });
        if list == r + 1 || into + 1 >= end || !targets || s.sym(end - 1, &Token::Comma) {
            return;
        }
        self.drop(list, end);
        if let Some((a, b, alias)) = insert {
            let n = s.len();
            self.insert(n, Token::SemiColon);
            let span = self.span(r);
            self.before.entry(n).or_default().push(Ins::Tok(Token::make_keyword("SELECT"), span));
            self.copy(n, r + 1, list);
            self.word(n, "FROM");
            self.copy(n, a, b);
            if let Some(k) = alias {
                self.copy(n, k, k + 1);
            }
            self.detach(r, list);
        } else if s.is(r, "RETURN") {
            self.set(r, Token::make_keyword("RETURNING"));
        }
    }

    /// `SET c = DEFAULT`, `SET (a, b) = (DEFAULT, 1)`, MERGE 의 `VALUES (..., DEFAULT)`: DEFAULT 는 컬럼이 아니다.
    /// WHERE 나 식 안에서는 서버가 받지 않으므로 그대로 둔다
    fn defaults(&mut self, h: usize, end: usize) {
        let s = self.s;
        let mut in_set = false;
        for i in h + 1..end {
            if s.outer[i] == NONE && s.one_of(i, &["SET", "WHERE", "WHEN", "DELETE", "RETURNING", "RETURN"]) {
                in_set = s.is(i, "SET");
            }
            if !s.is(i, "DEFAULT") {
                continue;
            }
            let o = s.outer[i];
            let item = matches!(s.tok(i - 1), Some(Token::Comma | Token::LParen)) && matches!(s.tok(i + 1), Some(Token::Comma | Token::RParen));
            let value = if o == NONE {
                let last = i + 1 == end || s.sym(i + 1, &Token::Comma) || s.one_of(i + 1, &["WHERE", "WHEN", "DELETE", "RETURNING", "RETURN", "LOG"]);
                in_set && last && s.sym(i - 1, &Token::Eq)
            } else {
                let row = in_set && o > 1 && s.outer[o] == NONE && s.sym(o - 1, &Token::Eq) && s.sym(o - 2, &Token::RParen);
                item && (row || (s.is(h, "MERGE") && o > 0 && s.is(o - 1, "VALUES")))
            };
            if value {
                self.set(i, Token::make_keyword("NULL"));
            }
        }
    }

    /// MERGE 의 `UPDATE SET ... [WHERE 조건] [DELETE WHERE 조건]`, `INSERT ... VALUES ... [WHERE 조건]`:
    /// 조건을 `WHEN ... AND 조건 THEN` 자리로 옮긴다. INSERT 컬럼의 한정자는 지운다
    fn merge(&mut self, h: usize, end: usize) {
        let s = self.s;
        let end = s.find(h, end, NONE, &["RETURNING", "RETURN"]).unwrap_or(end);
        let Some(on) = s.find(h, end, NONE, &["ON"]) else { return };
        let mut at = s.find(on, end, NONE, &["WHEN"]);
        while let Some(when) = at {
            let next = s.find(when + 1, end, NONE, &["WHEN"]);
            let stop = next.unwrap_or(end);
            at = next;
            let Some(then) = s.find(when, stop, NONE, &["THEN"]) else { continue };
            let insert = s.is(then + 1, "INSERT");
            if insert {
                if let Some(c) = s.closed(then + 2) {
                    self.unqualify(then + 2, c);
                }
            } else if !s.is(then + 1, "UPDATE") {
                continue;
            }
            let delete = (then + 2..stop).find(|&k| !insert && s.outer[k] == NONE && s.seq(k, &["DELETE", "WHERE"]));
            let first = s.find(then + 2, delete.unwrap_or(stop), NONE, &["WHERE"]).map(|w| (w, w + 1, delete.unwrap_or(stop)));
            let conditions: Vec<_> = first.into_iter().chain(delete.map(|d| (d, d + 2, stop))).collect();
            if conditions.iter().any(|&(_, a, b)| a >= b) {
                continue;
            }
            for (from, a, b) in conditions {
                self.word(then, "AND");
                self.copy(then, a, b);
                self.detach(from, b);
            }
        }
    }

    /// `INSERT ALL|FIRST [WHEN 조건 THEN] INTO t [(..)] [VALUES (..)] ... 서브쿼리`:
    /// `SELECT 조건, 값 FROM (서브쿼리); SELECT 1 FROM t` 로 검사한다
    fn insert_all(&mut self, h: usize, end: usize) {
        let s = self.s;
        let mut exprs: Vec<(usize, usize)> = Vec::new();
        let mut tables: Vec<(usize, usize)> = Vec::new();
        let mut k = h + 2;
        loop {
            if s.is(k, "WHEN") {
                let Some(then) = s.find(k, end, NONE, &["THEN"]).filter(|&t| t > k + 1) else { return };
                exprs.push((k + 1, then));
                k = then + 1;
            } else if s.is(k, "ELSE") && !tables.is_empty() {
                k += 1;
            }
            if !s.is(k, "INTO") {
                break;
            }
            let Some(name) = s.name_end(k + 1) else { return };
            tables.push((k + 1, name));
            k = name;
            if s.one_of(k, &["PARTITION", "SUBPARTITION"]) {
                let Some(c) = s.closed(k + 1) else { return };
                k = c + 1;
            }
            if let Some(c) = s.closed(k).filter(|_| !s.one_of(k + 1, &["SELECT", "WITH"])) {
                k = c + 1;
            }
            if s.is(k, "VALUES") {
                let Some(c) = s.closed(k + 1).filter(|&c| c > k + 2) else { return };
                exprs.push((k + 2, c));
                k = c + 1;
            }
        }
        if tables.is_empty() || k >= end || !(s.one_of(k, &["SELECT", "WITH"]) || s.open(k)) {
            return;
        }
        self.detach(h, k);
        let span = self.span(h);
        let at = self.before.entry(h).or_default();
        at.push(Ins::Tok(Token::make_keyword("SELECT"), span));
        if exprs.is_empty() {
            at.push(Ins::Tok(Token::Number("1".into(), false), span));
        }
        for (n, &(a, b)) in exprs.iter().enumerate() {
            if n > 0 {
                at.push(Ins::Tok(Token::Comma, span));
            }
            at.push(Ins::Range(a, b));
        }
        self.word(k, "FROM");
        self.insert(k, Token::LParen);
        let n = s.len();
        self.insert(n, Token::RParen);
        for (a, b) in tables {
            self.insert(n, Token::SemiColon);
            self.word(n, "SELECT");
            self.insert(n, Token::Number("1".into(), false));
            self.word(n, "FROM");
            self.copy(n, a, b);
        }
    }

    /// `FOR UPDATE [OF a, b.c] [NOWAIT | WAIT n | SKIP LOCKED]`: OF 의 컬럼을 ORDER BY 자리로 옮겨 검사하고 WAIT 를 지운다
    fn for_update(&mut self, h: usize) {
        let s = self.s;
        let n = s.len();
        let Some(f) = (h + 1..n).rev().find(|&k| s.outer[k] == NONE && s.seq(k, &["FOR", "UPDATE"])) else { return };
        let mut k = f + 2;
        let of = s.is(k, "OF").then_some(k);
        if of.is_some() {
            loop {
                let Some(e) = s.name_end(k + 1) else { return };
                k = e;
                if !s.sym(k, &Token::Comma) {
                    break;
                }
            }
        }
        let columns = k;
        let wait = s.is(k, "WAIT") && s.number(k + 1);
        k += if wait || s.seq(k, &["SKIP", "LOCKED"]) { 2 } else { usize::from(s.is(k, "NOWAIT")) };
        if k != n {
            return;
        }
        if wait {
            self.drop(columns, columns + 2);
        }
        if let Some(of) = of {
            if s.find(h, f, NONE, &["FETCH", "OFFSET", "UNION", "MINUS", "INTERSECT", "EXCEPT"]).is_some() {
                return self.drop(of, columns);
            }
            if (h..f).any(|k| s.outer[k] == NONE && (s.seq(k, &["ORDER", "BY"]) || s.seq(k, &["ORDER", "SIBLINGS", "BY"]))) {
                self.insert(f, Token::Comma);
            } else {
                self.word(f, "ORDER");
                self.word(f, "BY");
            }
            self.copy(f, of + 1, columns);
            self.detach(of, columns);
        }
    }

    // ------------------------------------------------------------ 토큰 단위

    fn token(&mut self, i: usize) {
        let s = self.s;
        // `^=` (같지 않음)
        if s.sym(i, &Token::Caret) && s.sym(i + 1, &Token::Eq) && self.span(i).end == self.span(i + 1).start {
            self.set(i, Token::Neq);
            return self.drop(i + 1, i + 2);
        }
        let Some(word) = s.word(i) else { return };
        let mut buf = [0u8; 32];
        let w = upper(word, &mut buf);
        if s.after_dot(i) {
            // `t.interval`, `x.extract('/a')`: 점 뒤는 언제나 이름이다
            if matches!(w, "EXTRACT" | "INTERVAL" | "TRIM" | "STRUCT" | "TOP") {
                self.quote(i);
            }
            return;
        }
        let prev_operand = i > 0 && s.ends_operand(i - 1);
        let after_paren = i > 0 && s.sym(i - 1, &Token::RParen);
        match w {
            "UNIQUE" if i > 0 => {
                let count = s.open(i - 1) && i > 1 && s.is(i - 2, "COUNT");
                if s.is(i - 1, "SELECT") || (count && !s.open(i + 1)) {
                    self.set(i, Token::make_keyword("DISTINCT"));
                }
            }
            "KEEP" if after_paren && s.open(i + 1) && s.is(i + 2, "DENSE_RANK") && s.one_of(i + 3, &["FIRST", "LAST"]) && s.seq(i + 4, &["ORDER", "BY"]) => {
                // 같은 모양의 `WITHIN GROUP (ORDER BY ...)` 로
                self.set(i, Token::make_keyword("WITHIN"));
                self.word(i + 1, "GROUP");
                self.drop(i + 2, i + 4);
            }
            // `(a - b) DAY(9) TO SECOND(6)`
            "DAY" | "YEAR" if after_paren => {
                if let Some(e) = s.interval_qualifier(i) {
                    self.drop(i, e);
                }
            }
            "AT" if prev_operand && s.is(i + 1, "LOCAL") => self.drop(i, i + 2),
            "INTERVAL" => match s.interval_qualifier(i + 1) {
                Some(e) => self.drop(i + 1, e),
                None => self.soft_name(i),
            },
            "TIMESTAMP" => {
                let k = s.skip_precision(i + 1);
                if s.seq(k, &["WITH", "LOCAL", "TIME", "ZONE"]) {
                    self.drop(k + 1, k + 2);
                }
            }
            "CAST" => self.cast(i),
            "TO_NUMBER" | "TO_DATE" | "TO_TIMESTAMP" | "TO_TIMESTAMP_TZ" | "TO_DSINTERVAL" | "TO_YMINTERVAL" | "TO_BINARY_DOUBLE" | "TO_BINARY_FLOAT" | "TO_BOOLEAN" => {
                if let Some((d, on)) = s.closed(i + 1).and_then(|c| self.conversion_default(i + 2, c, i + 1)) {
                    self.set(d, Token::Comma);
                    self.drop(on, on + 3);
                }
            }
            "VALIDATE_CONVERSION" | "TREAT" => {
                let Some(c) = s.closed(i + 1) else { return };
                let Some(a) = s.find(i + 3, c, i + 1, &["AS"]) else { return };
                if let Some(e) = s.type_end(a + 1).filter(|&e| e == c || s.sym(e, &Token::Comma)) {
                    self.drop(a, e);
                }
            }
            "JSON_VALUE" | "JSON_QUERY" | "JSON_EXISTS" | "JSON_OBJECT" | "JSON_ARRAY" | "JSON_ARRAYAGG" | "JSON_OBJECTAGG" | "JSON_SERIALIZE"
            | "JSON_MERGEPATCH" | "JSON_SCALAR" => {
                if let Some(c) = s.closed(i + 1) {
                    self.json(i + 1, c, w.starts_with("JSON_OBJECT"));
                }
            }
            "XMLELEMENT" | "XMLATTRIBUTES" | "XMLFOREST" | "XMLCOLATTVAL" => self.xml(i, w == "XMLELEMENT"),
            "IS" if prev_operand => self.is_condition(i),
            "ANY" | "SOME" | "ALL" if i > 0 => {
                let compared = matches!(s.tok(i - 1), Some(Token::Eq | Token::Neq | Token::Lt | Token::LtEq | Token::Gt | Token::GtEq));
                if let Some(c) = s.closed(i + 1).filter(|_| compared && !s.one_of(i + 2, &["SELECT", "WITH"])) {
                    if items(s, i + 1, c).len() > 1 {
                        self.insert(i + 2, Token::LParen);
                        self.insert(c, Token::RParen);
                    }
                }
            }
            "TRUNCATE" if i > 1 && s.seq(i - 2, &["ON", "OVERFLOW"]) => {
                let k = if s.string(i + 1) { i + 2 } else { i + 1 };
                if s.sym(k, &Token::RParen) {
                    self.word(k, "WITH");
                    self.word(k, "COUNT");
                }
            }
            // `LAG(sal IGNORE NULLS, 1, 0)`
            "IGNORE" | "RESPECT" if prev_operand && s.is(i + 1, "NULLS") && s.sym(i + 2, &Token::Comma) => self.drop(i, i + 2),
            // `NTH_VALUE(sal, 2) FROM FIRST OVER (...)`
            "FROM" if after_paren && s.one_of(i + 1, &["FIRST", "LAST"]) && (s.one_of(i + 2, &["IGNORE", "RESPECT"]) || (s.is(i + 2, "OVER") && s.open(i + 3))) => {
                self.drop(i, i + 2)
            }
            "LEADING" | "TRAILING" | "BOTH" if i > 1 && s.open(i - 1) && s.is(i - 2, "TRIM") && s.is(i + 1, "FROM") => self.drop(i, i + 2),
            "USING" if s.one_of(i + 1, &["NCHAR_CS", "CHAR_CS"]) && s.sym(i + 2, &Token::RParen) => self.drop(i, i + 2),
            "LIKEC" | "LIKE2" | "LIKE4" if i > 0 && (prev_operand || s.is(i - 1, "NOT")) => {
                let operand = s.string(i + 1) || s.number(i + 1) || s.open(i + 1) || (s.any_word(i + 1) && !s.one_of(i + 1, AFTER_NAME));
                if operand {
                    self.set(i, Token::make_keyword("LIKE"));
                }
            }
            "NUMBER" if s.open(i + 1) => {
                if s.sym(i + 2, &Token::Mul) && (s.sym(i + 3, &Token::Comma) || s.sym(i + 3, &Token::RParen)) {
                    self.set(i + 2, Token::Number("38".into(), false));
                }
                if s.sym(i + 3, &Token::Comma) && s.sym(i + 4, &Token::Minus) && s.number(i + 5) && s.sym(i + 6, &Token::RParen) {
                    self.drop(i + 4, i + 5);
                }
            }
            "CHAR" | "VARCHAR" | "CHARACTER" if s.open(i + 1) && s.number(i + 2) && s.one_of(i + 3, &["CHAR", "BYTE"]) && s.sym(i + 4, &Token::RParen) => {
                self.drop(i + 3, i + 4)
            }
            "NATIONAL" if s.one_of(i + 1, &["CHAR", "CHARACTER"]) => self.drop(i, i + 1),
            "FETCH" => self.fetch(i),
            "SEARCH" | "CYCLE" if after_paren => {
                if let Some(e) = self.recursive_clause(i) {
                    self.drop(i, e);
                }
            }
            "CURSOR" | "MULTISET" if s.closed(i + 1).is_some() && s.one_of(i + 2, &["SELECT", "WITH"]) => self.drop(i, i + 1),
            "AS" if prev_operand && s.is(i + 1, "OF") && s.one_of(i + 2, &["TIMESTAMP", "SCN"]) && i + 3 < s.len() => {
                self.word(i, "FOR");
                self.word(i, "SYSTEM_TIME");
                self.drop(i + 2, i + 3);
                self.versioned = true;
            }
            "PARTITION" | "SUBPARTITION" if i > 0 && s.any_word(i - 1) && s.is(i + 1, "FOR") => {
                if let Some(c) = s.closed(i + 2) {
                    self.drop(i, c + 1);
                }
            }
            "SAMPLE" if prev_operand => {
                let o = i + 1 + usize::from(s.is(i + 1, "BLOCK"));
                if let Some(c) = s.closed(o).filter(|_| s.number(o + 1)) {
                    let seed = if s.is(c + 1, "SEED") { s.closed(c + 2) } else { None };
                    self.drop(i, seed.unwrap_or(c) + 1);
                }
            }
            // 인라인 뷰의 `WITH READ ONLY`
            "WITH" if (s.seq(i + 1, &["READ", "ONLY"]) || s.seq(i + 1, &["CHECK", "OPTION"])) && s.sym(i + 3, &Token::RParen) => self.drop(i, i + 3),
            "HAVING" => self.having(i),
            "DETERMINISTIC" if prev_operand && matches!(s.tok(i + 1), Some(Token::RParen | Token::Comma)) => {
                let o = s.outer[i];
                if o != NONE && o > 0 && s.word(o - 1).is_some_and(|f| f.to_ascii_uppercase().starts_with("APPROX_")) {
                    self.drop(i, i + 1);
                }
            }
            "LIMIT" | "OFFSET" | "TOP" | "FORMAT" | "WINDOW" | "SETTINGS" | "SEMI" | "ANTI" | "SORT" | "GLOBAL" | "STRUCT" | "TRIM" => self.soft_name(i),
            "VECTOR_DISTANCE" | "TO_VECTOR" | "TIME_BUCKET" | "FUZZY_MATCH" | "PHONIC_ENCODE" | "DATEADD" | "DATEDIFF" | "TIMESTAMPDIFF" if !s.after_dot(i) => {
                let Some(c) = s.closed(i + 1) else { return };
                // `TIME_BUCKET(d, i, o ON OVERFLOW ROUND)`, `TIME_BUCKET(d, i, o LAST DAY OF MONTH)`
                if w == "TIME_BUCKET" && c > i + 6 {
                    if s.seq(c - 3, &["ON", "OVERFLOW"]) && s.one_of(c - 1, &["ROUND", "ERROR"]) {
                        self.drop(c - 3, c);
                    } else if s.seq(c - 4, &["LAST", "DAY", "OF", "MONTH"]) {
                        self.drop(c - 4, c);
                    }
                }
                // `FUZZY_MATCH(..., EDIT_TOLERANCE 2)`
                if w == "FUZZY_MATCH" && c > i + 3 && s.is(c - 2, "EDIT_TOLERANCE") && s.number(c - 1) {
                    self.literal(c - 2);
                    self.drop(c - 1, c);
                }
                let args = items(s, i + 1, c);
                for (_, n, names) in KEYWORD_ARGS.iter().filter(|(f, ..)| *f == w) {
                    if let Some(&(a, _)) = args.get(*n).filter(|(a, b)| b - a == 1 && s.one_of(*a, names)) {
                        self.literal(a);
                    }
                }
            }
            _ => {}
        }
    }

    /// 이름으로 쓴 단어에 따옴표를 붙인다 (파서가 키워드로 읽지 않게)
    fn quote(&mut self, i: usize) {
        if let Some(w) = self.s.word(i) {
            self.set(i, Token::make_word(w, Some('"')));
        }
    }

    /// 파서만 예약어로 아는 단어(`limit`, `top`, `interval` 등)를 컬럼 이름이나 별칭으로 쓴 것
    fn soft_name(&mut self, i: usize) {
        let s = self.s;
        let name = match s.tok(i + 1) {
            None => i > 0,
            Some(
                Token::Comma | Token::RParen | Token::Period | Token::Eq | Token::Neq | Token::Lt | Token::LtEq | Token::Gt | Token::GtEq | Token::StringConcat,
            ) => true,
            _ => {
                s.one_of(i + 1, AFTER_NAME)
                    || (s.one_of(i + 1, &["JOIN", "LEFT", "RIGHT", "FULL"]) && !s.one_of(i, &["SEMI", "ANTI", "GLOBAL"]))
            }
        };
        if name {
            self.quote(i);
        }
    }

    /// [from, to) 안의 `DEFAULT 식 ON CONVERSION ERROR`: (DEFAULT, ON) 위치
    fn conversion_default(&self, from: usize, to: usize, o: usize) -> Option<(usize, usize)> {
        let s = self.s;
        let d = s.find(from, to, o, &["DEFAULT"])?;
        let on = s.find(d, to, o, &["ON"])?;
        (d > from && on > d + 1 && s.seq(on, &["ON", "CONVERSION", "ERROR"])).then_some((d, on))
    }

    /// `CAST(x AS 형 [DEFAULT d ON CONVERSION ERROR] [, 형식 [, nls]])` → `CAST((x, d, 형식) AS 형)`
    fn cast(&mut self, i: usize) {
        let s = self.s;
        let Some(c) = s.closed(i + 1) else { return };
        let Some(a) = s.find(i + 3, c, i + 1, &["AS"]) else { return };
        let Some(e) = s.type_end(a + 1).filter(|&e| e < c) else { return };
        let mut k = e;
        let mut parts = Vec::new();
        if s.is(k, "DEFAULT") {
            let Some((d, on)) = self.conversion_default(k - 1, c, i + 1).filter(|&(d, _)| d == e) else { return };
            parts.push((d + 1, on));
            k = on + 3;
        }
        if s.sym(k, &Token::Comma) && k + 1 < c {
            parts.push((k + 1, c));
        } else if k != c {
            return;
        }
        self.insert(i + 2, Token::LParen);
        for (from, to) in parts {
            self.insert(a, Token::Comma);
            self.copy(a, from, to);
        }
        self.insert(a, Token::RParen);
        self.detach(e, c);
    }

    /// JSON 함수의 절을 지운다. `DEFAULT 식`, `PASSING 식` 은 인수로 남긴다
    fn json(&mut self, o: usize, c: usize, object: bool) {
        let s = self.s;
        let mut k = o + 1;
        while k < c {
            if s.outer[k] != o {
                k += 1;
                continue;
            }
            let start = s.sym(k - 1, &Token::LParen) || s.sym(k - 1, &Token::Comma);
            if object && s.sym(k, &Token::Colon) {
                self.set(k, Token::make_keyword("VALUE"));
            } else if object && start && s.is(k, "KEY") && (s.string(k + 1) || s.any_word(k + 1)) && !s.is(k + 1, "VALUE") {
                self.drop(k, k + 1);
            } else if object && s.is(k, "IS") && s.string(k - 1) && !s.one_of(k + 1, &["NULL", "NOT", "JSON"]) {
                self.set(k, Token::make_keyword("VALUE"));
            } else if !start && s.ends_operand(k - 1) && !s.is(k - 1, "VALUE") {
                if let Some(e) = self.json_clause(k, c) {
                    k = e;
                    continue;
                }
            }
            k += 1;
        }
    }

    /// k 에서 시작하는 JSON 절을 처리하고 끝(exclusive)을 돌려준다. 절이 아니면 None
    fn json_clause(&mut self, k: usize, c: usize) -> Option<usize> {
        let s = self.s;
        let o = s.outer[k];
        if s.is(k, "DEFAULT") {
            let on = s.find(k, c, o, &["ON"]).filter(|&on| on > k + 1 && s.one_of(on + 1, &["ERROR", "EMPTY"]))?;
            self.set(k, Token::Comma);
            self.drop(on, on + 2);
            return Some(on + 2);
        }
        if s.is(k, "PASSING") {
            const CLAUSES: &[&str] = &["RETURNING", "TRUE", "FALSE", "ERROR", "NULL", "EMPTY", "DEFAULT", "WITH", "WITHOUT", "TYPE"];
            // `식 AS "v"` 의 목록. AS 이름 뒤가 쉼표면 이어지고, 아니면 끝이다
            let mut from = k + 1;
            loop {
                let a = s.find(from, c, o, &["AS"]).filter(|&a| a > from && s.any_word(a + 1))?;
                if from == k + 1 {
                    self.set(k, Token::Comma);
                }
                self.drop(a, a + 2);
                if !s.sym(a + 2, &Token::Comma) {
                    return (a + 2 == c || s.one_of(a + 2, CLAUSES)).then_some(a + 2);
                }
                from = a + 3;
            }
        }
        let e = if s.is(k, "RETURNING") {
            s.type_end(k + 1)?
        } else if s.seq(k, &["FORMAT", "JSON"]) {
            k + 2
        } else if s.one_of(k, &["WITH", "WITHOUT"]) {
            let mut e = k + 1;
            if s.seq(e, &["UNIQUE", "KEYS"]) {
                e + 2
            } else {
                e += usize::from(s.one_of(e, &["CONDITIONAL", "UNCONDITIONAL"]));
                e += usize::from(s.is(e, "ARRAY"));
                s.is(e, "WRAPPER").then_some(e + 1)?
            }
        } else if s.one_of(k, &["ALLOW", "DISALLOW"]) && s.is(k + 1, "SCALARS") {
            k + 2
        } else if s.is(k, "TYPE") && s.open(k + 1) && s.one_of(k + 2, &["STRICT", "LAX"]) {
            s.closed(k + 1)? + 1
        } else if s.one_of(k, &["NULL", "ERROR", "EMPTY", "TRUE", "FALSE", "ABSENT"]) {
            let on = k + 1 + usize::from(s.is(k, "EMPTY") && s.one_of(k + 1, &["ARRAY", "OBJECT"]));
            (s.is(on, "ON") && s.one_of(on + 1, &["ERROR", "EMPTY", "NULL", "MISMATCH"])).then_some(on + 2)?
        } else if s.one_of(k, &["PRETTY", "ASCII", "ORDERED", "STRICT", "TRUNCATE"]) {
            k + 1
        } else {
            return None;
        };
        self.drop(k, e);
        Some(e)
    }

    /// XMLELEMENT 의 태그 이름은 컬럼이 아니다. `값 AS "이름"` 의 이름은 지운다
    fn xml(&mut self, i: usize, element: bool) {
        let s = self.s;
        let Some(c) = s.closed(i + 1) else { return };
        if element {
            let mut tag = i + 2;
            if s.one_of(tag, &["ENTITYESCAPING", "NOENTITYESCAPING"]) && !s.sym(tag + 1, &Token::Comma) {
                self.drop(tag, tag + 1);
                tag += 1;
            }
            if s.one_of(tag, &["NAME", "EVALNAME"]) && !matches!(s.tok(tag + 1), Some(Token::Comma | Token::RParen)) {
                self.drop(tag, tag + 1);
                tag = if s.is(tag, "NAME") { tag + 1 } else { c };
            }
            if s.any_word(tag) && matches!(s.tok(tag + 1), Some(Token::Comma | Token::RParen)) {
                self.literal(tag);
            }
        }
        for (a, b) in items(s, i + 1, c) {
            if b >= a + 3 && s.is(b - 2, "AS") && s.any_word(b - 1) {
                self.drop(b - 2, b);
            }
        }
    }

    /// `IS [NOT] NAN | INFINITE | JSON ... | OF TYPE (...)` → `IS [NOT] NULL`
    fn is_condition(&mut self, i: usize) {
        let s = self.s;
        let k = i + 1 + usize::from(s.is(i + 1, "NOT"));
        let end = if s.one_of(k, &["NAN", "INFINITE"]) {
            k + 1
        } else if s.is(k, "JSON") {
            let mut e = k + 1;
            loop {
                if s.one_of(e, &["STRICT", "LAX", "VALUE", "ARRAY", "OBJECT", "SCALAR"]) {
                    e += 1;
                } else if s.seq(e, &["FORMAT", "JSON"]) || (s.one_of(e, &["ALLOW", "DISALLOW"]) && s.is(e + 1, "SCALARS")) {
                    e += 2;
                } else if s.one_of(e, &["WITH", "WITHOUT"]) && s.seq(e + 1, &["UNIQUE", "KEYS"]) {
                    e += 3;
                } else {
                    break e;
                }
            }
        } else if s.is(k, "OF") {
            let Some(c) = s.closed(k + 1 + usize::from(s.is(k + 1, "TYPE"))) else { return };
            c + 1
        } else {
            return;
        };
        self.set(k, Token::make_keyword("NULL"));
        self.drop(k + 1, end);
    }

    /// `FETCH [APPROX] FIRST (식) ROWS ...`: 파서는 숫자만 받는다
    fn fetch(&mut self, i: usize) {
        let s = self.s;
        let mut k = i + 1;
        if s.one_of(k, &["APPROX", "APPROXIMATE", "EXACT"]) {
            self.drop(k, k + 1);
            k += 1;
        }
        if !s.one_of(k, &["FIRST", "NEXT"]) {
            return;
        }
        let from = k + 1;
        let Some(to) = s.find(from, s.end_of(s.outer[i]), s.outer[i], &["ROW", "ROWS", "PERCENT"]) else { return };
        // 다른 절로 넘어간 것은 식이 아니다. 식의 양 끝은 값이어야 한다
        if to < from + 2 || !s.ends_operand(to - 1) || s.find(from, to, s.outer[i], QUERY_END).is_some() || s.find(from, to, s.outer[i], &["SELECT", "FROM", "WHERE"]).is_some() {
            return;
        }
        self.insert(from, Token::Number("1".into(), false));
        self.drop(from, to);
    }

    /// 재귀 CTE 의 `SEARCH DEPTH FIRST BY c SET o`, `CYCLE c SET f TO 'Y' DEFAULT 'N'` 의 끝(exclusive)
    fn recursive_clause(&self, i: usize) -> Option<usize> {
        let s = self.s;
        let search = s.is(i, "SEARCH");
        if search && !(s.one_of(i + 1, &["DEPTH", "BREADTH"]) && s.seq(i + 2, &["FIRST", "BY"])) {
            return None;
        }
        let from = if search { i + 4 } else { i + 1 };
        let set = s.find(from, s.end_of(s.outer[i]), s.outer[i], &["SET"]).filter(|&k| k > from)?;
        let columns = (from..set).all(|k| s.any_word(k) || s.sym(k, &Token::Comma));
        if !columns || !s.any_word(set + 1) {
            return None;
        }
        if search {
            return Some(set + 2);
        }
        let value = |k: usize| s.string(k) || s.number(k);
        (s.is(set + 2, "TO") && value(set + 3) && s.is(set + 4, "DEFAULT") && value(set + 5)).then_some(set + 6)
    }

    /// GROUP BY 앞에 쓴 HAVING: GROUP BY 를 앞으로 옮긴다
    fn having(&mut self, i: usize) {
        let s = self.s;
        let o = s.outer[i];
        let end = s.end_of(o);
        let stop = s.find(i + 1, end, o, QUERY_END).unwrap_or(end);
        let Some(g) = s.find(i + 2, stop, o, &["GROUP"]).filter(|&g| s.is(g + 1, "BY")) else { return };
        self.copy(i, g, stop);
        self.detach(g, stop);
    }
}

// ---------------------------------------------------------------- 방언

/// GenericDialect 에 테이블 버전(`t FOR SYSTEM_TIME AS OF 식`)을 더한 것. `t AS OF TIMESTAMP 식 별칭` 의 식과 별칭을
/// 파서가 가르게 한다. [`Rewritten::versioned`] 일 때만 쓴다.
/// sqlparser 를 올리면 `GenericDialect` 가 재정의한 메서드가 아래에 모두 있는지 확인한다
#[derive(Debug)]
pub struct OracleVersioned;

const GENERIC: GenericDialect = GenericDialect {};

macro_rules! generic {
    ($($name:ident)*) => {
        $(fn $name(&self) -> bool {
            GENERIC.$name()
        })*
    };
}

impl Dialect for OracleVersioned {
    /// 파서가 방언을 물으면 GenericDialect 라고 답한다
    fn dialect(&self) -> TypeId {
        TypeId::of::<GenericDialect>()
    }
    fn supports_timestamp_versioning(&self) -> bool {
        true
    }
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        GENERIC.is_delimited_identifier_start(ch)
    }
    fn is_identifier_start(&self, ch: char) -> bool {
        GENERIC.is_identifier_start(ch)
    }
    fn is_identifier_part(&self, ch: char) -> bool {
        GENERIC.is_identifier_part(ch)
    }
    fn parse_prefix(&self, parser: &mut Parser) -> Option<Result<Expr, ParserError>> {
        GENERIC.parse_prefix(parser)
    }
    generic! {
        supports_unicode_string_literal supports_group_by_expr supports_group_by_with_modifier supports_connect_by
        supports_match_recognize supports_start_transaction_modifier supports_window_function_null_treatment_arg
        supports_dictionary_syntax supports_window_clause_named_window_reference supports_parenthesized_set_variables
        supports_select_wildcard_except support_map_literal_syntax allow_extract_custom allow_extract_single_quotes
        supports_create_index_with_clause supports_explain_with_utility_options supports_limit_comma
        supports_asc_desc_in_column_definition supports_try_convert supports_comment_on supports_load_extension
        supports_named_fn_args_with_assignment_operator supports_struct_literal supports_empty_projections
        supports_nested_comments supports_user_host_grantee supports_string_escape_constant
        supports_array_typedef_with_brackets supports_match_against
    }
}

#[cfg(test)]
mod tests;
