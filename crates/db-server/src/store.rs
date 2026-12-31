//! 접속 정보와 스키마 캐시의 파일 저장 (데스크톱 앱 기본, 웹 빌드는 `--persist`).
//!
//! 데이터 폴더 구성
//!   connections.json        접속 목록 (비밀번호를 뺀 URL)
//!   cache/<접속 id>.json     접속별 스키마 오브젝트 캐시
//! 비밀번호는 파일에 쓰지 않고 OS 자격 증명 저장소(Windows 자격 증명 관리자, macOS 키체인,
//! Linux Secret Service)에 `접속 id` 를 키로 보관한다.

use db_core::{ConnectionProfile, EnvironmentLevel, EnvironmentTheme};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cache::{SchemaEntry, Usage};

const SERVICE: &str = "DbTool";
const FORMAT_VERSION: u32 = 1;

// ---------------------------------------------------------------- 비밀번호 분리/결합

/// 암호화 SQLite URL(`sqlite://경로?cipher=...`)이면 (물음표까지, 물음표 뒤) 를 돌려준다
fn sqlite_cipher_query(url: &str) -> Option<(&str, &str)> {
    if !url.trim_start().starts_with("sqlite:") {
        return None;
    }
    let (head, query) = url.rsplit_once('?')?;
    query.split('&').any(|p| p.split('=').next().is_some_and(|k| k.eq_ignore_ascii_case("cipher"))).then_some((head, query))
}

/// 접속할 때 비밀번호(키)가 필요한 URL 인지: 일반 SQLite 파일은 필요 없고, 암호화 SQLite 와 그 밖의 DB 는 필요하다
pub fn needs_secret(url: &str) -> bool {
    !url.trim_start().starts_with("sqlite") || sqlite_cipher_query(url).is_some()
}

/// 암호화 SQLite URL 의 키(`key=`)를 비밀번호처럼 분리한다. 키는 URL 에 적힌 그대로(퍼센트 인코딩 포함). 암호화 SQLite URL 이 아니면 None
fn split_sqlite_key(url: &str) -> Option<(String, Option<String>)> {
    let (head, query) = sqlite_cipher_query(url)?;
    let mut secret = None;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| {
            if p.split('=').next().is_some_and(|k| k.eq_ignore_ascii_case("key")) {
                let v = p.split_once('=').map(|(_, v)| v).unwrap_or("");
                if !v.is_empty() {
                    secret = Some(v.to_string());
                }
                false
            } else {
                true
            }
        })
        .collect();
    Some((format!("{head}?{}", kept.join("&")), secret))
}

/// 접속 URL 에서 비밀번호를 분리한다. 반환: (비밀번호를 뺀 URL, 비밀번호). 비밀번호는 URL 에 적힌 그대로(퍼센트 인코딩 포함).
///  - `scheme://user:password@host/db` → `scheme://user@host/db`
///  - ADO 형식 `...;Password=xxx;...` → `...;...`
///  - 암호화 SQLite `sqlite://경로?cipher=chacha20&key=xxx` → `sqlite://경로?cipher=chacha20` (키를 비밀번호처럼 다룬다)
pub fn split_secret(url: &str) -> (String, Option<String>) {
    if let Some(r) = split_sqlite_key(url) {
        return r;
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        if let Some(at) = authority.rfind('@') {
            let userinfo = &authority[..at];
            if let Some((user, password)) = userinfo.split_once(':') {
                let stripped = format!("{scheme}://{user}@{}{}", &authority[at + 1..], &rest[auth_end..]);
                return (stripped, Some(password.to_string()));
            }
        }
        return (url.to_string(), None);
    }

    // ADO.NET 연결 문자열
    if url.contains(';') && url.contains('=') {
        let mut secret = None;
        let kept: Vec<&str> = url
            .split(';')
            .filter(|part| {
                let key = part.split('=').next().unwrap_or("").trim().to_ascii_lowercase();
                if key == "password" || key == "pwd" {
                    secret = part.split_once('=').map(|(_, v)| v.to_string());
                    false
                } else {
                    true
                }
            })
            .collect();
        if secret.is_some() {
            return (kept.join(";"), secret);
        }
    }
    (url.to_string(), None)
}

/// `split_secret` 의 반대: 비밀번호가 없는 URL 에 비밀번호를 다시 넣는다.
pub fn join_secret(url: &str, password: &str) -> String {
    if let Some((_, query)) = sqlite_cipher_query(url) {
        let sep = if query.is_empty() || query.ends_with('&') { "" } else { "&" };
        return format!("{url}{sep}key={password}");
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        if let Some(at) = authority.rfind('@') {
            let user = &authority[..at];
            if !user.contains(':') {
                return format!("{scheme}://{user}:{password}@{}{}", &authority[at + 1..], &rest[auth_end..]);
            }
        }
        return url.to_string();
    }
    if url.contains(';') && url.contains('=') {
        let sep = if url.ends_with(';') { "" } else { ";" };
        return format!("{url}{sep}Password={password}");
    }
    url.to_string()
}

/// 접속 URL 에 든 비밀번호를 사람이 읽는 원래 값으로. URL 형식은 퍼센트 인코딩을 풀고 ADO 형식은 적힌 그대로다. 없으면 None
pub fn plain_secret(url: &str) -> Option<String> {
    let secret = split_secret(url).1.filter(|s| !s.is_empty())?;
    if sqlite_cipher_query(url).is_some() {
        // SQLite 드라이버와 같이 쿼리의 '+' 는 공백이다
        Some(percent_decode(&secret.replace('+', " ")))
    } else if url.contains("://") {
        Some(percent_decode(&secret))
    } else {
        Some(secret)
    }
}

