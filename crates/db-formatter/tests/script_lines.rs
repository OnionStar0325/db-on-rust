//! 문장이 아닌 줄(`GO`, `/`, SQL*Plus·MySQL·psql 의 클라이언트 명령)이 포맷 뒤에도 자기 줄에 그대로 있는지 본다.

use db_core::DatabaseKind::{self, *};
use db_formatter::{FormatMode, FormatterConfig, SqlFormatter};
use sqlparser::dialect::{Dialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};

fn try_format(sql: &str, kind: DatabaseKind, targets: &[DatabaseKind], mode: FormatMode) -> Option<String> {
    let dialect: Box<dyn Dialect> = match kind {
        Mssql => Box::new(MsSqlDialect {}),
        Mysql => Box::new(MySqlDialect {}),
        Postgres => Box::new(PostgreSqlDialect {}),
        Sqlite => Box::new(SQLiteDialect {}),
        _ => Box::new(GenericDialect {}),
    };
    SqlFormatter::new(FormatterConfig::default()).try_format(sql, sql, dialect.as_ref(), mode, targets)
}

/// 두 방식 모두 `want` 가 되고, 줄바꿈이 CRLF 여도 같고, 한 번 더 포맷해도 그대로인지
fn check(kind: DatabaseKind, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        for mode in [FormatMode::Layout, FormatMode::Ast] {
            for source in [sql.to_string(), sql.replace('\n', "\r\n"), want.to_string()] {
                assert_eq!(try_format(&source, kind, &[kind], mode).as_deref(), Some(*want), "{kind:?} {mode:?} {source:?}");
            }
        }
    }
}

#[test]
fn go_stays_on_its_own_line() {
    check(
        Mssql,
        &[
            ("select a from T\nGO\nselect b from U", "SELECT a\n  FROM T\nGO\n\nSELECT b\n  FROM U"),
            ("select a from T;\nGO\nselect b from U;\nGO\n", "SELECT a\n  FROM T;\nGO\n\nSELECT b\n  FROM U;\nGO"),
            ("GO\nselect a from T\ngo\n\n\nGo\n", "GO\n\nSELECT a\n  FROM T\ngo\nGo"),
            ("select a from T\n  GO 5\nselect 1", "SELECT a\n  FROM T\nGO 5\n\nSELECT 1"),
            ("select a from T\nGO -- next\nselect 1\nGO 2 /* x */ -- y\nselect 2", "SELECT a\n  FROM T\nGO -- next\n\nSELECT 1\nGO 2 /* x */ -- y\n\nSELECT 2"),
            ("select a from T -- c\nGO\n-- d\nselect 1", "SELECT a\n  FROM T -- c\nGO\n\n-- d\nSELECT 1"),
            ("select a from T\n/* c */ GO\nselect 1", "SELECT a\n  FROM T\n/* c */ GO\n\nSELECT 1"),
            ("GO", "GO"),
        ],
    );
    // 구문 분석 방식은 프로시저 본문을 한 줄로 쓴다
    let sql = "create procedure P as\r\nbegin\r\n  select 1\r\nend\r\nGO\r\nexec P\r\nGO\r\n";
    let layout = try_format(sql, Mssql, &[Mssql], FormatMode::Layout);
    assert_eq!(layout.as_deref(), Some("CREATE PROCEDURE P AS\nBEGIN\n  SELECT 1\nEND\nGO\n\nEXEC P\nGO"));
    assert!(try_format(sql, Mssql, &[Mssql], FormatMode::Ast).unwrap().ends_with(" END\nGO\n\nEXEC P\nGO"));
}

#[test]
fn go_elsewhere_is_not_a_separator() {
    check(
        Mssql,
        &[
            ("select go from go go where go.go = 1", "SELECT go\n  FROM go go\n WHERE go.go = 1"),
            ("select a go, b from T go", "SELECT a AS go\n     , b\n  FROM T go"),
            ("select 1 a from T where b = 'GO'", "SELECT 1 AS a\n  FROM T\n WHERE b = 'GO'"),
        ],
    );
    // 줄 전체가 GO 지만 문자열, 주석, 따옴표 이름 안이다
    for sql in ["select 'x\nGO\ny' a from T", "select 1 a /* x\nGO\ny */ from T", "select [x\nGO\ny] a from T", "select \"x\nGO\ny\" a from T"] {
        for mode in [FormatMode::Layout, FormatMode::Ast] {
            let out = try_format(sql, Mssql, &[Mssql], mode).unwrap();
            assert!(out.contains("x\nGO\ny") && out.starts_with("SELECT") && out.ends_with("\n  FROM T"), "{out}");
        }
    }
    // 다른 DB 에서는 이름이다
    for kind in [Oracle, Mysql, Postgres, Sqlite] {
        let out = try_format("select a from t\ngo\nwhere a = 1", kind, &[kind], FormatMode::Layout).unwrap();
        assert!(out.to_uppercase().contains("FROM T GO\n WHERE"), "{out}");
    }
    // 멀티 DB 탭의 대상에 SQL Server 가 있으면 나누는 줄이다
    assert_eq!(try_format("select 1\nGO\nselect 2", Postgres, &[Postgres, Mssql], FormatMode::Layout).as_deref(), Some("SELECT 1\nGO\n\nSELECT 2"));
}

