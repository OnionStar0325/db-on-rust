//! Oracle 실서버: 수동 커밋 세션(TxSession) 통합 테스트.
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   ORACLE_TEST_URL=oracle://user:password@host:1521/SERVICE   (비밀번호는 퍼센트 인코딩)
//! 실행: cargo test -p db-drivers --features oracle --test oracle_tx_test -- --nocapture --test-threads=1
//! (Oracle Instant Client 가 PATH 에 있어야 한다)
#![cfg(feature = "oracle")]

use db_core::{DataValue, DatabaseKind, DbConnection, DbDriver};
use db_drivers::{ConnectionPool, DriverFactory, OracleDriver, PoolConfig, QueryTarget, TxSessions};
use tokio_util::sync::CancellationToken;

fn url() -> Option<String> {
    std::env::var("ORACLE_TEST_URL").ok().filter(|s| !s.is_empty())
}

fn tok() -> CancellationToken {
    CancellationToken::new()
}

fn table_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("T_DBTOOL_TX_{}_{}", nanos % 1_000_000_000, SEQ.fetch_add(1, Ordering::Relaxed))
}

fn target(url: &str, sql: &str) -> QueryTarget {
    QueryTarget {
        id: "t".into(),
        kind: DatabaseKind::Oracle,
        connection_url: url.into(),
        sql: sql.into(),
        params: vec![],
        pre: vec![],
        pool: None,
    }
}

/// 다른(자동 커밋) 연결에서 본 행 수: 커밋된 것만 보인다
async fn committed_count(other: &mut Box<dyn DbConnection>, table: &str) -> i64 {
    let r = other.execute_query(&format!("SELECT COUNT(*) FROM {table}"), &[], tok()).await.unwrap();
    match &r.rows[0].values[0] {
        DataValue::Int(n) => *n,
        v => panic!("expected Int, got {v:?}"),
    }
}

/// 테스트 테이블을 만들고 정리하는 도우미
struct Fixture {
    url: String,
    table: String,
    other: Box<dyn DbConnection>,
}

impl Fixture {
    async fn new() -> Option<Self> {
        let Some(url) = url() else {
            eprintln!("ORACLE_TEST_URL not set; skipping");
            return None;
        };
        let table = table_name();
        let mut other = OracleDriver.connect(&url).await.expect("connect");
        other
            .execute_statement(&format!("CREATE TABLE {table} (ID NUMBER PRIMARY KEY, NAME VARCHAR2(30))"), &[], tok())
            .await
            .expect("create table");
        Some(Self { url, table, other })
    }

    async fn drop_table(mut self) {
        let _ = self.other.execute_statement(&format!("DROP TABLE {} PURGE", self.table), &[], tok()).await;
    }
}

#[tokio::test]
async fn oracle_manual_session_commit_and_rollback() {
    let Some(mut fx) = Fixture::new().await else { return };
    let t = fx.table.clone();
    let factory = DriverFactory::new();
    let sessions = TxSessions::new();
    let s = sessions.open(&factory, "tab-1", DatabaseKind::Oracle, &fx.url).await.expect("open session");
    let mut g = s.lock().await;

    g.execute(&target(&fx.url, &format!("SELECT * FROM {t}")), tok()).await.unwrap();
    assert!(!g.pending, "a SELECT leaves nothing to commit");

    g.execute(&target(&fx.url, &format!("INSERT INTO {t} VALUES (1, 'a')")), tok()).await.unwrap();
    assert!(g.pending);
    let r = g.execute(&target(&fx.url, &format!("SELECT COUNT(*) FROM {t}")), tok()).await.unwrap();
    assert!(matches!(r.rows[0].values[0], DataValue::Int(1)), "the session sees its own change");
    assert_eq!(committed_count(&mut fx.other, &t).await, 0, "other sessions do not");

    g.commit().await.unwrap();
    assert!(!g.pending);
    assert_eq!(committed_count(&mut fx.other, &t).await, 1);

    // 커밋 뒤에도 수동 모드 유지 (autocommit 이 다시 켜지지 않는다)
    g.execute(&target(&fx.url, &format!("INSERT INTO {t} VALUES (2, 'b')")), tok()).await.unwrap();
    assert_eq!(committed_count(&mut fx.other, &t).await, 1, "still manual after commit");
    g.rollback().await.unwrap();
    assert_eq!(committed_count(&mut fx.other, &t).await, 1);

    // 롤백 뒤에도 수동 모드 유지
    g.execute(&target(&fx.url, &format!("INSERT INTO {t} VALUES (3, 'c')")), tok()).await.unwrap();
    assert_eq!(committed_count(&mut fx.other, &t).await, 1, "still manual after rollback");

    // 문장으로 COMMIT 해도 대기 표시가 풀린다
    g.execute(&target(&fx.url, "COMMIT"), tok()).await.unwrap();
    assert!(!g.pending);
    assert_eq!(committed_count(&mut fx.other, &t).await, 2);

    // 세션을 닫으면 커밋하지 않은 변경은 버려진다
    g.execute(&target(&fx.url, &format!("INSERT INTO {t} VALUES (4, 'd')")), tok()).await.unwrap();
    drop(g);
    drop(s);
    sessions.remove("tab-1");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(committed_count(&mut fx.other, &t).await, 2, "closing the session rolls back");

    fx.drop_table().await;
}

