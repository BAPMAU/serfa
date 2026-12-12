//! Schema validator adapter: the `jsonschema` crate, built without its file
//! and network resolvers: a `$ref` or `$schema` outside the schema itself
//! is refused. The draft follows the schema's `$schema`, else 2020-12, set
//! here rather than left to the crate: an upgrade of the crate does not
//! change what a schema means. `format` is always checked (Baptou's choice):
//! an agent who writes `format: email` expects it checked.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::sync::LazyLock;

use jsonschema::error::ValidationErrorKind;
use serde_json::Value;
use serfa_core::{Json, SchemaError, SchemaValidator};

pub struct JsonSchema;

const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

/// The 2020-12 meta-schema, closed: a keyword it does not know is refused,
/// at any depth (`$dynamicAnchor` brings every subschema back here). Keys
/// in `x-` are left to the agent (Baptou's choice). Built from constants:
/// it cannot fail but by a bug of serfa, which the test below catches.
static STRICT: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    #[allow(
        clippy::expect_used,
        reason = "built from constants; the_strict_meta_schema_compiles forces it in tests"
    )]
    let strict = jsonschema::options()
        .build(&serde_json::json!({
            "$schema": DRAFT_2020_12,
            "$id": "https://serfa.invalid/strict",
            "$dynamicAnchor": "meta",
            "$ref": DRAFT_2020_12,
            "patternProperties": {"^x-": true},
            "unevaluatedProperties": false
        }))
        .expect("the strict meta-schema compiles");
    strict
});

/// Every keyword of 2020-12, from the meta-schemas the crate embeds: such a
/// name is never unknown. A subschema that fails keeps no annotation (the
/// spec; jsonschema since 0.62), so [`STRICT`] also names the keywords
/// beside an error, or above one.
static KEYWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    use referencing::meta::*;
    [
        &*DRAFT202012,
        &*DRAFT202012_CORE,
        &*DRAFT202012_APPLICATOR,
        &*DRAFT202012_UNEVALUATED,
        &*DRAFT202012_VALIDATION,
        &*DRAFT202012_META_DATA,
        &*DRAFT202012_FORMAT_ANNOTATION,
        &*DRAFT202012_CONTENT,
    ]
    .into_iter()
    .filter_map(|meta| meta.get("properties").and_then(Value::as_object))
    .flat_map(|keywords| keywords.keys().map(String::as_str))
    .collect()
});

/// The most errors a verdict or a refusal lists.
const MAX_ERRORS: usize = 100;

/// The most subschemas checking one value may go through, `$ref`s inlined.
pub(crate) const MAX_SCHEMA_COST: u64 = 100_000;

fn outside(reference: &str) -> String {
    format!(
        "$ref {reference:?} names nothing in the schema: a reference stays inside it, \
         or names a meta-schema of JSON Schema"
    )
}

fn too_costly() -> String {
    format!(
        "too costly to check: its $refs expand to more than {MAX_SCHEMA_COST} subschemas \
         (a subschema referenced twice from one place counts twice)"
    )
}

/// How many subschemas checking one value may go through, each reference
/// inlined: `allOf: [{$ref: x}, {$ref: x}]` counts `x` twice, and a chain
/// of them doubles at each link. Every reference keyword is followed
/// (`$ref`, `$dynamicRef`, `$recursiveRef`), to every target the schema
/// names: a JSON Pointer, an `$anchor` or `$dynamicAnchor`, an `$id`. A
/// cycle counts once: its recursion follows the value, bounded by the
/// depth rule. A reference this cannot resolve, or a walk deeper than
/// [`MAX_COST_DEPTH`], counts as too costly: the bound must not have a way
/// around it. Only the meta-schemas embedded in the binary are trusted, at
/// a fixed cost. The values of `const`, `enum`, `default` and `examples`
/// are data, not schemas.
///
/// `Err` names the first reference it cannot resolve: the schema reaches
/// outside itself, which the crate refuses too, but only once its
/// compilation, unbounded, is over.
pub(crate) fn cost(root: &Value) -> Result<u64, String> {
    let mut names = HashMap::new();
    collect_names(root, &mut String::new(), &mut names);
    let mut seen = Refs {
        root,
        names,
        done: HashMap::new(),
        open: HashSet::new(),
        unresolved: None,
    };
    let total = walk(root, &mut seen, 0);
    match seen.unresolved {
        Some(reference) => Err(reference),
        None => Ok(total),
    }
}

