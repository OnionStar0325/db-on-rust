//! PostgreSQL / MySQL / MSSQL 실서버 통합 테스트 (Oracle 은 oracle_live_test.rs).
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql | mssql
//!   DB_TEST_URL=postgres://user:password@host:5432/db   (비밀번호는 퍼센트 인코딩)
//! 실행: cargo test -p db-drivers --test live_db_test -- --nocapture
//! 테스트는 고유한 이름의 임시 테이블만 만들고 마지막에 삭제한다.

use db_core::{DataValue, DatabaseKind, DbConnection, DbDriver, RowData};
use db_drivers::{DriverFactory, MssqlDriver, MysqlDriver, PostgresDriver};
use tokio_util::sync::CancellationToken;

/// JSON 컬럼 값: 고유 JSON 타입은 JSON 값, 문자열 컬럼(SQLite TEXT, NVARCHAR, CLOB 등)은 원문 문자열을 JSON 으로 읽은 값
fn json_of(v: &DataValue) -> Option<serde_json::Value> {
    match v {
        DataValue::Json(j) => Some(j.clone()),
        DataValue::Text(s) => serde_json::from_str(s).ok(),
        _ => None,
    }
}

fn tok() -> CancellationToken {
    CancellationToken::new()
}

struct Dialect {
    kind: DatabaseKind,
    /// 테스트 테이블 DDL (id PK, name, amt 소수, created 일시, flag 불리언 계열)
    create: fn(&str) -> String,
    /// 소수/일시/불리언을 담은 한 행 INSERT
    insert_full: fn(&str) -> String,
}

fn dialect(kind: &str) -> Dialect {
    match kind {
        "postgres" => Dialect {
            kind: DatabaseKind::Postgres,
            create: |t| format!("CREATE TABLE {t} (id INTEGER PRIMARY KEY, name VARCHAR(50), amt NUMERIC(10,2), created TIMESTAMP, doc JSONB, flag BOOLEAN)"),
            insert_full: |t| format!("INSERT INTO {t} VALUES (1, 'hong', 12.34, '2024-05-06 07:08:09', '{{\"a\":[1,2]}}', true)"),
        },
        "mysql" => Dialect {
            kind: DatabaseKind::Mysql,
            create: |t| format!("CREATE TABLE {t} (id INT PRIMARY KEY, name VARCHAR(50), amt DECIMAL(10,2), created DATETIME, doc JSON, flag TINYINT(1))"),
            insert_full: |t| format!("INSERT INTO {t} VALUES (1, 'hong', 12.34, '2024-05-06 07:08:09', '{{\"a\":[1,2]}}', 1)"),
        },
        "mssql" => Dialect {
            kind: DatabaseKind::Mssql,
            create: |t| format!("CREATE TABLE {t} (id INT PRIMARY KEY, name NVARCHAR(50), amt DECIMAL(10,2), created DATETIME2, doc NVARCHAR(MAX), flag BIT)"),
            insert_full: |t| format!("INSERT INTO {t} VALUES (1, N'hong', 12.34, '2024-05-06 07:08:09', N'{{\"a\":[1,2]}}', 1)"),
        },
        other => panic!("unknown DB_TEST_KIND {other}"),
    }
}

fn driver(kind: &str) -> Box<dyn DbDriver> {
    match kind {
        "postgres" => Box::new(PostgresDriver),
        "mysql" => Box::new(MysqlDriver),
        "mssql" => Box::new(MssqlDriver),
        other => panic!("unknown DB_TEST_KIND {other}"),
    }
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

fn unique_table() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("t_dbtool_{}", nanos % 1_000_000_000)
}

