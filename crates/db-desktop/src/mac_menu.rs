//! macOS 메뉴 막대. tao 는 기본 메뉴를 만들지 않아, 메뉴가 없으면 macOS 표준 단축키가 동작하지 않는다
//! (⌘Q 종료, ⌘H 가리기, ⌘M 최소화, 그리고 WebView 의 ⌘C/⌘V/⌘X/⌘A/⌘Z 같은 편집 키).
//!
//! - 종료(⌘Q)는 바로 끝내지 않고 창 닫기와 같은 흐름(화면 상태 저장 후 종료)을 타도록 `on_quit` 을 부른다.
//! - ⌘W 는 메뉴에 두지 않는다: 앱의 탭 닫기 단축키(macOS 기본 키맵)로 페이지에 넘긴다.
//! - 키 입력은 페이지가 먼저 받는다. 페이지가 처리한 키(preventDefault)는 메뉴 동작을 하지 않는다.
//!   그래서 이 메뉴의 단축키는 페이지의 브라우저 단축키 막기(`browserKeys.ts` 의 `isMacMenuKey`)에서 뺀다. 메뉴에 키를 더하면 거기도 맞춘다.

use std::sync::Arc;

use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

/// 앱·편집·윈도우 메뉴를 만들어 NSApp 메뉴로 건다. 돌려받은 메뉴는 앱이 끝날 때까지 들고 있어야 한다.
/// NSApp 이 만들어진 뒤(이벤트 루프 시작 후) 메인 스레드에서 부른다.
pub fn install(on_quit: impl Fn() + Send + Sync + 'static) -> Menu {
    let menu = Menu::new();
    let quit = MenuItem::new(
        "Quit db-on-rust",
        true,
        Some(Accelerator::new(Modifiers::META, Code::KeyQ)),
    );
    let app = Submenu::with_items(
        "db-on-rust",
        true,
        &[
            &PredefinedMenuItem::about(None, None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &quit,
        ],
    )
    .expect("app menu");
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )
    .expect("edit menu");
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::fullscreen(None),
        ],
    )
    .expect("window menu");
    menu.append_items(&[&app, &edit, &window])
        .expect("menu bar");
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();

    let quit_id = quit.id().clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if event.id == quit_id {
            on_quit();
        }
    })));
    menu
}