/// 줄을 나누다 이름 `go` 가 혼자 한 줄이 되면 묶음이 나뉘므로 원문을 돌려준다
#[test]
fn a_name_never_becomes_a_separator() {
    let sql = "insert into T (go, b) values (1, 2)";
    for mode in [FormatMode::Layout, FormatMode::Ast] {
        assert_eq!(try_format(sql, Mssql, &[Mssql], mode), None);
        let f = SqlFormatter::new(FormatterConfig::default());
        assert_eq!(f.format_for(sql, sql, &MsSqlDialect {}, mode, &[Mssql]), sql);
        assert!(try_format(sql, Postgres, &[Postgres], mode).is_some());
    }
}

#[test]
fn oracle_slash_and_sqlplus_commands() {
    check(
        Oracle,
        &[
            ("select a from t\n/\nselect b from u\n/\n", "SELECT A\n  FROM T\n/\n\nSELECT B\n  FROM U\n/"),
            ("begin\n  x := 1;\nend;\n/\nselect b from u;", "BEGIN\n  X := 1;\n\nEND;\n/\n\nSELECT B\n  FROM U;"),
            // 나눗셈
            ("select a\n  / b from t", "SELECT A / B\n  FROM T"),
            ("select a / b,\n  c\n  /\n  d e from t", "SELECT A / B\n     , C / D AS E\n  FROM T"),
            // SQL*Plus 명령
            (
                "set echo on\nprompt It's Mixed; Case\n\nselect a from t;\nspool /tmp/Out.txt\n@Dir/Next.sql\nexit",
                "set echo on\nprompt It's Mixed; Case\n\nSELECT A\n  FROM T;\nspool /tmp/Out.txt\n@Dir/Next.sql\nexit",
            ),
            // SQL 문장과 문장의 일부, PL/SQL 안의 같은 단어
            ("set role abc;\nselect 1 from t", "SET ROLE ABC;\n\nSELECT 1\n  FROM T"),
            ("set a = 1", "SET A = 1"),
            ("start with a = 1\nconnect by prior a = b", "START WITH A = 1\nCONNECT BY PRIOR A = B"),
            ("begin\n loop\n  exit;\n end loop;\nend;\n/\nexit", "BEGIN\n LOOP\n  EXIT;\n\nEND LOOP;\n\nEND;\n/\nexit"),
        ],
    );
    // `-` 로 끝난 명령은 다음 줄로 이어진다
    let sql = "SET linesize 200 -\n pagesize 0\nselect a from t";
    assert_eq!(try_format(sql, Oracle, &[Oracle], FormatMode::Layout).as_deref(), Some("SET linesize 200 -\n pagesize 0\nSELECT A\n  FROM T"));
    // `/` 는 Oracle 에서만 문장의 끝이다
    assert_eq!(try_format("select a\n/\nb from t", Postgres, &[Postgres], FormatMode::Layout).as_deref(), Some("SELECT A / B\n  FROM T"));
}

#[test]
fn mysql_delimiter() {
    check(
        Mysql,
        &[
            // 앱이 여는 루틴 정의. 전에는 마지막 줄이 `DELIMITER;` 가 되었다
            (
                "DROP PROCEDURE IF EXISTS `p`;\nDELIMITER $$\nCREATE PROCEDURE `p`()\nBEGIN\n  select 1;\nEND$$\nDELIMITER ;\n",
                "DROP PROCEDURE IF EXISTS `p`;\nDELIMITER $$\nCREATE PROCEDURE `p`()\nBEGIN\n  SELECT 1;\n\nEND$$\nDELIMITER ;",
            ),
            ("delimiter //\nselect a from T //\nselect 1 -- c\n//\ndelimiter ;\n\nselect b from U;", "delimiter //\nSELECT a\n  FROM T //\n\nSELECT 1 -- c\n//\ndelimiter ;\n\nSELECT b\n  FROM U;"),
            ("select delimiter from T", "SELECT delimiter\n  FROM T"),
        ],
    );
}

#[test]
fn psql_commands() {
    check(
        Postgres,
        &[
            ("\\d Tab\nselect a from t;\n\\echo It's Done", "\\d Tab\nSELECT A\n  FROM T;\n\\echo It's Done"),
            ("select a from t \\gset\nselect b from u;", "SELECT A\n  FROM T \\gset\nSELECT B\n  FROM U;"),
            ("select a from t\n\\g\nselect b from u;", "SELECT A\n  FROM T\n\\g\nSELECT B\n  FROM U;"),
            ("select E'\\\\d', '\\d' from t", "SELECT E'\\\\d'\n     , '\\d'\n  FROM T"),
        ],
    );
    // COPY 자료는 SQL 이 아니다
    assert_eq!(try_format("copy t from stdin;\nabc\tdef\n\\.\nselect 1;", Postgres, &[Postgres], FormatMode::Layout), None);
}