/// How deep `cost` follows subschemas and references before it gives up.
const MAX_COST_DEPTH: usize = 512;

/// What a reference to a meta-schema of JSON Schema costs: they are
/// embedded, and checking against one is bounded.
const META_SCHEMA_COST: u64 = 1_000;

struct Refs<'a> {
    root: &'a Value,
    /// `$anchor`, `$dynamicAnchor` and `$id` values, to their JSON Pointer.
    names: HashMap<String, String>,
    done: HashMap<String, u64>,
    open: HashSet<String>,
    /// The first reference that names nothing in the schema.
    unresolved: Option<String>,
}

fn collect_names(node: &Value, at: &mut String, names: &mut HashMap<String, String>) {
    match node {
        Value::Object(members) => {
            for key in ["$anchor", "$dynamicAnchor", "$id"] {
                if let Some(name) = members.get(key).and_then(Value::as_str) {
                    let name = if key == "$id" {
                        name.trim_end_matches('#')
                    } else {
                        name
                    };
                    names.insert(name.to_owned(), at.clone());
                }
            }
            for (key, value) in members {
                let len = at.len();
                at.push('/');
                at.push_str(&key.replace('~', "~0").replace('/', "~1"));
                collect_names(value, at, names);
                at.truncate(len);
            }
        }
        Value::Array(items) => {
            for (n, item) in items.iter().enumerate() {
                let len = at.len();
                at.push_str(&format!("/{n}"));
                collect_names(item, at, names);
                at.truncate(len);
            }
        }
        _ => {}
    }
}

fn walk(node: &Value, seen: &mut Refs, depth: usize) -> u64 {
    if depth > MAX_COST_DEPTH {
        return u64::MAX;
    }
    let deeper = depth.saturating_add(1);
    match node {
        Value::Object(members) => members.iter().fold(1u64, |total, (key, value)| {
            let more = match key.as_str() {
                "$ref" | "$dynamicRef" => {
                    value.as_str().map_or(u64::MAX, |r| follow(r, seen, deeper))
                }
                "$recursiveRef" => follow("#", seen, deeper),
                "const" | "enum" | "default" | "examples" => 1,
                _ => walk(value, seen, deeper),
            };
            total.saturating_add(more)
        }),
        Value::Array(items) => items.iter().fold(0u64, |total, item| {
            total.saturating_add(walk(item, seen, deeper))
        }),
        _ => 0,
    }
}

fn follow(reference: &str, seen: &mut Refs, depth: usize) -> u64 {
    let root = seen.root;
    let pointer = target(reference, seen);
    let Some((pointer, target)) = pointer.and_then(|p| root.pointer(&p).map(|t| (p, t))) else {
        if is_meta_schema(reference) {
            return META_SCHEMA_COST;
        }
        seen.unresolved.get_or_insert_with(|| reference.to_owned());
        return u64::MAX;
    };
    if let Some(cost) = seen.done.get(&pointer) {
        return *cost;
    }
    if !seen.open.insert(pointer.clone()) {
        return 1;
    }
    let cost = walk(target, seen, depth);
    seen.open.remove(&pointer);
    seen.done.insert(pointer, cost);
    cost
}

/// The JSON Pointer a reference names in the schema, if it names one there.
fn target(reference: &str, seen: &Refs) -> Option<String> {
    let (base, fragment) = reference.split_once('#').unwrap_or((reference, ""));
    let decoded = percent_encoding::percent_decode_str(fragment)
        .decode_utf8()
        .ok()?;
    let start = if base.is_empty() {
        String::new()
    } else {
        seen.names.get(base.trim_end_matches('#'))?.clone()
    };
    if decoded.is_empty() || decoded.starts_with('/') {
        Some(format!("{start}{decoded}"))
    } else {
        // An anchor, looked up in the whole schema: anchors are few, and a
        // false match only counts a subschema that exists.
        seen.names.get(decoded.as_ref()).cloned()
    }
}

