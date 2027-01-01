//! 데스크톱 앱 빌드: 내장 서버 + UI 를 네이티브 창(WebView)으로 보여 준다.
//!
//! - 서버는 같은 프로세스 안에서 127.0.0.1 의 임의 포트로 열리고, 창은 그 주소를 로드한다.
//!   (외부에서 접근할 수 없고, Host/Origin 검사로 다른 웹사이트의 호출도 막는다)
//! - 창을 닫으면 서버도 함께 종료된다. 닫기 전에 페이지에 물어 적용하지 않은 변경, 커밋하지 않은 트랜잭션, 실행 중인 작업이
//!   있으면 확인 창을 띄운다 (순서는 `closing`). 닫기로 하면 화면 상태(에디터 탭/설정)를 서버 데이터 폴더에 저장하도록
//!   페이지에 요청하고, 저장이 끝났다는 IPC 를 받거나 5초가 지나면 종료한다 (재실행 시 같은 탭 구성으로 복원).
//! - 데이터(데모 SQLite 등)는 사용자 데이터 폴더에 둔다. `DBTOOL_DATA_DIR` 로 바꿀 수 있다.
//! - Windows 는 WebView2 런타임이 필요하다 (Windows 11 에는 기본 포함).
//! - 아이콘: 실행 파일 리소스(build.rs, assets/app-icon.ico)와 창 아이콘에 같은 그림을 쓴다.
//! - Windows: WebView2 는 Ctrl+F4 를 브라우저 단축키(탭 닫기)로 먹어 페이지에 전달하지 않는다.
//!   그 키를 네이티브에서 받아 페이지의 키맵(`window.__dbtoolKey`)으로 넘긴다 (앱의 탭 닫기 등).
//!   Alt+F4(창 닫기)는 그대로 둔다.
//! - macOS: 메뉴 막대(앱·편집·윈도우)를 건다 (`mac_menu`). ⌘Q 와 Dock 의 종료는 창 닫기와 같은 흐름을 탄다.
#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

use db_server::account::{AccountVerifier, Denied};
use db_server::{build_app, prepend_instantclient_to_path, serve, ServerConfig};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
#[cfg(target_os = "macos")]
use tao::event::StartCause;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

mod closing;
#[cfg(target_os = "macos")]
mod mac_front;
#[cfg(target_os = "macos")]
mod mac_menu;
#[cfg(target_os = "macos")]
mod mac_quit;

use closing::{CloseSource, CloseStep, Closing, PageMessage};

/// 내장 함수 자료가 가리키는 공식 문서 주소인가 (이 주소만 시스템 브라우저로 넘긴다)
fn is_doc_url(url: &str) -> bool {
    const HOSTS: [&str; 5] =
        ["docs.oracle.com", "learn.microsoft.com", "dev.mysql.com", "www.postgresql.org", "www.sqlite.org"];
    url.strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(host, path)| HOSTS.contains(&host) && !path.contains(|c: char| c == '"' || c.is_whitespace()))
}

fn open_in_browser(url: &str) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(url).spawn();
}

const TITLE: &str = concat!("db-on-rust ", env!("CARGO_PKG_VERSION"));

/// 페이지에 닫아도 되는지 묻는다 (frontend/src/app/closeGuard.ts)
const ASK_SCRIPT: &str = "window.__dbtoolAskClose ? window.__dbtoolAskClose() : window.ipc.postMessage('close:go')";
/// 페이지에 화면 상태 저장을 요청한다 (frontend/src/utils/clientState.ts)
const FLUSH_SCRIPT: &str = concat!(
    "(window.__dbtoolFlush ? window.__dbtoolFlush() : Promise.resolve())",
    ".catch(() => undefined)",
    ".finally(() => window.ipc && window.ipc.postMessage('flushed'))",
);

/// 페이지 → 앱 알림
enum UserEvent {
    /// 닫기 확인과 종료 전 저장에 대한 페이지의 답
    Page(PageMessage),
    /// WebView2 가 먹은 단축키를 페이지 키맵으로 넘긴다 (예: "Ctrl+F4")
    #[cfg_attr(not(windows), allow(dead_code))]
    Key(&'static str),
    /// 메뉴의 종료(⌘Q)와 Dock 의 종료: 창 닫기와 같은 흐름 (macOS)
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Quit,
    /// 가린 앱이 다시 보인다 (macOS)
    #[cfg(target_os = "macos")]
    Unhidden,
    /// 창의 최소화가 다 풀렸다 (macOS)
    #[cfg(target_os = "macos")]
    Deminiaturized,
}

/// WebView2 가 브라우저 단축키로 처리해 페이지에 오지 않는 키를 받아 앱 이벤트로 보낸다 (Windows)
#[cfg(windows)]
fn forward_reserved_keys(webview: &wry::WebView, proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_F4, VK_MENU, VK_SHIFT};
    use wry::WebViewExtWindows;