#[tokio::test]
async fn live_database() {
    let (Ok(kind), Ok(url)) = (std::env::var("DB_TEST_KIND"), std::env::var("DB_TEST_URL")) else {
        eprintln!("DB_TEST_KIND / DB_TEST_URL not set; skipping");
        return;
    };
    let d = dialect(&kind);
    let drv = driver(&kind);
    let t = unique_table();
    let mut conn = drv.connect(&url).await.expect("connect");
    let mut other = drv.connect(&url).await.expect("second connection");

    // 1) 기본 조회와 타입
    let r = conn.execute_query("SELECT 1 AS n, 'abc' AS s", &[], tok()).await.expect("select literal");
    assert_eq!(r.columns.len(), 2);
    assert!(matches!(r.rows[0].values[0], DataValue::Int(1)), "{:?}", r.rows[0].values[0]);
    assert!(matches!(&r.rows[0].values[1], DataValue::Text(s) if s == "abc"), "{:?}", r.rows[0].values[1]);
    println!("columns: {:?}", r.columns.iter().map(|c| c.raw_type_name.clone()).collect::<Vec<_>>());

    // 빈 결과도 컬럼 정보를 유지해야 한다
    let r = conn.execute_query("SELECT 1 AS n WHERE 1 = 0", &[], tok()).await.expect("empty result");
    assert_eq!((r.rows.len(), r.columns.len()), (0, 1), "empty result must keep column metadata");

    // 2) DDL/DML (Auto-Commit) + 다른 연결에서 보이는지
    exec(&mut conn, &(d.create)(&t)).await;
    assert_eq!(exec(&mut conn, &(d.insert_full)(&t)).await, 1);
    let r = other.execute_query(&format!("SELECT id, name, amt, created, doc, flag FROM {t}"), &[], tok()).await.unwrap();
    assert_eq!(r.rows.len(), 1, "auto-commit: row must be visible from another session");
    let v = &r.rows[0].values;
    assert!(matches!(v[0], DataValue::Int(1)), "{:?}", v[0]);
    assert!(matches!(&v[1], DataValue::Text(s) if s == "hong"), "{:?}", v[1]);
    assert!(matches!(v[2], DataValue::Float(f) if (f - 12.34).abs() < 1e-9), "{:?}", v[2]);
    assert!(matches!(&v[3], DataValue::DateTime(s) if s.starts_with("2024-05-06 07:08:09")), "{:?}", v[3]);
    match kind.as_str() {
        "mssql" => assert!(matches!(v[5], DataValue::Bool(true)), "{:?}", v[5]),
        "postgres" => {
            assert!(matches!(&v[4], DataValue::Json(j) if j["a"][1] == 2), "{:?}", v[4]);
            assert!(matches!(v[5], DataValue::Bool(true)), "{:?}", v[5]);
        }
        // MySQL JSON 타입은 JSON 값, 문자열 컬럼은 원문 그대로
        _ => assert!(json_of(&v[4]).is_some_and(|j| j["a"][1] == 2), "{:?}", v[4]),
    }
    println!("row conversion ok");

    // 3) 콘솔의 UPDATE (execute_query 경로) 가 영향 행 수를 돌려줘야 한다
    let r = conn.execute_query(&format!("UPDATE {t} SET name = 'kim' WHERE id = 1"), &[], tok()).await.unwrap();
    assert_eq!(r.affected_rows, 1, "affected rows via execute_query");

    // 4) 커서 청크
    for i in 2..=26 {
        exec(&mut conn, &format!("INSERT INTO {t} (id, name) VALUES ({i}, 'n{i}')")).await;
    }
    let mut cur = conn.open_cursor(&format!("SELECT id FROM {t} ORDER BY id"), &[], tok()).await.unwrap();
    let (a, done) = cur.fetch(10).await.unwrap();
    assert_eq!((a.len(), done, first_int(&a)), (10, false, 1));
    let (b, done) = cur.fetch(10).await.unwrap();
    assert_eq!((b.len(), done, first_int(&b)), (10, false, 11));
    let (c, done) = cur.fetch(10).await.unwrap();
    assert_eq!((c.len(), done), (6, true));
    drop(cur);
    println!("cursor chunks ok (10/10/6)");

    // 5) 트랜잭션
    conn.begin_transaction().await.unwrap();
    exec(&mut conn, &format!("INSERT INTO {t} (id, name) VALUES (100, 'tx')")).await;
    // MSSQL 은 기본 격리 수준에서 커밋 전 행을 읽으려 하면 블로킹되므로 잠긴 행을 건너뛰는 READPAST 로 읽는다
    let hint = if kind == "mssql" { " WITH (READPAST)" } else { "" };
    let r = other.execute_query(&format!("SELECT COUNT(*) FROM {t}{hint} WHERE id = 100"), &[], tok()).await;
    assert_eq!(first_int(&r.unwrap().rows), 0, "uncommitted row must be invisible");
    conn.rollback().await.unwrap();
    let r = conn.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE id = 100"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 0, "rollback");
    conn.begin_transaction().await.unwrap();
    exec(&mut conn, &format!("INSERT INTO {t} (id, name) VALUES (101, 'tx2')")).await;
    conn.commit().await.unwrap();
    let r = other.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE id = 101"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 1, "commit");
    println!("transactions ok");

    // 6) 스키마 메타데이터
    let mut sp = drv.schema_provider(&url).await.unwrap();
    let dbs = sp.get_databases().await.unwrap();
    let schemas = sp.get_schemas(dbs.first().map(String::as_str).unwrap_or("")).await.unwrap();
    println!("databases {dbs:?} schemas {schemas:?}");
    let mut found = None;
    for s in &schemas {
        if sp.get_tables(s).await.unwrap().iter().any(|x| x.name.eq_ignore_ascii_case(&t)) {
            found = Some(s.clone());
        }
    }
    let schema = found.unwrap_or_else(|| panic!("temp table {t} not listed in any of {schemas:?}"));
    let cols = sp.get_columns(&schema, &t).await.unwrap();
    println!("columns: {:?}", cols.iter().map(|c| (c.name.as_str(), c.raw_type_name.as_str(), c.is_primary_key)).collect::<Vec<_>>());
    assert!(cols[0].name.eq_ignore_ascii_case("id") && cols[0].is_primary_key);
    assert!(cols.iter().any(|c| c.name.eq_ignore_ascii_case("amt") && c.raw_type_name.to_lowercase().contains("(10,2)")));
    let pks = sp.get_primary_keys(&schema, &t).await.unwrap();
    assert_eq!(pks.len(), 1);
    let objects = sp.get_schema_objects(&schema).await.unwrap();
    let bulk = objects.iter().find(|x| x.name.eq_ignore_ascii_case(&t)).expect("bulk lists the table");
    assert_eq!(bulk.columns.len(), cols.len());
    assert!(bulk.columns.iter().any(|c| c.is_primary_key));
    println!("schema metadata ok");

    // 7) Grid Apply SQL (UPDATE / INSERT / DELETE) 이 이 DB 에서 그대로 실행되는지
    {
        use db_core::{CellDiff, RowChangeAction, RowDiff, SqlReverseGenerator};
        use std::collections::HashMap;
        let mut pk = HashMap::new();
        pk.insert("id".to_string(), DataValue::Int(1));
        let update = RowDiff {
            table_name: t.clone(),
            schema_name: None,
            action: RowChangeAction::Update,
            primary_keys: pk.clone(),
            changed_cells: vec![
                CellDiff { column_name: "name".into(), original_value: DataValue::Text("kim".into()), new_value: DataValue::Text("it's".into()) },
                CellDiff { column_name: "flag".into(), original_value: DataValue::Bool(true), new_value: DataValue::Bool(false) },
            ],
            insert_values: HashMap::new(),
        };
        let sql = SqlReverseGenerator::generate_sql(&update, d.kind).unwrap();
        println!("apply sql: {sql}");
        assert_eq!(exec(&mut conn, &sql).await, 1);

        // 따옴표와 백슬래시가 섞인 값이 SQL 을 깨지 않고 그대로 저장되어야 한다 (MySQL 은 `\` 가 이스케이프 문자).
        // 문자열을 빠져나오면 문법 오류가 나거나 다른 값이 저장된다.
        let tricky = r"x\', name = 'hacked' -- \ end\".to_string();
        let doc = serde_json::json!({ "p": r"C:\dir\f", "q": "say \"hi\"" });
        let hostile = RowDiff {
            changed_cells: vec![
                CellDiff { column_name: "name".into(), original_value: DataValue::Text("it's".into()), new_value: DataValue::Text(tricky.clone()) },
                CellDiff { column_name: "doc".into(), original_value: DataValue::Null, new_value: DataValue::Json(doc.clone()) },
            ],
            ..update.clone()
        };
        let sql = SqlReverseGenerator::generate_sql(&hostile, d.kind).unwrap();
        println!("apply sql (quotes and backslashes): {sql}");
        assert_eq!(exec(&mut conn, &sql).await, 1);
        let r = conn.execute_query(&format!("SELECT name, doc FROM {t} WHERE id = 1"), &[], tok()).await.unwrap();
        assert!(matches!(&r.rows[0].values[0], DataValue::Text(s) if *s == tricky), "{:?}", r.rows[0].values[0]);
        assert!(json_of(&r.rows[0].values[1]).is_some_and(|j| j == doc), "{:?}", r.rows[0].values[1]);
        let r = conn.execute_query(&format!("SELECT COUNT(*) FROM {t} WHERE name = 'hacked'"), &[], tok()).await.unwrap();
        assert_eq!(first_int(&r.rows), 0, "no other row may be touched");
        // 같은 값을 WHERE 조건으로 써도 그 행을 찾아야 한다 (키가 없는 테이블은 원본 값으로 행을 찾는다)
        let mut by_value = HashMap::new();
        by_value.insert("name".to_string(), DataValue::Text(tricky.clone()));
        let restore = RowDiff {
            primary_keys: by_value,
            changed_cells: vec![CellDiff { column_name: "name".into(), original_value: DataValue::Text(tricky), new_value: DataValue::Text("it's".into()) }],
            ..update.clone()
        };
        let sql = SqlReverseGenerator::generate_sql(&restore, d.kind).unwrap();
        assert_eq!(exec(&mut conn, &sql).await, 1, "{sql}");

        let delete = RowDiff { action: RowChangeAction::Delete, changed_cells: vec![], ..update };
        let sql = SqlReverseGenerator::generate_sql(&delete, d.kind).unwrap();
        assert_eq!(exec(&mut conn, &sql).await, 1);
    }

    // 8) 오류 경로
    let err = conn.execute_query("SELECT * FROM no_such_table_xyz", &[], tok()).await.unwrap_err();
    println!("error sample: {err}");

    // 정리
    exec(&mut conn, &format!("DROP TABLE {t}")).await;
    let _ = DriverFactory::new(); // 팩토리 생성이 가능한지(등록된 드라이버 초기화)도 함께 확인
}

