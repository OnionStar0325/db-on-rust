//! 수동 커밋 모드에서 쓰는 SQL 문장 분류 (첫 키워드 기준의 보수적 판정)

use crate::model::DatabaseKind;

/// 앞쪽 공백과 주석(`--`, `/* */`)을 건너뛴 본문
fn body(sql: &str) -> &str {
    let mut s = sql;
    loop {
        let t = s.trim_start();
        if let Some(rest) = t.strip_prefix("--") {
            s = rest.find('\n').map_or("", |i| &rest[i + 1..]);
        } else if let Some(rest) = t.strip_prefix("/*") {
            s = rest.find("*/").map_or("", |i| &rest[i + 2..]);
        } else {
            return t;
        }
    }
}

/// 소문자 단어 목록 (식별자 문자 기준으로 자른다)
fn words(sql: &str) -> Vec<String> {
    sql.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

/// 행을 바꾸는 DML 문장인지 (첫 키워드가 INSERT/UPDATE/DELETE/MERGE/REPLACE/UPSERT).
/// 반영된 행 수를 드라이버의 "마지막 변경 수"로 읽을 때, DDL 등 그 값을 갱신하지 않는 문장을 걸러내는 데 쓴다.
pub fn is_dml_sql(sql: &str) -> bool {
    matches!(
        words(body(sql)).first().map(String::as_str),
        Some("insert" | "update" | "delete" | "merge" | "replace" | "upsert")
    )
}

/// 데이터를 바꾸지 않고 잠금도 잡지 않는 조회 문장인지.
/// 수동 커밋 모드에서 이런 문장은 트랜잭션을 새로 열지 않고, 커밋할 변경으로 세지 않는다.
/// 판정이 애매하면(데이터를 바꾸는 CTE, `SELECT ... INTO`, `FOR UPDATE` 등) false 다.
pub fn is_read_only_sql(sql: &str) -> bool {
    let w = words(body(sql));
    let Some(first) = w.first() else { return true };
    let reads = matches!(first.as_str(), "select" | "with" | "show" | "explain" | "describe" | "desc" | "values" | "table");
    let writes = w.iter().any(|x| {
        matches!(x.as_str(), "insert" | "update" | "delete" | "merge" | "into" | "for" | "lock" | "create" | "drop" | "alter" | "truncate")
    });
    reads && !writes
}

/// 첫 키워드가 SELECT 나 WITH 인 조회문인지
pub fn is_query_sql(sql: &str) -> bool {
    matches!(words(body(sql)).first().map(String::as_str), Some("select" | "with"))
}

/// Oracle: 취소하면 세이브포인트로 되돌려야 하는 문장인지 (행이나 잠금을 바꾸는 문장과 PL/SQL).
/// DDL 은 스스로 커밋하고, `SET TRANSACTION` 은 트랜잭션의 첫 문장이어야 해서 세이브포인트를 앞에 둘 수 없다
pub fn oracle_undoable(sql: &str) -> bool {
    matches!(
        words(body(sql)).first().map(String::as_str),
        Some("insert" | "update" | "delete" | "merge" | "begin" | "declare" | "call" | "lock")
    ) || is_oracle_locking_select(sql)
}

/// Oracle 의 `SELECT ... FOR UPDATE` 인지. 문자열(q 따옴표 포함), 따옴표 이름, 주석 안의 글자는 보지 않는다
pub fn is_oracle_locking_select(sql: &str) -> bool {
    locking_tail(sql).is_some()
}

/// `SELECT ... FOR UPDATE` 에서 마지막 `FOR UPDATE` 뒤의 단어들. 그런 문장이 아니면 None
fn locking_tail(sql: &str) -> Option<Vec<String>> {
    let contains = |word: &[u8]| sql.as_bytes().windows(word.len()).any(|w| w.eq_ignore_ascii_case(word));
    if !contains(b"update") || !matches!(words(body(sql).trim_start_matches(['(', ' '])).first().map(String::as_str), Some("select" | "with")) {
        return None;
    }
    let plain = crate::plain_q_quotes(sql);
    let mut rest = plain.as_deref().unwrap_or(sql);
    // 문자열과 주석을 뺀 본문
    let mut code = String::with_capacity(rest.len());
    while let Some(at) = rest.find(['\'', '"', '-', '/']) {
        code.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = match tail.as_bytes() {
            [b'-', b'-', ..] => tail.find('\n'),
            [b'/', b'*', ..] => tail.find("*/").map(|e| e + 2),
            [quote @ (b'\'' | b'"'), ..] => tail[1..].find(*quote as char).map(|e| e + 2),
            _ => Some(1),
        };
        // 이름과 문자열이 앞뒤 단어를 잇지 않게 한다 (`FOR "x" UPDATE`)
        code.push_str(if tail.starts_with(['\'', '"']) { " x " } else { " " });
        rest = &tail[end.unwrap_or(tail.len())..];
    }
    code.push_str(rest);
    let mut words = words(&code);
    let at = words.windows(2).rposition(|w| w[0] == "for" && w[1] == "update")?;
    Some(words.split_off(at + 2))
}

/// 잠금을 기다리는 `SELECT ... FOR UPDATE [OF ...] [WAIT n]` 을 짧게 나눠 기다릴 수 있게, 기다림을 뺀 문장과
/// 원래 기다릴 시간(초, None 이면 끝없이)을 돌려준다. NOWAIT, SKIP LOCKED 와 끝부분을 확실히 알 수 없는 문장은 None
pub fn oracle_lock_wait(sql: &str) -> Option<(&str, Option<u64>)> {
    let tail = locking_tail(sql)?;
    let (names, seconds) = match tail.as_slice() {
        [names @ .., wait, n] if wait == "wait" => (names, Some(n.parse::<u64>().ok()?)),
        names => (names, None),
    };
    let only_names = names.is_empty() || names.len() > 1 && names[0] == "of";
    if !only_names || names.iter().any(|w| matches!(w.as_str(), "wait" | "nowait" | "skip" | "locked" | "order")) {
        return None;
    }
    let Some(_) = seconds else { return Some((sql, None)) };
    // `WAIT n` 을 잘라 낸다. 그 뒤에 주석이 있으면 그대로 둔다
    let head = sql.trim_end().trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
    let cut = head.len().checked_sub(4).filter(|&c| head.is_char_boundary(c) && head[c..].eq_ignore_ascii_case("wait"))?;
    let line = head[..cut].rsplit('\n').next().unwrap_or("");
    (!line.contains("--")).then_some((&head[..cut], seconds))
}

/// PostgreSQL 의 행을 잠그는 조회인지: `FOR UPDATE`, `FOR NO KEY UPDATE`, `FOR SHARE`, `FOR KEY SHARE` (CTE 나 서브쿼리 안 포함).
/// 문자열(`E'...'`, 달러 인용 포함), 따옴표 이름, 주석(중첩 포함) 안의 글자는 보지 않는다
pub fn is_postgres_locking_select(sql: &str) -> bool {
    let w = postgres_words(sql);
    let is = |i: usize, word: &str| w.get(i).is_some_and(|x| x.eq_ignore_ascii_case(word));
    (0..w.len()).filter(|&i| is(i, "for")).any(|i| {
        let i = i + 1;
        is(i, "update") || is(i, "share") || (is(i, "key") && is(i + 1, "share")) || (is(i, "no") && is(i + 1, "key") && is(i + 2, "update"))
    })
}

/// PostgreSQL: 앞에 세이브포인트를 둘 수 없는 글인지. 트랜잭션을 열거나 끝내거나 세이브포인트를 다루는 문장이 (여러 문장 중 하나라도) 있으면
/// 앱의 세이브포인트가 사라지거나 사용자의 것을 지우고, `SET TRANSACTION` 과 스냅샷 내보내기는 세이브포인트 안에서 실패한다
pub fn postgres_controls_transaction(sql: &str) -> bool {
    let words = postgres_words(sql);
    words.iter().any(|w| w.eq_ignore_ascii_case("pg_export_snapshot"))
        || words.split(|w| *w == ";").any(|s| {
            let is = |i: usize, word: &str| s.get(i).is_some_and(|x| x.eq_ignore_ascii_case(word));
            ["begin", "start", "commit", "end", "rollback", "abort", "savepoint", "release", "set"].iter().any(|k| is(0, k))
                || (is(0, "prepare") && is(1, "transaction"))
        })
}

/// PostgreSQL: 커밋하는 문장인지. 앞선 오류로 중단된 트랜잭션이면 서버는 이런 문장을 받고 성공처럼 답하면서 롤백한다
pub fn is_postgres_commit(sql: &str) -> bool {
    let w = postgres_words(sql);
    let is = |i: usize, word: &str| w.get(i).is_some_and(|x| x.eq_ignore_ascii_case(word));
    is(0, "commit") || is(0, "end") || is(0, "prepare") && is(1, "transaction")
}

/// PostgreSQL 글의 단어들. 문자열(`E'...'`, 달러 인용 포함), 따옴표 이름, 주석(중첩 포함) 안은 보지 않는다.
/// 문자열, 이름, 기호 자리에는 빈 단어를 넣어 앞뒤가 이어지지 않게 하고, 문장 끝은 `;` 다
fn postgres_words(sql: &str) -> Vec<&str> {
    let b = sql.as_bytes();
    let is_name = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut words = Vec::new();
    let after = |from: usize, end: &str| sql.get(from..).and_then(|s| s.find(end)).map_or(b.len(), |k| from + k + end.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1)) {
            (b'-', Some(b'-')) => i = after(i, "\n"),
            (b'/', Some(b'*')) => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    match &b[i..b.len().min(i + 2)] {
                        b"/*" => (depth, i) = (depth + 1, i + 2),
                        b"*/" => (depth, i) = (depth - 1, i + 2),
                        _ => i += 1,
                    }
                }
            }
            (quote @ (b'\'' | b'"'), _) => {
                let escapes = quote == b'\'' && i > 0 && b[i - 1].eq_ignore_ascii_case(&b'e') && (i < 2 || !is_name(b[i - 2]));
                i += 1;
                while i < b.len() && b[i] != quote {
                    i += if escapes && b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                words.push("");
            }
            (b'$', _) if i == 0 || !is_name(b[i - 1]) => {
                let tag = b[i + 1..].iter().position(|&c| !is_name(c)).map(|k| i + 1 + k).filter(|&k| b[k] == b'$' && !b[i + 1].is_ascii_digit());
                i = tag.map_or(i + 1, |t| after(t + 1, &sql[i..=t]));
                words.push("");
            }
            (c, _) if is_name(c) => {
                let from = i;
                while i < b.len() && is_name(b[i]) {
                    i += 1;
                }
                words.push(&sql[from..i]);
            }
            (b';', _) => {
                words.push(";");
                i += 1;
            }
            (c, _) => {
                if !c.is_ascii_whitespace() {
                    words.push("");
                }
                i += 1;
            }
        }
    }
    words
}

