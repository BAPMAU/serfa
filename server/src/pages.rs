//! Standalone page bundles and their HTTP surface.

use std::collections::BTreeMap;
use std::io::Read;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::App;
use crate::error::{ApiError, Code};
use crate::token;

pub const MAX_BYTES: usize = 64 << 20;
pub const MAX_FILES: usize = 1000;
// Room for tar headers, alignment, extended paths and end padding.
const MAX_TAR: usize = MAX_BYTES + (4 << 20);
const CSP: &str = "sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads";
const FRAMES: &str = "frame-ancestors 'self'";

pub fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.split('/').count() <= 4
        && id.split('/').all(|part| {
            segment(part)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn segment(part: &str) -> bool {
    !matches!(part, "" | "." | "..")
}

pub fn valid_path(path: &str) -> bool {
    path.len() <= 256
        && path.split('/').all(segment)
        && !path.chars().any(|c| c == '\\' || c.is_control())
}

pub fn content_type(path: &str) -> Option<&'static str> {
    Some(
        match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "html" => "text/html; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "json" => "application/json",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "avif" => "image/avif",
            "ico" => "image/x-icon",
            "woff2" => "font/woff2",
            "woff" => "font/woff",
            "txt" => "text/plain; charset=utf-8",
            "csv" => "text/csv; charset=utf-8",
            "pdf" => "application/pdf",
            _ => return None,
        },
    )
}

pub type Files = BTreeMap<String, Vec<u8>>;

fn invalid(path: &str, why: &str) -> ApiError {
    ApiError::new(Code::RequestInvalid, "invalid standalone page").detail(path, why)
}

fn too_large() -> ApiError {
    ApiError::new(
        Code::PayloadTooLarge,
        "standalone pages take up to 64 MiB and 1000 files",
    )
}

