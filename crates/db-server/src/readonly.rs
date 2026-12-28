//! 읽기 전용 접속에서 실행해도 되는 문장인지 판정한다.
//!
//! 실수로 데이터를 바꾸는 것을 막는 장치다. 문장의 단어로 판정하므로 부작용이 있는 함수 호출
//! (`SELECT my_func()`)까지 걸러내지는 못한다. 확실한 보장이 필요하면 DB 계정의 권한을 읽기 전용으로 준다.

use db_core::DatabaseKind;
use sqlparser::tokenizer::{Token, Tokenizer};

use crate::validate::dialect_for;

/// 읽기 전용 접속에서 조회가 아닌 문장을 실행하려 할 때의 오류 메시지
pub const READ_ONLY_ERROR: &str = "read-only connection: only queries (SELECT, SHOW, EXPLAIN ...) can be run";

/// 조회로 시작하는 문장의 첫 단어
const READS: &[&str] = &["select", "with", "show", "explain", "describe", "desc", "values", "table"];
/// 조회로 시작해도 데이터나 스키마를 바꾸는 문장에 들어 있는 단어:
/// 데이터를 바꾸는 CTE, `SELECT ... INTO`, `EXPLAIN ANALYZE <DML>`, 세미콜론 없이 이어 쓴 T-SQL 배치 등
const WRITES: &[&str] = &[
    "insert", "update", "delete", "merge", "into", "create", "drop", "alter", "truncate", "exec", "execute", "call", "grant", "revoke",
];

