//! 저장소 관리 API: 데이터 폴더 정보, 캐시 파일 관리, 접속 내보내기/가져오기.

use axum::extract::{Json, Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use db_core::ConnectionProfile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::account::{no_store, Denied, Purpose};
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
    /// 비밀번호를 포함해 내보낼 수 있는지 (계정을 확인할 수 있는 데스크톱 앱만)
    password_export: bool,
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
    let too_large = store.update_client_state(changes).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !too_large.is_empty() {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, format!("too large to save: {}", too_large.join(", "))));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- 에디터 탭 본문 (탭마다 파일 하나)

/// 탭 본문을 원문 그대로 저장한다 (본문 = text/plain)
pub async fn put_tab_body(State(state): State<AppState>, UrlPath(id): UrlPath<String>, sql: String) -> Result<StatusCode, ApiError> {
    let Some(store) = &state.store else {
        return Err((StatusCode::CONFLICT, "file storage is off".into()));
    };
    if !crate::store::is_tab_id(&id) {
        return Err((StatusCode::BAD_REQUEST, "invalid tab id".into()));
    }
    store.save_tab_body(&id, &sql).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ReadTabsRequest {
    ids: Vec<String>,
}

/// 탭 본문들 (`{ 탭 ID: SQL }`). 파일이 없는 탭은 빠진다
pub async fn read_tab_bodies(
    State(state): State<AppState>,
    Json(req): Json<ReadTabsRequest>,
) -> Result<Json<std::collections::BTreeMap<String, String>>, ApiError> {
    let Some(store) = &state.store else { return Ok(Json(Default::default())) };
    store.load_tab_bodies(&req.ids).map(Json).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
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
        password_export: state.account.available(),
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
    /// 계정 확인 창 설명의 언어 (ko | en)
    #[serde(default)]
    lang: String,
}

/// 비밀번호를 포함하면 내보낼 때마다 OS 계정을 확인한다. 확인할 수 없는 웹판에서는 거절한다
async fn check_export(state: &AppState, req: &ExportRequest) -> Result<(), Denied> {
    if req.include_passwords {
        state.account.verify(Purpose::Export, &req.lang).await?;
    }
    Ok(())
}

fn build_export(state: &AppState, include_passwords: bool) -> serde_json::Value {
    let profiles = state.profiles.lock().unwrap().clone();
    let entries: Vec<serde_json::Value> = profiles
        .iter()
        .map(|p| {
            // 비밀번호를 저장하지 않는 접속은 이번 실행에서 입력받은 비밀번호도 내보내지 않는다
            let url = if include_passwords && p.save_password { p.connection_url.clone() } else { split_secret(&p.connection_url).0 };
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
                "warn_nolock": p.warn_nolock,
            })
        })
        .collect();
    serde_json::json!({
        "format": EXPORT_FORMAT,
        "version": 1,
        "exported_at_ms": crate::store::now_ms(),
        "includes_passwords": include_passwords,
        "connections": entries,
    })
}

pub async fn export_connections(State(state): State<AppState>, Json(req): Json<ExportRequest>) -> Result<Response, Denied> {
    check_export(&state, &req).await?;
    Ok(no_store(build_export(&state, req.include_passwords)))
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
) -> Result<Json<ExportFileResponse>, Response> {
    if !state.desktop {
        return Err((StatusCode::FORBIDDEN, "only available in the desktop app").into_response());
    }
    check_export(&state, &req).await.map_err(IntoResponse::into_response)?;
    write_export_file(&state, req.include_passwords).map_err(IntoResponse::into_response)
}

