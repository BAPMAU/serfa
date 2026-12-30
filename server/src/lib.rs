//! serfa's adapters around `serfa-core`: SQLite storage, JSON Schema
//! validation, the system clock, an in-process answer signal, the HTTP
//! entry point, and the command line, a client of the HTTP API.

// #11: no panic outside tests. An exception is written where it is, with
// its reason (#[allow(..., reason = "...")]).
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::arithmetic_side_effects,
        clippy::let_underscore_must_use
    )
)]

mod bounds;
pub mod cli;
pub mod error;
pub mod http;
pub mod json;
pub mod log;
mod pages;
pub mod public;
pub mod schema;
pub mod slots;
pub mod sqlite;
pub mod token;

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use serde_json::value::RawValue;
use serfa_core::{
    Answer, AnswerSignal, Clock, Closure, Json, Link, Links, Question, Reason, Serfa, Timestamp,
};
use tokio::sync::broadcast;

/// `serfa -version`: `SERFA_VERSION` at build time (the brew formula sets it),
/// else the crate version.
pub const VERSION: &str = match option_env!("SERFA_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// What starts and restarts serfa, in the messages: the systemd user unit on
/// Linux (`packaging/linux/serfa.service`), the brew formula's service elsewhere.
pub(crate) const SERVICE: &str = if cfg!(target_os = "linux") {
    "systemctl --user"
} else {
    "brew services"
};

/// Everything an entry point needs: the use cases, the answer signal and the
/// token every request must carry; the store itself, for `dump` and
/// `restore`.
#[derive(Clone)]
pub struct App {
    pub serfa: Arc<Serfa>,
    pub answers: broadcast::Sender<String>,
    pub token: Arc<str>,
    /// Where the browsers of other machines reach serfa, if a proxy publishes
    /// it: every link starts with it.
    pub public: Option<public::PublicUrl>,
    /// The store itself, for `dump` and `restore`; `None` when serfa runs
    /// degraded, its base unusable.
    pub store: Option<sqlite::SqliteStore>,
    /// Bumped by each restore: the `events` streams opened before it close.
    pub restores: Arc<std::sync::atomic::AtomicU64>,
    /// Why serfa runs degraded, if it does.
    pub degraded: Option<Arc<str>>,
    /// Cancelled when serfa stops: the `events` streams end, so the
    /// graceful shutdown does not wait for them forever.
    pub stopping: tokio_util::sync::CancellationToken,
    /// The turns of the answers, to read, validate and store.
    pub validations: slots::Slots,
    /// The turns of the pages, to analyze and store.
    pub analyses: slots::Slots,
}

impl App {
    /// Opens the database at `db`, and the token beside it (`token`, created
    /// on first start).
    ///
    /// A base or a token that cannot be served (another serfa holds the
    /// base, damaged, newer, rights, folder) does not stop serfa: it starts
    /// degraded, every request but the address guard's answering
    /// `storage_unavailable`, and its log says why and what to do. Exiting
    /// would only have launchd restart it every 10 seconds, and clients
    /// would see a server that does not answer instead of the cause.
    pub fn open(db: &Path) -> Self {
        let (answers, _) = broadcast::channel(64);
        let mut causes = Vec::new();
        let (store, admin): (Box<dyn serfa_core::Store>, _) = match sqlite::SqliteStore::open(db) {
            Ok(store) => (Box::new(store.clone()), Some(store)),
            Err(e) => {
                causes.push(e.to_string());
                (Box::new(Unavailable(e)), None)
            }
        };
        let path = db.with_file_name("token");
        let token = token::load_or_create(&path).unwrap_or_else(|e| {
            causes.push(format!("{e}, then restart serfa ({SERVICE} restart serfa)"));
            // No header can carry a line feed: no request matches it, and
            // the degraded layer answers before the token is checked.
            "\n".into()
        });
        let degraded = (!causes.is_empty()).then(|| {
            let cause = causes.join(" | ");
            crate::log!("serfa starts degraded: {cause:?}");
            Arc::from(cause)
        });
        let serfa = Serfa::new(
            store,
            Box::new(schema::JsonSchema),
            Box::new(SystemClock),
            Box::new(Broadcast(answers.clone())),
        );
        Self {
            serfa: Arc::new(serfa),
            answers,
            token: token.into(),
            public: None,
            store: admin,
            restores: Default::default(),
            degraded,
            stopping: tokio_util::sync::CancellationToken::new(),
            validations: slots::Slots::new(slots::MAX_VALIDATIONS, slots::MAX_WAIT),
            analyses: slots::Slots::new(slots::MAX_ANALYSES, slots::MAX_WAIT),
        }
    }

    /// The server to hand to `axum::serve`: the router, told for each
    /// connection the local address it arrived at (`GET /proof`).
    pub fn service(
        &self,
    ) -> axum::extract::connect_info::IntoMakeServiceWithConnectInfo<axum::Router, http::Local>
    {
        self.router()
            .into_make_service_with_connect_info::<http::Local>()
    }

    /// The whole server: the dashboard at `/` and the HTTP API, all behind
    /// the address guard, then the token; every error leaves in the format
    /// of `docs/errors.md`.
    pub fn router(&self) -> axum::Router {
        let mut router = http::router(self.clone()).layer(axum::middleware::from_fn_with_state(
            self.token.clone(),
            http::authorized,
        ));
        if let Some(cause) = &self.degraded {
            router = router.layer(axum::middleware::from_fn_with_state(
                cause.clone(),
                refuse_all,
            ));
        }
        router
            .layer(axum::middleware::from_fn_with_state(
                self.public.clone(),
                http::own_address_only,
            ))
            .layer(axum::middleware::from_fn(error::catch_panic))
            .layer(axum::middleware::from_fn(error::render))
            .layer(axum::middleware::from_fn(pages::isolate))
    }
}

/// A degraded serfa answers every request with the cause, for the log.
async fn refuse_all(
    axum::extract::State(cause): axum::extract::State<Arc<str>>,
    _: axum::extract::Request,
    _: axum::middleware::Next,
) -> error::ApiError {
    serfa_core::Error::Unavailable(cause.to_string()).into()
}

/// Runs a use case off the async runtime: SQLite calls block. A panic in
/// it is an internal error, its message for the log: the request gets a
/// 500, the server goes on.
pub async fn blocking<T: Send + 'static>(
    serfa: &Arc<Serfa>,
    f: impl FnOnce(&Serfa) -> serfa_core::Result<T> + Send + 'static,
) -> serfa_core::Result<T> {
    let serfa = serfa.clone();
    tokio::task::spawn_blocking(move || f(&serfa))
        .await
        .unwrap_or_else(|e| Err(serfa_core::Error::Store(format!("use case failed: {e}"))))
}