/// 트랜잭션을 열거나 끝내거나 되돌리는 문장인지 (BEGIN/START/COMMIT/ROLLBACK/END/ABORT/RELEASE).
/// 수동 커밋 모드에서 이런 문장 앞에는 트랜잭션을 새로 열지 않는다. SAVEPOINT 는 트랜잭션 안에서만 쓸 수 있으므로 해당하지 않는다
/// (PostgreSQL 의 중단된 트랜잭션에서는 BEGIN 이 실패해 ROLLBACK TO SAVEPOINT 까지 막힌다).
pub fn is_transaction_control(sql: &str) -> bool {
    let w = words(body(sql));
    matches!(
        w.first().map(String::as_str),
        Some("begin" | "start" | "commit" | "rollback" | "end" | "abort" | "release")
    ) && !(w.first().is_some_and(|x| x == "begin") && w.len() > 1 && !matches!(w[1].as_str(), "transaction" | "work" | "tran" | "isolation"))
}

/// 트랜잭션을 끝내는 문장(`COMMIT`, `ROLLBACK`, `END`)인지. `ROLLBACK TO SAVEPOINT` 는 아니다.
pub fn ends_transaction_sql(sql: &str) -> bool {
    let w = words(body(sql));
    match w.first().map(String::as_str) {
        Some("commit") => true,
        Some("end") => w.len() == 1 || w.get(1).is_some_and(|x| x == "transaction" || x == "work"),
        Some("rollback") => !w.iter().any(|x| x == "to"),
        _ => false,
    }
}

