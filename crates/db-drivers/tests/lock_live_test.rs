//! 다른 세션의 잠금과 취소: 취소한 DML 은 나중에라도 반영되지 않고, PostgreSQL 자동 커밋의 잠금 조회는 잠금을 남기지 않는다.
//!
//! 접속 정보는 환경변수로만 받는다 (affected_rows_live_test 와 같음). Oracle 은 oracle_cancel_dml_test 가 확인한다.
//! 실행: cargo test -p db-drivers --test lock_live_test -- --nocapture

use db_core::{DataValue, DatabaseKind, DbConnection, DbError, QueryResult};
use db_drivers::{execute_first_chunk_pooled, ConnectionPool, DriverFactory, ParallelQueryExecutor, PoolConfig, QueryTarget, TxSessions};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn tok() -> CancellationToken {
    CancellationToken::new()
}

async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

fn cancel_after(ms: u64) -> CancellationToken {
    let token = tok();
    let t = token.clone();
    tokio::spawn(async move {
        sleep_ms(ms).await;
        t.cancel();
    });
    token
}

fn env() -> Option<(DatabaseKind, String)> {
    let kind = match std::env::var("DB_TEST_KIND").ok().as_deref() {
        Some("postgres") => DatabaseKind::Postgres,
        Some("mysql") => DatabaseKind::Mysql,
        Some("mssql") => DatabaseKind::Mssql,
        _ => {
            eprintln!("DB_TEST_KIND/DB_TEST_URL not set; skipping");
            return None;
        }
    };
    Some((kind, std::env::var("DB_TEST_URL").ok().filter(|s| !s.is_empty())?))
}

struct Fixture {
    kind: DatabaseKind,
    url: String,
    table: String,
    factory: DriverFactory,
    pool: Arc<ConnectionPool>,
    eye: Box<dyn DbConnection>,
}

impl Fixture {
    /// 행 `rows` 개(id 1.., v = 0)가 있는 테이블
    async fn new(label: &str, rows: usize) -> Option<Self> {
        let (kind, url) = env()?;
        let factory = DriverFactory::new();
        let table = format!("orcatest_lock_{label}_{}", std::process::id());
        let mut eye = factory.get_driver(kind).unwrap().connect(&url).await.expect("connect");
        eye.execute_statement(&format!("CREATE TABLE {table} (id INT PRIMARY KEY, v INT)"), &[], tok()).await.expect("create");
        for from in (1..=rows).step_by(500) {
            let values: Vec<String> = (from..=rows.min(from + 499)).map(|i| format!("({i}, 0)")).collect();
            eye.execute_statement(&format!("INSERT INTO {table} VALUES {}", values.join(", ")), &[], tok()).await.unwrap();
        }
        Some(Self { kind, url, table, factory, pool: ConnectionPool::new(), eye })
    }

    async fn connect(&self) -> Box<dyn DbConnection> {
        self.factory.get_driver(self.kind).unwrap().connect(&self.url).await.unwrap()
    }

    fn target(&self, sql: &str) -> QueryTarget {
        QueryTarget {
            id: "t".into(),
            kind: self.kind,
            connection_url: self.url.clone(),
            sql: sql.replace("{t}", &self.table),
            params: vec![],
            pre: vec![],
            pool: Some(PoolConfig::default()),
        }
    }

    async fn run(&mut self, sql: &str) -> Result<QueryResult, DbError> {
        self.eye.execute_query(&sql.replace("{t}", &self.table), &[], tok()).await
    }

    async fn sum(&mut self) -> String {
        match &self.run("SELECT SUM(v) FROM {t}").await.unwrap().rows[0].values[0] {
            DataValue::Int(n) => n.to_string(),
            DataValue::Text(s) => s.clone(),
            v => format!("{v:?}"),
        }
    }

    async fn drop_table(mut self) {
        self.run("DROP TABLE {t}").await.unwrap();
    }
}

/// 다른 세션의 잠금을 기다리는 UPDATE 를 취소한 뒤 잠금을 푼다
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_update_is_not_applied_after_the_lock_is_released() {
    let Some(mut fx) = Fixture::new("cancel", 3).await else { return };
    let kind = fx.kind;
    for multi in [false, true] {
        let mut holder = fx.connect().await;
        holder.begin_transaction().await.unwrap();
        holder.execute_statement(&format!("UPDATE {} SET v = 100 WHERE id = 3", fx.table), &[], tok()).await.unwrap();
        let target = fx.target("UPDATE {t} SET v = v + 1");
        let error = if multi {
            ParallelQueryExecutor::execute_parallel_pooled(&fx.factory, Some(&fx.pool), vec![target], cancel_after(1000)).await.remove(0).result.err()
        } else {
            execute_first_chunk_pooled(&fx.factory, Some(&fx.pool), &target, 100, cancel_after(1000)).await.err()
        };
        assert!(matches!(error, Some(DbError::Cancelled)), "{kind:?}: {error:?}");
        sleep_ms(1000).await;
        holder.rollback().await.unwrap();
        sleep_ms(2000).await;
        assert_eq!(fx.sum().await, "0", "{kind:?} auto-commit, multi={multi}");
    }
    // 수동 커밋: 취소한 문장이 다음 커밋에 섞이지 않는다
    let sessions = TxSessions::new();
    let s = sessions.open(&fx.factory, "tab", kind, &fx.url).await.unwrap();
    let mut g = s.lock().await;
    g.execute_first_chunk(&fx.target("UPDATE {t} SET v = 5 WHERE id = 1"), 100, tok()).await.unwrap();
    let mut holder = fx.connect().await;
    holder.begin_transaction().await.unwrap();
    holder.execute_statement(&format!("UPDATE {} SET v = 100 WHERE id = 3", fx.table), &[], tok()).await.unwrap();
    let r = g.execute_first_chunk(&fx.target("UPDATE {t} SET v = 7 WHERE id > 1"), 100, cancel_after(1000)).await.map(|_| ());
    holder.rollback().await.unwrap();
    sleep_ms(2000).await;
    let committed = if g.is_unusable() { "session closed".into() } else { format!("{:?}", g.commit().await) };
    drop(g);
    sessions.remove("tab");
    drop(s);
    sleep_ms(500).await;
    let sum = fx.sum().await;
    eprintln!("{kind:?} manual: cancel={r:?}, commit={committed}, sum={sum}");
    assert!(sum == "5" || sum == "0", "{kind:?}: the cancelled statement must not be committed: {sum}");
    fx.drop_table().await;
}

