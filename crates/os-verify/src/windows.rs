//! Windows: Windows Hello, 없으면 자격 증명 창 + `LogonUserW`.

use crate::{Denied, CANCELED, FAILED, NO_ACCOUNT_PASSWORD, TIMEOUT, UNAVAILABLE};
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::core::{factory, Error, HSTRING, PCWSTR, PWSTR};
use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCOUNT_RESTRICTION, ERROR_CANCELLED, ERROR_LOGON_FAILURE, ERROR_SUCCESS, HANDLE, HWND, WIN32_ERROR,
};
use windows::Win32::Security::Credentials::{
    CredUIPromptForWindowsCredentialsW, CredUnPackAuthenticationBufferW, CREDUIWIN_ENUMERATE_CURRENT_USER, CREDUI_INFOW,
    CRED_PACK_PROTECTED_CREDENTIALS,
};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, LogonUserW, LookupAccountSidW, TokenUser, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT,
    PSID, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::RemoteDesktop::{
    WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SESSION, WTS_INFO_CLASS,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use windows_future::{AsyncStatus, IAsyncOperation};

/// 자격 증명 창에서 암호를 틀릴 수 있는 횟수 (계정 잠금 정책에 걸리지 않도록 적게)
const MAX_TRIES: usize = 3;

pub fn verify(parent: Option<isize>, message: &str, timeout: Duration) -> Result<(), Denied> {
    let parent = parent.unwrap_or(0);
    let message = message.to_string();
    // 확인 창의 메시지 처리와 COM 초기화가 부른 쪽 스레드에 남지 않도록 전용 스레드에서 한다
    std::thread::spawn(move || {
        let hwnd = HWND(parent as *mut c_void);
        let deadline = Instant::now() + timeout;
        // Windows Hello 는 로그인한 사용자를 확인한다. 다른 사용자로 실행한 경우(runas)에는 이 프로세스의 사용자가 아니므로 쓰지 않는다
        if runs_as_session_user() && hello_available(deadline)? {
            hello(hwnd, &message, deadline)
        } else {
            account_password(hwnd, &message, deadline)
        }
    })
    .join()
    .unwrap_or_else(|_| Err(Denied::new(UNAVAILABLE)))
}

fn os_error(e: Error) -> Denied {
    Denied::with(UNAVAILABLE, format!("0x{:08X}", e.code().0))
}

/// 비동기 작업을 기다린다. 시간이 지나면 작업을 취소하고(확인 창이 닫힌다) 거절한다
fn wait<T: windows::core::RuntimeType + 'static>(op: IAsyncOperation<T>, deadline: Instant) -> Result<T, Denied> {
    loop {
        match op.Status().map_err(os_error)? {
            AsyncStatus::Started => {}
            AsyncStatus::Canceled => return Err(Denied::new(CANCELED)),
            _ => return op.GetResults().map_err(os_error),
        }
        if Instant::now() >= deadline {
            let _ = op.Cancel();
            return Err(Denied::new(TIMEOUT));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Windows Hello 를 쓸 수 있으면 true, 설정되어 있지 않으면 false (계정 암호로 확인)
fn hello_available(deadline: Instant) -> Result<bool, Denied> {
    let Ok(op) = UserConsentVerifier::CheckAvailabilityAsync() else { return Ok(false) };
    match wait(op, deadline) {
        Ok(UserConsentVerifierAvailability::DeviceBusy) => Err(Denied::with(UNAVAILABLE, "Windows Hello: device busy")),
        Ok(a) => Ok(a == UserConsentVerifierAvailability::Available),
        Err(d) if d.code == TIMEOUT => Err(d),
        Err(_) => Ok(false),
    }
}

fn hello(hwnd: HWND, message: &str, deadline: Instant) -> Result<(), Denied> {
    let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>().map_err(os_error)?;
    let op: IAsyncOperation<UserConsentVerificationResult> =
        unsafe { interop.RequestVerificationForWindowAsync(hwnd, &HSTRING::from(message)) }.map_err(os_error)?;
    match wait(op, deadline)? {
        UserConsentVerificationResult::Verified => Ok(()),
        UserConsentVerificationResult::Canceled => Err(Denied::new(CANCELED)),
        UserConsentVerificationResult::RetriesExhausted => Err(Denied::new(FAILED)),
        other => Err(Denied::with(UNAVAILABLE, format!("Windows Hello: {}", other.0))),
    }
}

// ---------------------------------------------------------------- 계정 암호

/// 암호가 들어가는 메모리: 범위를 벗어나면 (오류로 빠져나갈 때도) 0 으로 지운다
struct Secret(Vec<u16>);

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(self.0.as_mut_ptr().cast(), self.0.len() * 2);
    }
}

/// 자격 증명 창이 돌려준 버퍼 (암호가 들어 있다): 지운 뒤 해제한다
struct AuthBuffer(*mut c_void, u32);

impl Drop for AuthBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            wipe(self.0.cast(), self.1 as usize);
            unsafe { CoTaskMemFree(Some(self.0)) };
        }
    }
}

