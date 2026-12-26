//! The error contract (`docs/errors.md`): one body for every interface,
//! `{"error": {"code", "message", "request_id", "details"}}`, and one table
//! from each `code` to an HTTP status and a CLI exit code. Every mapping is an
//! exhaustive `match`: a new code does not compile until it has its row.

use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::FutureExt;
use serde::Serialize;

/// The `code` of an error, as clients read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    RequestInvalid,
    Unauthorized,
    ForbiddenOrigin,
    QuestionNotFound,
    PageNotFound,
    RouteNotFound,
    MethodNotAllowed,
    QuestionExists,
    QuestionClosed,
    QuestionOpen,
    QuestionFull,
    PayloadTooLarge,
    SchemaInvalid,
    AnswerEmpty,
    RateLimited,
    Internal,
    StorageUnavailable,
    ClosureTooLarge,
    ForbiddenFunnel,
    ServerBusy,
}

impl Code {
    pub const ALL: [Code; 20] = [
        Code::RequestInvalid,
        Code::Unauthorized,
        Code::ForbiddenOrigin,
        Code::QuestionNotFound,
        Code::PageNotFound,
        Code::RouteNotFound,
        Code::MethodNotAllowed,
        Code::QuestionExists,
        Code::QuestionClosed,
        Code::QuestionOpen,
        Code::QuestionFull,
        Code::PayloadTooLarge,
        Code::SchemaInvalid,
        Code::AnswerEmpty,
        Code::RateLimited,
        Code::Internal,
        Code::StorageUnavailable,
        Code::ClosureTooLarge,
        Code::ForbiddenFunnel,
        Code::ServerBusy,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Code::RequestInvalid => "request_invalid",
            Code::Unauthorized => "unauthorized",
            Code::ForbiddenOrigin => "forbidden_origin",
            Code::QuestionNotFound => "form_not_found",
            Code::PageNotFound => "page_not_found",
            Code::RouteNotFound => "route_not_found",
            Code::MethodNotAllowed => "method_not_allowed",
            Code::QuestionExists => "form_exists",
            Code::QuestionClosed => "form_closed",
            Code::QuestionOpen => "form_open",
            Code::QuestionFull => "form_full",
            Code::PayloadTooLarge => "payload_too_large",
            Code::SchemaInvalid => "schema_invalid",
            Code::AnswerEmpty => "answer_empty",
            Code::RateLimited => "rate_limited",
            Code::Internal => "internal",
            Code::StorageUnavailable => "storage_unavailable",
            Code::ClosureTooLarge => "closure_too_large",
            Code::ForbiddenFunnel => "forbidden_funnel",
            Code::ServerBusy => "server_busy",
        }
    }

    /// The code a server sent; `None` for one this binary does not know,
    /// from a newer server.
    pub fn parse(name: &str) -> Option<Code> {
        Code::ALL.into_iter().find(|c| c.as_str() == name)
    }

    pub fn status(self) -> StatusCode {
        match self {
            Code::RequestInvalid => StatusCode::BAD_REQUEST,
            Code::Unauthorized => StatusCode::UNAUTHORIZED,
            Code::ForbiddenOrigin | Code::ForbiddenFunnel => StatusCode::FORBIDDEN,
            Code::QuestionNotFound | Code::PageNotFound | Code::RouteNotFound => {
                StatusCode::NOT_FOUND
            }
            Code::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Code::QuestionExists
            | Code::QuestionClosed
            | Code::QuestionOpen
            | Code::QuestionFull => StatusCode::CONFLICT,
            Code::PayloadTooLarge | Code::ClosureTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Code::SchemaInvalid | Code::AnswerEmpty => StatusCode::UNPROCESSABLE_ENTITY,
            Code::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Code::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            Code::StorageUnavailable | Code::ServerBusy => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    /// The exit code of the CLI (`docs/cli.md`). The CLI adds its own two
    /// codes, which never cross the wire: `usage` (2) and
    /// `server_unreachable` (6).
    pub fn exit_code(self) -> u8 {
        match self {
            Code::Internal | Code::RouteNotFound | Code::MethodNotAllowed => 1,
            Code::QuestionNotFound | Code::PageNotFound => 3,
            Code::RequestInvalid
            | Code::PayloadTooLarge
            | Code::ClosureTooLarge
            | Code::SchemaInvalid
            | Code::AnswerEmpty => 4,
            Code::QuestionExists
            | Code::QuestionClosed
            | Code::QuestionOpen
            | Code::QuestionFull => 5,
            Code::RateLimited | Code::StorageUnavailable | Code::ServerBusy => 6,
            Code::Unauthorized | Code::ForbiddenOrigin | Code::ForbiddenFunnel => 7,
        }
    }
}

/// One faulty part of the request: a JSON Pointer into it, and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detail {
    pub path: String,
    pub message: String,
}

