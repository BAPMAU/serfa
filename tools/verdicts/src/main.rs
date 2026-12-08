//! The verdicts bench: serfa's adapter under the jsonschema of `old/` and
//! that of `new/`, on every case of the test files below the directories
//! given (the JSON-Schema-Test-Suite format), under each draft: a question
//! may hold any schema, whatever the suite's `compatibility`. It prints
//! each verdict that changes: a schema serfa now accepts or refuses, an
//! answer now valid or invalid. Answers count only where `old` accepts the
//! schema: elsewhere no question exists.

use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::Value;
use serfa_core::{Json, SchemaError, SchemaValidator};

/// The drafts serfa reads, and the `$schema` each schema gets, in place of
/// its own. 2020-12 goes without one: serfa's default, with its strict
/// meta-schema.
const DRAFTS: [(&str, Option<&str>); 5] = [
    ("2020-12", None),
    (
        "2019-09",
        Some("https://json-schema.org/draft/2019-09/schema"),
    ),
    ("draft-07", Some("http://json-schema.org/draft-07/schema#")),
    ("draft-06", Some("http://json-schema.org/draft-06/schema#")),
    ("draft-04", Some("http://json-schema.org/draft-04/schema#")),
];

fn main() -> Result<(), Box<dyn Error>> {
    let mut files = Vec::new();
    for dir in std::env::args_os().skip(1).map(PathBuf::from) {
        let mut found = Vec::new();
        collect(&dir, &mut found)?;
        found.sort();
        for file in found {
            let cases: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
            let name = file.strip_prefix(&dir)?.display().to_string();
            files.push((name, cases));
        }
    }
    let (mut schemas, mut answers, mut changes) = (0u32, 0u32, 0u32);
    for (draft, uri) in DRAFTS {
        for (file, cases) in &files {
            for case in cases["tests"].as_array().into_iter().flatten() {
                let schema = match (&case["schema"], uri) {
                    (schema, None) => schema.clone(),
                    (Value::Object(members), Some(uri)) => {
                        let mut members = members.clone();
                        members.insert("$schema".into(), Value::from(uri));
                        Value::Object(members)
                    }
                    // A boolean schema has no `$schema`: 2020-12 covers it.
                    _ => continue,
                };
                let schema = Json(schema.to_string());
                let about = case["description"].as_str().unwrap_or_default();
                schemas += 1;
                let before = old::JsonSchema.check_schema(&schema).is_ok();
                let after = new::JsonSchema.check_schema(&schema).is_ok();
                if before != after {
                    changes += 1;
                    let (before, after) = (accepted(before), accepted(after));
                    println!("{draft}  {file}  {about:?}: schema {before} → {after}");
                }
                if !before {
                    continue;
                }
                for test in case["tests"].as_array().into_iter().flatten() {
                    let answer = Json(test["data"].to_string());
                    answers += 1;
                    let before = valid(old::JsonSchema.validate(&schema, &answer));
                    let after = valid(new::JsonSchema.validate(&schema, &answer));
                    if before != after {
                        changes += 1;
                        let test = test["description"].as_str().unwrap_or_default();
                        println!("{draft}  {file}  {about:?} / {test:?}: {before} → {after}");
                    }
                }
            }
        }
    }
    println!("{schemas} schemas, {answers} answers: {changes} verdicts change");
    Ok(())
}

fn accepted(accepted: bool) -> &'static str {
    if accepted { "accepted" } else { "refused" }
}

fn valid(verdict: Result<Vec<SchemaError>, String>) -> &'static str {
    match verdict {
        Ok(errors) if errors.is_empty() => "valid",
        Ok(_) => "invalid",
        Err(_) => "error",
    }
}

/// The `.json` files below `dir`.
fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "json") {
            files.push(path);
        }
    }
    Ok(())
}
