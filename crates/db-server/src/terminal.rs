//! 하단 패널의 통합 터미널: 서버 PC 의 셸을 의사 터미널(PTY)로 열고 WebSocket 으로 화면(xterm.js)과 잇는다.
//!
//! - `GET /api/terminal/shells`: 이 OS 에서 쓸 수 있는 셸 목록과 기본 셸.
//! - `GET /api/terminal/ws?shell=<id>&cols=<n>&rows=<n>`: 셸 하나를 연다. 연결 하나 = 터미널 하나.
//!   - 클라이언트 → 서버: Binary = 키 입력 바이트, Text = 제어 JSON (`{"type":"resize","cols":n,"rows":n}`)
//!   - 서버 → 클라이언트: Binary = 셸 출력 바이트, Text = 이벤트 JSON (`{"type":"exit","code":n}`, `{"type":"error","message":".."}`)
//!   - 연결이 끊기면 셸 프로세스를 끝낸다. 셸이 끝나면 exit 이벤트를 보내고 연결을 닫는다.
//! - 셸은 감지한 목록의 ID 로만 고른다 (요청으로 임의의 실행 파일을 지정할 수 없다).
//! - 원격 허용 모드(접근 토큰 사용)에서는 쓰지 않는다 (403): 서버 PC 의 셸을 원격에 여는 것이기 때문이다.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::{SinkExt, StreamExt};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 터미널을 쓸 수 있는지 (원격 허용 모드면 false). build_app 에서 정한다
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// 쓸 수 있는 셸 하나
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    /// 고를 때 쓰는 ID (Windows: pwsh/powershell/cmd/gitbash/wsl, 그 밖: 셸 경로)
    pub id: String,
    /// 화면 이름
    pub name: String,
    pub path: String,
    pub args: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct ShellList {
    /// 터미널을 쓸 수 있는지 (원격 허용 모드면 false)
    pub enabled: bool,
    pub shells: Vec<Shell>,
    /// 기본 셸 ID (목록이 비었으면 None)
    pub default: Option<String>,
}

pub async fn shells() -> Json<ShellList> {
    let enabled = ENABLED.load(Ordering::Relaxed);
    let (shells, default) = if enabled { detect_shells() } else { (Vec::new(), None) };
    Json(ShellList { enabled, shells, default })
}

#[derive(Deserialize)]
pub struct OpenQuery {
    /// 셸 ID (비우면 기본 셸)
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

pub async fn open(ws: WebSocketUpgrade, Query(q): Query<OpenQuery>) -> Response {
    if !ENABLED.load(Ordering::Relaxed) {
        return (StatusCode::FORBIDDEN, "terminal is disabled in remote mode").into_response();
    }
    let (shells, default) = detect_shells();
    let id = q.shell.filter(|s| !s.is_empty()).or(default);
    let Some(shell) = id.and_then(|id| shells.into_iter().find(|s| s.id == id)) else {
        return (StatusCode::NOT_FOUND, "unknown shell").into_response();
    };
    let size = PtySize { cols: q.cols.unwrap_or(80).clamp(2, 1000), rows: q.rows.unwrap_or(24).clamp(2, 1000), pixel_width: 0, pixel_height: 0 };
    ws.on_upgrade(move |socket| run(socket, shell, size))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Control {
    Resize { cols: u16, rows: u16 },
}

fn event(v: serde_json::Value) -> Message {
    Message::Text(v.to_string())
}

/// 홈 폴더 (셸의 시작 폴더)
fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_dir())
}

