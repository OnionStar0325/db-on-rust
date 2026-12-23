//! HTTP API 동작을 라우터 단위로 확인한다 (서버를 띄우지 않고 요청을 직접 넣는다). SQLite 임시 파일만 쓴다.
//!
//! - 읽기 전용 접속: 조회는 되고 변경 문장은 거부
//! - 그리드 Apply: 커밋 / 0행이면 롤백 / 취소하면 롤백
//! - 쿼리 실행 취소 (/api/query/cancel)
//! - 원격 허용 모드의 토큰 검사
//! - 접속 목록에 비밀번호를 보내지 않음

use axum::body::Body;
use axum::http::{Request, StatusCode};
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

/// 에디터 탭 본문: 요청 본문 기본 한도(2MB)와 화면 상태 한도(8MB)를 넘는 탭도 저장하고 다시 읽는다
#[tokio::test]
async fn tab_bodies_are_saved_per_tab_beyond_default_limits() {
    let dir = data_dir("tabs");
    let mut cfg = ServerConfig::loopback(PORT, dir.clone());
    cfg.persist = true;
    let app = build_app(cfg).await;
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
