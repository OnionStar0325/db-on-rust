//! 접속 유지(keepalive) 실서버 통합 테스트: 유휴 시간이 지나도 접속을 끊기 전까지 연결이 남고,
//! 서버 쪽에서 끊긴 연결은 keepalive 가 버린 뒤 다음 실행이 다시 연결하는지 확인한다.
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql, DB_TEST_URL=...   (live_db_test 와 같음)
//!   ORACLE_TEST_URL=oracle://...  (--features oracle)
//! 실행: cargo test -p db-drivers --test keepalive_live_test -- --nocapture --test-threads=1

use db_core::{DataValue, DatabaseKind};
use db_drivers::{ConnectionPool, DriverFactory, PoolConfig, PooledConnection, TxSessions};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

fn kind_of(name: &str) -> DatabaseKind {
    match name {
        "postgres" => DatabaseKind::Postgres,
        "mysql" => DatabaseKind::Mysql,
        "mssql" => DatabaseKind::Mssql,
        "oracle" => DatabaseKind::Oracle,
        other => panic!("unknown DB kind {other}"),
    }
}

fn select_one(kind: DatabaseKind) -> &'static str {
    if kind == DatabaseKind::Oracle {
        "SELECT 1 FROM DUAL"
    } else {
        "SELECT 1"
    }
}

/// 서버 세션 ID 를 읽는 SQL 과, 다른 연결에서 그 세션을 끊는 SQL (Oracle 은 권한이 필요해 하지 않음)
fn session_sql(kind: DatabaseKind) -> Option<(&'static str, fn(i64) -> String)> {
    match kind {
        DatabaseKind::Postgres => Some(("SELECT pg_backend_pid()", |id| format!("SELECT pg_terminate_backend({id})"))),
        DatabaseKind::Mysql => Some(("SELECT CONNECTION_ID()", |id| format!("KILL {id}"))),
        DatabaseKind::Mssql => Some(("SELECT @@SPID", |id| format!("KILL {id}"))),
        _ => None,
    }
}

fn int(v: &DataValue) -> i64 {
    match v {
        DataValue::Int(n) => *n,
        DataValue::Float(f) => *f as i64,
        DataValue::Text(s) => s.trim().parse().unwrap(),
        other => panic!("not an integer: {other:?}"),
    }
}

async fn query_int(c: &mut PooledConnection, sql: &str) -> i64 {
    let r = c.conn().execute_query(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
    int(&r.rows[0].values[0])
}

async fn run(kind: DatabaseKind, url: &str) {
    let factory = DriverFactory::new();
    let pool = ConnectionPool::new();
    // 유휴 시간을 아주 짧게: 지나도 연결 하나는 남아야 한다
    let cfg = PoolConfig { idle_timeout: Duration::from_millis(50), validate_after: Duration::from_millis(0), ..Default::default() };

    let (a, b) = (pool.acquire(&factory, kind, url, &cfg).await.unwrap(), pool.acquire(&factory, kind, url, &cfg).await.unwrap());
    drop(a);
    drop(b);
    assert_eq!(pool.stats(url).unwrap().idle, 2);
    tokio::time::sleep(Duration::from_millis(100)).await;
    pool.prune_idle();
    assert_eq!(pool.stats(url).unwrap().idle, 1, "{kind:?}: one connection stays after the idle timeout");

    // keepalive 가 남은 연결을 ping 해서 살려 둔다
    assert_eq!(pool.keepalive(Duration::ZERO, Duration::from_secs(10)).await, 0, "{kind:?}: keepalive ping");
    assert_eq!(pool.stats(url).unwrap().idle, 1);
    let mut c = pool.acquire(&factory, kind, url, &cfg).await.unwrap();
    assert!(c.reused, "{kind:?}: the kept connection is reused");
    assert_eq!(query_int(&mut c, select_one(kind)).await, 1);

    // 서버 쪽에서 세션을 끊으면: keepalive 가 버리고, 접속(풀)은 남으며, 다음 실행은 새로 연결한다
    if let Some((id_sql, kill)) = session_sql(kind) {
        let id = query_int(&mut c, id_sql).await;
        drop(c);
        let mut admin = factory.get_driver(kind).unwrap().connect(url).await.unwrap();
        admin.execute_query(&kill(id), &[], CancellationToken::new()).await.ok();
        drop(admin);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(pool.keepalive(Duration::ZERO, Duration::from_secs(10)).await, 1, "{kind:?}: killed session is dropped");
        let s = pool.stats(url).expect("pool (connected state) stays");
        assert_eq!(s.idle, 0);
        let mut c = pool.acquire(&factory, kind, url, &cfg).await.unwrap();
        assert!(!c.reused, "{kind:?}: a fresh connection is opened");
        assert_ne!(query_int(&mut c, id_sql).await, id);
    } else {
        drop(c);
    }

    // 수동 커밋 세션도 keepalive 로 살려 두고, 세션은 그대로 쓸 수 있다
    let sessions = TxSessions::new();
    let s = sessions.open(&factory, "keepalive-tab", kind, url).await.unwrap();
    assert_eq!(sessions.keepalive(Duration::from_secs(10)).await, 1, "{kind:?}: session keepalive");
    assert!(!s.lock().await.is_unusable());
    sessions.close_where(|_| true);
    pool.close(url);
    println!("{kind:?}: keepalive OK");
}

#[tokio::test]
async fn keepalive_live() {
    let (Some(kind), Some(url)) = (env("DB_TEST_KIND"), env("DB_TEST_URL")) else {
        eprintln!("DB_TEST_KIND / DB_TEST_URL not set: skipped");
        return;
    };
    run(kind_of(&kind), &url).await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
async fn keepalive_live_oracle() {
    let Some(url) = env("ORACLE_TEST_URL") else {
        eprintln!("ORACLE_TEST_URL not set: skipped");
        return;
    };
    run(DatabaseKind::Oracle, &url).await;
}
