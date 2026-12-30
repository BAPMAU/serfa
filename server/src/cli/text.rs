//! What the CLI prints. Everything it shows comes from untrusted clients
//! (#17): a control character that reached the terminal could rewrite the
//! screen, set the window title, forge a link or fill the clipboard. Text
//! shows it as `\u{…}`; JSON as `\uXXXX`.

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::ser::{PrettyFormatter, Serializer};
use serde_json::value::RawValue;

/// The widest a column of `show` gets to align its rows, in characters: an
/// ordinary field name, or a choice of a few values. A longer cell shows
/// whole, and only its own row leaves the alignment.
const MAX_COLUMN: usize = 64;

/// The deepest level `show` indents a schema to: about seven objects inside
/// one another. Deeper lines stay at this one.
const MAX_INDENT: usize = 16;

/// C0, DEL, C1 (`U+009B` is an 8-bit CSI), the bidirectional controls,
/// which show a text in another order than the one it is read in, and the
/// line and paragraph separators, which some terminals break lines on.
fn hidden(c: char) -> bool {
    matches!(c,
        '\0'..='\x1f' | '\x7f'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}'
        | '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `s` with every hidden character as `\u{…}`; a newline stays when
/// `newlines` is set.
pub fn visible(s: &str, newlines: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if hidden(c) && !(newlines && c == '\n') {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Valid JSON text whose hidden characters are escaped as `\uXXXX`. Inside
/// a string, C0 is escaped already, and outside it is only whitespace; DEL,
/// C1 and the bidirectional controls can only sit inside strings, where the
/// escape keeps the value as is.
pub fn json_safe(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if hidden(c) && c >= '\x7f' {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// A question as the server sends it. The schema and the answers' values
/// stay raw JSON: a value nested deeper than serde_json's recursion limit
/// would otherwise make every question unreadable.
#[derive(Deserialize)]
pub struct Question {
    id: String,
    schema: Box<RawValue>,
    created_at: String,
    #[serde(default)]
    answers: Vec<Answer>,
    /// Absent from an open question, and from a server older than v5.
    #[serde(default)]
    closure: Option<Closure>,
    #[serde(default)]
    links: Vec<Link>,
    reopened_at: Option<String>,
}

#[derive(Deserialize)]
pub struct Answer {
    answer: Option<Box<RawValue>>,
    #[serde(default)]
    comment: String,
    valid: bool,
    #[serde(default)]
    errors: Vec<Flaw>,
    created_at: String,
}

/// How a question was closed: in its view, and in the `closed` event of
/// `serfa watch`.
#[derive(Deserialize)]
pub struct Closure {
    #[serde(default)]
    reason: String,
    superseded_by: Option<String>,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    closed_at: String,
    #[serde(default)]
    provenance: String,
}

/// The data of the `closed` event.
#[derive(Deserialize)]
pub struct Closed {
    pub closure: Closure,
}

#[derive(Deserialize)]
struct Link {
    id: String,
    #[serde(default)]
    relation: String,
    #[serde(default)]
    state: String,
}

#[derive(Deserialize)]
struct Flaw {
    #[serde(default)]
    path: String,
    #[serde(default)]
    message: String,
}

/// The state of a question that waits for a valid answer.
pub const PENDING: &str = "pending";

impl Question {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Where the question stands, by the rule of the dashboard's tabs
    /// (`state` and `todo` in `dashboard.html`): closed, whatever was
    /// answered; answered once its last answer is valid; else pending, a last
    /// answer that does not match the schema included. Both follow
    /// `server/tests/states.json`.
    pub fn state(&self) -> &'static str {
        match self.answers.last() {
            _ if self.closure.is_some() => "closed",
            Some(last) if last.valid => "answered",
            _ => PENDING,
        }
    }

    /// The schema, `Null` when it is too deep to read: shown raw then.
    fn schema(&self) -> Value {
        serde_json::from_str(self.schema.get()).unwrap_or(Value::Null)
    }
}

/// One line per question, newest first (the server's order).
pub fn list(questions: &[Question], tz: &TimeZone) -> String {
    let rows: Vec<[String; 5]> = questions
        .iter()
        .map(|q| {
            [
                visible(&q.id, false),
                q.state().to_owned(),
                q.answers.len().to_string(),
                local(&q.created_at, tz),
                visible(
                    str_of(q.schema().get("title").unwrap_or(&Value::Null)),
                    false,
                ),
            ]
        })
        .collect();
    let id_width = rows.iter().map(|r| width(&r[0])).max().unwrap_or(0).max(2);
    let mut out = format!(
        "{:<id_width$}   STATE     ANSWERS  CREATED           TITLE",
        "ID"
    );
    for [id, state, answers, created, title] in rows {
        let pad = id_width.saturating_sub(width(&id));
        let line = format!(
            "\n{id}{:pad$}   {state:<8}  {answers:<7}  {created:<16}  {title}",
            ""
        );
        out.push_str(line.trim_end());
    }
    out
}

/// A question, its fields, its answers, and its page link if it has a page.
pub fn show(q: &Question, page: Option<String>, tz: &TimeZone) -> String {
    let schema = q.schema();
    let mut head = vec![visible(&q.id, false)];
    if let Some(title) = schema.get("title").and_then(Value::as_str) {
        head.push(visible(title, false));
    }
    head.push(format!("created {}", local(&q.created_at, tz)));
    let mut out = head.join(" · ");
    if let Some(description) = schema.get("description").and_then(Value::as_str) {
        out.push('\n');
        out.push_str(&visible(description, false));
    }
    if let Some(closure) = &q.closure {
        let comment = match closure.comment.as_str() {
            "" => String::new(),
            c => format!(
                "\n  comment: {}",
                visible(c, true).replace('\n', "\n           ")
            ),
        };
        out.push_str(&format!(
            "\nClosed {} · {} · {}{comment}",
            local(&closure.closed_at, tz),
            reason(closure),
            visible(&closure.provenance, false),
        ));
    } else if let Some(at) = &q.reopened_at {
        out.push_str(&format!("\nReopened {}", local(at, tz)));
    }

    out.push_str("\n\n");
    match schema.get("properties").and_then(Value::as_object) {
        Some(props) if schema.get("type").is_none_or(|t| t == "object") => {
            out.push_str("Questions");
            let required: Vec<&str> = items(schema.get("required").unwrap_or(&Value::Null))
                .filter_map(Value::as_str)
                .collect();
            let rows: Vec<[String; 3]> = props
                .iter()
                .map(|(name, field)| {
                    let star = if required.contains(&name.as_str()) {
                        "*"
                    } else {
                        ""
                    };
                    let about = field["description"].as_str().or(field["title"].as_str());
                    [
                        visible(&format!("{name}{star}"), false),
                        visible(&field_type(field), false),
                        visible(about.unwrap_or_default(), false),
                    ]
                })
                .collect();
            let w0 = column(rows.iter().map(|r| r[0].as_str()), MAX_COLUMN);
            let w1 = column(rows.iter().map(|r| r[1].as_str()), MAX_COLUMN);
            for [name, kind, about] in rows {
                let (p0, p1) = (
                    w0.saturating_sub(width(&name)),
                    w1.saturating_sub(width(&kind)),
                );
                let line = format!("\n  {name}{:p0$}   {kind}{:p1$}   {about}", "", "");
                out.push_str(line.trim_end());
            }
        }
        _ => {
            out.push_str("Schema\n");
            let pretty = match schema {
                Value::Null => format!("  {}", one_line(q.schema.get())),
                schema => indented(&schema, MAX_INDENT),
            };
            out.push_str(&json_safe(&pretty));
        }
    }

    out.push_str(&format!("\n\nAnswers ({})", q.answers.len()));
    for (i, a) in q.answers.iter().enumerate() {
        out.push_str(&format!("\n  {}", answer(Some(i.saturating_add(1)), a, tz)));
    }
    if !q.links.is_empty() {
        let rows: Vec<[String; 3]> = q
            .links
            .iter()
            .map(|l| {
                [
                    visible(&l.relation, false),
                    visible(&l.id, false),
                    visible(&l.state, false),
                ]
            })
            .collect();
        let w0 = rows.iter().map(|r| width(&r[0])).max().unwrap_or(0);
        let w1 = rows.iter().map(|r| width(&r[1])).max().unwrap_or(0);
        out.push_str("\n\nLinks");
        for [relation, id, state] in rows {
            let (p0, p1) = (
                w0.saturating_sub(width(&relation)),
                w1.saturating_sub(width(&id)),
            );
            out.push_str(&format!(
                "\n  {relation}{:p0$}   {id}{:p1$}   {state}",
                "", ""
            ));
        }
    }
    if let Some(page) = page {
        out.push_str(&format!("\n\nPage: {}", visible(&page, false)));
    }
    out
}

/// `superseded by <id>`, or `cancelled`.
fn reason(c: &Closure) -> String {
    match &c.superseded_by {
        Some(by) => format!("superseded by {}", visible(by, false)),
        None => visible(&c.reason, false),
    }
}

/// The closure that ends `serfa watch`, on one line: date, reason,
/// credential, comment.
pub fn closed(c: &Closure, tz: &TimeZone) -> String {
    let mut out = format!(
        "closed  {}  {}  {}",
        local(&c.closed_at, tz),
        reason(c),
        visible(&c.provenance, false)
    );
    if !c.comment.is_empty() {
        out.push_str(&format!("  comment: {}", visible(&c.comment, false)));
    }
    out
}

/// What `serfa close` prints: the ids it closed, and how.
pub fn closures(closed: &[ClosedId]) -> String {
    let lines: Vec<String> = closed
        .iter()
        .map(|c| format!("closed {}: {}", visible(&c.id, false), reason(&c.closure)))
        .collect();
    lines.join("\n")
}

/// One question `POST /closures` closed.
#[derive(Deserialize)]
pub struct ClosedId {
    id: String,
    closure: Closure,
}

/// What `serfa reopen` prints: the ids it reopened.
pub fn reopenings(reopened: &[ReopenedId]) -> String {
    let lines: Vec<String> = reopened
        .iter()
        .map(|r| format!("reopened {}", visible(&r.id, false)))
        .collect();
    lines.join("\n")
}

/// One question `POST /reopenings` reopened.
#[derive(Deserialize)]
pub struct ReopenedId {
    id: String,
}

/// The answer `serfa answer` stored, laid out as in `show`, without its
/// position, which the server does not give.
pub fn stored(a: &Answer, tz: &TimeZone) -> String {
    answer(None, a, tz)
}

/// One answer on one line, for `serfa watch`: position, date, verdict,
/// value, comment. A newline in the comment shows as `\u{a}`, so that no
/// line passes for another answer.
pub fn watched(position: &str, a: &Answer, tz: &TimeZone) -> String {
    let mut out = format!(
        "{}  {}  {}",
        visible(position, false),
        local(&a.created_at, tz),
        visible(&verdict(a), false)
    );
    if let Some(value) = &a.answer {
        out.push_str(&format!("  {}", json_safe(&one_line(value.get()))));
    }
    if !a.comment.is_empty() {
        out.push_str(&format!("  comment: {}", visible(&a.comment, false)));
    }
    out
}

/// `valid`, or `invalid: ` and each error.
fn verdict(a: &Answer) -> String {
    if a.valid {
        return "valid".into();
    }
    let errors: Vec<String> = a
        .errors
        .iter()
        .map(|e| {
            if e.path.is_empty() {
                e.message.clone()
            } else {
                format!("{} {}", e.path, e.message)
            }
        })
        .collect();
    format!("invalid: {}", errors.join("; "))
}

/// The warning for an answer kept with `valid: false`: one line per error,
/// its newlines escaped, so that none passes for another line.
pub fn flagged(a: &Answer) -> String {
    let mut out = String::from("warning: answer stored with valid: false");
    for e in &a.errors {
        let (path, message) = (visible(&e.path, false), visible(&e.message, false));
        if path.is_empty() {
            out.push_str(&format!("\n  {message}"));
        } else {
            out.push_str(&format!("\n  {path}: {message}"));
        }
    }
    out
}

impl Answer {
    pub fn valid(&self) -> bool {
        self.valid
    }
}

/// One answer: its position, date and verdict, then its value and comment
/// on lines of their own, indented so that none of them can pass for
/// another answer.
fn answer(position: Option<usize>, a: &Answer, tz: &TimeZone) -> String {
    let (mut out, indent) = match position {
        Some(p) => (format!("{p}  "), "     "),
        None => (String::new(), "  "),
    };
    out.push_str(&format!(
        "{}  {}",
        local(&a.created_at, tz),
        visible(&verdict(a), false)
    ));
    if let Some(value) = &a.answer {
        out.push_str(&format!("\n{indent}{}", json_safe(&one_line(value.get()))));
    }
    if !a.comment.is_empty() {
        let comment = visible(&a.comment, true);
        let comment = comment.replace('\n', &format!("\n{indent}         "));
        out.push_str(&format!("\n{indent}comment: {comment}"));
    }
    out
}

/// `value` over several lines, two spaces per level from the first one,
/// `max` levels at most.
fn indented(value: &Value, max: usize) -> String {
    // Without spaces: written before the bound, they would take the memory
    // the bound saves.
    let mut json = Vec::new();
    let flat = PrettyFormatter::with_indent(b"");
    if value
        .serialize(&mut Serializer::with_formatter(&mut json, flat))
        .is_err()
    {
        return String::new();
    }
    let mut out = String::with_capacity(json.len());
    let mut level: usize = 0;
    // A string holds no newline and ends with its quote: a bracket at either
    // end of a line is one of the structure.
    for line in String::from_utf8_lossy(&json).lines() {
        if line.starts_with([']', '}']) {
            level = level.saturating_sub(1);
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(level.min(max).saturating_add(1)));
        out.push_str(line);
        if line.ends_with(['[', '{']) {
            level = level.saturating_add(1);
        }
    }
    out
}

/// `{"color": "blue"}`: JSON text on one line, spaced for reading. A walk
/// over the characters, so that no depth is too deep; strings keep their
/// bytes.
fn one_line(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in json.chars() {
        if in_string {
            out.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            ',' => out.push_str(", "),
            ':' => out.push_str(": "),
            c if c.is_ascii_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// `one of: blue, red`, `string`, `integer or null`, `one of: blue, red, or object`, `any`.
fn field_type(field: &Value) -> String {
    if let Some(values) = field["enum"].as_array() {
        let values: Vec<String> = values
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), String::from))
            .collect();
        return format!("one of: {}", values.join(", "));
    }
    if let Some(options) = field["anyOf"].as_array() {
        let options: Vec<String> = options.iter().map(field_type).collect();
        return options.join(", or ");
    }
    match &field["type"] {
        Value::String(t) => t.clone(),
        Value::Array(ts) => {
            let ts: Vec<&str> = ts.iter().filter_map(Value::as_str).collect();
            ts.join(" or ")
        }
        _ => "any".into(),
    }
}

/// An RFC 3339 instant as `2026-11-03 22:15` in `tz`; as is if unreadable.
fn local(raw: &str, tz: &TimeZone) -> String {
    match raw.parse::<jiff::Timestamp>() {
        Ok(t) => t
            .to_zoned_datetime(tz.clone())
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => visible(raw, false),
    }
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn width(s: &str) -> usize {
    s.chars().count()
}

/// The width of the widest cell among those of `max` characters or fewer.
fn column<'a>(cells: impl Iterator<Item = &'a str>, max: usize) -> usize {
    cells.map(width).filter(|w| *w <= max).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NASTY: &str = "a\x1b]52;c;aGk=\x07b\u{9b}31mc\u{202e}d";

    #[test]
    fn hidden_characters_show_in_text() {
        assert_eq!(
            visible(NASTY, false),
            r"a\u{1b}]52;c;aGk=\u{7}b\u{9b}31mc\u{202e}d"
        );
        assert_eq!(
            visible("one\ntwo\u{7f}", true),
            r"one
two\u{7f}"
        );
        assert_eq!(visible("one\ntwo", false), r"one\u{a}two");
        assert_eq!(visible("a\u{2028}b\u{2029}c", true), r"a\u{2028}b\u{2029}c");
        // A comment keeps its newlines, not its carriage returns (#46).
        assert_eq!(visible("one\r\ntwo", true), "one\\u{d}\ntwo");
        assert_eq!(visible("é ü 日本 ok", false), "é ü 日本 ok");
    }

    #[test]
    fn hidden_characters_are_escaped_in_json_without_changing_it() {
        let value = json!({ "id": NASTY, "x\u{2066}": ["\u{85}", "\u{61c}"] });
        let safe = json_safe(&value.to_string());
        assert!(!safe.chars().any(hidden), "{safe}");
        assert!(
            safe.contains(r"\u001b]52;") && safe.contains(r"\u009b") && safe.contains(r"\u202e")
        );
        assert_eq!(serde_json::from_str::<Value>(&safe).unwrap(), value);
    }

    fn question(v: Value) -> Question {
        serde_json::from_value(v).unwrap()
    }

    /// One respondent nests an answer as deep as the server takes it: every
    /// question stays readable.
    #[test]
    fn a_deep_answer_reads_and_shows() {
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        let body = format!(
            r#"[{{"id":"q","schema":{{"title":"T"}},"created_at":"x","answers":[{{"answer":{deep},"valid":true,"created_at":"x"}}]}}]"#
        );
        assert!(
            serde_json::from_str::<Value>(&body).is_err(),
            "deeper than serde_json's limit"
        );
        let qs: Vec<Question> = serde_json::from_str(&body).unwrap();
        let listed = list(&qs, &TimeZone::UTC);
        let row: Vec<&str> = listed.lines().nth(1).unwrap().split_whitespace().collect();
        assert_eq!(row, ["q", "answered", "1", "x", "T"]);
        assert!(show(&qs[0], None, &TimeZone::UTC).contains(&deep));
    }

    #[test]
    fn a_flagged_answer_keeps_to_its_lines() {
        let a: Answer = serde_json::from_value(json!({"valid": false, "created_at": "x",
            "errors": [{"path": "/a", "message": "bad\nwarning: forged"}]}))
        .unwrap();
        assert_eq!(
            flagged(&a),
            "warning: answer stored with valid: false\n  /a: bad\\u{a}warning: forged"
        );
    }

    #[test]
    fn one_line_spaces_json_and_keeps_strings() {
        assert_eq!(
            one_line("{\"a\":[1,2],\n \"b\" : \"x, y: \\\"z\"}"),
            r#"{"a": [1, 2], "b": "x, y: \"z"}"#
        );
    }

    fn sample() -> Value {
        json!({
            "id": "logo-color",
            "schema": {
                "title": "Logo color",
                "description": "The color the logo will use everywhere.",
                "type": "object",
                "properties": {
                    "color": {"enum": ["blue", "red", "green"], "description": "The main color"},
                    "note": {"type": "string", "description": "Anything to add"}
                },
                "required": ["color"]
            },
            "created_at": "2026-11-03T22:15:00Z",
            "answers": [
                {"answer": {"color": "blue"}, "comment": "fine by me\nreally", "valid": true, "created_at": "2026-11-03T22:35:00Z"},
                {"answer": {"color": "pink"}, "valid": false, "created_at": "2026-11-03T22:40:00Z",
                 "errors": [{"path": "/color", "message": "\"pink\" is not one of [\"blue\",\"red\",\"green\"]"}]}
            ]
        })
    }

    #[test]
    fn show_lays_out_fields_answers_and_page() {
        let text = show(
            &question(sample()),
            Some("http://h/forms/logo-color/page?key=k".into()),
            &TimeZone::UTC,
        );
        assert_eq!(
            text,
            r#"logo-color · Logo color · created 2026-11-03 22:15
The color the logo will use everywhere.

Questions
  color*   one of: blue, red, green   The main color
  note     string                     Anything to add

Answers (2)
  1  2026-11-03 22:35  valid
     {"color": "blue"}
     comment: fine by me
              really
  2  2026-11-03 22:40  invalid: /color "pink" is not one of ["blue","red","green"]
     {"color": "pink"}

Page: http://h/forms/logo-color/page?key=k"#
        );
    }

    /// An "Other" option beside an `enum`, as in the example briefing.
    #[test]
    fn a_choice_with_other_still_lists_its_values() {
        let field = json!({"anyOf": [{"enum": ["blue", "red"]}, {"type": "object"}]});
        assert_eq!(field_type(&field), "one of: blue, red, or object");
    }

    #[test]
    fn a_schema_without_properties_shows_as_json() {
        let q = json!({"id": "q", "schema": {"type": "string"}, "created_at": "x", "answers": []});
        assert_eq!(
            show(&question(q), None, &TimeZone::UTC),
            "q · created x\n\nSchema\n  {\n    \"type\": \"string\"\n  }\n\nAnswers (0)"
        );
    }

    /// A cell past the bound widens no other row; one at the bound does.
    #[test]
    fn a_column_ignores_the_cells_past_its_bound() {
        assert_eq!(column(["a", "four", "longer"].into_iter(), 4), 4);
        assert_eq!(column(["a", "four", "longer"].into_iter(), 3), 1);
        assert_eq!(column(["longer"].into_iter(), 3), 0);
    }

    /// A long name, or a long list of values, shows whole on its own row, and
    /// the others stay aligned among themselves.
    #[test]
    fn a_long_field_leaves_the_alignment_alone() {
        let (name, value) = ("n".repeat(MAX_COLUMN + 1), "v".repeat(MAX_COLUMN));
        let schema = json!({"type": "object", "properties": {
            "a": {"type": "string", "description": "A"},
            "long": {"enum": [value], "description": "L"},
            &name: {"type": "integer", "description": "N"}}});
        let q = json!({"id": "q", "schema": schema, "created_at": "x", "answers": []});
        let text = show(&question(q), None, &TimeZone::UTC);
        for row in [
            "\n  a      string    A\n".to_owned(),
            format!("\n  long   one of: {value}   L\n"),
            format!("\n  {name}   integer   N\n"),
        ] {
            assert!(text.contains(&row), "{row:?} missing from: {text}");
        }
    }

    /// Lines past the bound stay at its level, and those that come back
    /// under it find theirs again. Brackets in strings, and empty arrays and
    /// objects, are no level.
    #[test]
    fn indentation_stops_at_its_bound() {
        let value = json!([[[["x["], {}], []], "]", {"k": "{"}]);
        assert_eq!(
            indented(&value, 2),
            r#"  [
    [
      [
      [
      "x["
      ],
      {}
      ],
      []
    ],
    "]",
    {
      "k": "{"
    }
  ]"#
        );
    }

    /// Under the bound, the layout is the one of any pretty JSON.
    #[test]
    fn a_schema_under_the_bound_keeps_its_indentation() {
        let value = sample();
        let pretty = serde_json::to_string_pretty(&value).unwrap();
        let expected: Vec<String> = pretty.lines().map(|l| format!("  {l}")).collect();
        assert_eq!(indented(&value, MAX_INDENT), expected.join("\n"));
    }

    /// Properties do not make a form of a schema that is not an object.
    #[test]
    fn a_schema_of_another_type_shows_as_json_even_with_properties() {
        let schema = json!({"type": "array", "properties": {"a": {"type": "string"}}});
        let q = json!({"id": "q", "schema": schema, "created_at": "x", "answers": []});
        let text = show(&question(q), None, &TimeZone::UTC);
        assert!(text.contains("\n\nSchema\n  {\n"), "{text}");
        assert!(!text.contains("Questions"), "{text}");
    }

    /// A field that takes several types names each of them.
    #[test]
    fn a_field_of_several_types_names_them() {
        let schema = json!({"type": "object",
            "properties": {"n": {"type": ["integer", "null"]}}});
        let q = json!({"id": "q", "schema": schema, "created_at": "x", "answers": []});
        let text = show(&question(q), None, &TimeZone::UTC);
        assert!(text.contains("\n  n   integer or null"), "{text}");
    }

    /// An escaped quote does not end the string: what follows keeps its
    /// spaces.
    #[test]
    fn one_line_keeps_escaped_quotes_inside_strings() {
        assert_eq!(
            one_line(r#"{"k":"say \"hi  there\"","l":"a\\"}"#),
            r#"{"k": "say \"hi  there\"", "l": "a\\"}"#
        );
    }

    #[test]
    fn list_has_one_line_per_question() {
        let other = json!({"id": "a-much-longer-question-id", "schema": {}, "created_at": "2026-11-04T10:10:00Z", "answers": []});
        let text = list(&[question(sample()), question(other)], &TimeZone::UTC);
        assert_eq!(
            text,
            "ID                          STATE     ANSWERS  CREATED           TITLE
logo-color                  pending   2        2026-11-03 22:15  Logo color
a-much-longer-question-id   pending   0        2026-11-04 10:10"
        );
    }

    /// The cases the dashboard passes too (`server/tests/dashboard.test.mjs`).
    #[test]
    fn the_state_follows_the_rule_of_the_dashboard() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/states.json")).unwrap();
        for case in cases {
            let mut form = case["form"].clone();
            form["id"] = "q".into();
            form["schema"] = json!({});
            form["created_at"] = "x".into();
            assert_eq!(question(form).state(), case["state"], "{}", case["name"]);
        }
    }
}
