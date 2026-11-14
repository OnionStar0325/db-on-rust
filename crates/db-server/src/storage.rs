//! 저장소 관리 API: 데이터 폴더 정보, 캐시 파일 관리, 접속 내보내기/가져오기.

use axum::extract::{Json, State};
use axum::http::StatusCode;
use db_core::ConnectionProfile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::cache::ukey;
use crate::store::{level_name, split_secret, CacheFileInfo};
use crate::{persist_profiles, AppState, ProfileInput};

type ApiError = (StatusCode, String);

// ---------------------------------------------------------------- 정보

#[derive(Serialize)]
pub struct CacheFileView {
    #[serde(flatten)]
    info: CacheFileInfo,
    connection_name: Option<String>,
}

#[derive(Serialize)]
pub struct StorageInfo {
    /// 파일 저장이 켜져 있는지 (데스크톱은 기본 켜짐, 웹 빌드는 `--persist`)
    persist: bool,
    desktop: bool,
    data_dir: String,
    connections_file: Option<String>,
    cache_dir: Option<String>,
    /// 비밀번호 보관 위치 (os-keyring 등)
    secret_store: Option<String>,
    warnings: Vec<String>,
    cache_files: Vec<CacheFileView>,
}

// ---------------------------------------------------------------- 화면 상태 (에디터 탭/설정/언어)

#[derive(Serialize)]
pub struct ClientState {
    /// 파일 저장이 켜져 있는지. 꺼져 있으면 브라우저 저장소만 쓴다
    persist: bool,
    values: std::collections::BTreeMap<String, String>,
}

/// 저장된 화면 상태. 파일 저장이 꺼져 있으면 `persist: false` (프론트는 localStorage 만 사용)
pub async fn get_client_state(State(state): State<AppState>) -> Json<ClientState> {
    match &state.store {
        Some(s) => Json(ClientState { persist: true, values: s.load_client_state() }),
        None => Json(ClientState { persist: false, values: Default::default() }),
    }
}

