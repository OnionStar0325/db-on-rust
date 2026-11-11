//! Oracle 실서버 통합 테스트.
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   ORACLE_TEST_URL=oracle://user:password@host:1521/SERVICE   (비밀번호는 퍼센트 인코딩)
//! 실행: cargo test -p db-drivers --features oracle --test oracle_live_test -- --nocapture
//! (Oracle Instant Client 가 PATH 에 있어야 한다)
#![cfg(feature = "oracle")]

use db_core::{DataValue, DbConnection, DbDriver, RowData};
use db_drivers::OracleDriver;
use tokio_util::sync::CancellationToken;

fn url() -> Option<String> {
    std::env::var("ORACLE_TEST_URL").ok().filter(|s| !s.is_empty())
}

fn tok() -> CancellationToken {
    CancellationToken::new()
}

async fn exec(conn: &mut Box<dyn DbConnection>, sql: &str) -> u64 {
    conn.execute_statement(sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"))
}

fn first_int(rows: &[RowData]) -> i64 {
    match &rows[0].values[0] {
        DataValue::Int(i) => *i,
        other => panic!("expected Int, got {other:?}"),
    }
}

/// 테스트 테이블 이름 (실행/테스트마다 고유: 시각 + 프로세스 내 카운터)
fn table_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("T_DBTOOL_{}_{}", nanos % 1_000_000_000, SEQ.fetch_add(1, Ordering::Relaxed))
}

#[tokio::test]
async fn oracle_end_to_end() {
    let Some(url) = url() else {
        eprintln!("ORACLE_TEST_URL not set; skipping");
        return;
    };
    let driver = OracleDriver;
    let t = table_name();
    let mut conn = driver.connect(&url).await.expect("connect");

    // 1) 기본 조회 + 후행 세미콜론 처리 + 타입 변환
    let r = conn
        .execute_query("SELECT 1 AS N, 'abc' AS S, 2.5 AS F, SYSDATE AS D, NULL AS Z FROM dual;", &[], tok())
        .await
        .expect("select dual");
    assert_eq!(r.columns.len(), 5);
    assert!(matches!(r.rows[0].values[0], DataValue::Int(1)));
    assert!(matches!(&r.rows[0].values[1], DataValue::Text(s) if s == "abc"));
    assert!(matches!(r.rows[0].values[2], DataValue::Float(f) if (f - 2.5).abs() < 1e-9));
    assert!(matches!(r.rows[0].values[3], DataValue::DateTime(_)));
    assert!(matches!(r.rows[0].values[4], DataValue::Null));
    println!("types ok: {:?}", r.columns.iter().map(|c| c.raw_type_name.clone()).collect::<Vec<_>>());

    // 2) DDL/DML (Auto-Commit)
    exec(
        &mut conn,
        &format!("CREATE TABLE {t} (ID NUMBER(10) PRIMARY KEY, NAME VARCHAR2(50), AMT NUMBER(10,2), CREATED DATE, DOC CLOB, BIN RAW(4))"),
    )
    .await;
    let affected = exec(
        &mut conn,
        &format!("INSERT INTO {t} (ID, NAME, AMT, CREATED, DOC, BIN) VALUES (1, 'hong', 12.34, DATE '2024-05-06', '{{\"a\":[1,2]}}', HEXTORAW('DEADBEEF'));"),
    )
    .await;
    assert_eq!(affected, 1);

    // 다른 연결에서 보이는지 = Auto-Commit 확인
    let mut other = driver.connect(&url).await.unwrap();
    let r = other
        .execute_query(&format!("SELECT ID, NAME, AMT, CREATED, DOC, BIN FROM {t}"), &[], tok())
        .await
        .unwrap();
    assert_eq!(r.rows.len(), 1, "auto-commit: row must be visible from another session");
    let v = &r.rows[0].values;
    assert!(matches!(v[0], DataValue::Int(1)));
    assert!(matches!(&v[1], DataValue::Text(s) if s == "hong"));
    assert!(matches!(v[2], DataValue::Float(f) if (f - 12.34).abs() < 1e-9), "{:?}", v[2]);
    assert!(matches!(&v[3], DataValue::DateTime(s) if s.starts_with("2024-05-06")), "{:?}", v[3]);
    assert!(matches!(&v[4], DataValue::Json(j) if j["a"][1] == 2), "{:?}", v[4]);
    assert!(matches!(&v[5], DataValue::Bytes(b) if b == &vec![0xDE, 0xAD, 0xBE, 0xEF]), "{:?}", v[5]);
    println!("row conversion ok");

    // 3) UPDATE (DML 은 execute_query 경로로도 실행되어야 한다 — SQL 콘솔)
    let r = conn.execute_query(&format!("UPDATE {t} SET NAME = 'kim' WHERE ID = 1;"), &[], tok()).await.unwrap();
    assert_eq!(r.affected_rows, 1);

    // 4) 커서 청크 페칭
    for i in 2..=26 {
        exec(&mut conn, &format!("INSERT INTO {t} (ID, NAME) VALUES ({i}, 'n{i}')")).await;
    }
    let mut cur = conn
        .open_cursor(&format!("SELECT ID FROM {t} ORDER BY ID"), &[], tok())
        .await
        .unwrap();
    let (a, done) = cur.fetch(10).await.unwrap();
    assert_eq!((a.len(), done, first_int(&a)), (10, false, 1));
    let (b, done) = cur.fetch(10).await.unwrap();
    assert_eq!((b.len(), done, first_int(&b)), (10, false, 11));
    let (c, done) = cur.fetch(10).await.unwrap();
    assert_eq!((c.len(), done), (6, true));
    drop(cur);
    println!("cursor chunks ok (10/10/6)");

    // 5) 트랜잭션: rollback / commit
    conn.begin_transaction().await.unwrap();
    exec(&mut conn, &format!("INSERT INTO {t} (ID, NAME) VALUES (100, 'tx')")).await;
    conn.rollback().await.unwrap();
    let r = conn.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE ID = 100"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 0, "rollback");

    conn.begin_transaction().await.unwrap();
    exec(&mut conn, &format!("INSERT INTO {t} (ID, NAME) VALUES (101, 'tx2')")).await;
    // 커밋 전에는 다른 세션에서 보이지 않아야 한다
    let r = other.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE ID = 101"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 0, "uncommitted row must be invisible");
    conn.commit().await.unwrap();
    let r = other.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE ID = 101"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 1, "commit");
    // 커밋 뒤에는 다시 Auto-Commit
    exec(&mut conn, &format!("INSERT INTO {t} (ID, NAME) VALUES (102, 'auto')")).await;
    let r = other.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE ID = 102"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 1, "autocommit restored after commit");
    println!("transactions ok");

    // 6) 스키마 메타데이터
    let mut sp = driver.schema_provider(&url).await.unwrap();
    let dbs = sp.get_databases().await.unwrap();
    println!("databases: {dbs:?}");
    assert!(!dbs.is_empty());
    let schemas = sp.get_schemas(&dbs[0]).await.unwrap();
    println!("schemas: {schemas:?}");
    let me = schemas.first().cloned().expect("at least the current user's schema");
    let tables = sp.get_tables(&me).await.unwrap();
    assert!(tables.iter().any(|x| x.name == t), "created table must be listed in {me}");
    let cols = sp.get_columns(&me, &t).await.unwrap();
    let names: Vec<_> = cols.iter().map(|c| (c.name.as_str(), c.raw_type_name.as_str(), c.is_primary_key)).collect();
    println!("columns: {names:?}");
    assert_eq!(cols[0].name, "ID");
    assert!(cols[0].is_primary_key);
    assert_eq!(cols[0].raw_type_name, "NUMBER(10)");
    assert!(cols.iter().any(|c| c.name == "AMT" && c.raw_type_name == "NUMBER(10,2)"));
    assert!(cols.iter().any(|c| c.name == "NAME" && c.raw_type_name == "VARCHAR2(50)"));
    assert_eq!(sp.get_primary_keys(&me, &t).await.unwrap(), vec!["ID".to_string()]);

    // 7) 오류 경로
    let err = conn.execute_query("SELECT * FROM no_such_table_xyz", &[], tok()).await.unwrap_err();
    println!("error sample: {err}");
    assert!(err.to_string().contains("ORA-00942"));

    // 정리
    exec(&mut conn, &format!("DROP TABLE {t} PURGE")).await;
}

