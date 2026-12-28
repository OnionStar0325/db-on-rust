//! 저장된 접속의 비밀번호를 브라우저로 보내지 않는다.
//!
//! - 접속 목록/저장 응답의 `connection_url` 에서 비밀번호를 뺀다 (`public_profile`).
//! - 브라우저는 그 URL 을 그대로 요청에 담아 보낸다. 서버는 요청 본문의 `connection_url` 이 비밀번호 없는 URL 이고
//!   저장된 접속의 (비밀번호를 뺀) URL 과 같으면 저장된 비밀번호를 붙여 쓴다 (`resolve_connection_urls` 미들웨어).
//!   비밀번호가 들어 있는 URL(새 접속 입력, 접속 테스트)은 그대로 쓴다.

use crate::store::split_secret;
use crate::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header::CONTENT_TYPE, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use db_core::ConnectionProfile;

/// 미들웨어가 본문을 읽는 최대 크기 (접속 정보를 담는 요청은 작다. 큰 요청은 아래 경로에서 제외)
const MAX_BODY: usize = 64 * 1024 * 1024;

/// 비밀번호를 빼지 않는 경로: 파일 내보내기(본문이 큼), 접속 가져오기(파일에 적힌 그대로 저장)
const SKIP_PATHS: &[&str] = &["/api/export/save-file", "/api/export/xlsx", "/api/connections/import"];

/// 브라우저로 보내는 접속 정보: URL 에서 비밀번호를 뺀다
pub fn public_profile(p: &ConnectionProfile) -> ConnectionProfile {
    let mut out = p.clone();
    let (stripped, secret) = split_secret(&p.connection_url);
    out.connection_url = stripped;
    // 비밀번호를 저장하지 않는 접속인데 이번 실행에서 아직 입력받지 않았으면 접속 전에 입력 창을 띄운다
    out.has_password = p.save_password && secret.as_deref().is_some_and(|s| !s.is_empty());
    out.login_required = !p.save_password && secret.is_none() && crate::store::needs_secret(&p.connection_url);
    out
}

/// 비밀번호 없는 URL 이 저장된 접속의 것이면 저장된 비밀번호가 든 URL 을 돌려준다
pub fn resolve_url(state: &AppState, url: &str) -> Option<String> {
    let (stripped, secret) = split_secret(url);
    if secret.is_some() {
        return None; // 비밀번호를 직접 넣은 URL 은 그대로 쓴다
    }
    let profiles = state.profiles.lock().unwrap();
    profiles
        .iter()
        .find(|p| {
            let (s, has) = split_secret(&p.connection_url);
            has.is_some() && s == stripped
        })
        .map(|p| p.connection_url.clone())
}

/// JSON 안의 모든 `connection_url` 문자열을 풀어 쓴다. 바꾼 것이 있으면 true
fn resolve_in(state: &AppState, v: &mut serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(map) => {
            let mut changed = false;
            for (k, val) in map.iter_mut() {
                if k == "connection_url" {
                    if let serde_json::Value::String(s) = val {
                        if let Some(full) = resolve_url(state, s) {
                            *s = full;
                            changed = true;
                        }
                    }
                } else {
                    changed |= resolve_in(state, val);
                }
            }
            changed
        }
        serde_json::Value::Array(items) => items.iter_mut().fold(false, |acc, x| resolve_in(state, x) | acc),
        _ => false,
    }
}

/// 요청 본문(JSON)의 `connection_url` 에 저장된 비밀번호를 붙인다. 모든 API 핸들러 앞에서 한 번에 처리한다
pub async fn resolve_connection_urls(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let is_json = req.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("application/json"));
    let path = req.uri().path();
    if !matches!(*req.method(), Method::POST | Method::PUT) || !is_json || SKIP_PATHS.contains(&path) {
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, MAX_BODY).await {
        Ok(b) => b,
        Err(e) => return (axum::http::StatusCode::PAYLOAD_TOO_LARGE, e.to_string()).into_response(),
    };
    // 접속 URL 이 없는 요청은 그대로 넘긴다 (JSON 해석을 피함)
    let body = if bytes.windows(b"connection_url".len()).any(|w| w == b"connection_url") {
        match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(mut v) => {
                if resolve_in(&state, &mut v) {
                    Body::from(serde_json::to_vec(&v).unwrap_or_else(|_| bytes.to_vec()))
                } else {
                    Body::from(bytes)
                }
            }
            Err(_) => Body::from(bytes),
        }
    } else {
        Body::from(bytes)
    };
    next.run(Request::from_parts(parts, body)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_profile_hides_password() {
        let p = ConnectionProfile {
            id: "a".into(),
            name: "pg".into(),
            environment: db_core::EnvironmentTheme::preset(db_core::EnvironmentLevel::Local),
            connection_url: "postgres://u:s%40cret@h:5432/db".into(),
            read_only: false,
            secret_missing: false,
            group: None,
            shared_cache: None,
            cache_schemas: vec![],
            pool_max: None,
            pool_idle_secs: None,
            manual_commit: false,
            warn_nolock: false,
            save_password: true,
            login_required: false,
            has_password: false,
        };
        let out = public_profile(&p);
        assert_eq!(out.connection_url, "postgres://u@h:5432/db");
        assert!(out.has_password);
        // 입력받아 메모리에만 있는 비밀번호는 저장된 것이 아니다
        assert!(!public_profile(&ConnectionProfile { save_password: false, ..p }).has_password);
        assert!(!serde_json::to_string(&out).unwrap().contains("s%40cret"));
    }
}