/// A meta-schema of JSON Schema, which the crate embeds.
fn is_meta_schema(reference: &str) -> bool {
    let uri = reference
        .strip_prefix("https://")
        .or_else(|| reference.strip_prefix("http://"))
        .unwrap_or_default();
    uri.starts_with("json-schema.org/")
}

/// `$schema` names 2020-12: http or https, with or without the empty
/// fragment, as the crate reads it.
fn is_2020_12(uri: &str) -> bool {
    let uri = uri.trim_end_matches('#');
    uri.strip_prefix("https:")
        .or_else(|| uri.strip_prefix("http:"))
        == DRAFT_2020_12.strip_prefix("https:")
}

impl SchemaValidator for JsonSchema {
    /// The errors point into the schema (`""` for its root).
    fn check_schema(&self, schema: &Json) -> Result<(), Vec<SchemaError>> {
        let whole = |message: String| {
            vec![SchemaError {
                path: String::new(),
                message,
            }]
        };
        let value: Value = serde_json::from_str(&schema.0).map_err(|e| whole(e.to_string()))?;
        if value == Value::Bool(false) {
            return Err(whole(
                "false accepts no answer: use true or {} to accept any".into(),
            ));
        }
        // The cost first: the crate's compilation of a costly schema takes
        // gigabytes before any bound of serfa could stop it.
        match cost(&value) {
            Ok(n) if n > MAX_SCHEMA_COST => return Err(whole(too_costly())),
            Ok(_) => {}
            Err(reference) => return Err(whole(outside(&reference))),
        }
        let declared = value.get("$schema").and_then(Value::as_str);
        // 2020-12 then, by the strict meta-schema: every error, an unknown
        // keyword or a wrong value, keeps its path.
        if declared.is_none_or(is_2020_12) {
            strict(&value)?;
        }
        build(&value).map_err(|e| {
            vec![SchemaError {
                path: e.instance_path().to_string(),
                message: e.to_string(),
            }]
        })?;
        Ok(())
    }

    /// A schema that no longer compiles here, or costs too much, gives a
    /// verdict rather than a failure: the answer is kept, `valid: false`,
    /// with why it was not checked.
    fn validate(&self, schema: &Json, instance: &Json) -> Result<Vec<SchemaError>, String> {
        let unchecked = |why: String| {
            Ok(vec![SchemaError {
                path: String::new(),
                message: format!("not checked: {why}"),
            }])
        };
        let parsed: Value = serde_json::from_str(&schema.0).map_err(|e| e.to_string())?;
        match cost(&parsed) {
            Ok(n) if n > MAX_SCHEMA_COST => return unchecked(too_costly()),
            Ok(_) => {}
            Err(reference) => {
                let why = outside(&reference);
                return unchecked(format!("the question's schema no longer compiles: {why}"));
            }
        }
        let validator = match build(&parsed) {
            Ok(v) => v,
            Err(e) => return unchecked(format!("the question's schema no longer compiles: {e}")),
        };
        let instance: Value = serde_json::from_str(&instance.0).map_err(|e| e.to_string())?;
        Ok(validator
            .iter_errors(&instance)
            .take(MAX_ERRORS)
            .map(|e| SchemaError {
                path: e.instance_path().to_string(),
                message: match e.kind() {
                    ValidationErrorKind::BacktrackLimitExceeded { .. } => {
                        "pattern too costly to check on this value (backtracking limit): counted as not matching".into()
                    }
                    _ => e.to_string(),
                },
            })
            .collect())
    }
}

fn build(schema: &Value) -> Result<jsonschema::Validator, jsonschema::ValidationError<'static>> {
    let mut options = jsonschema::options().should_validate_formats(true);
    if schema.get("$schema").is_none() {
        options = options.with_draft(jsonschema::Draft::Draft202012);
    }
    options.build(schema)
}