/// The store of a degraded serfa: every call fails with the reason the
/// base could not be opened.
struct Unavailable(serfa_core::Error);

impl serfa_core::Store for Unavailable {
    fn insert_question(&self, _: &Question, _: &Links, _: &Closure) -> serfa_core::Result<()> {
        Err(self.0.clone())
    }
    fn link_use(&self, _: &str, _: &Timestamp) -> serfa_core::Result<serfa_core::LinkUse> {
        Err(self.0.clone())
    }
    fn append_answer(&self, _: &str, _: &Answer) -> serfa_core::Result<()> {
        Err(self.0.clone())
    }
    fn close(&self, _: &[String], _: &Closure) -> serfa_core::Result<()> {
        Err(self.0.clone())
    }
    fn reopen(&self, _: &[String], _: &Timestamp) -> serfa_core::Result<()> {
        Err(self.0.clone())
    }
    fn follow(&self, _: &str, _: &[String]) -> serfa_core::Result<()> {
        Err(self.0.clone())
    }
    fn question(&self, _: &str) -> serfa_core::Result<Option<Question>> {
        Err(self.0.clone())
    }
    fn schema(&self, _: &str) -> serfa_core::Result<Option<Json>> {
        Err(self.0.clone())
    }
    fn questions(&self) -> serfa_core::Result<Vec<Question>> {
        Err(self.0.clone())
    }
    fn set_page(&self, _: &str, _: &str) -> serfa_core::Result<()> {
        Err(self.0.clone())
    }
    fn page(&self, _: &str) -> serfa_core::Result<Option<String>> {
        Err(self.0.clone())
    }
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp(jiff::Timestamp::now().to_string())
    }
}

