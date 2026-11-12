//! PostgreSQL / MySQL / MSSQL 실서버: 수동 커밋 세션(TxSession) 통합 테스트 (Oracle 은 oracle_tx_test.rs).
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql
//!   DB_TEST_URL=mssql://user:password@host:1433/db   (비밀번호는 퍼센트 인코딩)
//! 실행: cargo test -p db-drivers --test tx_session_live_test -- --nocapture --test-threads=1

use db_core::{DataValue, DatabaseKind, DbConnection};
use db_drivers::{ConnectionPool, DriverFactory, PoolConfig, QueryTarget, TxSessions};
use tokio_util::sync::CancellationToken;

fn tok() -> CancellationToken {
    CancellationToken::new()
}

fn env() -> Option<(DatabaseKind, String)> {
    let kind = match std::env::var("DB_TEST_KIND").ok()?.as_str() {
        "postgres" => DatabaseKind::Postgres,
        "mysql" => DatabaseKind::Mysql,
        "mssql" => DatabaseKind::Mssql,
        _ => return None,
    };
    let url = std::env::var("DB_TEST_URL").ok().filter(|s| !s.is_empty())?;
    Some((kind, url))
}

fn table_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("t_dbtool_tx_{}_{}", nanos % 1_000_000_000, SEQ.fetch_add(1, Ordering::Relaxed))
}

fn target(kind: DatabaseKind, url: &str, sql: &str) -> QueryTarget {
    QueryTarget { id: "t".into(), kind, connection_url: url.into(), sql: sql.into(), params: vec![], pre: vec![], pool: None }
}

struct Fixture {
    kind: DatabaseKind,
    url: String,
    table: String,
    factory: DriverFactory,
    /// 자동 커밋 연결: 커밋된 것만 본다
    other: Box<dyn DbConnection>,
}

impl Fixture {
    async fn new() -> Option<Self> {
        let Some((kind, url)) = env() else {
            eprintln!("DB_TEST_KIND/DB_TEST_URL not set; skipping");
            return None;
        };
        let factory = DriverFactory::new();
        let mut other = factory.get_driver(kind).unwrap().connect(&url).await.expect("connect");
        let table = table_name();
        other
            .execute_statement(&format!("CREATE TABLE {table} (id INT PRIMARY KEY, name VARCHAR(30))"), &[], tok())
            .await
            .expect("create table");
        Some(Self { kind, url, table, factory, other })
    }

    fn t(&self, sql: &str) -> QueryTarget {
        target(self.kind, &self.url, &sql.replace("{t}", &self.table))
    }

    /// 다른 연결에서 본 커밋된 행 수. MSSQL 은 잠긴(커밋 전) 행에서 기다리지 않도록 READPAST 로 건너뛴다
    async fn committed(&mut self) -> i64 {
        let hint = if self.kind == DatabaseKind::Mssql { " WITH (READPAST)" } else { "" };
        let r = self.other.execute_query(&format!("SELECT COUNT(*) FROM {}{hint}", self.table), &[], tok()).await.unwrap();
        int(&r.rows[0].values[0])
    }

    async fn drop_table(mut self) {
        let _ = self.other.execute_statement(&format!("DROP TABLE {}", self.table), &[], tok()).await;
    }
}

fn int(v: &DataValue) -> i64 {
    match v {
        DataValue::Int(n) => *n,
        DataValue::Float(f) => *f as i64,
        DataValue::Text(s) => s.parse().unwrap(),
        v => panic!("expected a number, got {v:?}"),
    }
}

#[tokio::test]
async fn manual_session_commit_rollback_and_close() {
    let Some(mut fx) = Fixture::new().await else { return };
    let sessions = TxSessions::new();
    let s = sessions.open(&fx.factory, "tab-1", fx.kind, &fx.url).await.expect("open session");
    let mut g = s.lock().await;

    g.execute(&fx.t("SELECT * FROM {t}"), tok()).await.unwrap();
    assert!(!g.pending, "a SELECT leaves nothing to commit");

    g.execute(&fx.t("INSERT INTO {t} VALUES (1, 'a')"), tok()).await.unwrap();
    assert!(g.pending);
    let r = g.execute(&fx.t("SELECT COUNT(*) FROM {t}"), tok()).await.unwrap();
    assert_eq!(int(&r.rows[0].values[0]), 1, "the session sees its own change");
    assert_eq!(fx.committed().await, 0, "other sessions do not");

    g.commit().await.unwrap();
    assert!(!g.pending);
    assert_eq!(fx.committed().await, 1);

    g.execute(&fx.t("INSERT INTO {t} VALUES (2, 'b')"), tok()).await.unwrap();
    assert_eq!(fx.committed().await, 1, "still manual after commit");
    g.rollback().await.unwrap();
    assert_eq!(fx.committed().await, 1);

    g.execute(&fx.t("INSERT INTO {t} VALUES (3, 'c')"), tok()).await.unwrap();
    assert_eq!(fx.committed().await, 1, "still manual after rollback");
    g.execute(&fx.t("COMMIT"), tok()).await.unwrap();
    assert!(!g.pending, "a COMMIT statement clears pending");
    assert_eq!(fx.committed().await, 2);

    // 세션을 닫으면 커밋하지 않은 변경은 버려진다
    g.execute(&fx.t("INSERT INTO {t} VALUES (4, 'd')"), tok()).await.unwrap();
    drop(g);
    drop(s);
    sessions.remove("tab-1");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(fx.committed().await, 2, "closing the session rolls back");
    fx.drop_table().await;
}

