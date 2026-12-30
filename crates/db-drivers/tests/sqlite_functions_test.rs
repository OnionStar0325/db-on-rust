//! 앱에 든 SQLite 의 함수: 켠 빌드 옵션(수학 함수, 백분위수)이 들어 있고 값이 맞는지, 내장 함수 자료(sqlite.json)와 맞는지.
//! 옵션은 vendor/libsqlite3-sys/build.rs 에서 켠다. 빠지거나 다른 SQLite 가 링크되면 여기서 실패한다.

use db_core::builtins::builtins;
use db_core::{DataValue, DatabaseKind, DbConnection, DbDriver};
use db_drivers::SqliteDriver;
use std::collections::BTreeSet;
use std::f64::consts::{E, PI};
use tokio_util::sync::CancellationToken;
use DataValue::{Float, Int, Null};

type Conn = Box<dyn DbConnection>;

/// 앱이 쓰는 것과 같은 방법으로 연결한다
async fn open() -> Conn {
    SqliteDriver.connect("sqlite://:memory:").await.unwrap()
}

async fn query(c: &mut Conn, sql: &str) -> Result<Vec<Vec<DataValue>>, String> {
    let r = c.execute_query(sql, &[], CancellationToken::new()).await.map_err(|e| format!("{sql}: {e}"))?;
    Ok(r.rows.into_iter().map(|r| r.values).collect())
}

async fn names(c: &mut Conn, sql: &str) -> BTreeSet<String> {
    let rows = query(c, sql).await.unwrap();
    rows.into_iter().map(|r| if let DataValue::Text(s) = &r[0] { s.to_uppercase() } else { panic!("{sql}: {r:?}") }).collect()
}

/// 형식(정수/실수/NULL)까지 같아야 한다. 실수는 플랫폼의 수학 라이브러리마다 마지막 자리가 다를 수 있어 아주 작은 차이는 봐준다
fn same(got: &DataValue, want: &DataValue) -> bool {
    match (got, want) {
        (Float(a), Float(b)) => a == b || (a - b).abs() <= 1e-12 * b.abs().max(1.0),
        _ => got == want,
    }
}

