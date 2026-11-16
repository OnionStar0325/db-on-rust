//! SQL 문자열 리터럴 만들기. 그리드 변경 SQL(`diff.rs`)과 변수 값 치환(`binder.rs`)이 함께 쓴다.

use crate::model::DatabaseKind;

/// 작은따옴표로 감싼 문자열 리터럴. 값 안의 `'` 는 `''` 로 쓴다.
///
/// MySQL/MariaDB 는 기본 설정에서 `\` 도 이스케이프 문자다 (`\'` 는 따옴표, `\n` 은 줄바꿈).
/// `'` 만 바꾸면 `\'` 가 들어 있는 값이 문자열을 빠져나와 뒤따르는 내용이 SQL 로 실행된다.
/// 서버가 `NO_BACKSLASH_ESCAPES` 모드면 `\` 가 일반 문자라서, `\\` 로 두 번 쓰면 값이 달라진다.
/// 그래서 `\` 가 있는 값은 `\` 를 리터럴 안에 넣지 않고 `CHAR(92)` 로 이어 붙인다. 두 모드에서 뜻이 같다.
///
/// `\` 가 없는 값과 다른 DB 는 `'...'` 그대로다.
pub fn quote_string(value: &str, kind: DatabaseKind) -> String {
    let plain = |s: &str| format!("'{}'", s.replace('\'', "''"));
    if kind != DatabaseKind::Mysql || !value.contains('\\') {
        return plain(value);
    }

    // 값을 `\` 가 이어진 구간과 나머지 구간으로 나눠 CONCAT 의 인자로 만든다
    let mut args: Vec<String> = Vec::new();
    let mut rest = value;
    while !rest.is_empty() {
        let run = rest.len() - rest.trim_start_matches('\\').len();
        if run > 0 {
            args.push(format!("CHAR({} USING utf8mb4)", vec!["92"; run].join(", ")));
            rest = &rest[run..];
        } else {
            let end = rest.find('\\').unwrap_or(rest.len());
            args.push(plain(&rest[..end]));
            rest = &rest[end..];
        }
    }
    if args.len() == 1 {
        args.remove(0)
    } else {
        format!("CONCAT({})", args.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_without_backslash_are_plain_literals() {
        for kind in [DatabaseKind::Mysql, DatabaseKind::Postgres, DatabaseKind::Sqlite, DatabaseKind::Oracle, DatabaseKind::Mssql] {
            assert_eq!(quote_string("abc", kind), "'abc'");
            assert_eq!(quote_string("it's", kind), "'it''s'");
            assert_eq!(quote_string("", kind), "''");
        }
    }

    #[test]
    fn other_databases_keep_backslashes_as_is() {
        for kind in [DatabaseKind::Postgres, DatabaseKind::Sqlite, DatabaseKind::Oracle, DatabaseKind::Mssql, DatabaseKind::Custom] {
            assert_eq!(quote_string(r"C:\dir\'x", kind), r"'C:\dir\''x'");
        }
    }

    #[test]
    fn mysql_never_puts_a_backslash_inside_a_literal() {
        assert_eq!(quote_string(r"C:\dir", DatabaseKind::Mysql), "CONCAT('C:', CHAR(92 USING utf8mb4), 'dir')");
        assert_eq!(quote_string(r"a\\b", DatabaseKind::Mysql), "CONCAT('a', CHAR(92, 92 USING utf8mb4), 'b')");
        assert_eq!(quote_string(r"\", DatabaseKind::Mysql), "CHAR(92 USING utf8mb4)");
        assert_eq!(quote_string(r"end\", DatabaseKind::Mysql), "CONCAT('end', CHAR(92 USING utf8mb4))");
        assert_eq!(quote_string(r"\start", DatabaseKind::Mysql), "CONCAT(CHAR(92 USING utf8mb4), 'start')");
        // 문자열을 빠져나오려는 값: 따옴표는 `''` 로 남고 `\` 는 리터럴 밖으로 나간다
        let sql = quote_string(r"x\', note = 0x70 WHERE id = 2 -- ", DatabaseKind::Mysql);
        assert_eq!(sql, "CONCAT('x', CHAR(92 USING utf8mb4), ''', note = 0x70 WHERE id = 2 -- ')");
        assert!(!sql.contains('\\'));
        // 여러 바이트 문자 사이의 `\`
        assert_eq!(quote_string("한\\글", DatabaseKind::Mysql), "CONCAT('한', CHAR(92 USING utf8mb4), '글')");
    }
}