#[tokio::test]
async fn apply_in_session_undoes_only_the_failed_apply() {
    let Some(mut fx) = Fixture::new().await else { return };
    let t = fx.table.clone();
    let sessions = TxSessions::new();
    let s = sessions.open(&fx.factory, "tab-2", fx.kind, &fx.url).await.expect("open session");
    let mut g = s.lock().await;

    // 열린 트랜잭션이 없는 상태의 Apply (MSSQL 은 세이브포인트 없이 실행) → 실패하면 전체 롤백
    let bad_first = g.apply(vec![format!("INSERT INTO {t} VALUES (9, 'z')"), format!("UPDATE {t} SET name = 'x' WHERE id = 999")]).await;
    assert!(bad_first.error.as_deref().unwrap_or("").contains("0 row(s)"), "{:?}", bad_first.error);
    let r = g.execute(&fx.t("SELECT COUNT(*) FROM {t}"), tok()).await.unwrap();
    assert_eq!(int(&r.rows[0].values[0]), 0, "first failed apply undone");

    g.execute(&fx.t("INSERT INTO {t} VALUES (1, 'a')"), tok()).await.unwrap();
    let ok = g.apply(vec![format!("UPDATE {t} SET name = 'A' WHERE id = 1"), format!("INSERT INTO {t} VALUES (2, 'b')")]).await;
    assert!(ok.error.is_none(), "{:?}", ok.error);
    assert_eq!(ok.statements.iter().map(|s| s.1).collect::<Vec<_>>(), vec![1, 1]);
    assert_eq!(fx.committed().await, 0, "apply in a session does not commit");

    let bad = g.apply(vec![format!("INSERT INTO {t} VALUES (3, 'c')"), format!("UPDATE {t} SET name = 'x' WHERE id = 999")]).await;
    assert!(bad.error.as_deref().unwrap_or("").contains("0 row(s)"), "{:?}", bad.error);
    let dup = g.apply(vec![format!("INSERT INTO {t} VALUES (1, 'dup')")]).await;
    assert!(dup.error.is_some(), "duplicate key must fail");
    assert!(g.pending);

    let r = g.execute(&fx.t("SELECT id, name FROM {t} ORDER BY id"), tok()).await.unwrap();
    assert_eq!(r.rows.len(), 2, "{:?}", r.rows);
    assert!(matches!(&r.rows[0].values[1], DataValue::Text(s) if s == "A"));

    g.commit().await.unwrap();
    assert_eq!(fx.committed().await, 2);
    drop(g);
    sessions.remove("tab-2");
    fx.drop_table().await;
}

#[tokio::test]
async fn session_cursor_and_pool_isolation() {
    let Some(mut fx) = Fixture::new().await else { return };
    let pool = ConnectionPool::new();
    drop(pool.acquire(&fx.factory, fx.kind, &fx.url, &PoolConfig::default()).await.unwrap());
    let before = pool.stats(&fx.url).unwrap();

    let sessions = TxSessions::new();
    let s = sessions.open(&fx.factory, "tab-3", fx.kind, &fx.url).await.expect("open session");
    let mut g = s.lock().await;
    for i in 1..=5 {
        g.execute(&fx.t(&format!("INSERT INTO {{t}} VALUES ({i}, 'n{i}')")), tok()).await.unwrap();
    }
    let (first, cursor) = g.execute_first_chunk(&fx.t("SELECT id FROM {t} ORDER BY id"), 2, tok()).await.unwrap();
    assert_eq!(first.rows.len(), 2);
    let mut cursor = cursor.expect("3 rows left");
    let (rest, done) = cursor.fetch(10).await.unwrap();
    assert_eq!((rest.len(), done), (3, true));
    drop(cursor);
    g.rollback().await.unwrap();
    assert_eq!(fx.committed().await, 0);
    drop(g);
    sessions.remove("tab-3");

    assert_eq!(pool.stats(&fx.url).unwrap(), before, "manual-commit sessions do not use the pool");
    fx.drop_table().await;
}
