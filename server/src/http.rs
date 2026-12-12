//! HTTP adapter: the routes of contract v2 under `/questions`, and the guards
//! in front of the whole server (loopback, origin, token).

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use futures_util::{Stream, StreamExt};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::value::RawValue;
use serfa_core::{Answer, AnswerProvenance, Json};
use tokio::sync::broadcast::error::RecvError;

use crate::error::{ApiError, Code, RequestId, panic_message};
use crate::{AnswerView, App, QuestionView, blocking};

/// The largest body of `POST /questions/{id}/answers`.
pub const MAX_ANSWER_BODY: usize = 1 << 20;

/// The largest body of `POST /questions`.
pub const MAX_QUESTION_BODY: usize = 1 << 20;

/// The largest copy `POST /admin/restore` takes: the whole base, pages
/// included. Written to disk as it comes, never held in memory.
pub const MAX_RESTORE_BODY: usize = 1 << 30;

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(dashboard))
        .route("/proof", get(proof))
        .route(
            "/questions",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(MAX_QUESTION_BODY)),
        )
        .route("/questions/{id}", get(question))
        .route(
            "/questions/{id}/answers",
            post(add_answer).layer(DefaultBodyLimit::max(MAX_ANSWER_BODY)),
        )
        .route("/questions/{id}/page", get(page).put(set_page))
        .route("/questions/{id}/events", get(events))
        .route("/pages", get(crate::pages::list))
        .route(
            "/pages/",
            axum::routing::put(crate::pages::publish).delete(crate::pages::delete),
        )
        .route(
            "/pages/{*id}",
            axum::routing::put(crate::pages::publish).delete(crate::pages::delete),
        )
        .route("/p/{*path}", get(crate::pages::get))
        .route("/p/", get(crate::pages::get))
        .route("/admin/dump", get(dump))
        .route("/admin/restore", post(restore))
        .fallback(no_route)
        .method_not_allowed_fallback(no_method)
        .with_state(app)
}

async fn no_route() -> ApiError {
    ApiError::new(Code::RouteNotFound, "no such route")
}

async fn no_method() -> ApiError {
    ApiError::new(Code::MethodNotAllowed, "method not allowed on this route")
}

/// The dashboard: a page without any data, which reads `GET /questions`
/// with the key it finds in the fragment of its link (`/#key=…`).
async fn dashboard() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("dashboard.html"),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Challenge {
    challenge: String,
}

/// The local address a connection arrived at (`App::service`), which
/// `GET /proof` binds its proof to.
#[derive(Clone, Copy)]
pub struct Local(Option<std::net::SocketAddr>);

impl
    axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::TcpListener>>
    for Local
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self(stream.io().local_addr().ok())
    }
}

/// `GET /proof?challenge=<64 hex>`: proves to a client that this serfa
/// holds its token, and that the client reached it at this address, before
/// the client sends the token (`token::proof`). Open without a token: the
/// proof tells nothing of it.
async fn proof(
    State(app): State<App>,
    local: Option<axum::Extension<axum::extract::ConnectInfo<Local>>>,
    q: Result<Query<Challenge>, QueryRejection>,
) -> Response {
    let challenge = match q {
        Ok(Query(Challenge { challenge })) if crate::token::hex64(&challenge) => challenge,
        _ => {
            return ApiError::new(Code::RequestInvalid, "invalid query")
                .detail("/challenge", "must be 64 hex digits, given once")
                .into_response();
        }
    };
    let Some(addr) = local.and_then(|l| l.0.0.0) else {
        return ApiError::internal("the local address of the connection is unknown")
            .into_response();
    };
    let proof = crate::token::proof(&app.token, &challenge, &addr.to_string());
    json(StatusCode::OK, serde_json::json!({ "proof": proof }))
}

