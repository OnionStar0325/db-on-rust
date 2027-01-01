//! macOS: 가린 앱(⌘H)의 창을 맨 앞으로 가져올 때 쓰는 것.
//!
//! `unhide:` 는 가리기가 풀리기 전에 돌아올 수 있다. 그때는 창이 아직 보이지 않아 tao 의 `set_focus` 가 아무것도 하지 않고 (`isVisible` 검사),
//! macOS 14 부터는 활성화도 요청일 뿐이라 가려진 동안의 요청은 받아들여지지 않을 수 있다.
//! 그래서 `applicationDidUnhide:` 로 가리기가 풀린 것을 확인한 뒤에 앞으로 가져온다.

use std::sync::OnceLock;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel};
use tao::platform::macos::WindowExtMacOS;
use tao::window::Window;

type OnUnhide = Box<dyn Fn() + Send + Sync>;
static ON_UNHIDE: OnceLock<OnUnhide> = OnceLock::new();

/// 가리기가 풀릴 때마다 `on_unhide` 를 부르게 한다. `mac_quit::install` 과 같은 때에 한 번 부른다
pub fn install(on_unhide: impl Fn() + Send + Sync + 'static) {
    if ON_UNHIDE.set(Box::new(on_unhide)).is_err() {
        return;
    }
    unsafe {
        let app = app();
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let Some(object) = delegate.as_ref() else { return };
        let imp: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) = did_unhide;
        // void (self, _cmd, NSNotification *)
        let added = class_addMethod(
            std::ptr::from_ref(object.class()).cast_mut(),
            sel!(applicationDidUnhide:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject), Imp>(imp),
            c"v@:@".as_ptr(),
        );
        if added.as_bool() {
            // 알림을 받을 delegate 의 메서드는 delegate 를 걸 때 정해진다 (delegate 는 이벤트 루프가 들고 있다)
            let none: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![app, setDelegate: none];
            let _: () = msg_send![app, setDelegate: delegate];
        }
    }
}

extern "C-unwind" fn did_unhide(_this: &AnyObject, _cmd: Sel, _notification: *mut AnyObject) {
    if let Some(on_unhide) = ON_UNHIDE.get() {
        on_unhide();
    }
}

/// 앱이 가려져 있는지
pub fn hidden() -> bool {
    unsafe { msg_send![app(), isHidden] }
}

/// 앱이 맨 앞의 앱인지
pub fn active() -> bool {
    unsafe { msg_send![app(), isActive] }
}

/// 앱이 활성화되지 않더라도 창을 다른 앱의 창 위로 올린다
pub fn order_front(window: &Window) {
    let window: *mut AnyObject = window.ns_window().cast();
    unsafe {
        let _: () = msg_send![window, orderFrontRegardless];
    }
}

fn app() -> *mut AnyObject {
    unsafe { msg_send![class!(NSApplication), sharedApplication] }
}