/// `sql` 의 모든 문장이 조회(또는 트랜잭션 제어)인지.
/// 문자열·주석·따옴표 식별자 안의 단어는 보지 않는다 (`WHERE action = 'delete'` 는 조회다).
/// 토큰으로 나누지 못하는 문장은 `db_core::is_read_only_sql` 의 보수적인 판정을 따른다.
pub fn is_read_only_statement(sql: &str, kind: DatabaseKind) -> bool {
    let dialect = dialect_for(kind);
    // Oracle 의 q 따옴표 안의 단어와 `;` 도 보지 않는다
    let plain = if kind == DatabaseKind::Oracle { db_core::plain_q_quotes(sql) } else { None };
    let sql = plain.as_deref().unwrap_or(sql);
    let Ok(tokens) = Tokenizer::new(dialect.as_ref(), sql).tokenize() else {
        return db_core::is_read_only_sql(sql) || db_core::is_transaction_control(sql);
    };
    tokens.split(|t| matches!(t, Token::SemiColon)).all(|statement| {
        let words: Vec<String> = statement
            .iter()
            .filter_map(|t| match t {
                Token::Word(w) if w.quote_style.is_none() => Some(w.value.to_ascii_lowercase()),
                _ => None,
            })
            .collect();
        let Some(first) = words.first() else { return true }; // 빈 문장 (공백, 주석)
        if READS.contains(&first.as_str()) {
            return !words.iter().any(|w| WRITES.contains(&w.as_str()));
        }
        // BEGIN / COMMIT / ROLLBACK 같은 트랜잭션 제어는 데이터를 바꾸지 않는다 (PL/SQL 블록의 BEGIN 은 해당하지 않는다)
        let text: String = statement.iter().map(|t| t.to_string()).collect();
        db_core::is_transaction_control(&text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ro(sql: &str, kind: DatabaseKind) -> bool {
        is_read_only_statement(sql, kind)
    }

    #[test]
    fn words_in_oracle_q_quotes_are_text() {
        for sql in ["SELECT q'[It's; delete]' FROM dual", "SELECT q'[a 'b drop table' ]' FROM dual"] {
            assert!(ro(sql, DatabaseKind::Oracle), "{sql}");
        }
        assert!(!ro("SELECT q'[a'b]' FROM dual; DELETE FROM t", DatabaseKind::Oracle));
        assert!(!ro("SELECT q'[a 'b delete' ]' FROM t", DatabaseKind::Mysql));
    }

    #[test]
    fn queries_are_allowed() {
        for sql in [
            "SELECT * FROM t",
            "  -- note\nselect 1;",
            "/* x */ WITH a AS (SELECT 1) SELECT * FROM a",
            "SHOW TABLES",
            "EXPLAIN SELECT * FROM t",
            "EXPLAIN QUERY PLAN SELECT * FROM t",
            "DESCRIBE t",
            "VALUES (1), (2)",
            "SELECT 1; SELECT 2;",
            "",
            "   ",
            // 쓰기 단어가 문자열, 주석, 따옴표 식별자, 다른 이름의 일부일 때
            "SELECT * FROM audit WHERE action = 'delete' OR note = 'drop table'",
            "SELECT \"update\", updated_at, created_by FROM t -- insert into x",
            "SELECT REPLACE(name, 'a', 'b') FROM t",
            // 잠금 읽기와 FOR 절은 데이터를 바꾸지 않는다
            "SELECT SUBSTRING(name FROM 1 FOR 3) FROM t",
            "SELECT * FROM t FOR SHARE",
            "COMMIT",
            "ROLLBACK",
            "BEGIN",
        ] {
            assert!(ro(sql, DatabaseKind::Postgres), "{sql}");
        }
        assert!(ro("SELECT name FROM t FOR JSON AUTO", DatabaseKind::Mssql));
        assert!(ro("SELECT `delete` FROM t", DatabaseKind::Mysql));
        // Explain 실행이 쓰는 문장 (app/helpers.ts 의 explainPlan)
        assert!(ro("EXPLAIN PLAN FOR SELECT * FROM t", DatabaseKind::Oracle));
        assert!(ro("SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY())", DatabaseKind::Oracle));
        assert!(ro("SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL", DatabaseKind::Oracle));
    }

    #[test]
    fn writes_are_blocked() {
        for sql in [
            "INSERT INTO t VALUES (1)",
            "UPDATE t SET a = 1",
            "DELETE FROM t",
            "MERGE INTO t USING s ON (t.id = s.id) WHEN MATCHED THEN UPDATE SET a = 1",
            "CREATE TABLE t (a int)",
            "DROP TABLE t",
            "ALTER TABLE t ADD b int",
            "TRUNCATE TABLE t",
            "GRANT SELECT ON t TO u",
            "CALL p()",
            "SET search_path = x",
            "PRAGMA journal_mode = WAL",
            // 조회로 시작하지만 데이터를 바꾸는 문장
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "SELECT * INTO new_t FROM t",
            "EXPLAIN ANALYZE DELETE FROM t",
            "SELECT * FROM t FOR UPDATE",
            // 뒤에 이어진 문장
            "SELECT 1; DROP TABLE t",
            "SELECT 1;\n-- c\nDELETE FROM t;",
            // PL/SQL 블록
            "BEGIN NULL; END;",
            "BEGIN p(); END;",
        ] {
            assert!(!ro(sql, DatabaseKind::Postgres), "{sql}");
        }
        // 세미콜론 없이 이어 쓴 T-SQL 배치
        assert!(!ro("SELECT 1 DROP TABLE t", DatabaseKind::Mssql));
        assert!(!ro("SELECT 1 EXEC p", DatabaseKind::Mssql));
        assert!(!ro("EXEC sp_who", DatabaseKind::Mssql));
        assert!(!ro("EXPLAIN PLAN FOR UPDATE t SET a = 1", DatabaseKind::Oracle));
    }

    #[test]
    fn untokenizable_sql_falls_back_to_the_conservative_check() {
        // 닫히지 않은 문자열
        assert!(!ro("SELECT 'abc; DROP TABLE t", DatabaseKind::Postgres));
        assert!(!ro("UPDATE t SET a = 'x", DatabaseKind::Postgres));
    }
}