/// An error on its way to a client. `cause` is for the log only: a client
/// never sees a path or a system message.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub code: Code,
    pub message: String,
    pub details: Vec<Detail>,
    cause: Option<String>,
    /// The seconds to wait before the same request can pass: `Retry-After`.
    retry_after: Option<u64>,
}

impl ApiError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: Vec::new(),
            cause: None,
            retry_after: None,
        }
    }

    /// The cause stays in the log; the client reads `message`.
    pub fn with_cause(mut self, cause: impl Into<String>) -> Self {
        self.cause = Some(cause.into());
        self
    }

    /// An error of serfa: the client learns nothing but the request id.
    pub fn internal(cause: impl Into<String>) -> Self {
        ApiError::new(Code::Internal, "internal error: see serfa's log").with_cause(cause)
    }

    pub fn detail(mut self, path: impl Into<String>, message: impl Into<String>) -> Self {
        self.details.push(Detail {
            path: path.into(),
            message: message.into(),
        });
        self
    }

    /// Writes the cause, if any, to the log under the request's id.
    pub fn log(&self, request_id: &RequestId) {
        if let Some(cause) = &self.cause {
            // Debug escapes newlines: a cause cannot forge a log line.
            crate::log!("{} {}: {cause:?}", request_id.0, self.code.as_str());
        }
    }

    /// The body of the contract, for this request; the cause, if any, goes
    /// to the log under the same id.
    pub fn body(&self, request_id: &RequestId) -> serde_json::Value {
        self.log(request_id);
        let mut error = serde_json::json!({
            "code": self.code.as_str(),
            "message": self.message,
            "request_id": request_id.0,
        });
        if !self.details.is_empty()
            && let Some(fields) = error.as_object_mut()
        {
            fields.insert("details".into(), serde_json::json!(self.details));
        }
        serde_json::json!({ "error": error })
    }
}

impl From<serfa_core::Error> for ApiError {
    fn from(e: serfa_core::Error) -> Self {
        use serfa_core::Error;
        let message = e.to_string();
        match e {
            Error::InvalidId => {
                ApiError::new(Code::RequestInvalid, "invalid id").detail("/id", message)
            }
            Error::TooDeep(field) => {
                ApiError::new(Code::RequestInvalid, "too deep").detail(field, message)
            }
            Error::CommentTooLong | Error::CommentControl => {
                ApiError::new(Code::RequestInvalid, "invalid comment").detail("/comment", message)
            }
            Error::ClosureTooLarge { .. } => ApiError::new(Code::ClosureTooLarge, message),
            Error::Exists => ApiError::new(Code::QuestionExists, message),
            Error::NotFound | Error::UnknownQuestion(_) => {
                ApiError::new(Code::QuestionNotFound, message)
            }
            Error::Closed(_) => ApiError::new(Code::QuestionClosed, message),
            Error::Open(_) => ApiError::new(Code::QuestionOpen, message),
            Error::InvalidReference(_) => ApiError::new(Code::RequestInvalid, message),
            Error::NoPage => ApiError::new(Code::PageNotFound, message),
            Error::InvalidSchema(errors) => errors
                .into_iter()
                .fold(ApiError::new(Code::SchemaInvalid, message), |e, s| {
                    e.detail(format!("/schema{}", s.path), s.message)
                }),
            Error::EmptyAnswer => ApiError::new(Code::AnswerEmpty, message),
            Error::EmptyPage => ApiError::new(Code::RequestInvalid, message),
            Error::PageTooLarge => ApiError::new(Code::PayloadTooLarge, message),
            Error::TooManyAnswers | Error::TooManyBytes => {
                ApiError::new(Code::QuestionFull, message)
            }
            Error::TooFast { retry_after } => ApiError {
                retry_after: Some(retry_after),
                ..ApiError::new(Code::RateLimited, message)
            },
            Error::Store(cause) => ApiError::internal(cause),
            Error::Unavailable(cause) => ApiError::new(
                Code::StorageUnavailable,
                "serfa's storage is unavailable: see serfa's log",
            )
            .with_cause(cause),
        }
    }
}