/// 퍼센트 인코딩을 푼다. 잘못된 `%` 는 그대로 둔다 (드라이버와 같은 규칙)
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let (b'%', Some(hi), Some(lo)) = (bytes[i], hex(i + 1), hex(i + 2)) {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------- 비밀번호 저장소

pub trait SecretStore: Send + Sync + std::fmt::Debug {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, secret: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
    fn name(&self) -> &'static str;
}

/// OS 자격 증명 저장소. [`OsSecretStore::open`] 으로만 만들 수 있다
#[derive(Debug)]
pub struct OsSecretStore(());

impl OsSecretStore {
    /// 시험에서 부르면 패닉한다: 시험이 사용자의 실제 비밀번호를 읽거나 지우지 못하게 한다.
    /// 시험은 `ServerConfig::secrets` 에 [`MemorySecretStore`] 를 넣는다
    pub fn open() -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        assert!(
            !cfg!(test) && !is_cargo_test_exe(&exe),
            "tests must not use the OS credential store: set ServerConfig::secrets to a MemorySecretStore"
        );
        Self(())
    }

    fn entry(key: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, key).map_err(|e| e.to_string())
    }
}

impl SecretStore for OsSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match Self::entry(key)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, key: &str, secret: &str) -> Result<(), String> {
        Self::entry(key)?.set_password(secret).map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        match Self::entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn name(&self) -> &'static str {
        "os-keyring"
    }
}

/// cargo 가 만든 시험 실행 파일인지. 통합 시험은 이 크레이트를 `cfg(test)` 없이 빌드하므로 실행 파일의 자리로 가린다.
/// 옛 구조는 `target/…/deps/이름-해시`, 새 구조는 `target/…/build/패키지/해시/out/이름-해시` 이고 해시는 16자리다.
/// 앱을 시험으로 잘못 보면 시작하자마자 죽으므로, 새 구조는 폴더의 해시와 파일 이름의 해시가 같을 때만 인정한다
fn is_cargo_test_exe(exe: &Path) -> bool {
    let Some((_, hash)) = exe.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit_once('-')) else {
        return false;
    };
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let mut dirs = exe.ancestors().skip(1).map(Path::file_name);
    match dirs.next().flatten().and_then(|d| d.to_str()) {
        Some("deps") => true,
        Some("out") => dirs.next().flatten().is_some_and(|d| d == hash),
        _ => false,
    }
}

/// 테스트용 메모리 저장소
#[derive(Debug, Default)]
pub struct MemorySecretStore(pub std::sync::Mutex<std::collections::HashMap<String, String>>);

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.to_string(), secret.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn name(&self) -> &'static str {
        "memory"
    }
}

// ---------------------------------------------------------------- 파일 형식

#[derive(Serialize, Deserialize)]
struct ConnectionsFile {
    version: u32,
    /// 그룹 순서 (빈 그룹 포함)
    #[serde(default)]
    groups: Vec<String>,
    connections: Vec<PersistedProfile>,
}

#[derive(Serialize, Deserialize)]
struct PersistedProfile {
    id: String,
    name: String,
    level: String,
    /// 비밀번호를 뺀 URL
    connection_url: String,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    cache_schemas: Vec<String>,
    #[serde(default)]
    group: Option<String>,
    /// 공용 캐시 이름
    #[serde(default)]
    shared_cache: Option<String>,
    #[serde(default)]
    pool_max: Option<u32>,
    #[serde(default)]
    pool_idle_secs: Option<u64>,
    /// 기본 트랜잭션 모드: true 면 수동 커밋
    #[serde(default)]
    manual_commit: bool,
    #[serde(default)]
    warn_nolock: bool,
    /// 비밀번호가 자격 증명 저장소에 있는지
    #[serde(default)]
    has_secret: bool,
    /// 비밀번호를 저장하는 접속인지 (예전 파일에는 없으므로 기본 true)
    #[serde(default = "default_true")]
    save_password: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    connection_id: String,
    saved_at_ms: u64,
    schemas: BTreeMap<String, SchemaEntry>,
}

pub fn level_name(level: &EnvironmentLevel) -> String {
    match level {
        EnvironmentLevel::Production => "production".into(),
        EnvironmentLevel::Staging => "staging".into(),
        EnvironmentLevel::Development => "development".into(),
        EnvironmentLevel::Local => "local".into(),
        EnvironmentLevel::Custom(n) => n.clone(),
    }
}

pub fn level_from(name: &str) -> EnvironmentLevel {
    match name.to_lowercase().as_str() {
        "production" => EnvironmentLevel::Production,
        "staging" => EnvironmentLevel::Staging,
        "development" => EnvironmentLevel::Development,
        "local" => EnvironmentLevel::Local,
        other => EnvironmentLevel::Custom(other.to_string()),
    }
}

/// 저장된 캐시 파일 한 개의 요약 (관리 화면용)
#[derive(Serialize, Clone, Debug)]
pub struct CacheFileInfo {
    pub connection_id: String,
    pub path: String,
    pub size_bytes: u64,
    pub saved_at_ms: u64,
    pub schemas: usize,
    pub tables: usize,
}

// ---------------------------------------------------------------- 저장소

pub struct Store {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    /// client-state.json 읽기-수정-쓰기 직렬화
    client_lock: std::sync::Mutex<()>,
    /// tabs/ 의 파일 쓰기 직렬화 (같은 탭의 임시 파일이 겹치지 않게)
    tabs_lock: std::sync::Mutex<()>,
    /// connections.json 저장 직렬화 (목록 스냅샷부터 파일 쓰기까지 한 번에 하나만)
    save_lock: std::sync::Mutex<()>,
    /// 자격 증명 저장소에 있다고 알고 있는 값 (id → Some(비밀번호) / None = 없음).
    /// 값이 같으면 저장할 때 자격 증명 저장소를 다시 쓰지 않는다. 키가 없으면 모르는 상태.
    known_secrets: std::sync::Mutex<std::collections::HashMap<String, Option<String>>>,
}

/// 화면 상태 값 하나의 최대 크기 (탭 SQL 전체가 들어갈 수 있도록 넉넉히)
pub const CLIENT_STATE_MAX_VALUE: usize = 8 * 1024 * 1024;

