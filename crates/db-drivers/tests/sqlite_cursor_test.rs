use db_core::{DataValue, DbDriver};
use db_drivers::SqliteDriver;
use tokio_util::sync::CancellationToken;

fn ids(rows: &[db_core::RowData]) -> Vec<i64> {
    rows.iter()
        .map(|r| match &r.values[0] {
            DataValue::Int(i) => *i,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn sqlite_cursor_fetches_in_chunks() {
    let driver = SqliteDriver;
    let mut conn = driver.connect("sqlite://:memory:").await.unwrap();
    conn.execute_statement("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT);", &[], CancellationToken::new())
        .await
        .unwrap();
    for i in 1..=7 {
        conn.execute_statement(&format!("INSERT INTO t (id, name) VALUES ({i}, 'n{i}');"), &[], CancellationToken::new())
            .await
            .unwrap();
    }

    let mut cur = conn
        .open_cursor("SELECT id, name FROM t ORDER BY id", &[], CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(cur.columns().len(), 2);

    let (a, done) = cur.fetch(3).await.unwrap();
    assert_eq!((ids(&a), done), (vec![1, 2, 3], false));
    let (b, done) = cur.fetch(3).await.unwrap();
    assert_eq!((ids(&b), done), (vec![4, 5, 6], false));
    // 마지막 청크는 남은 1행과 함께 done=true 로 끝나야 한다 (빈 청크를 한 번 더 요청하지 않도록)
    let (c, done) = cur.fetch(3).await.unwrap();
    assert_eq!((ids(&c), done), (vec![7], true));
}

#[tokio::test]
async fn sqlite_cursor_exact_multiple_reports_done() {
    let driver = SqliteDriver;
    let mut conn = driver.connect("sqlite://:memory:").await.unwrap();
    conn.execute_statement("CREATE TABLE t (id INTEGER);", &[], CancellationToken::new()).await.unwrap();
    for i in 1..=4 {
        conn.execute_statement(&format!("INSERT INTO t VALUES ({i});"), &[], CancellationToken::new()).await.unwrap();
    }
    let mut cur = conn.open_cursor("SELECT id FROM t ORDER BY id", &[], CancellationToken::new()).await.unwrap();
    let (a, done) = cur.fetch(2).await.unwrap();
    assert_eq!((ids(&a), done), (vec![1, 2], false));
    let (b, done) = cur.fetch(2).await.unwrap();
    assert_eq!((ids(&b), done), (vec![3, 4], true));
}

#[tokio::test]
async fn sqlite_cursor_bad_sql_errors() {
    let driver = SqliteDriver;
    let mut conn = driver.connect("sqlite://:memory:").await.unwrap();
    assert!(conn.open_cursor("SELEC nope", &[], CancellationToken::new()).await.is_err());
}
