//! HTTP adapter: the routes of contract v2 under `/forms`, and the guards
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
use serfa_core::{Answer, AnswerProvenance, Closure, ClosureProvenance, Json, Links, Reason};
use tokio::sync::broadcast::error::RecvError;

use crate::error::{ApiError, Code, RequestId, panic_message};
use crate::public::PublicUrl;
use crate::{AnswerView, App, ClosureView, QuestionView, blocking};

/// The largest body of `POST /forms/{id}/answers`.
pub const MAX_ANSWER_BODY: usize = 1 << 20;

/// The largest body of `POST /forms`.
pub const MAX_QUESTION_BODY: usize = 1 << 20;

/// The largest copy `POST /admin/restore` takes: the whole base, pages
/// included. Written to disk as it comes, never held in memory.
pub const MAX_RESTORE_BODY: usize = 1 << 30;

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(dashboard))
        .route("/proof", get(proof))
        .route(
            "/forms",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(MAX_QUESTION_BODY)),
        )
        .route("/forms/{id}", get(question))
        .route(
            "/forms/{id}/answers",
            post(add_answer).layer(DefaultBodyLimit::max(MAX_ANSWER_BODY)),
        )
        .route(
            "/forms/{id}/links",
            post(link).layer(DefaultBodyLimit::max(MAX_QUESTION_BODY)),
        )
        .route(
            "/closures",
            post(close).layer(DefaultBodyLimit::max(MAX_ANSWER_BODY)),
        )
        .route(
            "/reopenings",
            post(reopen).layer(DefaultBodyLimit::max(MAX_ANSWER_BODY)),
        )
        .route("/forms/{id}/page", get(page).put(set_page))
        .route("/forms/{id}/events", get(events))
        .route("/questions/{id}/page", get(old_link).fallback(no_route))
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

/// The dashboard: a page without any data, which reads `GET /forms`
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
/// proof tells nothing of it. The public address comes along, if serfa has
/// one: the CLI writes its links with it.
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
    let mut body = serde_json::json!({ "proof": proof });
    if let (Some(public), Some(fields)) = (&app.public, body.as_object_mut()) {
        fields.insert("public_url".into(), public.origin().into());
    }
    json(StatusCode::OK, body)
}

