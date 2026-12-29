//! MySQL 실서버 테스트: 그리드 변경의 행 수와 바인드 값의 형식.
//!  - 그리드 변경은 조건에 맞은 행을 세고, 사용자가 실행한 문장은 MySQL 이 알려 주는 수(바뀐 행)를 그대로 보여 준다
//!  - 저장된 값으로 반올림되는 값을 써도 행을 찾은 것이다 (1). 행이 없으면 0 이고 되돌린다
//!  - 두 행에 맞는 변경은 한 행만 바뀌어도 되돌린다
//!  - Apply 사이에 테이블을 다시 만들거나 컬럼 형식을 바꿔도(다른 연결, 같은 탭) 새 형식으로 저장하고 찾는다. 준비한 문장은 Apply 뒤에 닫는다
//!  - Apply 를 시작하는 순간에 다른 연결이 형식을 바꿔도 옛 형식으로 저장하지 않는다
//!  - 짧은 십진수(실수로 바인드)와 긴 십진수(글자로 바인드)를 같은 문장으로 보내도 긴 값이 반올림되지 않는다
//!
//! 접속 정보는 환경변수로만 받는다. 없으면 건너뛴다: DB_TEST_KIND=mysql, DB_TEST_URL=mysql://...
//! 실행: cargo test -p db-drivers --test mysql_grid_change_live_test -- --nocapture

use db_core::{BoundValue, DataValue, DatabaseKind, DbConnection};
use db_drivers::{DriverFactory, QueryTarget, TxSessions};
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

fn text(v: &str) -> BoundValue {
    BoundValue { name: String::new(), value: DataValue::Text(v.into()) }
}

