//! 결과 컬럼의 형식 이름: 선언한 형식을 그대로 돌려주고, 값과 `data_type` 은 바뀌지 않는다

use db_core::{ColumnMeta, ColumnType, DataValue, DbConnection, DbDriver, RowData};
use db_drivers::SqliteDriver;
use tokio_util::sync::CancellationToken;

const TABLE: &str = "CREATE TABLE t (i INTEGER, r REAL, s TEXT, b BLOB, n NUMERIC, f BOOLEAN, d DATE, dt DATETIME, \
                     v VARCHAR(20), m DECIMAL(10, 2), low int, none)";
const TYPES: [&str; 12] =
    ["INTEGER", "REAL", "TEXT", "BLOB", "NUMERIC", "BOOLEAN", "DATE", "DATETIME", "VARCHAR(20)", "DECIMAL(10, 2)", "INT", ""];

async fn open(setup: &[&str]) -> Box<dyn DbConnection> {
    let mut c = SqliteDriver.connect("sqlite://:memory:").await.unwrap();
    for sql in setup {
        c.execute_statement(sql, &[], CancellationToken::new()).await.unwrap();
    }
    c
}

/// 한 번에 읽는 길(execute_query)과 나눠 읽는 길(open_cursor)이 같은 컬럼과 값을 준다
async fn both(c: &mut Box<dyn DbConnection>, sql: &str) -> (Vec<ColumnMeta>, Vec<RowData>) {
    let all = c.execute_query(sql, &[], CancellationToken::new()).await.unwrap();
    let mut cur = c.open_cursor(sql, &[], CancellationToken::new()).await.unwrap();
    let columns = cur.columns().to_vec();
    let (rows, _) = cur.fetch(100).await.unwrap();
    assert_eq!(format!("{:?}", all.columns), format!("{columns:?}"), "{sql}");
    assert_eq!(format!("{:?}", all.rows), format!("{rows:?}"), "{sql}");
    // 새 행 입력과 멀티 DB 비교가 이 값에 따라 달라지므로 형식 이름과 함께 바뀌면 안 된다
    assert!(columns.iter().all(|c| c.data_type == ColumnType::Text), "{sql}");
    (columns, rows)
}

fn types(columns: &[ColumnMeta]) -> Vec<String> {
    columns.iter().map(|c| c.raw_type_name.to_uppercase()).collect()
}

#[tokio::test]
async fn declared_types_do_not_depend_on_the_rows() {
    let mut c = open(&[TABLE]).await;
    assert_eq!(types(&both(&mut c, "SELECT * FROM t").await.0), TYPES, "empty result");
    c.execute_statement("INSERT INTO t (i) VALUES (NULL)", &[], CancellationToken::new()).await.unwrap();
    assert_eq!(types(&both(&mut c, "SELECT * FROM t").await.0), TYPES, "first row is NULL");
    c.execute_statement("INSERT INTO t (i, r) VALUES ('abc', 'x')", &[], CancellationToken::new()).await.unwrap();
    assert_eq!(types(&both(&mut c, "SELECT * FROM t ORDER BY rowid DESC").await.0), TYPES, "text in a number column");
    // 별칭, 하위 조회, 뷰를 거쳐도 원래 컬럼의 형식
    c.execute_statement("CREATE VIEW w AS SELECT i AS x, v FROM t", &[], CancellationToken::new()).await.unwrap();
    for sql in ["SELECT i AS x, v FROM t", "SELECT * FROM (SELECT i, v FROM t)", "SELECT * FROM w"] {
        assert_eq!(types(&both(&mut c, sql).await.0), ["INTEGER", "VARCHAR(20)"], "{sql}");
    }
}

#[tokio::test]
async fn declared_type_keeps_its_spelling() {
    let mut c = open(&["CREATE TABLE t (a int, b Decimal(8,3), c \"my type\")"]).await;
    let (columns, _) = both(&mut c, "SELECT * FROM t").await;
    let raw: Vec<&str> = columns.iter().map(|c| c.raw_type_name.as_str()).collect();
    // 표준 형식 이름(int)은 SQLite 가 저장할 때 대문자로 바꾼다
    assert_eq!(raw, ["INT", "Decimal(8,3)", "my type"]);
}

#[tokio::test]
async fn expressions_have_no_type_name() {
    let mut c = open(&["CREATE TABLE t (a INTEGER, b INTEGER)", "INSERT INTO t VALUES (1, 2)"]).await;
    let (columns, rows) = both(&mut c, "SELECT count(*), sum(a + b), 1, 'x', NULL, CAST(max(a) AS TEXT) FROM t").await;
    assert_eq!(types(&columns), ["", "", "", "", "", ""]);
    assert!(matches!(rows[0].values[0], DataValue::Int(1)));
    assert_eq!(types(&both(&mut c, "SELECT a, a + b, b FROM t WHERE a < 0").await.0), ["INTEGER", "", "INTEGER"]);
    assert_eq!(types(&both(&mut c, "PRAGMA user_version").await.0), [""]);
}

#[tokio::test]
async fn values_keep_the_stored_class_whatever_was_declared() {
    let mut c = open(&[
        "CREATE TABLE t (i INTEGER, s TEXT, f BOOLEAN)",
        "INSERT INTO t VALUES (9007199254740993, '007', 1), ('abc', 12, 'yes'), (1.5, NULL, 0)",
    ])
    .await;
    let (columns, rows) = both(&mut c, "SELECT * FROM t ORDER BY rowid").await;
    assert_eq!(types(&columns), ["INTEGER", "TEXT", "BOOLEAN"]);
    assert!(matches!(rows[0].values[0], DataValue::Int(9007199254740993)));
    assert!(matches!(&rows[0].values[1], DataValue::Text(s) if s == "007"));
    assert!(matches!(rows[0].values[2], DataValue::Int(1)));
    assert!(matches!(&rows[1].values[0], DataValue::Text(s) if s == "abc"));
    assert!(matches!(&rows[1].values[1], DataValue::Text(s) if s == "12"));
    assert!(matches!(&rows[1].values[2], DataValue::Text(s) if s == "yes"));
    assert!(matches!(rows[2].values[0], DataValue::Float(f) if f == 1.5));
    assert!(matches!(rows[2].values[1], DataValue::Null));
}

#[tokio::test]
async fn attached_database_columns_have_types() {
    let mut c = open(&["CREATE TABLE t (a INTEGER)"]).await;
    for sql in ["ATTACH DATABASE ':memory:' AS aux1", "CREATE TABLE aux1.u (z REAL)"] {
        c.execute_statement(sql, &[], CancellationToken::new()).await.unwrap();
    }
    assert_eq!(types(&both(&mut c, "SELECT u.z, t.a FROM main.t LEFT JOIN aux1.u ON 1 = 1").await.0), ["REAL", "INTEGER"]);
}
