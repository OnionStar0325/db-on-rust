//! 빌드한 프런트엔드(frontend/dist)를 실행 파일에 내장해서 서빙한다.
//! 디버그 빌드에서는 파일시스템에서 직접 읽으므로 프런트엔드를 다시 빌드하면 바로 반영된다.

use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
struct Assets;

fn file_response(path: &str, bytes: std::borrow::Cow<'static, [u8]>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // Vite 가 파일명에 해시를 붙이는 assets/ 는 오래 캐시하고, 나머지(index.html 등)는 항상 새로 확인
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    (
        [(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())],
        bytes.into_owned(),
    )
        .into_response()
}

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };

    if let Some(file) = Assets::get(path) {
        return file_response(path, file.data);
    }
    // 확장자가 없는 경로는 SPA 라우트로 보고 index.html 로 응답, 있으면 진짜 404
    if !path.contains('.') {
        if let Some(index) = Assets::get("index.html") {
            return file_response("index.html", index.data);
        }
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}
