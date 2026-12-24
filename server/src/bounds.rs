//! The errors serfa lists, of an answer or of a refused schema: how many, how
//! long each, and how much in all. Both copy what the client sent, so the
//! bounds apply while the list is built, never to a list already whole.

use serfa_core::SchemaError;

/// The most errors a list holds; one more entry says it was cut.
pub const MAX_ERRORS: usize = 100;

/// The longest path, and the longest message, in bytes: room for a path 64
/// levels deep in ordinary names, and for a message with its excerpt.
pub const MAX_ERROR_TEXT: usize = 1_000;

/// The most a list takes in bytes, as the JSON that serfa stores and sends.
/// A hundred ordinary errors take a quarter of it.
pub const MAX_ERRORS_BYTES: usize = 64 << 10;

/// What stands for the text taken out of a path or a message.
pub const CUT: &str = "[…]";

/// Errors, bounded as they come.
pub struct ErrorList {
    errors: Vec<SchemaError>,
    /// As JSON, the closing notice included.
    bytes: usize,
    cut: bool,
}

impl ErrorList {
    pub fn new() -> Self {
        Self {
            errors: Vec::new(),
            bytes: "[]".len().saturating_add(encoded(&more())),
            cut: false,
        }
    }

    /// Adds an error, shortened if need be; `false` once the list is full,
    /// and the caller stops.
    pub fn push(&mut self, path: &str, message: &str) -> bool {
        let error = SchemaError {
            path: shortened(path),
            message: shortened(message),
        };
        let bytes = self.bytes.saturating_add(encoded(&error));
        self.cut |= self.errors.len() == MAX_ERRORS || bytes > MAX_ERRORS_BYTES;
        if !self.cut {
            self.bytes = bytes;
            self.errors.push(error);
        }
        !self.cut
    }

    /// The errors, the last one saying so if there were more.
    pub fn into_errors(mut self) -> Vec<SchemaError> {
        if self.cut {
            self.errors.push(more());
        }
        self.errors
    }
}

/// The last error of a list that was cut.
fn more() -> SchemaError {
    SchemaError {
        path: String::new(),
        message: format!(
            "more errors are not listed: a list stops at {MAX_ERRORS} errors or {MAX_ERRORS_BYTES} bytes"
        ),
    }
}

/// The bytes an error takes in the JSON of its list, with its comma.
fn encoded(error: &SchemaError) -> usize {
    serde_json::json!({"path": error.path, "message": error.message})
        .to_string()
        .len()
        .saturating_add(1)
}

/// `text`, or its start and its end around [`CUT`]: the end of a path names
/// the value, the end of a message says what is wrong with it.
pub fn shortened(text: &str) -> String {
    if text.len() <= MAX_ERROR_TEXT {
        return text.to_owned();
    }
    let kept = MAX_ERROR_TEXT.saturating_sub(CUT.len());
    let end = kept / 3;
    let head = text.floor_char_boundary(kept.saturating_sub(end));
    let tail = text.ceil_char_boundary(text.len().saturating_sub(end));
    format!("{}{CUT}{}", text.split_at(head).0, text.split_at(tail).1)
}