/// The schema against [`STRICT`]: unknown keywords, by name, and any other
/// error of the meta-schema, each with its path.
fn strict(schema: &Value) -> Result<(), Vec<SchemaError>> {
    let errors: Vec<SchemaError> = STRICT
        .iter_errors(schema)
        .flat_map(|e| match e.kind() {
            ValidationErrorKind::UnevaluatedProperties { unexpected } => {
                let at = e.instance_path().to_string();
                unexpected
                    .iter()
                    .filter(|name| !KEYWORDS.contains(name.as_str()))
                    .map(|name| SchemaError {
                        path: format!("{at}/{}", name.replace('~', "~0").replace('/', "~1")),
                        message: "unknown keyword (an agent's own key starts with x-)".into(),
                    })
                    .collect::<Vec<_>>()
            }
            _ => vec![SchemaError {
                path: e.instance_path().to_string(),
                message: e.to_string(),
            }],
        })
        .collect();
    // A parent whose subschema fails counts its keyword (`properties`) as
    // unevaluated too: keep only the deepest errors, the real ones. Sorted,
    // a path's descendants follow it: one look each.
    let prefixes: BTreeSet<String> = errors.iter().map(|e| format!("{}/", e.path)).collect();
    let deepest: Vec<SchemaError> = errors
        .into_iter()
        .filter(|e| {
            let own = format!("{}/", e.path);
            !prefixes
                .range::<String, _>((Bound::Excluded(&own), Bound::Unbounded))
                .next()
                .is_some_and(|next| next.starts_with(&own))
        })
        .take(MAX_ERRORS)
        .collect();
    if deepest.is_empty() {
        Ok(())
    } else {
        Err(deepest)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_strict_meta_schema_compiles() {
        std::sync::LazyLock::force(&super::STRICT);
    }

    #[test]
    fn a_keyword_beside_an_error_is_not_unknown() {
        use serfa_core::{Json, SchemaValidator};
        // One keyword of each vocabulary beside the error, an unknown one below.
        let schema = Json(
            r#"{"type": "strng", "$comment": "core", "allOf": [{}], "unevaluatedProperties": true,
                "minimum": 1, "title": "t", "format": "email", "contentMediaType": "text/plain",
                "dependencies": {}, "properties": {"a": {"minSize": 1}}}"#
                .into(),
        );
        let errors = super::JsonSchema.check_schema(&schema).unwrap_err();
        let mut paths: Vec<&str> = errors.iter().map(|e| e.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["/properties/a/minSize", "/type"], "{errors:?}");
    }

    #[test]
    fn every_spelling_of_2020_12_is_2020_12() {
        for uri in [
            "https://json-schema.org/draft/2020-12/schema",
            "https://json-schema.org/draft/2020-12/schema#",
            "http://json-schema.org/draft/2020-12/schema",
            "http://json-schema.org/draft/2020-12/schema#",
        ] {
            assert!(super::is_2020_12(uri), "{uri}");
        }
        assert!(!super::is_2020_12(
            "http://json-schema.org/draft-07/schema#"
        ));
    }

    fn check(schema: &serde_json::Value) -> Result<(), Vec<serfa_core::SchemaError>> {
        use serfa_core::SchemaValidator;
        super::JsonSchema.check_schema(&serfa_core::Json(schema.to_string()))
    }

    fn verdict(schema: &serde_json::Value, answer: &str) -> Vec<serfa_core::SchemaError> {
        use serfa_core::{Json, SchemaValidator};
        let schema = Json(schema.to_string());
        super::JsonSchema
            .validate(&schema, &Json(answer.into()))
            .unwrap()
    }

    /// Contract v3: checking a value goes through 100 000 subschemas at
    /// most, that many included. Past it, a question is refused; a stored
    /// one (from before the bound) gets its answers "not checked".
    #[test]
    fn the_cost_bound_is_100_000_subschemas() {
        // The root and n - 1 empty subschemas.
        let costing = |n: usize| serde_json::json!({"anyOf": vec![serde_json::json!({}); n - 1]});
        let (at, past) = (costing(100_000), costing(100_001));
        assert_eq!(check(&at), Ok(()));
        let refused = check(&past).unwrap_err();
        assert!(refused[0].message.contains("too costly"), "{refused:?}");
        assert_eq!(verdict(&at, "1"), []);
        let unchecked = verdict(&past, "1");
        assert!(
            unchecked[0].message.starts_with("not checked: too costly"),
            "{unchecked:?}"
        );
    }

    /// Contract v3: the walk stops 512 levels below the root, followed
    /// references included. JSON nests 128 levels at most: seven `$ref`s,
    /// each to a target 73 levels deep, bring `last` to level 512.
    #[test]
    fn the_cost_walk_stops_512_levels_down() {
        let chain = |last: serde_json::Value| {
            let mut defs = serde_json::Map::new();
            for n in 0..7 {
                let mut link = serde_json::json!({"$ref": format!("#/$defs/d{}", n + 1)});
                for _ in 0..72 {
                    link = serde_json::json!({"not": link});
                }
                defs.insert(format!("d{n}"), link);
            }
            defs.insert("d7".into(), last);
            serde_json::json!({"$ref": "#/$defs/d0", "$defs": defs})
        };
        let (deep, deeper) = (
            chain(serde_json::json!({})),
            chain(serde_json::json!({"not": {}})),
        );
        // In a debug build, the crate's compilation of 512 levels needs more
        // than the 2 MiB of a test thread; serfa's release build fits in it
        // (measured past 4 000 levels).
        let (send, checked) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || send.send((check(&deep), check(&deeper))).unwrap())
            .unwrap();
        // Bounded: without the cost check, the compilation does not end.
        let (deep, deeper) = checked
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(deep, Ok(()));
        let refused = deeper.unwrap_err();
        assert!(refused[0].message.contains("too costly"), "{refused:?}");
    }

    /// A `$recursiveRef` repeats the schema it names, as a `$ref` does: its
    /// target counts again.
    #[test]
    fn a_recursive_ref_counts_its_target() {
        // 60 000 subschemas, counted twice: past the bound.
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2019-09/schema",
            "anyOf": vec![serde_json::json!({}); 60_000],
            "properties": {"a": {"$recursiveRef": "#"}}
        });
        let refused = check(&schema).unwrap_err();
        assert!(refused[0].message.contains("too costly"), "{refused:?}");
    }

    /// The values of `const`, `enum`, `default` and `examples` are data: a
    /// `$ref` there is no reference.
    #[test]
    fn data_holds_no_reference() {
        let data = serde_json::json!({"$ref": "#/nowhere"});
        for (keyword, value) in [
            ("const", data.clone()),
            ("enum", serde_json::json!([data])),
            ("default", data.clone()),
            ("examples", serde_json::json!([data])),
        ] {
            assert_eq!(
                check(&serde_json::json!({keyword: value})),
                Ok(()),
                "{keyword}"
            );
        }
    }

    /// A reference reaches a name wherever the schema declares it: an
    /// `$anchor` inside an array, an `$id` written with its empty fragment.
    #[test]
    fn a_reference_reaches_every_declared_name() {
        for schema in [
            serde_json::json!({
                "prefixItems": [{"$anchor": "s", "type": "string"}],
                "properties": {"a": {"$ref": "#s"}}
            }),
            serde_json::json!({
                "$id": "https://example.com/s.json#",
                "$defs": {"s": {"type": "string"}},
                "properties": {"a": {"$ref": "https://example.com/s.json#/$defs/s"}}
            }),
        ] {
            assert_eq!(check(&schema), Ok(()), "{schema}");
            let errors = verdict(&schema, r#"{"a": 1}"#);
            assert_eq!(errors.len(), 1, "{schema}: {errors:?}");
            assert_eq!(errors[0].path, "/a", "{schema}");
        }
    }
}