/// 화면 상태 키: `dbms.` 으로 시작하는 짧은 이름만 (임의 파일 내용 저장 방지)
pub fn is_client_state_key(key: &str) -> bool {
    key.len() <= 64
        && key.starts_with("dbms.")
        && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// 탭 본문 하나의 최대 크기. 화면에는 이보다 큰 탭을 저장하지 못했다고 알린다
pub const TAB_BODY_MAX: usize = 128 * 1024 * 1024;

/// 어느 탭에도 속하지 않는 본문 파일을 지우기까지의 기간
/// (다른 브라우저 창이 아직 쓰고 있을 수 있으므로 닫은 탭의 파일을 바로 지우지 않는다)
const TAB_ORPHAN_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// 탭 ID: 화면이 만드는 `tab-…` 형식만 (파일 이름으로 쓰므로 경로 문자를 막는다)
pub fn is_tab_id(id: &str) -> bool {
    id.len() <= 64 && id.starts_with("tab-") && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// 현재 시각 (epoch ms)
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 임시 파일에 쓴 뒤 이름을 바꿔 저장 도중 중단되어도 기존 파일이 깨지지 않게 한다.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

impl Store {
    pub fn new(dir: PathBuf, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            dir,
            secrets,
            client_lock: std::sync::Mutex::new(()),
            tabs_lock: std::sync::Mutex::new(()),
            save_lock: std::sync::Mutex::new(()),
            known_secrets: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 브라우저 저장소(localStorage)에 두던 화면 상태(에디터 탭, 설정, 언어)를 보관하는 파일.
    /// 데스크톱 앱은 실행할 때마다 포트(= 페이지 origin)가 바뀌어 localStorage 가 비므로 여기서 복원한다.
    pub fn client_state_path(&self) -> PathBuf {
        self.dir.join("client-state.json")
    }

    pub fn load_client_state(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(self.client_state_path())
            .ok()
            .and_then(|t| serde_json::from_str::<BTreeMap<String, String>>(&t).ok())
            .map(|m| m.into_iter().filter(|(k, _)| is_client_state_key(k)).collect())
            .unwrap_or_default()
    }

    /// 값을 덮어쓰고(None 이면 삭제) 파일에 저장한다. 허용되지 않는 키는 무시한다.
    /// 너무 큰 값은 저장하지 않고(이전 값 유지) 그 키를 돌려준다. 나머지 값은 저장한다.
    pub fn update_client_state(&self, changes: BTreeMap<String, Option<String>>) -> Result<Vec<String>, String> {
        let _guard = self.client_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.load_client_state();
        let mut too_large = Vec::new();
        for (k, v) in changes {
            if !is_client_state_key(&k) {
                continue;
            }
            match v {
                Some(v) if v.len() <= CLIENT_STATE_MAX_VALUE => {
                    state.insert(k, v);
                }
                Some(_) => too_large.push(k),
                None => {
                    state.remove(&k);
                }
            }
        }
        let json = serde_json::to_vec(&state).map_err(|e| e.to_string())?;
        atomic_write(&self.client_state_path(), &json).map_err(|e| e.to_string())?;
        Ok(too_large)
    }

    /// 에디터 탭 본문 폴더 (탭마다 `<탭 ID>.sql`). 탭 목록·순서·커서는 client-state.json 에 있다
    pub fn tabs_dir(&self) -> PathBuf {
        self.dir.join("tabs")
    }

    fn tab_path(&self, id: &str) -> PathBuf {
        self.tabs_dir().join(format!("{id}.sql"))
    }

    pub fn save_tab_body(&self, id: &str, sql: &str) -> Result<(), String> {
        if !is_tab_id(id) {
            return Err("invalid tab id".into());
        }
        let _guard = self.tabs_lock.lock().unwrap_or_else(|e| e.into_inner());
        atomic_write(&self.tab_path(id), sql.as_bytes()).map_err(|e| e.to_string())
    }

    /// 탭 본문들을 읽는다. 파일이 없는 탭은 결과에 없다. 있는 파일을 읽지 못하면 오류
    /// (빈 탭으로 보이면 사용자가 원래 내용을 덮어쓸 수 있다)
    pub fn load_tab_bodies(&self, ids: &[String]) -> Result<BTreeMap<String, String>, String> {
        let mut out = BTreeMap::new();
        for id in ids.iter().filter(|id| is_tab_id(id)) {
            match std::fs::read(self.tab_path(id)) {
                Ok(bytes) => {
                    let sql = String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                    out.insert(id.clone(), sql);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{id}: {e}")),
            }
        }
        Ok(out)
    }

    /// 닫은 탭의 본문 파일을 지운다 (시작할 때). 탭 목록을 읽지 못하면 아무것도 지우지 않는다
    pub fn remove_orphan_tab_bodies(&self) {
        self.remove_orphan_tab_bodies_older_than(TAB_ORPHAN_TTL);
    }

    fn remove_orphan_tab_bodies_older_than(&self, ttl: std::time::Duration) {
        let state = self.load_client_state();
        let Some(tabs) = state
            .get("dbms.tabs.v2")
            .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok())
            .and_then(|v| v.get("tabs").and_then(|t| t.as_array()).cloned())
        else {
            return;
        };
        let live: std::collections::HashSet<&str> = tabs.iter().filter_map(|t| t.get("id").and_then(|i| i.as_str())).collect();
        let Ok(entries) = std::fs::read_dir(self.tabs_dir()) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if !is_tab_id(id) || live.contains(id) {
                continue;
            }
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= ttl);
            if old {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn connections_path(&self) -> PathBuf {
        self.dir.join("connections.json")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.dir.join("cache")
    }

    /// 접속 목록 저장을 직렬화하는 잠금. 목록 스냅샷을 뜨기 전에 잡아야 나중 스냅샷이 먼저 쓰인 파일을 덮지 않는다.
    pub fn lock_save(&self) -> std::sync::MutexGuard<'_, ()> {
        self.save_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn known(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Option<String>>> {
        self.known_secrets.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn secret_store_name(&self) -> &'static str {
        self.secrets.name()
    }

    pub fn has_connections_file(&self) -> bool {
        self.connections_path().exists()
    }

    // ---- 접속 목록

    /// 파일에서 접속 목록을 읽고 자격 증명 저장소에서 비밀번호를 다시 합친다.
    /// 비밀번호를 가져오지 못한 접속은 `secret_missing` 으로 표시한다(비밀번호 없이 로드).
    pub fn load_profiles(&self) -> Result<Vec<ConnectionProfile>, String> {
        let text = std::fs::read_to_string(self.connections_path()).map_err(|e| e.to_string())?;
        let file: ConnectionsFile = serde_json::from_str(&text).map_err(|e| format!("connections.json is corrupted: {e}"))?;
        Ok(file
            .connections
            .into_iter()
            .map(|p| {
                // 비밀번호를 저장하지 않는 접속은 저장소를 보지 않는다 (접속할 때 입력받는다)
                let (url, missing) = if p.has_secret && p.save_password {
                    match self.secrets.get(&p.id) {
                        Ok(Some(secret)) => {
                            let url = join_secret(&p.connection_url, &secret);
                            self.known().insert(p.id.clone(), Some(secret));
                            (url, false)
                        }
                        Ok(None) => {
                            self.known().insert(p.id.clone(), None);
                            (p.connection_url.clone(), true)
                        }
                        Err(_) => (p.connection_url.clone(), true),
                    }
                } else {
                    // 파일에 비밀번호 없음으로 저장된 접속은 저장소에도 없는 것으로 본다 (저장할 때마다 지우지 않도록)
                    self.known().insert(p.id.clone(), None);
                    (p.connection_url.clone(), false)
                };
                ConnectionProfile {
                    id: p.id,
                    name: p.name,
                    environment: EnvironmentTheme::preset(level_from(&p.level)),
                    cache_schemas: crate::cache::update_schema_names(&url, p.cache_schemas),
                    connection_url: url,
                    read_only: p.read_only,
                    secret_missing: missing,
                    group: p.group,
                    shared_cache: p.shared_cache,
                    pool_max: p.pool_max,
                    pool_idle_secs: p.pool_idle_secs,
                    manual_commit: p.manual_commit,
                    warn_nolock: p.warn_nolock,
                    save_password: p.save_password,
                    login_required: false,
                    has_password: false,
                }
            })
            .collect())
    }

    /// 접속 목록을 저장한다 (비밀번호는 자격 증명 저장소로). 저장소를 쓸 수 없으면 오류 메시지를 돌려주고,
    /// 그 접속은 비밀번호 없이 저장된다.
    /// 자격 증명 저장소 호출은 느리므로(Windows 자격 증명 관리자 등) 알고 있는 값과 다를 때만 쓰거나 지운다.
    pub fn save_profiles(&self, profiles: &[ConnectionProfile], groups: &[String]) -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        let mut persisted = Vec::new();
        for p in profiles {
            let (stripped, secret) = split_secret(&p.connection_url);
            let mut has_secret = false;
            // 비밀번호를 저장하지 않는 접속: 입력받은 비밀번호(메모리)는 쓰지 않고, 예전에 저장한 값이 있으면 지운다
            let secret = if p.save_password { secret } else { None };
            let forget_saved = !p.save_password;
            match &secret {
                Some(s) => {
                    let unchanged = matches!(self.known().get(&p.id), Some(Some(k)) if k == s);
                    if unchanged {
                        has_secret = true;
                    } else {
                        match self.secrets.set(&p.id, s) {
                            Ok(()) => {
                                has_secret = true;
                                self.known().insert(p.id.clone(), Some(s.clone()));
                            }
                            Err(e) => {
                                self.known().remove(&p.id);
                                warnings.push(format!("{}: could not save the password to the OS credential store ({e})", p.name));
                            }
                        }
                    }
                }
                // 비밀번호를 지운 접속은 저장소의 값도 지운다 (비밀번호가 없어서 missing 표시된 접속은 건드리지 않음)
                None if !p.secret_missing || forget_saved => {
                    if !matches!(self.known().get(&p.id), Some(None)) {
                        match self.secrets.delete(&p.id) {
                            Ok(()) => {
                                self.known().insert(p.id.clone(), None);
                            }
                            Err(_) => {
                                self.known().remove(&p.id);
                            }
                        }
                    }
                }
                None => has_secret = true, // 저장소에는 아직 남아 있을 수 있으므로 표시 유지 (저장하는 접속의 missing 표시)
            }
            persisted.push(PersistedProfile {
                id: p.id.clone(),
                name: p.name.clone(),
                level: level_name(&p.environment.level),
                connection_url: stripped,
                read_only: p.read_only,
                cache_schemas: p.cache_schemas.clone(),
                group: p.group.clone(),
                shared_cache: p.shared_cache.clone(),
                pool_max: p.pool_max,
                pool_idle_secs: p.pool_idle_secs,
                manual_commit: p.manual_commit,
                warn_nolock: p.warn_nolock,
                has_secret,
                save_password: p.save_password,
            });
        }
        let file = ConnectionsFile { version: FORMAT_VERSION, groups: groups.to_vec(), connections: persisted };
        let json = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        atomic_write(&self.connections_path(), &json).map_err(|e| e.to_string())?;
        Ok(warnings)
    }

    /// 저장된 그룹 순서
    pub fn load_groups(&self) -> Vec<String> {
        std::fs::read_to_string(self.connections_path())
            .ok()
            .and_then(|t| serde_json::from_str::<ConnectionsFile>(&t).ok())
            .map(|f| f.groups)
            .unwrap_or_default()
    }

    pub fn delete_secret(&self, id: &str) {
        match self.secrets.delete(id) {
            Ok(()) => {
                self.known().insert(id.to_string(), None);
            }
            Err(_) => {
                self.known().remove(id);
            }
        }
    }

    // ---- 스키마 캐시

    fn cache_path(&self, id: &str) -> PathBuf {
        // 접속 id 는 우리가 만든 값이지만 파일 이름으로 쓰기 전에 안전한 문자만 남긴다
        let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        self.cache_dir().join(format!("{safe}.json"))
    }

    pub fn save_cache(&self, id: &str, schemas: &BTreeMap<String, SchemaEntry>) -> Result<(), String> {
        self.save_cache_as(id, id, schemas)
    }

    /// `file_id` 파일에 저장하되 파일 안의 connection_id 는 `owner` (공용 캐시는 `shared:<이름>`)
    pub fn save_cache_as(&self, file_id: &str, owner: &str, schemas: &BTreeMap<String, SchemaEntry>) -> Result<(), String> {
        let file = CacheFile { version: FORMAT_VERSION, connection_id: owner.to_string(), saved_at_ms: now_ms(), schemas: schemas.clone() };
        let json = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
        atomic_write(&self.cache_path(file_id), &json).map_err(|e| e.to_string())
    }

    pub fn load_cache(&self, id: &str) -> Option<BTreeMap<String, SchemaEntry>> {
        let text = std::fs::read_to_string(self.cache_path(id)).ok()?;
        let file: CacheFile = serde_json::from_str(&text).ok()?;
        (file.version == FORMAT_VERSION).then_some(file.schemas)
    }

    pub fn delete_cache(&self, id: &str) {
        let _ = std::fs::remove_file(self.cache_path(id));
        let _ = std::fs::remove_file(self.usage_path(id));
    }

    /// 자동 완성 선택 기록(가중치) 파일. 캐시 파일 옆에 따로 둔다 (선택할 때마다 큰 캐시 파일을 다시 쓰지 않도록).
    /// 확장자가 .json 이 아니라 캐시 파일 목록에는 나오지 않는다
    fn usage_path(&self, id: &str) -> PathBuf {
        self.cache_path(id).with_extension("usage")
    }

    pub fn save_usage(&self, id: &str, usage: &HashMap<String, Usage>) -> Result<(), String> {
        let json = serde_json::to_vec(usage).map_err(|e| e.to_string())?;
        atomic_write(&self.usage_path(id), &json).map_err(|e| e.to_string())
    }

    pub fn load_usage(&self, id: &str) -> HashMap<String, Usage> {
        std::fs::read_to_string(self.usage_path(id)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn delete_all_cache(&self) {
        if let Ok(entries) = std::fs::read_dir(self.cache_dir()) {
            for e in entries.flatten() {
                if e.path().extension().map(|x| x == "json").unwrap_or(false) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// 저장된 캐시 파일 목록
    pub fn list_cache_files(&self) -> Vec<CacheFileInfo> {
        let Ok(entries) = std::fs::read_dir(self.cache_dir()) else { return vec![] };
        let mut out = Vec::new();
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().map(|x| x != "json").unwrap_or(true) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Ok(file) = serde_json::from_str::<CacheFile>(&text) else { continue };
            out.push(CacheFileInfo {
                connection_id: file.connection_id,
                path: path.to_string_lossy().to_string(),
                size_bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
                saved_at_ms: file.saved_at_ms,
                schemas: file.schemas.len(),
                tables: file.schemas.values().map(|s| s.tables.len()).sum(),
            });
        }
        out.sort_by(|a, b| a.connection_id.cmp(&b.connection_id));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{CachedColumn, CachedRoutine, CachedTable};

    #[test]
    fn oracle_tns_alias_and_descriptor_secret_roundtrip() {
        let d = "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=db1)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=ORCL)))";
        for target in ["MY_TNS_ALIAS", d] {
            let url = format!("oracle://scott:ti@ger@{target}");
            let (stripped, secret) = split_secret(&url);
            assert_eq!(stripped, format!("oracle://scott@{target}"));
            assert_eq!(secret.as_deref(), Some("ti@ger"));
            assert_eq!(join_secret(&stripped, "ti@ger"), url);
        }
    }

    #[test]
    fn oracle_tns_admin_query_secret_roundtrip() {
        // 프론트가 만드는 TNS 입력 방법 URL: 경로는 encodeURIComponent 로 인코딩되어 '/', '@', ':' 가 없다
        let url = "oracle://scott:p%40ss@MY_TNS?tns_admin=C%3A%5Coracle%5Cnetwork%5Cadmin";
        let (stripped, secret) = split_secret(url);
        assert_eq!(stripped, "oracle://scott@MY_TNS?tns_admin=C%3A%5Coracle%5Cnetwork%5Cadmin");
        assert_eq!(secret.as_deref(), Some("p%40ss"));
        assert_eq!(join_secret(&stripped, "p%40ss"), url);
    }

    #[test]
    fn splits_and_joins_url_passwords() {
        let (u, p) = split_secret("postgres://test:p%40ss%21@localhost:5432/db?sslmode=require");
        assert_eq!(u, "postgres://test@localhost:5432/db?sslmode=require");
        assert_eq!(p.as_deref(), Some("p%40ss%21"));
        assert_eq!(join_secret(&u, p.as_deref().unwrap()), "postgres://test:p%40ss%21@localhost:5432/db?sslmode=require");

        // 비밀번호에 '@' 가 그대로 들어 있어도 마지막 '@' 가 호스트 경계
        let (u, p) = split_secret("oracle://scott:ti@ger@host:1521/XE");
        assert_eq!((u.as_str(), p.as_deref()), ("oracle://scott@host:1521/XE", Some("ti@ger")));
        assert_eq!(join_secret(&u, "ti@ger"), "oracle://scott:ti@ger@host:1521/XE");
    }

    #[test]
    fn sqlite_cipher_key_is_a_secret() {
        let url = "sqlite://C:/data/a.db?cipher=sqlcipher&legacy=3&key=p%40ss";
        let (u, p) = split_secret(url);
        assert_eq!((u.as_str(), p.as_deref()), ("sqlite://C:/data/a.db?cipher=sqlcipher&legacy=3", Some("p%40ss")));
        assert_eq!(join_secret(&u, "p%40ss"), url);
        // 키가 가운데 있어도 분리하고, 다시 붙이면 끝에 온다
        let (u, p) = split_secret("sqlite://a.db?key=k&cipher=chacha20");
        assert_eq!((u.as_str(), p.as_deref()), ("sqlite://a.db?cipher=chacha20", Some("k")));
        assert_eq!(join_secret(&u, "k"), "sqlite://a.db?cipher=chacha20&key=k");
        // 키가 없는 암호화 URL 과 일반 SQLite URL
        assert_eq!(split_secret("sqlite://a.db?cipher=chacha20"), ("sqlite://a.db?cipher=chacha20".to_string(), None));
        assert_eq!(split_secret("sqlite://a?b.db"), ("sqlite://a?b.db".to_string(), None));
        assert_eq!(join_secret("sqlite://a.db", "k"), "sqlite://a.db");
    }

    #[test]
    fn plain_secret_decodes_special_characters() {
        let plain = |u: &str| plain_secret(u);
        // 화면의 encodeURIComponent 가 만드는 값
        assert_eq!(plain("postgres://u:p%40s%3As%2F%25%20%2B%ED%95%9C%26@h/d").as_deref(), Some("p@s:s/% +한&"));
        assert_eq!(plain("mysql://u:a+b%zz%4@h/d").as_deref(), Some("a+b%zz%4"));
        assert_eq!(plain("oracle://scott:ti@ger@MY_TNS?tns_admin=C%3A%5Cadmin").as_deref(), Some("ti@ger"));
        assert_eq!(plain("sqlite://a.db?cipher=chacha20&key=k%2B1+2%26").as_deref(), Some("k+1 2&"));
        assert_eq!(plain("Server=db;User Id=sa;Password=a%40b+c").as_deref(), Some("a%40b+c"));
        assert_eq!((plain("postgres://u@h/d"), plain("postgres://u:@h/d"), plain("sqlite://a.db")), (None, None, None));
    }

    #[test]
    fn urls_without_password_are_untouched() {
        for url in ["sqlite://data/demo.db", "mysql://root@localhost/db", "oracle://localhost:1521/xe", "mssql://sa@host"] {
            assert_eq!(split_secret(url), (url.to_string(), None), "{url}");
        }
    }

    #[test]
    fn ado_connection_strings() {
        let (u, p) = split_secret("Server=tcp:db,1433;Database=app;User Id=sa;Password=s;ecret;Encrypt=true");
        // 세미콜론 구분이므로 비밀번호는 첫 `;` 까지
        assert_eq!(p.as_deref(), Some("s"));
        assert!(!u.to_lowercase().contains("password="));
        let (u, p) = split_secret("Server=db;User Id=sa;Pwd=pw");
        assert_eq!((u.as_str(), p.as_deref()), ("Server=db;User Id=sa", Some("pw")));
        assert_eq!(join_secret(&u, "pw"), "Server=db;User Id=sa;Password=pw");
    }

    fn profile(id: &str, url: &str) -> ConnectionProfile {
        ConnectionProfile {
            id: id.into(),
            name: format!("name-{id}"),
            environment: EnvironmentTheme::preset(EnvironmentLevel::Production),
            connection_url: url.into(),
            read_only: true,
            cache_schemas: vec!["HR".into()],
            shared_cache: None,
            pool_max: Some(3),
            pool_idle_secs: None,
            manual_commit: false,
            warn_nolock: false,
            save_password: true,
            login_required: false,
            has_password: false,
            secret_missing: false,
            group: Some("Prod".into()),
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dbtool-store-{tag}-{}", now_ms()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// 캐시 대상 스키마를 `default` 로 저장해 둔 SQLite 접속은 `main` 으로 읽는다 (다른 DB 는 그대로)
    #[test]
    fn old_sqlite_schema_name_in_saved_profiles_becomes_main() {
        let dir = temp_dir("old-sqlite-schema");
        let store = Store::new(dir.clone(), Arc::new(MemorySecretStore::default()));
        let mut profiles = vec![profile("a", "sqlite://x.db"), profile("b", "mysql://u@h/d")];
        for p in &mut profiles {
            p.cache_schemas = vec!["default".into()];
        }
        store.save_profiles(&profiles, &[]).unwrap();
        let loaded = store.load_profiles().unwrap();
        assert_eq!(loaded[0].cache_schemas, ["main"]);
        assert_eq!(loaded[1].cache_schemas, ["default"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profiles_round_trip_without_password_in_file() {
        let dir = temp_dir("rt");
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Store::new(dir.clone(), secrets.clone());
        let profiles = vec![profile("a", "postgres://u:pw%21@h:5432/d"), profile("b", "sqlite://x.db")];
        assert!(store.save_profiles(&profiles, &["Prod".to_string(), "Empty".to_string()]).unwrap().is_empty());

        let text = std::fs::read_to_string(store.connections_path()).unwrap();
        assert!(!text.contains("pw%21"), "password must not be written to the file");
        assert!(text.contains("postgres://u@h:5432/d"));

        let loaded = store.load_profiles().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].connection_url, "postgres://u:pw%21@h:5432/d");
        assert_eq!(loaded[0].environment.level, EnvironmentLevel::Production);
        assert!(loaded[0].read_only && loaded[0].cache_schemas == vec!["HR".to_string()]);
        assert!(!loaded[0].secret_missing && !loaded[1].secret_missing);
        assert_eq!(loaded[0].group.as_deref(), Some("Prod"));
        assert_eq!(store.load_groups(), vec!["Prod".to_string(), "Empty".to_string()]);

        // 자격 증명 저장소에서 사라지면 missing 으로 표시하고 비밀번호 없는 URL 로 로드
        secrets.delete("a").unwrap();
        let loaded = store.load_profiles().unwrap();
        assert!(loaded[0].secret_missing);
        assert_eq!(loaded[0].connection_url, "postgres://u@h:5432/d");

        // 다시 저장해도 missing 접속의 표시가 유지되고 다른 접속은 영향받지 않는다
        store.save_profiles(&loaded, &[]).unwrap();
        assert!(store.load_profiles().unwrap()[0].secret_missing);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unsaved_passwords_stay_out_of_the_file_and_the_credential_store() {
        let dir = temp_dir("nosave");
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Store::new(dir.clone(), secrets.clone());
        // 처음에는 저장하는 접속으로 저장 → 저장소에 들어간다
        let mut p = profile("a", "postgres://u:pw%21@h:5432/d");
        store.save_profiles(&[p.clone()], &[]).unwrap();
        assert_eq!(secrets.get("a").unwrap().as_deref(), Some("pw%21"));
        // 저장하지 않음으로 바꾸면 메모리의 비밀번호는 남겨도 저장소에서는 지운다
        p.save_password = false;
        store.save_profiles(&[p.clone()], &[]).unwrap();
        assert_eq!(secrets.get("a").unwrap(), None);
        let text = std::fs::read_to_string(store.connections_path()).unwrap();
        assert!(!text.contains("pw%21"));
        assert!(text.contains("\"save_password\": false"));
        // 다시 불러오면 비밀번호 없이, 저장하지 않는 접속으로 (missing 표시 아님)
        let loaded = store.load_profiles().unwrap();
        assert_eq!(loaded[0].connection_url, "postgres://u@h:5432/d");
        assert!(!loaded[0].save_password && !loaded[0].secret_missing);
        // 화면으로 보내는 프로필은 입력이 필요하다고 표시하고, 메모리에 비밀번호가 있으면 표시하지 않는다
        assert!(crate::secrets::public_profile(&loaded[0]).login_required);
        assert!(!crate::secrets::public_profile(&p).login_required);
        // 일반 SQLite 파일은 비밀번호가 없어도 입력을 묻지 않는다. 암호화 SQLite 는 키를 묻는다
        let mut s = profile("s", "sqlite://x.db");
        s.save_password = false;
        assert!(!crate::secrets::public_profile(&s).login_required);
        s.connection_url = "sqlite://x.db?cipher=chacha20".into();
        assert!(crate::secrets::public_profile(&s).login_required);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_files_keep_saving_passwords() {
        // save_password 가 없는 예전 파일은 저장하는 접속으로 읽는다
        let p: PersistedProfile = serde_json::from_str(r#"{"id":"a","name":"n","level":"local","connection_url":"postgres://u@h/d","has_secret":true}"#).unwrap();
        assert!(p.save_password);
    }

    #[test]
    fn removing_the_password_deletes_the_stored_secret() {
        let dir = temp_dir("rm");
        let secrets = Arc::new(MemorySecretStore::default());
        let store = Store::new(dir.clone(), secrets.clone());
        store.save_profiles(&[profile("a", "mysql://u:pw@h/d")], &[]).unwrap();
        assert!(secrets.get("a").unwrap().is_some());
        store.save_profiles(&[profile("a", "mysql://u@h/d")], &[]).unwrap();
        assert!(secrets.get("a").unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[should_panic(expected = "OS credential store")]
    fn tests_cannot_open_the_os_credential_store() {
        OsSecretStore::open();
    }

    #[test]
    fn only_cargo_test_executables_are_refused() {
        for (path, refused) in [
            ("/w/target/debug/deps/http_api_test-0123456789abcdef.exe", true),
            ("/w/target/release/deps/db_server-0123456789abcdef", true),
            ("/w/target/debug/build/db-server/ef52f10953c86e4b/out/db_server-ef52f10953c86e4b.exe", true),
            ("/w/target/debug/build/db-server/cd3753d71ebfebc5/out/http_api_test-cd3753d71ebfebc5.exe", true),
            ("/w/target/release/build/db-server/ef52f10953c86e4b/out/db_server-ef52f10953c86e4b", true),
            ("/w/target/debug/build/db-server/ef52f10953c86e4b/out/db_server-cd3753d71ebfebc5.exe", false),
            ("/opt/out/db-desktop-ef52f10953c86e4b", false),
            ("/opt/ef52f10953c86e4b/out/db-desktop", false),
            ("/w/target/debug/db-on-rust.exe", false),
            ("/w/target/release/db-on-rust.exe", false),
            ("/w/target/debug/db-server.exe", false),
            ("/w/target/release/db-desktop.exe", false),
            ("/Applications/db-on-rust.app/Contents/MacOS/db-desktop", false),
            ("/opt/deps/db-desktop", false),
            ("", false),
        ] {
            assert_eq!(is_cargo_test_exe(Path::new(path)), refused, "{path}");
        }
        assert!(is_cargo_test_exe(&std::env::current_exe().unwrap()));
    }

    /// 쓰기/삭제 호출 횟수를 세는 자격 증명 저장소
    #[derive(Debug, Default)]
    struct CountingSecretStore {
        inner: MemorySecretStore,
        writes: std::sync::atomic::AtomicUsize,
    }

    impl SecretStore for CountingSecretStore {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            self.inner.get(key)
        }
        fn set(&self, key: &str, secret: &str) -> Result<(), String> {
            self.writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.set(key, secret)
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.delete(key)
        }
        fn name(&self) -> &'static str {
            "counting"
        }
    }

    #[test]
    fn unchanged_secrets_are_not_rewritten() {
        use std::sync::atomic::Ordering::SeqCst;
        let dir = temp_dir("skip");
        let secrets = Arc::new(CountingSecretStore::default());
        let store = Store::new(dir.clone(), secrets.clone());
        let mut profiles: Vec<ConnectionProfile> =
            (0..100).map(|i| profile(&format!("c{i}"), &format!("postgres://u:pw{i}@h/d"))).collect();
        profiles.push(profile("nopw", "sqlite://x.db"));
        store.save_profiles(&profiles, &[]).unwrap();
        assert_eq!(secrets.writes.load(SeqCst), 101, "first save writes every secret and deletes the empty one");

        // 같은 목록 다시 저장: 자격 증명 저장소 호출 없음
        store.save_profiles(&profiles, &[]).unwrap();
        assert_eq!(secrets.writes.load(SeqCst), 101);

        // 한 접속의 비밀번호만 바꾸면 그 접속만 쓴다
        profiles[5].connection_url = "postgres://u:changed@h/d".into();
        store.save_profiles(&profiles, &[]).unwrap();
        assert_eq!(secrets.writes.load(SeqCst), 102);
        assert_eq!(secrets.get("c5").unwrap().as_deref(), Some("changed"));

        // 새 Store 가 파일에서 로드한 뒤 저장해도 다시 쓰지 않는다
        let store2 = Store::new(dir.clone(), secrets.clone());
        let loaded = store2.load_profiles().unwrap();
        store2.save_profiles(&loaded, &[]).unwrap();
        assert_eq!(secrets.writes.load(SeqCst), 102);

        // 지운 뒤 다시 저장하면 다시 쓴다
        store2.delete_secret("c0");
        store2.save_profiles(&profiles, &[]).unwrap();
        assert_eq!(secrets.get("c0").unwrap().as_deref(), Some("pw0"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn client_state_round_trip_and_key_filter() {
        let dir = temp_dir("client-state");
        let store = Store::new(dir.clone(), Arc::new(MemorySecretStore::default()));
        assert!(store.load_client_state().is_empty());
        let mut c = BTreeMap::new();
        c.insert("dbms.tabs.v1".to_string(), Some("{\"tabs\":[]}".to_string()));
        c.insert("dbms.lang".to_string(), Some("ko".to_string()));
        c.insert("../evil".to_string(), Some("x".to_string()));
        c.insert("other".to_string(), Some("x".to_string()));
        store.update_client_state(c).unwrap();
        let s = store.load_client_state();
        assert_eq!(s.keys().cloned().collect::<Vec<_>>(), vec!["dbms.lang".to_string(), "dbms.tabs.v1".to_string()]);
        // 일부만 갱신해도 나머지는 유지, None 은 삭제
        let mut c = BTreeMap::new();
        c.insert("dbms.lang".to_string(), None);
        store.update_client_state(c).unwrap();
        let s = store.load_client_state();
        assert_eq!(s.get("dbms.tabs.v1").map(String::as_str), Some("{\"tabs\":[]}"));
        assert!(!s.contains_key("dbms.lang"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_state_reports_too_large_values_and_keeps_the_rest() {
        let dir = temp_dir("client-state-large");
        let store = Store::new(dir.clone(), Arc::new(MemorySecretStore::default()));
        let set = |k: &str, v: String| BTreeMap::from([(k.to_string(), Some(v))]);
        assert!(store.update_client_state(set("dbms.tabs.v1", "old".into())).unwrap().is_empty());
        let mut c = set("dbms.tabs.v1", "x".repeat(CLIENT_STATE_MAX_VALUE + 1));
        c.insert("dbms.lang".into(), Some("ko".into()));
        assert_eq!(store.update_client_state(c).unwrap(), vec!["dbms.tabs.v1".to_string()]);
        let s = store.load_client_state();
        assert_eq!(s.get("dbms.tabs.v1").map(String::as_str), Some("old"));
        assert_eq!(s.get("dbms.lang").map(String::as_str), Some("ko"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_bodies_round_trip_and_reject_paths() {
        let dir = temp_dir("tab-bodies");
        let store = Store::new(dir.clone(), Arc::new(MemorySecretStore::default()));
        let text = "\u{feff}-- 사원\r\nSELECT 1;\n";
        store.save_tab_body("tab-a_1", text).unwrap();
        for bad in ["../evil", "tab-../evil", "tab-a/b", "tab-a\\b", "tab-a.b", "other", ""] {
            assert!(store.save_tab_body(bad, "x").is_err(), "{bad}");
        }
        let ids = ["tab-a_1", "tab-missing", "../connections"].map(String::from);
        let got = store.load_tab_bodies(&ids).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got["tab-a_1"], text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn orphan_tab_bodies_are_removed_only_when_old_and_unlisted() {
        let dir = temp_dir("tab-orphans");
        let store = Store::new(dir.clone(), Arc::new(MemorySecretStore::default()));
        let zero = std::time::Duration::ZERO;
        let ids = ["tab-live", "tab-closed"].map(String::from);
        for id in &ids {
            store.save_tab_body(id, "x").unwrap();
        }
        // 탭 목록이 없으면 지우지 않는다
        store.remove_orphan_tab_bodies_older_than(zero);
        assert_eq!(store.load_tab_bodies(&ids).unwrap().len(), 2);
        let list = "{\"tabs\":[{\"id\":\"tab-live\"}]}".to_string();
        store.update_client_state(BTreeMap::from([("dbms.tabs.v2".to_string(), Some(list))])).unwrap();
        // 최근 파일은 남긴다
        store.remove_orphan_tab_bodies();
        assert_eq!(store.load_tab_bodies(&ids).unwrap().len(), 2);
        store.remove_orphan_tab_bodies_older_than(zero);
        assert_eq!(store.load_tab_bodies(&ids).unwrap().into_keys().collect::<Vec<_>>(), vec!["tab-live".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_files_round_trip_and_list() {
        let dir = temp_dir("cache");
        let store = Store::new(dir.clone(), Arc::new(MemorySecretStore::default()));
        let mut schemas = BTreeMap::new();
        schemas.insert(
            "HR".to_string(),
            SchemaEntry {
                tables: vec![CachedTable {
                    name: "EMP".into(),
                    schema: "HR".into(),
                    is_view: false,
                    columns: vec![CachedColumn { name: "ID".into(), type_name: "NUMBER".into(), is_pk: true, nullable: false }],
                    details: None,
                }],
                routines: Some(vec![CachedRoutine {
                    name: "GET_SAL".into(),
                    schema: "HR".into(),
                    is_function: true,
                    valid: true,
                    params: None,
                    last_ddl: Some("2026-11-12T10:00:00".into()),
                    source: Some("CREATE OR REPLACE FUNCTION GET_SAL ...".into()),
                }]),
                synonyms: None,
                packages: None,
                sequences: None,
                loaded_at_ms: 42,
                error: None,
            },
        );
        store.save_cache("conn-1", &schemas).unwrap();
        let loaded = store.load_cache("conn-1").unwrap();
        assert_eq!(loaded["HR"].tables[0].columns[0].name, "ID");
        let routines = loaded["HR"].routines.as_ref().unwrap();
        assert_eq!((routines[0].name.as_str(), routines[0].is_function), ("GET_SAL", true));
        assert!(routines[0].source.as_deref().is_some_and(|s| s.starts_with("CREATE")));
        assert_eq!(loaded["HR"].loaded_at_ms, 42);

        let list = store.list_cache_files();
        assert_eq!((list.len(), list[0].schemas, list[0].tables), (1, 1, 1));
        store.delete_cache("conn-1");
        assert!(store.load_cache("conn-1").is_none() && store.list_cache_files().is_empty());
        // 손상된 파일은 무시
        std::fs::create_dir_all(store.cache_dir()).unwrap();
        std::fs::write(store.cache_dir().join("bad.json"), "{not json").unwrap();
        assert!(store.load_cache("bad").is_none() && store.list_cache_files().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
