//! PostgreSQL 수동 커밋: 취소한 문장만 되돌리고 앞선 변경은 남긴다. 서버가 COMMIT 을 롤백으로 처리하면 성공이라고 하지 않는다.
//!
//! 접속 정보는 환경변수로만 받는다 (lock_live_test 와 같음, DB_TEST_KIND=postgres).
//! 실행: cargo test -p db-drivers --test postgres_tx_cancel_test -- --nocapture

use db_core::{DatabaseKind, DbConnection, DbError, RowCursor};
use db_drivers::{DriverFactory, QueryTarget, SharedTxSession, TxSessions};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn tok() -> CancellationToken {
    CancellationToken::new()
}

fn cancel_after(delay: Duration) -> CancellationToken {
    let token = tok();
    let t = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        t.cancel();
    });
    token
}

const LATER: Duration = Duration::from_millis(400);

struct Fixture {
    url: String,
    table: String,
    /// 다른 세션: 커밋된 값을 읽는다
    eye: Box<dyn DbConnection>,
    /// 3 번 행을 잠그는 세션
    holder: Box<dyn DbConnection>,
    sessions: std::sync::Arc<TxSessions>,
    session: SharedTxSession,
}

impl Fixture {
    async fn new() -> Option<Self> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let url = std::env::var("DB_TEST_URL").ok().filter(|s| !s.is_empty() && std::env::var("DB_TEST_KIND").as_deref() == Ok("postgres"));
        let Some(url) = url else {
            eprintln!("DB_TEST_KIND=postgres/DB_TEST_URL not set; skipping");
            return None;
        };
        let factory = DriverFactory::new();
        let driver = factory.get_driver(DatabaseKind::Postgres).unwrap();
        let table = format!("orcatest_txc_{}_{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        let mut eye = driver.connect(&url).await.expect("connect");
        eye.execute_statement(&format!("CREATE TABLE {table} (id INT PRIMARY KEY, v INT); INSERT INTO {table} SELECT g, 0 FROM generate_series(1, 3) g"), &[], tok())
            .await
            .unwrap();
        let holder = driver.connect(&url).await.unwrap();
        let sessions = TxSessions::new();
        let session = sessions.open(&factory, "tab", DatabaseKind::Postgres, &url).await.unwrap();
        Some(Self { url, table, eye, holder, sessions, session })
    }

    /// 화면처럼 첫 페이지만 읽거나(`paged`) 모두 읽는다. (행 수, 남은 커서)
    async fn run_with(&self, sql: &str, paged: bool, token: CancellationToken) -> Result<(usize, Option<Box<dyn RowCursor>>), DbError> {
        let target = QueryTarget {
            id: "t".into(),
            kind: DatabaseKind::Postgres,
            connection_url: self.url.clone(),
            sql: sql.replace("{t}", &self.table),
            params: vec![],
            pre: vec![],
            pool: None,
        };
        let mut s = self.session.lock().await;
        let r = if paged { s.execute_first_chunk(&target, 2, token).await } else { s.execute(&target, token).await.map(|r| (r, None)) };
        assert!(!s.is_unusable(), "{sql}: the session stays open");
        r.map(|(r, c)| (r.rows.len(), c))
    }

