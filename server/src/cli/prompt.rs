//! The guided prompt of `serfa answer` (#28): a human answers at the
//! terminal without writing JSON. Its rules are those of the form of the
//! example page `skills/serfa/page.html`; every text from the schema is
//! escaped (#17).

use serde_json::{Map, Value};

use super::text::visible;

/// Where the prompt reads and writes: the terminal, or a test.
pub trait Io {
    /// Writes `text` (prompts and lists), then reads one line, without its
    /// newline; `None` at the end of input (`Ctrl-D`).
    fn ask(&mut self, text: &str) -> Option<String>;
}

/// The answer the prompt built: its value as JSON text, if any, and its
/// comment.
#[derive(Debug, PartialEq)]
pub struct Built {
    pub value: Option<String>,
    pub comment: String,
}

/// The human gave up (`Ctrl-D`, or `n` at `send?`): nothing is sent.
#[derive(Debug, PartialEq)]
pub struct Abandoned;

/// Asks each field of `schema`, then the comment, shows the value and asks
/// to send it.
pub fn guided(schema: &Value, io: &mut dyn Io) -> Result<Built, Abandoned> {
    let mut intro = String::new();
    if let Some(title) = schema["title"].as_str() {
        intro.push_str(&format!("{}\n", visible(title, false)));
    }
    if let Some(description) = schema["description"].as_str() {
        intro.push_str(&format!("{}\n", visible(description, false)));
    }
    let mut head = intro
        + if schema.get("title").is_some() {
            "\n"
        } else {
            ""
        };

    let value = match schema["properties"].as_object() {
        // A flat object becomes one question per property; anything else
        // is typed as JSON.
        Some(props) if schema["type"] == "object" => {
            let required: Vec<&str> = schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut out = Map::new();
            for (name, field) in props {
                let needed = required.contains(&name.as_str());
                let label = format!("{}{}", visible(name, false), if needed { "*" } else { "" });
                let about = field["description"].as_str().map(|d| visible(d, false));
                let header = match (about, needed) {
                    (Some(d), true) => format!("{label} — {d}"),
                    (Some(d), false) => format!("{label} — {d} (Enter to skip)"),
                    (None, true) => label,
                    (None, false) => format!("{label} (Enter to skip)"),
                };
                if let Some(v) = ask_field(&format!("{head}{header}"), field, needed, io)? {
                    out.insert(name.clone(), v);
                }
                head.clear();
            }
            (!out.is_empty()).then_some(Value::Object(out))
        }
        _ => ask_field(
            &format!("{head}answer (JSON, Enter to skip)"),
            &Value::Null,
            false,
            io,
        )?,
    };
    // Without a value, the comment is the whole answer: never offer to send
    // nothing, the server would refuse it after the confirmation.
    let mut ask = if value.is_some() {
        "comment (Enter to skip)\n> "
    } else {
        "comment (no value given: a comment is needed)\n> "
    };
    let comment = loop {
        let comment = io.ask(ask).ok_or(Abandoned)?;
        if value.is_some() || !comment.trim().is_empty() {
            break comment;
        }
        ask = "required\n> ";
    };

    let value = value.map(|v| v.to_string());
    let shown = value
        .as_deref()
        .map_or("(no value)".into(), super::text::one_line);
    let confirm = format!("\n{}\nsend? [Y/n] ", super::text::json_safe(&shown));
    loop {
        match io.ask(&confirm).ok_or(Abandoned)?.trim() {
            "" | "y" | "Y" | "yes" => return Ok(Built { value, comment }),
            "n" | "N" | "no" => return Err(Abandoned),
            _ => {}
        }
    }
}

/// One field, asked until its input is valid; `None` when skipped.
fn ask_field(
    header: &str,
    field: &Value,
    needed: bool,
    io: &mut dyn Io,
) -> Result<Option<Value>, Abandoned> {
    let choices = field["enum"].as_array();
    let mut text = format!("{header}\n");
    if let Some(choices) = choices {
        for (i, v) in choices.iter().enumerate() {
            let v = v.as_str().map_or_else(|| v.to_string(), String::from);
            text.push_str(&format!(
                "  {}) {}\n",
                i.saturating_add(1),
                visible(&v, false)
            ));
        }
    } else if field["type"] == "boolean" {
        text.push_str("  y/n\n");
    }
    text.push_str("> ");
    // A string is the line as typed, spaces included, as in page.html; the
    // other inputs (a choice, y/n, a number, JSON) ignore the spaces around
    // them, which change nothing. Only an empty line is an absence.
    let string = choices.is_none() && field["type"] == "string";
    loop {
        let typed = io.ask(&text).ok_or(Abandoned)?;
        let line = if string { typed.as_str() } else { typed.trim() };
        if line.is_empty() {
            if needed {
                text = "required\n> ".into();
                continue;
            }
            return Ok(None);
        }
        let value = match (choices, field["type"].as_str()) {
            (Some(choices), _) => line
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| choices.get(i).cloned()),
            (None, Some("boolean")) => match line {
                "y" | "Y" | "yes" => Some(Value::Bool(true)),
                "n" | "N" | "no" => Some(Value::Bool(false)),
                _ => None,
            },
            (None, Some("integer")) => line.parse::<i64>().ok().map(Value::from),
            (None, Some("number")) => line
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number),
            (None, Some("string")) => Some(Value::String(line.to_owned())),
            _ => serde_json::from_str(line).ok(),
        };
        match value {
            Some(v) => return Ok(Some(v)),
            None => text = format!("not valid here: {}\n> ", expected(field)),
        }
    }
}

