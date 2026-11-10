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

    // JSON 데이터 자동 감지 검증
    let first_row = &result.rows[0];
    assert_eq!(first_row.values[0], DataValue::Int(1));
    assert_eq!(first_row.values[1], DataValue::Text("홍길동".to_string()));
    match &first_row.values[3] {
        DataValue::Json(j) => {
            assert_eq!(j["theme"], "dark");
            assert_eq!(j["roles"][0], "admin");
        }
        other => panic!("Expected JSON DataValue, got: {:?}", other),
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
