//! serfa's core: questions, answers, their invariants, and the ports they need.
//!
//! No external dependency. JSON stays text here, read for its nesting
//! depth only (brackets outside strings, a rule of every interface): parsing and schema
//! validation live behind the [`SchemaValidator`] port, storage behind
//! [`Store`], time behind [`Clock`], and "an answer arrived" behind
//! [`AnswerSignal`]. Adapters (SQLite, HTTP) implement or call them.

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

use std::fmt;

/// JSON text, kept exactly as the client sent it (property order included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Json(pub String);

/// An RFC 3339 UTC instant, given by the [`Clock`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timestamp(pub String);

/// A question: immutable once created, its id unique and chosen by the client.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub id: String,
    pub schema: Json,
    pub created_at: Timestamp,
    /// Oldest first.
    pub answers: Vec<Answer>,
    /// Whether it hosts an HTML page.
    pub has_page: bool,
    /// How it was closed; `None` while it is open.
    pub closure: Option<Closure>,
    /// Its links with other questions, both ways.
    pub links: Vec<Link>,
    /// When it last reopened; `None` if it never did.
    pub reopened_at: Option<Timestamp>,
}

/// An answer: appended, never modified nor deleted.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub answer: Option<Json>,
    pub comment: String,
    /// `false` when `answer` violates the schema (flag mode); `true` otherwise.
    pub valid: bool,
    /// Why it is not valid; empty when `valid`.
    pub errors: Vec<SchemaError>,
    pub created_at: Timestamp,
    pub provenance: AnswerProvenance,
}

/// The credential that authorized an answer, when recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerProvenance {
    AccountToken,
    QuestionKey,
    Unknown,
}

impl AnswerProvenance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AccountToken => "account_token",
            Self::QuestionKey => "form_key",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::AccountToken, Self::QuestionKey, Self::Unknown]
            .into_iter()
            .find(|p| p.as_str() == name)
    }
}

/// Why a question was closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Cancelled,
    /// Replaced by the question of this id.
    SupersededBy(String),
}

impl Reason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::SupersededBy(_) => "superseded",
        }
    }
}

/// The closure of a question, with an optional comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closure {
    pub reason: Reason,
    pub comment: String,
    pub closed_at: Timestamp,
    pub provenance: ClosureProvenance,
}

/// The credential that authorized a closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosureProvenance {
    AccountToken,
    DashboardKey,
}

impl ClosureProvenance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AccountToken => "account_token",
            Self::DashboardKey => "dashboard_key",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::AccountToken, Self::DashboardKey]
            .into_iter()
            .find(|p| p.as_str() == name)
    }
}

/// A question linked to another, seen from that other one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub relation: Relation,
    /// Where the linked question stands.
    pub state: State,
}

/// What the linked question is to the one that lists it, whatever the state
/// of either: closing or reopening a question leaves its links as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    /// It replaces this one.
    SupersededBy,
    /// This one replaces it.
    Supersedes,
    /// This one follows it.
    Follows,
    /// It follows this one.
    FollowedBy,
}

impl Relation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SupersededBy => "superseded_by",
            Self::Supersedes => "supersedes",
            Self::Follows => "follows",
            Self::FollowedBy => "followed_by",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::SupersededBy,
            Self::Supersedes,
            Self::Follows,
            Self::FollowedBy,
        ]
        .into_iter()
        .find(|r| r.as_str() == name)
    }
}

/// Open, or closed for one of the two reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Superseded,
    Cancelled,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Superseded => "superseded",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Open, Self::Superseded, Self::Cancelled]
            .into_iter()
            .find(|s| s.as_str() == name)
    }
}

/// What a new question declares about earlier ones: those it replaces,
/// closed by its creation, and those it follows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Links {
    pub supersedes: Vec<String>,
    pub follows: Vec<String>,
}

/// One schema violation: where in the answer, and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// JSON Pointer into the answer, `""` for the root.
    pub path: String,
    pub message: String,
}

/// The largest HTML page a question can host.
pub const MAX_PAGE_BYTES: usize = 1 << 20;

/// The longest question id.
pub const MAX_ID_LEN: usize = 128;

/// The longest comment, in bytes.
pub const MAX_COMMENT_BYTES: usize = 64 << 10;

/// The most questions one request closes, supersedes or follows. A
/// dashboard batch stays far below it, and the checks and the transaction
/// stay bounded whatever the body size.
pub const MAX_REFERENCES: usize = 1000;

/// The most bytes the comment of one closure takes in all: each form it
/// closes keeps its own copy, which every list of the forms then gives back.
/// As much as the largest body: 1,000 forms closed with 1,048 bytes, or 16
/// with the longest comment.
pub const MAX_CLOSURE_BYTES: usize = 1 << 20;

/// The deepest nesting of arrays and objects in an answer or a schema. A
/// client reading `GET /forms` parses a few levels more around it, and
/// common parsers stop at 128: half leaves room.
pub const MAX_JSON_DEPTH: usize = 64;

/// The most answers a form keeps from its link. Whoever holds the link can
/// write: without the three limits below, a link would fill the disk.
/// Nothing limits the account token.
pub const MAX_LINK_ANSWERS: u64 = 1000;

/// The most bytes these answers take: values, comments and schema errors.
pub const MAX_LINK_BYTES: u64 = 64 << 20;

/// The most answers a form takes from its link in [`LINK_RATE_PERIOD_MS`].
pub const LINK_RATE: u64 = 30;

/// One minute.
pub const LINK_RATE_PERIOD_MS: i64 = 60_000;

/// What a form already keeps from its link, for one more answer sent now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkUse {
    pub answers: u64,
    pub bytes: u64,
    /// How long before the new answer the [`LINK_RATE`]-th latest one came,
    /// in milliseconds; `None` when there are fewer.
    pub burst_age_ms: Option<i64>,
}

