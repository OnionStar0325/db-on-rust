//! 수동 커밋: 문장이 실패하거나 취소되면서 DB 가 트랜잭션 전체를 롤백한 경우, 그때 바로 알리고 그 뒤의 커밋을 성공이라고 하지 않는다.
//! 트랜잭션이 남아 있는 실패(제약 위반, 잠금 대기 시간 초과 등)는 전과 같다.
//!
//! SQLite 는 항상 돌고, 나머지는 접속 정보를 환경변수로 받는다 (DB_TEST_KIND=mysql | mssql, DB_TEST_URL).
//! 실행: cargo test -p db-drivers --test tx_rolled_back_test -- --nocapture

use db_core::{DatabaseKind, DbConnection, DbError};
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

struct Fixture {
    kind: DatabaseKind,
    url: String,
    table: String,
    /// 다른 세션: 커밋된 값을 읽고, 잠금을 잡는다
    other: Box<dyn DbConnection>,
    sessions: std::sync::Arc<TxSessions>,
    session: SharedTxSession,
}

fn name() -> String {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    format!("orcatest_rb_{}_{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 1000 행을 여섯 번 곱해 훑는, 스스로는 끝나지 않는 SQLite 조건
const SLOW: &str = "(SELECT count(*) FROM {t} a, {t} b, {t} c, {t} d, {t} e, {t} f) > 0";

impl Fixture {
    async fn sqlite() -> Self {
        let p = std::env::temp_dir().join(format!("{}.db", name()));
        let _ = std::fs::remove_file(&p);
        let mut fx = Self::open(DatabaseKind::Sqlite, format!("sqlite://{}", p.to_string_lossy().replace('\\', "/"))).await;
        fx.other_ok("INSERT INTO {t} SELECT value, 0 FROM generate_series(4, 1000)").await;
        fx
    }

    async fn live(wanted: DatabaseKind) -> Option<Self> {
        let kind = match std::env::var("DB_TEST_KIND").as_deref() {
            Ok("mysql") => DatabaseKind::Mysql,
            Ok("mssql") => DatabaseKind::Mssql,
            _ => return None,
        };
        let url = std::env::var("DB_TEST_URL").ok().filter(|s| !s.is_empty() && kind == wanted)?;
        Some(Self::open(kind, url).await)
    }

    async fn open(kind: DatabaseKind, url: String) -> Self {
        let factory = DriverFactory::new();
        let other = factory.get_driver(kind).unwrap().connect(&url).await.expect("connect");
        let sessions = TxSessions::new();
        let session = sessions.open(&factory, "tab", kind, &url).await.unwrap();
        let mut fx = Self { kind, url, table: name(), other, sessions, session };
        fx.other_ok("CREATE TABLE {t} (id INT PRIMARY KEY, v INT)").await;
        fx.other_ok("INSERT INTO {t} VALUES (1, 0), (2, 0), (3, 0)").await;
        fx
    }

    fn sql(&self, sql: &str) -> String {
        sql.replace("generate_series(4, 1000)", "(WITH RECURSIVE g(value) AS (SELECT 4 UNION ALL SELECT value + 1 FROM g WHERE value < 1000) SELECT value FROM g)")
            .replace("{t}", &self.table)
    }

    async fn other_ok(&mut self, sql: &str) {
        let sql = self.sql(sql);
        self.other.execute_statement(&sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    async fn run_with(&self, sql: &str, paged: bool, token: CancellationToken) -> Result<(), DbError> {
        let target = QueryTarget { id: "t".into(), kind: self.kind, connection_url: self.url.clone(), sql: self.sql(sql), params: vec![], pre: vec![], pool: None };
        let mut s = self.session.lock().await;
        if paged {
            s.execute_first_chunk(&target, 100, token).await.map(|_| ())
        } else {
            s.execute(&target, token).await.map(|_| ())
        }
    }

    async fn ok(&self, sql: &str) {
        self.run_with(sql, true, tok()).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    async fn err(&self, sql: &str) -> String {
        self.run_with(sql, true, tok()).await.expect_err(sql).to_string()
    }

    async fn pending(&self) -> bool {
        self.session.lock().await.pending
    }

    async fn commit(&self) -> Result<(), DbError> {
        self.session.lock().await.commit().await
    }

    /// 다른 세션이 보는(커밋된) 1, 2, 3 번 행의 값. 잠겨 있으면 기다리지 않는다
    async fn values(&mut self) -> String {
        let hint = if self.kind == DatabaseKind::Mssql { " WITH (READPAST)" } else { "" };
        let sql = self.sql(&format!("SELECT v FROM {{t}}{hint} WHERE id < 4 ORDER BY id"));
        let r = self.other.execute_query(&sql, &[], tok()).await.unwrap();
        r.rows.iter().map(|r| r.values[0].to_display_string()).collect::<Vec<_>>().join(",")
    }

    /// 앞선 변경까지 롤백한 실패 뒤: 커밋(버튼이나 직접 쓴 COMMIT)은 오류고, 다음 문장은 새 수동 커밋 트랜잭션이다
    async fn assert_lost(&mut self, what: &str, error: &str, typed_commit: bool) {
        assert!(error.contains("all uncommitted changes"), "{what}: the error says that earlier changes are gone: {error}");
        assert!(!self.pending().await, "{what}: nothing is left to commit");
        let e = if typed_commit { self.err("COMMIT").await } else { self.commit().await.expect_err(what).to_string() };
        assert!(e.starts_with("Nothing was committed"), "{what}: {e}");
        assert_eq!(self.values().await, "0,0,0", "{what}");
        self.ok("UPDATE {t} SET v = 8 WHERE id = 1").await;
        assert!(self.pending().await);
        assert_ne!(self.values().await.split(',').next(), Some("8"), "{what}: the next statement is not committed by itself");
        self.commit().await.unwrap_or_else(|e| panic!("{what}: new changes are committed: {e}"));
        assert_eq!(self.values().await, "8,0,0", "{what}");
        self.other_ok("UPDATE {t} SET v = 0").await;
    }

    /// 실패했지만 앞선 변경은 남아 있고 커밋된다
    async fn assert_kept(&mut self, what: &str, error: &str) {
        assert!(!error.contains("rolled back"), "{what}: {error}");
        assert!(self.pending().await, "{what}");
        self.commit().await.unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(self.values().await, "5,0,0", "{what}");
        self.other_ok("UPDATE {t} SET v = 0").await;
    }

    async fn close(mut self) {
        self.sessions.remove("tab");
        drop(self.session);
        let sql = format!("DROP TABLE {}", self.table);
        self.other.execute_statement(&sql, &[], tok()).await.unwrap();
        drop(self.other);
        if let Some(path) = self.url.strip_prefix("sqlite://") {
            let _ = std::fs::remove_file(path);
        }
    }

    /// 세션이 1 번을 바꾼 뒤 교착 상태의 희생자가 되게 한다. 세션이 실행한 문장의 오류를 돌려준다.
    /// `apply` 면 그리드 적용의 문장으로 실행한다
    async fn deadlock(&mut self, apply: bool) -> String {
        if self.kind == DatabaseKind::Mssql {
            self.ok("SET DEADLOCK_PRIORITY LOW").await;
        }
        self.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        self.other.begin_transaction().await.unwrap();
        // MySQL 은 적게 바꾼 쪽을 희생자로 고른다
        let many = (100..160).map(|i| format!("({i}, 0)")).collect::<Vec<_>>().join(", ");
        self.other_ok(&format!("INSERT INTO {{t}} VALUES {many}")).await;
        self.other_ok("UPDATE {t} SET v = v WHERE id = 2").await;
        let (one, two) = (self.sql("UPDATE {t} SET v = v WHERE id = 1"), "UPDATE {t} SET v = 6 WHERE id = 2");
        let mut other = std::mem::replace(&mut self.other, DriverFactory::new().get_driver(self.kind).unwrap().connect(&self.url).await.unwrap());
        let waiting = tokio::spawn(async move {
            other.execute_statement(&one, &[], tok()).await.expect("the other session wins");
            other.rollback().await.unwrap();
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let error = if apply {
            let sqls = vec![self.sql("UPDATE {t} SET v = 6 WHERE id = 3"), self.sql(two)];
            self.session.lock().await.apply(sqls).await.error.expect("deadlock")
        } else {
            self.err(two).await
        };
        waiting.await.unwrap();
        error
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_cancelling_a_change_reports_that_everything_was_rolled_back() {
    let mut fx = Fixture::sqlite().await;
    let slow = format!("UPDATE {{t}} SET v = 7 WHERE id = 2 AND {SLOW}");
    for (paged, typed) in [(true, false), (false, true)] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        // 세이브포인트도 함께 사라진다: SQLite 는 쓰는 문장이 멈추면 트랜잭션 전체를 롤백한다
        fx.ok("SAVEPOINT mine").await;
        let e = fx.run_with(&slow, paged, cancel_after(Duration::from_millis(150))).await.expect_err("cancelled").to_string();
        assert!(e.starts_with("Cancelled by user"), "{e}");
        assert!(fx.err("ROLLBACK TO mine").await.contains("no such savepoint"));
        fx.assert_lost("cancel", &e, typed).await;
    }
    // 앞선 변경이 없으면 잃은 것도 없다: 조용히 취소된다
    let r = fx.run_with(&slow, true, cancel_after(Duration::from_millis(150))).await;
    assert!(matches!(r, Err(DbError::Cancelled)), "{r:?}");
    assert!(!fx.pending().await);
    fx.commit().await.unwrap();
    fx.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_failures_that_keep_the_transaction_are_unchanged() {
    let mut fx = Fixture::sqlite().await;
    // 조회를 취소하면 앞선 변경은 남는다
    for paged in [true, false] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let r = fx.run_with(&format!("SELECT {SLOW}"), paged, cancel_after(Duration::from_millis(150))).await;
        assert!(matches!(r, Err(DbError::Cancelled)), "{r:?}");
        fx.assert_kept("cancelled SELECT", "").await;
    }
    for sql in ["INSERT INTO {t} VALUES (1, 1)", "SELECT nope FROM {t}", "UPDTE x"] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let e = fx.err(sql).await;
        fx.assert_kept(sql, &e).await;
    }
    // 직접 쓴 트랜잭션 제어
    fx.ok("BEGIN").await;
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    fx.ok("SAVEPOINT a").await;
    fx.ok("UPDATE {t} SET v = 6 WHERE id = 2").await;
    fx.ok("ROLLBACK TO a").await;
    fx.ok("COMMIT").await;
    assert_eq!(fx.values().await, "5,0,0");
    assert!(!fx.pending().await);
    fx.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_other_whole_transaction_rollbacks_and_apply() {
    let mut fx = Fixture::sqlite().await;
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let e = fx.err("INSERT OR ROLLBACK INTO {t} VALUES (1, 1)").await;
    assert!(e.contains("UNIQUE"), "the original error stays: {e}");
    fx.assert_lost("OR ROLLBACK", &e, false).await;
    // 그리드 적용을 취소한 경우
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let sqls = vec![fx.sql("UPDATE {t} SET v = 7 WHERE id = 3"), fx.sql(&format!("UPDATE {{t}} SET v = 7 WHERE id = 2 AND {SLOW}"))];
    let r = fx.session.lock().await.apply_cancellable(sqls, &cancel_after(Duration::from_millis(150))).await;
    let e = r.error.expect("cancelled");
    assert!(e.starts_with("Cancelled by user") && !e.contains("are kept"), "{e}");
    fx.assert_lost("apply", &e, true).await;
    // 사용자가 롤백 버튼을 누른 뒤의 커밋은 전과 같다
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    fx.err("INSERT OR ROLLBACK INTO {t} VALUES (1, 1)").await;
    fx.session.lock().await.rollback().await.unwrap();
    fx.commit().await.expect("the user rolled back: nothing to report");
    fx.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mysql_deadlock_reports_that_everything_was_rolled_back() {
    let Some(mut fx) = Fixture::live(DatabaseKind::Mysql).await else { return };
    for (apply, typed) in [(false, false), (false, true), (true, false)] {
        let e = fx.deadlock(apply).await;
        assert!(e.contains("Deadlock"), "{e}");
        fx.assert_lost(&format!("deadlock apply={apply}"), &e, typed).await;
    }
    // 앞선 변경이 남는 실패: 잠금 대기 시간 초과(기본 설정), 중복 키, 구문 오류, 취소
    fx.ok("SET SESSION innodb_lock_wait_timeout = 1").await;
    fx.other.begin_transaction().await.unwrap();
    fx.other_ok("UPDATE {t} SET v = v WHERE id = 3").await;
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let e = fx.err("UPDATE {t} SET v = 6 WHERE id = 3").await;
    fx.other.rollback().await.unwrap();
    assert!(e.contains("1205"), "{e}");
    fx.assert_kept("lock wait timeout", &e).await;
    for sql in ["INSERT INTO {t} VALUES (1, 1)", "UPDTE x"] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let e = fx.err(sql).await;
        fx.assert_kept(sql, &e).await;
    }
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let r = fx.run_with("UPDATE {t} SET v = 6 WHERE id = 2 AND SLEEP(5) = 0", true, cancel_after(Duration::from_millis(300))).await;
    assert!(matches!(r, Err(DbError::Cancelled)), "{r:?}");
    fx.assert_kept("cancel", "").await;
    // DDL 은 앞선 변경을 커밋한다: 실패해도 롤백됐다고 하지 않는다
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let e = fx.err("CREATE TABLE {t} (id INT)").await;
    assert!(!e.contains("rolled back"), "{e}");
    assert_eq!(fx.values().await, "5,0,0");
    fx.commit().await.unwrap();
    fx.other_ok("UPDATE {t} SET v = 0").await;
    // 프로시저 안에서 커밋한 뒤 실패: 모두 롤백됐다고 하지 않는다
    fx.other_ok("CREATE PROCEDURE {t}_p() BEGIN UPDATE {t} SET v = 5 WHERE id = 1; COMMIT; SIGNAL SQLSTATE '45000'; END").await;
    fx.ok("UPDATE {t} SET v = 4 WHERE id = 1").await;
    let e = fx.err("CALL {t}_p()").await;
    assert!(!e.contains("all uncommitted changes"), "{e}");
    assert_eq!(fx.values().await, "5,0,0");
    fx.other_ok("DROP PROCEDURE {t}_p").await;
    fx.session.lock().await.rollback().await.unwrap();
    fx.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mssql_deadlock_reports_that_everything_was_rolled_back() {
    let Some(mut fx) = Fixture::live(DatabaseKind::Mssql).await else { return };
    for (apply, typed) in [(false, false), (false, true), (true, false)] {
        let e = fx.deadlock(apply).await;
        assert!(e.contains("1205") || e.contains("deadlock"), "{e}");
        fx.assert_lost(&format!("deadlock apply={apply}"), &e, typed).await;
    }
    fx.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mssql_errors_that_end_the_transaction() {
    let Some(mut fx) = Fixture::live(DatabaseKind::Mssql).await else { return };
    // 연결은 유지되고 배치만 중단되는 오류 (XACT_ABORT 와 무관)
    for sql in ["SELECT CAST('x' AS INT)", "UPDATE {t} SET v = CAST('x' + CAST(id AS VARCHAR(9)) AS INT)"] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let e = fx.err(sql).await;
        fx.assert_lost(sql, &e, false).await;
    }
    // EXEC 는 안에서 커밋했을 수도 있으므로 확인하라고 한다
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let e = fx.err("EXEC('SELECT CAST(''x'' AS INT)')").await;
    assert!(e.contains("Check the data") && !fx.pending().await, "{e}");
    assert!(fx.commit().await.is_err());
    assert_eq!(fx.values().await, "0,0,0");
    // 앞선 변경이 남는 실패
    for sql in ["INSERT INTO {t} VALUES (1, 1)", "SELECT 1 / 0", "SELECT nope FROM {t}", "UPDTE x"] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let e = fx.err(sql).await;
        fx.assert_kept(sql, &e).await;
    }
    fx.ok("SET LOCK_TIMEOUT 200").await;
    fx.other.begin_transaction().await.unwrap();
    fx.other_ok("UPDATE {t} SET v = v WHERE id = 3").await;
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    let e = fx.err("UPDATE {t} SET v = 6 WHERE id = 3").await;
    fx.other.rollback().await.unwrap();
    fx.assert_kept("lock timeout", &e).await;

    fx.ok("SET XACT_ABORT ON").await;
    for (sql, typed) in [("INSERT INTO {t} VALUES (1, 1)", false), ("SELECT 1 / 0", true), ("INSERT INTO {t} VALUES (1, 1); SELECT 1", false)] {
        fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
        let e = fx.err(sql).await;
        fx.assert_lost(&format!("XACT_ABORT {sql}"), &e, typed).await;
    }
    // 앞선 변경이 없거나 이미 커밋됐으면 잃은 것도 없다
    let e = fx.err("INSERT INTO {t} VALUES (1, 1)").await;
    assert!(!e.contains("rolled back"), "{e}");
    assert!(!fx.pending().await);
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1; COMMIT").await;
    let e = fx.err("SELECT 1 / 0").await;
    assert!(!e.contains("rolled back"), "{e}");
    assert_eq!(fx.values().await, "5,0,0");
    fx.other_ok("UPDATE {t} SET v = 0").await;
    // 한 글 안에서 커밋한 뒤 실패: 커밋된 것까지 롤백됐다고 하지 않는다
    fx.ok("UPDATE {t} SET v = 4 WHERE id = 1").await;
    let e = fx.err("UPDATE {t} SET v = 5 WHERE id = 1; COMMIT; SELECT 1 / 0").await;
    assert!(!e.contains("all uncommitted changes"), "{e}");
    assert_eq!(fx.values().await, "5,0,0");
    fx.close().await;
}

/// 직접 쓴 BEGIN TRAN 은 트랜잭션을 겹치게 한다: 커밋은 바깥까지 끝내야 반영된다
#[tokio::test(flavor = "multi_thread")]
async fn mssql_nested_begin_tran_is_really_committed() {
    let Some(mut fx) = Fixture::live(DatabaseKind::Mssql).await else { return };
    fx.ok("BEGIN TRAN").await;
    fx.ok("UPDATE {t} SET v = 5 WHERE id = 1").await;
    fx.commit().await.unwrap();
    assert_eq!(fx.values().await, "5,0,0", "the commit button commits everything");
    // 직접 쓴 COMMIT 은 한 겹만 끝낸다: 남아 있으면 커밋할 것이 있다고 보여 준다
    fx.ok("BEGIN TRAN").await;
    fx.ok("UPDATE {t} SET v = 6 WHERE id = 1").await;
    fx.ok("COMMIT").await;
    let (pending, seen) = (fx.pending().await, fx.values().await);
    assert_eq!(pending, seen != "6,0,0", "pending={pending}, committed values={seen}");
    fx.commit().await.unwrap();
    assert_eq!(fx.values().await, "6,0,0");
    // 세이브포인트
    fx.ok("UPDATE {t} SET v = 7 WHERE id = 1").await;
    fx.ok("SAVE TRAN a").await;
    fx.ok("UPDATE {t} SET v = 9 WHERE id = 1").await;
    fx.ok("ROLLBACK TRAN a").await;
    assert!(fx.pending().await);
    fx.commit().await.unwrap();
    assert_eq!(fx.values().await, "7,0,0");
    fx.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_commit_speed() {
    let mut all = vec![Some(Fixture::sqlite().await), Fixture::live(DatabaseKind::Mysql).await, Fixture::live(DatabaseKind::Mssql).await];
    for fx in all.iter_mut().filter_map(Option::take) {
        for sql in ["UPDATE {t} SET v = v + 1 WHERE id = 1", "SELECT * FROM {t} WHERE id = 1"] {
            let mut times = Vec::new();
            for _ in 0..500 {
                let start = Instant::now();
                fx.ok(sql).await;
                times.push(start.elapsed());
            }
            times.sort();
            eprintln!("{:?} {sql} x500: median {:?}, p90 {:?}", fx.kind, times[250], times[450]);
        }
        fx.commit().await.unwrap();
        fx.close().await;
    }
}