fn unpack(bytes: &[u8]) -> Result<Files, ApiError> {
    let unreadable =
        |e: std::io::Error| invalid("", "invalid tar archive").with_cause(e.to_string());
    let mut archive = tar::Archive::new(bytes);
    let mut files = Files::new();
    let mut size = 0u64;
    for entry in archive.entries().map_err(unreadable)? {
        let mut entry = entry.map_err(unreadable)?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let path = entry.path_bytes();
        let path = std::str::from_utf8(&path)
            .map_err(|_| invalid(&String::from_utf8_lossy(&path), "path is not UTF-8"))?
            .to_owned();
        if !entry.header().entry_type().is_file() {
            return Err(invalid(&path, "only regular files are accepted"));
        }
        if !valid_path(&path) || content_type(&path).is_none() {
            return Err(invalid(&path, "invalid path or unsupported extension"));
        }
        if files.contains_key(&path) {
            return Err(invalid(&path, "duplicate path"));
        }
        size = size.saturating_add(entry.size());
        if size > MAX_BYTES as u64 || files.len() == MAX_FILES {
            return Err(too_large());
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(unreadable)?;
        if data.len() as u64 != entry.size() {
            return Err(invalid(&path, "truncated tar entry"));
        }
        files.insert(path, data);
    }
    let Some(index) = files.get("index.html") else {
        return Err(invalid("index.html", "missing entry point"));
    };
    if std::str::from_utf8(index).is_ok_and(crate::http::shows_nothing) {
        let message = if index.len() > serfa_core::MAX_PAGE_BYTES {
            "no body content or frameset confirmed in the first 1 MiB of index.html; move scripts and styles into separate files so body content starts within that prefix"
        } else {
            crate::http::BLANK_PAGE
        };
        return Err(invalid("index.html", message));
    }
    Ok(files)
}

#[derive(serde::Deserialize, Serialize)]
pub struct Listing {
    pub id: String,
    pub url: String,
    pub files: i64,
    pub bytes: i64,
    pub updated_at: String,
}

fn link(base: &str, secret: &str, id: &str) -> String {
    let key = token::page_key(secret, id);
    format!("{base}/p/{key}/{id}/")
}

fn id_from_uri(uri: &Uri) -> Result<String, ApiError> {
    let raw = uri.path().strip_prefix("/pages/").unwrap_or_default();
    decode_path(raw)
        .filter(|id| valid_id(id))
        .ok_or_else(|| invalid("/id", "invalid page id"))
}

// Decode each segment once. Encoded separators cannot change the URL structure.
pub(crate) fn decode_path(raw: &str) -> Option<String> {
    let mut decoded = String::new();
    for (index, part) in raw.split('/').enumerate() {
        let part = percent_encoding::percent_decode_str(part)
            .decode_utf8()
            .ok()?;
        if part.contains('/') {
            return None;
        }
        if index != 0 {
            decoded.push('/');
        }
        decoded.push_str(&part);
    }
    Some(decoded)
}

pub async fn publish(State(app): State<App>, req: Request) -> Response {
    match publish_page(app, req).await {
        Err(e) if e.code == Code::PayloadTooLarge => {
            ([(header::CONNECTION, "close")], e).into_response()
        }
        Err(e) => e.into_response(),
        Ok(url) => crate::http::json(StatusCode::OK, serde_json::json!({ "url": url })),
    }
}

async fn publish_page(app: App, req: Request) -> Result<String, ApiError> {
    let id = id_from_uri(req.uri())?;
    let is_tar = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/x-tar"));
    if !is_tar {
        return Err(invalid("", "send an application/x-tar body"));
    }
    let url = link(&crate::http::base(&app, req.headers()), &app.token, &id);
    let store = crate::http::admin_store(&app)?;
    let bytes = to_bytes(req.into_body(), MAX_TAR).await.map_err(|e| {
        if std::error::Error::source(&e)
            .is_some_and(|cause| cause.is::<http_body_util::LengthLimitError>())
        {
            too_large()
        } else {
            invalid("", "could not read tar body").with_cause(e.to_string())
        }
    })?;
    app.analyses
        .run(move || {
            let files = unpack(&bytes)?;
            store.publish_page(&id, &files).map_err(ApiError::from)
        })
        .await?;
    Ok(url)
}

pub async fn list(State(app): State<App>, headers: HeaderMap) -> Result<Response, ApiError> {
    let store = crate::http::admin_store(&app)?;
    let mut entries = tokio::task::spawn_blocking(move || store.standalone_pages())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    let base = crate::http::base(&app, &headers);
    for entry in &mut entries {
        entry.url = link(&base, &app.token, &entry.id);
    }
    Ok(crate::http::json(StatusCode::OK, entries))
}

pub async fn delete(State(app): State<App>, uri: Uri) -> Result<StatusCode, ApiError> {
    let id = id_from_uri(&uri)?;
    let store = crate::http::admin_store(&app)?;
    let removed = tokio::task::spawn_blocking(move || store.delete_page(&id))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    if !removed {
        return Err(missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

fn unauthorized() -> ApiError {
    ApiError::new(
        Code::Unauthorized,
        "open the standalone page through its publication link",
    )
}

fn missing() -> ApiError {
    ApiError::new(Code::PageNotFound, "no such page file")
}

pub async fn get(State(app): State<App>, uri: Uri) -> Result<Response, ApiError> {
    let (candidate, raw) = uri
        .path()
        .strip_prefix("/p/")
        .unwrap_or_default()
        .split_once('/')
        .unwrap_or_default();
    if !token::hex64(candidate) {
        return Err(unauthorized());
    }
    // Match all possible id prefixes before touching storage.
    let mut matched = None;
    let boundaries = raw
        .match_indices('/')
        .map(|(index, _)| index)
        .chain(std::iter::once(raw.len()));
    for end in boundaries.take(4) {
        let Some((prefix, remaining)) = raw.split_at_checked(end) else {
            continue;
        };
        let id = decode_path(prefix).unwrap_or_default();
        let key = token::page_key(&app.token, &id);
        if token::matches(&key, candidate) && valid_id(&id) {
            matched = Some((id, remaining));
        }
    }
    let (id, remaining) = matched.ok_or_else(unauthorized)?;
    let path = match remaining.strip_prefix('/') {
        None | Some("") => "index.html".into(),
        Some(raw) => decode_path(raw)
            .filter(|p| valid_path(p))
            .ok_or_else(missing)?,
    };
    let mime = content_type(&path).ok_or_else(missing)?;
    let store = crate::http::admin_store(&app)?;
    let data = tokio::task::spawn_blocking(move || store.page_file(&id, &path))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??
        .ok_or_else(missing)?;
    if remaining.is_empty() {
        return Ok((
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, format!("{}/", uri.path()))],
        )
            .into_response());
    }
    Ok(([(header::CONTENT_TYPE, mime)], Body::from(data)).into_response())
}

/// The outermost layer: it sees every response, refusals included. Under
/// `/p/`, a sandbox. Everywhere else, only a page of Serfa shows the response
/// in a frame: added to the policy of the route when it has one, so that a
/// response carries a single header.
pub async fn isolate(req: Request, next: Next) -> Response {
    let standalone = req.uri().path().starts_with("/p/");
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    if standalone {
        for (name, value) in [
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CACHE_CONTROL, "no-cache"),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        return response;
    }
    let policy = match headers.get(header::CONTENT_SECURITY_POLICY) {
        Some(own) => HeaderValue::from_bytes(&[own.as_bytes(), b"; ", FRAMES.as_bytes()].concat()),
        None => Ok(HeaderValue::from_static(FRAMES)),
    };
    // Always `Ok`: a header value and visible ASCII make a header value.
    if let Ok(policy) = policy {
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    response
}
