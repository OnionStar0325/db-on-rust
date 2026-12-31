//! macOS: Dock 메뉴의 종료를 창 닫기와 같은 흐름으로 받는다.
//!
//! Dock 의 종료는 앱 메뉴를 거치지 않고 `terminate:` 로 온다. tao 의 앱 delegate 에는 `applicationShouldTerminate:` 가 없어
//! 그대로 두면 묻지도 저장하지도 않고 끝난다. 그 메서드를 delegate 의 클래스에 더해, 끝내기를 거절하고 `on_quit` 을 부른다.
//!
//! 로그아웃, 재시동, 시스템 종료는 막지 않는다: 이때의 종료 이벤트에는 이유(`kAEQuitReason`)가 붙어 있고, 거절하면 로그아웃이 취소된다.

use std::sync::OnceLock;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel};

type OnQuit = Box<dyn Fn() -> bool + Send + Sync>;
static ON_QUIT: OnceLock<OnQuit> = OnceLock::new();

/// NSApplicationTerminateReply
const TERMINATE_CANCEL: usize = 0;
const TERMINATE_NOW: usize = 1;
/// kAEQuitReason
const QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");

/// 이벤트 루프를 만든 뒤(NSApp 의 delegate 가 정해진 뒤), 돌리기 전에 메인 스레드에서 한 번 부른다.
/// `on_quit` 이 false 를 돌려주면(요청을 전하지 못함) 바로 끝낸다
pub fn install(on_quit: impl Fn() -> bool + Send + Sync + 'static) {
    if ON_QUIT.set(Box::new(on_quit)).is_err() {
        return;
    }
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let Some(object) = delegate.as_ref() else { return };
        let imp: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
        // NSUInteger (self, _cmd, NSApplication *)
        let added = class_addMethod(
            std::ptr::from_ref(object.class()).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize, Imp>(imp),
            c"Q@:@".as_ptr(),
        );
        if added.as_bool() {
            // delegate 가 받는 메서드를 AppKit 이 다시 확인하게 한다 (delegate 는 이벤트 루프가 들고 있다)
            let none: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![app, setDelegate: none];
            let _: () = msg_send![app, setDelegate: delegate];
        }
    }
}

extern "C-unwind" fn should_terminate(_this: &AnyObject, _cmd: Sel, _app: *mut AnyObject) -> usize {
    if quit_by_system() {
        return TERMINATE_NOW;
    }
    match ON_QUIT.get() {
        Some(on_quit) if on_quit() => TERMINATE_CANCEL,
        _ => TERMINATE_NOW,
    }
}

/// 로그아웃, 재시동, 시스템 종료 때문에 온 종료인지
fn quit_by_system() -> bool {
    unsafe {
        let manager: *mut AnyObject = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let event: *mut AnyObject = msg_send![manager, currentAppleEvent];
        if event.is_null() {
            return false;
        }
        let reason: *mut AnyObject = msg_send![event, attributeDescriptorForKeyword: QUIT_REASON];
        !reason.is_null()
    }
}