async fn run(c: &mut Box<dyn DbConnection>, sql: &str) {
    c.execute_statement(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
}

/// 세션의 Com_stmt_prepare, Com_stmt_close
async fn prepared_and_closed(c: &mut Box<dyn DbConnection>) -> Vec<i64> {
    let sql = "SHOW SESSION STATUS WHERE Variable_name IN ('Com_stmt_prepare', 'Com_stmt_close')";
    let mut rows = c.execute_query(sql, &[], CancellationToken::new()).await.unwrap().rows;
    rows.sort_by_key(|r| format!("{:?}", r.values[0]) != "Text(\"Com_stmt_prepare\")");
    rows.iter().map(|r| match &r.values[1] { DataValue::Text(s) => s.parse().unwrap(), DataValue::Int(n) => *n, v => panic!("{v:?}") }).collect()
}

const TEXTS: [&str; 6] = ["007", "7", "1e3", " 7", "1234567890123456.780", "00012345678901234567890"];

#[tokio::test]
async fn changed_column_types_are_used() {
    let Some(url) = mysql_url() else { return };
    let tok = CancellationToken::new;
    let factory = DriverFactory::new();
    let driver = factory.get_driver(DatabaseKind::Mysql).unwrap();
    let (mut c, mut other) = (driver.connect(&url).await.unwrap(), driver.connect(&url).await.unwrap());
    let t = format!("orcatest_retype_{}", std::process::id());
    let create = |ty: &str| [format!("DROP TABLE IF EXISTS {t}"), format!("CREATE TABLE {t} (id INT PRIMARY KEY, v {ty}, k {ty}, x INT)")];
    let store = format!("UPDATE {t} SET v = ? WHERE id = ?;");
    let find = format!("UPDATE {t} SET x = ? WHERE k = ?;");
    let insert = format!("INSERT INTO {t} (id, v) VALUES (?, ?);");
    let target = |sql: &str| QueryTarget { id: "t".into(), kind: DatabaseKind::Mysql, connection_url: url.clone(), sql: sql.into(), params: vec![], pre: vec![], pool: None };
    let mut failures = Vec::new();

    for (manual, change) in [(false, "recreate"), (false, "other"), (false, "own"), (true, "recreate"), (true, "other"), (true, "own"), (true, "open")] {
        for sql in create("DECIMAL(38,3)") {
            run(&mut other, &sql).await;
        }
        run(&mut other, &format!("INSERT INTO {t} (id, k) VALUES (1, 1), (2, 2)")).await;
        let sessions = TxSessions::new();
        let session = sessions.open(&factory, "tab", DatabaseKind::Mysql, &url).await.unwrap();
        let mut s = session.lock().await;
        // 숫자 컬럼에 같은 문장들을 먼저 쓴다
        let first = vec![(store.clone(), vec![text("5"), text("1")]), (find.clone(), vec![text("1"), text("1")]), (find.clone(), vec![text("1"), text("2")]), (insert.clone(), vec![text("90"), text("5")])];
        let second: Vec<_> = (0..TEXTS.len())
            .flat_map(|i| {
                let id = (i + 1).to_string();
                [(store.clone(), vec![text(TEXTS[i]), text(&id)]), (find.clone(), vec![text(&id), text(TEXTS[i])]), (insert.clone(), vec![text(&format!("10{id}")), text(TEXTS[i])])]
            })
            .collect();
        let retype = format!("ALTER TABLE {t} MODIFY v VARCHAR(40), MODIFY k VARCHAR(40)");
        let mut fill: Vec<String> = Vec::new();
        for (i, v) in TEXTS.iter().enumerate() {
            fill.push(format!("INSERT INTO {t} (id, k) VALUES ({}, '{v}')", i + 1));
        }
        for (n, stmts) in [first, second].into_iter().enumerate() {
            if n == 1 {
                match change {
                    "recreate" => {
                        for sql in create("VARCHAR(40)") {
                            run(&mut other, &sql).await;
                        }
                    }
                    "other" => run(&mut other, &retype).await,
                    // 같은 탭의 ALTER. 열린 트랜잭션은 서버가 커밋한다
                    _ if manual => drop(s.execute(&target(&retype), tok()).await.unwrap()),
                    _ => drop(c.execute_query(&retype, &[], tok()).await.unwrap()),
                }
                run(&mut other, &format!("DELETE FROM {t}")).await;
                for sql in &fill {
                    run(&mut other, sql).await;
                }
            }
            if manual {
                let out = s.apply_bound(stmts, &tok(), &|_| {}).await;
                if let Some(e) = out.error {
                    failures.push(format!("{change} manual, apply {n}: {e} {:?}", out.statements.last()));
                }
                if n == 1 || change != "open" {
                    s.commit().await.unwrap();
                }
            } else {
                let before = prepared_and_closed(&mut c).await;
                c.begin_transaction().await.unwrap();
                for (sql, params) in stmts {
                    let n = c.execute_statement(&sql, &params, tok()).await;
                    if !matches!(n, Ok(1)) {
                        failures.push(format!("{change} auto: {sql} {:?} -> {n:?}", params[1].value));
                    }
                }
                c.commit().await.unwrap();
                let after = prepared_and_closed(&mut c).await;
                if (after[0] - before[0], after[1] - before[1]) != (3, 3) {
                    failures.push(format!("{change} auto, apply {n}: prepared and closed {before:?} -> {after:?}"));
                }
            }
        }
        drop(s);
        let rows = other.execute_query(&format!("SELECT v, k, x FROM {t} WHERE id < 90 ORDER BY id"), &[], tok()).await.unwrap().rows;
        let inserted = other.execute_query(&format!("SELECT v FROM {t} WHERE id > 100 ORDER BY id"), &[], tok()).await.unwrap().rows;
        for (i, v) in TEXTS.iter().enumerate() {
            let want = vec![DataValue::Text(v.to_string()), DataValue::Text(v.to_string()), DataValue::Int(i as i64 + 1)];
            if rows[i].values != want || inserted.get(i).map(|r| &r.values[0]) != Some(&want[0]) {
                failures.push(format!("{change} manual={manual}: {v:?} -> {:?}, inserted {:?}", rows[i].values, inserted.get(i)));
            }
        }
    }
    run(&mut other, &format!("DROP TABLE {t}")).await;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// 다른 연결이 쉬지 않고 형식을 바꾸는 동안 Apply 한다. DECIMAL 이면 7.00, VARCHAR 이면 007 이어야 한다 (7 은 옛 형식을 거친 값)
#[tokio::test]
async fn a_type_changed_while_an_apply_starts_is_used() {
    let Some(url) = mysql_url() else { return };
    let tok = CancellationToken::new;
    let driver = DriverFactory::new().get_driver(DatabaseKind::Mysql).unwrap();
    let (mut c, mut other) = (driver.connect(&url).await.unwrap(), driver.connect(&url).await.unwrap());
    let t = format!("orcatest_race_{}", std::process::id());
    run(&mut other, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, v DECIMAL(18,2))")).await;
    run(&mut other, &format!("INSERT INTO {t} VALUES (1, 5)")).await;
    let stop = tok();
    let changes = tokio::spawn({
        let (stop, t) = (stop.clone(), t.clone());
        async move {
            while !stop.is_cancelled() {
                for ty in ["VARCHAR(40)", "DECIMAL(18,2)"] {
                    run(&mut other, &format!("ALTER TABLE {t} MODIFY v {ty}")).await;
                }
            }
            other
        }
    });
    let mut seen = std::collections::BTreeMap::new();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while std::time::Instant::now() < end {
        c.begin_transaction().await.unwrap();
        let n = c.execute_statement(&format!("UPDATE {t} SET v = ? WHERE id = ?;"), &[text("007"), text("1")], tok()).await;
        let v = c.execute_query(&format!("SELECT CONCAT(v, '') FROM {t}"), &[], tok()).await.unwrap().rows[0].values[0].clone();
        c.commit().await.unwrap();
        *seen.entry(format!("{n:?} {v:?}")).or_insert(0) += 1;
    }
    stop.cancel();
    let mut other = changes.await.unwrap();
    run(&mut other, &format!("DROP TABLE {t}")).await;
    println!("{seen:?}");
    assert_eq!(seen.into_keys().collect::<Vec<_>>(), ["Ok(1) Text(\"007\")", "Ok(1) Text(\"7.00\")"]);
}
