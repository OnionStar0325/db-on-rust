//! 지금 이 PC 앞에 있는 사람이 현재 OS 사용자인지 OS 의 확인 창으로 확인한다.
//!
//! - Windows: Windows Hello (PIN, 지문, 얼굴). 설정되어 있지 않으면 Windows 자격 증명 창에서 계정 암호를 받는다
//! - macOS: LocalAuthentication 의 기기 소유자 인증 (Touch ID 또는 로그인 암호)
//! - Linux: polkit 의 `auth_self` (현재 사용자의 암호). 정책 파일이 설치되어 있어야 한다 (`linux/` 폴더)
//!
//! 확인되었을 때만 `Ok` 를 돌려준다. 취소, 실패, 오류, 시간 초과, 확인할 방법 없음은 모두 `Err` 다.

use std::time::Duration;

#[cfg(windows)]
#[path = "windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "linux.rs"]
mod imp;

/// 확인하지 못한 이유. `code` 는 화면이 안내 문구를 고르는 값, `detail` 은 오류 번호 같은 덧붙일 내용 (암호는 넣지 않는다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    pub code: &'static str,
    pub detail: String,
}

impl Denied {
    pub fn new(code: &'static str) -> Self {
        Self { code, detail: String::new() }
    }

    pub fn with(code: &'static str, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
}

/// 사용자가 확인 창을 닫음
pub const CANCELED: &str = "canceled";
/// 암호가 틀렸거나 다른 사용자로 확인함
pub const FAILED: &str = "failed";
pub const TIMEOUT: &str = "timeout";
/// 이 환경에서는 확인할 수 없음
pub const UNAVAILABLE: &str = "unavailable";
/// OS 계정에 암호가 없음
pub const NO_ACCOUNT_PASSWORD: &str = "no_account_password";
/// Linux: polkit 정책 파일이 설치되어 있지 않음
pub const NO_POLICY: &str = "no_policy";
/// Linux: 암호를 물을 polkit 인증 에이전트가 없음
pub const NO_AGENT: &str = "no_agent";

/// OS 확인 창을 띄우고 끝날 때까지 기다린다 (부른 스레드를 막는다. 화면 스레드에서 부르지 않는다).
/// - `parent`: 확인 창을 얹을 창의 핸들 (Windows HWND). 다른 OS 는 쓰지 않는다
/// - `message`: 창에 보일 설명 (Linux 는 정책 파일의 문구를 쓴다)
pub fn verify_current_user(parent: Option<isize>, message: &str, timeout: Duration) -> Result<(), Denied> {
    imp::verify(parent, message, timeout)
}
