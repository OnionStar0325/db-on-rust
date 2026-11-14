//! DML 의 반영 행 수(affected_rows)가 실행 경로마다 제대로 나오는지 확인한다.
//! 일반 실행(execute_query), 청크 실행(execute_first_chunk_pooled: 풀/새 연결), 수동 커밋 세션(TxSession) 경로.
//!
//! SQLite 는 항상 실행한다. 다른 DB 는 접속 정보를 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql, DB_TEST_URL=...   (비밀번호는 퍼센트 인코딩)
//!   ORACLE_TEST_URL=oracle://user:password@host:1521/SERVICE  (--features oracle)
//! 실행: cargo test -p db-drivers --features oracle --test affected_rows_live_test -- --nocapture --test-threads=1

use db_core::DatabaseKind;
use db_drivers::{execute_first_chunk_pooled, ConnectionPool, DriverFactory, PoolConfig, QueryTarget, TxSessions};
use tokio_util::sync::CancellationToken;

fn tok() -> CancellationToken {
    CancellationToken::new()
}

fn table_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("t_dbtool_aff_{}_{}", nanos % 1_000_000_000, SEQ.fetch_add(1, Ordering::Relaxed))
}

fn target(kind: DatabaseKind, url: &str, sql: &str, pooled: bool) -> QueryTarget {
    QueryTarget {
        id: "t".into(),
        kind,
        connection_url: url.into(),
        sql: sql.into(),
        params: vec![],
        pre: vec![],
        pool: pooled.then(PoolConfig::default),
    }
}

/// 3행짜리 테이블에서 경로마다 UPDATE/DELETE 를 실행해 반영 행 수를 확인한다.
/// MySQL 은 값이 실제로 바뀐 행만 세므로 단계마다 다른 값으로 바꾼다.
async fn check(kind: DatabaseKind, url: &str) {
    let factory = DriverFactory::new();
    let pool = ConnectionPool::new();
    let t = table_name();
    let mut conn = factory.get_driver(kind).unwrap().connect(url).await.expect("connect");
    conn.execute_statement(&format!("CREATE TABLE {t} (id INT PRIMARY KEY, name VARCHAR(30))"), &[], tok())
        .await
        .expect("create table");
    for i in 1..=3 {
        conn.execute_statement(&format!("INSERT INTO {t} (id, name) VALUES ({i}, 'n{i}')"), &[], tok()).await.expect("insert");
    }

    // (단계, 실제 반영 행 수, 기대값). 실패해도 테이블을 지운 뒤 판정한다
    let steps: Result<Vec<(&str, u64, u64)>, String> = async {
        let e = |label: &str| {
            let label = label.to_string();
            move |err: db_core::DbError| format!("{label}: {err}")
        };
        let mut out = Vec::new();

        // 1. 일반 실행
        let r = conn.execute_query(&format!("UPDATE {t} SET name = 'a' WHERE id <= 2"), &[], tok()).await.map_err(e("execute_query"))?;
        out.push(("execute_query UPDATE", r.affected_rows, 2));

        // 2. 청크 실행 (커넥션 풀): 실행 버튼의 기본 경로
        let sql = format!("UPDATE {t} SET name = 'b' WHERE id <= 2");
        let (r, _) = execute_first_chunk_pooled(&factory, Some(&pool), &target(kind, url, &sql, true), 500, tok()).await.map_err(e("chunk pool"))?;
        out.push(("chunk UPDATE (pool)", r.affected_rows, 2));

        // 3. 청크 실행 (새 연결)
        let sql = format!("DELETE FROM {t} WHERE id = 3");
        let (r, _) = execute_first_chunk_pooled(&factory, None, &target(kind, url, &sql, false), 500, tok()).await.map_err(e("chunk fresh"))?;
        out.push(("chunk DELETE (fresh)", r.affected_rows, 1));

        // 4. 조회는 0 (결과 행 수와 섞이지 않는다)
        let sql = format!("SELECT * FROM {t}");
        let (r, _) = execute_first_chunk_pooled(&factory, Some(&pool), &target(kind, url, &sql, true), 500, tok()).await.map_err(e("chunk select"))?;
        out.push(("chunk SELECT rows", r.total_rows as u64, 2));
        out.push(("chunk SELECT affected", r.affected_rows, 0));

        // 5. DDL 은 0 (SQLite changes() 처럼 이전 DML 값이 남지 않는다)
        let sql = format!("CREATE TABLE {t}_x (id INT)");
        let (r, _) = execute_first_chunk_pooled(&factory, Some(&pool), &target(kind, url, &sql, true), 500, tok()).await.map_err(e("chunk ddl"))?;
        out.push(("chunk DDL", r.affected_rows, 0));
        conn.execute_statement(&format!("DROP TABLE {t}_x"), &[], tok()).await.map_err(e("drop x"))?;

        // 6. 수동 커밋 세션 (청크 실행). 확인 후 롤백
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab", kind, url).await.map_err(e("open session"))?;
        let mut g = s.lock().await;
        let sql = format!("UPDATE {t} SET name = 'c' WHERE id <= 2");
        let (r, _) = g.execute_first_chunk(&target(kind, url, &sql, false), 500, tok()).await.map_err(e("session"))?;
        out.push(("session chunk UPDATE", r.affected_rows, 2));
        g.rollback().await.map_err(e("rollback"))?;
        Ok(out)
    }
    .await;

    drop(pool);
    let _ = conn.execute_statement(&format!("DROP TABLE {t}"), &[], tok()).await;
    let steps = steps.unwrap_or_else(|err| panic!("{kind:?} {err}"));
    for (label, got, want) in &steps {
        eprintln!("{kind:?} {label}: {got} (expected {want})");
    }
    for (label, got, want) in steps {
        assert_eq!(got, want, "{kind:?} {label}");
    }
}

#[tokio::test]
async fn sqlite_affected_rows() {
    let p = std::env::temp_dir().join(format!("dbtool-affected-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let url = format!("sqlite://{}", p.to_string_lossy().replace('\\', "/"));
    check(DatabaseKind::Sqlite, &url).await;
    let _ = std::fs::remove_file(&p);
}

#[tokio::test]
async fn env_db_affected_rows() {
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
async fn oracle_affected_rows() {
    let Some(url) = std::env::var("ORACLE_TEST_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("ORACLE_TEST_URL not set; skipping");
        return;
    };
    check(DatabaseKind::Oracle, &url).await;
}