/// The start of what `text` displays, `max` bytes at most, and whether that
/// is all of it. The rest is never written: `text` may display megabytes.
pub fn start_of(text: &dyn std::fmt::Display, max: usize) -> (String, bool) {
    struct Start(String, usize);
    impl std::fmt::Write for Start {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let room = self.1.saturating_sub(self.0.len());
            if s.len() <= room {
                self.0.push_str(s);
                return Ok(());
            }
            self.0.push_str(s.split_at(s.floor_char_boundary(room)).0);
            Err(std::fmt::Error)
        }
    }
    let mut start = Start(String::new(), max);
    let whole = std::fmt::write(&mut start, format_args!("{text}")).is_ok();
    (start.0, whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(errors: impl IntoIterator<Item = (String, String)>) -> Vec<SchemaError> {
        let mut list = ErrorList::new();
        for (path, message) in errors {
            if !list.push(&path, &message) {
                break;
            }
        }
        list.into_errors()
    }

    fn size(errors: &[SchemaError]) -> usize {
        let views: Vec<_> = errors
            .iter()
            .map(|e| serde_json::json!({"path": e.path, "message": e.message}))
            .collect();
        serde_json::json!(views).to_string().len()
    }

    /// At the bound, the list says nothing more; one error past it, it does.
    #[test]
    fn a_list_stops_at_its_number() {
        let errors = |n: usize| (0..n).map(|i| (format!("/{i}"), "no".to_owned()));
        assert_eq!(list(errors(0)), []);
        let full = list(errors(MAX_ERRORS));
        assert_eq!(full.len(), MAX_ERRORS);
        assert_eq!(full[MAX_ERRORS - 1].path, "/99");
        let cut = list(errors(MAX_ERRORS + 1));
        assert_eq!(cut[..MAX_ERRORS], full);
        assert_eq!(cut[MAX_ERRORS..], [more()]);
    }

    /// The size counts what JSON writes: a control character takes six bytes.
    #[test]
    fn a_list_stops_at_its_size() {
        for text in ["x", "\u{1}", "\"", "é"] {
            let long = text.repeat(MAX_ERROR_TEXT / text.len());
            let cut = list(vec![(long.clone(), long.clone()); MAX_ERRORS]);
            assert_eq!(cut.last(), Some(&more()), "{text:?}");
            let size = size(&cut);
            assert!(size <= MAX_ERRORS_BYTES, "{text:?}: {size}");
            // Full: one more such error would not fit.
            assert!(
                size + 12 * MAX_ERROR_TEXT + 30 > MAX_ERRORS_BYTES,
                "{text:?}: {size}"
            );
        }
    }

    /// The room for the last entry is kept: a list that fills the rest to the
    /// byte is whole, one more byte is not.
    #[test]
    fn a_list_fills_its_size_to_the_byte() {
        let room = MAX_ERRORS_BYTES - "[]".len() - encoded(&more());
        let long = "x".repeat(MAX_ERROR_TEXT);
        let empty = SchemaError {
            path: String::new(),
            message: String::new(),
        };
        let each = encoded(&empty) + 2 * MAX_ERROR_TEXT;
        let last = room % each - encoded(&empty);
        for (message, cut) in [(last, false), (last + 1, true)] {
            let mut errors = vec![(long.clone(), long.clone()); room / each];
            // Split in two: a text has its own bound.
            errors.push(("x".repeat(message / 2), "x".repeat(message - message / 2)));
            let listed = list(errors);
            assert_eq!(listed.last() == Some(&more()), cut, "{message}");
        }
    }

    /// A stored list goes through the bounds again at each restore.
    #[test]
    fn a_bounded_list_stays_as_it_is() {
        for (n, text) in [(101, "x"), (100, "x"), (300, "long"), (3, "\u{1}")] {
            let text = text.repeat(MAX_ERROR_TEXT);
            let once = list(vec![(text.clone(), text); n]);
            let again = list(once.iter().map(|e| (e.path.clone(), e.message.clone())));
            assert_eq!(once, again);
        }
    }

    #[test]
    fn a_long_text_keeps_both_ends() {
        let at = "é".repeat(MAX_ERROR_TEXT / 2);
        assert_eq!(shortened(&at), at);
        let short = shortened(&format!("/start{at}/end"));
        assert!(short.len() <= MAX_ERROR_TEXT, "{}", short.len());
        assert!(short.len() > MAX_ERROR_TEXT - 8, "{}", short.len());
        assert!(
            short.starts_with("/starté") && short.ends_with("é/end"),
            "{short}"
        );
        assert_eq!(short.matches(CUT).count(), 1);
    }

    #[test]
    fn a_start_stops_the_writing() {
        struct Long;
        impl std::fmt::Display for Long {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                for _ in 0..1_000 {
                    f.write_str("aé")?;
                }
                panic!("the writing went on");
            }
        }
        assert_eq!(start_of(&Long, 5), ("aéa".into(), false));
        assert_eq!(start_of(&"abc", 3), ("abc".into(), true));
        assert_eq!(start_of(&"abcd", 3), ("abc".into(), false));
    }
}
