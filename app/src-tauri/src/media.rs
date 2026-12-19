use std::path::PathBuf;
use std::sync::Arc;

use palaclips_app_core::AppCore;
use tauri::Manager;

pub const MEDIA_SCHEME: &str = "palaclips";
const RANGE_CHUNK: u64 = 4 * 1024 * 1024;

pub fn serve_media(
    app: &tauri::AppHandle,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let response = app
            .try_state::<Arc<AppCore>>()
            .map(|core| media_response(&core, &request))
            .unwrap_or_else(|| status(tauri::http::StatusCode::SERVICE_UNAVAILABLE));
        responder.respond(response);
    });
}

fn status(code: tauri::http::StatusCode) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(code)
        .body(Vec::new())
        .unwrap_or_default()
}

fn media_response(
    core: &AppCore,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    use tauri::http::{StatusCode, header};

    let Some(path) = percent_decode(request.uri().path().trim_start_matches('/')) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let path = PathBuf::from(path);
    if !core.may_serve(&path) {
        return status(StatusCode::FORBIDDEN);
    }
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) => {
            tracing::warn!(%error, file = %path.display(), "fichier illisible");
            return status(StatusCode::NOT_FOUND);
        }
    };
    let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let Some((start, end)) = byte_range(range, length, RANGE_CHUNK) else {
        return tauri::http::Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{length}"))
            .body(Vec::new())
            .unwrap_or_default();
    };
    let mut body = vec![0; (end - start + 1) as usize];
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut body).is_err() {
        return status(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let mime = if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("m4a"))
    {
        "audio/mp4"
    } else {
        "video/mp4"
    };
    tauri::http::Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{length}"),
        )
        .header(header::CONTENT_LENGTH, body.len())
        .body(body)
        .unwrap_or_default()
}

fn byte_range(header: Option<&str>, length: u64, chunk: u64) -> Option<(u64, u64)> {
    if length == 0 {
        return None;
    }
    let last = length - 1;
    let (start, end) = match header.and_then(|value| value.strip_prefix("bytes=")) {
        None => (0, last),
        Some(spec) => {
            let (from, to) = spec.split(',').next()?.trim().split_once('-')?;
            match (from.parse::<u64>().ok(), to.parse::<u64>().ok()) {
                (Some(from), Some(to)) => (from, to.min(last)),
                (Some(from), None) => (from, last),
                (None, Some(suffix)) if suffix > 0 => (length.saturating_sub(suffix), last),
                _ => return None,
            }
        }
    };
    (start <= end && start < length).then(|| (start, end.min(start + chunk - 1)))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_clamped_to_the_file_and_to_one_chunk() {
        assert_eq!(
            byte_range(Some("bytes=0-"), 10_000, 4_096),
            Some((0, 4_095))
        );
        assert_eq!(
            byte_range(Some("bytes=100-199"), 10_000, 4_096),
            Some((100, 199))
        );
        assert_eq!(
            byte_range(Some("bytes=9000-20000"), 10_000, 4_096),
            Some((9_000, 9_999))
        );
        assert_eq!(
            byte_range(Some("bytes=-500"), 10_000, 4_096),
            Some((9_500, 9_999))
        );
        assert_eq!(byte_range(None, 100, 4_096), Some((0, 99)));
        assert_eq!(byte_range(Some("bytes=10000-"), 10_000, 4_096), None);
        assert_eq!(byte_range(Some("bytes=abc"), 10_000, 4_096), None);
        assert_eq!(byte_range(Some("bytes=0-"), 0, 4_096), None);
    }

    #[test]
    fn encoded_windows_paths_are_decoded() {
        assert_eq!(
            percent_decode("C%3A%5CVid%C3%A9os%5CPalaClips%5Cclip%20un.mp4").as_deref(),
            Some("C:\\Vidéos\\PalaClips\\clip un.mp4")
        );
        assert_eq!(percent_decode("%ZZ"), None);
    }
}