async fn check(c: &mut Conn, cases: Vec<(&str, DataValue)>, from: &str) {
    let mut wrong = Vec::new();
    for (expr, want) in cases {
        match query(c, &format!("SELECT {expr}{from}")).await {
            Ok(rows) if same(&rows[0][0], &want) => {}
            got => wrong.push(format!("{expr}: got {got:?}, want {want:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn compile_options() {
    let mut c = open().await;
    let options = names(&mut c, "PRAGMA compile_options").await;
    for o in ["ENABLE_MATH_FUNCTIONS", "ENABLE_PERCENTILE"] {
        assert!(options.contains(o), "SQLite was built without {o}: {options:?}");
    }
}

#[tokio::test]
async fn math_functions() {
    let cases = vec![
        // 정수를 받으면 정수, 실수를 받으면 실수
        ("CEIL(5)", Int(5)),
        ("CEIL(2.1)", Float(3.0)),
        ("CEIL(-2.5)", Float(-2.0)),
        ("CEILING(2.1)", Float(3.0)),
        ("FLOOR(5)", Int(5)),
        ("FLOOR(2.9)", Float(2.0)),
        ("FLOOR(-2.5)", Float(-3.0)),
        ("TRUNC(5)", Int(5)),
        ("TRUNC(-2.9)", Float(-2.0)),
        // 거듭제곱과 로그
        ("SQRT(16)", Float(4.0)),
        ("SQRT(2.25)", Float(1.5)),
        ("SQRT('16')", Float(4.0)),
        ("SQRT(0)", Float(0.0)),
        ("SQRT(-1)", Null),
        ("SQRT('abc')", Null),
        ("POW(2, 10)", Float(1024.0)),
        ("POWER(2, -1)", Float(0.5)),
        ("POWER(2.25, 0.5)", Float(1.5)),
        ("POWER(-8, 0.5)", Null),
        ("POWER(10, 400)", Float(f64::INFINITY)),
        ("EXP(1)", Float(E)),
        ("EXP(0)", Float(1.0)),
        ("LN(EXP(2))", Float(2.0)),
        ("LN(0)", Null),
        ("LN(-1)", Null),
        ("LOG(1000)", Float(3.0)),
        ("LOG(2, 8)", Float(3.0)),
        ("LOG(1, 8)", Null),
        ("LOG10(0.01)", Float(-2.0)),
        ("LOG2(8)", Float(3.0)),
        // 나머지: 부호는 나누어지는 수를 따르고 항상 실수
        ("MOD(7, 3)", Float(1.0)),
        ("MOD(-7, 3)", Float(-1.0)),
        ("MOD(7.5, 2)", Float(1.5)),
        ("MOD(7, 0)", Null),
        ("MOD(7.5, 0.0)", Null),
        // 삼각 함수
        ("PI()", Float(PI)),
        ("DEGREES(PI())", Float(180.0)),
        ("RADIANS(180)", Float(PI)),
        ("SIN(PI() / 2)", Float(1.0)),
        ("COS(PI())", Float(-1.0)),
        ("TAN(PI() / 4)", Float(1.0)),
        ("ASIN(1)", Float(PI / 2.0)),
        ("ACOS(-1)", Float(PI)),
        ("ACOS(2)", Null),
        ("ATAN(1)", Float(PI / 4.0)),
        ("ATAN2(1, -1)", Float(PI * 0.75)),
        ("SINH(1)", Float((E - 1.0 / E) / 2.0)),
        ("COSH(1)", Float((E + 1.0 / E) / 2.0)),
        ("TANH(0.5)", Float((E - 1.0) / (E + 1.0))),
        ("ASINH(SINH(1.5))", Float(1.5)),
        ("ACOSH(COSH(1.5))", Float(1.5)),
        ("ACOSH(0)", Null),
        ("ATANH(TANH(0.5))", Float(0.5)),
    ];
    let mut c = open().await;
    let one = ["ACOS", "ACOSH", "ASIN", "ASINH", "ATAN", "ATANH", "CEIL", "CEILING", "COS", "COSH", "DEGREES", "EXP", "FLOOR", "LN", "LOG", "LOG10", "LOG2", "RADIANS", "SIN", "SINH", "SQRT", "TAN", "TANH", "TRUNC"];
    let two = ["ATAN2", "LOG", "MOD", "POW", "POWER"];
    // 켠 함수를 하나도 빠뜨리지 않았는지: 자료에서 수학 함수 문서를 가리키는 것과 같아야 한다
    let documented: BTreeSet<&str> =
        builtins(DatabaseKind::Sqlite).unwrap().functions.iter().filter(|f| f.url == "lang_mathfunc.html").map(|f| f.name.as_str()).collect();
    let tested: BTreeSet<&str> = cases.iter().map(|(e, _)| e.split('(').next().unwrap()).collect();
    assert_eq!(tested, documented);
    assert_eq!(one.into_iter().chain(two).chain(["PI"]).collect::<BTreeSet<_>>(), documented);
    check(&mut c, cases, "").await;
    // NULL 을 넣으면 NULL
    for f in one {
        assert_eq!(query(&mut c, &format!("SELECT {f}(NULL)")).await.unwrap()[0][0], Null, "{f}");
    }
    for f in two {
        assert_eq!(query(&mut c, &format!("SELECT {f}(NULL, 2), {f}(2, NULL)")).await.unwrap()[0], [Null, Null], "{f}");
    }
}

#[tokio::test]
async fn percentile_functions() {
    let mut c = open().await;
    // NULL 은 세지 않는다. 정수를 넣어도 결과는 실수
    let from = " FROM (SELECT column1 AS x FROM (VALUES (40), (10), (NULL), (20), (30)))";
    check(
        &mut c,
        vec![
            ("MEDIAN(x)", Float(25.0)),
            ("PERCENTILE(x, 25)", Float(17.5)),
            ("PERCENTILE(x, 100)", Float(40.0)),
            ("PERCENTILE_CONT(x, 0.5)", Float(25.0)),
            ("PERCENTILE_DISC(x, 0.5)", Float(20.0)),
            ("MEDIAN(x + 0.5)", Float(25.5)),
            ("MEDIAN(NULL)", Null),
        ],
        from,
    )
    .await;
    check(&mut c, vec![("MEDIAN(x)", Null), ("PERCENTILE(x, 50)", Null)], " FROM (SELECT 1 AS x WHERE 0)").await;
    // 윈도 함수로도 쓴다
    let rows = query(&mut c, "SELECT MEDIAN(column1) OVER (ORDER BY column1) FROM (VALUES (1), (2), (6))").await.unwrap();
    assert_eq!(rows, [[Float(1.0)], [Float(1.5)], [Float(2.0)]]);
    // 범위를 벗어난 P 와 숫자가 아닌 값은 오류
    for bad in ["PERCENTILE(x, 101)", "PERCENTILE_CONT(x, 1.5)", "MEDIAN('abc')"] {
        assert!(query(&mut c, &format!("SELECT {bad}{from}")).await.is_err(), "{bad}");
    }
}

/// 외부에서 만든 파일도 앱의 엔진이 실행하므로 함수를 쓸 수 있다 (파일에 든 뷰와 식 인덱스 포함)
#[tokio::test]
async fn works_on_a_database_file() {
    let path = std::env::temp_dir().join(format!("sqlite_functions_{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let url = format!("sqlite://{}", path.to_string_lossy());
    let mut c = SqliteDriver.connect(&url).await.unwrap();
    for sql in [
        "CREATE TABLE t (x REAL)",
        "INSERT INTO t VALUES (9), (16), (25)",
        "CREATE INDEX t_root ON t (SQRT(x))",
        "CREATE VIEW v AS SELECT MEDIAN(SQRT(x)) AS m FROM t",
    ] {
        c.execute_statement(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    drop(c);
    let mut c = SqliteDriver.connect(&url).await.unwrap();
    assert_eq!(query(&mut c, "SELECT m FROM v").await.unwrap(), [[Float(4.0)]]);
    assert_eq!(query(&mut c, "SELECT x FROM t WHERE SQRT(x) = 5").await.unwrap(), [[Float(25.0)]]);
    drop(c);
    let _ = std::fs::remove_file(&path);
}

/// 자료에는 있지만 앱의 SQLite 에 없는 함수와 그 이유
const NOT_IN_ENGINE: &[(&str, &str)] = &[
    ("SQLITE_OFFSET", "needs SQLITE_ENABLE_OFFSET_SQL_FUNC, which is left off"),
];

#[tokio::test]
async fn documented_functions_exist() {
    let mut c = open().await;
    let engine = names(&mut c, "SELECT DISTINCT name FROM pragma_function_list").await;
    let mut missing = Vec::new();
    for f in &builtins(DatabaseKind::Sqlite).unwrap().functions {
        // 테이블 함수(json_each 등)는 함수 목록에 나오지 않으므로 불러 본다
        let found = if f.table { query(&mut c, &format!("SELECT * FROM {}('[]')", f.name)).await.is_ok() } else { engine.contains(&f.name) };
        if !found {
            missing.push(f.name.as_str());
        }
    }
    let expected: Vec<&str> = NOT_IN_ENGINE.iter().map(|(n, _)| *n).collect();
    assert_eq!(missing, expected, "sqlite.json and the bundled SQLite disagree (left: missing in SQLite, right: known exceptions)");
}