/// 커밋하는 문장(`COMMIT`, `END`)인지
pub fn is_commit_sql(sql: &str) -> bool {
    ends_transaction_sql(sql) && words(body(sql)).first().is_some_and(|w| w != "rollback")
}

/// 실패한 문장 때문에 열려 있던 트랜잭션이 사라졌을 때, 앞선 변경이 어떻게 됐는지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionFate {
    /// 문장이 커밋할 수 없는 종류다: 모두 롤백됐다
    RolledBack,
    /// 문장 안에서 커밋했을 수도 있다 (프로시저, 여러 문장)
    Unsure,
    /// 문장이 시작할 때 앞선 변경을 커밋한다 (MySQL 의 DDL 등)
    Committed,
}

/// 실패하면서 트랜잭션을 끝낸 `sql` 이 앞선 변경을 커밋했을 수 있는지. 애매하면 `Unsure` 다
pub fn fate_of_ended_transaction(kind: DatabaseKind, sql: &str) -> TransactionFate {
    let w = words(body(sql));
    let has = |names: &[&str]| w.iter().any(|x| names.contains(&x.as_str()));
    let first = |names: &[&str]| w.first().is_some_and(|x| names.contains(&x.as_str()));
    let plain = first(&["insert", "update", "delete", "merge", "replace", "select", "with", "table", "values", "do", "load"]);
    match kind {
        DatabaseKind::Mysql => {
            let may_commit = ["commit", "call", "execute", "begin", "start", "create", "alter", "drop", "truncate", "rename", "grant", "revoke", "lock", "autocommit"];
            if plain && !has(&may_commit) {
                TransactionFate::RolledBack
            } else if plain || has(&["call", "execute", "begin", "start", "commit"]) {
                TransactionFate::Unsure
            } else {
                TransactionFate::Committed
            }
        }
        DatabaseKind::Mssql => {
            // 프로시저는 배치의 첫 문장이면 EXEC 없이도 부를 수 있다
            let known = plain
                || first(&["set", "declare", "if", "while", "begin", "create", "alter", "drop", "truncate", "print", "raiserror", "throw", "save", "rollback", "use", "waitfor"]);
            if known && !has(&["commit", "exec", "execute"]) { TransactionFate::RolledBack } else { TransactionFate::Unsure }
        }
        _ => TransactionFate::RolledBack,
    }
}

