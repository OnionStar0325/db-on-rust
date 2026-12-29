//! SQL 문자열 리터럴 만들기. 그리드 변경 SQL(`diff.rs`)과 변수 값 치환(`binder.rs`)이 함께 쓴다.

use crate::model::{special_float, DatabaseKind};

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

/// 지수 없이 적은 숫자를 DB 가 반올림 없이 십진수(DECIMAL, NUMERIC, NUMBER)로 읽는지.
/// MySQL 은 넘치면 오류 없이 다른 값으로 바꾸고(1e300 → 1e65, 1e-300 → 0), SQL Server 와 Oracle 은 오류를 낸다
fn fits_decimal(text: &str, kind: DatabaseKind) -> bool {
    let body = text.trim_start_matches('-');
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let int = int.trim_start_matches('0').len();
    match kind {
        DatabaseKind::Mysql => int + frac.len() <= 65 && frac.len() <= 30,
        DatabaseKind::Mssql => int + frac.len() <= 38,
        DatabaseKind::Oracle => int <= 126 && (int > 0 || frac.len() - frac.trim_start_matches('0').len() < 130),
        // 자릿수 제한이 넉넉하다 (PostgreSQL 은 십진수로, SQLite 는 배정밀도로 정확히 읽는다)
        DatabaseKind::Postgres | DatabaseKind::Sqlite | DatabaseKind::Custom => true,
    }
}

/// 배정밀도 값을 지수 없이 적은 숫자. DB 의 십진수 형식에 담기지 않으면 None 이고, 그 값은 실수 컬럼에만 있을 수 있다
pub fn plain_number(f: f64, kind: DatabaseKind) -> Option<String> {
    let text = f.to_string();
    fits_decimal(&text, kind).then_some(text)
}

/// 배정밀도 값을 그대로 지키는 숫자 리터럴.
/// 지수 표기는 MySQL 과 SQL Server 에서 실수라서 DECIMAL 값을 근삿값으로 바꾼다. 그래서 십진수에 담기지 않는 값에만 쓴다
/// (frontend/src/utils/sqlInList.ts 의 `numberLiteral` 과 같은 규칙)
pub fn number_literal(f: f64, kind: DatabaseKind) -> String {
    use DatabaseKind::*;
    if f == 0.0 && f.is_sign_negative() {
        // `-0` 은 정수나 십진수라서 부호를 잃는다
        return match kind {
            Mysql | Mssql => "-0e0",
            Postgres => "'-0'",
            _ => "-0",
        }
        .to_string();
    }
    if let Some(text) = special_float(f) {
        return match kind {
            // SQLite 에는 무한대의 표기가 없다: 범위를 넘는 숫자는 무한대로 읽는다 (글자로 쓰면 글자로 저장한다). NaN 은 NULL 로 저장한다
            Sqlite if f.is_nan() => "NULL".to_string(),
            Sqlite => if f > 0.0 { "9e999" } else { "-9e999" }.to_string(),
            _ => format!("'{text}'"),
        };
    }
    match plain_number(f, kind) {
        // 값은 같고, 0 이 길게 이어지지 않게 적는다 (두 DB 모두 정확히 읽는다)
        Some(s) if s.len() > 60 && matches!(kind, Postgres | Sqlite) => format!("{f:e}"),
        Some(s) => s,
        None if kind == Oracle => format!("{f:e}d"),
        // SQL Server 는 비정규 수를 리터럴이나 글자에서 읽으면 0 으로 바꾸지만 계산 결과로는 저장한다: 2^100 을 곱해 적고 되돌린다
        None if kind == Mssql && f.is_subnormal() => format!("({:e} * 7.888609052210118e-31)", f * 2f64.powi(100)),
        None => format!("{f:e}"),
    }
}