/// MSSQL 프로시저/함수: 목록, 파라미터, 정의(CREATE OR ALTER 로 다시 실행 가능), 스키마 목록
#[tokio::test]
async fn mssql_routines() {
    let (Ok(kind), Ok(url)) = (std::env::var("DB_TEST_KIND"), std::env::var("DB_TEST_URL")) else {
        eprintln!("DB_TEST_KIND/DB_TEST_URL not set; skipping");
        return;
    };
    if kind != "mssql" {
        return;
    }
    let drv = driver(&kind);
    let mut conn = drv.connect(&url).await.unwrap();
    let s = format!("rt_{}", unique_table());
    exec(&mut conn, &format!("CREATE SCHEMA {s}")).await;
    exec(&mut conn, &format!("CREATE PROCEDURE {s}.p_sum @a INT, @b DECIMAL(10,2), @out NVARCHAR(20) OUTPUT AS BEGIN SET @out = N'x'; SELECT @a + @b AS total; END")).await;
    exec(&mut conn, &format!("-- 앞 주석\nCREATE FUNCTION {s}.f_twice (@x INT) RETURNS INT AS BEGIN RETURN @x * 2; END")).await;
    exec(&mut conn, &format!("CREATE FUNCTION {s}.f_rows (@n INT) RETURNS TABLE AS RETURN (SELECT TOP (@n) name FROM sys.objects)")).await;

    let mut sp = drv.schema_provider(&url).await.unwrap();
    let schemas = sp.get_schemas("").await.unwrap();
    assert!(schemas.contains(&s), "a schema with only routines is listed: {schemas:?}");

    let rs = sp.get_routines(&s).await.unwrap();
    let names: Vec<(&str, bool)> = rs.iter().map(|r| (r.name.as_str(), r.is_function)).collect();
    assert_eq!(names, vec![("f_rows", true), ("f_twice", true), ("p_sum", false)]);
    let p = |name: &str| rs.iter().find(|r| r.name == name).unwrap();
    let sig = |name: &str| {
        p(name).params.as_ref().unwrap().iter().map(|x| format!("{}:{}:{}", x.mode, x.name, x.data_type)).collect::<Vec<_>>()
    };
    assert_eq!(sig("p_sum"), vec!["IN:@a:int", "IN:@b:decimal(10,2)", "IN/OUT:@out:nvarchar(20)"]);
    assert_eq!(sig("f_twice"), vec!["RETURN::int", "IN:@x:int"]);
    assert_eq!(sig("f_rows"), vec!["RETURN::TABLE", "IN:@n:int"]);
    assert!(p("p_sum").last_ddl.as_deref().is_some_and(|d| d.len() == 19 && d.contains('T')), "{:?}", p("p_sum").last_ddl);
    println!("routines: {:?}", rs.iter().map(|r| (&r.name, sig(&r.name))).collect::<Vec<_>>());

    let src = sp.get_routine_source(&s, "f_twice", true).await.unwrap();
    assert!(src.starts_with("-- 앞 주석\nCREATE OR ALTER FUNCTION"), "{src}");
    assert!(src.ends_with("\nGO\n"), "{src}");
    // 정의를 고쳐 다시 실행 (GO 줄 제외)
    let changed = src.trim_end().trim_end_matches("GO").replace("@x * 2", "@x * 3");
    exec(&mut conn, &changed).await;
    let r = conn.execute_query(&format!("SELECT {s}.f_twice(5)"), &[], tok()).await.unwrap();
    assert_eq!(first_int(&r.rows), 15);
    assert!(sp.get_routine_source(&s, "p_sum", false).await.unwrap().contains("CREATE OR ALTER PROCEDURE"));
    assert!(sp.get_routine_source(&s, "p_sum", true).await.is_err(), "a procedure is not a function");
    assert!(sp.get_routine_source(&s, "nope", false).await.is_err());

    for o in ["PROCEDURE p_sum", "FUNCTION f_twice", "FUNCTION f_rows"] {
        let (k, n) = o.split_once(' ').unwrap();
        exec(&mut conn, &format!("DROP {k} {s}.{n}")).await;
    }
    exec(&mut conn, &format!("DROP SCHEMA {s}")).await;
}
