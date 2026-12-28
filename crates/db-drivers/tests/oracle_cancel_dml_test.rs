//! Oracle 실서버: 취소한 DML 이 나중에라도 반영되지 않는지 확인한다.
//!
//! 서버는 다른 세션의 잠금을 기다리는 동안 취소(break)를 알아차리지 못하고, 잠금이 풀리면 문장을 끝까지 실행한다.
//! 접속 정보는 환경변수로만 받는다 (oracle_tx_test 와 같음). 장면마다 테이블이 달라 동시에 돌려도 된다.
//! 실행: cargo test -p db-drivers --features oracle --test oracle_cancel_dml_test -- --nocapture
#![cfg(feature = "oracle")]

use db_core::{DataValue, DatabaseKind, DbConnection, DbDriver, DbError};
use db_drivers::{execute_first_chunk_pooled, ConnectionPool, DriverFactory, OracleDriver, ParallelQueryExecutor, PoolConfig, QueryTarget, TxSessions};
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

/// 행 3개(id 1~3, v = 0)가 있는 테이블과, 상태를 보는 연결
struct Table {
    url: String,
    name: String,
    eye: Box<dyn DbConnection>,
}

impl Table {
    async fn new(label: &str) -> Option<Self> {
        let Some(url) = std::env::var("ORACLE_TEST_URL").ok().filter(|s| !s.is_empty()) else {
            eprintln!("ORACLE_TEST_URL not set; skipping");
            return None;
        };
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let name = format!("ORCATEST_CD_{label}_{}", nanos % 1_000_000_000);
        let mut eye = OracleDriver.connect(&url).await.expect("connect");
        eye.execute_statement(&format!("CREATE TABLE {name} (id NUMBER PRIMARY KEY, v NUMBER)"), &[], tok()).await.expect("create");
        eye.execute_statement(&format!("INSERT INTO {name} SELECT LEVEL, 0 FROM dual CONNECT BY LEVEL <= 3"), &[], tok()).await.unwrap();
        Some(Self { url, name, eye })
    }

    fn target(&self, sql: &str) -> QueryTarget {
        QueryTarget {
            id: "t".into(),
            kind: DatabaseKind::Oracle,
            connection_url: self.url.clone(),
            sql: sql.replace("{t}", &self.name),
            params: vec![],
            pre: vec![],
            pool: Some(PoolConfig::default()),
        }
    }

    /// 커밋된 내용: `1=0 2=0 3=0`
    async fn state(&mut self) -> String {
        let r = self.eye.execute_query(&format!("SELECT id, v FROM {} ORDER BY id", self.name), &[], tok()).await.unwrap();
        let int = |v: &DataValue| if let DataValue::Int(n) = v { n.to_string() } else { format!("{v:?}") };
        r.rows.iter().map(|r| format!("{}={}", int(&r.values[0]), int(&r.values[1]))).collect::<Vec<_>>().join(" ")
    }

    /// `sql` 을 실행해 잠금을 쥐고, `ms` 뒤에 롤백해 푼다
    async fn hold(&self, sql: &str, ms: u64) -> tokio::task::JoinHandle<()> {
        let mut holder = OracleDriver.connect(&self.url).await.unwrap();
        holder.begin_transaction().await.unwrap();
        holder.execute_statement(&sql.replace("{t}", &self.name), &[], tok()).await.unwrap();
        tokio::spawn(async move {
            sleep_ms(ms).await;
            holder.rollback().await.unwrap();
        })
    }

    /// 잠금을 쥔 세션이 없어야 지워진다 (DDL 은 기다리지 않는다)
    async fn drop_table(mut self) {
        self.eye.execute_statement(&format!("DROP TABLE {} PURGE", self.name), &[], tok()).await.expect("no session holds a lock on the table");
    }
}

const HOLD_3: &str = "UPDATE {t} SET v = 100 WHERE id = 3";