/// 사용자가 입력한 긴 숫자(지수 없음)를 그대로 쓰면 DB 가 값을 바꾸거나 거부할 때 쓸 리터럴. 그대로 써도 되면 None.
/// 배정밀도로 옮기면 자릿수를 잃는 숫자는 건드리지 않는다
pub(crate) fn long_number_literal(text: &str, kind: DatabaseKind) -> Option<String> {
    fn digits(s: &str) -> String {
        s.chars().filter(char::is_ascii_digit).collect::<String>().trim_matches('0').to_string()
    }
    if fits_decimal(text, kind) {
        return None;
    }
    let f: f64 = text.parse().ok().filter(|f: &f64| f.is_finite())?;
    if digits(&f.to_string()) != digits(text) {
        return None;
    }
    // SQL Server: 글자는 비교하는 컬럼의 형식(REAL, FLOAT)으로 바뀐다. 지수 리터럴은 FLOAT 이라 REAL 컬럼의 행을 찾지 못한다
    Some(if kind == DatabaseKind::Mssql && !f.is_subnormal() { format!("N'{f:e}'") } else { number_literal(f, kind) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_keep_their_value_in_every_dialect() {
        use DatabaseKind::*;
        let lit = number_literal;
        // 십진수에 담기는 값은 지수 없이: DECIMAL 값이 실수가 되지 않는다
        for kind in [Mysql, Mssql, Oracle, Postgres, Sqlite] {
            for (f, want) in [(0.1, "0.1"), (-12345.678, "-12345.678"), (1e-7, "0.0000001"), (1e21, "1000000000000000000000"), (0.0, "0")] {
                assert_eq!(lit(f, kind), want, "{kind:?}");
            }
        }
        for (f, my, ms, ora, pg) in [
            (1e300, "1e300", "1e300", "1e300d", "1e300"),
            (-1.5e-300, "-1.5e-300", "-1.5e-300", "-1.5e-300d", "-1.5e-300"),
            (f64::MAX, "1.7976931348623157e308", "1.7976931348623157e308", "1.7976931348623157e308d", "1.7976931348623157e308"),
            (5e-324, "5e-324", "(6.26302612502804e-294 * 7.888609052210118e-31)", "5e-324d", "5e-324"),
            (-0.0, "-0e0", "-0e0", "-0", "'-0'"),
        ] {
            assert_eq!([lit(f, Mysql), lit(f, Mssql), lit(f, Oracle), lit(f, Postgres)], [my, ms, ora, pg]);
        }
        // 경계: 각 DB 의 십진수가 담는 마지막 값까지만 지수 없이
        for (kind, inside, outside) in [
            (Mysql, [1e64, 1e-30], [1e65, 1e-31]),
            (Mssql, [1e37, 1e-38], [1e38, 1e-39]),
            (Oracle, [9.9e125, 1e-130], [1e126, 1e-131]),
        ] {
            assert!(inside.iter().all(|f| !lit(*f, kind).contains('e')), "{kind:?}");
            assert!(outside.iter().all(|f| lit(*f, kind).contains('e')), "{kind:?}");
        }
        // SQL Server 의 식은 비정규 수를 정확히 되돌린다
        for f in [5e-324, 1e-310, 2.225073858507201e-308] {
            assert_eq!(f * 2f64.powi(100) * 7.888609052210118e-31, f);
        }
    }

    #[test]
    fn infinity_is_a_number_in_sqlite_and_a_word_elsewhere() {
        assert_eq!(number_literal(f64::INFINITY, DatabaseKind::Sqlite), "9e999");
        assert_eq!(number_literal(f64::NEG_INFINITY, DatabaseKind::Sqlite), "-9e999");
        assert_eq!(number_literal(f64::NAN, DatabaseKind::Sqlite), "NULL");
        assert_eq!(number_literal(f64::NEG_INFINITY, DatabaseKind::Postgres), "'-Infinity'");
    }

    #[test]
    fn long_typed_numbers_are_changed_only_when_the_server_would_change_them() {
        use DatabaseKind::*;
        let big = format!("1{}", "0".repeat(300));
        let small = format!("0.{}15", "0".repeat(39));
        assert_eq!(long_number_literal(&big, Mysql).unwrap(), "1e300");
        assert_eq!(long_number_literal(&big, Mssql).unwrap(), "N'1e300'");
        assert_eq!(long_number_literal(&big, Oracle).unwrap(), "1e300d");
        assert_eq!(long_number_literal(&small, Mysql).unwrap(), "1.5e-40");
        for kind in [Postgres, Sqlite] {
            assert_eq!(long_number_literal(&big, kind), None);
        }
        // 배정밀도에 담기지 않는 자릿수, 십진수에 담기는 숫자
        assert_eq!(long_number_literal("1.2345678901234567890123456789012345678", Mysql), None);
        assert_eq!(long_number_literal("123456789012345678901234567890.12345678", Mssql), None);
    }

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
