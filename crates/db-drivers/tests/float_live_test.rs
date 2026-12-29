//! 실수 값 실서버 테스트. 그리드 적용과 같은 SQL 을 만들어 실행하고 다시 읽는다.
//!  - 배정밀도의 양 끝 값(1e300, 1e-300, 가장 큰 값, 가장 작은 비정규 수)이 리터럴과 바인드 양쪽에서 그대로 저장되고 그 값으로 행을 찾는다
//!  - DECIMAL 컬럼은 근삿값이 되지 않는다 (0.1 이 0.10000000000000000555 로 저장되지 않는다)
//!  - 32비트 실수는 저장한 값 그대로 읽힌다 (MySQL 은 텍스트 프로토콜에서 6자리만 보낸다)
//!  - 컬럼 형식을 바꾼 뒤에도 같은 바인드 문장이 새 형식으로 저장한다 (PostgreSQL 은 준비할 때 형식을 정한다)
//!  - Oracle, PostgreSQL 의 NaN 과 무한대는 NULL 이 아니라 글자로 읽힌다
//!
//! 접속 정보는 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql | sqlite, DB_TEST_URL=...   /   ORACLE_TEST_URL=oracle://...  (--features oracle)
//! 실행: cargo test -p db-drivers --test float_live_test -- --nocapture

use db_core::{BoundValue, CellDiff, DataValue, DatabaseKind, DbConnection, RowChangeAction, RowDiff, SqlReverseGenerator};
use db_drivers::DriverFactory;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