/// 자동 커밋: 1초 뒤 취소하고, `release` 뒤에 잠금을 푼다
async fn auto_commit(label: &str, hold: &str, sql: &str, release: u64, multi: bool) {
    let Some(mut t) = Table::new(label).await else { return };
    let (factory, pool) = (DriverFactory::new(), ConnectionPool::new());
    let holder = t.hold(hold, release).await;
    let token = cancel_after(1000);
    let error = if multi {
        ParallelQueryExecutor::execute_parallel_pooled(&factory, Some(&pool), vec![t.target(sql)], token).await.remove(0).result.err()
    } else {
        execute_first_chunk_pooled(&factory, Some(&pool), &t.target(sql), 100, token).await.err()
    };
    assert!(matches!(error, Some(DbError::Cancelled)), "{label}: {error:?}");
    holder.await.unwrap();
    sleep_ms(2500).await;
    assert_eq!(t.state().await, "1=0 2=0 3=0", "{label}: a cancelled statement must not be committed");
    let stats = pool.stats(&t.url).unwrap();
    assert_eq!((stats.idle, stats.in_use), (0, 0), "{label}: the connection must not return to the pool");
    t.drop_table().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_dml_is_never_committed_in_auto_commit() {
    tokio::join!(
        auto_commit("UPD", HOLD_3, "UPDATE {t} SET v = v + 1", 3000, false),
        auto_commit("UPD_LATE", HOLD_3, "UPDATE {t} SET v = v + 1", 13000, false),
        auto_commit("DEL", HOLD_3, "DELETE FROM {t}", 13000, true),
        auto_commit("INS", "INSERT INTO {t} VALUES (4, 0)", "INSERT INTO {t} SELECT id + 3, 7 FROM {t}", 13000, false),
        auto_commit("MRG", HOLD_3, "MERGE INTO {t} a USING (SELECT 3 id FROM dual) b ON (a.id = b.id) WHEN MATCHED THEN UPDATE SET a.v = 9", 3000, true),
    );
}

/// 수동 커밋: 먼저 한 변경(id 1)은 남고, 취소한 문장(id 2, 3)은 다음 커밋에 섞이지 않는다
async fn manual(label: &str, sql: &str, release: u64) {
    let Some(mut t) = Table::new(label).await else { return };
    let sessions = TxSessions::new();
    let s = sessions.open(&DriverFactory::new(), "tab", DatabaseKind::Oracle, &t.url).await.unwrap();
    let mut g = s.lock().await;
    g.execute_first_chunk(&t.target("UPDATE {t} SET v = 5 WHERE id = 1"), 100, tok()).await.unwrap();
    let holder = t.hold(HOLD_3, release).await;
    let error = g.execute_first_chunk(&t.target(sql), 100, cancel_after(1000)).await.map(|_| ()).unwrap_err();
    eprintln!("{label}: {error}");
    assert!(!g.is_unusable() && g.pending, "{label}: earlier changes are kept");
    if release > 11000 {
        // 서버가 아직 잠금을 기다린다: 세션은 남기고, 기다리지 않고 알린다
        let start = std::time::Instant::now();
        assert!(g.commit().await.is_err() && start.elapsed() < Duration::from_secs(1), "{label}: still running");
        assert!(!g.keepalive_ping(Duration::from_millis(300)).await && !g.is_unusable(), "{label}: a ping must not break the session");
    }
    holder.await.unwrap();
    sleep_ms(2500).await;
    // 취소한 문장이 잡았던 잠금은 풀려 있다
    t.eye.execute_query(&format!("SELECT id FROM {} WHERE id > 1 FOR UPDATE NOWAIT", t.name), &[], tok()).await.expect(label);
    g.commit().await.unwrap();
    assert_eq!(t.state().await, "1=5 2=0 3=0", "{label}");
    // 세션은 계속 수동 커밋이다
    g.execute_first_chunk(&t.target("UPDATE {t} SET v = 6"), 100, tok()).await.unwrap();
    assert_eq!(t.state().await, "1=5 2=0 3=0", "{label}");
    g.rollback().await.unwrap();
    drop(g);
    t.drop_table().await;
}

/// 수동 커밋 세션의 그리드 적용을 취소: 이번 적용만 되돌린다
async fn manual_apply(label: &str, release: u64) {
    let Some(mut t) = Table::new(label).await else { return };
    let sessions = TxSessions::new();
    let s = sessions.open(&DriverFactory::new(), "tab", DatabaseKind::Oracle, &t.url).await.unwrap();
    let mut g = s.lock().await;
    g.execute_first_chunk(&t.target("UPDATE {t} SET v = 5 WHERE id = 1"), 100, tok()).await.unwrap();
    let holder = t.hold(HOLD_3, release).await;
    let sqls = [2, 3].map(|id| format!("UPDATE {} SET v = 8 WHERE id = {id}", t.name)).to_vec();
    let out = g.apply_cancellable(sqls, &cancel_after(1000)).await;
    eprintln!("{label}: {:?}", out.error);
    assert!(out.error.is_some() && !g.is_unusable() && g.pending, "{label}");
    holder.await.unwrap();
    sleep_ms(2500).await;
    g.commit().await.unwrap();
    assert_eq!(t.state().await, "1=5 2=0 3=0", "{label}");
    drop(g);
    t.drop_table().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_statements_do_not_reach_the_next_manual_commit() {
    tokio::join!(
        manual("M_UPD", "UPDATE {t} SET v = 7 WHERE id > 1", 3000),
        manual("M_UPD_LATE", "UPDATE {t} SET v = 7 WHERE id > 1", 13000),
        manual("M_PLSQL", "BEGIN UPDATE {t} SET v = 7 WHERE id > 1; END;", 13000),
        manual("M_LOCK", "SELECT * FROM {t} WHERE id > 1 FOR UPDATE", 13000),
        manual_apply("M_APPLY", 3000),
        manual_apply("M_APPLY_LATE", 13000),
    );
}

/// 취소가 언제 닿아도 알린 결과와 데이터가 같다: 성공이면 반영, 취소면 반영되지 않음
#[tokio::test(flavor = "multi_thread")]
async fn the_reported_outcome_matches_the_data_when_cancel_races_the_commit() {
    let Some(mut t) = Table::new("RACE").await else { return };
    let (mut done, mut cancelled) = (0, 0);
    let mut conn = OracleDriver.connect(&t.url).await.unwrap();
    for i in 0..40u64 {
        let token = tok();
        let stop = token.clone();
        let sql = format!("UPDATE {} SET v = v + 1 WHERE id = 1", t.name);
        let handle = conn.cancel_handle();
        let (run, _) = tokio::join!(db_drivers::cancel::run_cancellable(handle, &token, conn.execute_query(&sql, &[], token.clone())), async {
            tokio::time::sleep(Duration::from_millis(i * 15)).await;
            stop.cancel();
        });
        match run.result {
            Ok(_) => done += 1,
            Err(DbError::Cancelled) => cancelled += 1,
            Err(e) => panic!("{e}"),
        }
        assert_eq!(t.state().await, format!("1={done} 2=0 3=0"), "run {i}");
    }
    eprintln!("race: {done} finished, {cancelled} cancelled");
    drop(conn);
    t.drop_table().await;
}

/// 자동 커밋의 다른 동작은 그대로: 바로 커밋하고, 실패한 문장 뒤에도 잠금이 없고, 반영 행 수가 같다
#[tokio::test(flavor = "multi_thread")]
async fn auto_commit_statements_still_commit_at_once() {
    let Some(mut t) = Table::new("KEEP").await else { return };
    let (factory, pool) = (DriverFactory::new(), ConnectionPool::new());
    let steps = [
        ("UPDATE {t} SET v = 1 WHERE id < 3", 2, "1=1 2=1 3=0"),
        ("DELETE FROM {t} WHERE id = 3", 1, "1=1 2=1"),
        ("BEGIN INSERT INTO {t} VALUES (3, 3); END;", 1, "1=1 2=1 3=3"),
        ("ALTER TABLE {t} ADD (w NUMBER)", 0, "1=1 2=1 3=3"),
        ("MERGE INTO {t} a USING (SELECT 1 id FROM dual) b ON (a.id = b.id) WHEN MATCHED THEN UPDATE SET a.v = 9", 1, "1=9 2=1 3=3"),
    ];
    for (sql, affected, state) in steps {
        let (r, cursor) = execute_first_chunk_pooled(&factory, Some(&pool), &t.target(sql), 100, tok()).await.expect(sql);
        assert!(cursor.is_none() && r.columns.is_empty(), "{sql}");
        if !sql.starts_with("BEGIN") {
            assert_eq!(r.affected_rows, affected, "{sql}");
        }
        assert_eq!(t.state().await, state, "{sql}");
    }
    let bad = "UPDATE {t} SET v = 1 / (id - 2)";
    assert!(execute_first_chunk_pooled(&factory, Some(&pool), &t.target(bad), 100, tok()).await.is_err());
    assert_eq!(pool.stats(&t.url).unwrap().opened, 1, "the connection is reused");
    // 단순 UPDATE 의 걸린 시간 (전후 비교용)
    let target = t.target("UPDATE {t} SET v = 9 WHERE id = 1");
    let mut times = Vec::new();
    for _ in 0..100 {
        let start = std::time::Instant::now();
        execute_first_chunk_pooled(&factory, Some(&pool), &target, 100, tok()).await.unwrap();
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    eprintln!("UPDATE x100: median {:.1} ms, p90 {:.1} ms", times[50], times[90]);
    t.drop_table().await;
}