/// 컴파일러가 없애지 않는 쓰기로 메모리를 0 으로 채운다
fn wipe(ptr: *mut u8, len: usize) {
    for i in 0..len {
        unsafe { ptr.add(i).write_volatile(0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn account_password(hwnd: HWND, message: &str, deadline: Instant) -> Result<(), Denied> {
    let message = HSTRING::from(message);
    let caption = HSTRING::from("db-on-rust");
    let info = CREDUI_INFOW {
        cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
        hwndParent: hwnd,
        pszMessageText: PCWSTR(message.as_ptr()),
        pszCaptionText: PCWSTR(caption.as_ptr()),
        ..Default::default()
    };
    let mut last_error = 0u32;
    let mut package = 0u32;
    for _ in 0..MAX_TRIES {
        let mut buffer = AuthBuffer(std::ptr::null_mut(), 0);
        let rc = unsafe {
            CredUIPromptForWindowsCredentialsW(
                Some(&info),
                last_error,
                &mut package,
                None,
                0,
                &mut buffer.0,
                &mut buffer.1,
                None,
                CREDUIWIN_ENUMERATE_CURRENT_USER,
            )
        };
        if rc == ERROR_CANCELLED.0 {
            return Err(Denied::new(CANCELED));
        }
        if rc != ERROR_SUCCESS.0 {
            return Err(Denied::with(UNAVAILABLE, format!("credential prompt: {rc}")));
        }
        // 이 창은 밖에서 닫을 수 없으므로, 시간이 지난 뒤의 입력은 확인하지 않고 거절한다
        if Instant::now() >= deadline {
            return Err(Denied::new(TIMEOUT));
        }
        match logon(&buffer) {
            Ok(()) => return Ok(()),
            Err(e) if e == ERROR_LOGON_FAILURE => last_error = e.0,
            Err(e) if e == ERROR_ACCOUNT_RESTRICTION => return Err(Denied::new(NO_ACCOUNT_PASSWORD)),
            Err(e) => return Err(Denied::with(FAILED, format!("Windows: {}", e.0))),
        }
    }
    Err(Denied::new(FAILED))
}

fn win32(e: Error) -> WIN32_ERROR {
    WIN32_ERROR::from_error(&e).unwrap_or(ERROR_LOGON_FAILURE)
}

/// 입력한 계정으로 로그온해 보고, 그 계정이 이 프로세스의 사용자인지 SID 로 확인한다
fn logon(buffer: &AuthBuffer) -> Result<(), WIN32_ERROR> {
    let mut user = [0u16; 1024];
    let mut password = Secret(vec![0u16; 1024]);
    let (mut user_len, mut password_len) = (user.len() as u32, password.0.len() as u32);
    unsafe {
        CredUnPackAuthenticationBufferW(
            CRED_PACK_PROTECTED_CREDENTIALS,
            buffer.0,
            buffer.1,
            Some(PWSTR(user.as_mut_ptr())),
            &mut user_len,
            None,
            None,
            Some(PWSTR(password.0.as_mut_ptr())),
            &mut password_len,
        )
    }
    .map_err(win32)?;
    // 암호가 없는 계정은 아무나 통과할 수 있으므로 확인으로 치지 않는다
    if password.0[0] == 0 {
        return Err(ERROR_ACCOUNT_RESTRICTION);
    }
    let name = from_wide(&user);
    let (domain, account) = split_account(&name);
    let mut handle = HANDLE::default();
    unsafe {
        LogonUserW(
            &HSTRING::from(account),
            domain.map(HSTRING::from).as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            PCWSTR(password.0.as_ptr()),
            LOGON32_LOGON_INTERACTIVE,
            LOGON32_PROVIDER_DEFAULT,
            &mut handle,
        )
    }
    .map_err(win32)?;
    let token = Token(handle);
    let same = match (token_user(&token), current_user()) {
        (Some(a), Some(b)) => unsafe { EqualSid(a.sid(), b.sid()) }.is_ok(),
        _ => false,
    };
    if same { Ok(()) } else { Err(ERROR_LOGON_FAILURE) }
}

/// `DOMAIN\user` → (도메인, 사용자). `user@domain` 은 그대로 넘긴다 (도메인 없음)
fn split_account(name: &str) -> (Option<&str>, &str) {
    match name.split_once('\\') {
        Some((d, u)) => (Some(d), u),
        None => (None, name),
    }
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

// ---------------------------------------------------------------- 현재 사용자

/// 토큰의 사용자 정보 (TOKEN_USER 와 뒤따르는 SID. 포인터 정렬을 위해 u64 로 잡는다)
struct TokenUserInfo(Vec<u64>);

impl TokenUserInfo {
    fn sid(&self) -> PSID {
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

fn token_user(token: &Token) -> Option<TokenUserInfo> {
    let mut len = 0u32;
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    unsafe { GetTokenInformation(token.0, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len) }.ok()?;
    Some(TokenUserInfo(buf))
}

fn current_user() -> Option<TokenUserInfo> {
    let mut handle = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) }.ok()?;
    token_user(&Token(handle))
}

/// SID 의 (도메인, 사용자 이름)
fn account_name(user: &TokenUserInfo) -> Option<(String, String)> {
    let (mut name, mut domain) = ([0u16; 512], [0u16; 512]);
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            user.sid(),
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
    }
    .ok()?;
    Some((from_wide(&domain), from_wide(&name)))
}

fn session_info(class: WTS_INFO_CLASS) -> Option<String> {
    let mut ptr = PWSTR::null();
    let mut bytes = 0u32;
    unsafe { WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, class, &mut ptr, &mut bytes) }.ok()?;
    if ptr.is_null() {
        return None;
    }
    let text = unsafe { ptr.to_string() }.ok();
    unsafe { WTSFreeMemory(ptr.0.cast()) };
    text
}

/// 이 프로세스의 사용자가 이 화면에 로그인한 사용자인지. 알 수 없으면 false (계정 암호로 확인하고 SID 를 비교한다)
fn runs_as_session_user() -> bool {
    let Some((domain, name)) = current_user().as_ref().and_then(account_name) else { return false };
    let same = |a: &str, b: Option<String>| b.is_some_and(|b| !b.is_empty() && a.to_lowercase() == b.to_lowercase());
    same(&name, session_info(WTSUserName)) && same(&domain, session_info(WTSDomainName))
}

// 확인 창은 자동 테스트에서 띄우지 않는다. 창이 없는 부분만 확인한다
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_account_names() {
        assert_eq!(split_account("PC\\kim"), (Some("PC"), "kim"));
        assert_eq!(split_account("MicrosoftAccount\\a@b.c"), (Some("MicrosoftAccount"), "a@b.c"));
        assert_eq!(split_account("kim@corp.local"), (None, "kim@corp.local"));
    }

    #[test]
    fn current_user_has_a_sid_and_equals_itself() {
        let (a, b) = (current_user().unwrap(), current_user().unwrap());
        assert!(unsafe { EqualSid(a.sid(), b.sid()) }.is_ok());
        assert!(!account_name(&a).unwrap().1.is_empty());
    }

    #[test]
    fn wipe_clears_the_buffer() {
        let mut b = vec![0x41u16; 32];
        wipe(b.as_mut_ptr().cast(), 64);
        assert!(b.iter().all(|c| *c == 0));
    }
}
