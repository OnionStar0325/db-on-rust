//! macOS: LocalAuthentication 의 기기 소유자 인증. Touch ID 가 없거나 실패하면 로그인 암호를 받는다.

use crate::{Denied, CANCELED, FAILED, NO_ACCOUNT_PASSWORD, TIMEOUT, UNAVAILABLE};
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};
use std::sync::mpsc::channel;
use std::time::Duration;

// LAError 의 번호 (LocalAuthentication/LAError.h)
const AUTHENTICATION_FAILED: isize = -1;
const USER_CANCEL: isize = -2;
const SYSTEM_CANCEL: isize = -4;
const PASSCODE_NOT_SET: isize = -5;
const APP_CANCEL: isize = -9;

fn denied(code: isize) -> Denied {
    match code {
        AUTHENTICATION_FAILED => Denied::new(FAILED),
        USER_CANCEL | SYSTEM_CANCEL | APP_CANCEL => Denied::new(CANCELED),
        PASSCODE_NOT_SET => Denied::new(NO_ACCOUNT_PASSWORD),
        other => Denied::with(UNAVAILABLE, format!("LAError {other}")),
    }
}

pub fn verify(_parent: Option<isize>, message: &str, timeout: Duration) -> Result<(), Denied> {
    // 매번 새 컨텍스트를 만든다: 이전 확인 결과를 다시 쓰지 않는다
    let context = unsafe { LAContext::new() };
    let policy = LAPolicy::DeviceOwnerAuthentication;
    unsafe { context.canEvaluatePolicy_error(policy) }.map_err(|e| denied(e.code()))?;

    let (tx, rx) = channel();
    let reply = RcBlock::new(move |ok: Bool, error: *mut NSError| {
        let result = if ok.as_bool() {
            Ok(())
        } else {
            Err(unsafe { error.as_ref() }.map_or(Denied::new(FAILED), |e| denied(e.code())))
        };
        let _ = tx.send(result);
    });
    unsafe { context.evaluatePolicy_localizedReason_reply(policy, &NSString::from_str(message), &reply) };
    rx.recv_timeout(timeout).unwrap_or_else(|_| {
        // 창을 닫는다. 이 뒤에 오는 결과는 버린다
        unsafe { context.invalidate() };
        Err(Denied::new(TIMEOUT))
    })
}
