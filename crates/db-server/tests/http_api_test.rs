//! HTTP API 동작을 라우터 단위로 확인한다 (서버를 띄우지 않고 요청을 직접 넣는다). SQLite 임시 파일만 쓴다.
//!
//! - 읽기 전용 접속: 조회는 되고 변경 문장은 거부
//! - 그리드 Apply: 커밋 / 0행이면 롤백 / 취소하면 롤백
//! - 쿼리 실행 취소 (/api/query/cancel)
//! - 원격 허용 모드의 토큰 검사
//! - 접속 목록에 비밀번호를 보내지 않음

use axum::body::Body;
use axum::http::{Request, StatusCode};
use db_server::store::MemorySecretStore;
use db_server::{build_app, ServerConfig};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tower::ServiceExt;

const PORT: u16 = 18999;

fn data_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("dbtool-http-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sqlite_url(dir: &std::path::Path) -> String {
    format!("sqlite://{}", dir.join("t.db").to_string_lossy().replace('\\', "/"))
}

async fn app(tag: &str) -> (axum::Router, std::path::PathBuf) {
    let dir = data_dir(tag);
    (build_app(ServerConfig::loopback(PORT, dir.clone())).await, dir)
}

async fn call(app: &axum::Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path).header("host", format!("127.0.0.1:{PORT}"));
    let body = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&b).unwrap())
        }
        None => Body::empty(),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn exec(app: &axum::Router, url: &str, sql: &str) -> Value {
    let (_, v) = call(app, "POST", "/api/query/execute", Some(json!({ "targets": [{ "id": "c", "kind": "sqlite", "connection_url": url, "sql": sql }] }))).await;
    v["outcomes"][0].clone()
}

fn diff(table: &str, id: i64, from: &str, to: &str) -> Value {
    json!({
        "table_name": table, "schema_name": null, "action": "Update",
        "primary_keys": { "id": { "type": "Int", "value": id } },
        "changed_cells": [{ "column_name": "name", "original_value": { "type": "Text", "value": from }, "new_value": { "type": "Text", "value": to } }],
        "insert_values": {}
    })
}

