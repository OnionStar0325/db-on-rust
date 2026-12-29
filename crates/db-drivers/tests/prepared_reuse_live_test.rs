//! 준비된 문장 재사용 실서버 테스트: 같은 바인드 SQL 을 여러 번 실행하면 DB 가 문장을 한 번만 준비(파싱)하는지 본다.
//!  - PostgreSQL: 세션의 pg_prepared_statements 에 그 문장이 하나만 있다 (드라이버의 준비 문장 캐시)
//!  - MySQL: 세션 Com_stmt_prepare 증가가 1 (mysql_async 연결의 문장 캐시)
//!  - SQL Server: 그 문장의 캐시된 계획(Prepared)이 하나이고 사용 횟수가 실행 횟수만큼 (sp_executesql 계획 재사용)
//!  - Oracle: 세션 'parse count (hard)' 증가가 1 이하 (문장 캐시). v$ 조회 권한이 없으면 건너뛴다
//!
//! 접속 정보는 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql, DB_TEST_URL=...   /   ORACLE_TEST_URL=oracle://...  (--features oracle)
//! 실행: cargo test -p db-drivers --test prepared_reuse_live_test -- --nocapture --test-threads=1

use db_core::{BoundValue, DataValue, DatabaseKind, DbConnection};
use db_drivers::DriverFactory;
use tokio_util::sync::CancellationToken;

const RUNS: i64 = 5;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

async fn exec(conn: &mut Box<dyn DbConnection>, sql: &str) {
    conn.execute_statement(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
}

async fn int(conn: &mut Box<dyn DbConnection>, sql: &str) -> Option<i64> {
    let r = conn.execute_query(sql, &[], CancellationToken::new()).await.ok()?;
    match r.rows.first()?.values.first()? {
        DataValue::Int(n) => Some(*n),
        DataValue::Float(f) => Some(*f as i64),
        DataValue::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// MySQL 세션의 Com_stmt_prepare (SHOW SESSION STATUS 의 두 번째 컬럼)
async fn mysql_prepares(conn: &mut Box<dyn DbConnection>) -> Option<i64> {
    let r = conn.execute_query("SHOW SESSION STATUS LIKE 'Com_stmt_prepare'", &[], CancellationToken::new()).await.ok()?;
    match r.rows.first()?.values.get(1)? {
        DataValue::Text(s) => s.trim().parse().ok(),
        DataValue::Int(n) => Some(*n),
        _ => None,
    }
}

async fn run(kind: DatabaseKind, url: &str) {
    let factory = DriverFactory::new();
    let mut conn = factory.get_driver(kind).unwrap().connect(url).await.unwrap();
    let t = format!("orcatest_prep_{}", std::process::id());
    let ph = |n: usize| db_core::SqlReverseGenerator::placeholder(kind, n);
    exec(&mut conn, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, name VARCHAR(40))")).await;
    for i in 1..=RUNS {
        exec(&mut conn, &format!("INSERT INTO {t} (id, name) VALUES ({i}, 'r')")).await;
    }
    let sql = format!("UPDATE {t} SET name = {} WHERE id = {}", ph(1), ph(2));

    // 실행 전 지표
    let mysql_before = if kind == DatabaseKind::Mysql { mysql_prepares(&mut conn).await } else { None };
    let ora_q = "SELECT m.value FROM v$mystat m JOIN v$statname n ON n.statistic# = m.statistic# WHERE n.name = 'parse count (hard)'";
    let ora_before = if kind == DatabaseKind::Oracle { int(&mut conn, ora_q).await } else { None };

    // 그리드 적용처럼 한 트랜잭션에서 실행한다 (PostgreSQL 은 트랜잭션 안에서만 준비한 문장을 재사용한다)
    conn.begin_transaction().await.unwrap();
    let mut failure = None;
    for i in 1..=RUNS {
        let params = vec![
            BoundValue { name: "1".into(), value: DataValue::Text(format!("v{i}")) },
            BoundValue { name: "2".into(), value: DataValue::Int(i) },
        ];
        match conn.execute_statement(&sql, &params, CancellationToken::new()).await {
            Ok(1) => {}
            other => {
                failure = Some(format!("{other:?}"));
                break;
            }
        }
    }

    let report = match kind {
        DatabaseKind::Postgres => {
            // 바꾸는 문장으로 보이는 SQL 은 준비한 문장을 비우므로 UPDATE 라는 단어를 그대로 쓰지 않는다
            let n = int(&mut conn, &format!("SELECT count(*) FROM pg_prepared_statements WHERE statement LIKE 'UPDAT_ {t} %'")).await;
            assert_eq!(n, Some(1), "postgres: one prepared statement for {RUNS} runs");
            format!("pg_prepared_statements = {n:?}")
        }
        DatabaseKind::Mysql => {
            let after = mysql_prepares(&mut conn).await;
            let delta = after.zip(mysql_before).map(|(a, b)| a - b);
            assert_eq!(delta, Some(1), "mysql: prepared once for {RUNS} runs");
            format!("Com_stmt_prepare +{delta:?}")
        }
        DatabaseKind::Mssql => {
            let q = format!(
                "SELECT COUNT(*) FROM sys.dm_exec_cached_plans cp CROSS APPLY sys.dm_exec_sql_text(cp.plan_handle) st \
                  WHERE cp.objtype = 'Prepared' AND st.text LIKE '%UPDATE {t} SET%' AND st.text NOT LIKE '%dm_exec%'"
            );
            let plans = int(&mut conn, &q).await;
            let uses = int(&mut conn, &q.replace("COUNT(*)", "SUM(cp.usecounts)")).await;
            assert_eq!(plans, Some(1), "mssql: one cached plan");
            assert!(uses.unwrap_or(0) >= RUNS, "mssql: plan used {uses:?} times");
            format!("cached plans = {plans:?}, usecounts = {uses:?}")
        }
        DatabaseKind::Oracle => match (ora_before, int(&mut conn, ora_q).await) {
            (Some(b), Some(a)) => {
                assert!(a - b <= 2, "oracle: hard parses {}", a - b);
                format!("parse count (hard) +{}", a - b)
            }
            _ => "v$mystat not readable: skipped".into(),
        },
        _ => String::new(),
    };
    conn.commit().await.unwrap();
    exec(&mut conn, &format!("DROP TABLE {t}")).await;
    if let Some(f) = failure {
        panic!("{kind:?}: {f}");
    }
    println!("{kind:?}: {RUNS} runs of `{sql}` -> {report}");
}

#[tokio::test]
async fn prepared_reuse_live() {
    let (Some(kind), Some(url)) = (env("DB_TEST_KIND"), env("DB_TEST_URL")) else {
        eprintln!("DB_TEST_KIND / DB_TEST_URL not set: skipped");
        return;
    };
    let kind = match kind.as_str() {
        "postgres" => DatabaseKind::Postgres,
        "mysql" => DatabaseKind::Mysql,
        "mssql" => DatabaseKind::Mssql,
        other => panic!("unknown DB kind {other}"),
    };
    run(kind, &url).await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
async fn prepared_reuse_oracle() {
    let Some(url) = env("ORACLE_TEST_URL") else {
        eprintln!("ORACLE_TEST_URL not set: skipped");
        return;
    };
    run(DatabaseKind::Oracle, &url).await;
}