/// The status alone, the error riding along: [`render`] writes the body,
/// once it knows the request id.
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut res = self.code.status().into_response();
        if let Some(seconds) = self.retry_after {
            res.headers_mut()
                .insert(header::RETRY_AFTER, seconds.into());
        }
        res.extensions_mut().insert(self);
        res
    }
}

/// Names one request in the error the client gets and in the log: a random
/// prefix drawn once per process, then a counter, in hex. Nothing secret.
#[derive(Debug, Clone)]
pub struct RequestId(pub String);

impl RequestId {
    pub fn new() -> Self {
        // RandomState draws its keys from the system's randomness.
        static PREFIX: LazyLock<u64> = LazyLock::new(|| RandomState::new().hash_one(0u8));
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(format!(
            "{:016x}-{:x}",
            *PREFIX,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }
}

impl Default for RequestId {
    fn default() -> Self {
        Self::new()
    }
}

/// The bytes the log keeps of a refused request's method, and of its path:
/// the client writes both, before any token is asked. Twice the longest id.
const MAX_LOGGED: usize = 256;

/// `text` cut to [`MAX_LOGGED`] bytes on a whole character, and the mark of
/// the cut. To escape after: an escape is never cut in half.
fn cut(text: &str) -> (&str, &'static str) {
    match text.get(..text.floor_char_boundary(MAX_LOGGED)) {
        Some(kept) if kept.len() < text.len() => (kept, "…"),
        _ => (text, ""),
    }
}

/// The outermost layer: gives each request its id, and renders every
/// [`ApiError`] that comes back, from a handler or a guard.
/// The status is the code's: one code, one status.
pub async fn render(mut req: Request, next: Next) -> Response {
    let id = RequestId::new();
    req.extensions_mut().insert(id.clone());
    // Question keys are in the query and standalone keys are in the path.
    let raw = req.uri().path();
    let path = if raw.starts_with("/p/") {
        "/p/[redacted]"
    } else {
        raw
    };
    let (path, path_cut) = cut(path);
    let path = path.to_owned();
    let (method, method_cut) = cut(req.method().as_str());
    let method = method.to_owned();
    let res = next.run(req).await;
    let (mut parts, body) = res.into_parts();
    let Some(error) = parts.extensions.remove::<ApiError>() else {
        if parts.status.is_client_error() || parts.status.is_server_error() {
            // An error that is not serfa's, as axum answers for an extractor
            // of its own: its status, without a code.
            crate::log!(
                "{} {} {method}{method_cut} {path:?}{path_cut}",
                id.0,
                parts.status.as_u16()
            );
        }
        return Response::from_parts(parts, body);
    };
    parts.status = error.code.status();
    // Every 4xx and 5xx in the log, under the id the client got (#11).
    // Debug escapes the path: a request cannot forge a log line.
    crate::log!(
        "{} {} {} {method}{method_cut} {path:?}{path_cut}",
        id.0,
        parts.status.as_u16(),
        error.code.as_str()
    );
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(error.body(&id).to_string()))
}

/// Inside [`render`]: a handler or a guard that panics answers 500
/// `internal`, its message for the log, instead of a connection cut with
/// no answer. The server goes on.
pub async fn catch_panic(req: Request, next: Next) -> Response {
    match std::panic::AssertUnwindSafe(next.run(req))
        .catch_unwind()
        .await
    {
        Ok(res) => res,
        Err(panic) => {
            ApiError::internal(format!("panic: {}", panic_message(&*panic))).into_response()
        }
    }
}

/// The message a panic carries, for the log.
pub fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_internal_error_hides_its_cause() {
        let e = ApiError::from(serfa_core::Error::Store(
            "/Users/me/.serfa/serfa.db: disk I/O error".into(),
        ));
        let body = e.body(&RequestId::new()).to_string();
        assert!(body.contains(r#""code":"internal""#), "{body}");
        assert!(
            !body.contains("serfa.db") && !body.contains("I/O"),
            "{body}"
        );
    }

    /// `docs/cli.md` groups the codes by exit code: each server code sits in
    /// the row of its exit code, once.
    #[test]
    fn the_cli_table_matches_the_code() {
        let doc = include_str!("../../docs/cli.md");
        let mut seen = Vec::new();
        for line in doc.lines().filter(|l| l.starts_with("| `")) {
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            let Some(exit) = cells[0].trim_matches('`').parse::<u8>().ok() else {
                continue;
            };
            let names = cells.last().unwrap().split(',').map(|n| n.trim());
            for code in names.filter_map(|n| Code::parse(n.trim_matches('`'))) {
                assert_eq!(exit, code.exit_code(), "{} in docs/cli.md", code.as_str());
                seen.push(code);
            }
        }
        for code in Code::ALL {
            let n = seen.iter().filter(|c| **c == code).count();
            assert_eq!(
                n,
                1,
                "{} in docs/cli.md's table of exit codes",
                code.as_str()
            );
        }
    }

    /// What the log gets of a panic: its message, from `panic!` with or
    /// without arguments.
    #[test]
    fn a_panic_keeps_its_message_for_the_log() {
        let plain = std::panic::catch_unwind(|| panic!("plain")).unwrap_err();
        assert_eq!(panic_message(&*plain), "plain");
        let formatted = std::panic::catch_unwind(|| panic!("formatted {}", 1)).unwrap_err();
        assert_eq!(panic_message(&*formatted), "formatted 1");
    }

    /// A handler that panics: 500 internal with a request id, the panic in
    /// the log only, and the server answers the next request.
    async fn boom() -> &'static str {
        panic!("secret detail")
    }

    #[tokio::test]
    async fn a_panic_is_an_internal_error() {
        let app = axum::Router::new()
            .route("/boom", axum::routing::get(boom))
            .route("/ok", axum::routing::get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(catch_panic))
            .layer(axum::middleware::from_fn(render));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let res = reqwest::get(format!("{url}/boom")).await.unwrap();
        assert_eq!(res.status(), 500);
        let body = res.text().await.unwrap();
        assert!(body.contains(r#""code":"internal""#), "{body}");
        assert!(
            body.contains("request_id") && !body.contains("secret"),
            "{body}"
        );
        let res = reqwest::get(format!("{url}/ok")).await.unwrap();
        assert_eq!(res.status(), 200);
    }

    /// An error that did not go through [`ApiError`] is in the log all the
    /// same, with its status; a success is not. In a child: its stderr is
    /// the log.
    #[tokio::test]
    async fn an_error_without_a_code_is_logged() {
        use crate::log::tests::{CHILD, in_a_child};
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("log");
            let log = std::fs::File::create(&path).unwrap();
            in_a_child("error::tests::an_error_without_a_code_is_logged", log);
            let log = std::fs::read_to_string(&path).unwrap();
            assert!(log.contains(" 400 GET \"/bare\"\n"), "{log}");
            assert!(log.contains(" 502 GET \"/gone\"\n"), "{log}");
            assert!(!log.contains("/ok"), "{log}");
            return;
        }
        let bare = |status: StatusCode| axum::routing::get(move || async move { status });
        let app = axum::Router::new()
            .route("/bare", bare(StatusCode::BAD_REQUEST))
            .route("/gone", bare(StatusCode::BAD_GATEWAY))
            .route("/ok", bare(StatusCode::OK))
            .layer(axum::middleware::from_fn(render));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (path, status) in [("bare", 400), ("gone", 502), ("ok", 200)] {
            let res = reqwest::get(format!("{url}/{path}")).await.unwrap();
            assert_eq!(res.status(), status);
        }
    }

    /// A refused request writes a short line, however long its method and
    /// path: cut on whole characters, then escaped, with a mark. In a child:
    /// its stderr is the log.
    #[tokio::test]
    async fn a_long_refused_request_is_a_short_line() {
        use crate::log::tests::{CHILD, in_a_child};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("log");
            let log = std::fs::File::create(&path).unwrap();
            in_a_child("error::tests::a_long_refused_request_is_a_short_line", log);
            let log = std::fs::read_to_string(&path).unwrap();
            // Without the random id that starts each line. Lengths first: a
            // failure does not print the long lines.
            let lines: Vec<&str> = log.lines().map(|l| l.split_once(' ').unwrap().1).collect();
            let lengths: Vec<usize> = lines.iter().map(|l| l.len()).collect();
            assert!(lengths.iter().all(|l| *l < 1000), "{lengths:?}");
            let (a, quotes, accents) = ("a".repeat(255), "\\\"".repeat(255), "é".repeat(127));
            let expected = [
                format!("404 route_not_found GET \"/{a}\""),
                format!("404 route_not_found GET \"/{a}\"…"),
                format!("404 route_not_found GET \"/{quotes}\"…"),
                format!("404 route_not_found GET \"/{accents}\"…"),
                format!("404 route_not_found {}… \"/\"", "A".repeat(256)),
                format!("400 {}… \"/bare{}\"…", "A".repeat(256), "a".repeat(251)),
            ];
            assert_eq!(lines, expected);
            return;
        }
        let app = axum::Router::new()
            .route(
                "/bare{*rest}",
                axum::routing::any(|| async { StatusCode::BAD_REQUEST }),
            )
            .fallback(|| async { ApiError::new(Code::RouteNotFound, "no such route") })
            .layer(axum::middleware::from_fn(render));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let long = "A".repeat(64_000);
        for (method, path, status) in [
            ("GET", format!("/{}", "a".repeat(255)), "404"),
            ("GET", format!("/{}", "a".repeat(256)), "404"),
            ("GET", format!("/{}", "\"".repeat(64_000)), "404"),
            ("GET", format!("/{}", "é".repeat(32_000)), "404"),
            (long.as_str(), "/".to_owned(), "404"),
            (long.as_str(), format!("/bare{}", "a".repeat(64_000)), "400"),
        ] {
            // A raw request: a URL parser would encode the quotes.
            let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
            let head = format!("{method} {path} HTTP/1.1\r\nhost: {addr}\r\n\r\n");
            let mut reply = [0; 12];
            let exchange = async {
                conn.write_all(head.as_bytes()).await.unwrap();
                conn.read_exact(&mut reply).await.unwrap();
            };
            let bound = std::time::Duration::from_secs(10);
            tokio::time::timeout(bound, exchange).await.unwrap();
            assert_eq!(reply, *format!("HTTP/1.1 {status}").as_bytes());
        }
    }

    /// `docs/errors.md` is the table clients read: it must say what the code does.
    #[test]
    fn the_doc_table_matches_the_code() {
        let doc = include_str!("../../docs/errors.md");
        let rows: Vec<Vec<&str>> = doc
            .lines()
            .filter(|l| l.starts_with("| `"))
            .map(|l| l.trim_matches('|').split('|').map(str::trim).collect())
            // The table of codes has four columns: code, HTTP, CLI, when.
            .filter(|r: &Vec<&str>| r.len() == 4 && r[1] != "HTTP")
            .collect();
        for code in Code::ALL {
            let name = format!("`{}`", code.as_str());
            let row = rows
                .iter()
                .find(|r| r.first() == Some(&name.as_str()))
                .unwrap_or_else(|| panic!("{name} is missing from docs/errors.md"));
            assert_eq!(row[1], code.status().as_str(), "HTTP status of {name}");
            assert_eq!(
                row[2],
                code.exit_code().to_string(),
                "CLI exit code of {name}"
            );
        }
        let server_rows = rows.iter().filter(|r| r[1] != "—").count();
        assert_eq!(
            server_rows,
            Code::ALL.len(),
            "a row of docs/errors.md has no Code"
        );
    }
}
