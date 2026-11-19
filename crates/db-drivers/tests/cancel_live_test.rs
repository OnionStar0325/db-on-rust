//! 실행 취소가 DB 쪽에서 문장을 멈추는지, 취소 뒤 연결/세션을 어떻게 다루는지 확인한다 (cancel.rs).
//!
//! - 직접 연결: 오래 걸리는 문장을 1초 뒤 취소 → 몇 초 안에 Cancelled 로 끝나고, 취소 수단이 있는 드라이버는 연결을 계속 쓸 수 있다.
//!   SQL Server(tiberius)는 취소 수단이 없어 실행을 버린다(clean = false).
//! - 풀 경로(execute_first_chunk_pooled): 취소된 실행의 연결은 풀에 돌아가지 않는다.
//! - 수동 커밋 세션: 취소 수단이 있으면 세션을 계속 쓰고, 없으면 세션을 못 쓰게 표시한다(서버가 닫음).
//!
//! SQLite 는 항상 실행한다. 다른 DB 는 환경변수로만 받는다 (affected_rows_live_test 와 같음).
//! 실행: cargo test -p db-drivers --features oracle --test cancel_live_test -- --nocapture --test-threads=1

use db_core::{DatabaseKind, DbError};
use db_drivers::cancel::run_cancellable;
use db_drivers::{execute_first_chunk_pooled, ConnectionPool, DriverFactory, PoolConfig, QueryTarget, TxSessions};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// 취소하지 않으면 30초 넘게 걸리는 조회 (취소되면 오류로 끝나는 것)
fn long_query(kind: DatabaseKind) -> &'static str {
    match kind {
        DatabaseKind::Postgres => "SELECT pg_sleep(30)",
        // SLEEP/BENCHMARK 는 KILL QUERY 로 멈추면 오류 없이 값을 돌려주므로 실제로 오래 걸리는 조회를 쓴다
        DatabaseKind::Mysql => "SELECT COUNT(*) FROM information_schema.columns a, information_schema.columns b, information_schema.columns c",
        DatabaseKind::Mssql => "WAITFOR DELAY '00:00:30'; SELECT 1",
        DatabaseKind::Oracle => "SELECT COUNT(*) FROM all_objects a, all_objects b, all_objects c",
        _ => "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT COUNT(*) FROM (SELECT x FROM c LIMIT 3000000000)",
    }
}

fn one(kind: DatabaseKind) -> &'static str {
    if kind == DatabaseKind::Oracle { "SELECT 1 FROM DUAL" } else { "SELECT 1" }
}

fn cancel_after(token: &CancellationToken, ms: u64) {
    let t = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        t.cancel();
    });
}

fn target(kind: DatabaseKind, url: &str, sql: &str) -> QueryTarget {
    QueryTarget { id: "t".into(), kind, connection_url: url.into(), sql: sql.into(), params: vec![], pre: vec![], pool: Some(PoolConfig::default()) }
}