/// 화면 상태 일부를 저장한다 (`{ key: value | null }`, null 은 삭제)
pub async fn put_client_state(
    State(state): State<AppState>,
    Json(changes): Json<std::collections::BTreeMap<String, Option<String>>>,
) -> Result<StatusCode, ApiError> {
    let Some(store) = &state.store else { return Ok(StatusCode::NO_CONTENT) };
    store.update_client_state(changes).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn storage_info(State(state): State<AppState>) -> Json<StorageInfo> {
    let names: std::collections::HashMap<String, String> =
        state.profiles.lock().unwrap().iter().map(|p| (p.id.clone(), p.name.clone())).collect();
    let (connections_file, cache_dir, secret_store, cache_files) = match &state.store {
        Some(s) => (
            Some(s.connections_path().to_string_lossy().to_string()),
            Some(s.cache_dir().to_string_lossy().to_string()),
            Some(s.secret_store_name().to_string()),
            s.list_cache_files()
                .into_iter()
                .map(|info| CacheFileView {
                    // 공용 캐시 파일은 "shared:<이름>"
                    connection_name: names
                        .get(&info.connection_id)
                        .cloned()
                        .or_else(|| crate::cache::shared_name(&info.connection_id).map(|n| format!("[shared] {n}"))),
                    info,
                })
                .collect(),
        ),
        None => (None, None, None, vec![]),
    };
    Json(StorageInfo {
        persist: state.store.is_some(),
        desktop: state.desktop,
        data_dir: state.data_dir.to_string_lossy().to_string(),
        connections_file,
        cache_dir,
        secret_store,
        warnings: state.storage_warnings.lock().unwrap().clone(),
        cache_files,
    })
}

// ---------------------------------------------------------------- 폴더 열기

fn open_in_file_manager(path: &Path, select: bool) {
    let mut cmd;
    if cfg!(windows) {
        cmd = std::process::Command::new("explorer");
        if select {
            cmd.arg(format!("/select,{}", path.display()));
        } else {
            cmd.arg(path);
        }
    } else if cfg!(target_os = "macos") {
        cmd = std::process::Command::new("open");
        if select {
            cmd.arg("-R");
        }
        cmd.arg(path);
    } else {
        cmd = std::process::Command::new("xdg-open");
        cmd.arg(if select { path.parent().unwrap_or(path) } else { path });
    }
    let _ = cmd.spawn();
}

/// 데이터 폴더를 파일 탐색기로 연다. 서버 PC 에서만 의미가 있으므로 데스크톱 앱에서만 허용한다.
pub async fn open_data_folder(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    if !state.desktop {
        return Err((StatusCode::FORBIDDEN, "opening folders is only available in the desktop app".into()));
    }
    open_in_file_manager(&state.data_dir, false);
    Ok(StatusCode::NO_CONTENT)
}

/// 마지막으로 내보낸 파일의 위치를 파일 탐색기에서 보여 준다 (데스크톱 전용).
pub async fn reveal_export(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    if !state.desktop {
        return Err((StatusCode::FORBIDDEN, "only available in the desktop app".into()));
    }
    match state.last_export.lock().unwrap().clone() {
        Some(p) if p.exists() => {
            open_in_file_manager(&p, true);
            Ok(StatusCode::NO_CONTENT)
        }
        _ => Err((StatusCode::NOT_FOUND, "no exported file".into())),
    }
}

// ---------------------------------------------------------------- 캐시 파일 관리

#[derive(Deserialize)]
pub struct CacheDeleteRequest {
    /// 생략하면 모든 접속의 캐시
    #[serde(default)]
    connection_id: Option<String>,
}

/// 캐시 파일과 메모리의 캐시를 함께 삭제한다 (다음에 필요할 때 DB 에서 다시 읽는다).
pub async fn delete_cache(State(state): State<AppState>, Json(req): Json<CacheDeleteRequest>) -> StatusCode {
    let profiles = state.profiles.lock().unwrap().clone();
    match &req.connection_id {
        Some(id) => {
            if let Some(p) = profiles.iter().find(|p| &p.id == id) {
                state.cache.lock().unwrap().remove(&ukey(&p.connection_url));
            }
            if let Some(store) = &state.store {
                store.delete_cache(id);
            }
        }
        None => {
            state.cache.lock().unwrap().clear();
            if let Some(store) = &state.store {
                store.delete_all_cache();
            }
        }
    }
    StatusCode::NO_CONTENT
}

// ---------------------------------------------------------------- 내보내기 / 가져오기

const EXPORT_FORMAT: &str = "dbtool-connections";

#[derive(Deserialize)]
pub struct ExportRequest {
    /// true 면 URL 에 비밀번호를 포함한다 (평문)
    #[serde(default)]
    include_passwords: bool,
}

fn build_export(state: &AppState, include_passwords: bool) -> serde_json::Value {
    let profiles = state.profiles.lock().unwrap().clone();
    let entries: Vec<serde_json::Value> = profiles
        .iter()
        .map(|p| {
            let url = if include_passwords { p.connection_url.clone() } else { split_secret(&p.connection_url).0 };
            serde_json::json!({
                "name": p.name,
                "level": level_name(&p.environment.level),
                "connection_url": url,
                "read_only": p.read_only,
                "cache_schemas": p.cache_schemas,
                "group": p.group,
                "shared_cache": p.shared_cache,
                "pool_max": p.pool_max,
                "pool_idle_secs": p.pool_idle_secs,
                "manual_commit": p.manual_commit,
            })
        })
        .collect();
    serde_json::json!({
        "format": EXPORT_FORMAT,
        "version": 1,
        "exported_at_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
        "includes_passwords": include_passwords,
        "connections": entries,
    })
}

pub async fn export_connections(State(state): State<AppState>, Json(req): Json<ExportRequest>) -> Json<serde_json::Value> {
    Json(build_export(&state, req.include_passwords))
}

#[derive(Serialize)]
pub struct ExportFileResponse {
    path: String,
}

fn downloads_dir(state: &AppState) -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    home.map(|h| h.join("Downloads")).filter(|d| d.is_dir()).unwrap_or_else(|| state.data_dir.join("exports"))
}

/// 데스크톱: 웹뷰의 파일 다운로드에 의존하지 않고 다운로드 폴더에 직접 파일로 저장한다.
pub async fn export_connections_file(
    State(state): State<AppState>,
    Json(req): Json<ExportRequest>,
) -> Result<Json<ExportFileResponse>, ApiError> {
    if !state.desktop {
        return Err((StatusCode::FORBIDDEN, "only available in the desktop app".into()));
    }
    let dir = downloads_dir(&state);
    std::fs::create_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = dir.join(format!("dbtool-connections-{stamp}.json"));
    let json = serde_json::to_vec_pretty(&build_export(&state, req.include_passwords))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    std::fs::write(&path, json).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.last_export.lock().unwrap() = Some(path.clone());
    Ok(Json(ExportFileResponse { path: path.to_string_lossy().to_string() }))
}