async fn exec(conn: &mut Box<dyn DbConnection>, sql: &str) {
    conn.execute_statement(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
}

async fn value(conn: &mut Box<dyn DbConnection>, sql: &str) -> DataValue {
    let r = conn.execute_query(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
    r.rows[0].values[0].clone()
}

/// `UPDATE t SET column = new WHERE key = ...` 을 그리드 적용처럼 트랜잭션에서 실행하고 반영한 행 수를 돌려준다
async fn update(conn: &mut Box<dyn DbConnection>, kind: DatabaseKind, t: &str, key: (&str, DataValue), set: (&str, DataValue), bound: bool) -> u64 {
    let diff = RowDiff {
        table_name: t.into(),
        schema_name: None,
        action: RowChangeAction::Update,
        primary_keys: HashMap::from([(key.0.to_string(), key.1)]),
        changed_cells: vec![CellDiff { column_name: set.0.into(), original_value: DataValue::Null, new_value: set.1 }],
        insert_values: HashMap::new(),
    };
    let (sql, values) = if bound { SqlReverseGenerator::generate_bound(&diff, kind).unwrap() } else { (SqlReverseGenerator::generate_sql(&diff, kind).unwrap(), Vec::new()) };
    let params: Vec<BoundValue> = values.into_iter().enumerate().map(|(i, value)| BoundValue { name: (i + 1).to_string(), value }).collect();
    conn.begin_transaction().await.unwrap();
    let n = conn.execute_statement(&sql, &params, CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
    conn.commit().await.unwrap();
    n
}

async fn run(kind: DatabaseKind, url: &str) {
    use DatabaseKind::*;
    let mut conn = DriverFactory::new().get_driver(kind).unwrap().connect(url).await.unwrap();
    let oracle = kind == Oracle;
    let name = |s: &str| if oracle { s.to_uppercase() } else { s.to_string() };
    let t = name(&format!("orcatest_float_{}", std::process::id()));
    let (id, d, f, n) = (name("id"), name("d"), name("f"), name("n"));
    let (double, single, decimal) = match kind {
        Oracle => ("BINARY_DOUBLE", "BINARY_FLOAT", "NUMBER(38,20)"),
        Mssql => ("FLOAT", "REAL", "DECIMAL(38,20)"),
        Mysql => ("DOUBLE", "FLOAT", "DECIMAL(38,20)"),
        Postgres => ("DOUBLE PRECISION", "REAL", "DECIMAL(38,20)"),
        _ => ("REAL", "REAL", "NUMERIC"),
    };
    let drop = format!("DROP TABLE {t}{}", if oracle { " PURGE" } else { "" });
    exec(&mut conn, &format!("CREATE TABLE {t} (id INT, d {double}, f {single}, n {decimal})")).await;
    exec(&mut conn, &format!("INSERT INTO {t} (id) VALUES (1)")).await;
    let one = || (id.as_str(), DataValue::Int(1));
    let mut failures = Vec::new();

    for bound in [false, true] {
        for v in [1e300, 1e-300, -1.5e-300, f64::MAX, f64::MIN_POSITIVE, 5e-324, 1e65, 1e-31, 0.1, 176745278.47520813] {
            let set = update(&mut conn, kind, &t, one(), (&d, DataValue::Float(v)), bound).await;
            let got = value(&mut conn, &format!("SELECT d FROM {t}")).await;
            let found = update(&mut conn, kind, &t, (&d, DataValue::Float(v)), (&id, DataValue::Int(1)), bound).await;
            // MySQL 은 값이 그대로면 반영 행 수가 0 이다: 찾는지는 조건으로 센다
            let found = if kind == Mysql { value(&mut conn, &format!("SELECT COUNT(*) FROM {t} WHERE d = {v:e}")).await == DataValue::Int(1) } else { found == 1 };
            if set != 1 || got != DataValue::Float(v) || !found {
                failures.push(format!("double {v:e} (bound={bound}): updated {set}, read {got:?}, found {found}"));
            }
        }
        for v in ["0.1", "1.1", "12345.678"] {
            update(&mut conn, kind, &t, one(), (&n, DataValue::Float(v.parse().unwrap())), bound).await;
            if value(&mut conn, &format!("SELECT COUNT(*) FROM {t} WHERE n = {v}")).await != DataValue::Int(1) {
                failures.push(format!("decimal {v} (bound={bound}) is stored as {:?}", value(&mut conn, &format!("SELECT n FROM {t}")).await));
            }
            update(&mut conn, kind, &t, one(), (&n, DataValue::Int(0)), bound).await;
        }
        for v in [1.2345678, 0.1, 1e-40, 16777216.0] {
            update(&mut conn, kind, &t, one(), (&f, DataValue::Float(v)), bound).await;
            let got = value(&mut conn, &format!("SELECT f FROM {t}")).await;
            if got != DataValue::Float(v) {
                failures.push(format!("single {v} (bound={bound}) is read as {got:?}"));
            }
            update(&mut conn, kind, &t, one(), (&f, DataValue::Int(0)), bound).await;
        }
        if matches!(kind, Oracle | Postgres) {
            for v in ["NaN", "Infinity", "-Infinity"] {
                for c in [&d, &f] {
                    let v = DataValue::Text(v.into());
                    update(&mut conn, kind, &t, one(), (c, v.clone()), bound).await;
                    let got = value(&mut conn, &format!("SELECT {c} FROM {t}")).await;
                    let found = update(&mut conn, kind, &t, (c, v.clone()), (&id, DataValue::Int(1)), bound).await;
                    if got != v || found != 1 {
                        failures.push(format!("{v:?} in {c} (bound={bound}): read {got:?}, found {found}"));
                    }
                }
            }
        }
    }

    // 같은 이름의 테이블을 다른 형식으로 다시 만든다: 앞에서 배정밀도로 준비한 문장이 큰 정수를 반올림하면 안 된다
    exec(&mut conn, &drop).await;
    let bigint = if oracle { "NUMBER(19)" } else { "BIGINT" };
    exec(&mut conn, &format!("CREATE TABLE {t} (id INT, d {bigint})")).await;
    exec(&mut conn, &format!("INSERT INTO {t} (id) VALUES (1)")).await;
    let big = DataValue::Int((1 << 53) + 1);
    let set = update(&mut conn, kind, &t, one(), (&d, big.clone()), true).await;
    let got = value(&mut conn, &format!("SELECT d FROM {t}")).await;
    if set != 1 || got != big {
        failures.push(format!("after the table was recreated: updated {set}, read {got:?}"));
    }

    exec(&mut conn, &drop).await;
    assert!(failures.is_empty(), "{kind:?}:\n{}", failures.join("\n"));
    println!("{kind:?}: ok");
}

#[tokio::test]
async fn float_live() {
    let (Some(kind), Some(url)) = (env("DB_TEST_KIND"), env("DB_TEST_URL")) else {
        eprintln!("DB_TEST_KIND / DB_TEST_URL not set: skipped");
        return;
    };
    let kind = match kind.as_str() {
        "postgres" => DatabaseKind::Postgres,
        "mysql" => DatabaseKind::Mysql,
        "mssql" => DatabaseKind::Mssql,
        "sqlite" => DatabaseKind::Sqlite,
        other => panic!("unknown DB kind {other}"),
    };
    run(kind, &url).await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
async fn float_live_oracle() {
    let Some(url) = env("ORACLE_TEST_URL") else {
        eprintln!("ORACLE_TEST_URL not set: skipped");
        return;
    };
    run(DatabaseKind::Oracle, &url).await;
}