async fn run(socket: WebSocket, shell: Shell, size: PtySize) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let pair = match native_pty_system().openpty(size) {
        Ok(p) => p,
        Err(e) => {
            let _ = ws_tx.send(event(serde_json::json!({ "type": "error", "message": e.to_string() }))).await;
            return;
        }
    };
    let mut cmd = CommandBuilder::new(&shell.path);
    cmd.args(&shell.args);
    if let Some(home) = home_dir() {
        cmd.cwd(home);
    }
    if !cfg!(windows) {
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
    }
    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(e) => {
            let _ = ws_tx.send(event(serde_json::json!({ "type": "error", "message": format!("{}: {e}", shell.path) }))).await;
            return;
        }
    };
    drop(pair.slave);
    let master = pair.master;
    let (mut reader, writer) = match (master.try_clone_reader(), master.take_writer()) {
        (Ok(r), Ok(w)) => (r, w),
        (Err(e), _) | (_, Err(e)) => {
            let _ = child.kill();
            let _ = ws_tx.send(event(serde_json::json!({ "type": "error", "message": e.to_string() }))).await;
            return;
        }
    };
    let mut killer = child.clone_killer();

    // 셸 출력: PTY 읽기는 블로킹이므로 스레드에서 읽어 채널로 보낸다
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    // 키 입력: PTY 쓰기도 블로킹이므로 스레드에서 쓴다
    let (in_tx, in_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut writer = writer;
        while let Ok(bytes) = in_rx.recv() {
            if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                break;
            }
        }
    });
    // 셸 종료: Windows(ConPTY)는 셸이 끝나도 PTY 를 닫기 전까지 읽기가 끝나지 않으므로 프로세스 종료를 따로 기다린다
    let (exit_tx, mut exit_rx) = tokio::sync::oneshot::channel::<Option<u32>>();
    std::thread::spawn(move || {
        let code = child.wait().ok().map(|s| s.exit_code());
        let _ = exit_tx.send(code);
    });

    let mut exit_code: Option<Option<u32>> = None;
    loop {
        tokio::select! {
            out = out_rx.recv() => match out {
                Some(bytes) => {
                    if ws_tx.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
                // 읽기가 끝남 (Unix: 셸 종료). 종료 코드를 기다린다
                None => {
                    let code = tokio::time::timeout(Duration::from_secs(2), &mut exit_rx).await.ok().and_then(|r| r.ok()).flatten();
                    exit_code = Some(code);
                    break;
                }
            },
            code = &mut exit_rx, if exit_code.is_none() => {
                // 남은 출력을 잠깐 더 보낸 뒤 끝낸다
                let code = code.ok().flatten();
                let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
                while let Ok(Some(bytes)) = tokio::time::timeout_at(deadline, out_rx.recv()).await {
                    if ws_tx.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
                exit_code = Some(code);
                break;
            },
            msg = ws_rx.next() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    let _ = in_tx.send(bytes);
                }
                Some(Ok(Message::Text(text))) => {
                    if let Ok(Control::Resize { cols, rows }) = serde_json::from_str::<Control>(&text) {
                        let _ = master.resize(PtySize { cols: cols.clamp(2, 1000), rows: rows.clamp(2, 1000), pixel_width: 0, pixel_height: 0 });
                    }
                }
                Some(Ok(_)) => {}
                // 화면이 터미널을 닫음 (탭 닫기, 새로고침)
                Some(Err(_)) | None => break,
            },
        }
    }
    match exit_code {
        Some(code) => {
            let _ = ws_tx.send(event(serde_json::json!({ "type": "exit", "code": code }))).await;
            let _ = ws_tx.send(Message::Close(None)).await;
        }
        // 연결이 끊겼으면 셸을 끝낸다
        None => {
            let _ = killer.kill();
        }
    }
    drop(in_tx);
    drop(master);
}

/// 이 OS 에서 쓸 수 있는 셸 목록과 기본 셸 ID
pub fn detect_shells() -> (Vec<Shell>, Option<String>) {
    if cfg!(windows) {
        detect_windows()
    } else {
        detect_unix()
    }
}

fn shell(id: &str, name: &str, path: &Path, args: &[&str]) -> Shell {
    Shell { id: id.into(), name: name.into(), path: path.to_string_lossy().into_owned(), args: args.iter().map(|s| s.to_string()).collect() }
}

/// PATH 에서 실행 파일을 찾는다
fn find_in_path(exe: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|d| d.join(exe)).find(|p| p.is_file())
}