#[tokio::test]
async fn read_only_connection_allows_queries_and_rejects_writes() {
    let (app, dir) = app("ro").await;
    let url = sqlite_url(&dir);
    assert_eq!(exec(&app, &url, "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)").await["success"], true);
    let (s, _) = call(&app, "POST", "/api/connections", Some(json!({ "name": "ro", "level": "local", "connection_url": url, "read_only": true }))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(exec(&app, &url, "SELECT * FROM t").await["success"], true);
    let w = exec(&app, &url, "DELETE FROM t").await;
    assert_eq!(w["success"], false);
    assert!(w["error"].as_str().unwrap().contains("read-only"), "{w}");
    let wc = exec(&app, &url, "WITH x AS (SELECT 1) DELETE FROM t").await;
    assert_eq!(wc["success"], false, "CTE write is blocked too");
}

#[tokio::test]
async fn grid_apply_commits_and_rolls_back_on_mismatch() {
    let (app, dir) = app("apply").await;
    let url = sqlite_url(&dir);
    exec(&app, &url, "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)").await;
    exec(&app, &url, "INSERT INTO t VALUES (1, 'a'), (2, 'b')").await;

    let (_, ok) = call(&app, "POST", "/api/grid/apply", Some(json!({ "kind": "sqlite", "connection_url": url, "diffs": [diff("t", 1, "a", "A")] }))).await;
    assert_eq!(ok["committed"], true, "{ok}");

    // 두 번째 diff 는 없는 행(0행 반영)이라 첫 번째 변경까지 롤백된다
    let (_, bad) = call(
        &app,
        "POST",
        "/api/grid/apply",
        Some(json!({ "kind": "sqlite", "connection_url": url, "diffs": [diff("t", 2, "b", "B"), diff("t", 99, "x", "y")] })),
    )
    .await;
    assert_eq!(bad["committed"], false);
    assert!(bad["error"].as_str().unwrap().contains("Rolled back"), "{bad}");
    let rows = exec(&app, &url, "SELECT name FROM t ORDER BY id").await;
    let names: Vec<&str> = rows["data"]["rows"].as_array().unwrap().iter().map(|r| r["values"][0]["value"].as_str().unwrap()).collect();
    assert_eq!(names, ["A", "b"]);
}

#[tokio::test]
async fn grid_apply_cancel_rolls_back() {
    let (app, dir) = app("apply-cancel").await;
    let url = sqlite_url(&dir);
    exec(&app, &url, "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)").await;
    exec(&app, &url, "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 6000) INSERT INTO t SELECT n, 'v' FROM c").await;
    let diffs: Vec<Value> = (1..=6000).map(|i| diff("t", i, "v", "w")).collect();

    let a2 = app.clone();
    let u2 = url.clone();
    let run = tokio::spawn(async move {
        call(&a2, "POST", "/api/grid/apply", Some(json!({ "kind": "sqlite", "connection_url": u2, "diffs": diffs, "apply_id": "ap1" }))).await
    });
    // Apply 가 시작되어 취소 목록에 등록될 때까지 취소를 반복해서 보낸다 (시간에 기대지 않도록)
    while !run.is_finished() {
        let (s, _) = call(&app, "POST", "/api/grid/apply/cancel", Some(json!({ "apply_id": "ap1" }))).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (_, out) = run.await.unwrap();
    assert_eq!(out["committed"], false, "{}", out["error"]);
    assert!(out["error"].as_str().unwrap().starts_with("Cancelled by user"), "{}", out["error"]);
    let changed = exec(&app, &url, "SELECT COUNT(*) FROM t WHERE name = 'w'").await;
    assert_eq!(changed["data"]["rows"][0]["values"][0]["value"], 0, "nothing committed");
}

#[tokio::test]
async fn query_cancel_stops_a_running_statement() {
    let (app, dir) = app("query-cancel").await;
    let url = sqlite_url(&dir);
    let a2 = app.clone();
    let u2 = url.clone();
    let start = Instant::now();
    let run = tokio::spawn(async move {
        call(
            &a2,
            "POST",
            "/api/query/execute",
            Some(json!({ "run_id": "r1", "targets": [{ "id": "c", "kind": "sqlite", "connection_url": u2,
                "sql": "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT COUNT(*) FROM (SELECT x FROM c LIMIT 3000000000)" }] })),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    call(&app, "POST", "/api/query/cancel", Some(json!({ "run_id": "r1" }))).await;
    let (_, v) = run.await.unwrap();
    assert_eq!(v["outcomes"][0]["error"], "Cancelled by user");
    assert!(start.elapsed() < Duration::from_secs(10));
    // 다음 실행은 정상
    assert_eq!(exec(&app, &url, "SELECT 1").await["success"], true);
}

/// 수동 커밋 탭: 취소가 앞선 변경까지 롤백했으면 그렇다고 알리고, 커밋 버튼, 직접 쓴 COMMIT, 자동 커밋으로 전환을 성공이라고 하지 않는다
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_after_a_lost_transaction_is_not_a_success() {
    let (app, dir) = app("lost").await;
    let url = sqlite_url(&dir);
    exec(&app, &url, "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)").await;
    exec(&app, &url, "INSERT INTO t VALUES (1, 'a')").await;
    let run = |sql: &str, timeout: Option<u32>| {
        json!({ "tx_session": "tab", "fetch_size": 100, "timeout_secs": timeout, "targets": [{ "id": "c", "kind": "sqlite", "connection_url": url, "sql": sql }] })
    };
    let slow = "UPDATE t SET name = 'z' WHERE (WITH RECURSIVE g(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM g) SELECT count(*) FROM g) > 0";
    for end in ["button", "typed", "to-auto"] {
        let (_, v) = call(&app, "POST", "/api/query/execute", Some(run("UPDATE t SET name = 'b'", None))).await;
        assert_eq!(v["outcomes"][0]["tx_pending"], true, "{v}");
        let (_, v) = call(&app, "POST", "/api/query/execute", Some(run(slow, Some(1)))).await;
        let o = &v["outcomes"][0];
        let e = o["error"].as_str().unwrap();
        assert!(e.starts_with("Query timed out after 1 s") && e.contains("all uncommitted changes"), "{e}");
        assert_eq!(o["tx_pending"], false, "{o}");
        assert_ne!(o["tx_reset"], true, "the session stays open: {o}");
        let v = match end {
            "typed" => call(&app, "POST", "/api/query/execute", Some(run("COMMIT", None))).await.1["outcomes"][0].clone(),
            "button" => call(&app, "POST", "/api/tx/commit", Some(json!({ "session_id": "tab" }))).await.1,
            _ => call(&app, "POST", "/api/tx/close", Some(json!({ "session_id": "tab", "commit": true }))).await.1,
        };
        assert!(v["error"].as_str().is_some_and(|e| e.starts_with("Nothing was committed")), "{end}: {v}");
        let r = exec(&app, &url, "SELECT name FROM t").await;
        assert_eq!(r["data"]["rows"][0]["values"][0]["value"], "a", "{end}: {r}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn query_timeout_cancels_and_reports() {
    let (app, dir) = app("timeout").await;
    let url = sqlite_url(&dir);
    let (_, v) = call(
        &app,
        "POST",
        "/api/query/execute",
        Some(json!({ "timeout_secs": 1, "targets": [{ "id": "c", "kind": "sqlite", "connection_url": url,
            "sql": "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT COUNT(*) FROM (SELECT x FROM c LIMIT 3000000000)" }] })),
    )
    .await;
    assert!(v["outcomes"][0]["error"].as_str().unwrap().starts_with("Query timed out after 1 s"), "{v}");
}

#[tokio::test]
async fn remote_mode_requires_the_access_token() {
    let dir = data_dir("token");
    let mut cfg = ServerConfig::loopback(PORT, dir);
    cfg.allowed_hosts.clear();
    cfg.access_token = Some("0123456789abcdef0123456789abcdef".into());
    let app = build_app(cfg).await;
    let req = |h: Option<&str>| {
        let mut r = Request::builder().uri("/api/connections");
        if let Some(t) = h {
            r = r.header("x-dbtool-token", t);
        }
        r.body(Body::empty()).unwrap()
    };
    assert_eq!(app.clone().oneshot(req(None)).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(app.clone().oneshot(req(Some("wrong"))).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(app.clone().oneshot(req(Some("0123456789abcdef0123456789abcdef"))).await.unwrap().status(), StatusCode::OK);
    // 토큰이 든 주소로 열면 쿠키를 심고 토큰 없는 주소로 보낸다
    let res = app.clone().oneshot(Request::builder().uri("/?token=0123456789abcdef0123456789abcdef").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert!(res.headers()["set-cookie"].to_str().unwrap().contains("HttpOnly"));
    assert_eq!(res.headers()["location"], "/");
}

#[tokio::test]
async fn connection_list_never_contains_passwords() {
    let (app, _dir) = app("secret").await;
    let (_, created) = call(
        &app,
        "POST",
        "/api/connections",
        Some(json!({ "name": "pg", "level": "production", "connection_url": "postgres://u:s3cr3t%21@db.example:5432/app" })),
    )
    .await;
    assert_eq!(created["connection_url"], "postgres://u@db.example:5432/app");
    let (_, list) = call(&app, "GET", "/api/connections", None).await;
    assert!(!list.to_string().contains("s3cr3t"));
}

#[tokio::test]
async fn connected_list_shows_connections_with_open_db_connections() {
    let (app, dir) = app("connected").await;
    let url = sqlite_url(&dir);
    let (_, created) = call(&app, "POST", "/api/connections", Some(json!({ "name": "lite", "level": "local", "connection_url": url }))).await;
    let id = created["id"].as_str().unwrap().to_string();
    let (_, before) = call(&app, "GET", "/api/pool/connected", None).await;
    assert!(!before.as_array().unwrap().iter().any(|v| v == &json!(id)), "not connected before the first query: {before}");
    assert_eq!(exec(&app, &url, "SELECT 1").await["success"], true);
    let (_, after) = call(&app, "GET", "/api/pool/connected", None).await;
    assert!(after.as_array().unwrap().iter().any(|v| v == &json!(id)), "pooled connection stays open after a query: {after}");
    call(&app, "POST", "/api/pool/disconnect", Some(json!({ "connection_url": url }))).await;
    let (_, gone) = call(&app, "GET", "/api/pool/connected", None).await;
    assert!(!gone.as_array().unwrap().iter().any(|v| v == &json!(id)), "disconnected: {gone}");
}

/// 비밀번호(키)를 저장하지 않는 접속: 입력 전에는 login_required, 틀린 키는 400, 맞는 키로 로그인하면 이번 실행 동안 그 접속으로 실행된다
#[tokio::test]
async fn unsaved_key_requires_login_and_is_kept_in_memory() {
    let (app, dir) = app("login").await;
    let db = dir.join("enc.db");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../db-drivers/tests/fixtures/sqlcipher/sqlcipher4-default.db"),
        &db,
    )
    .unwrap();
    let url = format!("sqlite://{}?cipher=sqlcipher", db.to_string_lossy().replace('\\', "/"));
    let (status, created) = call(
        &app,
        "POST",
        "/api/connections",
        Some(json!({ "name": "enc", "level": "local", "connection_url": url, "save_password": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["login_required"], json!(true));
    assert_eq!(created["save_password"], json!(false));

    // 키 없이 실행하면 실패한다
    assert_eq!(exec(&app, &url, "SELECT count(*) FROM data").await["success"], json!(false));

    // 틀린 키: 400, 아직 입력 필요
    let (status, _) = call(&app, "POST", &format!("/api/connections/{id}/login"), Some(json!({ "password": "wrong" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // 맞는 키: 입력 필요 표시가 풀리고, 비밀번호 없는 URL 로 보낸 실행에 서버가 키를 붙인다
    let (status, logged) = call(&app, "POST", &format!("/api/connections/{id}/login"), Some(json!({ "password": "secret" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(logged["login_required"], json!(false));
    assert_eq!(logged["connection_url"], json!(url), "the key must not be sent back");
    let out = exec(&app, &url, "SELECT count(*) AS n FROM data").await;
    assert_eq!(out["success"], json!(true), "{out}");
    assert_eq!(out["data"]["rows"][0]["values"][0]["value"], json!(120));
    // 목록에도 키는 나가지 않는다
    let (_, list) = call(&app, "GET", "/api/connections", None).await;
    let me = list.as_array().unwrap().iter().find(|c| c["id"] == json!(id)).unwrap();
    assert_eq!(me["connection_url"], json!(url));
    assert_eq!(me["login_required"], json!(false));
}

/// 파일 저장을 켠 서버. 비밀번호는 메모리 저장소에 둔다
async fn saving_app(tag: &str) -> (axum::Router, std::sync::Arc<MemorySecretStore>) {
    let secrets = std::sync::Arc::new(MemorySecretStore::default());
    let mut cfg = ServerConfig::loopback(PORT, data_dir(tag));
    cfg.persist = true;
    cfg.secrets = Some(secrets.clone());
    (build_app(cfg).await, secrets)
}

/// 저장소를 넣지 않고 저장을 켜면 실제 OS 자격 증명 저장소를 열기 전에 멈춘다
#[tokio::test]
#[should_panic(expected = "OS credential store")]
async fn persisting_without_a_secret_store_fails_in_tests() {
    let mut cfg = ServerConfig::loopback(PORT, data_dir("os-store"));
    cfg.persist = true;
    let _ = build_app(cfg).await;
}

#[tokio::test]
async fn saved_passwords_go_to_the_configured_store() {
    let (app, secrets) = saving_app("secrets").await;
    let body = json!({ "name": "c", "level": "local", "connection_url": "postgres://u:hidden@db.example/app" });
    let (_, c) = call(&app, "POST", "/api/connections", Some(body)).await;
    assert!(c["id"].is_string(), "{c}");
    assert!(secrets.0.lock().unwrap().values().any(|v| v == "hidden"));
}

/// 에디터 탭 본문: 요청 본문 기본 한도(2MB)와 화면 상태 한도(8MB)를 넘는 탭도 저장하고 다시 읽는다
#[tokio::test]
async fn tab_bodies_are_saved_per_tab_beyond_default_limits() {
    let (app, _) = saving_app("tabs").await;
    let put = |id: &'static str, sql: String| {
        let app = app.clone();
        async move {
            let req = Request::builder()
                .method("PUT")
                .uri(format!("/api/tabs/{id}"))
                .header("host", format!("127.0.0.1:{PORT}"))
                .header("content-type", "text/plain;charset=UTF-8");
            app.oneshot(req.body(Body::from(sql)).unwrap()).await.unwrap().status()
        }
    };
    let big = "SELECT 1; -- 사원".repeat(600_000);
    assert!(big.len() > 9 * 1024 * 1024);
    assert_eq!(put("tab-big", big.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(put("tab-small", "SELECT 2".into()).await, StatusCode::NO_CONTENT);
    assert_eq!(put("evil.x", "x".into()).await, StatusCode::BAD_REQUEST);
    let (s, v) = call(&app, "POST", "/api/tabs/read", Some(json!({ "ids": ["tab-big", "tab-small", "tab-none"] }))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["tab-big"].as_str(), Some(big.as_str()));
    assert_eq!(v["tab-small"], "SELECT 2");
    assert!(v.get("tab-none").is_none());
    // 너무 큰 화면 상태 값은 성공으로 답하지 않는다
    let (s, _) = call(&app, "PUT", "/api/client-state", Some(json!({ "dbms.tabs.v1": big }))).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
}

/// 파일 저장이 꺼져 있으면 탭 본문을 저장했다고 답하지 않는다
#[tokio::test]
async fn tab_bodies_are_refused_without_persistence() {
    let (app, dir) = app("tabs-off").await;
    let req = Request::builder().method("PUT").uri("/api/tabs/tab-a").header("host", format!("127.0.0.1:{PORT}"));
    let res = app.clone().oneshot(req.body(Body::from("x")).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert!(!dir.join("tabs").exists());
}

// ---------------------------------------------------------------- 저장된 비밀번호 보기 / 비밀번호 포함 내보내기

const ACCOUNT_SECRET: &str = "p@ss:w/%+한";

/// 가짜 계정 확인기: 정해 둔 답을 차례로 돌려주고(없으면 거절) 확인 창을 띄운 횟수를 센다
#[derive(Debug, Default)]
struct FakeVerifier {
    answers: std::sync::Mutex<std::collections::VecDeque<Result<(), &'static str>>>,
    asked: std::sync::Mutex<Vec<String>>,
    delay: Duration,
}

impl db_server::account::AccountVerifier for FakeVerifier {
    fn verify(&self, message: &str, _timeout: Duration) -> Result<(), db_server::account::Denied> {
        self.asked.lock().unwrap().push(message.to_string());
        std::thread::sleep(self.delay);
        self.answers.lock().unwrap().pop_front().unwrap_or(Err("canceled")).map_err(db_server::account::Denied::new)
    }
}

impl FakeVerifier {
    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// 가짜 확인기를 넣은 서버와 비밀번호가 있는 접속 둘. 저장(persist)은 꺼서 OS 자격 증명 저장소를 건드리지 않는다
async fn account_app(
    tag: &str,
    delay: Duration,
    answers: &[Result<(), &'static str>],
    change: impl FnOnce(&mut ServerConfig),
) -> (axum::Router, std::sync::Arc<FakeVerifier>, String, String) {
    let verifier = std::sync::Arc::new(FakeVerifier { answers: std::sync::Mutex::new(answers.iter().copied().collect()), delay, ..Default::default() });
    let mut cfg = ServerConfig::loopback(PORT, data_dir(tag));
    cfg.desktop = true;
    cfg.account_verifier = Some(verifier.clone());
    change(&mut cfg);
    let app = build_app(cfg).await;
    let mut ids = Vec::new();
    for url in ["postgres://u:p%40ss%3Aw%2F%25%2B%ED%95%9C@db.example:5432/app", "mysql://u:second@db.example/app"] {
        let (_, c) = call(&app, "POST", "/api/connections", Some(json!({ "name": "c", "level": "local", "connection_url": url }))).await;
        ids.push(c["id"].as_str().unwrap_or_default().to_string());
    }
    let second = ids.pop().unwrap();
    (app, verifier, ids.pop().unwrap(), second)
}

async fn unlock(app: &axum::Router) -> (StatusCode, Value) {
    call(app, "POST", "/api/connections/unlock", Some(json!({ "lang": "ko" }))).await
}

async fn reveal(app: &axum::Router, id: &str, token: &str) -> (StatusCode, Value) {
    call(app, "POST", &format!("/api/connections/{id}/reveal-password"), Some(json!({ "token": token }))).await
}

#[tokio::test]
async fn saved_passwords_are_shown_only_after_the_account_is_confirmed() {
    let (app, verifier, a, b) = account_app("reveal", Duration::ZERO, &[Ok(()), Ok(())], |_| {}).await;
    let (_, info) = call(&app, "GET", "/api/connections/unlock", None).await;
    assert_eq!(info["available"], json!(true));
    let (_, list) = call(&app, "GET", "/api/connections", None).await;
    assert!(list.as_array().unwrap().iter().any(|c| c["id"] == json!(a) && c["has_password"] == json!(true)));

    // 토큰이 없거나 지어낸 토큰이면 확인 창도 띄우지 않고 거절
    for token in ["", "0123456789abcdef0123456789abcdef"] {
        assert_eq!(reveal(&app, &a, token).await, (StatusCode::UNAUTHORIZED, json!({ "code": "locked", "detail": "" })));
    }
    assert_eq!(verifier.asked(), 0);

    // 한 번 확인하면 다른 접속도 다시 묻지 않는다. 비밀번호는 디코딩한 원래 값
    let (_, unlocked) = unlock(&app).await;
    let token = unlocked["token"].as_str().unwrap().to_string();
    assert_eq!(reveal(&app, &a, &token).await.1["password"], json!(ACCOUNT_SECRET));
    assert_eq!(reveal(&app, &b, &token).await.1["password"], json!("second"));
    assert_eq!(verifier.asked(), 1);
    assert_eq!(call(&app, "POST", "/api/connections/unlock/keep", Some(json!({ "token": token }))).await.0, StatusCode::NO_CONTENT);

    // 보기만 하고 저장하면 (화면은 비밀번호 없는 URL 을 보낸다) 비밀번호가 그대로다
    let edited = json!({ "name": "renamed", "level": "local", "connection_url": "postgres://u@db.example:5432/app" });
    assert_eq!(call(&app, "PUT", &format!("/api/connections/{a}"), Some(edited)).await.1["has_password"], json!(true));
    assert_eq!(reveal(&app, &a, &token).await.1["password"], json!(ACCOUNT_SECRET));

    // 저장하지 않는 접속과 없는 접속
    let url = "postgres://u:memory@h/d";
    let (_, c) = call(&app, "POST", "/api/connections", Some(json!({ "name": "m", "level": "local", "connection_url": url, "save_password": false }))).await;
    assert_eq!(c["has_password"], json!(false));
    for id in [c["id"].as_str().unwrap(), "missing"] {
        assert_eq!(reveal(&app, id, &token).await, (StatusCode::NOT_FOUND, json!({ "code": "no_password", "detail": "" })));
    }

    // 창을 닫으면 토큰이 끝나고, 다시 보려면 다시 확인한다
    call(&app, "POST", "/api/connections/lock", Some(json!({ "token": token }))).await;
    assert_eq!(reveal(&app, &a, &token).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/api/connections/unlock/keep", Some(json!({ "token": token }))).await.0, StatusCode::UNAUTHORIZED);
    let (_, again) = unlock(&app).await;
    assert_ne!(again["token"], json!(token));
    assert_eq!(verifier.asked(), 2);
}

#[tokio::test]
async fn secret_responses_are_not_cached() {
    let (app, _, a, _) = account_app("reveal-cache", Duration::ZERO, &[Ok(())], |_| {}).await;
    let token = unlock(&app).await.1["token"].clone();
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/connections/{a}/reveal-password"))
        .header("host", format!("127.0.0.1:{PORT}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({ "token": token }).to_string()))
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!((res.status(), res.headers()["cache-control"].to_str().unwrap()), (StatusCode::OK, "no-store"));
}

#[tokio::test]
async fn every_refusal_of_the_account_prompt_is_a_refusal() {
    let codes = ["canceled", "failed", "timeout", "unavailable", "no_policy", "no_agent", "no_account_password"];
    let answers: Vec<_> = codes.iter().map(|c| Err(*c)).collect();
    let (app, _, _, _) = account_app("reveal-refuse", Duration::ZERO, &answers, |_| {}).await;
    for code in codes {
        assert_eq!(unlock(&app).await, (StatusCode::FORBIDDEN, json!({ "code": code, "detail": "" })));
    }
}

#[tokio::test]
async fn only_one_account_prompt_at_a_time() {
    let (app, verifier, _, _) = account_app("reveal-busy", Duration::from_millis(400), &[Ok(()), Ok(())], |_| {}).await;
    let (a, b) = tokio::join!(unlock(&app), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        unlock(&app).await
    });
    assert_eq!(a.0, StatusCode::OK);
    assert_eq!((b.0, b.1["code"].clone()), (StatusCode::CONFLICT, json!("busy")));
    assert_eq!(verifier.asked(), 1);
}

#[tokio::test]
async fn exports_with_passwords_confirm_the_account_every_time() {
    let ok = Ok(());
    let (app, verifier, _, _) = account_app("export", Duration::ZERO, &[ok, Err("canceled"), Err("failed")], |_| {}).await;
    let with = || Some(json!({ "include_passwords": true, "lang": "en" }));

    // 비밀번호를 뺀 내보내기는 묻지 않는다
    let (status, plain) = call(&app, "POST", "/api/connections/export", Some(json!({ "include_passwords": false }))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!plain.to_string().contains("second"));
    assert_eq!(verifier.asked(), 0);

    let (status, full) = call(&app, "POST", "/api/connections/export", with()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(full.to_string().contains("u:second@"));
    // 방금 확인했어도 다음 내보내기는 다시 묻고, 거절되면 두 경로 모두 내주지 않는다
    let (status, body) = call(&app, "POST", "/api/connections/export", with()).await;
    assert_eq!((status, body), (StatusCode::FORBIDDEN, json!({ "code": "canceled", "detail": "" })));
    let (status, body) = call(&app, "POST", "/api/connections/export-file", with()).await;
    assert_eq!((status, body), (StatusCode::FORBIDDEN, json!({ "code": "failed", "detail": "" })));
    assert_eq!(verifier.asked(), 3);
    // 보기용 토큰이 있어도 내보내기는 따로 확인한다 (답이 떨어진 가짜 확인기는 취소로 답한다)
    assert_eq!(call(&app, "POST", "/api/connections/export", with()).await.0, StatusCode::FORBIDDEN);
}

/// 웹판(로컬, 원격)은 확인기가 있어도 쓰지 않고 모두 거절한다
#[tokio::test]
async fn web_builds_refuse_passwords_without_asking() {
    for (tag, token) in [("web-local", None), ("web-remote", Some("tok"))] {
        let verifier = std::sync::Arc::new(FakeVerifier { answers: std::sync::Mutex::new([Ok(()); 9].into()), ..Default::default() });
        let mut cfg = ServerConfig::loopback(PORT, data_dir(tag));
        cfg.account_verifier = Some(verifier.clone());
        cfg.access_token = token.map(String::from);
        let app = build_app(cfg).await;
        let post = |path: &'static str, body: Value| {
            let app = app.clone();
            async move {
                let req = Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("host", format!("127.0.0.1:{PORT}"))
                    .header("x-dbtool-token", "tok")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap();
                let res = app.oneshot(req).await.unwrap();
                let status = res.status();
                (status, String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).to_string())
            }
        };
        let web = |r: &(StatusCode, String)| r.0 == StatusCode::FORBIDDEN && r.1.contains("\"web\"");
        assert!(web(&post("/api/connections/unlock", json!({})).await), "{tag}");
        assert!(web(&post("/api/connections/x/reveal-password", json!({ "token": "x" })).await), "{tag}");
        assert!(web(&post("/api/connections/export", json!({ "include_passwords": true })).await), "{tag}");
        assert_eq!(post("/api/connections/export-file", json!({ "include_passwords": true })).await.0, StatusCode::FORBIDDEN, "{tag}");
        assert_eq!(post("/api/connections/export", json!({ "include_passwords": false })).await.0, StatusCode::OK, "{tag}");
        assert_eq!(verifier.asked(), 0, "{tag}");
    }
}

/// SQLite 의 스키마 이름은 어디서나 SQL 에 쓸 수 있는 `main` 이다 (트리, 자동 완성, 정의 보기, 편집)
#[tokio::test]
async fn sqlite_schema_is_called_main_everywhere() {
    let (app, dir) = app("main-schema").await;
    let url = sqlite_url(&dir);
    exec(&app, &url, "CREATE TABLE t (id INTEGER PRIMARY KEY, name VARCHAR(20))").await;
    exec(&app, &url, "INSERT INTO t VALUES (1, 'a')").await;
    let post = |path: &'static str, extra: Value| {
        let mut body = json!({ "kind": "sqlite", "connection_url": url });
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let app = app.clone();
        async move { call(&app, "POST", path, Some(body)).await.1 }
    };

    assert_eq!(post("/api/cache/schemas", json!({})).await["schemas"], json!(["main"]));
    // 저장된 요청이 예전 이름으로 불러도 `main` 하나만 채운다
    post("/api/cache/refresh", json!({ "schemas": ["default"] })).await;
    let tree = post("/api/schema/tree", json!({})).await.to_string();
    assert!(tree.contains("\"main\"") && !tree.contains("\"default\""), "{tree}");

    let complete = |sql: &'static str| post("/api/autocomplete", json!({ "sql": sql, "offset": sql.chars().count() }));
    let items = complete("SELECT * FROM ").await;
    let find = |items: &Value, label: &str| items.as_array().unwrap().iter().find(|i| i["label"] == label).cloned();
    assert!(find(&items, "t").unwrap()["detail"].as_str().unwrap().contains("main"), "{items}");
    assert!(find(&items, "main").is_some() && find(&items, "default").is_none(), "{items}");
    assert!(find(&complete("SELECT * FROM main.").await, "t").is_some());
    assert!(find(&complete("SELECT * FROM main.t x WHERE x.").await, "name").is_some());

    let def = post("/api/schema/table-definition", json!({ "schema": "main", "name": "t" })).await.to_string();
    assert!(def.contains("VARCHAR(20)"), "{def}");

    let rows = exec(&app, &url, "SELECT * FROM main.t").await;
    let types: Vec<&str> = rows["data"]["columns"].as_array().unwrap().iter().map(|c| c["raw_type_name"].as_str().unwrap()).collect();
    assert_eq!(types, ["INTEGER", "VARCHAR(20)"]);
    let mut d = diff("t", 1, "a", "007");
    d["schema_name"] = json!("main");
    let ok = post("/api/grid/apply", json!({ "diffs": [d] })).await;
    assert_eq!(ok["committed"], true, "{ok}");
    let row = exec(&app, &url, "SELECT name FROM t").await;
    assert_eq!(row["data"]["rows"][0]["values"][0], json!({ "type": "Text", "value": "007" }));
}

/// 2^53 을 넘는 정수가 조회·편집·저장에서 바뀌지 않는다. 특히 키가 이웃 값과 섞여 다른 행을 고치면 안 된다
#[tokio::test]
async fn big_integers_keep_every_digit() {
    const VALUES: [i64; 8] =
        [(1 << 53) - 1, 1 << 53, (1 << 53) + 1, (1 << 53) + 2, -(1 << 53) - 1, i64::MIN, i64::MAX - 1, i64::MAX];
    let (app, dir) = app("bigint").await;
    // 저장한 접속의 키(비밀번호)를 서버가 붙이는 요청은 본문을 다시 쓴다: 그 경로에서도 값이 같아야 한다
    let db = dir.join("enc.db");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../db-drivers/tests/fixtures/sqlcipher/sqlcipher4-default.db"),
        &db,
    )
    .unwrap();
    let enc = format!("sqlite://{}?cipher=sqlcipher", db.to_string_lossy().replace('\\', "/"));
    let profile = json!({ "name": "enc", "level": "local", "connection_url": enc, "save_password": false });
    let id = call(&app, "POST", "/api/connections", Some(profile)).await.1["id"].as_str().unwrap().to_string();
    let (status, _) = call(&app, "POST", &format!("/api/connections/{id}/login"), Some(json!({ "password": "secret" }))).await;
    assert_eq!(status, StatusCode::OK);

    for url in [sqlite_url(&dir), enc] {
        let made = exec(&app, &url, "CREATE TABLE big (id INTEGER PRIMARY KEY, name TEXT, v INTEGER, f REAL)").await;
        assert_eq!(made["success"], true, "{made}");
        for reuse in [false, true] {
            exec(&app, &url, "DELETE FROM big").await;
            for v in VALUES {
                exec(&app, &url, &format!("INSERT INTO big VALUES ({v}, 'a', NULL, 0.1)")).await;
            }
            for v in VALUES {
                let rows = exec(&app, &url, &format!("SELECT id, v FROM big WHERE id = {v}")).await["data"]["rows"].clone();
                assert_eq!(rows.to_string(), format!(r#"[{{"values":[{{"type":"Int","value":{v}}},{{"type":"Null"}}]}}]"#));
                // 1 ULP 만 달라도 다른 값이다
                let float = f64::from_bits(0x3fd3_3333_3333_3334 + (v as u64 & 7));
                let mut d = diff("big", v, "a", &format!("n{v}"));
                d["changed_cells"].as_array_mut().unwrap().extend([
                    json!({ "column_name": "v", "original_value": { "type": "Null" }, "new_value": { "type": "Int", "value": v } }),
                    json!({ "column_name": "f", "original_value": { "type": "Null" }, "new_value": { "type": "Float", "value": float } }),
                ]);
                let body = json!({ "kind": "sqlite", "connection_url": url, "diffs": [d], "reuse_statements": reuse });
                let done = call(&app, "POST", "/api/grid/apply", Some(body)).await.1;
                assert_eq!(done["committed"], true, "{done}");
                assert!(done["statements"][0]["sql"].as_str().unwrap().contains(&v.to_string()), "{done}");
                let row = exec(&app, &url, &format!("SELECT f, name FROM big WHERE id = {v}")).await["data"]["rows"][0].clone();
                assert_eq!(row["values"][0]["value"].as_f64().unwrap().to_bits(), float.to_bits());
                assert_eq!(row["values"][1]["value"], format!("n{v}"));
            }
            // 모든 행이 자기 값만 받았다
            let same = exec(&app, &url, "SELECT count(*) FROM big WHERE v = id AND name = 'n' || id").await;
            assert_eq!(same["data"]["rows"][0]["values"][0]["value"], json!(VALUES.len()));
            // 삭제도 그 행만
            let mut gone = diff("big", (1 << 53) + 1, "", "");
            gone["action"] = json!("Delete");
            gone["changed_cells"] = json!([]);
            let body = json!({ "kind": "sqlite", "connection_url": url, "diffs": [gone], "reuse_statements": reuse });
            assert_eq!(call(&app, "POST", "/api/grid/apply", Some(body)).await.1["committed"], true);
            let left = exec(&app, &url, "SELECT count(*), sum(id = 9007199254740993) FROM big").await["data"]["rows"][0]["values"].clone();
            assert_eq!((&left[0]["value"], &left[1]["value"]), (&json!(VALUES.len() - 1), &json!(0)));
        }
    }
}

/// 함수 자료: 화면이 DBMS 별로 받는다. 접속이 없으면(custom) 이름만, 모르는 종류는 오류
#[tokio::test]
async fn builtin_function_data_is_served() {
    let (app, _) = app("builtins").await;
    for (kind, name) in [("oracle", "NVL"), ("mssql", "GETDATE"), ("mysql", "DATE_FORMAT"), ("postgres", "GENERATE_SERIES"), ("sqlite", "STRFTIME")] {
        let (s, v) = call(&app, "GET", &format!("/api/builtins/{kind}"), None).await;
        assert_eq!((s, &v["db"]), (StatusCode::OK, &json!(kind)));
        let f = v["functions"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap();
        assert!(f["forms"][0].is_string() && f["en"].is_string() && f["ko"].is_string(), "{f}");
    }
    let (s, v) = call(&app, "GET", "/api/builtins/custom", None).await;
    assert!(s == StatusCode::OK && v["functions"].as_array().unwrap().len() > 1000);
    assert_eq!(call(&app, "GET", "/api/builtins/nope", None).await.0, StatusCode::BAD_REQUEST);
}

/// 포맷팅은 문장을 실행할 DB 에 MySQL 이나 SQL Server 가 있을 때만 이름의 대소문자를 그대로 둔다
#[tokio::test]
async fn format_keeps_names_for_mysql_and_mssql_targets() {
    let (app, dir) = app("format").await;
    let sql = "select Id from Users where Kind = q'[It's]'";
    let kept = "SELECT Id\n  FROM Users\n WHERE Kind = 1";
    let upper = "SELECT ID\n  FROM USERS\n WHERE KIND = 1";
    for mode in ["layout", "ast"] {
        for (request, want) in [
            (json!({ "kind": "mysql" }), kept),
            (json!({ "kind": "mssql" }), kept),
            (json!({ "kind": "oracle" }), upper),
            (json!({ "kind": "postgres", "targets": ["postgres"] }), upper),
            (json!({ "kind": "sqlite" }), upper),
            (json!({}), upper),
            (json!({ "targets": [] }), upper),
            // 멀티 DB 탭
            (json!({ "kind": "oracle", "targets": ["oracle", "mysql"] }), kept),
            // 접속이 없는 탭: 등록된 접속
            (json!({ "targets": ["postgres", "mssql"] }), kept),
        ] {
            let mut body = request.clone();
            body["mode"] = json!(mode);
            body["sql"] = json!("select Id from Users where Kind = 1");
            let (status, v) = call(&app, "POST", "/api/query/format", Some(body)).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(v["formatted"], want, "{mode} {request}");
        }
        // Oracle 의 q 따옴표는 대상이 섞여도 하나의 문자열이다
        let (_, v) = call(&app, "POST", "/api/query/format", Some(json!({ "sql": sql, "kind": "oracle", "targets": ["oracle", "mysql"], "mode": mode }))).await;
        assert_eq!(v["formatted"], "SELECT Id\n  FROM Users\n WHERE Kind = q'[It's]'");
        // `GO`, Oracle 의 `/` 는 자기 줄에 남고, 끝나지 않은 문장도 지워지지 않는다
        for (kind, sql, want) in [
            ("mssql", "select Id from T\nGO\nselect 1", "SELECT Id\n  FROM T\nGO\n\nSELECT 1"),
            ("oracle", "select id from t\n/\nselect 1 from t", "SELECT ID\n  FROM T\n/\n\nSELECT 1\n  FROM T"),
            ("sqlite", "with", "WITH"),
        ] {
            let (_, v) = call(&app, "POST", "/api/query/format", Some(json!({ "sql": sql, "kind": kind, "mode": mode }))).await;
            assert_eq!(v["formatted"], want, "{mode} {kind}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