/// 그리드 Apply 경로: SqlReverseGenerator 가 만든 SQL 이 Oracle 에서 그대로 실행되는지
#[tokio::test]
async fn oracle_grid_apply_sql() {
    use db_core::{CellDiff, DatabaseKind, RowChangeAction, RowDiff, SqlReverseGenerator};
    use std::collections::HashMap;

    let Some(url) = url() else {
        eprintln!("ORACLE_TEST_URL not set; skipping");
        return;
    };
    let driver = OracleDriver;
    let t = table_name();
    let mut conn = driver.connect(&url).await.expect("connect");
    exec(&mut conn, &format!("CREATE TABLE {t} (ID NUMBER(10) PRIMARY KEY, NAME VARCHAR2(50), FLAG NUMBER(1))")).await;
    exec(&mut conn, &format!("INSERT INTO {t} (ID, NAME, FLAG) VALUES (1, 'a', 0)")).await;

    let mut pk = HashMap::new();
    pk.insert("ID".to_string(), DataValue::Int(1));
    let update = RowDiff {
        table_name: t.clone(),
        schema_name: None,
        action: RowChangeAction::Update,
        primary_keys: pk.clone(),
        changed_cells: vec![
            CellDiff { column_name: "NAME".into(), original_value: DataValue::Text("a".into()), new_value: DataValue::Text("b".into()) },
            CellDiff { column_name: "FLAG".into(), original_value: DataValue::Int(0), new_value: DataValue::Bool(true) },
        ],
        insert_values: HashMap::new(),
    };
    let sql = SqlReverseGenerator::generate_sql(&update, DatabaseKind::Oracle).unwrap();
    println!("update sql: {sql}");
    conn.begin_transaction().await.unwrap();
    assert_eq!(conn.execute_statement(&sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql} -> {e}")), 1);

    let mut ins_values = HashMap::new();
    ins_values.insert("ID".to_string(), DataValue::Int(2));
    ins_values.insert("NAME".to_string(), DataValue::Text("it's".into()));
    let insert = RowDiff {
        table_name: t.clone(),
        schema_name: None,
        action: RowChangeAction::Insert,
        primary_keys: HashMap::new(),
        changed_cells: vec![],
        insert_values: ins_values,
    };
    let sql = SqlReverseGenerator::generate_sql(&insert, DatabaseKind::Oracle).unwrap();
    println!("insert sql: {sql}");
    assert_eq!(conn.execute_statement(&sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql} -> {e}")), 1);

    let delete = RowDiff {
        table_name: t.clone(),
        schema_name: None,
        action: RowChangeAction::Delete,
        primary_keys: pk,
        changed_cells: vec![],
        insert_values: HashMap::new(),
    };
    let sql = SqlReverseGenerator::generate_sql(&delete, DatabaseKind::Oracle).unwrap();
    println!("delete sql: {sql}");
    assert_eq!(conn.execute_statement(&sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql} -> {e}")), 1);
    conn.commit().await.unwrap();

    let r = conn.execute_query(&format!("SELECT ID, NAME FROM {t}"), &[], tok()).await.unwrap();
    assert_eq!(r.rows.len(), 1);
    assert!(matches!(&r.rows[0].values[1], DataValue::Text(s) if s == "it's"));

    exec(&mut conn, &format!("DROP TABLE {t} PURGE")).await;
}

/// 날짜/타임스탬프 컬럼: 조회한 문자열을 그대로 UPDATE 로 되돌려도(셀 편집 → Apply) 실행되고 값이 보존되어야 한다
#[tokio::test]
async fn oracle_datetime_roundtrip() {
    use db_core::{CellDiff, DatabaseKind, RowChangeAction, RowDiff, SqlReverseGenerator};
    use std::collections::HashMap;

    let Some(url) = url() else {
        eprintln!("ORACLE_TEST_URL not set; skipping");
        return;
    };
    let driver = OracleDriver;
    let t = table_name();
    let mut conn = driver.connect(&url).await.expect("connect");
    exec(&mut conn, &format!("CREATE TABLE {t} (ID NUMBER(10) PRIMARY KEY, D DATE, TS TIMESTAMP(6), TZ TIMESTAMP(3) WITH TIME ZONE, B NUMBER(1))")).await;
    exec(
        &mut conn,
        &format!("INSERT INTO {t} VALUES (1, DATE '2024-05-06', TIMESTAMP '2024-05-06 07:08:09.123456', TIMESTAMP '2024-05-06 07:08:09.123 +09:00', 0)"),
    )
    .await;

    let r = conn.execute_query(&format!("SELECT D, TS, TZ FROM {t}"), &[], tok()).await.unwrap();
    let strings: Vec<String> = r.rows[0]
        .values
        .iter()
        .map(|v| match v {
            DataValue::DateTime(s) => s.clone(),
            other => panic!("expected DateTime, got {other:?}"),
        })
        .collect();
    println!("read back: {strings:?}");

    let mut pk = HashMap::new();
    pk.insert("ID".to_string(), DataValue::Int(1));
    let cells: Vec<CellDiff> = ["D", "TS", "TZ"]
        .iter()
        .zip(&strings)
        .map(|(c, s)| CellDiff {
            column_name: c.to_string(),
            original_value: DataValue::DateTime(s.clone()),
            new_value: DataValue::DateTime(s.clone()),
        })
        .chain(std::iter::once(CellDiff {
            column_name: "B".into(),
            original_value: DataValue::Int(0),
            new_value: DataValue::Bool(true),
        }))
        .collect();
    let diff = RowDiff {
        table_name: t.clone(),
        schema_name: None,
        action: RowChangeAction::Update,
        primary_keys: pk,
        changed_cells: cells,
        insert_values: HashMap::new(),
    };
    let sql = SqlReverseGenerator::generate_sql(&diff, DatabaseKind::Oracle).unwrap();
    println!("sql: {sql}");
    assert_eq!(conn.execute_statement(&sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql} -> {e}")), 1);

    let r = conn.execute_query(&format!("SELECT D, TS, TZ, B FROM {t}"), &[], tok()).await.unwrap();
    let after: Vec<String> = r.rows[0]
        .values
        .iter()
        .take(3)
        .map(|v| match v {
            DataValue::DateTime(s) => s.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(after, strings, "values must survive the round trip");
    assert!(matches!(r.rows[0].values[3], DataValue::Int(1)));

    exec(&mut conn, &format!("DROP TABLE {t} PURGE")).await;
}