async fn check(kind: DatabaseKind, url: &str) {
    let factory = DriverFactory::new();
    let can_cancel = kind != DatabaseKind::Mssql;

    // 1. 직접 연결
    let mut conn = factory.get_driver(kind).unwrap().connect(url).await.expect("connect");
    assert_eq!(conn.cancel_handle().is_some(), can_cancel, "{kind:?} cancel handle");
    let token = CancellationToken::new();
    cancel_after(&token, 1000);
    let start = Instant::now();
    let handle = conn.cancel_handle();
    let run = run_cancellable(handle, &token, conn.execute_query(long_query(kind), &[], token.clone())).await;
    let took = start.elapsed();
    eprintln!("{kind:?} direct: {:?} clean={} in {:?}", run.result.as_ref().err(), run.clean, took);
    assert!(matches!(run.result, Err(DbError::Cancelled)), "{kind:?}: expected Cancelled, got {:?}", run.result.as_ref().map(|_| ()));
    assert!(took < Duration::from_secs(12), "{kind:?}: cancel took {took:?}");
    assert_eq!(run.clean, can_cancel, "{kind:?}: clean");
    if can_cancel {
        // DB 쪽에서 멈췄으므로 같은 연결을 계속 쓸 수 있다
        let r = conn.execute_query(one(kind), &[], CancellationToken::new()).await.expect("connection usable after cancel");
        assert_eq!(r.rows.len(), 1);
    }
    drop(conn);

    // 2. 풀 경로: 취소된 실행의 연결은 풀에 돌아가지 않는다
    let pool = ConnectionPool::new();
    let token = CancellationToken::new();
    cancel_after(&token, 1000);
    let start = Instant::now();
    let r = execute_first_chunk_pooled(&factory, Some(&pool), &target(kind, url, long_query(kind)), 100, token).await;
    assert!(matches!(r, Err(DbError::Cancelled)), "{kind:?} pooled: {:?}", r.as_ref().map(|_| ()));
    assert!(start.elapsed() < Duration::from_secs(12));
    let stats = pool.stats(url);
    eprintln!("{kind:?} pool after cancel: {stats:?}");
    assert_eq!(stats.as_ref().map_or(0, |s| s.idle), 0, "{kind:?}: cancelled connection must not return to the pool");
    // 다음 실행은 새 연결로 정상 동작한다
    let ok = execute_first_chunk_pooled(&factory, Some(&pool), &target(kind, url, one(kind)), 100, CancellationToken::new()).await;
    assert!(ok.is_ok(), "{kind:?}: next pooled run: {:?}", ok.err());

    // 3. 수동 커밋 세션
    let sessions = TxSessions::new();
    let s = sessions.open(&factory, "tab-cancel", kind, url).await.expect("open session");
    let mut g = s.lock().await;
    let token = CancellationToken::new();
    cancel_after(&token, 1000);
    let r = g.execute(&target(kind, url, long_query(kind)), token).await;
    assert!(matches!(r, Err(DbError::Cancelled)), "{kind:?} session: {:?}", r.as_ref().map(|_| ()));
    assert_eq!(g.is_unusable(), !can_cancel, "{kind:?}: session usable after cancel");
    if can_cancel {
        // PostgreSQL 은 취소된 문장 때문에 트랜잭션이 오류 상태일 수 있다: 롤백하면 다시 쓸 수 있다
        g.rollback().await.expect("rollback after cancel");
        let r = g.execute(&target(kind, url, one(kind)), CancellationToken::new()).await.expect("session usable after cancel");
        assert_eq!(r.rows.len(), 1);
    }
    drop(g);
    if !can_cancel {
        // 서버처럼: 못 쓰게 된 세션을 열면 닫고 새로 연다 (재설정 알림 한 번)
        let s2 = sessions.open(&factory, "tab-cancel", kind, url).await.expect("reopen");
        let mut g2 = s2.lock().await;
        assert!(g2.take_reset_notice(), "{kind:?}: reset notice");
        assert!(!g2.is_unusable());
        g2.execute(&target(kind, url, one(kind)), CancellationToken::new()).await.expect("new session works");
    }
    sessions.remove("tab-cancel");
}

#[tokio::test]
async fn sqlite_cancel() {
    let p = std::env::temp_dir().join(format!("dbtool-cancel-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let url = format!("sqlite://{}", p.to_string_lossy().replace('\\', "/"));
    check(DatabaseKind::Sqlite, &url).await;
    let _ = std::fs::remove_file(&p);
}

#[tokio::test]
async fn env_db_cancel() {
    let kind = match std::env::var("DB_TEST_KIND").ok().as_deref() {
        Some("postgres") => DatabaseKind::Postgres,
        Some("mysql") => DatabaseKind::Mysql,
        Some("mssql") => DatabaseKind::Mssql,
        _ => {
            eprintln!("DB_TEST_KIND/DB_TEST_URL not set; skipping");
            return;
        }
    };
    let Some(url) = std::env::var("DB_TEST_URL").ok().filter(|s| !s.is_empty()) else { return };
    check(kind, &url).await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
async fn oracle_cancel() {
    let Some(url) = std::env::var("ORACLE_TEST_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("ORACLE_TEST_URL not set; skipping");
        return;
    };
    check(DatabaseKind::Oracle, &url).await;
}