/// 결과 내보내기 파일 최대 크기 (요청 본문 한도)
pub const EXPORT_MAX_BYTES: usize = 512 * 1024 * 1024;

#[derive(Deserialize)]
pub struct SaveExportRequest {
    /// 파일 이름 앞부분 (테이블/접속 이름 등). 안전한 문자만 남기고 시각을 붙인다.
    name: String,
    /// "csv", "json" 또는 "md"
    ext: String,
    content: String,
}

/// 파일 이름에 쓸 수 있는 문자만 남긴다 (경로 구분자, 예약 문자 제거)
fn safe_file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(60)
        .collect();
    let stem = stem.trim_matches('_').to_string();
    if stem.is_empty() { "result".to_string() } else { stem }
}

/// 데스크톱: 쿼리 결과 내보내기를 다운로드 폴더에 파일로 저장한다 (웹뷰 다운로드에 의존하지 않음).
pub async fn save_export_file(
    State(state): State<AppState>,
    Json(req): Json<SaveExportRequest>,
) -> Result<Json<ExportFileResponse>, ApiError> {
    if !state.desktop {
        return Err((StatusCode::FORBIDDEN, "only available in the desktop app".into()));
    }
    if !matches!(req.ext.as_str(), "csv" | "json" | "md") {
        return Err((StatusCode::BAD_REQUEST, "ext must be csv, json or md".into()));
    }
    let dir = downloads_dir(&state);
    std::fs::create_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = dir.join(format!("{}-{stamp}.{}", safe_file_stem(&req.name), req.ext));
    std::fs::write(&path, req.content.as_bytes()).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.last_export.lock().unwrap() = Some(path.clone());
    Ok(Json(ExportFileResponse { path: path.to_string_lossy().to_string() }))
}

#[derive(Deserialize)]
pub struct ImportRequest {
    data: serde_json::Value,
}

#[derive(Serialize)]
pub struct ImportResult {
    created: usize,
    /// 같은 이름과 같은 접속 주소가 이미 있어 건너뛴 수
    skipped: usize,
    errors: Vec<String>,
}

pub async fn import_connections(
    State(state): State<AppState>,
    Json(req): Json<ImportRequest>,
) -> Result<Json<ImportResult>, ApiError> {
    let bad = |m: &str| (StatusCode::BAD_REQUEST, m.to_string());
    if req.data.get("format").and_then(|v| v.as_str()) != Some(EXPORT_FORMAT) {
        return Err(bad("not a db-on-rust connections file"));
    }
    let Some(items) = req.data.get("connections").and_then(|v| v.as_array()) else {
        return Err(bad("the file has no connections"));
    };

    let mut result = ImportResult { created: 0, skipped: 0, errors: vec![] };
    for (i, item) in items.iter().enumerate() {
        let input: ProfileInput = match serde_json::from_value(item.clone()) {
            Ok(v) => v,
            Err(e) => {
                result.errors.push(format!("#{}: {e}", i + 1));
                continue;
            }
        };
        let id = crate::new_profile_id();
        let profile: ConnectionProfile = match crate::build_profile(id, input) {
            Ok(p) => p,
            Err((_, msg)) => {
                result.errors.push(format!("#{}: {msg}", i + 1));
                continue;
            }
        };
        crate::ensure_group(&state, &profile.group);
        let mut list = state.profiles.lock().unwrap();
        let duplicate = list.iter().any(|p| p.name == profile.name && ukey(&p.connection_url) == ukey(&profile.connection_url));
        if duplicate {
            result.skipped += 1;
        } else {
            list.push(profile);
            result.created += 1;
        }
    }
    persist_profiles(&state).await;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::safe_file_stem;

    #[test]
    fn file_stem_strips_path_and_reserved_chars() {
        assert_eq!(safe_file_stem("users"), "users");
        assert_eq!(safe_file_stem("../../etc/passwd"), "etc_passwd");
        assert_eq!(safe_file_stem(r"C:\x:y*z?"), "C__x_y_z");
        assert_eq!(safe_file_stem("고객 목록"), "고객_목록");
        assert_eq!(safe_file_stem("///"), "result");
        assert_eq!(safe_file_stem(""), "result");
        assert_eq!(safe_file_stem(&"a".repeat(100)).len(), 60);
    }
}