fn expected(field: &Value) -> &'static str {
    match (field.get("enum"), field["type"].as_str()) {
        (Some(_), _) => "type the number of a choice",
        (None, Some("boolean")) => "type y or n",
        (None, Some("integer")) => "type a whole number",
        (None, Some("number")) => "type a number",
        _ => "type JSON",
    }
}

/// Writes a prompt. A terminal that cannot be written to is gone: the read
/// that follows ends, as `Ctrl-D` does.
fn say(err: &mut impl std::io::Write, text: &[u8]) {
    match err.write_all(text).and_then(|()| err.flush()) {
        Ok(()) | Err(_) => {}
    }
}

/// The terminal: prompts on the standard error, lines from the standard
/// input; the standard output stays for the answer stored.
pub struct Terminal;

impl Io for Terminal {
    fn ask(&mut self, text: &str) -> Option<String> {
        use std::io::BufRead;
        let mut err = std::io::stderr().lock();
        say(&mut err, text.as_bytes());
        loop {
            let mut line = Vec::new();
            match std::io::stdin().lock().read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            // A line from a terminal in another encoding is asked again,
            // not taken for the end of input.
            match String::from_utf8(line) {
                Ok(line) => return Some(line.trim_end_matches(['\n', '\r']).to_owned()),
                Err(_) => say(&mut err, b"not UTF-8 text: type it again\n> "),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Plays the lines given, records what was asked.
    struct Script {
        lines: std::collections::VecDeque<&'static str>,
        asked: String,
    }

    impl Script {
        fn new(lines: &[&'static str]) -> Self {
            Self {
                lines: lines.iter().copied().collect(),
                asked: String::new(),
            }
        }
    }

    impl Io for Script {
        fn ask(&mut self, text: &str) -> Option<String> {
            self.asked.push_str(text);
            self.lines.pop_front().map(String::from)
        }
    }

    fn flat() -> Value {
        json!({
            "title": "Logo color",
            "description": "The color the logo will use everywhere.",
            "type": "object",
            "properties": {
                "color": {"enum": ["blue", "red", "green"], "description": "The main color"},
                "bold": {"type": "boolean"},
                "size": {"type": "integer"},
                "ratio": {"type": "number"},
                "note": {"type": "string", "description": "Anything to add"}
            },
            "required": ["color", "size"]
        })
    }

    #[test]
    fn a_flat_schema_gives_the_answer_expected() {
        let mut io = Script::new(&["1", "y", "12", "0.5", "", "fine by me", ""]);
        let built = guided(&flat(), &mut io).unwrap();
        assert_eq!(
            built,
            Built {
                value: Some(r#"{"color":"blue","bold":true,"size":12,"ratio":0.5}"#.into()),
                comment: "fine by me".into()
            }
        );
        assert!(
            io.asked.starts_with(
                "Logo color\nThe color the logo will use everywhere.\n\ncolor* — The main color\n  1) blue\n  2) red\n  3) green\n> "
            ),
            "{}",
            io.asked
        );
        assert!(
            io.asked
                .contains("note — Anything to add (Enter to skip)\n> ")
        );
        assert!(io.asked.contains("send? [Y/n] "));
    }

    #[test]
    fn a_required_field_and_an_invalid_input_are_asked_again() {
        let mut io = Script::new(&["", "9", "x", "2", "", "", "1.5", "7", "", "", "", "y"]);
        let built = guided(&flat(), &mut io).unwrap();
        assert_eq!(built.value.as_deref(), Some(r#"{"color":"red","size":7}"#));
        assert!(io.asked.contains("required\n> "));
        assert!(
            io.asked
                .contains("not valid here: type the number of a choice\n> ")
        );
        assert!(io.asked.contains("not valid here: type a whole number\n> "));
    }

    #[test]
    fn arrays_nested_objects_and_other_schemas_take_json() {
        let schema = json!({"type": "object", "properties": {
            "tags": {"type": "array"}, "where": {"type": "object"}}});
        let mut io = Script::new(&["[1, 2", r#"["a", "b"]"#, r#"{"x": 1}"#, "", "y"]);
        let built = guided(&schema, &mut io).unwrap();
        assert_eq!(
            built.value.as_deref(),
            Some(r#"{"tags":["a","b"],"where":{"x":1}}"#)
        );
        assert!(io.asked.contains("not valid here: type JSON"));

        let mut io = Script::new(&["\"plain\"", "", "y"]);
        let built = guided(&json!({"type": "string"}), &mut io).unwrap();
        assert_eq!(built.value.as_deref(), Some("\"plain\""));
        // Nothing typed: no value, so the comment is asked until given.
        let mut io = Script::new(&["", "", "just a comment", "y"]);
        let built = guided(&json!({"type": "string"}), &mut io).unwrap();
        assert_eq!(
            built,
            Built {
                value: None,
                comment: "just a comment".into()
            }
        );
    }

    /// A string keeps its spaces, as in page.html: only the empty line is
    /// an absence (#65).
    #[test]
    fn a_string_keeps_its_spaces() {
        let schema = |required: bool| {
            json!({"type": "object", "properties": {"s": {"type": "string"}},
                   "required": if required { json!(["s"]) } else { json!([]) }})
        };
        let mut io = Script::new(&["  abc  ", "", "y"]);
        let built = guided(&schema(false), &mut io).unwrap();
        assert_eq!(built.value.as_deref(), Some(r#"{"s":"  abc  "}"#));

        // Only spaces, on a required field: the spaces, not asked again.
        let mut io = Script::new(&["   ", "", "y"]);
        let built = guided(&schema(true), &mut io).unwrap();
        assert_eq!(built.value.as_deref(), Some(r#"{"s":"   "}"#));
        assert!(!io.asked.contains("required"), "{}", io.asked);

        // An empty line, on an optional field: absent.
        let mut io = Script::new(&["", "a comment", "y"]);
        let built = guided(&schema(false), &mut io).unwrap();
        assert_eq!(
            built,
            Built {
                value: None,
                comment: "a comment".into()
            }
        );
    }

    #[test]
    fn nothing_is_never_offered() {
        let mut io = Script::new(&["", "", "", "", "", "", "", "ok", "y"]);
        let built = guided(
            &json!({"type": "object", "properties": {"a": {"type": "string"}}}),
            &mut io,
        );
        assert_eq!(
            built,
            Ok(Built {
                value: None,
                comment: "ok".into()
            })
        );
        assert!(io.asked.contains("a comment is needed"), "{}", io.asked);
        // Asked again until a comment comes, never `send?` on nothing.
        assert_eq!(io.asked.matches("required").count(), 6, "{}", io.asked);
    }

    #[test]
    fn ctrl_d_at_any_step_and_no_abandon() {
        // Ctrl-D after each number of lines: never an answer.
        let lines = ["1", "y", "12", "0.5", "", "ok"];
        for n in 0..=lines.len() {
            let mut io = Script::new(&lines[..n]);
            assert_eq!(guided(&flat(), &mut io), Err(Abandoned), "after {n} lines");
        }
        let mut io = Script::new(&["1", "", "3", "", "", "", "n"]);
        assert_eq!(guided(&flat(), &mut io), Err(Abandoned));
    }

    /// `n` at `send?` abandons at once: nothing is asked after it.
    #[test]
    fn no_at_send_abandons() {
        let mut io = Script::new(&["1", "", "3", "", "", "", "n", "y"]);
        assert_eq!(guided(&flat(), &mut io), Err(Abandoned));
        assert_eq!(io.lines, ["y"], "{}", io.asked);
    }

    /// Only an object is a form: properties alone are not enough.
    #[test]
    fn a_schema_of_another_type_takes_json() {
        let schema = json!({"type": "array", "properties": {"a": {"type": "string"}}});
        let mut io = Script::new(&["[1]", "", "y"]);
        let built = guided(&schema, &mut io).unwrap();
        assert_eq!(built.value.as_deref(), Some("[1]"));
        assert!(io.asked.starts_with("answer (JSON, Enter to skip)\n> "));
    }

    /// A boolean takes `n`; a number ignores the spaces around it, and
    /// takes a number only; each wrong input says what is expected.
    #[test]
    fn booleans_and_numbers_are_asked_until_valid() {
        let schema = json!({"type": "object", "properties": {
            "bold": {"type": "boolean"}, "size": {"type": "integer"},
            "ratio": {"type": "number"}}});
        let lines = ["x", "n", " 12 ", "true", ".5", "", "y"];
        let mut io = Script::new(&lines);
        let built = guided(&schema, &mut io).unwrap();
        assert_eq!(
            built.value.as_deref(),
            Some(r#"{"bold":false,"size":12,"ratio":0.5}"#)
        );
        assert!(io.asked.contains("not valid here: type y or n\n> "));
        assert!(io.asked.contains("not valid here: type a number\n> "));
    }

    #[test]
    fn the_schema_is_escaped() {
        let schema = json!({"title": "t\u{1b}]52;c;x\u{7}", "type": "object",
            "properties": {"a\u{9b}": {"enum": ["\u{202e}z"]}}});
        let mut io = Script::new(&["1", "", "y"]);
        guided(&schema, &mut io).unwrap();
        assert!(io.asked.contains(r"t\u{1b}]52;c;x\u{7}"), "{}", io.asked);
        assert!(io.asked.contains(r"a\u{9b}") && io.asked.contains(r"1) \u{202e}z"));
        assert!(!io.asked.contains('\u{1b}') && !io.asked.contains('\u{9b}'));
    }
}