    let pressed = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
        let mut key = 0u32;
        unsafe {
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut key)?;
        }
        // Ctrl+F4 만 (Alt 가 함께면 창 닫기 등 시스템 키이므로 건드리지 않는다)
        let ctrl_f4 = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
            && key == VK_F4.0 as u32
            && pressed(VK_CONTROL.0)
            && !pressed(VK_MENU.0)
            && !pressed(VK_SHIFT.0);
        if ctrl_f4 {
            unsafe { args.SetHandled(true)? };
            let _ = proxy.send_event(UserEvent::Key("Ctrl+F4"));
        }
        Ok(())
    }));
    let mut token = 0i64;
    if let Err(e) = unsafe { webview.controller().add_AcceleratorKeyPressed(&handler, &mut token) } {
        eprintln!("warning: cannot listen to accelerator keys: {e}");
    }
}

/// 저장된 비밀번호를 보거나 내보내기 전에 OS 의 확인 창으로 현재 사용자를 확인한다
#[derive(Debug, Default)]
struct OsAccountVerifier {
    /// 확인 창을 얹을 앱 창의 핸들 (Windows). 0 이면 없음
    window: AtomicIsize,
}

impl AccountVerifier for OsAccountVerifier {
    fn verify(&self, message: &str, timeout: Duration) -> Result<(), Denied> {
        let window = Some(self.window.load(Ordering::Relaxed)).filter(|h| *h != 0);
        os_verify::verify_current_user(window, message, timeout).map_err(|d| Denied { code: d.code, detail: d.detail })
    }
}

/// 사용자별 데이터 폴더
fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DBTOOL_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("DbTool")
}

/// 창/작업 표시줄 아이콘
#[cfg(windows)]
fn window_icon() -> Option<Icon> {
    use tao::platform::windows::IconExtWindows;
    // build.rs 가 넣은 실행 파일 아이콘 리소스(ID 1). 크기별 이미지를 OS 가 골라 쓴다.
    Icon::from_resource(1, None).ok()
}

#[cfg(not(windows))]
fn window_icon() -> Option<Icon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(&include_bytes!("../assets/app-icon.png")[..]));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    Icon::from_rgba(buf, info.width, info.height).ok()
}

