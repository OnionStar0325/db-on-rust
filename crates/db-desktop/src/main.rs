//! 데스크톱 앱 빌드: 내장 서버 + UI 를 네이티브 창(WebView)으로 보여 준다.
//!
//! - 서버는 같은 프로세스 안에서 127.0.0.1 의 임의 포트로 열리고, 창은 그 주소를 로드한다.
//!   (외부에서 접근할 수 없고, Host/Origin 검사로 다른 웹사이트의 호출도 막는다)
//! - 창을 닫으면 서버도 함께 종료된다. 닫기 직전에 화면 상태(에디터 탭/설정)를 서버 데이터 폴더에 저장하도록
//!   페이지에 요청하고, 저장이 끝났다는 IPC 를 받거나 1.5초가 지나면 종료한다 (재실행 시 같은 탭 구성으로 복원).
//! - 데이터(데모 SQLite 등)는 사용자 데이터 폴더에 둔다. `DBTOOL_DATA_DIR` 로 바꿀 수 있다.
//! - Windows 는 WebView2 런타임이 필요하다 (Windows 11 에는 기본 포함).
//! - 아이콘: 실행 파일 리소스(build.rs, assets/app-icon.ico)와 창 아이콘에 같은 그림을 쓴다.
#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

use db_server::{build_app, prepend_instantclient_to_path, serve, ServerConfig};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

/// 페이지 → 앱 알림
enum UserEvent {
    /// 종료 전 화면 상태 저장 완료
    Flushed,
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
    let window = WindowBuilder::new()
        .with_title("db-on-rust")
        .with_window_icon(window_icon())
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 600.0))
        .build(&event_loop)
        .expect("cannot create the window");

    // WebView2 사용자 데이터 폴더를 쓰기 가능한 위치로 (설치 폴더가 읽기 전용이어도 동작)
    let mut web_context = WebContext::new(Some(data.join("webview")));
    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(format!("http://127.0.0.1:{port}/"))
        .with_devtools(cfg!(debug_assertions))
        // 페이지가 종료 전 저장을 마치면 "flushed" 를 보낸다
        .with_ipc_handler(move |req| {
            if req.body() == "flushed" {
                let _ = proxy.send_event(UserEvent::Flushed);
            }
        })
        .build(&window)
        .expect("cannot create the web view (is the WebView2 runtime installed?)");

    let mut closing = false;
    event_loop.run(move |event, _, control_flow| match event {
        Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
            if closing {
                *control_flow = ControlFlow::Exit;
                return;
            }
            // 창은 바로 숨기고, 페이지에 화면 상태 저장을 요청한 뒤 끝나면(또는 시간 초과 시) 종료
            closing = true;
            window.set_visible(false);
            let flushed = webview.evaluate_script(
                concat!(
                    "(window.__dbtoolFlush ? window.__dbtoolFlush() : Promise.resolve())",
                    ".catch(() => undefined)",
                    ".finally(() => window.ipc && window.ipc.postMessage('flushed'))",
                ),
            );
            *control_flow = if flushed.is_ok() {
                ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(1500))
            } else {
                ControlFlow::Exit
            };
        }
        Event::UserEvent(UserEvent::Flushed) if closing => *control_flow = ControlFlow::Exit,
        Event::NewEvents(StartCause::ResumeTimeReached { .. }) if closing => *control_flow = ControlFlow::Exit,
        _ if !closing => *control_flow = ControlFlow::Wait,
        _ => {}
    });
}