/// 글 어딘가에 COMMIT 이나 ROLLBACK 이 있는지 (여러 문장, TRY/CATCH 포함). 문자열 안의 글자도 센다
pub fn mentions_transaction_end(sql: &str) -> bool {
    words(sql).iter().any(|w| matches!(w.as_str(), "commit" | "rollback"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_statements() {
        for sql in ["SELECT * FROM t", "  -- c\nselect 1", "/* x */ WITH a AS (SELECT 1) SELECT * FROM a", "show tables", "EXPLAIN SELECT 1", ""] {
            assert!(is_read_only_sql(sql), "{sql}");
        }
        for sql in [
            "UPDATE t SET a = 1",
            "select * from t for update",
            "SELECT * INTO new_t FROM t",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "CREATE TABLE t (a int)",
            "BEGIN NULL; END;",
            "call p()",
        ] {
            assert!(!is_read_only_sql(sql), "{sql}");
        }
    }

    #[test]
    fn postgres_locking_selects() {
        for sql in [
            "SELECT * FROM t FOR UPDATE",
            "select id from t for no key update of t nowait",
            "SELECT * FROM t WHERE s = 'it''s' FOR\n/* a /* b */ c */ SHARE SKIP LOCKED",
            "SELECT E'\\'' FROM t FOR KEY -- x\n SHARE;",
            "WITH a AS (SELECT id FROM t FOR UPDATE) SELECT id FROM a",
            "SELECT $1, $x$ it's $x$ FROM \"T\" FOR UPDATE",
            "TABLE t FOR UPDATE",
        ] {
            assert!(is_postgres_locking_select(sql), "{sql}");
        }
        for sql in [
            "SELECT * FROM t",
            "SELECT 'x for update', E'\\' for update' FROM t",
            "SELECT $$ for update $$, $q$ $$ for share $q$ FROM t",
            "SELECT 1 FROM t -- for update",
            "SELECT 1 /* a /* b */ for update */ FROM t",
            "SELECT \"for update\", a AS \"for\", update FROM t",
            "SELECT for_update, updated FROM t",
            "SELECT substring(s FROM 1 FOR 2), share FROM t",
            "SELECT 'unclosed for update",
            "SELECT $a$ unclosed for update",
        ] {
            assert!(!is_postgres_locking_select(sql), "{sql}");
        }
    }

    #[test]
    fn postgres_transaction_control_in_a_text() {
        for sql in [
            "COMMIT",
            "/* a /* b */ */ begin",
            "UPDATE t SET a = 1; -- x\n commit",
            "SELECT ';' ; SAVEPOINT a; SELECT 1",
            "ROLLBACK TO a",
            "release a",
            "SET TRANSACTION READ ONLY",
            "PREPARE TRANSACTION 'x'",
            "SELECT pg_export_snapshot()",
        ] {
            assert!(postgres_controls_transaction(sql), "{sql}");
        }
        for sql in [
            "UPDATE t SET a = 1",
            "SELECT 1; SELECT '; commit; '; SELECT $$; commit; $$ -- ; commit",
            "DO $x$ BEGIN PERFORM 1; END; $x$",
            "SELECT CASE WHEN a THEN 1 END, \"commit\" FROM t; DELETE FROM t",
            "PREPARE p AS SELECT 1",
            "CALL p()",
        ] {
            assert!(!postgres_controls_transaction(sql), "{sql}");
        }
    }

    #[test]
    fn oracle_statements_undone_by_a_cancel() {
        for (sql, undoable) in [
            ("/* x */ update t set a = 1", true),
            ("MERGE INTO t USING d ON (1 = 1) WHEN MATCHED THEN DELETE", true),
            ("SELECT * FROM t FOR UPDATE", true),
            ("LOCK TABLE t IN EXCLUSIVE MODE", true),
            ("SELECT 'for update' FROM t", false),
            ("BEGIN p; END;", true),
            ("CALL p()", true),
            ("CREATE TABLE t (a NUMBER)", false),
            ("SET TRANSACTION READ ONLY", false),
        ] {
            assert_eq!(oracle_undoable(sql), undoable, "{sql}");
        }
    }

    #[test]
    fn oracle_locking_selects() {
        for sql in [
            "SELECT * FROM t FOR UPDATE",
            "-- c\n select id from t where s = 'a''b' for /* x */ update of id wait 3",
            "WITH a AS (SELECT 1 x FROM dual) SELECT * FROM t FOR\nUPDATE SKIP LOCKED",
            "SELECT q'[it's]' FROM t FOR UPDATE NOWAIT",
            "SELECT a-b/c FROM \"T\" FOR UPDATE",
        ] {
            assert!(is_oracle_locking_select(sql), "{sql}");
        }
        for sql in [
            "SELECT * FROM t",
            "SELECT 'x for update' FROM t",
            "SELECT q'[it's for update]' FROM t",
            "SELECT 1 FROM t -- for update",
            "SELECT 1 /* for update */ FROM t",
            "SELECT \"for update\" FROM t",
            "SELECT for_update, x update_date FROM t",
            "UPDATE t SET a = 1",
            "BEGIN FOR r IN (SELECT 1 FROM t FOR UPDATE) LOOP NULL; END LOOP; END;",
            "SELECT 'unclosed for update",
        ] {
            assert!(!is_oracle_locking_select(sql), "{sql}");
        }
    }

    #[test]
    fn oracle_lock_waits() {
        for (sql, expected) in [
            ("SELECT * FROM t FOR UPDATE", Some(("SELECT * FROM t FOR UPDATE", None))),
            ("SELECT * FROM t FOR UPDATE -- wait 5", Some(("SELECT * FROM t FOR UPDATE -- wait 5", None))),
            ("SELECT * FROM t FOR UPDATE OF t.a, \"B\"", Some(("SELECT * FROM t FOR UPDATE OF t.a, \"B\"", None))),
            ("SELECT * FROM t FOR UPDATE wait 60", Some(("SELECT * FROM t FOR UPDATE ", Some(60)))),
            ("SELECT * FROM t FOR UPDATE OF a\nWAIT 5 ", Some(("SELECT * FROM t FOR UPDATE OF a\n", Some(5)))),
            ("SELECT * FROM t FOR UPDATE WAIT 5 -- wait 5", None),
            ("SELECT * FROM t FOR UPDATE WAIT 5 /* x */", None),
            ("SELECT * FROM t FOR UPDATE NOWAIT", None),
            ("SELECT * FROM t FOR UPDATE SKIP LOCKED", None),
            ("SELECT * FROM t FOR UPDATE OF a SKIP LOCKED", None),
            ("SELECT * FROM t FOR UPDATE ORDER BY a", None),
            ("SELECT * FROM t FOR UPDATE x", None),
            ("SELECT * FROM t", None),
        ] {
            assert_eq!(oracle_lock_wait(sql), expected, "{sql}");
        }
    }

    #[test]
    fn fate_of_the_transaction_a_failed_statement_ended() {
        use DatabaseKind::{Mssql, Mysql, Sqlite};
        use TransactionFate::{Committed, RolledBack, Unsure};
        for (kind, sql, fate) in [
            (Mysql, "/* x */ UPDATE t SET a = 1", RolledBack),
            (Mysql, "SELECT * FROM t FOR UPDATE", RolledBack),
            (Mysql, "UPDATE t SET a = 1; COMMIT; SELECT 1", Unsure),
            (Mysql, "CALL p()", Unsure),
            (Mysql, "CREATE TABLE t (a INT)", Committed),
            (Mysql, "LOCK TABLES t WRITE", Committed),
            (Mssql, "INSERT INTO t VALUES (1)", RolledBack),
            (Mssql, "CREATE TABLE t (a INT)", RolledBack),
            (Mssql, "IF 1 = 1 UPDATE t SET a = 1", RolledBack),
            (Mssql, "EXEC p", Unsure),
            (Mssql, "p 1", Unsure),
            (Mssql, "UPDATE t SET a = 1; COMMIT; SELECT 1 / 0", Unsure),
            (Sqlite, "COMMIT", RolledBack),
        ] {
            assert_eq!(fate_of_ended_transaction(kind, sql), fate, "{sql}");
        }
    }

    #[test]
    fn transaction_control_statements() {
        for sql in ["BEGIN", "begin transaction", "START TRANSACTION", "COMMIT", "ROLLBACK TO SAVEPOINT a", "RELEASE SAVEPOINT a", "END"] {
            assert!(is_transaction_control(sql), "{sql}");
        }
        for sql in ["BEGIN NULL; END;", "SAVEPOINT a", "SELECT 1", "UPDATE t SET a = 1", "end_date"] {
            assert!(!is_transaction_control(sql), "{sql}");
        }
    }

    #[test]
    fn transaction_end_statements() {
        for sql in ["COMMIT", "commit work;", "ROLLBACK", "end", "END TRANSACTION"] {
            assert!(ends_transaction_sql(sql), "{sql}");
        }
        assert!(is_commit_sql("-- rollback\ncommit work") && is_commit_sql("END") && !is_commit_sql("/* commit */ ROLLBACK"));
        for sql in ["ROLLBACK TO SAVEPOINT a", "BEGIN NULL; END;", "SELECT 1", "end_date"] {
            assert!(!ends_transaction_sql(sql), "{sql}");
        }
    }
}
