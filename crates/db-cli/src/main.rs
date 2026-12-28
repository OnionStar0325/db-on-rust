use db_core::{
    AutocompleteIndex, CellDiff, DataValue, DatabaseKind, EnvironmentLevel, EnvironmentTheme,
    RowChangeAction, RowDiff, SqlReverseGenerator, VariableBinder,
};
use db_drivers::{DriverFactory, ParallelQueryExecutor, QueryTarget};
use db_formatter::{FormatterConfig, SqlFormatter};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("===========================================================");
    println!("        Rust 기반 고성능 DBMS 도구 코어 기능 데모");
    println!("===========================================================\n");

    // 1. 변수 바인딩 엔진 데모
    println!("--- [1] 변수 바인딩 엔진 (콜론, 달러, 커스텀 정규식) ---");
    let mut binder = VariableBinder::new();
    binder.add_mybatis_pattern()?; // #{var}
    binder.add_template_pattern()?; // ${var}

    let raw_sql = "SELECT * FROM users WHERE id = :userId AND dept_id = $deptId AND status = #{status} AND code = ${code}";
    println!("입력 SQL: {}", raw_sql);
    let extracted = binder.extract_variables(raw_sql, DatabaseKind::Postgres);
    println!("추출된 변수 목록: {:?}", extracted);

    let mut sample_values = HashMap::new();
    sample_values.insert("userId".to_string(), DataValue::Int(42));
    sample_values.insert("deptId".to_string(), DataValue::Int(10));
    sample_values.insert("status".to_string(), DataValue::Text("ACTIVE".to_string()));
    sample_values.insert("code".to_string(), DataValue::Text("DEV".to_string()));

    let (prepared_sql, bound_vals) = binder.prepare_for_db(raw_sql, &sample_values, DatabaseKind::Postgres);
    println!("Postgres 플레이스홀더 변환 SQL: {}", prepared_sql);
    println!("바인딩된 파라미터 수: {}\n", bound_vals.len());

    // 2. SQL 포맷터 데모
    println!("--- [2] SQL 포맷터 엔진 ---");
    let formatter = SqlFormatter::new(FormatterConfig::default());
    let ugly_sql = "select id, name, json_data from users where status = 'ACTIVE' and age > 18 order by id desc";
    let formatted_sql = formatter.format(ugly_sql);
    println!("포맷팅 전:\n{}\n포맷팅 후:\n{}\n", ugly_sql, formatted_sql);

    // 3. Trie 기반 자동완성 검색
    println!("--- [3] 초고속 자동완성 (인메모리 Trie 색인) ---");
    let mut ac_index = AutocompleteIndex::new();
    ac_index.insert(db_core::CompletionItem {
        label: "tb_order_history".to_string(),
        kind: db_core::CompletionKind::Table,
        detail: Some("주문 이력 테이블".to_string()),
        insert_text: None,
    });
    ac_index.insert(db_core::CompletionItem {
        label: "tb_order_items".to_string(),
        kind: db_core::CompletionKind::Table,
        detail: Some("주문 상세 품목".to_string()),
        insert_text: None,
    });

    let suggestions = ac_index.search("tb_ord", 5);
    println!("'tb_ord' 접두어 검색 결과 ({}건):", suggestions.len());
    for item in suggestions {
        println!(" - [{:?}] {} ({:?})", item.kind, item.label, item.detail.unwrap_or_default());
    }
    println!();

    // 4. 데이터 그리드 인라인 수정 ➔ SQL 역생성 (Apply)
    println!("--- [4] 데이터 그리드 편집 및 SQL 역생성 (낙관적 락 UPDATE) ---");
    let mut pks = HashMap::new();
    pks.insert("user_id".to_string(), DataValue::Int(1001));

    let diff = RowDiff {
        table_name: "users".to_string(),
        schema_name: Some("app".to_string()),
        action: RowChangeAction::Update,
        primary_keys: pks,
        changed_cells: vec![
            CellDiff {
                column_name: "email".to_string(),
                original_value: DataValue::Text("old@test.com".to_string()),
                new_value: DataValue::Text("updated@test.com".to_string()),
            },
            CellDiff {
                column_name: "extra_info".to_string(),
                original_value: DataValue::Null,
                new_value: DataValue::Json(serde_json::json!({ "theme": "dark", "level": 5 })),
            },
        ],
        insert_values: HashMap::new(),
    };

    let generated_sql = SqlReverseGenerator::generate_sql(&diff, DatabaseKind::Postgres)?;
    println!("생성된 Apply SQL:\n{}\n", generated_sql);

    // 5. JSON View 기능 검증
    println!("--- [5] JSON View 지원 검증 ---");
    let sample_json_val = DataValue::Text(r#"{"service": "auth", "nodes": [1, 2, 3], "enabled": true}"#.to_string());
    if let Some(parsed_json) = sample_json_val.as_json() {
        println!("JSON 파싱 성공: {}", serde_json::to_string_pretty(&parsed_json)?);
    }
    println!();

    // 6. 운영/개발 환경 색상 인디케이터
    println!("--- [6] 운영 / 개발 환경 프로필 색상 지정 ---");
    let prod_theme = EnvironmentTheme::preset(EnvironmentLevel::Production);
    let dev_theme = EnvironmentTheme::preset(EnvironmentLevel::Development);
    println!("운영 환경 (Production): 메인색상 = {}, DML 경고 필수 = {}", prod_theme.primary_color, prod_theme.require_confirmation_for_dml);
    println!("개발 환경 (Development): 메인색상 = {}, DML 경고 필수 = {}\n", dev_theme.primary_color, dev_theme.require_confirmation_for_dml);

    // 7. 멀티 DB 동시 쿼리 실행
    println!("--- [7] 멀티 DB 비동기 병렬 쿼리 실행 ---");
    let factory = DriverFactory::new();
    let cancel_token = CancellationToken::new();

    let targets = vec![
        QueryTarget {
            id: "conn-pg".to_string(),
            kind: DatabaseKind::Postgres,
            connection_url: "postgres://localhost/mydb".to_string(),
            sql: "SELECT version()".to_string(),
            params: vec![],
            pre: vec![],
            pool: None,
        },
        QueryTarget {
            id: "conn-mysql".to_string(),
            kind: DatabaseKind::Mysql,
            connection_url: "mysql://localhost/mydb".to_string(),
            sql: "SELECT version()".to_string(),
            params: vec![],
            pre: vec![],
            pool: None,
        },
        QueryTarget {
            id: "conn-oracle".to_string(),
            kind: DatabaseKind::Oracle,
            connection_url: "oracle://localhost/xe".to_string(),
            sql: "SELECT banner FROM v$version".to_string(),
            params: vec![],
            pre: vec![],
            pool: None,
        },
    ];

    let outcomes = ParallelQueryExecutor::execute_parallel(&factory, targets, cancel_token).await;
    for outcome in outcomes {
        match outcome.result {
            Ok(qr) => {
                println!(
                    "[{}] 실행 성공: 컬럼 {}개, 결과 행: {}건 (소요시간: {}ms)",
                    outcome.target_id,
                    qr.columns.len(),
                    qr.total_rows,
                    qr.execution_time_ms
                );
            }
            Err(e) => {
                println!("[{}] 실행 실패: {}", outcome.target_id, e);
            }
        }
    }

    println!("\n모든 데모가 성공적으로 완료되었습니다.");
    Ok(())
}