/// PostgreSQL: 다른 세션이 모든 행을 바로 잠글 수 있는지
async fn unlocked(fx: &mut Fixture, filter: &str) -> bool {
    match fx.run(&format!("SELECT id FROM {{t}} {filter} FOR UPDATE NOWAIT")).await {
        Ok(_) => true,
        Err(e) if e.to_string().contains("55P03") => false,
        Err(e) => panic!("{e}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_auto_commit_locking_selects_release_the_locks_at_once() {
    let Some(mut fx) = Fixture::new("select", 1200).await else { return };
    if fx.kind != DatabaseKind::Postgres {
        return fx.drop_table().await;
    }
    let (factory, pool) = (fx.factory.clone(), Arc::clone(&fx.pool));
    let page = |target: QueryTarget, token: CancellationToken| {
        let (factory, pool) = (factory.clone(), Arc::clone(&pool));
        async move { execute_first_chunk_pooled(&factory, Some(&pool), &target, 700, token).await }
    };
    for tail in [
        "FOR UPDATE", "FOR NO KEY UPDATE", "FOR SHARE", "FOR KEY SHARE", "FOR UPDATE NOWAIT", "FOR UPDATE SKIP LOCKED", "for /* x */ update OF a;",
        "FOR SHARE OF a FOR KEY SHARE OF a",
    ] {
        let sql = format!("SELECT a.id, a.v FROM {{t}} a ORDER BY id {tail}");
        let (r, cursor) = page(fx.target(&sql), tok()).await.expect(&sql);
        assert_eq!((r.rows.len(), r.columns.len(), r.columns[0].raw_type_name.as_str()), (700, 2, "INT4"), "{sql}");
        assert!(unlocked(&mut fx, "").await, "{sql}: no lock while the rest of the rows wait");
        let (rows, done) = cursor.expect("more rows").fetch(700).await.unwrap();
        assert_eq!((rows.len(), done, format!("{:?}", rows[0].values[0])), (500, true, "Int(701)".into()));
    }
    // CTE 안의 잠금
    let cte = "WITH a AS (SELECT id FROM {t} FOR UPDATE) SELECT id FROM a";
    drop(page(fx.target(cte), tok()).await.unwrap());
    assert!(unlocked(&mut fx, "").await);
    assert_eq!(pool.stats(&fx.url).unwrap().opened, 1, "the connection returns to the pool");

    // 오류, 취소: 잠금이 남지 않는다
    assert!(page(fx.target("SELECT 1 / (id - 900) FROM {t} ORDER BY id FOR UPDATE"), tok()).await.is_err());
    assert!(unlocked(&mut fx, "").await);
    let mut holder = fx.connect().await;
    holder.begin_transaction().await.unwrap();
    holder.execute_statement(&format!("UPDATE {} SET v = 1 WHERE id = 1200", fx.table), &[], tok()).await.unwrap();
    let r = page(fx.target("SELECT * FROM {t} ORDER BY id FOR UPDATE"), cancel_after(500)).await;
    assert!(matches!(r, Err(DbError::Cancelled)));
    assert!(unlocked(&mut fx, "WHERE id < 1200").await, "after a cancel");
    holder.rollback().await.unwrap();

    // 일반 SELECT 는 전처럼 서버 커서로 나눠 읽는다: 읽는 동안 트랜잭션이 열려 있다
    for sql in ["SELECT id, 'for update' FROM {t}", "SELECT id FROM {t} -- for update"] {
        let (_, cursor) = page(fx.target(sql), tok()).await.unwrap();
        let open = "SELECT COUNT(*) FROM pg_locks WHERE relation = '{t}'::regclass AND mode = 'AccessShareLock' AND pid <> pg_backend_pid()";
        assert_eq!(format!("{:?}", fx.run(open).await.unwrap().rows[0].values[0]), "Int(1)", "{sql}");
        drop(cursor);
        sleep_ms(200).await;
    }

    // 수동 커밋: 커밋이나 롤백할 때까지 잠근다
    let sessions = TxSessions::new();
    let s = sessions.open(&factory, "tab", fx.kind, &fx.url).await.unwrap();
    let mut g = s.lock().await;
    for commit in [true, false] {
        let (_, cursor) = g.execute_first_chunk(&fx.target("SELECT * FROM {t} ORDER BY id FOR UPDATE"), 10, tok()).await.unwrap();
        assert!(cursor.is_some() && !unlocked(&mut fx, "").await);
        drop(cursor);
        assert!(!unlocked(&mut fx, "").await);
        if commit { g.commit().await.unwrap() } else { g.rollback().await.unwrap() }
        assert!(unlocked(&mut fx, "").await);
    }
    drop(g);
    fx.drop_table().await;
}