    async fn ok(&self, sql: &str) {
        self.run_with(sql, true, tok()).await.map(|_| ()).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    async fn err(&self, sql: &str) -> String {
        self.run_with(sql, true, tok()).await.map(|_| ()).expect_err(sql).to_string()
    }

    async fn cancel(&self, sql: &str, paged: bool) {
        let r = self.run_with(sql, paged, cancel_after(LATER)).await.map(|_| ());
        assert!(matches!(r, Err(DbError::Cancelled)), "{sql}: {r:?}");
    }

    async fn commit(&self) -> Result<(), DbError> {
        self.session.lock().await.commit().await
    }

    /// 다른 세션이 보는(커밋된) 값
    async fn values(&mut self) -> Vec<String> {
        let r = self.eye.execute_query(&format!("SELECT v FROM {} ORDER BY id", self.table), &[], tok()).await.unwrap();
        r.rows.iter().map(|r| r.values[0].to_display_string()).collect()
    }

    async fn reset(&mut self) {
        self.eye.execute_statement(&format!("UPDATE {} SET v = 0", self.table), &[], tok()).await.unwrap();
    }

    async fn hold(&mut self) {
        self.holder.begin_transaction().await.unwrap();
        self.holder.execute_statement(&format!("UPDATE {} SET v = v WHERE id = 3", self.table), &[], tok()).await.unwrap();
    }

    async fn free(&mut self) {
        self.holder.rollback().await.unwrap();
    }

    async fn drop_table(mut self) {
        self.sessions.remove("tab");
        drop(self.session);
        self.eye.execute_statement(&format!("DROP TABLE {}", self.table), &[], tok()).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_statement_is_undone_and_earlier_changes_are_committed() {
    let Some(mut fx) = Fixture::new().await else { return };
    fx.hold().await;
    for paged in [true, false] {
        for sql in [
            "UPDATE {t} SET v = 7 WHERE id > 1",
            "WITH d AS (UPDATE {t} SET v = 7 WHERE id > 1 RETURNING id) SELECT * FROM d",
            "UPDATE {t} SET v = 7 WHERE id = 2; UPDATE {t} SET v = 7 WHERE id = 3",
            "SELECT * FROM {t} ORDER BY id FOR UPDATE",
            "SELECT id, pg_sleep(5) FROM {t}",
            "DO $$ BEGIN UPDATE {t} SET v = 7 WHERE id = 2; PERFORM pg_sleep(5); END $$",
            "EXPLAIN ANALYZE SELECT pg_sleep(5)",
        ] {
            fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
            fx.cancel(sql, paged).await;
            fx.ok("UPDATE {t} SET v = v + 1 WHERE id = 1").await;
            fx.commit().await.unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(fx.values().await, ["6", "0", "0"], "{sql} paged={paged}");
            assert!(!fx.session.lock().await.pending);
            fx.eye.execute_statement(&format!("UPDATE {} SET v = 0 WHERE id < 3", fx.table), &[], tok()).await.unwrap();
        }
    }
    // 취소한 문장이 잡은 잠금만 풀린다
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    fx.cancel("SELECT * FROM {t} WHERE id > 1 ORDER BY id FOR UPDATE", true).await;
    let mut free = Vec::new();
    for id in [1, 2] {
        free.push(fx.eye.execute_query(&format!("SELECT id FROM {} WHERE id = {id} FOR UPDATE NOWAIT", fx.table), &[], tok()).await.is_ok());
    }
    assert_eq!(free, [false, true]);
    fx.free().await;
    fx.drop_table().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_the_server_turned_into_a_rollback_is_an_error() {
    let Some(mut fx) = Fixture::new().await else { return };
    // 문장 오류: PostgreSQL 은 트랜잭션을 중단하고, 그 뒤의 문장은 모두 실패한다 (그대로)
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    assert!(fx.err("UPDATE {t} SET v = 1 / 0").await.contains("22012"));
    assert!(fx.err("UPDATE {t} SET v = 6 WHERE id = 1").await.contains("25P02"));
    let e = fx.commit().await.expect_err("nothing was committed").to_string();
    assert!(e.contains("rolled back"), "{e}");
    assert!(!fx.session.lock().await.pending, "nothing is left to commit");
    assert_eq!(fx.values().await, ["0", "0", "0"]);
    // 직접 쓴 COMMIT 도 같다
    for sql in ["COMMIT", "end", "/* x */ commit work;", "COMMIT AND CHAIN"] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        fx.err("SELECT 1 / 0").await;
        let e = fx.err(sql).await;
        assert!(e.contains("rolled back"), "{sql}: {e}");
        assert_eq!(fx.values().await, ["0", "0", "0"]);
        fx.ok("UPDATE {t} SET v = 6 WHERE id = 1").await;
        fx.ok(sql).await;
        assert_eq!(fx.values().await, ["6", "0", "0"], "{sql}");
        fx.ok("ROLLBACK").await;
        fx.reset().await;
    }
    // 커밋할 때 걸리는 제약 조건
    fx.ok("ALTER TABLE {t} ADD CONSTRAINT {t}_u UNIQUE (v, id) DEFERRABLE INITIALLY DEFERRED; ALTER TABLE {t} DROP CONSTRAINT {t}_pkey").await;
    fx.commit().await.unwrap();
    fx.ok("INSERT INTO {t} VALUES (1, 0)").await;
    let e = fx.commit().await.expect_err("deferred constraint").to_string();
    assert!(e.contains("23505") && e.contains("rolled back"), "{e}");
    assert!(!fx.session.lock().await.pending);
    // 트랜잭션이 없을 때의 커밋은 전처럼 성공한다
    fx.commit().await.unwrap();
    fx.drop_table().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_does_not_get_in_the_way_of_the_users_own_transaction_control() {
    let Some(mut fx) = Fixture::new().await else { return };
    fx.hold().await;
    // 사용자의 세이브포인트와 취소
    fx.ok("BEGIN").await;
    fx.ok("UPDATE {t} SET v = 1 WHERE id = 1").await;
    fx.ok("SAVEPOINT a").await;
    fx.ok("UPDATE {t} SET v = 2 WHERE id = 1").await;
    fx.cancel("UPDATE {t} SET v = 9", true).await;
    fx.ok("SAVEPOINT b").await;
    fx.ok("UPDATE {t} SET v = 3 WHERE id = 1").await;
    fx.ok("ROLLBACK TO SAVEPOINT b").await;
    fx.ok("RELEASE SAVEPOINT b").await;
    fx.ok("UPDATE {t} SET v = 4 WHERE id = 2").await;
    fx.ok("ROLLBACK TO a").await;
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 2").await;
    // 오류 뒤에 자기 세이브포인트로 돌아가기
    fx.err("SELECT 1 / 0").await;
    fx.ok("ROLLBACK TO a").await;
    fx.ok("UPDATE {t} SET v = 6 WHERE id = 2").await;
    fx.ok("COMMIT").await;
    assert_eq!(fx.values().await, ["1", "6", "0"]);
    fx.free().await;
    fx.reset().await;
    // 문장 안에서 트랜잭션을 끝내거나 세이브포인트를 만드는 묶음
    fx.ok("UPDATE {t} SET v = 1 WHERE id = 1; COMMIT; BEGIN; UPDATE {t} SET v = 2 WHERE id = 2").await;
    assert_eq!(fx.values().await, ["1", "0", "0"]);
    fx.ok("UPDATE {t} SET v = 3 WHERE id = 3; SAVEPOINT s; UPDATE {t} SET v = 4 WHERE id = 3").await;
    fx.ok("ROLLBACK TO s").await;
    fx.commit().await.unwrap();
    assert_eq!(fx.values().await, ["1", "2", "3"]);
    // 트랜잭션의 첫 문장이어야 하는 설정
    fx.ok("BEGIN").await;
    fx.ok("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE").await;
    fx.ok("SELECT 1 / (current_setting('transaction_isolation') = 'serializable')::int").await;
    fx.ok("ROLLBACK").await;
    // 나눠 읽는 커서는 첫 페이지 뒤에도 이어서 읽는다. 같은 이름의 세이브포인트가 쌓이지 않는다
    let (n, cursor) = fx.run_with("SELECT * FROM {t} ORDER BY id FOR UPDATE", true, tok()).await.unwrap();
    let mut cursor = cursor.expect("one more row");
    assert_eq!((n, cursor.fetch(5).await.map(|(r, done)| (r.len(), done)).unwrap()), (2, (1, true)));
    drop(cursor);
    assert!(fx.eye.execute_query(&format!("SELECT 1 FROM {} FOR UPDATE NOWAIT", fx.table), &[], tok()).await.is_err(), "locks stay until the commit");
    fx.commit().await.unwrap();
    assert!(fx.eye.execute_query(&format!("SELECT 1 FROM {} FOR UPDATE NOWAIT", fx.table), &[], tok()).await.is_ok());
    // 조회만 하면 트랜잭션을 열지 않는다
    fx.run_with("SELECT * FROM {t}", false, tok()).await.unwrap();
    fx.run_with("SELECT 1 / 0", false, tok()).await.map(|_| ()).unwrap_err();
    fx.run_with("SELECT * FROM {t}", false, tok()).await.unwrap();
    fx.drop_table().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_apply_keeps_earlier_changes() {
    let Some(mut fx) = Fixture::new().await else { return };
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    fx.hold().await;
    let sqls = (2..=3).map(|i| format!("UPDATE {} SET v = 7 WHERE id = {i}", fx.table)).collect();
    let r = fx.session.lock().await.apply_cancellable(sqls, &cancel_after(LATER)).await;
    assert!(r.error.as_deref().is_some_and(|e| e.contains("earlier changes in the transaction are kept")), "{r:?}");
    fx.free().await;
    fx.commit().await.unwrap();
    assert_eq!(fx.values().await, ["5", "0", "0"]);
    fx.drop_table().await;
}

/// 취소가 언제 닿든 보고한 결과와 데이터가 같고, 앞선 변경은 남는다
#[tokio::test(flavor = "multi_thread")]
async fn the_outcome_matches_the_data_whenever_the_cancel_arrives() {
    let Some(mut fx) = Fixture::new().await else { return };
    let (mut finished, mut cancelled) = (0, 0);
    for i in 0..250u64 {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let token = cancel_after(Duration::from_micros(i * 80));
        let r = fx.run_with("UPDATE {t} SET v = 7 WHERE id = 2 AND pg_sleep(0.012) IS NOT NULL", i % 2 == 0, token).await.map(|_| ());
        fx.commit().await.unwrap_or_else(|e| panic!("run {i} ({r:?}): {e}"));
        let expected = match r {
            Ok(()) => "7",
            Err(DbError::Cancelled) => "0",
            Err(e) => panic!("run {i}: {e}"),
        };
        if expected == "7" { finished += 1 } else { cancelled += 1 }
        assert_eq!(fx.values().await, ["5", expected, "0"], "run {i}");
        fx.reset().await;
    }
    eprintln!("race: {finished} finished, {cancelled} cancelled");
    assert!(finished > 0 && cancelled > 0);
    fx.drop_table().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_commit_speed() {
    let Some(fx) = Fixture::new().await else { return };
    for sql in ["UPDATE {t} SET v = v + 1 WHERE id = 1", "SELECT * FROM {t} WHERE id = 1"] {
        let mut times = Vec::new();
        for _ in 0..300 {
            let start = Instant::now();
            fx.ok(sql).await;
            times.push(start.elapsed());
        }
        times.sort();
        eprintln!("{sql} x300: median {:?}, p90 {:?}", times[150], times[270]);
    }
    fx.commit().await.unwrap();
    fx.drop_table().await;
}
