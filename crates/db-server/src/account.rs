//! 저장된 비밀번호를 평문으로 내주기 전에 OS 계정을 확인한다 (데스크톱 앱 전용).
//!
//! - 확인은 서버가 `AccountVerifier` 로 OS 확인 창을 띄워서 한다. 화면은 결과를 알려 줄 수 없고, 확인되면 받은 토큰만 쓴다.
//! - 접속 관리 창: `POST /api/connections/unlock` 으로 한 번 확인하면 토큰을 준다. 토큰이 있는 동안 `reveal-password` 로
//!   접속 하나의 비밀번호를 읽는다. 창을 닫으면 `POST /api/connections/lock` 으로 버린다. 닫았다는 요청이 오지 않는 경우
//!   (화면이 죽음 등)를 위해, 화면이 `unlock/keep` 으로 알리지 않으면 `TOKEN_IDLE` 뒤에 끝난다.
//! - 비밀번호 포함 내보내기: 토큰과 상관없이 내보낼 때마다 확인한다 (storage.rs).
//! - 웹판(로컬, 원격)은 화면 앞의 사람이 서버 계정의 주인인지 알 수 없으므로 모두 거절한다.

use crate::{store, AppState};
use axum::extract::{Json, Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// OS 확인 창을 기다리는 최대 시간
const VERIFY_TIMEOUT: Duration = Duration::from_secs(120);
/// 화면이 창이 열려 있다고 알리지 않은 토큰이 끝나는 시간 (화면은 1분마다 알린다)
const TOKEN_IDLE: Duration = Duration::from_secs(5 * 60);

/// 거절한 이유. `code` 로 화면이 안내 문구를 고른다. `detail` 에는 오류 번호 등만 넣는다 (암호는 넣지 않는다)
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Denied {
    pub code: &'static str,
    pub detail: String,
}

impl Denied {
    pub fn new(code: &'static str) -> Self {
        Self { code, detail: String::new() }
    }
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        let status = match self.code {
            "locked" => StatusCode::UNAUTHORIZED,
            "no_password" => StatusCode::NOT_FOUND,
            "busy" => StatusCode::CONFLICT,
            _ => StatusCode::FORBIDDEN,
        };
        (status, Json(self)).into_response()
    }
}

/// 현재 OS 사용자인지 확인하는 부품. 데스크톱 앱이 OS 의 확인 창으로 구현한다
pub trait AccountVerifier: Send + Sync + std::fmt::Debug {
    /// 확인 창을 띄우고 끝날 때까지 기다린다 (블로킹 스레드에서 부른다). 확인되었을 때만 Ok
    fn verify(&self, message: &str, timeout: Duration) -> Result<(), Denied>;
}

/// 무엇을 하려고 확인하는지 (확인 창의 설명)
#[derive(Clone, Copy)]
pub enum Purpose {
    Show,
    Export,
}

impl Purpose {
    fn message(self, lang: &str) -> &'static str {
        // macOS 는 이 문구를 "앱이 …하려고 합니다" 문장 안에 넣는다
        match (self, lang == "en", cfg!(target_os = "macos")) {
            (Purpose::Show, true, true) => "show saved database passwords",
            (Purpose::Export, true, true) => "export saved database passwords",
            (Purpose::Show, true, false) => "Confirm your account to show saved database passwords.",
            (Purpose::Export, true, false) => "Confirm your account to export saved database passwords.",
            (Purpose::Show, false, true) => "저장된 데이터베이스 비밀번호를 표시",
            (Purpose::Export, false, true) => "저장된 데이터베이스 비밀번호를 내보내기",
            (Purpose::Show, false, false) => "저장된 데이터베이스 비밀번호를 표시하려면 계정을 확인하세요.",
            (Purpose::Export, false, false) => "저장된 데이터베이스 비밀번호를 내보내려면 계정을 확인하세요.",
        }
    }
}

/// 계정 확인과 토큰을 관리한다
pub struct AccountGate {
    /// None 이면 확인할 수 없는 실행 방식(웹판): 모두 거절한다
    verifier: Option<Arc<dyn AccountVerifier>>,
    /// 확인 창은 한 번에 하나만
    busy: Arc<AtomicBool>,
    /// 토큰 → 마지막으로 쓰거나 알린 시각
    tokens: Mutex<HashMap<String, Instant>>,
    timeout: Duration,
    idle: Duration,
}

struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl AccountGate {
    pub fn new(verifier: Option<Arc<dyn AccountVerifier>>) -> Self {
        Self { verifier, busy: Arc::default(), tokens: Mutex::default(), timeout: VERIFY_TIMEOUT, idle: TOKEN_IDLE }
    }

    pub fn available(&self) -> bool {
        self.verifier.is_some()
    }

    /// OS 확인 창을 띄운다. 확인되었을 때만 Ok (취소, 실패, 오류, 시간 초과는 모두 거절)
    pub async fn verify(&self, purpose: Purpose, lang: &str) -> Result<(), Denied> {
        let verifier = self.verifier.clone().ok_or(Denied::new("web"))?;
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(Denied::new("busy"));
        }
        // 요청이 끊겨도 확인 창이 떠 있는 동안에는 새 창을 띄우지 않도록, 표시는 확인 스레드가 끝날 때 푼다
        let guard = BusyGuard(Arc::clone(&self.busy));
        let (message, timeout) = (purpose.message(lang), self.timeout);
        let task = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            verifier.verify(message, timeout)
        });
        // 확인기가 시간을 지키지 않아도 거절한다 (늦게 온 결과는 버린다)
        match tokio::time::timeout(timeout + Duration::from_secs(1), task).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Denied::new("unavailable")),
            Err(_) => Err(Denied::new("timeout")),
        }
    }

    fn live_tokens(&self) -> MutexGuard<'_, HashMap<String, Instant>> {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|_, used| used.elapsed() < self.idle);
        tokens
    }

    fn issue(&self) -> String {
        let token = crate::generate_access_token();
        self.live_tokens().insert(token.clone(), Instant::now());
        token
    }

    /// 살아 있는 토큰이면 시간을 새로 잡는다
    fn touch(&self, token: &str) -> Result<(), Denied> {
        if !self.available() {
            return Err(Denied::new("web"));
        }
        match self.live_tokens().iter_mut().find(|(t, _)| crate::same_secret(t, token)) {
            Some((_, used)) => {
                *used = Instant::now();
                Ok(())
            }
            None => Err(Denied::new("locked")),
        }
    }

    fn revoke(&self, token: &str) {
        self.live_tokens().remove(token);
    }
}

#[derive(Deserialize)]
pub struct UnlockRequest {
    /// 확인 창 설명의 언어 (ko | en)
    #[serde(default)]
    lang: String,
}

#[derive(Deserialize)]
pub struct TokenRequest {
    token: String,
}

/// 저장된 비밀번호 보기를 쓸 수 있는 실행 방식인지 (화면이 버튼을 보일지 정한다)
pub async fn unlock_info(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "available": state.account.available() }))
}

/// 계정을 확인하고 토큰을 준다
pub async fn unlock(State(state): State<AppState>, Json(req): Json<UnlockRequest>) -> Result<Response, Denied> {
    state.account.verify(Purpose::Show, &req.lang).await?;
    Ok(no_store(serde_json::json!({ "token": state.account.issue() })))
}

/// 접속 관리 창이 아직 열려 있음을 알린다
pub async fn keep(State(state): State<AppState>, Json(req): Json<TokenRequest>) -> Result<StatusCode, Denied> {
    state.account.touch(&req.token).map(|_| StatusCode::NO_CONTENT)
}

/// 토큰을 버린다 (접속 관리 창을 닫음)
pub async fn lock(State(state): State<AppState>, Json(req): Json<TokenRequest>) -> StatusCode {
    state.account.revoke(&req.token);
    StatusCode::NO_CONTENT
}

/// 저장된 비밀번호(암호화 SQLite 는 키) 하나를 평문으로 준다. 저장하지 않는 접속의 입력받은 비밀번호는 주지 않는다
pub async fn reveal_password(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<TokenRequest>,
) -> Result<Response, Denied> {
    state.account.touch(&req.token)?;
    let password = {
        let profiles = state.profiles.lock().unwrap();
        profiles.iter().find(|p| p.id == id && p.save_password).and_then(|p| store::plain_secret(&p.connection_url))
    };
    let password = password.ok_or(Denied::new("no_password"))?;
    tracing::info!("showed the saved password of connection {id}");
    Ok(no_store(serde_json::json!({ "password": password })))
}

/// 어디에도 캐시되지 않는 JSON 응답
pub fn no_store(body: serde_json::Value) -> Response {
    ([(CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Slow(Duration);

    impl AccountVerifier for Slow {
        fn verify(&self, _: &str, _: Duration) -> Result<(), Denied> {
            std::thread::sleep(self.0);
            Ok(())
        }
    }

    #[test]
    fn tokens_end_when_the_page_goes_silent() {
        let mut gate = AccountGate::new(Some(Arc::new(Slow(Duration::ZERO))));
        gate.idle = Duration::from_millis(300);
        let token = gate.issue();
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(150));
            assert!(gate.touch(&token).is_ok(), "kept alive while the page reports");
        }
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(gate.touch(&token), Err(Denied::new("locked")));
    }

    /// 확인기가 시간을 넘기면, 나중에 성공해도 거절한다. 확인 창이 떠 있는 동안에는 새로 띄우지 않는다
    #[tokio::test]
    async fn late_confirmations_are_rejected() {
        let mut gate = AccountGate::new(Some(Arc::new(Slow(Duration::from_millis(1600)))));
        gate.timeout = Duration::ZERO;
        assert_eq!(gate.verify(Purpose::Show, "ko").await, Err(Denied::new("timeout")));
        assert_eq!(gate.verify(Purpose::Show, "ko").await, Err(Denied::new("busy")));
        tokio::time::sleep(Duration::from_millis(900)).await;
        gate.timeout = Duration::from_secs(5);
        assert_eq!(gate.verify(Purpose::Show, "ko").await, Ok(()));
    }
}