impl LinkUse {
    /// Whether one more answer of `bytes` fits. A full form says so first:
    /// waiting would change nothing.
    pub fn admit(&self, bytes: u64) -> Result<()> {
        if self.answers >= MAX_LINK_ANSWERS {
            return Err(Error::TooManyAnswers);
        }
        if self.bytes.saturating_add(bytes) > MAX_LINK_BYTES {
            return Err(Error::TooManyBytes);
        }
        match self.burst_age_ms {
            // Slightly negative: two answers sent at once, stored in the other
            // order. A minute or more: the clock went back, and the form must
            // not wait for it to catch up.
            Some(age) if age > -LINK_RATE_PERIOD_MS && age < LINK_RATE_PERIOD_MS => {
                let left = LINK_RATE_PERIOD_MS.saturating_sub(age.max(0));
                Err(Error::TooFast {
                    retry_after: left.unsigned_abs().div_ceil(1000),
                })
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The id breaks the rule of [`check_id`].
    InvalidId,
    /// The JSON at this pointer (`/answer`, `/schema`) nests deeper than
    /// [`MAX_JSON_DEPTH`].
    TooDeep(&'static str),
    /// The comment is longer than [`MAX_COMMENT_BYTES`].
    CommentTooLong,
    /// The comment holds a control character other than tab and line breaks.
    CommentControl,
    Exists,
    NotFound,
    /// The comment, kept once for each of these `forms`, would take more
    /// than [`MAX_CLOSURE_BYTES`].
    ClosureTooLarge {
        forms: usize,
    },
    /// A question named in a closure or a link does not exist.
    UnknownQuestion(String),
    /// This question is closed already.
    Closed(String),
    /// This question is open already.
    Open(String),
    /// A closure or a link that names no question, the same one twice, or
    /// the question itself.
    InvalidReference(String),
    NoPage,
    /// What is wrong with the schema: JSON Pointers into it.
    InvalidSchema(Vec<SchemaError>),
    EmptyAnswer,
    EmptyPage,
    PageTooLarge,
    /// The form keeps [`MAX_LINK_ANSWERS`] answers from its link already.
    TooManyAnswers,
    /// The answer would take those from the link past [`MAX_LINK_BYTES`].
    TooManyBytes,
    /// The form took [`LINK_RATE`] answers from its link within a minute:
    /// the next one passes after `retry_after` seconds.
    TooFast {
        retry_after: u64,
    },
    /// An adapter failed (disk, database…).
    Store(String),
    /// The store cannot serve now (busy, disk full, unreadable base): the
    /// cause, for the log.
    Unavailable(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidId => write!(
                f,
                "id must be 1 to {MAX_ID_LEN} characters among A-Z a-z 0-9 . _ -, and not . or .."
            ),
            Error::TooDeep(_) => write!(f, "nested deeper than {MAX_JSON_DEPTH} levels"),
            Error::CommentTooLong => {
                write!(f, "comment is longer than {MAX_COMMENT_BYTES} bytes")
            }
            Error::CommentControl => f.write_str(
                "comment holds a control character (only tab and line breaks are allowed)",
            ),
            Error::ClosureTooLarge { forms } => write!(
                f,
                "this comment is too long to close {forms} forms at once: \
                 it takes at most {} bytes. Shorten it, or close fewer forms at once",
                MAX_CLOSURE_BYTES.checked_div(*forms).unwrap_or_default()
            ),
            Error::Exists => {
                f.write_str("form already exists (forms are immutable: create a new one)")
            }
            Error::NotFound => f.write_str("form not found"),
            Error::UnknownQuestion(id) => write!(f, "form {id:?} not found"),
            Error::Closed(id) => write!(f, "form {id:?} is closed already"),
            Error::Open(id) => write!(f, "form {id:?} is open already"),
            Error::InvalidReference(why) => f.write_str(why),
            Error::NoPage => f.write_str("form has no page"),
            // Not its errors: an adapter gives them once, each at its place.
            Error::InvalidSchema(_) => f.write_str("invalid schema"),
            Error::EmptyAnswer => f.write_str("answer or comment is required"),
            Error::EmptyPage => f.write_str("page is empty"),
            Error::PageTooLarge => write!(f, "page is larger than {MAX_PAGE_BYTES} bytes"),
            Error::TooManyAnswers => write!(
                f,
                "this form is full: it takes at most {MAX_LINK_ANSWERS} answers from its link"
            ),
            Error::TooManyBytes => write!(
                f,
                "this form has no room for this answer: those from its link take at most {} MiB",
                MAX_LINK_BYTES >> 20
            ),
            Error::TooFast { retry_after } => write!(
                f,
                "this form takes at most {LINK_RATE} answers a minute from its link: \
                 send yours again in {retry_after} s"
            ),
            Error::Store(why) => f.write_str(why),
            Error::Unavailable(why) => write!(f, "storage unavailable: {why}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

// ---- Ports ----

/// Where questions, answers and pages live.
pub trait Store: Send + Sync {
    /// Inserts the question, closes each question of `links.supersedes`
    /// with `closure`, and records that it follows each of `links.follows`:
    /// all of it, or nothing. Fails with [`Error::Exists`] when the id is
    /// taken, [`Error::UnknownQuestion`] for a linked question that does
    /// not exist, and [`Error::Closed`] for one to supersede that is closed.
    fn insert_question(&self, question: &Question, links: &Links, closure: &Closure) -> Result<()>;
    /// What the question `id` keeps from its link, for an answer sent `at`;
    /// nothing when it is unknown.
    fn link_use(&self, id: &str, at: &Timestamp) -> Result<LinkUse>;
    /// Fails with [`Error::NotFound`] when the question is unknown. An answer
    /// from the link ([`AnswerProvenance::QuestionKey`]) must first pass
    /// [`LinkUse::admit`], in one step with the write: answers sent at once
    /// do not pass a limit together.
    fn append_answer(&self, question_id: &str, answer: &Answer) -> Result<()>;
    /// Closes every question of `ids` with `closure`, or none, and records
    /// the question that supersedes them, if there is one: fails with
    /// [`Error::UnknownQuestion`] for a question that does not exist, the
    /// one that supersedes included, and [`Error::Closed`] for one closed
    /// already.
    fn close(&self, ids: &[String], closure: &Closure) -> Result<()>;
    /// Reopens every question of `ids` at the instant `at`, or none: their
    /// closures go, their links stay. Fails with
    /// [`Error::UnknownQuestion`], and [`Error::Open`] for one that is open.
    fn reopen(&self, ids: &[String], at: &Timestamp) -> Result<()>;
    /// Records that `id` follows each of `follows`; a link already there
    /// stays as it is. Fails with [`Error::UnknownQuestion`].
    fn follow(&self, id: &str, follows: &[String]) -> Result<()>;
    fn question(&self, id: &str) -> Result<Option<Question>>;
    /// The schema of the question `id` alone: reading it costs the same
    /// however many answers the question has.
    fn schema(&self, id: &str) -> Result<Option<Json>>;
    /// Newest first: the reverse of the order they were inserted in.
    fn questions(&self) -> Result<Vec<Question>>;
    /// Fails with [`Error::NotFound`] when the question is unknown.
    fn set_page(&self, question_id: &str, html: &str) -> Result<()>;
    /// Fails with [`Error::NotFound`] when the question is unknown.
    fn page(&self, question_id: &str) -> Result<Option<String>>;
}

/// JSON parsing and JSON Schema validation.
pub trait SchemaValidator: Send + Sync {
    /// `Err` with what is wrong when `schema` is not a usable JSON Schema:
    /// JSON Pointers into it, `""` for its root.
    fn check_schema(&self, schema: &Json) -> std::result::Result<(), Vec<SchemaError>>;
    /// The violations of `instance` against `schema`, empty when it conforms.
    fn validate(
        &self,
        schema: &Json,
        instance: &Json,
    ) -> std::result::Result<Vec<SchemaError>, String>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
}

/// Told after each stored answer, and each closure, so watchers can wake up.
pub trait AnswerSignal: Send + Sync {
    fn answer_added(&self, question_id: &str);
    fn question_closed(&self, question_id: &str);
}

// ---- Use cases ----

pub struct Serfa {
    store: Box<dyn Store>,
    validator: Box<dyn SchemaValidator>,
    clock: Box<dyn Clock>,
    signal: Box<dyn AnswerSignal>,
}

impl Serfa {
    pub fn new(
        store: Box<dyn Store>,
        validator: Box<dyn SchemaValidator>,
        clock: Box<dyn Clock>,
        signal: Box<dyn AnswerSignal>,
    ) -> Self {
        Self {
            store,
            validator,
            clock,
            signal,
        }
    }

    pub fn create_question(&self, id: &str, schema: Json) -> Result<Question> {
        self.create_linked_question(
            id,
            schema,
            Links::default(),
            ClosureProvenance::AccountToken,
        )
    }

    /// Creates a question that replaces the questions of `links.supersedes`,
    /// closed by its creation, and follows those of `links.follows`.
    /// `provenance` is the credential that authorized it.
    pub fn create_linked_question(
        &self,
        id: &str,
        schema: Json,
        links: Links,
        provenance: ClosureProvenance,
    ) -> Result<Question> {
        check_id(id)?;
        for list in [&links.supersedes, &links.follows] {
            check_references(Some(id), list)?;
        }
        check_json_depth(&schema.0, "/schema")?;
        self.validator
            .check_schema(&schema)
            .map_err(Error::InvalidSchema)?;
        let created_at = self.clock.now();
        let closure = Closure {
            reason: Reason::SupersededBy(id.to_owned()),
            comment: String::new(),
            closed_at: created_at.clone(),
            provenance,
        };
        self.store
            .insert_question(&new_question(id, schema, created_at), &links, &closure)?;
        for closed in &links.supersedes {
            self.signal.question_closed(closed);
        }
        // Read back: its links, with the state of the questions they name.
        self.get(id)
    }

    /// Closes the questions of `ids`, all of them or none. A question cannot
    /// supersede itself.
    pub fn close(
        &self,
        ids: &[String],
        reason: Reason,
        comment: String,
        provenance: ClosureProvenance,
    ) -> Result<Closure> {
        if ids.is_empty() {
            return Err(Error::InvalidReference(
                "no form to close: give at least one id".into(),
            ));
        }
        let by = match &reason {
            Reason::SupersededBy(by) => Some(by.as_str()),
            Reason::Cancelled => None,
        };
        check_references(by, ids)?;
        check_comment(&comment)?;
        if ids.len().saturating_mul(comment.len()) > MAX_CLOSURE_BYTES {
            return Err(Error::ClosureTooLarge { forms: ids.len() });
        }
        let closure = Closure {
            reason,
            comment,
            closed_at: self.clock.now(),
            provenance,
        };
        self.store.close(ids, &closure)?;
        for id in ids {
            self.signal.question_closed(id);
        }
        Ok(closure)
    }

    /// Reopens the closed questions of `ids`, all of them or none; the
    /// instant they reopened. Nobody is told: the watchers left at the
    /// closure.
    pub fn reopen(&self, ids: &[String]) -> Result<Timestamp> {
        if ids.is_empty() {
            return Err(Error::InvalidReference(
                "no form to reopen: give at least one id".into(),
            ));
        }
        check_references(None, ids)?;
        let at = self.clock.now();
        self.store.reopen(ids, &at)?;
        Ok(at)
    }

    /// Records that `id` follows each question of `follows`; the question,
    /// read back with its links.
    pub fn follow(&self, id: &str, follows: &[String]) -> Result<Question> {
        if follows.is_empty() {
            return Err(Error::InvalidReference(
                "no form to follow: give at least one id".into(),
            ));
        }
        check_references(Some(id), follows)?;
        self.store.follow(id, follows)?;
        self.get(id)
    }

    /// An answer no credential authorized, recorded as `unknown`: for tests
    /// and tools of the store. A write that came through serfa's
    /// authentication goes through [`Self::add_answer_with_provenance`].
    pub fn add_answer(&self, id: &str, answer: Option<Json>, comment: String) -> Result<Answer> {
        self.add_answer_with_provenance(id, answer, comment, AnswerProvenance::Unknown)
    }

    /// Whether the link of `id` may send `bytes` more now, before an answer
    /// costs anything: 0 when it is not read yet. The write checks again, for
    /// the answers sent meanwhile.
    pub fn check_link(&self, id: &str, bytes: usize) -> Result<()> {
        let used = self.store.link_use(id, &self.clock.now())?;
        used.admit(bytes as u64)
    }

    /// Flag mode: an answer that violates the schema is kept, with
    /// `valid = false` and its errors.
    pub fn add_answer_with_provenance(
        &self,
        id: &str,
        answer: Option<Json>,
        comment: String,
        provenance: AnswerProvenance,
    ) -> Result<Answer> {
        if provenance == AnswerProvenance::QuestionKey {
            let value = answer.as_ref().map_or(0, |a| a.0.len());
            self.check_link(id, value.saturating_add(comment.len()))?;
        }
        let schema = self.store.schema(id)?.ok_or(Error::NotFound)?;
        if answer.is_none() && comment.is_empty() {
            return Err(Error::EmptyAnswer);
        }
        check_comment(&comment)?;
        if let Some(answer) = &answer {
            check_json_depth(&answer.0, "/answer")?;
        }
        let errors = match &answer {
            Some(value) => self
                .validator
                .validate(&schema, value)
                .map_err(Error::Store)?,
            None => Vec::new(),
        };
        let answer = Answer {
            answer,
            comment,
            valid: errors.is_empty(),
            errors,
            created_at: self.clock.now(),
            provenance,
        };
        self.store.append_answer(id, &answer)?;
        self.signal.answer_added(id);
        Ok(answer)
    }

    pub fn get(&self, id: &str) -> Result<Question> {
        self.store.question(id)?.ok_or(Error::NotFound)
    }

    /// Every question, newest first.
    pub fn list(&self) -> Result<Vec<Question>> {
        self.store.questions()
    }

    /// The answers of a question past the first `after` (all when `after` is 0).
    pub fn answers_after(&self, id: &str, after: usize) -> Result<Vec<Answer>> {
        let mut answers = self.get(id)?.answers;
        Ok(answers.split_off(after.min(answers.len())))
    }

    /// What a watcher past the first `after` answers gets: the others, and
    /// the closure if there is one.
    pub fn watch(&self, id: &str, after: usize) -> Result<(Vec<Answer>, Option<Closure>)> {
        let question = self.get(id)?;
        let mut answers = question.answers;
        let rest = answers.split_off(after.min(answers.len()));
        Ok((rest, question.closure))
    }

    /// Hosts (or replaces) the HTML page of a question.
    pub fn set_page(&self, id: &str, html: &str) -> Result<()> {
        if html.is_empty() {
            return Err(Error::EmptyPage);
        }
        if html.len() > MAX_PAGE_BYTES {
            return Err(Error::PageTooLarge);
        }
        self.store.set_page(id, html)
    }

    pub fn page(&self, id: &str) -> Result<String> {
        self.store.page(id)?.ok_or(Error::NoPage)
    }
}

fn new_question(id: &str, schema: Json, created_at: Timestamp) -> Question {
    Question {
        id: id.to_owned(),
        schema,
        created_at,
        answers: Vec::new(),
        has_page: false,
        closure: None,
        links: Vec::new(),
        reopened_at: None,
    }
}

/// The ids a closure or a link names: each once, and never `own`, the
/// question they link from.
fn check_references(own: Option<&str>, ids: &[String]) -> Result<()> {
    if ids.len() > MAX_REFERENCES {
        return Err(Error::InvalidReference(format!(
            "{} forms named: at most {MAX_REFERENCES} at once",
            ids.len()
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if own == Some(id.as_str()) {
            return Err(Error::InvalidReference(format!(
                "form {id:?} cannot supersede or follow itself"
            )));
        }
        if !seen.insert(id.as_str()) {
            return Err(Error::InvalidReference(format!(
                "form {id:?} is named twice"
            )));
        }
    }
    Ok(())
}

/// An id goes in URLs and file names as is: ASCII letters, digits, `.`, `_`
/// and `-`, at most [`MAX_ID_LEN`], and neither `.` nor `..`. Nothing to
/// encode, and no two ids that look the same.
fn check_id(id: &str) -> Result<()> {
    let charset = id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if charset && (1..=MAX_ID_LEN).contains(&id.len()) && id != "." && id != ".." {
        Ok(())
    } else {
        Err(Error::InvalidId)
    }
}

/// Refuses JSON nested deeper than [`MAX_JSON_DEPTH`], read from its text:
/// brackets outside strings. This checks depth only, so adapters may call it
/// before parsing a value.
pub fn check_json_depth(json: &str, field: &'static str) -> Result<()> {
    enum Position {
        /// Outside any string: brackets count.
        Outside,
        /// Inside a string.
        InString,
        /// Inside a string, right after a backslash.
        Escaped,
    }

    let mut position = Position::Outside;
    let mut depth = 0usize;
    for byte in json.bytes() {
        match (&position, byte) {
            (Position::Escaped, _) => position = Position::InString,
            (Position::InString, b'\\') => position = Position::Escaped,
            (Position::InString, b'"') => position = Position::Outside,
            (Position::Outside, b'"') => position = Position::InString,
            (Position::Outside, b'[' | b'{') => {
                depth = depth.saturating_add(1);
                if depth > MAX_JSON_DEPTH {
                    return Err(Error::TooDeep(field));
                }
            }
            (Position::Outside, b']' | b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

/// A comment is text for a human: at most [`MAX_COMMENT_BYTES`], and no
/// ASCII control character (C0 and DEL) but tab and line breaks (Baptou's
/// choice). A carriage return reaches no terminal raw: the CLI escapes it,
/// and the log writes text with `{:?}`.
fn check_comment(comment: &str) -> Result<()> {
    if comment.len() > MAX_COMMENT_BYTES {
        return Err(Error::CommentTooLong);
    }
    if comment
        .chars()
        .any(|c| c.is_ascii_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err(Error::CommentControl);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MemStore(Mutex<Mem>);

    #[derive(Default)]
    struct Mem {
        questions: BTreeMap<String, (Question, Option<String>)>,
        /// (question, the one it follows)
        follows: Vec<(String, String)>,
        /// (question, the one it supersedes)
        supersedes: Vec<(String, String)>,
        /// What every question keeps from its link; nothing when absent.
        link_use: Option<LinkUse>,
        /// How many times a question was read whole, its answers included.
        whole_reads: Arc<AtomicUsize>,
    }

    impl Mem {
        fn known(&self, id: &str) -> Result<()> {
            match self.questions.contains_key(id) {
                true => Ok(()),
                false => Err(Error::UnknownQuestion(id.into())),
            }
        }

        fn closure(&self, id: &str) -> Option<&Closure> {
            self.questions.get(id).and_then(|(q, _)| q.closure.as_ref())
        }

        fn close(&mut self, id: &str, closure: &Closure) {
            if let Some((q, _)) = self.questions.get_mut(id) {
                q.closure = Some(closure.clone());
            }
            if let Reason::SupersededBy(by) = &closure.reason {
                let link = (by.clone(), id.to_owned());
                if !self.supersedes.contains(&link) {
                    self.supersedes.push(link);
                }
            }
        }

        fn read(&self, (q, page): &(Question, Option<String>)) -> Question {
            let state = |id: &str| match self.closure(id).map(|c| &c.reason) {
                None => State::Open,
                Some(Reason::Cancelled) => State::Cancelled,
                Some(Reason::SupersededBy(_)) => State::Superseded,
            };
            let link = |id: &str, relation| Link {
                id: id.into(),
                relation,
                state: state(id),
            };
            let mut links = Vec::new();
            for (by, old) in &self.supersedes {
                if *old == q.id {
                    links.push(link(by, Relation::SupersededBy));
                }
                if *by == q.id {
                    links.push(link(old, Relation::Supersedes));
                }
            }
            for (from, to) in &self.follows {
                if *from == q.id {
                    links.push(link(to, Relation::Follows));
                }
                if *to == q.id {
                    links.push(link(from, Relation::FollowedBy));
                }
            }
            Question {
                has_page: page.is_some(),
                links,
                ..q.clone()
            }
        }
    }

    impl Store for MemStore {
        fn insert_question(&self, q: &Question, links: &Links, closure: &Closure) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            if m.questions.contains_key(&q.id) {
                return Err(Error::Exists);
            }
            for id in links.supersedes.iter().chain(&links.follows) {
                m.known(id)?;
            }
            if let Some(id) = links.supersedes.iter().find(|id| m.closure(id).is_some()) {
                return Err(Error::Closed(id.clone()));
            }
            m.questions.insert(q.id.clone(), (q.clone(), None));
            for id in &links.supersedes {
                m.close(id, closure);
            }
            for id in &links.follows {
                m.follows.push((q.id.clone(), id.clone()));
            }
            Ok(())
        }
        fn link_use(&self, _: &str, _: &Timestamp) -> Result<LinkUse> {
            Ok(self.0.lock().unwrap().link_use.unwrap_or(LinkUse {
                answers: 0,
                bytes: 0,
                burst_age_ms: None,
            }))
        }
        fn append_answer(&self, id: &str, a: &Answer) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            let (q, _) = m.questions.get_mut(id).ok_or(Error::NotFound)?;
            q.answers.push(a.clone());
            Ok(())
        }
        fn close(&self, ids: &[String], closure: &Closure) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            if let Reason::SupersededBy(by) = &closure.reason {
                m.known(by)?;
            }
            for id in ids {
                m.known(id)?;
                if m.closure(id).is_some() {
                    return Err(Error::Closed(id.clone()));
                }
            }
            for id in ids {
                m.close(id, closure);
            }
            Ok(())
        }
        fn reopen(&self, ids: &[String], at: &Timestamp) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            for id in ids {
                m.known(id)?;
                if m.closure(id).is_none() {
                    return Err(Error::Open(id.clone()));
                }
            }
            for id in ids {
                let (q, _) = m.questions.get_mut(id).unwrap();
                q.closure = None;
                q.reopened_at = Some(at.clone());
            }
            Ok(())
        }
        fn follow(&self, id: &str, follows: &[String]) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            for one in std::iter::once(id).chain(follows.iter().map(String::as_str)) {
                m.known(one)?;
            }
            for to in follows {
                let link = (id.to_owned(), to.clone());
                if !m.follows.contains(&link) {
                    m.follows.push(link);
                }
            }
            Ok(())
        }
        fn question(&self, id: &str) -> Result<Option<Question>> {
            let m = self.0.lock().unwrap();
            m.whole_reads.fetch_add(1, Ordering::Relaxed);
            Ok(m.questions.get(id).map(|q| m.read(q)))
        }
        fn schema(&self, id: &str) -> Result<Option<Json>> {
            let m = self.0.lock().unwrap();
            Ok(m.questions.get(id).map(|(q, _)| q.schema.clone()))
        }
        fn questions(&self) -> Result<Vec<Question>> {
            let m = self.0.lock().unwrap();
            Ok(m.questions.values().map(|q| m.read(q)).collect())
        }
        fn set_page(&self, id: &str, html: &str) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            m.questions.get_mut(id).ok_or(Error::NotFound)?.1 = Some(html.to_owned());
            Ok(())
        }
        fn page(&self, id: &str) -> Result<Option<String>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .questions
                .get(id)
                .ok_or(Error::NotFound)?
                .1
                .clone())
        }
    }

    /// Schemas are `"string"` or `"number"`; anything else is invalid.
    struct TypeValidator;

    impl SchemaValidator for TypeValidator {
        fn check_schema(&self, schema: &Json) -> std::result::Result<(), Vec<SchemaError>> {
            match schema.0.as_str() {
                r#""string""# | r#""number""# => Ok(()),
                other => Err(vec![SchemaError {
                    path: String::new(),
                    message: format!("unknown type {other}"),
                }]),
            }
        }
        fn validate(
            &self,
            schema: &Json,
            instance: &Json,
        ) -> std::result::Result<Vec<SchemaError>, String> {
            let is_string = instance.0.starts_with('"');
            let ok = (schema.0 == r#""string""#) == is_string;
            Ok(if ok {
                vec![]
            } else {
                vec![SchemaError {
                    path: String::new(),
                    message: "wrong type".into(),
                }]
            })
        }
    }

    /// Each limit of a link, on both sides of its bound.
    #[test]
    fn a_link_stops_at_each_limit() {
        let few = LinkUse {
            answers: 0,
            bytes: 0,
            burst_age_ms: None,
        };
        assert_eq!(few.admit(MAX_LINK_BYTES), Ok(()));
        assert_eq!(few.admit(MAX_LINK_BYTES + 1), Err(Error::TooManyBytes));

        let answers = |answers| LinkUse { answers, ..few }.admit(1);
        assert_eq!(answers(MAX_LINK_ANSWERS - 1), Ok(()));
        for full in [MAX_LINK_ANSWERS, MAX_LINK_ANSWERS + 1] {
            assert_eq!(answers(full), Err(Error::TooManyAnswers));
        }

        let bytes = |bytes, more| LinkUse { bytes, ..few }.admit(more);
        assert_eq!(bytes(MAX_LINK_BYTES - 7, 7), Ok(()));
        assert_eq!(bytes(MAX_LINK_BYTES - 7, 8), Err(Error::TooManyBytes));
        assert_eq!(bytes(u64::MAX, 1), Err(Error::TooManyBytes));

        let burst = |age| {
            let burst_age_ms = Some(age);
            LinkUse {
                burst_age_ms,
                ..few
            }
            .admit(1)
        };
        for (age, retry_after) in [
            (-59_999, 60),
            (-1, 60),
            (0, 60),
            (1, 60),
            (1_000, 59),
            (58_999, 2),
            (59_000, 1),
            (59_999, 1),
        ] {
            assert_eq!(burst(age), Err(Error::TooFast { retry_after }), "{age}");
        }
        for age in [60_000, i64::MAX, -60_000, i64::MIN] {
            assert_eq!(burst(age), Ok(()), "{age}");
        }

        // Full, and too fast: waiting would not help.
        let both = LinkUse {
            answers: MAX_LINK_ANSWERS,
            bytes: 0,
            burst_age_ms: Some(0),
        };
        assert_eq!(both.admit(1), Err(Error::TooManyAnswers));
    }

    struct FixedClock;

    impl Clock for FixedClock {
        fn now(&self) -> Timestamp {
            Timestamp("2026-11-03T22:00:00Z".into())
        }
    }

    #[derive(Clone, Default)]
    struct Signals(Arc<Mutex<Vec<String>>>);

    impl AnswerSignal for Signals {
        fn answer_added(&self, id: &str) {
            self.0.lock().unwrap().push(id.to_owned());
        }
        fn question_closed(&self, id: &str) {
            self.0.lock().unwrap().push(format!("closed {id}"));
        }
    }

    fn serfa() -> (Serfa, Signals) {
        let signals = Signals::default();
        let s = Serfa::new(
            Box::new(MemStore::default()),
            Box::new(TypeValidator),
            Box::new(FixedClock),
            Box::new(signals.clone()),
        );
        (s, signals)
    }

    fn json(s: &str) -> Json {
        Json(s.to_owned())
    }

    #[test]
    fn not_found_has_a_display_message() {
        assert_eq!(Error::NotFound.to_string(), "form not found");
    }

    #[test]
    fn a_provenance_keeps_its_contract_name() {
        for (provenance, name) in [
            (AnswerProvenance::AccountToken, "account_token"),
            (AnswerProvenance::QuestionKey, "form_key"),
            (AnswerProvenance::Unknown, "unknown"),
        ] {
            assert_eq!(provenance.as_str(), name);
            assert_eq!(AnswerProvenance::parse(name), Some(provenance));
        }
        assert_eq!(AnswerProvenance::parse("human"), None);
    }

    #[test]
    fn a_question_is_created_once() {
        let (s, _) = serfa();
        let q = s.create_question("q1", json(r#""string""#)).unwrap();
        assert_eq!(q.created_at, FixedClock.now());
        assert!(q.answers.is_empty());
        assert_eq!(
            s.create_question("q1", json(r#""number""#)),
            Err(Error::Exists)
        );
        assert_eq!(s.get("q1").unwrap().schema, json(r#""string""#));
    }

    #[test]
    fn list_returns_a_stored_question() {
        let (s, _) = serfa();
        assert!(s.list().unwrap().is_empty());
        let question = s.create_question("q", json(r#""string""#)).unwrap();
        assert_eq!(s.list().unwrap(), [question]);
    }

    #[test]
    fn a_question_needs_an_id_and_a_valid_schema() {
        let (s, _) = serfa();
        for bad in [
            "", " ", "a/b", ".", "..", "a?b", "a#b", "50%", "é", "a b", "a\n",
        ] {
            assert_eq!(
                s.create_question(bad, json(r#""string""#)),
                Err(Error::InvalidId),
                "{bad:?}"
            );
        }
        let longest = "a".repeat(MAX_ID_LEN);
        assert!(s.create_question(&longest, json(r#""string""#)).is_ok());
        assert_eq!(
            s.create_question(&format!("{longest}a"), json(r#""string""#)),
            Err(Error::InvalidId)
        );
        assert!(
            s.create_question("logo-color_2026.11", json(r#""string""#))
                .is_ok()
        );
        assert!(matches!(
            s.create_question("q2", json("42")),
            Err(Error::InvalidSchema(_))
        ));
        assert_eq!(s.get("q2"), Err(Error::NotFound));
    }

    #[test]
    fn answers_are_appended_oldest_first() {
        let (s, signals) = serfa();
        s.create_question("q1", json(r#""string""#)).unwrap();
        s.add_answer("q1", Some(json(r#""blue""#)), "first".into())
            .unwrap();
        s.add_answer("q1", Some(json(r#""red""#)), String::new())
            .unwrap();
        let comment_only = s.add_answer("q1", None, "comment only".into()).unwrap();
        assert!(comment_only.valid && comment_only.errors.is_empty());

        let answers = s.get("q1").unwrap().answers;
        assert_eq!(answers.len(), 3);
        assert_eq!(answers[0].comment, "first");
        assert!(answers.iter().all(|a| a.valid));
        assert_eq!(*signals.0.lock().unwrap(), ["q1", "q1", "q1"]);
    }

    /// Counts what it validates.
    struct Counting(Arc<Mutex<usize>>);

    impl SchemaValidator for Counting {
        fn check_schema(&self, schema: &Json) -> std::result::Result<(), Vec<SchemaError>> {
            TypeValidator.check_schema(schema)
        }
        fn validate(
            &self,
            schema: &Json,
            instance: &Json,
        ) -> std::result::Result<Vec<SchemaError>, String> {
            *self.0.lock().unwrap() += 1;
            TypeValidator.validate(schema, instance)
        }
    }

    /// An answer its link cannot send is refused without the cost of its
    /// validation. The token passes.
    #[test]
    fn an_answer_past_a_limit_is_not_validated() {
        for (bytes, burst_age_ms, refused) in [
            (0, Some(0), Some(Error::TooFast { retry_after: 60 })),
            // The answer takes 6 bytes, its comment 2.
            (MAX_LINK_BYTES - 8, None, None),
            (MAX_LINK_BYTES - 7, None, Some(Error::TooManyBytes)),
        ] {
            let link_use = Some(LinkUse {
                answers: 30,
                bytes,
                burst_age_ms,
            });
            let store = MemStore(Mutex::new(Mem {
                link_use,
                ..Mem::default()
            }));
            let validated = Arc::new(Mutex::new(0));
            let s = Serfa::new(
                Box::new(store),
                Box::new(Counting(validated.clone())),
                Box::new(FixedClock),
                Box::new(Signals::default()),
            );
            s.create_question("q", json(r#""string""#)).unwrap();
            let send = |from| {
                s.add_answer_with_provenance("q", Some(json(r#""blue""#)), "ok".into(), from)
            };
            let sent = send(AnswerProvenance::QuestionKey);
            assert_eq!(sent.err(), refused, "{bytes}");
            assert_eq!(*validated.lock().unwrap(), usize::from(refused.is_none()));
            assert!(send(AnswerProvenance::AccountToken).is_ok());
        }
    }

    /// An answer costs the same however many came before it: it reads the
    /// schema of its question, never the answers.
    #[test]
    fn an_answer_does_not_read_the_others() {
        let whole_reads = Arc::new(AtomicUsize::new(0));
        let store = MemStore(Mutex::new(Mem {
            whole_reads: whole_reads.clone(),
            ..Mem::default()
        }));
        let s = Serfa::new(
            Box::new(store),
            Box::new(TypeValidator),
            Box::new(FixedClock),
            Box::new(Signals::default()),
        );
        s.create_question("q", json(r#""string""#)).unwrap();
        let before = whole_reads.load(Ordering::Relaxed);
        let answer = s.add_answer("q", Some(json("3")), String::new()).unwrap();
        assert!(!answer.valid);
        assert_eq!(whole_reads.load(Ordering::Relaxed), before);
    }

    #[test]
    fn flag_mode_keeps_a_violating_answer() {
        let (s, signals) = serfa();
        s.create_question("q1", json(r#""string""#)).unwrap();
        let bad = s.add_answer("q1", Some(json("3")), String::new()).unwrap();
        assert!(!bad.valid);
        assert_eq!(
            bad.errors,
            [SchemaError {
                path: String::new(),
                message: "wrong type".into()
            }]
        );
        assert_eq!(s.get("q1").unwrap().answers, [bad]);
        assert_eq!(signals.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_answer_needs_a_question_and_content() {
        let (s, signals) = serfa();
        assert_eq!(s.add_answer("nope", None, "x".into()), Err(Error::NotFound));
        s.create_question("q1", json(r#""string""#)).unwrap();
        assert_eq!(
            s.add_answer("q1", None, String::new()),
            Err(Error::EmptyAnswer)
        );
        assert!(signals.0.lock().unwrap().is_empty());
    }

    #[test]
    fn answers_and_schemas_are_bounded_in_depth() {
        let (s, _) = serfa();
        let nest = |n: usize| json(&format!("{}1{}", "[".repeat(n), "]".repeat(n)));
        // The test validator knows only these two schemas: depth comes first.
        assert_eq!(
            s.create_question("deep", nest(MAX_JSON_DEPTH + 1)),
            Err(Error::TooDeep("/schema"))
        );
        s.create_question("q", json(r#""string""#)).unwrap();
        assert!(
            s.add_answer("q", Some(nest(MAX_JSON_DEPTH)), String::new())
                .is_ok()
        );
        assert_eq!(
            s.add_answer("q", Some(nest(MAX_JSON_DEPTH + 1)), String::new()),
            Err(Error::TooDeep("/answer"))
        );
        // Brackets inside strings, escaped quotes included, do not count.
        let text = format!(r#"["\"{}"]"#, "[".repeat(MAX_JSON_DEPTH * 2));
        assert!(s.add_answer("q", Some(json(&text)), String::new()).is_ok());
    }

    #[test]
    fn depth_respects_backslash_parity_before_a_quote() {
        // Even runs end the string at the quote. The arrays that follow, inside
        // the object, go one level past the limit.
        for n in [0, 2, 4] {
            let value = format!(
                r#"{{"{}":{}0{}}}"#,
                "\\".repeat(n),
                "[".repeat(MAX_JSON_DEPTH),
                "]".repeat(MAX_JSON_DEPTH)
            );
            assert_eq!(
                check_json_depth(&value, "/answer"),
                Err(Error::TooDeep("/answer"))
            );
        }
        // Odd runs escape the quote. All following brackets are string content.
        for n in [1, 3, 5] {
            let value = format!(r#""{}"{}""#, "\\".repeat(n), "[{".repeat(MAX_JSON_DEPTH));
            assert_eq!(check_json_depth(&value, "/answer"), Ok(()));
            // The next quote ends the string. The arrays that follow, inside the
            // outer array, go one level past the limit.
            let value = format!(
                r#"["{}"",{}0{}]"#,
                "\\".repeat(n),
                "[".repeat(MAX_JSON_DEPTH),
                "]".repeat(MAX_JSON_DEPTH)
            );
            assert_eq!(
                check_json_depth(&value, "/answer"),
                Err(Error::TooDeep("/answer"))
            );
        }
    }

    #[test]
    fn closing_brackets_in_a_string_do_not_count() {
        let value = format!(
            r#"["{}",{}0{}]"#,
            "]}".repeat(MAX_JSON_DEPTH),
            "[".repeat(MAX_JSON_DEPTH),
            "]".repeat(MAX_JSON_DEPTH)
        );
        assert_eq!(
            check_json_depth(&value, "/answer"),
            Err(Error::TooDeep("/answer"))
        );
    }

    #[test]
    fn shallow_siblings_do_not_accumulate_depth() {
        let siblings = ["[]"; MAX_JSON_DEPTH].join(",");
        let value = format!("[{siblings}]");
        assert_eq!(check_json_depth(&value, "/answer"), Ok(()));
    }

    #[test]
    fn a_comment_is_bounded_text() {
        let (s, _) = serfa();
        s.create_question("q", json(r#""string""#)).unwrap();
        assert!(s.add_answer("q", None, "line\r\n\tline\rx".into()).is_ok());
        for bad in ["\u{0}", "a\u{1b}[31m", "\u{7f}"] {
            assert_eq!(
                s.add_answer("q", None, bad.into()),
                Err(Error::CommentControl),
                "{bad:?}"
            );
        }
        let longest = "é".repeat(MAX_COMMENT_BYTES / 2);
        assert!(s.add_answer("q", None, longest.clone()).is_ok());
        assert_eq!(
            s.add_answer("q", None, format!("{longest}a")),
            Err(Error::CommentTooLong)
        );
    }

    #[test]
    fn answers_after_skips_the_first_ones() {
        let (s, _) = serfa();
        s.create_question("q", json(r#""string""#)).unwrap();
        for c in ["a", "b", "c"] {
            s.add_answer("q", None, c.into()).unwrap();
        }
        let comments = |after| -> Vec<String> {
            s.answers_after("q", after)
                .unwrap()
                .into_iter()
                .map(|a| a.comment)
                .collect()
        };
        assert_eq!(comments(0), ["a", "b", "c"]);
        assert_eq!(comments(2), ["c"]);
        assert!(comments(9).is_empty());
        assert_eq!(s.answers_after("nope", 0), Err(Error::NotFound));
    }

    #[test]
    fn a_page_is_hosted_and_replaced() {
        let (s, _) = serfa();
        s.create_question("q", json(r#""string""#)).unwrap();
        assert_eq!(s.page("q"), Err(Error::NoPage));
        assert!(!s.get("q").unwrap().has_page);
        assert_eq!(s.set_page("nope", "<p>x</p>"), Err(Error::NotFound));
        assert_eq!(s.set_page("q", ""), Err(Error::EmptyPage));
        assert_eq!(
            s.set_page("q", &"x".repeat(MAX_PAGE_BYTES + 1)),
            Err(Error::PageTooLarge)
        );
        s.set_page("q", "<p>v1</p>").unwrap();
        s.set_page("q", "<p>v2</p>").unwrap();
        assert_eq!(s.page("q").unwrap(), "<p>v2</p>");
        assert!(s.get("q").unwrap().has_page);
        assert_eq!(s.page("nope"), Err(Error::NotFound));
    }

    #[test]
    fn a_page_can_be_exactly_the_size_limit() {
        let (s, _) = serfa();
        s.create_question("q", json(r#""string""#)).unwrap();
        let html = "x".repeat(MAX_PAGE_BYTES);
        s.set_page("q", &html).unwrap();
        assert_eq!(s.page("q").unwrap(), html);
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn links(q: &Question) -> Vec<(&str, &str, &str)> {
        q.links
            .iter()
            .map(|l| (l.id.as_str(), l.relation.as_str(), l.state.as_str()))
            .collect()
    }

    #[test]
    fn a_closure_names_its_credential_and_holds_until_reopened() {
        let (s, signals) = serfa();
        for id in ["a", "b", "c", "v2"] {
            s.create_question(id, json(r#""string""#)).unwrap();
        }
        s.add_answer("a", None, "before".into()).unwrap();
        let closure = s
            .close(
                &ids(&["a", "b"]),
                Reason::SupersededBy("v2".into()),
                "duplicate".into(),
                ClosureProvenance::DashboardKey,
            )
            .unwrap();
        assert_eq!(closure.closed_at, FixedClock.now());
        let a = s.get("a").unwrap();
        assert_eq!(a.closure, Some(closure.clone()));
        assert_eq!(links(&a), [("v2", "superseded_by", "open")]);
        assert_eq!(
            links(&s.get("v2").unwrap()),
            [
                ("a", "supersedes", "superseded"),
                ("b", "supersedes", "superseded")
            ]
        );
        assert_eq!(
            *signals.0.lock().unwrap(),
            ["a", "closed a", "closed b"],
            "a closure wakes the watchers of each question"
        );
        // Closed again, for any reason, it is refused, and nothing changes.
        for reason in [Reason::Cancelled, Reason::SupersededBy("v2".into())] {
            assert_eq!(
                s.close(
                    &ids(&["c", "a"]),
                    reason,
                    String::new(),
                    ClosureProvenance::AccountToken
                ),
                Err(Error::Closed("a".into()))
            );
        }
        assert_eq!(s.get("c").unwrap().closure, None, "all or nothing");
        assert_eq!(s.get("a").unwrap().closure, Some(closure));
    }

    #[test]
    fn a_closure_names_existing_questions_once() {
        let (s, signals) = serfa();
        s.create_question("a", json(r#""string""#)).unwrap();
        let close = |list: &[&str], reason| {
            s.close(
                &ids(list),
                reason,
                String::new(),
                ClosureProvenance::AccountToken,
            )
        };
        assert_eq!(
            close(&["a", "nope"], Reason::Cancelled),
            Err(Error::UnknownQuestion("nope".into()))
        );
        assert_eq!(
            close(&["a"], Reason::SupersededBy("nope".into())),
            Err(Error::UnknownQuestion("nope".into()))
        );
        for (list, reason) in [
            (&[][..], Reason::Cancelled),
            (&["a", "a"][..], Reason::Cancelled),
            (&["a"][..], Reason::SupersededBy("a".into())),
        ] {
            assert!(
                matches!(close(list, reason), Err(Error::InvalidReference(_))),
                "{list:?}"
            );
        }
        assert_eq!(
            s.close(
                &ids(&["a"]),
                Reason::Cancelled,
                "\u{1b}[31m".into(),
                ClosureProvenance::AccountToken
            ),
            Err(Error::CommentControl)
        );
        // At most MAX_REFERENCES at once, refused before any lookup: the
        // missing ids would otherwise answer UnknownQuestion.
        let many: Vec<String> = (0..=MAX_REFERENCES).map(|i| format!("q{i}")).collect();
        let refused = s.close(
            &many,
            Reason::Cancelled,
            String::new(),
            ClosureProvenance::AccountToken,
        );
        assert!(
            matches!(&refused, Err(Error::InvalidReference(why)) if why.contains("at most 1000")),
            "{refused:?}"
        );
        assert_eq!(
            s.close(
                &many[..MAX_REFERENCES],
                Reason::Cancelled,
                String::new(),
                ClosureProvenance::AccountToken
            ),
            Err(Error::UnknownQuestion("q0".into()))
        );
        assert!(matches!(
            s.follow("a", &many),
            Err(Error::InvalidReference(_))
        ));
        assert_eq!(s.get("a").unwrap().closure, None);
        assert!(signals.0.lock().unwrap().is_empty());
    }

    /// Each form closed keeps the comment: 16 take the longest one, 17 do not.
    #[test]
    fn a_closure_bounds_its_comment_by_its_forms() {
        let (s, signals) = serfa();
        let many: Vec<String> = (0..17).map(|i| format!("q{i}")).collect();
        for id in &many {
            s.create_question(id, json(r#""string""#)).unwrap();
        }
        let close = |list: &[String]| {
            s.close(
                list,
                Reason::Cancelled,
                "x".repeat(MAX_COMMENT_BYTES),
                ClosureProvenance::AccountToken,
            )
        };
        let refused = close(&many).unwrap_err();
        assert_eq!(refused, Error::ClosureTooLarge { forms: 17 });
        assert_eq!(
            refused.to_string(),
            "this comment is too long to close 17 forms at once: \
             it takes at most 61680 bytes. Shorten it, or close fewer forms at once"
        );
        assert!(many.iter().all(|id| s.get(id).unwrap().closure.is_none()));
        assert!(signals.0.lock().unwrap().is_empty());
        assert!(close(&many[..16]).is_ok());
    }

    #[test]
    fn a_question_supersedes_and_follows_at_its_creation() {
        let (s, signals) = serfa();
        for id in ["v1", "v0", "done"] {
            s.create_question(id, json(r#""string""#)).unwrap();
        }
        let v2 = s
            .create_linked_question(
                "v2",
                json(r#""string""#),
                Links {
                    supersedes: ids(&["v1"]),
                    follows: ids(&["v0"]),
                },
                ClosureProvenance::AccountToken,
            )
            .unwrap();
        assert_eq!(
            links(&v2),
            [
                ("v1", "supersedes", "superseded"),
                ("v0", "follows", "open")
            ]
        );
        let v1 = s.get("v1").unwrap();
        let closure = v1.closure.unwrap();
        assert_eq!(closure.reason, Reason::SupersededBy("v2".into()));
        assert_eq!(closure.closed_at, v2.created_at);
        assert_eq!(closure.provenance, ClosureProvenance::AccountToken);
        assert_eq!(
            links(&s.get("v0").unwrap()),
            [("v2", "followed_by", "open")]
        );
        assert_eq!(*signals.0.lock().unwrap(), ["closed v1"]);

        // A closed question cannot be superseded again; nothing is created.
        s.close(
            &ids(&["done"]),
            Reason::Cancelled,
            String::new(),
            ClosureProvenance::AccountToken,
        )
        .unwrap();
        let create = |id: &str, links: Links| {
            s.create_linked_question(
                id,
                json(r#""string""#),
                links,
                ClosureProvenance::AccountToken,
            )
        };
        let supersedes = |list: &[&str]| Links {
            supersedes: ids(list),
            ..Links::default()
        };
        assert_eq!(
            create("v3", supersedes(&["done"])),
            Err(Error::Closed("done".into()))
        );
        assert_eq!(
            create("v3", supersedes(&["nope"])),
            Err(Error::UnknownQuestion("nope".into()))
        );
        let follows = Links {
            follows: ids(&["v0", "nope"]),
            ..Links::default()
        };
        assert_eq!(
            create("v3", follows),
            Err(Error::UnknownQuestion("nope".into()))
        );
        for bad in [supersedes(&["v3"]), supersedes(&["v0", "v0"])] {
            assert!(matches!(create("v3", bad), Err(Error::InvalidReference(_))));
        }
        assert_eq!(s.get("v3"), Err(Error::NotFound));
    }

    #[test]
    fn a_question_follows_another_after_its_creation() {
        let (s, _) = serfa();
        for id in ["v1", "v2"] {
            s.create_question(id, json(r#""string""#)).unwrap();
        }
        let v2 = s.follow("v2", &ids(&["v1"])).unwrap();
        assert_eq!(links(&v2), [("v1", "follows", "open")]);
        // Once is enough: the same link again changes nothing.
        assert_eq!(s.follow("v2", &ids(&["v1"])).unwrap(), v2);
        assert_eq!(
            links(&s.get("v1").unwrap()),
            [("v2", "followed_by", "open")]
        );
        assert_eq!(
            s.follow("v2", &ids(&["nope"])),
            Err(Error::UnknownQuestion("nope".into()))
        );
        assert_eq!(
            s.follow("nope", &ids(&["v1"])),
            Err(Error::UnknownQuestion("nope".into()))
        );
        for bad in [&[][..], &["v2"][..], &["v1", "v1"][..]] {
            assert!(matches!(
                s.follow("v2", &ids(bad)),
                Err(Error::InvalidReference(_))
            ));
        }
    }

    #[test]
    fn a_question_reopens_with_its_answers_and_links() {
        let (s, signals) = serfa();
        for id in ["a", "b", "v2"] {
            s.create_question(id, json(r#""string""#)).unwrap();
        }
        let close = |list: &[&str], reason| {
            s.close(
                &ids(list),
                reason,
                String::new(),
                ClosureProvenance::AccountToken,
            )
            .unwrap()
        };
        close(&["a"], Reason::SupersededBy("v2".into()));
        // One of them is open, or unknown: none reopens.
        assert_eq!(s.reopen(&ids(&["a", "b"])), Err(Error::Open("b".into())));
        assert_eq!(
            s.reopen(&ids(&["a", "nope"])),
            Err(Error::UnknownQuestion("nope".into()))
        );
        for bad in [&[][..], &["a", "a"][..]] {
            assert!(matches!(
                s.reopen(&ids(bad)),
                Err(Error::InvalidReference(_))
            ));
        }
        assert!(s.get("a").unwrap().closure.is_some());

        close(&["b"], Reason::Cancelled);
        assert_eq!(s.reopen(&ids(&["a", "b"])), Ok(FixedClock.now()));
        for id in ["a", "b"] {
            let q = s.get(id).unwrap();
            assert_eq!((q.closure, q.reopened_at), (None, Some(FixedClock.now())));
        }
        assert_eq!(
            links(&s.get("a").unwrap()),
            [("v2", "superseded_by", "open")]
        );
        assert_eq!(links(&s.get("v2").unwrap()), [("a", "supersedes", "open")]);
        assert_eq!(*signals.0.lock().unwrap(), ["closed a", "closed b"]);
    }

    #[test]
    fn an_answer_to_a_closed_question_is_kept_and_watched() {
        let (s, _) = serfa();
        s.create_question("q", json(r#""string""#)).unwrap();
        let before = s.add_answer("q", None, "before".into()).unwrap();
        s.close(
            &ids(&["q"]),
            Reason::Cancelled,
            String::new(),
            ClosureProvenance::AccountToken,
        )
        .unwrap();
        let after = s
            .add_answer("q", Some(json(r#""x""#)), String::new())
            .unwrap();
        // A watcher gets every answer past those it read, then the closure.
        let (answers, closure) = s.watch("q", 0).unwrap();
        assert_eq!(answers, [before, after.clone()]);
        assert_eq!(closure.map(|c| c.reason), Some(Reason::Cancelled));
        assert_eq!(s.watch("q", 1).unwrap().0, [after]);
        assert!(s.watch("q", 2).unwrap().0.is_empty());
        assert_eq!(s.watch("nope", 0), Err(Error::NotFound));
    }

    #[test]
    fn the_names_of_the_contract_stay() {
        for (p, name) in [
            (ClosureProvenance::AccountToken, "account_token"),
            (ClosureProvenance::DashboardKey, "dashboard_key"),
        ] {
            assert_eq!(
                (p.as_str(), ClosureProvenance::parse(name)),
                (name, Some(p))
            );
        }
        assert_eq!(ClosureProvenance::parse("form_key"), None);
        for (r, name) in [
            (Relation::SupersededBy, "superseded_by"),
            (Relation::Supersedes, "supersedes"),
            (Relation::Follows, "follows"),
            (Relation::FollowedBy, "followed_by"),
        ] {
            assert_eq!((r.as_str(), Relation::parse(name)), (name, Some(r)));
        }
        for (state, name) in [
            (State::Open, "open"),
            (State::Superseded, "superseded"),
            (State::Cancelled, "cancelled"),
        ] {
            assert_eq!((state.as_str(), State::parse(name)), (name, Some(state)));
        }
        assert_eq!(Reason::Cancelled.as_str(), "cancelled");
        assert_eq!(Reason::SupersededBy("x".into()).as_str(), "superseded");
    }
}