/// Newest first, each with its page link (`null` without a page): the
/// dashboard links every row to its page.
async fn list(State(app): State<App>, headers: HeaderMap) -> Response {
    match blocking(&app.serfa, |s| s.list()).await {
        Ok(qs) => {
            let host = host(&headers);
            let views = qs.into_iter().map(|q| {
                let url = q.has_page.then(|| page_link(host, &app.token, &q.id));
                QuestionView {
                    page_url: Some(url),
                    ..QuestionView::from(q)
                }
            });
            json(StatusCode::OK, views.collect::<Vec<_>>())
        }
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// `{"id": "...", "schema": {...}}`, the input of the MCP tool
/// `create_question`, through the same use case. Bearer only: a page answers
/// its question, it does not create others.
async fn create(State(app): State<App>, body: Result<Bytes, BytesRejection>) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let (id, schema) = match question_in(&body) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    match blocking(&app.serfa, move |s| s.create_question(&id, schema)).await {
        Ok(q) => json(StatusCode::CREATED, QuestionView::from(q)),
        Err(e) => ApiError::from(e).into_response(),
    }
}

async fn question(State(app): State<App>, Id(id): Id) -> Response {
    match blocking(&app.serfa, move |s| s.get(&id)).await {
        Ok(q) => json(StatusCode::OK, QuestionView::from(q)),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// The body is read as JSON whatever its Content-Type, so a page can post
/// `text/plain` and skip the CORS preflight, and `curl -d` works as is.
async fn add_answer(
    State(app): State<App>,
    Id(id): Id,
    Extension(provenance): Extension<AnswerProvenance>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let (answer, comment) = match answer_in(&body) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    match blocking(&app.serfa, move |s| {
        s.add_answer_with_provenance(&id, answer, comment, provenance)
    })
    .await
    {
        Ok(a) => json(StatusCode::CREATED, AnswerView::from(a)),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// Answers with the page link: it carries the question key, never the token.
async fn set_page(
    State(app): State<App>,
    Id(id): Id,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let Ok(html) = std::str::from_utf8(&body) else {
        return ApiError::new(Code::RequestInvalid, "page is not UTF-8").into_response();
    };
    if !html.is_empty() && shows_nothing(html) {
        return ApiError::new(Code::RequestInvalid, BLANK_PAGE).into_response();
    }
    let html = html.to_owned();
    let url = page_link(host(&headers), &app.token, &id);
    match blocking(&app.serfa, move |s| s.set_page(&id, &html)).await {
        Ok(()) => json(StatusCode::OK, serde_json::json!({ "url": url })),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// Why `PUT …/page` refuses a page that [`shows_nothing`].
pub const BLANK_PAGE: &str = "page shows nothing: its body is empty once parsed; an unclosed <!--, <script>, <style> or <title> swallows the rest of the file";

/// Whether a page leaves the tab blank: its body, parsed as a browser does,
/// holds no element and no text. A frameset has no body and shows its frames.
/// Above 1 MiB, require confirmed content in that prefix, without finishing
/// an incomplete token at the cutoff. The remainder is not parsed.
pub fn shows_nothing(html: &str) -> bool {
    use html5ever::tendril::TendrilSink;

    if html.len() <= serfa_core::MAX_PAGE_BYTES {
        return !has_page_content(&scraper::Html::parse_document(html));
    }
    let end = html.floor_char_boundary(serfa_core::MAX_PAGE_BYTES);
    let mut parser = html5ever::parse_document(
        scraper::HtmlTreeSink::new(scraper::Html::new_document()),
        Default::default(),
    );
    parser.process(html.get(..end).unwrap_or_default().into());
    !has_page_content(&parser.tokenizer.sink.sink.0.borrow())
}

fn has_page_content(html: &scraper::Html) -> bool {
    // An unfinished document can still have no <html> element (for example,
    // a long leading comment). Html::root_element would panic in that case.
    html.tree
        .root()
        .children()
        .filter_map(scraper::ElementRef::wrap)
        .flat_map(|root| root.child_elements())
        .any(|element| match element.value().name() {
            "frameset" => true,
            "body" => element.children().any(|node| match node.value() {
                scraper::Node::Element(_) => true,
                scraper::Node::Text(text) => !text.trim().is_empty(),
                _ => false,
            }),
            _ => false,
        })
}

/// What an id path segment keeps as is: RFC 3986 unreserved characters.
pub const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The page link of a question, with its key: the same for `PUT …/page`,
/// `GET /questions` and `serfa show`.
pub fn page_link(host: &str, token: &str, id: &str) -> String {
    let key = crate::token::question_key(token, id);
    let id = utf8_percent_encode(id, SEGMENT);
    format!("http://{host}/questions/{id}/page?key={key}")
}

pub(crate) fn host(headers: &HeaderMap) -> &str {
    headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
}

async fn page(State(app): State<App>, Id(id): Id) -> Response {
    match blocking(&app.serfa, move |s| s.page(&id)).await {
        Ok(html) => ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}

#[derive(Deserialize)]
struct After {
    #[serde(default)]
    after: usize,
}

/// Server-Sent Events: one event per answer, `id` = its 1-based position.
/// Answers already posted come first, so a late watcher misses none;
/// `?after=N` skips the first N.
async fn events(
    State(app): State<App>,
    Id(id): Id,
    request: Option<axum::Extension<RequestId>>,
    q: Result<Query<After>, QueryRejection>,
) -> Response {
    let request = request.map(|r| r.0).unwrap_or_default();
    let Query(q) = match q {
        Ok(q) => q,
        Err(e) => {
            return ApiError::new(Code::RequestInvalid, "invalid query")
                .detail("/after", "must be a whole number, given once")
                .with_cause(e.body_text())
                .into_response();
        }
    };
    // Subscribe before the first read: an answer posted in between still wakes us.
    let wake = app.answers.subscribe();
    let restores = app.restores.load(Ordering::Relaxed);
    let (check, after) = (id.clone(), q.after);
    let pending = match blocking(&app.serfa, move |s| s.answers_after(&check, after)).await {
        Ok(answers) => answers,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let subscription = Subscription {
        app,
        id,
        sent: after,
        wake,
        restores,
        request: request.clone(),
    };
    // A panic in the stream ends it, logged under the request's id: the
    // watcher sees the stream close, as when serfa stops.
    let logged = request.clone();
    let stream = std::panic::AssertUnwindSafe(answer_stream(subscription, pending))
        .catch_unwind()
        .filter_map(move |item| {
            let item = item.map_err(|panic| {
                ApiError::internal(format!("events panicked: {}", panic_message(&*panic)))
                    .log(&logged)
            });
            std::future::ready(item.ok())
        });
    Sse::new(stream).into_response()
}

struct Subscription {
    app: App,
    id: String,
    sent: usize,
    wake: tokio::sync::broadcast::Receiver<String>,
    restores: u64,
    request: RequestId,
}

enum Phase {
    Emit(std::vec::IntoIter<Answer>),
    Wait,
    Read,
}

/// Subscribe before reading history. A wake (including receiver lag) means
/// read again from the last emitted position; it never carries the answer.
/// Ends when a restore replaced the base: positions would no longer match.
fn answer_stream(
    subscription: Subscription,
    history: Vec<Answer>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let initial = (subscription, Phase::Emit(history.into_iter()));
    futures_util::stream::unfold(initial, |(mut sub, mut phase)| async move {
        loop {
            // Check again after each read: a restore may have replaced the
            // base while the query was waiting for its connection.
            if sub.app.restores.load(Ordering::Relaxed) != sub.restores {
                return None;
            }
            phase = match phase {
                Phase::Emit(mut answers) => {
                    if let Some(answer) = answers.next() {
                        sub.sent = sub.sent.saturating_add(1);
                        let data =
                            serde_json::to_string(&AnswerView::from(answer)).unwrap_or_default();
                        let event = Event::default().id(sub.sent.to_string()).data(data);
                        return Some((Ok(event), (sub, Phase::Emit(answers))));
                    }
                    Phase::Wait
                }
                Phase::Wait => {
                    // serfa stopping ends the stream: the watcher sees it
                    // close, as when the server goes away.
                    let woken = tokio::select! {
                        woken = sub.wake.recv() => woken,
                        () = sub.app.stopping.cancelled() => return None,
                    };
                    match woken {
                        // The empty id: a restore happened.
                        Ok(id) if id == sub.id || id.is_empty() => Phase::Read,
                        Ok(_) => Phase::Wait,
                        Err(RecvError::Lagged(_)) => Phase::Read,
                        Err(RecvError::Closed) => return None,
                    }
                }
                Phase::Read => {
                    let id = sub.id.clone();
                    let sent = sub.sent;
                    match blocking(&sub.app.serfa, move |s| s.answers_after(&id, sent)).await {
                        Ok(answers) => Phase::Emit(answers.into_iter()),
                        Err(e) => {
                            ApiError::from(e).log(&sub.request);
                            return None;
                        }
                    }
                }
            };
        }
    })
}

/// The store behind the admin routes; a degraded serfa has none (its
/// refusing layer answers first anyway).
pub(crate) fn admin_store(app: &App) -> Result<crate::sqlite::SqliteStore, ApiError> {
    app.store.clone().ok_or_else(|| {
        let cause = app.degraded.as_deref().unwrap_or("no base").to_owned();
        serfa_core::Error::Unavailable(cause).into()
    })
}

/// A consistent copy of the whole base, as a SQLite file (`docs/cli.md`).
async fn dump(State(app): State<App>) -> Response {
    let store = match admin_store(&app) {
        Ok(store) => store,
        Err(e) => return e.into_response(),
    };
    let file = match tokio::task::spawn_blocking(move || store.dump()).await {
        Ok(Ok(file)) => file,
        Ok(Err(e)) => return ApiError::from(e).into_response(),
        Err(e) => return ApiError::internal(e.to_string()).into_response(),
    };
    let size = file.metadata().map(|m| m.len()).unwrap_or_default();
    // Read by a blocking thread, 64 KiB at a time, sent as it comes: the
    // copy is never held in memory, whatever the size of the base.
    let (send, receive) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let mut file = file;
        let mut chunk = vec![0; 64 << 10];
        loop {
            match std::io::Read::read(&mut file, &mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if send
                        .blocking_send(Ok(Bytes::copy_from_slice(
                            chunk.get(..n).unwrap_or_default(),
                        )))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => {
                    match send.blocking_send(Err(e)) {
                        // Told, or the client left: the copy ends either way.
                        Ok(()) | Err(_) => break,
                    }
                }
            }
        }
    });
    let stream = futures_util::stream::unfold(receive, |mut receive| async move {
        receive.recv().await.map(|chunk| (chunk, receive))
    });
    (
        [
            (header::CONTENT_TYPE, "application/vnd.sqlite3".to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

/// Replaces the whole base by the copy in the body, after a copy of the
/// current one beside it; the `events` streams open until then close.
async fn restore(State(app): State<App>, body: axum::body::Body) -> Response {
    use futures_util::StreamExt;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let admin = match admin_store(&app) {
        Ok(store) => store,
        Err(e) => return e.into_response(),
    };
    let tmp = crate::sqlite::Temp::new(admin.dir(), "restore");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp.0);
    let mut file = match file {
        Ok(f) => f,
        Err(e) if crate::sqlite::no_room(&e) => {
            let why = format!("no room for the copy: {e}");
            return ApiError::from(serfa_core::Error::Unavailable(why)).into_response();
        }
        Err(e) => return ApiError::internal(e.to_string()).into_response(),
    };
    let (mut stream, mut size) = (body.into_data_stream(), 0usize);
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                return ApiError::new(Code::RequestInvalid, "could not read the body")
                    .with_cause(e.to_string())
                    .into_response();
            }
        };
        size = size.saturating_add(chunk.len());
        if size > MAX_RESTORE_BODY {
            let error = ApiError::new(Code::PayloadTooLarge, "the copy is too large");
            return ([(header::CONNECTION, "close")], error).into_response();
        }
        if let Err(e) = file.write_all(&chunk) {
            // A full disk is worth a retry later, once room is made.
            if crate::sqlite::no_room(&e) {
                let why = format!("no room for the copy: {e}");
                return ApiError::from(serfa_core::Error::Unavailable(why)).into_response();
            }
            return ApiError::internal(e.to_string()).into_response();
        }
    }
    drop(file);
    if size == 0 {
        return ApiError::new(
            Code::RequestInvalid,
            "empty body: send a copy made by serfa dump",
        )
        .into_response();
    }
    let (store, restores, wake) = (admin, app.restores.clone(), app.answers.clone());
    let restored = tokio::task::spawn_blocking(move || {
        store.restore(&tmp.0, || {
            // Under the base's lock: no stream reads the new base first.
            restores.fetch_add(1, Ordering::Relaxed);
            match wake.send(String::new()) {
                // Its only error: no subscriber, no stream to close.
                Ok(_) | Err(tokio::sync::broadcast::error::SendError(_)) => {}
            }
        })
    })
    .await;
    use crate::sqlite::Refused;
    match restored {
        Ok(Ok(r)) => {
            let body = serde_json::json!({
                "questions": r.counts.questions,
                "answers": r.counts.answers,
                "pages": r.counts.pages,
                "backup": r.backup.to_string_lossy(),
            });
            json(StatusCode::OK, body)
        }
        Ok(Err(Refused::Invalid(why))) => ApiError::new(Code::RequestInvalid, why).into_response(),
        Ok(Err(Refused::Unavailable(why))) => {
            ApiError::from(serfa_core::Error::Unavailable(why)).into_response()
        }
        Ok(Err(Refused::Store(why))) => ApiError::internal(why).into_response(),
        Err(e) => ApiError::internal(e.to_string()).into_response(),
    }
}

/// Contract v2: an agent or a script sends `Authorization: Bearer <token>`.
/// A page holds the key of its own question instead, in the `serfa_key`
/// cookie: the browser sends a cookie to every port of the host, and the
/// token must stay in its file. The page link
/// `GET /questions/{id}/page?key=…`, given by `PUT /questions/{id}/page`,
/// sets that cookie.
///
/// The dashboard page at `/` opens without anything: it holds no data. It
/// sends the dashboard key as `Authorization: Bearer`, which opens
/// `GET /questions` only. `GET /proof` opens without anything too: a
/// client calls it before it sends the token.
pub async fn authorized(State(token): State<Arc<str>>, mut req: Request, next: Next) -> Response {
    let (method, path) = (req.method(), req.uri().path());
    if method == Method::GET && (path == "/" || path == "/proof")
        || matches!(*method, Method::GET | Method::HEAD) && path.starts_with("/p/")
    {
        return next.run(req).await;
    }
    let listing = method == Method::GET && path == "/questions";
    let dashboard = crate::token::dashboard_key(&token);
    let bearer = header_values(req.headers(), header::AUTHORIZATION)
        .filter_map(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim())
        .any(|t| {
            crate::token::matches(&token, t) || listing && crate::token::matches(&dashboard, t)
        });
    let Some((raw_id, link)) = page_route(&req) else {
        return if bearer {
            // The dashboard key opens a GET only: a write here holds the token.
            if req.method() == Method::POST {
                req.extensions_mut().insert(AnswerProvenance::AccountToken);
            }
            next.run(req).await
        } else {
            unauthorized()
        };
    };
    // The handlers read the decoded id; so does the key.
    let id = percent_encoding::percent_decode_str(raw_id).decode_utf8_lossy();
    let key = crate::token::question_key(&token, &id);
    if let Some(candidate) = link {
        if !crate::token::matches(&key, candidate) {
            return unauthorized();
        }
        return relay(req.uri().path(), raw_id, &key);
    }
    let provenance = if bearer {
        // The dashboard key is accepted only on the listing, outside page_route.
        AnswerProvenance::AccountToken
    } else if header_values(req.headers(), header::COOKIE)
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().strip_prefix("serfa_key="))
        .any(|k| crate::token::matches(&key, k))
    {
        AnswerProvenance::QuestionKey
    } else {
        return unauthorized();
    };
    if req.method() == Method::POST {
        req.extensions_mut().insert(provenance);
    }
    next.run(req).await
}

/// For the routes a page uses (`GET /questions/{id}`, `GET …/page`,
/// `GET …/events`, `POST …/answers`): the id as it appears in the path, and
/// the `key` of a page link.
fn page_route(req: &Request) -> Option<(&str, Option<&str>)> {
    let rest = req.uri().path().strip_prefix("/questions/")?;
    let (id, route) = rest.split_once('/').unwrap_or((rest, ""));
    let page = match (req.method().as_str(), route) {
        ("GET", "page") => true,
        ("GET", "" | "events") | ("POST", "answers") => false,
        _ => return None,
    };
    if id.is_empty() {
        return None;
    }
    let link = req
        .uri()
        .query()
        .filter(|_| page)
        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("key=")));
    Some((id, link))
}

/// Sets the question key and reloads the page without it in its address.
/// A relay page rather than a 303: after a link clicked on another site,
/// the redirect would still count as cross-site and the browser would hold
/// back a SameSite=Strict cookie. The refresh starts from serfa's own
/// origin, so it carries the cookie.
fn relay(page: &str, raw_id: &str, key: &str) -> Response {
    let cookie = format!(
        "serfa_key={key}; HttpOnly; SameSite=Strict; Path=/questions/{}",
        raw_id.replace(';', "%3B")
    );
    let page = page.replace('&', "&amp;").replace('"', "&quot;");
    let html = format!(r#"<!doctype html><meta http-equiv="refresh" content="0; url={page}">"#);
    (
        [
            (header::SET_COOKIE, cookie),
            (header::CACHE_CONTROL, "no-store".into()),
            (header::REFERRER_POLICY, "no-referrer".into()),
            (header::CONTENT_TYPE, "text/html; charset=utf-8".into()),
        ],
        html,
    )
        .into_response()
}

fn header_values(headers: &HeaderMap, name: header::HeaderName) -> impl Iterator<Item = &str> {
    headers
        .get_all(name)
        .into_iter()
        .filter_map(|v| v.to_str().ok())
}

fn unauthorized() -> Response {
    let error = ApiError::new(
        Code::Unauthorized,
        "missing or wrong token: send Authorization: Bearer <token>, read from the token file beside serfa's database (~/.serfa/token by default); a page opens through the link that PUT /questions/{id}/page returns",
    );
    ([(header::WWW_AUTHENTICATE, "Bearer")], error).into_response()
}

/// Keeps the web out of a server meant for this machine:
/// - a `Host` other than loopback is refused, which defeats DNS rebinding;
/// - a target that names a host (absolute form) is refused: RFC 9112 puts
///   it before `Host`, and serfa is no proxy;
/// - a write (anything but GET, HEAD, OPTIONS) whose `Origin` is not serfa's
///   own is refused, which defeats a blind POST from another site, and from
///   another port of the same host: the browser sends the page key there too.
pub async fn loopback_only(req: Request, next: Next) -> Response {
    if req.uri().authority().is_some() {
        return ApiError::new(
            Code::ForbiddenOrigin,
            "send the target as a path, not a URL: serfa is no proxy",
        )
        .into_response();
    }
    let mut hosts = req.headers().get_all(header::HOST).iter();
    let host = match (hosts.next(), hosts.next()) {
        (Some(host), None) => host.to_str().unwrap_or_default(),
        (None, _) => "",
        (Some(_), Some(_)) => {
            return ApiError::new(
                Code::ForbiddenOrigin,
                "send one Host header: serfa only answers on loopback",
            )
            .into_response();
        }
    };
    if crate::cli::loopback_addr(host).is_err() {
        // Cut and escaped: the client does not write what it wants into the
        // answer. `to_str` left visible ASCII and tabs: 64 bytes, 64 chars.
        let shown = match host.get(..64) {
            Some(cut) if host.len() > 64 => format!("{cut:?}…"),
            _ => format!("{host:?}"),
        };
        return ApiError::new(
            Code::ForbiddenOrigin,
            format!("host {shown} is not allowed: serfa only answers on loopback"),
        )
        .into_response();
    }
    let write = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if write
        && req
            .headers()
            .get(header::ORIGIN)
            .is_some_and(|o| !own_origin(o, host))
    {
        return ApiError::new(Code::ForbiddenOrigin, "origin is not allowed to write")
            .into_response();
    }
    next.run(req).await
}

/// `http://<host>` or `https://<host>`: a page that serfa served. `host`
/// passed the guard's reading, so the origin must be that same authority.
fn own_origin(origin: &HeaderValue, host: &str) -> bool {
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .is_some_and(|authority| authority.eq_ignore_ascii_case(host))
}

/// The body could not be read: too large, or cut off. Past the limit, the
/// rest of the body stays unread: the connection closes after the answer, so
/// the client does not send its next request down a socket serfa drops.
fn body_error(e: BytesRejection) -> Response {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        let error = ApiError::new(Code::PayloadTooLarge, "body is too large");
        ([(header::CONNECTION, "close")], error).into_response()
    } else {
        ApiError::new(Code::RequestInvalid, "could not read the body")
            .with_cause(e.body_text())
            .into_response()
    }
}

/// `{"answer": <json>, "comment": "..."}`, both optional, nothing else.
/// `answer: null` counts as absent. The answer keeps its exact text.
fn answer_in(body: &[u8]) -> Result<(Option<Json>, String), ApiError> {
    let Fields(fields) = serde_json::from_slice(body).map_err(|e| {
        ApiError::new(
            Code::RequestInvalid,
            format!("body is not a JSON object: {e}"),
        )
    })?;
    let mut error = ApiError::new(Code::RequestInvalid, "invalid answer");
    let (mut answer, mut comment) = (None, String::new());
    let mut seen = BTreeSet::new();
    for (name, value) in fields {
        let path = crate::json::pointer(&name);
        if !seen.insert(name.clone()) {
            error = error.detail(path, "field appears twice");
            continue;
        }
        match name.as_str() {
            "answer" if value.get() == "null" => {}
            "answer" => {
                if let Err(e) = serfa_core::check_json_depth(value.get(), "/answer") {
                    answer = Some(Err(e));
                    continue;
                }
                // Parsed once more: serde_json keeps a lone surrogate in raw text.
                // The answer is stored as sent, and validated as parsed: a member
                // sent twice, at any depth, would make the two disagree.
                match serde_json::from_str::<crate::json::Node>(value.get()) {
                    Ok(node) => match node.duplicate() {
                        None => answer = Some(Ok(Json(value.get().to_owned()))),
                        Some(dup) => error = error.detail(path + &dup, "field appears twice"),
                    },
                    Err(e) => error = error.detail(path, format!("invalid JSON: {e}")),
                }
            }
            "comment" if !value.get().starts_with('"') => {
                error = error.detail(path, "must be a string")
            }
            "comment" => match serde_json::from_str::<String>(value.get()) {
                Ok(c) => comment = c,
                Err(e) => error = error.detail(path, format!("invalid string: {e}")),
            },
            _ => error = error.detail(path, "unknown field: send answer and comment only"),
        }
    }
    if !error.details.is_empty() {
        return Err(error);
    }
    Ok((answer.transpose()?, comment))
}

/// `{"id": "...", "schema": <json>}`, both required, nothing else. The
/// schema is stored as parsed, like the MCP tool's: its properties keep
/// their order.
fn question_in(body: &[u8]) -> Result<(String, Json), ApiError> {
    // Not JSON, not UTF-8, something after the object, or not an object:
    // the body as a whole is at fault.
    let Fields(fields) = serde_json::from_slice(body).map_err(|e| {
        ApiError::new(Code::RequestInvalid, "unreadable body: send a JSON object")
            .detail("", e.to_string())
    })?;
    let mut error = ApiError::new(Code::RequestInvalid, "invalid question");
    let (mut id, mut schema) = (None, None);
    let mut seen = BTreeSet::new();
    for (name, value) in fields {
        let path = crate::json::pointer(&name);
        if !seen.insert(name.clone()) {
            error = error.detail(path, "field appears twice");
            continue;
        }
        match name.as_str() {
            "id" => match serde_json::from_str::<String>(value.get()) {
                Ok(v) => id = Some(v),
                Err(_) => error = error.detail(path, "must be a string"),
            },
            "schema" => {
                let raw = value.get();
                // Apply the shared depth limit before building either JSON tree.
                if let Err(e) = serfa_core::check_json_depth(raw, "/schema") {
                    schema = Some(Err(e));
                    continue;
                }
                // Refuse duplicate members before Value would merge them.
                match serde_json::from_str::<crate::json::Node>(raw).map(|n| n.duplicate()) {
                    Ok(Some(dup)) => error = error.detail(path + &dup, "field appears twice"),
                    Ok(None) => match serde_json::from_str::<serde_json::Value>(raw) {
                        Ok(v) => schema = Some(Ok(Json(v.to_string()))),
                        Err(e) => error = error.detail(path, format!("invalid JSON: {e}")),
                    },
                    Err(e) => error = error.detail(path, format!("invalid JSON: {e}")),
                }
            }
            _ => error = error.detail(path, "unknown field: send id and schema only"),
        }
    }
    if !seen.contains("id") {
        error = error.detail("/id", "required");
    }
    if !seen.contains("schema") {
        error = error.detail("/schema", "required");
    }
    match (id, schema) {
        (Some(id), Some(schema)) if error.details.is_empty() => Ok((id, schema?)),
        _ => Err(error),
    }
}

/// The members of a JSON object, in order, duplicates kept: a map would
/// let the last of two `comment`s win in silence.
struct Fields(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> serde::de::Visitor<'de> for Members {
            type Value = Fields;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Fields, A::Error> {
                let mut fields = Vec::new();
                while let Some(member) = map.next_entry()? {
                    fields.push(member);
                }
                Ok(Fields(fields))
            }
        }
        d.deserialize_map(Members)
    }
}

/// The question id of the path. An id that is not UTF-8 once decoded is
/// refused in the error contract, not in axum's plain text.
struct Id(String);

impl<S: Send + Sync> FromRequestParts<S> for Id {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        match Path::<String>::from_request_parts(parts, state).await {
            Ok(Path(id)) => Ok(Id(id)),
            Err(e) => Err(
                ApiError::new(Code::RequestInvalid, "invalid id in the path")
                    .detail("/id", "not valid once percent-decoded")
                    .with_cause(e.body_text()),
            ),
        }
    }
}

pub(crate) fn json(status: StatusCode, body: impl serde::Serialize) -> Response {
    (status, axum::Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn page_analysis_does_not_read_past_one_mib() {
        let mut html = "\0".repeat(serfa_core::MAX_PAGE_BYTES);
        html.push_str("<p>too late</p>");
        assert!(shows_nothing(&html));
    }

    #[test]
    fn page_analysis_does_not_finish_a_truncated_token() {
        let mut html = " ".repeat(serfa_core::MAX_PAGE_BYTES - 1);
        html.push('<');
        // At real EOF the literal '<' is body text. At the analysis cutoff
        // it could still start a comment, so it is not confirmed content.
        assert!(!shows_nothing(&html));
        html.push_str("!-- still hidden -->");
        assert!(shows_nothing(&html));
    }

    #[test]
    fn page_analysis_keeps_real_eof_for_small_pages() {
        assert!(!shows_nothing("<"));
        assert!(!shows_nothing("&"));
    }

    #[test]
    fn page_analysis_cuts_only_at_utf8_boundaries() {
        let mut html = " ".repeat(serfa_core::MAX_PAGE_BYTES - 2);
        html.push('é');
        assert!(!shows_nothing(&html));
        html.push_str(" more");
        assert!(!shows_nothing(&html));
        html.insert(0, ' ');
        assert!(shows_nothing(&html));
    }

    #[test]
    fn page_analysis_requires_content_in_large_prefixes() {
        for (prefix, blank) in [
            ("<!--", true),
            ("<head><script>", true),
            ("<head><style>", true),
            ("<head><title>", true),
            ("<body>", true),
            ("<body><!--", true),
            ("<body><script>", false),
            ("<p>shown</p>", false),
            ("shown", false),
            ("<frameset><frame src='frame.html'>", false),
        ] {
            let html = format!("{prefix}{}", " ".repeat(serfa_core::MAX_PAGE_BYTES));
            assert_eq!(shows_nothing(&html), blank, "{prefix}");
        }
    }

    #[test]
    fn question_body_checks_the_schema_depth_before_decoding() {
        let body = |depth: usize| {
            let open = "[".repeat(depth - 1);
            let close = "]".repeat(depth - 1);
            format!(r#"{{"id":"q","schema":{{"default":{open}0{close}}}}}"#)
        };
        let limit = serfa_core::MAX_JSON_DEPTH;

        assert!(question_in(body(limit).as_bytes()).is_ok());

        let error = question_in(body(limit + 1).as_bytes()).unwrap_err();
        assert_eq!(error.code, Code::RequestInvalid);
        assert_eq!(error.message, "too deep");
        assert_eq!(error.details[0].path, "/schema");
    }

    /// Nothing within a bound. A read goes through `spawn_blocking`, so a
    /// single poll cannot tell waiting from reading.
    async fn quiet(stream: &mut (impl Stream + Unpin)) -> bool {
        tokio::time::timeout(Duration::from_millis(300), stream.next())
            .await
            .is_err()
    }

    #[tokio::test]
    async fn a_lagged_subscription_reads_answers_even_if_only_other_ids_remain() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(&dir.path().join("serfa.db"));
        app.serfa.create_question("q", Json("{}".into())).unwrap();
        let (notify, wake) = tokio::sync::broadcast::channel(1);
        let subscription = Subscription {
            app: app.clone(),
            id: "q".into(),
            sent: 0,
            wake,
            restores: 0,
            request: RequestId::default(),
        };
        app.serfa.add_answer("q", None, "first".into()).unwrap();
        let history = app.serfa.answers_after("q", 0).unwrap();
        let mut stream = Box::pin(answer_stream(subscription, history));
        let first = tokio::time::timeout(Duration::from_secs(5), stream.next()).await;
        assert!(first.expect("the first answer comes").is_some());
        app.serfa.add_answer("q", None, "stored".into()).unwrap();

        // An unrelated notification leaves the caught-up subscription waiting.
        notify.send("other".into()).unwrap();
        assert!(quiet(&mut stream).await, "another question's wake read q");

        // Overwrite q's notification while the receiver is idle.
        notify.send("q".into()).unwrap();
        notify.send("other".into()).unwrap();
        let event = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("receiver lag triggers a read");
        assert!(event.is_some());
        // Read from the last emitted position: "first" does not come again.
        assert!(quiet(&mut stream).await, "an answer came twice");
    }

    #[test]
    fn answer_input_applies_the_depth_limit_before_the_use_case() {
        let nested = |depth: usize| format!("{} 1 {}", "[".repeat(depth), "]".repeat(depth));
        let body = |answer: &str| format!(r#"{{"answer":{answer}}}"#);
        let limit = serfa_core::MAX_JSON_DEPTH;

        let at_limit = nested(limit);
        let (answer, _) = answer_in(body(&at_limit).as_bytes()).unwrap();
        assert_eq!(answer, Some(Json(at_limit)));

        let error = answer_in(body(&nested(limit + 1)).as_bytes()).unwrap_err();
        assert_eq!(error.code, Code::RequestInvalid);
        assert_eq!(error.message, "too deep");
        assert_eq!(error.details[0].path, "/answer");
    }
}