/// Newest first, each with its page link (`null` without a page): the
/// dashboard links every row to its page.
async fn list(State(app): State<App>, headers: HeaderMap) -> Response {
    match blocking(&app.serfa, |s| s.list()).await {
        Ok(qs) => {
            let base = base(&app, &headers);
            let views = qs.into_iter().map(|q| {
                let url = q.has_page.then(|| page_link(&base, &app.token, &q.id));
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

/// `{"id": "...", "schema": {...}}`, with `supersedes` and `follows` if it
/// links to earlier questions. Bearer only: a page answers
/// its question, it does not create others.
async fn create(
    State(app): State<App>,
    Extension(provenance): Extension<ClosureProvenance>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let (id, schema, links) = match question_in(&body) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    match blocking(&app.serfa, move |s| {
        s.create_linked_question(&id, schema, links, provenance)
    })
    .await
    {
        Ok(q) => json(StatusCode::CREATED, QuestionView::from(q)),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// `{"ids": [...], "reason": "cancelled" | "superseded", "superseded_by":
/// "...", "comment": "..."}`: closes every question of `ids`, or none.
/// The token or the dashboard key: the dashboard closes questions too.
/// The result leaves the comment out: the client just sent it, and it would
/// come back once per question.
async fn close(
    State(app): State<App>,
    Extension(provenance): Extension<ClosureProvenance>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let (ids, reason, comment) = match closure_in(&body) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let closing = ids.clone();
    match blocking(&app.serfa, move |s| {
        s.close(&closing, reason, comment, provenance)
    })
    .await
    {
        Ok(closure) => {
            let closure = Closure {
                comment: String::new(),
                ..closure
            };
            let closed: Vec<_> = ids
                .into_iter()
                .map(|id| serde_json::json!({"id": id, "closure": ClosureView::from(closure.clone())}))
                .collect();
            json(StatusCode::OK, closed)
        }
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// `{"ids": [...]}`: reopens every question of `ids`, or none. The token or
/// the dashboard key, as to close.
async fn reopen(State(app): State<App>, body: Result<Bytes, BytesRejection>) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let ids = match only_ids(&body, "ids", "invalid reopening") {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let reopening = ids.clone();
    match blocking(&app.serfa, move |s| s.reopen(&reopening)).await {
        Ok(at) => {
            let reopened: Vec<_> = ids
                .into_iter()
                .map(|id| serde_json::json!({"id": id, "reopened_at": at.0}))
                .collect();
            json(StatusCode::OK, reopened)
        }
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// `{"follows": [...]}`: the question follows each of them. Bearer only.
async fn link(State(app): State<App>, Id(id): Id, body: Result<Bytes, BytesRejection>) -> Response {
    let body = match body {
        Ok(b) => b,
        Err(e) => return body_error(e),
    };
    let follows = match only_ids(&body, "follows", "invalid links") {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    match blocking(&app.serfa, move |s| s.follow(&id, &follows)).await {
        Ok(q) => json(StatusCode::OK, QuestionView::from(q)),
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
    // A page over the limit is refused for its size, whatever it holds.
    if body.len() > serfa_core::MAX_PAGE_BYTES {
        return ApiError::from(serfa_core::Error::PageTooLarge).into_response();
    }
    let Ok(html) = std::str::from_utf8(&body) else {
        return ApiError::new(Code::RequestInvalid, "page is not UTF-8").into_response();
    };
    let html = html.to_owned();
    let url = page_link(&base(&app, &headers), &app.token, &id);
    match blocking(&app.serfa, move |s| {
        if !html.is_empty() && shows_nothing(&html) {
            return Ok(false);
        }
        s.set_page(&id, &html).map(|()| true)
    })
    .await
    {
        Ok(true) => json(StatusCode::OK, serde_json::json!({ "url": url })),
        Ok(false) => ApiError::new(Code::RequestInvalid, BLANK_PAGE).into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// Why `PUT …/page` refuses a page that [`shows_nothing`].
pub const BLANK_PAGE: &str = "page shows nothing: its body is empty once parsed; an unclosed <!--, <script>, <style> or <title> swallows the rest of the file";

/// Whether a page leaves the tab blank: its body, parsed as a browser does,
/// holds no element and no text. A frameset has no body and shows its frames.
/// Above 1 MiB, require confirmed content in that prefix, without finishing
/// an incomplete token at the cutoff. The remainder is not parsed.
///
/// The parser reads the page in chunks and stops at the first confirmed
/// content. Past [`ANALYSIS_BUDGET`] or [`ANALYSIS_NODES`] without it, the
/// page is let through: it could not be shown blank.
pub fn shows_nothing(html: &str) -> bool {
    analyze(html).0
}

/// The verdict of [`shows_nothing`], and how many nodes the analysis built.
fn analyze(html: &str) -> (bool, usize) {
    let end = html.floor_char_boundary(serfa_core::MAX_PAGE_BYTES);
    let prefix = html.get(..end).unwrap_or_default();
    let mut seen = 0;
    // Up to 1 MiB the prefix is the whole file: finish it at its real end.
    let (document, read) = parse_bounded(
        prefix,
        html.len() <= serfa_core::MAX_PAGE_BYTES,
        |document| {
            let shown = has_page_content(document, seen);
            seen = document.tree.nodes().len();
            shown
        },
    );
    let nodes = document.tree.nodes().len();
    (read && !has_page_content(&document, 0), nodes)
}

/// The document `html` builds, and whether it was read to the end. The
/// parser reads `html` in chunks of [`ANALYSIS_CHUNK`]: after each, it
/// stops early, with a partial document, past [`ANALYSIS_BUDGET`] or
/// [`ANALYSIS_NODES`] (html5ever takes more than linear time on some
/// pages), or when `stop` says so. `at_end`: `html` ends where the file
/// does, so a token still open there is finished; otherwise it stays
/// incomplete.
pub(crate) fn parse_bounded(
    html: &str,
    at_end: bool,
    mut stop: impl FnMut(&scraper::Html) -> bool,
) -> (scraper::Html, bool) {
    use html5ever::TokenizerResult;
    use html5ever::tokenizer::{BufferQueue, Tokenizer};
    use html5ever::tree_builder::TreeSink;

    let started = std::time::Instant::now();
    let mut rest = html;
    let sink = scraper::HtmlTreeSink::new(scraper::Html::new_document());
    let builder = html5ever::tree_builder::TreeBuilder::new(sink, Default::default());
    let tokenizer = Tokenizer::new(Capped(builder), Default::default());
    let document = || tokenizer.sink.0.sink.0.borrow();
    let input = BufferQueue::default();
    while !rest.is_empty() {
        let cut = rest.floor_char_boundary(ANALYSIS_CHUNK);
        let (chunk, tail) = rest.split_at_checked(cut).unwrap_or((rest, ""));
        input.push_back(chunk.into());
        // A script end tag or a charset <meta> suspends the tokenizer too:
        // it goes on, as in html5ever's own driver, until the chunk is read
        // or the node cap stopped it.
        loop {
            match tokenizer.feed(&input) {
                TokenizerResult::Done => break,
                TokenizerResult::Script(_) if document().tree.nodes().len() > ANALYSIS_NODES => {
                    break;
                }
                _ => {}
            }
        }
        rest = tail;
        let document = document();
        if document.tree.nodes().len() > ANALYSIS_NODES
            || started.elapsed() > ANALYSIS_BUDGET
            || stop(&document)
        {
            drop(document);
            return (tokenizer.sink.0.sink.finish(), false);
        }
    }
    if at_end {
        tokenizer.end();
    }
    (tokenizer.sink.0.sink.finish(), true)
}

/// html5ever's tree builder, whose tokenizer stops after a tag once the
/// document holds more than [`ANALYSIS_NODES`] nodes: a tag, or the text
/// before it, can reopen every formatting element still listed. Only a
/// tag may stop the tokenizer; html5ever asserts that text never does,
/// and no tag is emitted at the end of input.
struct Capped<H>(html5ever::tree_builder::TreeBuilder<H, scraper::HtmlTreeSink>);

impl<H: Clone> html5ever::tokenizer::TokenSink for Capped<H>
where
    scraper::HtmlTreeSink: html5ever::tree_builder::TreeSink<Handle = H>,
{
    type Handle = H;

    fn process_token(
        &self,
        token: html5ever::tokenizer::Token,
        line_number: u64,
    ) -> html5ever::tokenizer::TokenSinkResult<H> {
        use html5ever::tree_builder::TreeSink;

        let tag = matches!(token, html5ever::tokenizer::Token::TagToken(_));
        let result = self.0.process_token(token, line_number);
        if tag && self.0.sink.0.borrow().tree.nodes().len() > ANALYSIS_NODES {
            return html5ever::tokenizer::TokenSinkResult::Script(self.0.sink.get_document());
        }
        result
    }

    fn end(&self) {
        self.0.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.0
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// How long a page analysis may run: the blank-page check of the server,
/// the reference check of `serfa publish`. html5ever takes more than
/// linear time on some pages: nested elements, the attributes of one tag,
/// end tags under deep nesting. About 80 ms for a blank 1 MiB in release.
const ANALYSIS_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// How many nodes the analysis may build: reopened formatting elements
/// multiply them. A blank 1 MiB of comments and spaces builds about
/// 260,000.
const ANALYSIS_NODES: usize = 1 << 19;

/// What the analysis parses between two looks at the document.
const ANALYSIS_CHUNK: usize = 4 << 10;

/// Whether a node built after the first `skip` shows something: an element
/// or text in the body, or a frameset. A page only adds nodes, so a later
/// look skips those already seen; text appended to a seen node waits for
/// the final look, which skips none.
fn has_page_content(html: &scraper::Html, skip: usize) -> bool {
    use scraper::{ElementRef, Node};

    // The root element: an element right under the document. An unfinished
    // document can still have none (for example, a long leading comment).
    let root = |element: ElementRef| element.parent().is_some_and(|d| d.parent().is_none());
    let nodes = html.tree.nodes();
    let new = nodes.len().saturating_sub(skip);
    nodes.rev().take(new).any(|node| {
        let Some(parent) = node.parent().and_then(ElementRef::wrap) else {
            return false;
        };
        let in_body = || {
            parent.value().name() == "body"
                && parent.parent().and_then(ElementRef::wrap).is_some_and(root)
        };
        match node.value() {
            Node::Element(e) if e.name() == "frameset" => root(parent),
            Node::Element(_) => in_body(),
            Node::Text(text) => in_body() && !text.trim().is_empty(),
            _ => false,
        }
    })
}

/// What an id path segment keeps as is: RFC 3986 unreserved characters.
pub const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The page link of a question, with its key: the same for `PUT …/page`,
/// `GET /forms` and `serfa show`. `base` is what [`base`] gives.
pub fn page_link(base: &str, token: &str, id: &str) -> String {
    let key = crate::token::question_key(token, id);
    let id = utf8_percent_encode(id, SEGMENT);
    format!("{base}/forms/{id}/page?key={key}")
}

fn host(headers: &HeaderMap) -> &str {
    headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
}

/// What the links start with: the public address if serfa has one, whoever
/// asks, since an agent beside serfa gives its link to a person elsewhere;
/// else the address the request came to.
pub(crate) fn base(app: &App, headers: &HeaderMap) -> String {
    match &app.public {
        Some(public) => public.origin().to_owned(),
        None => format!("http://{}", host(headers)),
    }
}

/// The page; through its link (`?key=`), the transition page that sets the
/// key's cookie first.
async fn page(
    State(app): State<App>,
    Id(id): Id,
    uri: axum::http::Uri,
    headers: HeaderMap,
    relayed: Option<Extension<Relayed>>,
) -> Response {
    if let Some(Extension(relayed)) = relayed {
        let secure = app
            .public
            .as_ref()
            .is_some_and(|p| p.is_host(host(&headers)));
        return transition(&app, id, uri.path(), relayed, secure).await;
    }
    match blocking(&app.serfa, move |s| s.page(&id)).await {
        Ok(html) => ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// A page link made before contract v7 lives where serfa cannot rewrite it:
/// a conversation, an email. It leads to the new one, which checks its key.
async fn old_link(uri: axum::http::Uri) -> axum::response::Redirect {
    let target = uri.path_and_query().map_or("", |p| p.as_str());
    let rest = target.strip_prefix("/questions").unwrap_or_default();
    axum::response::Redirect::temporary(&format!("/forms{rest}"))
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
    let (pending, closure) = match blocking(&app.serfa, move |s| s.watch(&check, after)).await {
        Ok(pending) => pending,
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
    let stream = std::panic::AssertUnwindSafe(answer_stream(subscription, pending, closure))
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
    /// The answers read, then the closure if the question is closed.
    Emit(std::vec::IntoIter<Answer>, Option<Closure>),
    Wait,
    Read,
    /// The `closed` event went: the stream ends.
    Closed,
}

/// Subscribe before reading history. A wake (including receiver lag) means
/// read again from the last emitted position; it never carries the answer.
/// Ends when a restore replaced the base: positions would no longer match.
/// Ends too once the question is closed, after a `closed` event.
fn answer_stream(
    subscription: Subscription,
    history: Vec<Answer>,
    closure: Option<Closure>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let initial = (subscription, Phase::Emit(history.into_iter(), closure));
    futures_util::stream::unfold(initial, |(mut sub, mut phase)| async move {
        loop {
            // Check again after each read: a restore may have replaced the
            // base while the query was waiting for its connection.
            if sub.app.restores.load(Ordering::Relaxed) != sub.restores {
                return None;
            }
            phase = match phase {
                Phase::Emit(mut answers, closure) => {
                    if let Some(answer) = answers.next() {
                        sub.sent = sub.sent.saturating_add(1);
                        let data =
                            serde_json::to_string(&AnswerView::from(answer)).unwrap_or_default();
                        let event = Event::default().id(sub.sent.to_string()).data(data);
                        return Some((Ok(event), (sub, Phase::Emit(answers, closure))));
                    }
                    if let Some(closure) = closure {
                        let data = serde_json::json!({ "closure": ClosureView::from(closure) });
                        let event = Event::default().event("closed").data(data.to_string());
                        return Some((Ok(event), (sub, Phase::Closed)));
                    }
                    Phase::Wait
                }
                Phase::Closed => return None,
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
                    match blocking(&sub.app.serfa, move |s| s.watch(&id, sent)).await {
                        Ok((answers, closure)) => Phase::Emit(answers.into_iter(), closure),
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
                "forms": r.counts.questions,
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
/// `GET /forms/{id}/page?key=…`, given by `PUT /forms/{id}/page`,
/// sets that cookie.
///
/// The dashboard page at `/` opens without anything: it holds no data. It
/// sends the dashboard key as `Authorization: Bearer`, which opens
/// `GET /forms`, `POST /closures` and `POST /reopenings` only. On
/// `GET /questions`, gone since contract v7, it gets `404`: an inbox left open
/// since before forgets its key at any `401`.
/// `GET /proof` opens without anything too: a client calls it before it sends the token.
/// So does a page link made before contract v7: it only redirects.
pub async fn authorized(State(token): State<Arc<str>>, mut req: Request, next: Next) -> Response {
    let (method, path) = (req.method(), req.uri().path());
    if method == Method::GET && (path == "/" || path == "/proof")
        || matches!(*method, Method::GET | Method::HEAD) && path.starts_with("/p/")
        || method == Method::GET && is_old_link(path)
    {
        return next.run(req).await;
    }
    let dashboard_route = method == Method::GET && matches!(path, "/forms" | "/questions")
        || method == Method::POST && matches!(path, "/closures" | "/reopenings");
    let dashboard = crate::token::dashboard_key(&token);
    let bearers: Vec<&str> = header_values(req.headers(), header::AUTHORIZATION)
        .filter_map(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim())
        .collect();
    let account = bearers.iter().any(|t| crate::token::matches(&token, t));
    let dashboard = dashboard_route && bearers.iter().any(|t| crate::token::matches(&dashboard, t));
    let bearer = account || dashboard;
    let Some((raw_id, link)) = page_route(&req) else {
        return if bearer {
            if req.method() == Method::POST {
                // The token comes first when both are sent, as for answers.
                let closure = if account {
                    ClosureProvenance::AccountToken
                } else {
                    ClosureProvenance::DashboardKey
                };
                req.extensions_mut().insert(closure);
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
        // The page handler answers with the transition page: it reads
        // whether the question is closed.
        let relayed = Relayed {
            raw_id: raw_id.to_owned(),
            key,
        };
        req.extensions_mut().insert(relayed);
        return next.run(req).await;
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

/// `/questions/{id}/page`: [`old_link`] redirects it, whoever asks.
fn is_old_link(path: &str) -> bool {
    path.strip_prefix("/questions/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(id, route)| !id.is_empty() && route == "page")
}

/// For the routes a page uses (`GET /forms/{id}`, `GET …/page`,
/// `GET …/events`, `POST …/answers`): the id as it appears in the path, and
/// the `key` of a page link.
fn page_route(req: &Request) -> Option<(&str, Option<&str>)> {
    let rest = req.uri().path().strip_prefix("/forms/")?;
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

/// A page link whose key the guard checked: the page handler answers with
/// the transition page.
#[derive(Clone)]
pub struct Relayed {
    /// The id as it appears in the path.
    raw_id: String,
    key: String,
}

/// The transition page of a page link: for an open question, [`relay`];
/// for a closed one, a banner that says so and lets the human choose:
/// open the question that replaces it, or answer anyway.
/// The cookie is set either way.
async fn transition(app: &App, id: String, path: &str, relayed: Relayed, secure: bool) -> Response {
    let Relayed { raw_id, key } = relayed;
    let question = blocking(&app.serfa, move |s| s.get(&id)).await;
    // An unknown question, or a failure: the page itself will say so.
    let Ok(serfa_core::Question {
        id,
        schema,
        closure: Some(closure),
        ..
    }) = question
    else {
        return relay(path, &raw_id, &key, secure);
    };
    let successor = match &closure.reason {
        Reason::SupersededBy(by) => {
            let by = by.clone();
            let check = by.clone();
            let has_page = blocking(&app.serfa, move |s| s.get(&check))
                .await
                .is_ok_and(|q| q.has_page);
            let link = has_page.then(|| {
                let key = crate::token::question_key(&app.token, &by);
                format!(
                    "/forms/{}/page?key={key}",
                    utf8_percent_encode(&by, SEGMENT)
                )
            });
            Some((by, link))
        }
        Reason::Cancelled => None,
    };
    let title = serde_json::from_str::<serde_json::Value>(&schema.0)
        .ok()
        .and_then(|s| s.get("title").and_then(|t| t.as_str()).map(str::to_owned))
        .unwrap_or(id);
    let html = banner(&title, &closure, successor, path);
    let mut res = transition_response(&raw_id, &key, secure, html);
    // It shows text from clients: nothing on it runs, nothing loads.
    res.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
    );
    res
}

/// The banner of a closed question, in French as the dashboard. `successor`
/// is the id that replaces it, and the link to its page when it has one.
fn banner(
    title: &str,
    closure: &Closure,
    successor: Option<(String, Option<String>)>,
    page: &str,
) -> String {
    let (state, open) = match &successor {
        Some((by, link)) => (
            format!("Archivé, remplacé par <b>{}</b>", escape(by)),
            link.as_ref().map(|link| {
                format!(
                    r#"<a class="go primary" href="{}">Ouvrir {}</a>"#,
                    escape(link),
                    escape(by)
                )
            }),
        ),
        None => ("Archivé".to_owned(), None),
    };
    let comment = match closure.comment.as_str() {
        "" => String::new(),
        c => format!("<blockquote>{}</blockquote>", escape(c)),
    };
    format!(
        r#"<!doctype html><html lang="fr"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{title} · serfa</title>
<style>
:root {{ --bg: #f6f4ef; --card: #fff; --fg: #1d1d1f; --muted: #6e6e73; --line: #e7e3da; --accent: #0a66d8; --wait: #b7791f; --wait-bg: #fdf3e1; }}
@media (prefers-color-scheme: dark) {{ :root {{ --bg: #161618; --card: #212124; --fg: #ececee; --muted: #9a9aa0; --line: #313136; --accent: #5aa2ff; --wait: #f0b44c; --wait-bg: #3a2e16; }} }}
body {{ font: 14px/1.45 -apple-system, system-ui, sans-serif; color: var(--fg); background: var(--bg); margin: 0; }}
main {{ max-width: 560px; margin: 12vh auto 0; padding: 0 16px; }}
.card {{ background: var(--card); border: 1px solid var(--line); border-radius: 12px; padding: 20px 22px; }}
h1 {{ font-size: 17px; margin: 0 0 10px; overflow-wrap: anywhere; }}
.state {{ display: inline-block; color: var(--wait); background: var(--wait-bg); border-radius: 999px; padding: 2px 10px; font-weight: 600; overflow-wrap: anywhere; }}
blockquote {{ margin: 14px 0 0; padding-left: 12px; border-left: 3px solid var(--line); color: var(--muted); white-space: pre-wrap; overflow-wrap: anywhere; }}
nav {{ display: flex; flex-wrap: wrap; gap: 8px; margin-top: 18px; }}
a.go {{ text-decoration: none; padding: 6px 14px; border-radius: 8px; color: var(--accent); border: 1px solid var(--line); }}
a.go.primary {{ background: var(--accent); color: #fff; border-color: var(--accent); }}
.note {{ color: var(--muted); font-size: 12px; margin: 12px 0 0; }}
</style>
<main><div class="card" role="alert"><h1>{title}</h1><span class="state">{state}</span>{comment}
<nav>{open}<a class="go" href="{page}">Répondre quand même</a></nav>
<p class="note">Une réponse envoyée maintenant est gardée, mais personne n’est prévenu.</p></div></main>"#,
        title = escape(title),
        open = open.unwrap_or_default(),
        page = escape(page),
    )
}

/// Text from a client, as HTML text or attribute value.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Sets the question key and reloads the page without it in its address.
/// A relay page rather than a 303: after a link clicked on another site,
/// the redirect would still count as cross-site and the browser would hold
/// back a SameSite=Strict cookie. The refresh starts from serfa's own
/// origin, so it carries the cookie.
fn relay(page: &str, raw_id: &str, key: &str, secure: bool) -> Response {
    let page = page.replace('&', "&amp;").replace('"', "&quot;");
    let html = format!(r#"<!doctype html><meta http-equiv="refresh" content="0; url={page}">"#);
    transition_response(raw_id, key, secure, html)
}

/// A transition page: it sets the question key's cookie, and stays out of
/// caches and of the `Referer` of the next page. `secure`: opened at the
/// public address, over HTTPS; on loopback, over HTTP, Safari would drop a
/// `Secure` cookie.
fn transition_response(raw_id: &str, key: &str, secure: bool, html: String) -> Response {
    let cookie = format!(
        "serfa_key={key}; HttpOnly; SameSite=Strict;{} Path=/forms/{}",
        if secure { " Secure;" } else { "" },
        raw_id.replace(';', "%3B")
    );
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
        "missing or wrong token: use the serfa command, which sends it for you (serfa show <id> prints the link that opens a form's page, serfa upload <id> <page.html> replaces the page); a client of your own sends Authorization: Bearer <token>, read from the token file beside serfa's database (~/.serfa/token by default)",
    );
    ([(header::WWW_AUTHENTICATE, "Bearer")], error).into_response()
}

/// Keeps the web out of a server meant for this machine:
/// - a `Host` other than loopback, or than the public address if serfa has
///   one, is refused, which defeats DNS rebinding;
/// - a target that names a host (absolute form) is refused: RFC 9112 puts
///   it before `Host`, and serfa is no proxy;
/// - a write (anything but GET, HEAD, OPTIONS) whose `Origin` is not serfa's
///   own is refused, which defeats a blind POST from another site, and from
///   another port of the same host: the browser sends the page key there too.
///
/// `Host` and `Origin` alone decide. `X-Forwarded-*` and the identity headers
/// of a proxy open nothing: any account of this machine reaches the port and
/// writes them.
pub async fn own_address_only(
    State(public): State<Option<PublicUrl>>,
    req: Request,
    next: Next,
) -> Response {
    let answers = match public {
        Some(_) => "serfa only answers on loopback and at its --public-url",
        None => "serfa only answers on loopback",
    };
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
                format!("send one Host header: {answers}"),
            )
            .into_response();
        }
    };
    let public = public.filter(|p| p.is_host(host));
    if public.is_none() && crate::cli::loopback_addr(host).is_err() {
        // Cut and escaped: the client does not write what it wants into the
        // answer. `to_str` left visible ASCII and tabs: 64 bytes, 64 chars.
        let shown = match host.get(..64) {
            Some(cut) if host.len() > 64 => format!("{cut:?}…"),
            _ => format!("{host:?}"),
        };
        return ApiError::new(
            Code::ForbiddenOrigin,
            format!("host {shown} is not allowed: {answers}"),
        )
        .into_response();
    }
    let own = |origin: &HeaderValue| match &public {
        // The proxy speaks HTTPS only: `http://` is not a page of serfa.
        Some(public) => origin == public.origin(),
        None => own_origin(origin, host),
    };
    let write = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if write && req.headers().get(header::ORIGIN).is_some_and(|o| !own(o)) {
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

/// `{"id": "...", "schema": <json>}`, both required, and `supersedes` and
/// `follows`, two lists of question ids, optional; nothing else. The
/// schema is stored as parsed: its properties keep their order.
fn question_in(body: &[u8]) -> Result<(String, Json, Links), ApiError> {
    // Not JSON, not UTF-8, something after the object, or not an object:
    // the body as a whole is at fault.
    let Fields(fields) = serde_json::from_slice(body).map_err(|e| {
        ApiError::new(Code::RequestInvalid, "unreadable body: send a JSON object")
            .detail("", e.to_string())
    })?;
    let mut error = ApiError::new(Code::RequestInvalid, "invalid form");
    let (mut id, mut schema, mut links) = (None, None, Links::default());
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
            // null counts as absent, as `answer: null` does.
            "supersedes" | "follows" if value.get() == "null" => {}
            "supersedes" | "follows" => match id_list(value.get()) {
                Ok(ids) if name == "supersedes" => links.supersedes = ids,
                Ok(ids) => links.follows = ids,
                Err(why) => error = error.detail(path, why),
            },
            _ => {
                error = error.detail(
                    path,
                    "unknown field: send id, schema, supersedes and follows only",
                )
            }
        }
    }
    if !seen.contains("id") {
        error = error.detail("/id", "required");
    }
    if !seen.contains("schema") {
        error = error.detail("/schema", "required");
    }
    match (id, schema) {
        (Some(id), Some(schema)) if error.details.is_empty() => Ok((id, schema?, links)),
        _ => Err(error),
    }
}

/// A list of question ids, as JSON text.
fn id_list(raw: &str) -> Result<Vec<String>, &'static str> {
    serde_json::from_str(raw).map_err(|_| "must be an array of form ids")
}

/// The reason of a closure, from its two fields, `None` when absent:
/// `cancelled`, or `superseded` with the id that replaces it. What is
/// wrong goes to `error`, at the field's pointer.
fn reason_in(
    reason: Option<&str>,
    by: Option<String>,
    mut error: ApiError,
) -> Result<Reason, ApiError> {
    match (reason, by) {
        (Some("cancelled"), None) => return Ok(Reason::Cancelled),
        (Some("superseded"), Some(by)) => return Ok(Reason::SupersededBy(by)),
        (None, _) => error = error.detail("/reason", "required"),
        (Some("cancelled"), Some(_)) => {
            error = error.detail("/superseded_by", "only with reason superseded")
        }
        (Some("superseded"), None) => {
            error = error.detail("/superseded_by", "required with reason superseded")
        }
        (Some(_), _) => error = error.detail("/reason", "must be cancelled or superseded"),
    }
    Err(error)
}

/// `{"ids": [...], "reason": "...", "superseded_by": "...", "comment":
/// "..."}`: `ids` and `reason` required, `superseded_by` with `superseded`
/// only, `comment` optional; nothing else.
fn closure_in(body: &[u8]) -> Result<(Vec<String>, Reason, String), ApiError> {
    let Fields(fields) = serde_json::from_slice(body).map_err(|e| {
        ApiError::new(Code::RequestInvalid, "unreadable body: send a JSON object")
            .detail("", e.to_string())
    })?;
    let mut error = ApiError::new(Code::RequestInvalid, "invalid closure");
    let (mut ids, mut reason, mut by, mut comment) = (None, None, None, String::new());
    let mut seen = BTreeSet::new();
    for (name, value) in fields {
        let path = crate::json::pointer(&name);
        if !seen.insert(name.clone()) {
            error = error.detail(path, "field appears twice");
            continue;
        }
        let text = || serde_json::from_str::<String>(value.get()).map_err(|_| "must be a string");
        match name.as_str() {
            "ids" => match id_list(value.get()) {
                Ok(v) => ids = Some(v),
                Err(why) => error = error.detail(path, why),
            },
            "reason" => match text() {
                Ok(v) => reason = Some(v),
                Err(why) => error = error.detail(path, why),
            },
            "superseded_by" | "comment" if value.get() == "null" => {}
            "superseded_by" => match text() {
                Ok(v) => by = Some(v),
                Err(why) => error = error.detail(path, why),
            },
            "comment" => match text() {
                Ok(v) => comment = v,
                Err(why) => error = error.detail(path, why),
            },
            _ => {
                error = error.detail(
                    path,
                    "unknown field: send ids, reason, superseded_by and comment only",
                )
            }
        }
    }
    if !seen.contains("ids") {
        error = error.detail("/ids", "required");
    }
    let reason = reason_in(reason.as_deref(), by, error.clone());
    match (ids, reason) {
        (Some(ids), Ok(reason)) if error.details.is_empty() => Ok((ids, reason, comment)),
        (_, Err(e)) => Err(e),
        _ => Err(error),
    }
}

/// `{"<field>": [...]}`, a list of question ids, required, nothing else.
fn only_ids(body: &[u8], field: &str, invalid: &str) -> Result<Vec<String>, ApiError> {
    let Fields(fields) = serde_json::from_slice(body).map_err(|e| {
        ApiError::new(Code::RequestInvalid, "unreadable body: send a JSON object")
            .detail("", e.to_string())
    })?;
    let mut error = ApiError::new(Code::RequestInvalid, invalid);
    let mut ids = None;
    for (name, value) in fields {
        let path = crate::json::pointer(&name);
        if name != field {
            error = error.detail(path, format!("unknown field: send {field} only"));
        } else if ids.is_some() {
            error = error.detail(path, "field appears twice");
        } else {
            match id_list(value.get()) {
                Ok(v) => ids = Some(v),
                Err(why) => {
                    ids = Some(Vec::new());
                    error = error.detail(path, why)
                }
            }
        }
    }
    match ids {
        Some(ids) if error.details.is_empty() => Ok(ids),
        None => Err(error.detail(format!("/{field}"), "required")),
        Some(_) => Err(error),
    }
}

/// The most members a body may have: far more than any route reads. Each
/// unknown or repeated member gets its line in the answer, so without a
/// bound a 1 MiB body costs two hundred times its size.
const MAX_FIELDS: usize = 64;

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
                    if fields.len() == MAX_FIELDS {
                        return Err(serde::de::Error::custom(format!(
                            "more than {MAX_FIELDS} fields"
                        )));
                    }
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

    /// The verdict on `html`, or `None` past `limit`: the analysis runs on
    /// its own thread, so a slow one fails the test instead of hanging it.
    fn analyzed_within(limit: Duration, html: String) -> Option<bool> {
        let (verdict, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || verdict.send(shows_nothing(&html)));
        received.recv_timeout(limit).ok()
    }

    /// A template page whose `k` formatting elements each `<p>x` reopens,
    /// up to 1 MiB. Twelve names in turn, distinct attributes.
    fn reopening(k: usize) -> String {
        let names = [
            "b", "big", "code", "em", "font", "i", "s", "small", "strike", "strong", "tt", "u",
        ];
        let mut html = String::from("<template><div>");
        for (i, name) in names.iter().cycle().take(k).enumerate() {
            html.push_str(&format!("<{name} a={i}>"));
        }
        html.push_str("</div>");
        while html.len() <= serfa_core::MAX_PAGE_BYTES - 4 {
            html.push_str("<p>x");
        }
        html
    }

    /// One start tag per nesting level: html5ever scans the stack of open
    /// elements on each, about six minutes for 1 MiB in release. Body
    /// content shows in the first element: the analysis stops there, long
    /// before its budget.
    #[test]
    fn nested_elements_are_analyzed_in_bounded_time() {
        let html = "<div>".repeat(serfa_core::MAX_PAGE_BYTES / 5);
        let verdict = analyzed_within(ANALYSIS_BUDGET / 2, html);
        assert_eq!(verdict, Some(false));
    }

    /// Pages that confirm no body content and cost the parser more than
    /// linear time: the analysis gives up within its budget and lets them
    /// through, since it could not show that they are blank.
    #[test]
    fn a_page_too_slow_to_analyze_is_let_through() {
        let mib = serfa_core::MAX_PAGE_BYTES;
        let mut attributes = String::from("<head><link");
        for i in 0.. {
            if attributes.len() > mib - 16 {
                break;
            }
            attributes.push_str(&format!(" a{i}"));
        }
        for (name, html) in [
            (
                "template nesting",
                format!("<template>{}", "<div>".repeat(mib / 5 - 2)),
            ),
            ("attributes", attributes),
            (
                "end tags",
                format!(
                    "<template>{}{}",
                    "<span>".repeat(500),
                    "</x>".repeat((mib - 3010) / 4)
                ),
            ),
        ] {
            assert!(html.len() <= mib, "{name}");
            let verdict = analyzed_within(Duration::from_secs(10), html);
            assert_eq!(verdict, Some(false), "{name}");
        }
    }

    /// Formatting elements a template reopens in each new block: nodes
    /// multiply (2 GB in 2 s in release). The analysis stops at its node
    /// cap, well before its time budget. A blank body of comments and
    /// spaces stays below that cap.
    #[test]
    fn page_analysis_caps_the_nodes_it_builds() {
        let mib = serfa_core::MAX_PAGE_BYTES;
        let mut reopened = String::from("<template><div>");
        for i in 0..200 {
            reopened.push_str(&format!("<b a={i}>"));
        }
        reopened.push_str("</div>");
        while reopened.len() < mib - 16 {
            reopened.push_str("<div>x</div>");
        }
        let started = std::time::Instant::now();
        assert!(!shows_nothing(&reopened));
        assert!(started.elapsed() < ANALYSIS_BUDGET);
        let comments = format!("<body>{}", " <!---->".repeat(mib / 8 - 1));
        assert!(shows_nothing(&comments));
    }

    /// A frameset shows only as a child of the root element: one an SVG
    /// builds inside a template shows nothing.
    #[test]
    fn page_analysis_counts_only_the_root_frameset() {
        assert!(shows_nothing(
            "<template><svg><frameset></frameset></svg></template>"
        ));
        assert!(!shows_nothing("<frameset></frameset>"));
    }

    /// Formatting elements with distinct names and attributes, closed by
    /// `</div>`, are all reopened by the text of each `<p>x`: about 1,000
    /// times their number per 4 KiB chunk. The node cap applies after
    /// each tag, not each chunk: the analysis stops just past it.
    #[test]
    fn page_analysis_caps_nodes_after_each_tag() {
        let k = 2000;
        let html = reopening(k);
        let (blank, nodes) = analyze(&html);
        assert!(!blank);
        assert!(nodes > ANALYSIS_NODES, "stopped by its node cap: {nodes}");
        assert!(nodes <= ANALYSIS_NODES + 2 * k, "{nodes}");
    }

    /// A `<meta>` that declares a charset suspends the tokenizer, as a
    /// script end tag does: the analysis reads on after both.
    #[test]
    fn page_analysis_reads_on_after_a_charset() {
        for head in [
            "<meta charset=utf-8>",
            r#"<meta http-equiv="Content-Type" content="text/html; charset=utf-8">"#,
            "<head><script>go()</script></head>",
        ] {
            assert!(!shows_nothing(&format!("{head}<p>x")), "{head}");
            assert!(shows_nothing(&format!("{head}<!--<p>x")), "{head}");
        }
    }

    /// The analysis reads its input in chunks: a cut never splits a
    /// character, and content after the first chunk still counts.
    #[test]
    fn page_analysis_cuts_chunks_at_utf8_boundaries() {
        assert!(!shows_nothing(&"€".repeat(5000)));
        let late = format!("<!--{}--><p>shown</p>", " ".repeat(64 << 10));
        assert!(!shows_nothing(&late));
        let blank = format!("<!--{}-->", " ".repeat(64 << 10));
        assert!(shows_nothing(&blank));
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
        let mut stream = Box::pin(answer_stream(subscription, history, None));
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

    /// Every parser of a body stops at `MAX_FIELDS`, and says so once
    /// instead of once per member.
    #[test]
    fn a_body_of_too_many_fields_is_refused_as_a_whole() {
        let body = |n: usize| format!("{{{}}}", vec![r#""":0"#; n].join(","));
        let refusals = |n: usize| {
            let body = body(n);
            let body = body.as_bytes();
            [
                answer_in(body).unwrap_err(),
                question_in(body).unwrap_err(),
                closure_in(body).unwrap_err(),
                only_ids(body, "ids", "invalid reopening").unwrap_err(),
            ]
        };
        for error in refusals(MAX_FIELDS) {
            assert_eq!(error.code, Code::RequestInvalid);
            assert!(error.details.len() >= MAX_FIELDS, "{error:?}");
        }
        for error in refusals(MAX_FIELDS + 1) {
            assert_eq!(error.code, Code::RequestInvalid);
            assert!(error.details.len() <= 1, "{error:?}");
            let said = format!("{} {:?}", error.message, error.details);
            assert!(said.contains("more than 64 fields"), "{said}");
        }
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
