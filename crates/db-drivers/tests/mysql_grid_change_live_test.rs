//! MySQL 실서버 테스트: 그리드 변경의 행 수와 바인드 값의 형식.
//!  - 그리드 변경은 조건에 맞은 행을 세고, 사용자가 실행한 문장은 MySQL 이 알려 주는 수(바뀐 행)를 그대로 보여 준다
//!  - 저장된 값으로 반올림되는 값을 써도 행을 찾은 것이다 (1). 행이 없으면 0 이고 되돌린다
//!  - 두 행에 맞는 변경은 한 행만 바뀌어도 되돌린다
//!  - 짧은 십진수(실수로 바인드)와 긴 십진수(글자로 바인드)를 같은 문장으로 보내도 긴 값이 반올림되지 않는다
//!
//! 접속 정보는 환경변수로만 받는다. 없으면 건너뛴다: DB_TEST_KIND=mysql, DB_TEST_URL=mysql://...
//! 실행: cargo test -p db-drivers --test mysql_grid_change_live_test -- --nocapture

use db_core::{BoundValue, DataValue, DatabaseKind};
use db_drivers::{DriverFactory, TxSessions};
use tokio_util::sync::CancellationToken;

fn mysql_url() -> Option<String> {
    let url = std::env::var("DB_TEST_URL").ok().filter(|_| std::env::var("DB_TEST_KIND").is_ok_and(|k| k == "mysql"));
    if url.is_none() {
        eprintln!("DB_TEST_KIND=mysql / DB_TEST_URL not set: skipped");
    }
    url
}

#[tokio::test]
async fn long_decimals_stay_exact_after_a_short_one() {
    let Some(url) = mysql_url() else { return };
    let tok = CancellationToken::new;
    let mut c = DriverFactory::new().get_driver(DatabaseKind::Mysql).unwrap().connect(&url).await.unwrap();
    let t = format!("orcatest_types_{}", std::process::id());
    let long = ["1234567890123456.78", "1234567890123456.79", "1234567890123456.80"];
    c.execute_statement(&format!("CREATE TABLE {t} (k DECIMAL(18,2) PRIMARY KEY, x INT, n DECIMAL(18,2))"), &[], tok()).await.unwrap();
    c.execute_statement(&format!("INSERT INTO {t} (k) VALUES (1.5), ({}), ({}), ({})", long[0], long[1], long[2]), &[], tok()).await.unwrap();
    let bind = |values: [DataValue; 3]| values.map(|value| BoundValue { name: String::new(), value });
    // 화면이 보내는 형식: 15자리까지는 Float, 더 길면 Text
    let mut keys = vec![DataValue::Float(1.5)];
    keys.extend(long.iter().map(|v| DataValue::Text(v.to_string())));
    let mut affected = Vec::new();
    for (i, k) in keys.into_iter().enumerate() {
        let sql = format!("UPDATE {t} SET x = ?, n = ? WHERE k = ?;");
        affected.push(c.execute_statement(&sql, &bind([DataValue::Int(i as i64), k.clone(), k]), tok()).await.unwrap());
    }
    let rows = c.execute_query(&format!("SELECT x, n = k FROM {t} ORDER BY k"), &[], tok()).await.unwrap().rows;
    c.execute_statement(&format!("DROP TABLE {t}"), &[], tok()).await.unwrap();
    assert_eq!(affected, [1, 1, 1, 1]);
    let got: Vec<_> = rows.into_iter().map(|r| r.values).collect();
    assert_eq!(got, (0..4).map(|i| vec![DataValue::Int(i), DataValue::Int(1)]).collect::<Vec<_>>());
}

#[tokio::test]
async fn unchanged_rows_are_found() {
    let Some(url) = mysql_url() else { return };
    let tok = CancellationToken::new;
    let factory = DriverFactory::new();
    let mut c = factory.get_driver(DatabaseKind::Mysql).unwrap().connect(&url).await.unwrap();
    let t = format!("orcatest_matched_{}", std::process::id());
    c.execute_statement(&format!("CREATE TABLE {t} (id INT PRIMARY KEY, n DECIMAL(10,2), g INT)"), &[], tok()).await.unwrap();
    c.execute_statement(&format!("INSERT INTO {t} VALUES (1, 1.5, 7), (2, 2.5, 7)"), &[], tok()).await.unwrap();
    let mut failures = Vec::new();

    // (SET 과 WHERE, 값, 조건에 맞은 행 수, 바뀐 행 수)
    let cases = [("n = ? WHERE id = ?", ["1.504", "1"], 1, 0), ("n = ? WHERE id = ?", ["1.5", "99"], 0, 0), ("n = ? WHERE g = ?", ["2.5", "7"], 2, 1)];
    for (sql, values, matched, changed) in &cases {
        let bound = format!("UPDATE {t} SET {sql};");
        let params: Vec<BoundValue> = values.iter().map(|v| BoundValue { name: String::new(), value: DataValue::Text(v.to_string()) }).collect();
        let literal = values.iter().fold(bound.clone(), |s, v| s.replacen('?', v, 1));
        for (sql, params) in [(&bound, &params[..]), (&literal, &[][..])] {
            c.begin_transaction().await.unwrap();
            let n = c.execute_statement(sql, params, tok()).await.unwrap();
            c.rollback().await.unwrap();
            if n != *matched {
                failures.push(format!("{sql}: {n} (expected {matched})"));
            }
            // 수동 커밋 세션의 적용
            let sessions = TxSessions::new();
            let session = sessions.open(&factory, "tab", DatabaseKind::Mysql, &url).await.unwrap();
            let mut s = session.lock().await;
            let out = s.apply_bound(vec![(sql.clone(), params.to_vec())], &tok(), &|_| {}).await;
            if out.error.is_none() != (*matched == 1) || out.statements[0].1 != *matched {
                failures.push(format!("session {sql}: {:?} {:?}", out.statements, out.error));
            }
            s.rollback().await.unwrap();
        }
        c.begin_transaction().await.unwrap();
        let n = c.execute_query(&literal, &[], tok()).await.unwrap().affected_rows;
        c.rollback().await.unwrap();
        if n != *changed {
            failures.push(format!("typed {literal}: {n} (expected {changed})"));
        }
    }
    c.execute_statement(&format!("DROP TABLE {t}"), &[], tok()).await.unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
