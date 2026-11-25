//! 접속 정보 입력용 파일 브라우저 (SQLite DB 파일, Oracle tnsnames.ora 위치).
//!
//! 서버(= 앱을 실행하는 PC)의 폴더 목록을 돌려준다. 파일 내용은 읽지 않고 이름·종류·크기만 본다.
//! 원격 허용 모드(접근 토큰 사용)에서는 서버 PC 의 폴더 구조가 드러나므로 쓰지 않는다 (403).

use axum::extract::Json;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// 파일 브라우저를 쓸 수 있는지 (원격 허용 모드면 false). build_app 에서 정한다
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// 한 폴더에서 돌려주는 최대 항목 수
const MAX_ENTRIES: usize = 5000;

#[derive(Deserialize)]
pub struct ListRequest {
    /// 볼 폴더 또는 파일 (파일이면 그 파일이 있는 폴더). 비우면 서버의 작업 폴더
    #[serde(default)]
    pub path: Option<String>,
    /// 보여 줄 파일 확장자 (소문자, 점 없이). 비우면 모든 파일
    #[serde(default)]
    pub exts: Vec<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    /// 파일 크기 (바이트, 폴더는 None)
    pub size: Option<u64>,
}

#[derive(Serialize, Debug, Default)]
pub struct ListResponse {
    /// 실제로 보여 준 폴더 (절대 경로)
    pub path: String,
    pub parent: Option<String>,
    /// 경로 구분자 (`\` 또는 `/`)
    pub sep: String,
    pub entries: Vec<Entry>,
    /// 드라이브/루트 목록 (Windows: `C:\` 등)
    pub roots: Vec<String>,
    /// 요청한 경로가 파일이었으면 그 파일 이름 (목록에서 선택해 둔다)
    pub selected: Option<String>,
    /// 항목이 많아 잘랐는지
    pub truncated: bool,
    pub error: Option<String>,
}

/// Windows 의 `\\?\` 확장 경로 접두사를 뗀다 (canonicalize 결과를 사람이 읽는 경로로)
fn display(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s),
    }
}

fn roots() -> Vec<String> {
    if cfg!(windows) {
        (b'A'..=b'Z').map(|d| format!("{}:\\", d as char)).filter(|r| Path::new(r).exists()).collect()
    } else {
        vec!["/".to_string()]
    }
}

/// 요청 경로에서 볼 폴더를 정한다: 파일이면 부모, 없는 경로면 있는 상위 폴더까지 올라간다
fn resolve(path: Option<&str>) -> (PathBuf, Option<String>) {
    let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let raw = path.map(str::trim).filter(|s| !s.is_empty());
    let Some(raw) = raw else { return (base, None) };
    // sqlite://경로 처럼 붙여 넣은 값도 받아 준다
    let raw = raw.strip_prefix("sqlite://").unwrap_or(raw);
    let mut p = PathBuf::from(raw);
    if p.is_relative() {
        p = base.join(p);
    }
    if p.is_file() {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string());
        return (p.parent().map(Path::to_path_buf).unwrap_or(base), name);
    }
    while !p.is_dir() {
        match p.parent() {
            Some(up) => p = up.to_path_buf(),
            None => return (base, None),
        }
    }
    (p, None)
}

pub fn list_dir(path: Option<&str>, exts: &[String]) -> ListResponse {
    let (dir, selected) = resolve(path);
    let dir = dir.canonicalize().unwrap_or(dir);
    let mut out = ListResponse {
        path: display(&dir),
        parent: dir.parent().map(display),
        sep: std::path::MAIN_SEPARATOR.to_string(),
        roots: roots(),
        selected,
        ..Default::default()
    };
    let read = match std::fs::read_dir(&dir) {
        Ok(r) => r,
        Err(e) => {
            out.error = Some(e.to_string());
            return out;
        }
    };
    let exts: Vec<String> = exts.iter().map(|e| e.trim_start_matches('.').to_lowercase()).filter(|e| !e.is_empty()).collect();
    for item in read.flatten() {
        if out.entries.len() >= MAX_ENTRIES {
            out.truncated = true;
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        // 링크는 따라가서 종류를 본다. 읽을 수 없는 항목은 건너뛴다
        let Ok(meta) = std::fs::metadata(item.path()) else { continue };
        if meta.is_dir() {
            out.entries.push(Entry { name, dir: true, size: None });
        } else {
            let ext = Path::new(&name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if exts.is_empty() || exts.contains(&ext) {
                out.entries.push(Entry { name, dir: false, size: Some(meta.len()) });
            }
        }
    }
    // 폴더 먼저, 이름순 (대소문자 무시)
    out.entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

pub async fn list(Json(req): Json<ListRequest>) -> Result<Json<ListResponse>, (StatusCode, String)> {
    if !ENABLED.load(Ordering::Relaxed) {
        return Err((StatusCode::FORBIDDEN, "the file browser is disabled in remote access mode".to_string()));
    }
    let path = req.path.clone();
    let exts = req.exts.clone();
    let resp = tokio::task::spawn_blocking(move || list_dir(path.as_deref(), &exts))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(resp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_dirs_first_filters_extensions_and_resolves_files_and_missing_paths() {
        let dir = std::env::temp_dir().join(format!("dbtool-fs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("b.db"), b"x").unwrap();
        std::fs::write(dir.join("A.SQLITE"), b"xy").unwrap();
        std::fs::write(dir.join("notes.txt"), b"z").unwrap();

        let exts = vec!["db".to_string(), ".sqlite".to_string()];
        let r = list_dir(Some(dir.to_str().unwrap()), &exts);
        let names: Vec<(&str, bool)> = r.entries.iter().map(|e| (e.name.as_str(), e.dir)).collect();
        assert_eq!(names, vec![("sub", true), ("A.SQLITE", false), ("b.db", false)]);
        assert_eq!(r.entries[1].size, Some(2));
        assert!(r.parent.is_some() && r.error.is_none());
        assert_eq!(list_dir(Some(dir.to_str().unwrap()), &[]).entries.len(), 4, "no filter shows every file");

        // 파일 경로 → 그 폴더 + 선택, sqlite:// 접두사도 받음
        let file = format!("sqlite://{}", dir.join("b.db").to_string_lossy());
        let r = list_dir(Some(&file), &exts);
        assert_eq!(r.selected.as_deref(), Some("b.db"));
        assert_eq!(r.path, display(&dir.canonicalize().unwrap()));
        // 없는 경로 → 있는 상위 폴더
        let r = list_dir(Some(dir.join("nope").join("x.db").to_str().unwrap()), &exts);
        assert_eq!(r.path, display(&dir.canonicalize().unwrap()));
        assert!(!roots().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