/// Publishes the id of each question that just got an answer or closed:
/// its `events` streams read it again.
struct Broadcast(broadcast::Sender<String>);

impl AnswerSignal for Broadcast {
    fn answer_added(&self, question_id: &str) {
        match self.0.send(question_id.to_owned()) {
            // Its only error: no subscriber, nobody is watching.
            Ok(_) | Err(broadcast::error::SendError(_)) => {}
        }
    }

    fn question_closed(&self, question_id: &str) {
        self.answer_added(question_id);
    }
}

// ---- JSON views ----

#[derive(Serialize)]
pub struct QuestionView {
    id: String,
    schema: Box<RawValue>,
    created_at: String,
    answers: Vec<AnswerView>,
    /// Absent while the question is open.
    #[serde(skip_serializing_if = "Option::is_none")]
    closure: Option<ClosureView>,
    /// Absent when the question has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    links: Vec<LinkView>,
    /// Absent when the question never reopened.
    #[serde(skip_serializing_if = "Option::is_none")]
    reopened_at: Option<String>,
    /// Only `GET /forms` sets it: the page link, `null` without a page.
    #[serde(skip_serializing_if = "Option::is_none")]
    page_url: Option<Option<String>>,
}

#[derive(Serialize)]
pub struct AnswerView {
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    comment: String,
    valid: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<ErrorView>,
    created_at: String,
    provenance: &'static str,
}

/// How a question was closed: in its view, and in the `closed` event of
/// its stream.
#[derive(Serialize)]
pub struct ClosureView {
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_by: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    comment: String,
    closed_at: String,
    provenance: &'static str,
}

/// A linked question: its id, what it is to this one, and its state;
/// nothing of its content.
#[derive(Serialize)]
struct LinkView {
    id: String,
    relation: &'static str,
    state: &'static str,
}

#[derive(Serialize)]
struct ErrorView {
    path: String,
    message: String,
}

impl From<Question> for QuestionView {
    fn from(q: Question) -> Self {
        Self {
            id: q.id,
            schema: raw(q.schema),
            created_at: q.created_at.0,
            answers: q.answers.into_iter().map(AnswerView::from).collect(),
            closure: q.closure.map(ClosureView::from),
            links: q.links.into_iter().map(LinkView::from).collect(),
            reopened_at: q.reopened_at.map(|at| at.0),
            page_url: None,
        }
    }
}

impl From<Closure> for ClosureView {
    fn from(c: Closure) -> Self {
        let reason = c.reason.as_str();
        Self {
            reason,
            superseded_by: match c.reason {
                Reason::SupersededBy(by) => Some(by),
                Reason::Cancelled => None,
            },
            comment: c.comment,
            closed_at: c.closed_at.0,
            provenance: c.provenance.as_str(),
        }
    }
}

impl From<Link> for LinkView {
    fn from(l: Link) -> Self {
        Self {
            id: l.id,
            relation: l.relation.as_str(),
            state: l.state.as_str(),
        }
    }
}

impl From<Answer> for AnswerView {
    fn from(a: Answer) -> Self {
        Self {
            answer: a.answer.map(raw),
            comment: a.comment,
            valid: a.valid,
            errors: a
                .errors
                .into_iter()
                .map(|e| ErrorView {
                    path: e.path,
                    message: e.message,
                })
                .collect(),
            created_at: a.created_at.0,
            provenance: a.provenance.as_str(),
        }
    }
}

