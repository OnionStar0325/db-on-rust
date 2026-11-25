//! 문장 재사용(바인드 변수) UPDATE 실서버 통합 테스트: 그리드 Apply 가 만드는 `SET 컬럼 = 자리표시자 ... WHERE PK = 자리표시자`
//! 문장을 드라이버가 바인드 값과 함께 실행하고, 값(문자열·숫자·날짜·NULL)이 제대로 들어가는지 확인한다.
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql, DB_TEST_URL=...   (live_db_test 와 같음)
//!   ORACLE_TEST_URL=oracle://...  (--features oracle)
//! 실행: cargo test -p db-drivers --test bind_params_live_test -- --nocapture --test-threads=1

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

fn create_sql(kind: DatabaseKind, t: &str) -> String {
    match kind {
        DatabaseKind::Postgres => format!("CREATE TABLE {t} (id INTEGER PRIMARY KEY, name VARCHAR(50), amt NUMERIC(10,2), dt TIMESTAMP, note VARCHAR(50))"),
        DatabaseKind::Mysql => format!("CREATE TABLE {t} (id INT PRIMARY KEY, name VARCHAR(50), amt DECIMAL(10,2), dt DATETIME, note VARCHAR(50))"),
        DatabaseKind::Mssql => format!("CREATE TABLE {t} (id INT PRIMARY KEY, name NVARCHAR(50), amt DECIMAL(10,2), dt DATETIME2, note NVARCHAR(50))"),
        DatabaseKind::Oracle => format!("CREATE TABLE {t} (id NUMBER PRIMARY KEY, name VARCHAR2(50), amt NUMBER(10,2), dt TIMESTAMP, note VARCHAR2(50))"),
        _ => format!("CREATE TABLE {t} (id INTEGER PRIMARY KEY, name TEXT, amt REAL, dt TEXT, note TEXT)"),
    }
}

fn cell(col: &str, v: DataValue) -> CellDiff {
    CellDiff { column_name: col.into(), original_value: DataValue::Null, new_value: v }
}

async fn run(kind: DatabaseKind, url: &str) {
    let factory = DriverFactory::new();
    let mut conn = factory.get_driver(kind).unwrap().connect(url).await.unwrap();
    let t = format!("bind_live_{}", std::process::id());
    let table = if kind == DatabaseKind::Oracle { t.to_uppercase() } else { t.clone() };
    exec(&mut conn, &create_sql(kind, &t)).await;
    exec(&mut conn, &format!("INSERT INTO {t} (id, name, note) VALUES (1, 'a', 'keep')")).await;
    exec(&mut conn, &format!("INSERT INTO {t} (id, name, note) VALUES (2, 'b', 'keep')")).await;

    let col = |c: &str| if kind == DatabaseKind::Oracle { c.to_uppercase() } else { c.to_string() };
    let diff = |id: i64, name: &str| RowDiff {
        table_name: table.clone(),
        schema_name: None,
        action: RowChangeAction::Update,
        primary_keys: HashMap::from([(col("id"), DataValue::Int(id))]),
        changed_cells: vec![
            cell(&col("name"), DataValue::Text(format!("{name} o'k"))),
            cell(&col("amt"), DataValue::Float(12.5)),
            cell(&col("dt"), DataValue::DateTime("2024-05-06 07:08:09".into())),
            cell(&col("note"), DataValue::Null),
        ],
        insert_values: HashMap::new(),
    };
    let mut first_sql = None;
    let mut result = Ok(());
    for (id, name) in [(1, "x"), (2, "y")] {
        let (sql, values) = SqlReverseGenerator::generate_bound(&diff(id, name), kind).unwrap();
        // 두 행이 같은 문장을 쓴다 (재사용)
        assert_eq!(first_sql.get_or_insert_with(|| sql.clone()), &sql);
        let params: Vec<BoundValue> = values.into_iter().enumerate().map(|(i, value)| BoundValue { name: (i + 1).to_string(), value }).collect();
        match conn.execute_statement(&sql, &params, CancellationToken::new()).await {
            Ok(1) => {}
            Ok(n) => result = Err(format!("{sql}: {n} rows")),
            Err(e) => result = Err(format!("{sql}\n  -> {e}")),
        }
        if result.is_err() {
            break;
        }
    }
    // INSERT (값 모두 바인드) 와 DELETE (PK 바인드)
    let ins = RowDiff {
        action: RowChangeAction::Insert,
        primary_keys: HashMap::new(),
        changed_cells: vec![],
        insert_values: HashMap::from([
            (col("id"), DataValue::Int(3)),
            (col("name"), DataValue::Text("z o'k".into())),
            (col("amt"), DataValue::Float(12.5)),
            (col("dt"), DataValue::DateTime("2024-05-06 07:08:09".into())),
        ]),
        ..diff(3, "z")
    };
    let del = RowDiff { action: RowChangeAction::Delete, changed_cells: vec![], ..diff(2, "y") };
    let mut shown = Vec::new();
    for d in [&ins, &del] {
        if result.is_err() {
            break;
        }
        let (sql, values) = SqlReverseGenerator::generate_bound(d, kind).unwrap();
        assert!(!values.is_empty(), "{kind:?}: {sql}");
        shown.push(sql.clone());
        let params: Vec<BoundValue> = values.into_iter().enumerate().map(|(i, value)| BoundValue { name: (i + 1).to_string(), value }).collect();
        match conn.execute_statement(&sql, &params, CancellationToken::new()).await {
            Ok(1) => {}
            Ok(n) => result = Err(format!("{sql}: {n} rows")),
            Err(e) => result = Err(format!("{sql}\n  -> {e}")),
        }
    }
    let check = conn
        .execute_query(
            &format!("SELECT id, name, amt, note FROM {t} ORDER BY id"),
            &[],
            CancellationToken::new(),
        )
        .await;
    exec(&mut conn, &format!("DROP TABLE {t}")).await;
    result.unwrap_or_else(|e| panic!("{kind:?}: {e}"));
    let rows = check.unwrap().rows;
    let text = |v: &DataValue| v.to_display_string();
    println!("{kind:?}: {}", first_sql.unwrap());
    for s in shown {
        println!("{kind:?}: {s}");
    }
    // 1: UPDATE, 2: DELETE 로 지워짐, 3: INSERT
    let ids: Vec<String> = rows.iter().map(|r| text(&r.values[0])).collect();
    assert_eq!(ids, vec!["1", "3"], "{kind:?}");
    for (row, name) in rows.iter().zip(["x o'k", "z o'k"]) {
        assert_eq!(text(&row.values[1]), name, "{kind:?}");
        assert!(text(&row.values[2]).starts_with("12.5"), "{kind:?}: amt {:?}", row.values[2]);
        assert_eq!(row.values[3], DataValue::Null, "{kind:?}: note is NULL");
    }
}

#[tokio::test]
async fn bound_update_live() {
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

#[tokio::test]
async fn bound_update_sqlite() {
    let p = std::env::temp_dir().join(format!("dbtool-bind-{}.db", std::process::id()));
    let url = format!("sqlite://{}", p.to_string_lossy().replace('\\', "/"));
    run(DatabaseKind::Sqlite, &url).await;
    let _ = std::fs::remove_file(p);
}

#[cfg(feature = "oracle")]
#[tokio::test]
async fn bound_update_oracle() {
    let Some(url) = env("ORACLE_TEST_URL") else {
        eprintln!("ORACLE_TEST_URL not set: skipped");
        return;
    };
    run(DatabaseKind::Oracle, &url).await;
}