#[tokio::test]
async fn oracle_apply_in_session_uses_a_savepoint() {
    let Some(mut fx) = Fixture::new().await else { return };
    let t = fx.table.clone();
    let factory = DriverFactory::new();
    let sessions = TxSessions::new();
    let s = sessions.open(&factory, "tab-2", DatabaseKind::Oracle, &fx.url).await.expect("open session");
    let mut g = s.lock().await;

    g.execute(&target(&fx.url, &format!("INSERT INTO {t} VALUES (1, 'a')")), tok()).await.unwrap();

    let ok = g.apply(vec![format!("UPDATE {t} SET NAME = 'A' WHERE ID = 1"), format!("INSERT INTO {t} VALUES (2, 'b')")]).await;
    assert!(ok.error.is_none(), "{:?}", ok.error);
    assert_eq!(ok.statements.iter().map(|s| s.1).collect::<Vec<_>>(), vec![1, 1]);
    assert_eq!(committed_count(&mut fx.other, &t).await, 0, "apply in a session does not commit");

    // 두 번째 문장이 0행: 이번 Apply(ID 3 추가)만 되돌리고 앞의 변경은 남는다
    let bad = g.apply(vec![format!("INSERT INTO {t} VALUES (3, 'c')"), format!("UPDATE {t} SET NAME = 'x' WHERE ID = 999")]).await;
    let msg = bad.error.expect("0-row update fails");
    assert!(msg.contains("0 row(s)"), "{msg}");
    // PK 위반 같은 DB 오류도 이번 Apply 만 되돌린다
    let dup = g.apply(vec![format!("INSERT INTO {t} VALUES (1, 'dup')")]).await;
    assert!(dup.error.is_some());
    assert!(g.pending);

    let r = g.execute(&target(&fx.url, &format!("SELECT ID, NAME FROM {t} ORDER BY ID")), tok()).await.unwrap();
    let ids: Vec<String> = r.rows.iter().map(|row| format!("{:?}", row.values[0])).collect();
    assert_eq!(r.rows.len(), 2, "rows: {ids:?}");
    assert!(matches!(&r.rows[0].values[1], DataValue::Text(s) if s == "A"));

    g.commit().await.unwrap();
    assert_eq!(committed_count(&mut fx.other, &t).await, 2);
    drop(g);
    sessions.remove("tab-2");
    fx.drop_table().await;
}

#[tokio::test]
async fn oracle_session_cursor_sees_uncommitted_rows_and_pool_is_untouched() {
    let Some(mut fx) = Fixture::new().await else { return };
    let t = fx.table.clone();
    let factory = DriverFactory::new();
    let pool = ConnectionPool::new();
    drop(pool.acquire(&factory, DatabaseKind::Oracle, &fx.url, &PoolConfig::default()).await.unwrap());
    let before = pool.stats(&fx.url).unwrap();

    let sessions = TxSessions::new();
    let s = sessions.open(&factory, "tab-3", DatabaseKind::Oracle, &fx.url).await.expect("open session");
    let mut g = s.lock().await;
    for i in 1..=5 {
        g.execute(&target(&fx.url, &format!("INSERT INTO {t} VALUES ({i}, 'n{i}')")), tok()).await.unwrap();
    }
    let (first, cursor) = g.execute_first_chunk(&target(&fx.url, &format!("SELECT ID FROM {t} ORDER BY ID")), 2, tok()).await.unwrap();
    assert_eq!(first.rows.len(), 2);
    let mut cursor = cursor.expect("3 rows left");
    let (rest, done) = cursor.fetch(10).await.unwrap();
    assert_eq!((rest.len(), done), (3, true));
    drop(cursor); // 커서가 연결을 잡고 있으므로 커밋 전에 닫는다 (서버도 그렇게 한다)
    g.rollback().await.unwrap();
    assert_eq!(committed_count(&mut fx.other, &t).await, 0);
    drop(g);
    sessions.remove("tab-3");

    assert_eq!(pool.stats(&fx.url).unwrap(), before, "manual-commit sessions do not use the pool");
    fx.drop_table().await;
}
