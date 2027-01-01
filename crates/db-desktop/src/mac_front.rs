//! macOS: 가린 앱(⌘H)의 창을 맨 앞으로 가져올 때 쓰는 것.
//!
//! `unhide:` 는 가리기가 풀리기 전에 돌아올 수 있다. 그때는 창이 아직 보이지 않아 tao 의 `set_focus` 가 아무것도 하지 않고 (`isVisible` 검사),
//! macOS 14 부터는 활성화도 요청일 뿐이라 가려진 동안의 요청은 받아들여지지 않을 수 있다.
//! 그래서 `applicationDidUnhide:` 로 가리기가 풀린 것을 확인한 뒤에 앞으로 가져온다.
//!
//! 최소화도 같다: `deminiaturize:` 가 돌아온 때에는 아직 풀리는 중일 수 있고, 그때 `set_focus` 는 창도 앱도 앞으로 가져오지 않는다.
//! `NSWindowDidDeminiaturizeNotification` 으로 다 풀린 것을 확인한 뒤에 앞으로 가져온다.

use std::sync::OnceLock;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel};
use tao::platform::macos::WindowExtMacOS;
use tao::window::Window;

type Callback = Box<dyn Fn() + Send + Sync>;
static ON_UNHIDE: OnceLock<Callback> = OnceLock::new();
static ON_DEMINIATURIZE: OnceLock<Callback> = OnceLock::new();

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    /// NSNotificationName
    static NSWindowDidDeminiaturizeNotification: *mut AnyObject;
}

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

/// `window` 의 최소화가 다 풀릴 때마다 `on_deminiaturize` 를 부르게 한다. 창을 만든 뒤 메인 스레드에서 한 번 부른다
pub fn watch_deminiaturize(window: &Window, on_deminiaturize: impl Fn() + Send + Sync + 'static) {
    if ON_DEMINIATURIZE.set(Box::new(on_deminiaturize)).is_err() {
        return;
    }
    let window: *mut AnyObject = window.ns_window().cast();
    unsafe {
        // 받는 쪽은 앱 delegate 다 (이벤트 루프가 들고 있다). tao 의 창 delegate 는 건드리지 않는다
        let delegate: *mut AnyObject = msg_send![app(), delegate];
        let Some(object) = delegate.as_ref() else { return };
        let imp: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) = did_deminiaturize;
        let selector = sel!(dbOnRustWindowDidDeminiaturize:);
        // void (self, _cmd, NSNotification *)
        let added = class_addMethod(
            std::ptr::from_ref(object.class()).cast_mut(),
            selector,
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject), Imp>(imp),
            c"v@:@".as_ptr(),
        );
        if added.as_bool() {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![
                center,
                addObserver: delegate,
                selector: selector,
                name: NSWindowDidDeminiaturizeNotification,
                object: window
            ];
        }
    }
}

extern "C-unwind" fn did_deminiaturize(_this: &AnyObject, _cmd: Sel, _notification: *mut AnyObject) {
    if let Some(on_deminiaturize) = ON_DEMINIATURIZE.get() {
        on_deminiaturize();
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
