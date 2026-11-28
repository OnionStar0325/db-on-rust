use db_core::{DataValue, DbDriver};
use db_drivers::SqliteDriver;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn test_sqlite_live_database_lifecycle() {
    let driver = SqliteDriver;
    let cancel = CancellationToken::new();

    // 1. 실제 SQLite 인메모리 데이터베이스 연결
    let mut conn = driver
        .connect("sqlite::memory:")
        .await
        .expect("Failed to connect to in-memory SQLite");

    // 2. DDL 테이블 생성 (기본 키 및 JSON 컬럼 포함)
    let create_sql = r#"
        CREATE TABLE users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT,
            profile_json TEXT,
            score REAL,
            active INTEGER DEFAULT 1
        );
    "#;
    let affected = conn
        .execute_statement(create_sql, &[], cancel.clone())
        .await
        .expect("Table creation failed");
    assert_eq!(affected, 0);

    // 3. 실제 DML INSERT (JSON 데이터 포함)
    let insert_sql = r#"
        INSERT INTO users (name, email, profile_json, score, active) VALUES
        ('홍길동', 'hong@test.com', '{"theme": "dark", "roles": ["admin"]}', 95.5, 1),
        ('이순신', 'lee@test.com', '{"theme": "light", "roles": ["user"]}', 88.0, 1),
        ('강감찬', 'kang@test.com', '{"theme": "system", "roles": ["guest"]}', 72.3, 0);
    "#;
    let inserted = conn
        .execute_statement(insert_sql, &[], cancel.clone())
        .await
        .expect("Insert failed");
    assert_eq!(inserted, 3);

    // 4. SELECT 쿼리 실행 및 컬럼/타입 검증
    let select_sql = "SELECT id, name, email, profile_json, score, active FROM users ORDER BY id ASC;";
    let result = conn
        .execute_query(select_sql, &[], cancel.clone())
        .await
        .expect("Select query failed");

    assert_eq!(result.total_rows, 3);
    assert_eq!(result.columns.len(), 6);
    assert_eq!(result.columns[0].name, "id");
    assert_eq!(result.columns[3].name, "profile_json");

    // JSON 문자열(TEXT)은 원문 그대로 온다 (줄바꿈·키 순서 유지. JSON View 는 문자열을 직접 푼다)
    let first_row = &result.rows[0];
    assert_eq!(first_row.values[0], DataValue::Int(1));
    assert_eq!(first_row.values[1], DataValue::Text("홍길동".to_string()));
    match &first_row.values[3] {
        DataValue::Text(s) => {
            let j: serde_json::Value = serde_json::from_str(s).expect("profile_json is JSON text");
            assert_eq!(j["theme"], "dark");
            assert_eq!(j["roles"][0], "admin");
        }
        other => panic!("Expected the JSON text as is, got: {:?}", other),
    }

    // 5. UPDATE 및 affected rows 검증
    let update_sql = "UPDATE users SET score = 100.0 WHERE id = 1;";
    let updated = conn
        .execute_statement(update_sql, &[], cancel.clone())
        .await
        .expect("Update failed");
    assert_eq!(updated, 1);

    // 6. 스키마 프로바이더 (SchemaProvider) 메타데이터 검증
    let _schema = driver
        .schema_provider("sqlite::memory:")
        .await
        .expect("Schema provider failed");

    // 7. 트랜잭션 롤백 테스트
    conn.begin_transaction().await.expect("Begin tx failed");
    conn.execute_statement(
        "INSERT INTO users (name, email) VALUES ('임꺽정', 'lim@test.com');",
        &[],
        cancel.clone(),
    )
    .await
    .expect("Insert inside tx failed");
    conn.rollback().await.expect("Rollback failed");

    // 롤백 확인: 총 행수가 여전히 3건이어야 함
    let count_res = conn
        .execute_query("SELECT COUNT(*) FROM users;", &[], cancel.clone())
        .await
        .expect("Count query failed");
    assert_eq!(count_res.rows[0].values[0], DataValue::Int(3));
}

/// JSON 모양 TEXT 의 줄바꿈(LF/CRLF), 들여쓰기, 키 순서가 그대로 와야 한다 (복사/편집 저장 시 원문 유지)
#[tokio::test]
async fn sqlite_json_text_keeps_the_original_text() {
    let mut conn = SqliteDriver.connect("sqlite::memory:").await.unwrap();
    let cancel = CancellationToken::new();
    conn.execute_statement("CREATE TABLE m (id INTEGER PRIMARY KEY, payload TEXT)", &[], cancel.clone()).await.unwrap();
    let lf = "{\n  \"seq\": 4,\n  \"type\": \"ALERT\",\n  \"msg\": \"a\nb\"\n}";
    let crlf = lf.replace('\n', "\r\n");
    for (i, v) in [lf.to_string(), crlf.clone()].iter().enumerate() {
        let sql = format!("INSERT INTO m VALUES ({}, '{}')", i + 1, v.replace('\'', "''"));
        conn.execute_statement(&sql, &[], cancel.clone()).await.unwrap();
    }
    let r = conn.execute_query("SELECT payload FROM m ORDER BY id", &[], cancel).await.unwrap();
    assert_eq!(r.rows[0].values[0], DataValue::Text(lf.to_string()));
    assert_eq!(r.rows[1].values[0], DataValue::Text(crlf));
}
