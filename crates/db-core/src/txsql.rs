//! 수동 커밋 모드에서 쓰는 SQL 문장 분류 (첫 키워드 기준의 보수적 판정)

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
        for sql in ["ROLLBACK TO SAVEPOINT a", "BEGIN NULL; END;", "SELECT 1", "end_date"] {
            assert!(!ends_transaction_sql(sql), "{sql}");
        }
    }
}