fn main() {
    db_server::init_logging();
    prepend_instantclient_to_path();
    let data = data_dir();
    let _ = std::fs::create_dir_all(&data);

    // 임의의 빈 포트에 먼저 바인딩해 두면 서버가 준비되기 전의 요청도 OS 큐에서 대기한다.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("cannot bind a local port");
    listener.set_nonblocking(true).expect("cannot configure the listener");
    let port = listener.local_addr().expect("listener address").port();

    let mut cfg = ServerConfig::loopback(port, data.clone());
    // 데스크톱 앱은 접속 정보와 스키마 캐시를 파일에 저장한다 (비밀번호는 OS 자격 증명 저장소)
    cfg.persist = true;
    cfg.desktop = true;
    let verifier = Arc::new(OsAccountVerifier::default());
    cfg.account_verifier = Some(verifier.clone());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("cannot start the async runtime");
        runtime.block_on(async move {
            let app = build_app(cfg).await;
            let listener = tokio::net::TcpListener::from_std(listener).expect("cannot use the listener");
            if let Err(e) = serve(listener, app).await {
                eprintln!("server error: {e}");
            }
        });
    });

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    #[cfg(target_os = "macos")]
    {
        let proxy = std::sync::Mutex::new(event_loop.create_proxy());
        mac_quit::install(move || {
            proxy.lock().is_ok_and(|proxy| proxy.send_event(UserEvent::Quit).is_ok())
        });
        let proxy = std::sync::Mutex::new(event_loop.create_proxy());
        mac_front::install(move || {
            if let Ok(proxy) = proxy.lock() {
                let _ = proxy.send_event(UserEvent::Unhidden);
            }
        });
    }
    #[cfg(windows)]
    let key_proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_window_icon(window_icon())
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 600.0))
        .build(&event_loop)
        .expect("cannot create the window");
    #[cfg(target_os = "macos")]
    {
        let proxy = std::sync::Mutex::new(event_loop.create_proxy());
        mac_front::watch_deminiaturize(&window, move || {
            if let Ok(proxy) = proxy.lock() {
                let _ = proxy.send_event(UserEvent::Deminiaturized);
            }
        });
    }
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        verifier.window.store(window.hwnd() as isize, Ordering::Relaxed);
    }

    // WebView2 사용자 데이터 폴더를 쓰기 가능한 위치로 (설치 폴더가 읽기 전용이어도 동작)
    let mut web_context = WebContext::new(Some(data.join("webview")));
    let builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(format!("http://127.0.0.1:{port}/"))
        .with_devtools(cfg!(debug_assertions))
        // 클립보드 읽기(navigator.clipboard.readText) 권한을 묻지 않고 허용한다 (쿼리 비교 창이 클립보드 내용을 넣는다)
        .with_clipboard(true)
        // 내장 함수 설명의 공식 문서 링크는 앱 안의 새 창 대신 시스템 브라우저로 연다. 다른 새 창은 전과 같다
        .with_new_window_req_handler(|url, _| {
            if is_doc_url(&url) {
                open_in_browser(&url);
                NewWindowResponse::Deny
            } else {
                NewWindowResponse::Allow
            }
        })
        .with_ipc_handler(move |req| {
            if let Some(message) = PageMessage::parse(req.body()) {
                let _ = proxy.send_event(UserEvent::Page(message));
            }
        });
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window).expect("cannot create the web view (is the WebView2 runtime installed?)");
    // Linux: tao 창의 GTK 상자에 웹뷰를 넣는다. build 는 같은 X11 창에 GTK 창을 하나 더 만들어 화면이 비고, Wayland 에서는 실패한다
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder
            .build_gtk(window.default_vbox().expect("the window has no GTK box"))
            .expect("cannot create the web view (WebKitGTK)")
    };
    #[cfg(windows)]
    forward_reserved_keys(&webview, key_proxy);

    // macOS 메뉴는 NSApp 이 만들어진 뒤(이벤트 루프 시작) 건다. 메뉴는 앱이 끝날 때까지 들고 있는다
    #[cfg(target_os = "macos")]
    let mut menu_proxy = Some(event_loop.create_proxy());
    #[cfg(target_os = "macos")]
    let mut app_menu = None;

    let mut closing = Closing::new();
    // 응답이 없을 때 창 제목에 붙일 안내 (페이지가 화면 언어로 보낸다)
    let mut stuck_hint = String::new();
    // 확인 창을 보이려고 앱의 가리기를 풀었고, 풀리기를 기다리는지
    #[cfg(target_os = "macos")]
    let mut unhiding = false;
    // 확인 창을 보이려고 최소화를 풀었고, 다 풀리기를 기다리는지
    #[cfg(target_os = "macos")]
    let mut deminiaturizing = false;
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    event_loop.run(move |event, target, control_flow| {
        #[cfg(target_os = "macos")]
        if let Event::NewEvents(StartCause::Init) = &event {
            if let Some(proxy) = menu_proxy.take() {
                let proxy = std::sync::Mutex::new(proxy);
                app_menu = Some(mac_menu::install(move || {
                    if let Ok(proxy) = proxy.lock() {
                        let _ = proxy.send_event(UserEvent::Quit);
                    }
                }));
            }
        }
        #[cfg(target_os = "macos")]
        let _ = &app_menu;
        let now = Instant::now();
        let was_stuck = closing.stuck();
        #[cfg(target_os = "macos")]
        let unhidden = matches!(event, Event::UserEvent(UserEvent::Unhidden));
        #[cfg(target_os = "macos")]
        let deminiaturized = matches!(event, Event::UserEvent(UserEvent::Deminiaturized));
        // 앞에 나왔다가 물러났으면 사용자가 다른 앱으로 옮겨 간 것이다. 다시 빼앗지 않는다
        #[cfg(target_os = "macos")]
        if matches!(event, Event::WindowEvent { event: WindowEvent::Focused(false), .. }) {
            deminiaturizing = false;
        }
        let mut step = match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => closing.request(CloseSource::Window, now),
            Event::UserEvent(UserEvent::Quit) => closing.request(CloseSource::Menu, now),
            // 기다리던 것일 때 한 번만 앞으로 가져온다. 사용자가 직접 가리기를 푼 것은 그대로 둔다
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::Unhidden) => {
                if std::mem::take(&mut unhiding) && closing.confirming() {
                    CloseStep::ShowWindow
                } else {
                    CloseStep::Nothing
                }
            }
            // 최소화도 같다. 이미 맨 앞이거나 그새 다시 가리거나 최소화했으면 그대로 둔다
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::Deminiaturized) => {
                let waiting = std::mem::take(&mut deminiaturizing) && closing.confirming();
                let in_front = window.is_focused() && mac_front::active();
                if waiting && !in_front && !mac_front::hidden() && !window.is_minimized() {
                    CloseStep::ShowWindow
                } else {
                    CloseStep::Nothing
                }
            }
            Event::UserEvent(UserEvent::Page(message)) => {
                let step = closing.page(&message, now);
                if let PageMessage::Ready(hint) = message {
                    stuck_hint = hint;
                }
                step
            }
            Event::UserEvent(UserEvent::Key(combo)) => {
                if !closing.saving() {
                    let _ = webview.evaluate_script(&format!("window.__dbtoolKey && window.__dbtoolKey({combo:?})"));
                }
                CloseStep::Nothing
            }
            _ => closing.tick(now),
        };
        match step {
            CloseStep::Ask => {
                let _ = webview.evaluate_script(ASK_SCRIPT);
            }
            // 가린 앱(⌘H)을 Dock 에서 종료한 경우: 가리기가 풀린 뒤(Unhidden) 앞으로 가져온다
            #[cfg(target_os = "macos")]
            CloseStep::ShowWindow if !unhidden && mac_front::hidden() => {
                unhiding = true;
                tao::platform::macos::EventLoopWindowTargetExtMacOS::show_application(target);
            }
            CloseStep::ShowWindow => {
                if window.is_minimized() {
                    // 아래의 요청은 최소화가 풀리는 중이면 듣지 않는다. 다 풀린 뒤(Deminiaturized) 한 번 더 확인한다
                    #[cfg(target_os = "macos")]
                    {
                        deminiaturizing = true;
                    }
                    window.set_minimized(false);
                }
                let focused = window.is_focused();
                #[cfg(target_os = "macos")]
                let focused = {
                    if unhidden || deminiaturized {
                        mac_front::order_front(&window);
                    }
                    focused && mac_front::active()
                };
                if !focused {
                    window.set_focus();
                }
                let _ = webview.focus();
            }
            // 창은 바로 숨기고, 페이지에 화면 상태 저장을 요청한 뒤 끝나면(또는 시간 초과 시) 종료
            CloseStep::Save => {
                window.set_visible(false);
                if webview.evaluate_script(FLUSH_SCRIPT).is_err() {
                    step = CloseStep::Exit;
                }
            }
            CloseStep::Nothing | CloseStep::WarnStuck | CloseStep::Exit => {}
        }
        if closing.stuck() != was_stuck {
            if closing.stuck() {
                window.set_title(&format!("{TITLE} - {stuck_hint}"));
            } else {
                window.set_title(TITLE);
            }
        }
        *control_flow = match (step, closing.deadline()) {
            (CloseStep::Exit, _) => ControlFlow::Exit,
            (_, Some(until)) => ControlFlow::WaitUntil(until),
            _ => ControlFlow::Wait,
        };
    });
}


#[cfg(test)]
mod tests {
    use super::is_doc_url;

    #[test]
    fn only_documentation_links_leave_the_app() {
        assert!(is_doc_url("https://www.sqlite.org/lang_corefunc.html#abs"));
        assert!(is_doc_url("https://docs.oracle.com/en/database/oracle/oracle-database/26/sqlrf/ABS.html"));
        for url in [
            "http://www.sqlite.org/x",
            "https://www.sqlite.org.example.com/x",
            "https://user@www.sqlite.org/x",
            "https://example.com/https://www.sqlite.org/",
            "file:///C:/Windows/System32/calc.exe",
            "https://www.sqlite.org/\" x",
        ] {
            assert!(!is_doc_url(url), "{url}");
        }
    }
}