fn detect_windows() -> (Vec<Shell>, Option<String>) {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let sys32 = root.join("System32");
    let program_files: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
        .collect();
    let mut out = Vec::new();
    // PowerShell 7 (pwsh)
    let pwsh = find_in_path("pwsh.exe").or_else(|| program_files.iter().map(|p| p.join(r"PowerShell\7\pwsh.exe")).find(|p| p.is_file()));
    if let Some(p) = pwsh {
        out.push(shell("pwsh", "PowerShell 7", &p, &["-NoLogo"]));
    }
    let ps = sys32.join(r"WindowsPowerShell\v1.0\powershell.exe");
    if ps.is_file() {
        out.push(shell("powershell", "Windows PowerShell", &ps, &["-NoLogo"]));
    }
    let cmd = std::env::var_os("ComSpec").map(PathBuf::from).filter(|p| p.is_file()).unwrap_or_else(|| sys32.join("cmd.exe"));
    if cmd.is_file() {
        out.push(shell("cmd", "Command Prompt", &cmd, &[]));
    }
    // Git Bash: Git for Windows 의 bin\bash.exe (PATH 의 git.exe 위치로도 찾는다)
    let git_bash = program_files
        .iter()
        .map(|p| p.join(r"Git\bin\bash.exe"))
        .chain(find_in_path("git.exe").and_then(|g| g.parent()?.parent().map(|d| d.join(r"bin\bash.exe"))))
        .find(|p| p.is_file());
    if let Some(p) = git_bash {
        out.push(shell("gitbash", "Git Bash", &p, &["--login", "-i"]));
    }
    let wsl = sys32.join("wsl.exe");
    if wsl.is_file() {
        out.push(shell("wsl", "WSL", &wsl, &[]));
    }
    let default = out.iter().find(|s| s.id == "pwsh" || s.id == "powershell").or(out.first()).map(|s| s.id.clone());
    (out, default)
}

fn detect_unix() -> (Vec<Shell>, Option<String>) {
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let login = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
    let candidates = listed
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('/'))
        .map(str::to_string)
        .chain(login.clone())
        .chain(["/bin/bash", "/bin/zsh", "/bin/sh"].map(String::from));
    // macOS 터미널 앱처럼 로그인 셸로 연다 (프로필의 PATH 를 읽도록)
    let args: &[&str] = if cfg!(target_os = "macos") { &["-l"] } else { &[] };
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Shell> = Vec::new();
    for path in candidates {
        let p = Path::new(&path);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // 로그인 금지용 셸(nologin, false)과 없는 파일은 뺀다. 같은 파일(/bin/bash 와 /usr/bin/bash 등)은 한 번만
        if name.is_empty() || name == "nologin" || name == "false" || !p.is_file() {
            continue;
        }
        let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if !seen.insert(real) {
            continue;
        }
        out.push(shell(&path, &name, p, args));
    }
    // 이름이 겹치면 경로를 붙인다 (예: bash (/usr/local/bin/bash))
    let names: Vec<String> = out.iter().map(|s| s.name.clone()).collect();
    for s in out.iter_mut() {
        if names.iter().filter(|n| **n == s.name).count() > 1 {
            s.name = format!("{} ({})", s.name, s.path);
        }
    }
    let default = login
        .and_then(|l| {
            let real = std::fs::canonicalize(&l).ok();
            out.iter().find(|s| s.path == l || (real.is_some() && std::fs::canonicalize(&s.path).ok() == real)).map(|s| s.id.clone())
        })
        .or_else(|| out.first().map(|s| s.id.clone()));
    (out, default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_default_shell() {
        let (shells, default) = detect_shells();
        assert!(!shells.is_empty(), "no shell detected");
        let default = default.expect("default shell");
        assert!(shells.iter().any(|s| s.id == default));
        // ID 는 겹치지 않는다
        let mut ids: Vec<&str> = shells.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), shells.len());
        for s in &shells {
            assert!(Path::new(&s.path).is_file(), "{} missing", s.path);
        }
    }

    #[test]
    fn control_message_parses() {
        assert!(matches!(
            serde_json::from_str::<Control>(r#"{"type":"resize","cols":120,"rows":30}"#),
            Ok(Control::Resize { cols: 120, rows: 30 })
        ));
        assert!(serde_json::from_str::<Control>(r#"{"type":"other"}"#).is_err());
    }
}