/// Stored JSON goes out byte for byte.
fn raw(json: Json) -> Box<RawValue> {
    RawValue::from_string(json.0).unwrap_or_else(|_| RawValue::NULL.to_owned())
}

#[cfg(test)]
mod tests {
    /// A use case that panics is an internal error; the next one runs.
    #[tokio::test]
    async fn a_panic_in_a_use_case_is_an_internal_error() {
        let dir = tempfile::tempdir().unwrap();
        let app = super::App::open(&dir.path().join("serfa.db"));
        let r: serfa_core::Result<()> = super::blocking(&app.serfa, |_| panic!("boom")).await;
        assert!(matches!(r, Err(serfa_core::Error::Store(_))), "{r:?}");
        assert!(super::blocking(&app.serfa, |s| s.list()).await.is_ok());
    }

    /// The store of a degraded serfa reopens nothing and says so. Over HTTP
    /// `refuse_all` answers first, and would hide a store that says yes.
    #[test]
    fn a_degraded_serfa_reopens_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("serfa.db");
        std::fs::write(&base, "not a database").unwrap();
        let r = super::App::open(&base).serfa.reopen(&["x".into()]);
        assert!(matches!(r, Err(serfa_core::Error::Unavailable(_))), "{r:?}");
    }

    /// Nor does it say that a form it cannot read does not exist.
    #[test]
    fn a_degraded_serfa_says_so_to_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("serfa.db");
        std::fs::write(&base, "not a database").unwrap();
        let answer = serfa_core::Json("1".into());
        let serfa = super::App::open(&base).serfa;
        let r = serfa.add_answer("x", Some(answer), String::new());
        assert!(matches!(r, Err(serfa_core::Error::Unavailable(_))), "{r:?}");
    }

    /// Every call to the store of a degraded serfa fails with the reason the
    /// base could not be opened: none says that a write is done, or that a
    /// form does not exist. A method added to `Store` is added here.
    #[test]
    fn the_store_of_a_degraded_serfa_only_gives_the_reason() {
        use serfa_core::{
            Answer, AnswerProvenance, Closure, ClosureProvenance, Json, Links, Question, Reason,
            Store, Timestamp,
        };
        let why = serfa_core::Error::Unavailable("the base is damaged".into());
        let store = super::Unavailable(why.clone());
        let at = Timestamp("2026-12-30T10:00:00Z".into());
        let question = Question {
            id: "q".into(),
            schema: Json("{}".into()),
            created_at: at.clone(),
            answers: Vec::new(),
            has_page: false,
            closure: None,
            links: Vec::new(),
            reopened_at: None,
        };
        let closure = Closure {
            reason: Reason::Cancelled,
            comment: String::new(),
            closed_at: at.clone(),
            provenance: ClosureProvenance::AccountToken,
        };
        let answer = Answer {
            answer: None,
            comment: "x".into(),
            valid: true,
            errors: Vec::new(),
            created_at: at.clone(),
            provenance: AnswerProvenance::Unknown,
        };
        let ids = ["q".to_owned()];
        let calls = [
            (
                "insert_question",
                store.insert_question(&question, &Links::default(), &closure),
            ),
            ("link_use", store.link_use("q", &at).map(drop)),
            ("append_answer", store.append_answer("q", &answer)),
            ("close", store.close(&ids, &closure)),
            ("reopen", store.reopen(&ids, &at)),
            ("follow", store.follow("q", &ids)),
            ("question", store.question("q").map(drop)),
            ("schema", store.schema("q").map(drop)),
            ("questions", store.questions().map(drop)),
            ("set_page", store.set_page("q", "<p>x</p>")),
            ("page", store.page("q").map(drop)),
        ];
        for (call, result) in calls {
            assert_eq!(result, Err(why.clone()), "{call}");
        }
    }
}
