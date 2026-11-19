//! 웹 빌드: 브라우저로 접속하는 HTTP 서버.
//!   db-server [--host 127.0.0.1] [--port 8080] [--data-dir ./data] [--static-dir <폴더>] [--allow-remote]
//! 환경변수: DBTOOL_HOST, DBTOOL_PORT, DBTOOL_DATA_DIR, DBTOOL_STATIC_DIR, DBTOOL_ALLOW_REMOTE=1

use db_server::{build_app, prepend_instantclient_to_path, ServerConfig};
use std::net::IpAddr;
use std::path::PathBuf;

const HELP: &str = "db-on-rust web server

USAGE: db-server [OPTIONS]

OPTIONS:
  --host <addr>        listen address (default 127.0.0.1)
  --port <port>        listen port (default 8080)
  --data-dir <dir>     folder for the demo SQLite database (default ./data)
  --static-dir <dir>   serve the UI from a folder instead of the built-in one
  --persist            save data sources and schema caches to the data directory
                       (passwords go to the OS credential store, not to the files)
  --allow-remote       allow a non-loopback listen address (NO authentication! see below)
  -h, --help           show this help

This server executes SQL with the credentials of every configured data source and has no
login of its own. Never expose it to untrusted networks; if you must listen on a non-loopback
address, put it behind an authenticating reverse proxy or VPN.";

struct Args {
    host: String,
    port: u16,
    data_dir: PathBuf,
    static_dir: Option<PathBuf>,
    allow_remote: bool,
    persist: bool,
}

fn parse_args() -> Result<Args, String> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut a = Args {
        host: env("DBTOOL_HOST").unwrap_or_else(|| "127.0.0.1".into()),
        port: env("DBTOOL_PORT").and_then(|p| p.parse().ok()).unwrap_or(8080),
        data_dir: env("DBTOOL_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("data")),
        static_dir: env("DBTOOL_STATIC_DIR").map(PathBuf::from),
        persist: env("DBTOOL_PERSIST").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false),
        allow_remote: env("DBTOOL_ALLOW_REMOTE").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} requires a value"));
        match arg.as_str() {
            "--host" => a.host = value("--host")?,
            "--port" => a.port = value("--port")?.parse().map_err(|_| "invalid --port".to_string())?,
            "--data-dir" => a.data_dir = PathBuf::from(value("--data-dir")?),
            "--static-dir" => a.static_dir = Some(PathBuf::from(value("--static-dir")?)),
            "--allow-remote" => a.allow_remote = true,
            "--persist" => a.persist = true,
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}\n\n{HELP}")),
        }
    }
    Ok(a)
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

#[tokio::main]
async fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    let loopback = is_loopback(&args.host);
    if !loopback && !args.allow_remote {
        eprintln!(
            "error: refusing to listen on non-loopback address {}.\nThis server has no authentication and runs SQL with your data source credentials.\nPass --allow-remote (or DBTOOL_ALLOW_REMOTE=1) only behind an authenticating proxy/VPN.",
            args.host
        );
        std::process::exit(2);
    }

    db_server::init_logging();
    prepend_instantclient_to_path();

    let mut cfg = ServerConfig::loopback(args.port, args.data_dir);
    cfg.static_dir = args.static_dir;
    cfg.persist = args.persist;
    if !loopback {
        // 원격 허용: 외부 호스트명을 알 수 없으므로 Host 검사는 끄고 Origin 은 Host 와의 동일 출처만 허용.
        // 대신 시작할 때 만든 토큰이 있어야 쓸 수 있다 (토큰이 든 주소로 열면 브라우저 세션 쿠키로 기억)
        cfg.allowed_hosts.clear();
        cfg.access_token = Some(db_server::generate_access_token());
    }

    let cfg_token = cfg.access_token.clone();
    let app = build_app(cfg).await;
    let addr = format!("{}:{}", args.host, args.port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot listen on {addr}: {e}");
            std::process::exit(1);
        }
    };
    println!("db-on-rust web server listening on http://{addr}");
    if let Some(token) = &cfg_token {
        // 0.0.0.0 처럼 모든 주소에서 받는 경우 실제 접속할 호스트 이름으로 바꿔서 연다
        println!("Remote access requires the token. Open: http://{addr}/?token={token}");
        println!("(Replace {} with this machine's host name if needed. Anyone with this URL can run SQL with your data sources.)", args.host);
    }
    if let Err(e) = axum::serve(listener, app).await {
        eprintln!("server error: {e}");
        std::process::exit(1);
    }
}