fn write_export_file(state: &AppState, include_passwords: bool) -> Result<Json<ExportFileResponse>, ApiError> {
    let dir = downloads_dir(state);
    std::fs::create_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = dir.join(format!("dbtool-connections-{stamp}.json"));
    let json = serde_json::to_vec_pretty(&build_export(state, include_passwords))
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
    if !matches!(req.ext.as_str(), "csv" | "tsv" | "json" | "md" | "sql") {
        return Err((StatusCode::BAD_REQUEST, "ext must be csv, tsv, json, md or sql".into()));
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

// ---------------------------------------------------------------- Excel(.xlsx) 내보내기

#[derive(Deserialize)]
pub struct XlsxRequest {
    name: String,
    columns: Vec<String>,
    rows: Vec<Vec<db_core::DataValue>>,
}

/// Excel 한 셀의 최대 글자 수
const XLSX_MAX_CELL_CHARS: usize = 32_767;
/// Excel 시트의 최대 행 수 (머리글 포함)
const XLSX_MAX_ROWS: usize = 1_048_576;
/// 이보다 작은 정수(15자리)는 Excel 에서 자릿수를 잃지 않는다
const XLSX_MAX_INT: u64 = 1_000_000_000_000_000;

/// 결과 표를 .xlsx 로 만든다. 첫 행은 굵은 컬럼명, 숫자·불리언은 그 형식으로, 나머지(문자열·날짜·JSON)는 글자로, NULL 은 빈 칸.
/// Excel 은 숫자를 15자리까지만 보여 주고 나머지를 0 으로 바꾸므로 16자리부터의 정수는 글자로 쓴다. 바이너리는 16진수 글자.
pub fn build_xlsx(columns: &[String], rows: &[Vec<db_core::DataValue>]) -> Result<Vec<u8>, String> {
    use db_core::DataValue as V;
    use rust_xlsxwriter::{Format, Workbook};
    if rows.len() + 1 > XLSX_MAX_ROWS {
        return Err(format!("too many rows for one Excel sheet ({} > {})", rows.len(), XLSX_MAX_ROWS - 1));
    }
    let clip = |s: String| if s.chars().count() > XLSX_MAX_CELL_CHARS { s.chars().take(XLSX_MAX_CELL_CHARS).collect() } else { s };
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let bold = Format::new().set_bold();
    let e = |e: rust_xlsxwriter::XlsxError| e.to_string();
    for (c, name) in columns.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, clip(name.clone()), &bold).map_err(e)?;
    }
    for (r, row) in rows.iter().enumerate() {
        let r = (r + 1) as u32;
        for (c, v) in row.iter().enumerate() {
            let c = c as u16;
            match v {
                V::Null => {}
                V::Bool(b) => {
                    ws.write_boolean(r, c, *b).map_err(e)?;
                }
                V::Int(i) if i.unsigned_abs() < XLSX_MAX_INT => {
                    ws.write_number(r, c, *i as f64).map_err(e)?;
                }
                V::Int(i) => {
                    ws.write_string(r, c, i.to_string()).map_err(e)?;
                }
                V::Float(f) if f.is_finite() => {
                    ws.write_number(r, c, *f).map_err(e)?;
                }
                V::Bytes(b) => {
                    ws.write_string(r, c, clip(b.iter().map(|x| format!("{x:02X}")).collect())).map_err(e)?;
                }
                other => {
                    ws.write_string(r, c, clip(other.to_display_string())).map_err(e)?;
                }
            }
        }
    }
    ws.set_freeze_panes(1, 0).map_err(e)?;
    wb.save_to_buffer().map_err(e)
}

/// .xlsx 내보내기. 데스크톱은 다운로드 폴더에 저장하고 경로를 돌려주고, 웹은 파일을 그대로 내려준다
pub async fn export_xlsx(State(state): State<AppState>, Json(req): Json<XlsxRequest>) -> axum::response::Response {
    use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
    use axum::response::IntoResponse;
    let bytes = match build_xlsx(&req.columns, &req.rows) {
        Ok(b) => b,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let file = format!("{}-{stamp}.xlsx", safe_file_stem(&req.name));
    if state.desktop {
        let dir = downloads_dir(&state);
        if let Err(err) = std::fs::create_dir_all(&dir) {
            return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
        }
        let path = dir.join(&file);
        if let Err(err) = std::fs::write(&path, &bytes) {
            return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
        }
        *state.last_export.lock().unwrap() = Some(path.clone());
        return Json(ExportFileResponse { path: path.to_string_lossy().to_string() }).into_response();
    }
    (
        [
            (CONTENT_TYPE, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string()),
            (CONTENT_DISPOSITION, format!("attachment; filename=\"{file}\"")),
        ],
        bytes,
    )
        .into_response()
}

#[cfg(test)]
mod xlsx_tests {
    use super::build_xlsx;
    use db_core::DataValue as V;

    #[test]
    fn builds_a_valid_zip_with_typed_cells() {
        let rows = vec![
            vec![V::Int(1), V::Text("홍길동".into()), V::Null, V::Bool(true), V::Float(1.5), V::Int(i64::MAX)],
            vec![V::Int(2), V::DateTime("2024-05-06 07:08:09".into()), V::Bytes(vec![0xde, 0xad]), V::Bool(false), V::Float(f64::NAN), V::Json(serde_json::json!({"a": 1}))],
        ];
        let cols: Vec<String> = ["id", "name", "n", "b", "f", "big"].iter().map(|s| s.to_string()).collect();
        let bytes = build_xlsx(&cols, &rows).unwrap();
        assert_eq!(&bytes[..2], b"PK", "xlsx is a zip file");
        assert!(bytes.len() > 1000);
    }

    #[test]
    fn integers_longer_than_excel_keeps_are_written_as_text() {
        let small = [0, -7, 999_999_999_999_999, -999_999_999_999_999];
        let big = [1_000_000_000_000_000, (1 << 53) - 1, 1 << 53, (1 << 53) + 1, i64::MIN, i64::MAX];
        let rows: Vec<Vec<V>> = small.iter().chain(&big).map(|v| vec![V::Int(*v)]).collect();
        let bytes = build_xlsx(&["n".into()], &rows).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut read = |name: &str| std::io::read_to_string(zip.by_name(name).unwrap()).unwrap();
        let (sheet, strings) = (read("xl/worksheets/sheet1.xml"), read("xl/sharedStrings.xml"));
        for v in small {
            assert!(sheet.contains(&format!("<v>{v}</v>")), "{v}: {sheet}");
        }
        for v in big {
            assert!(strings.contains(&format!("<t>{v}</t>")), "{v}: {strings}");
        }
    }
}

