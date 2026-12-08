//! serfa's core: questions, answers, their invariants, and the ports they need.
//!
//! No external dependency. JSON stays text here, read for its nesting
//! depth only (brackets outside strings, a rule of every interface): parsing and schema
//! validation live behind the [`SchemaValidator`] port, storage behind
//! [`Store`], time behind [`Clock`], and "an answer arrived" behind
//! [`AnswerSignal`]. Adapters (SQLite, HTTP, MCP) implement or call them.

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
            Self::QuestionKey => "question_key",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::AccountToken, Self::QuestionKey, Self::Unknown]
            .into_iter()
            .find(|p| p.as_str() == name)
    }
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

/// The deepest nesting of arrays and objects in an answer or a schema. A
/// client reading `GET /questions` parses a few levels more around it, and
/// common parsers stop at 128: half leaves room.
pub const MAX_JSON_DEPTH: usize = 64;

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
    NoPage,
    /// What is wrong with the schema: JSON Pointers into it.
    InvalidSchema(Vec<SchemaError>),
    EmptyAnswer,
    EmptyPage,
    PageTooLarge,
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
            Error::Exists => {
                f.write_str("question already exists (questions are immutable: create a new one)")
            }
            Error::NotFound => f.write_str("question not found"),
            Error::NoPage => f.write_str("question has no page"),
            Error::InvalidSchema(errors) => {
                f.write_str("invalid schema")?;
                for (i, e) in errors.iter().enumerate() {
                    let sep = if i == 0 { ": " } else { "; " };
                    let at = if e.path.is_empty() { "/" } else { &e.path };
                    write!(f, "{sep}{at}: {}", e.message)?;
                }
                Ok(())
            }
            Error::EmptyAnswer => f.write_str("answer or comment is required"),
            Error::EmptyPage => f.write_str("page is empty"),
            Error::PageTooLarge => write!(f, "page is larger than {MAX_PAGE_BYTES} bytes"),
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
    /// Fails with [`Error::Exists`] when the id is taken.
    fn insert_question(&self, question: &Question) -> Result<()>;
    /// Fails with [`Error::NotFound`] when the question is unknown.
    fn append_answer(&self, question_id: &str, answer: &Answer) -> Result<()>;
    fn question(&self, id: &str) -> Result<Option<Question>>;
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

/// Told after each stored answer, so watchers can wake up.
pub trait AnswerSignal: Send + Sync {
    fn answer_added(&self, question_id: &str);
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
        check_id(id)?;
        check_json_depth(&schema.0, "/schema")?;
        self.validator
            .check_schema(&schema)
            .map_err(Error::InvalidSchema)?;
        let question = Question {
            id: id.to_owned(),
            schema,
            created_at: self.clock.now(),
            answers: Vec::new(),
            has_page: false,
        };
        self.store.insert_question(&question)?;
        Ok(question)
    }

    /// An answer no credential authorized, recorded as `unknown`: for tests
    /// and tools of the store. A write that came through serfa's
    /// authentication goes through [`Self::add_answer_with_provenance`].
    pub fn add_answer(&self, id: &str, answer: Option<Json>, comment: String) -> Result<Answer> {
        self.add_answer_with_provenance(id, answer, comment, AnswerProvenance::Unknown)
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
        let question = self.get(id)?;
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
                .validate(&question.schema, value)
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
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MemStore(Mutex<BTreeMap<String, (Question, Option<String>)>>);

    impl Store for MemStore {
        fn insert_question(&self, q: &Question) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            if m.contains_key(&q.id) {
                return Err(Error::Exists);
            }
            m.insert(q.id.clone(), (q.clone(), None));
            Ok(())
        }
        fn append_answer(&self, id: &str, a: &Answer) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            m.get_mut(id)
                .ok_or(Error::NotFound)?
                .0
                .answers
                .push(a.clone());
            Ok(())
        }
        fn question(&self, id: &str) -> Result<Option<Question>> {
            Ok(self.0.lock().unwrap().get(id).map(with_page))
        }
        fn questions(&self) -> Result<Vec<Question>> {
            Ok(self.0.lock().unwrap().values().map(with_page).collect())
        }
        fn set_page(&self, id: &str, html: &str) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            m.get_mut(id).ok_or(Error::NotFound)?.1 = Some(html.to_owned());
            Ok(())
        }
        fn page(&self, id: &str) -> Result<Option<String>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(id)
                .ok_or(Error::NotFound)?
                .1
                .clone())
        }
    }

    fn with_page((q, page): &(Question, Option<String>)) -> Question {
        Question {
            has_page: page.is_some(),
            ..q.clone()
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
        assert_eq!(Error::NotFound.to_string(), "question not found");
    }

    #[test]
    fn a_provenance_keeps_its_contract_name() {
        for (provenance, name) in [
            (AnswerProvenance::AccountToken, "account_token"),
            (AnswerProvenance::QuestionKey, "question_key"),
            (AnswerProvenance::Unknown, "unknown"),
        ] {
            assert_eq!(provenance.as_str(), name);
            assert_eq!(AnswerProvenance::parse(name), Some(provenance));
        }
        assert_eq!(AnswerProvenance::parse("human"), None);
    }

    #[test]
    fn invalid_schema_displays_root_and_named_paths() {
        let error = Error::InvalidSchema(vec![
            SchemaError {
                path: String::new(),
                message: "root".into(),
            },
            SchemaError {
                path: "/field".into(),
                message: "field".into(),
            },
        ]);
        assert_eq!(error.to_string(), "invalid schema: /: root; /field: field");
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
}
