//! Schema validator adapter: the `jsonschema` crate, built without its file
//! and network resolvers: a `$ref` or `$schema` outside the schema itself
//! is refused. The draft follows the schema's `$schema`, else 2020-12, set
//! here rather than left to the crate: an upgrade of the crate does not
//! change what a schema means. `format` is always checked (Baptou's choice):
//! an agent who writes `format: email` expects it checked.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::sync::LazyLock;

use jsonschema::error::{ValidationError, ValidationErrorKind};
use referencing::{Draft, Registry, Resolver, SPECIFICATIONS};
use serde_json::Value;
use serfa_core::{Json, SchemaError, SchemaValidator};

use crate::bounds::{CUT, ErrorList, MAX_ERROR_TEXT, start_of};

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
/// of them doubles at each link. A cycle counts once: its recursion follows
/// the value, bounded by the depth rule. A walk deeper than
/// [`MAX_COST_DEPTH`] counts as too costly: the bound must not have a way
/// around it. Only the meta-schemas embedded in the binary are trusted, at
/// a fixed cost.
///
/// The crate resolves the references, and says which keywords the draft has.
/// The keys under `properties`, `$defs` and the like ([`NAMED`]) are names,
/// never keywords. The values of `const`, `enum`, `default` and `examples`,
/// and of a keyword the draft does not have, are data, not schemas.
///
/// With it, why the first reference to nothing is one, if there is any. It
/// counts for nothing: the crate stops there, if it ever gets there. A new
/// schema is refused for it, a stored one is left to the crate.
///
/// `Err` says why no reference resolves: the crate refuses the schema too.
pub(crate) fn cost(root: &Value) -> Result<(u64, Option<String>), String> {
    with_refs(root, |refs, cost| (cost, refs.dangling()))
}

/// How deep `cost` follows subschemas and references before it gives up.
const MAX_COST_DEPTH: usize = 512;

/// What a reference to a meta-schema of JSON Schema costs: they are
/// embedded, and checking against one is bounded.
const META_SCHEMA_COST: u64 = 1_000;

/// The keywords whose value maps names to schemas, or to lists of names.
const NAMED: [&str; 7] = [
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
    "dependentRequired",
    "dependencies",
];

/// The URI of a schema without an `$id`, as the crate has it.
const DEFAULT_BASE: &str = "json-schema:///";

/// Gives `read` the references of `root`, resolved, and the cost of `root`.
fn with_refs<T>(root: &Value, read: impl FnOnce(&Refs, u64) -> T) -> Result<T, String> {
    let draft = Draft::default().detect(root);
    let resource = draft.create_resource_ref(root);
    let why = |e| match e {
        referencing::Error::Unretrievable { uri, .. } => outside(&uri),
        e => e.to_string(),
    };
    let base = referencing::uri::from_str(resource.id().unwrap_or(DEFAULT_BASE)).map_err(why)?;
    let registry = Registry::new()
        .draft(draft)
        .add(base.as_str(), resource)
        .and_then(|schemas| schemas.prepare())
        .map_err(why)?;
    let root = Place {
        node: root,
        draft,
        resolver: registry.resolver(base),
    };
    let mut refs = Refs {
        dynamic: HashMap::new(),
        targets: HashMap::new(),
        done: HashMap::new(),
        named: HashMap::new(),
        open: HashSet::new(),
        unresolved: None,
    };
    refs.declare(&root);
    let cost = refs.walk(&root, false, 0);
    Ok(read(&refs, cost))
}

/// A node of a schema, and what its references resolve against.
#[derive(Clone)]
struct Place<'r> {
    node: &'r Value,
    draft: Draft,
    resolver: Resolver<'r>,
}

impl<'r> Place<'r> {
    /// A schema under this one: its `$schema` and its `$id` take effect.
    fn schema(&self, node: &'r Value) -> Self {
        let draft = self.draft.detect(node);
        let below = self
            .resolver
            .in_subresource(draft.create_resource_ref(node));
        Self {
            node,
            draft,
            // An `$id` that is no URI: the registry refused it already.
            resolver: below.unwrap_or_else(|_| self.resolver.clone()),
        }
    }

    /// What a keyword of [`NAMED`] holds: no schema itself.
    fn names(&self, node: &'r Value) -> Self {
        Self {
            node,
            draft: self.draft,
            resolver: self.resolver.clone(),
        }
    }
}

/// Where a reference leads.
#[derive(Clone, Copy)]
enum Target<'r> {
    Schema(&'r Value),
    /// Any schema with this `$dynamicAnchor`: which one depends on the way
    /// taken to the reference.
    Dynamic(&'r str),
    /// A meta-schema of JSON Schema, which the crate embeds.
    Bundled,
}

struct Refs<'r> {
    /// The schemas with a `$dynamicAnchor`, by its name; those with a
    /// `$recursiveAnchor`, by [`RECURSIVE`].
    dynamic: HashMap<&'r str, Vec<Place<'r>>>,
    /// Where each reference met leads, by the address of its value. One that
    /// is not there belongs to another draft, or names nothing: it does
    /// nothing.
    targets: HashMap<*const Value, Target<'r>>,
    /// The cost of each target, by its address.
    done: HashMap<*const Value, u64>,
    /// The cost of each [`Target::Dynamic`].
    named: HashMap<&'r str, u64>,
    open: HashSet<*const Value>,
    /// The first reference that names nothing in the schema.
    unresolved: Option<String>,
}

/// Stands for `$recursiveAnchor`, which has no name.
const RECURSIVE: &str = "";

/// The name a `$dynamicRef` or a `$recursiveRef` to `node` looks for on its
/// way, if it does.
fn dynamic_name<'r>(keyword: &str, node: &'r Value) -> Option<&'r str> {
    match keyword {
        "$dynamicRef" => node.get("$dynamicAnchor").and_then(Value::as_str),
        "$recursiveRef" => {
            (node.get("$recursiveAnchor") == Some(&Value::Bool(true))).then_some(RECURSIVE)
        }
        _ => None,
    }
}

impl<'r> Refs<'r> {
    /// Why the first reference to nothing is one, if there is any.
    fn dangling(&self) -> Option<String> {
        self.unresolved.as_deref().map(outside)
    }

    /// Finds the dynamic anchors of `at` and of the schemas under it.
    fn declare(&mut self, at: &Place<'r>) {
        for keyword in ["$dynamicRef", "$recursiveRef"] {
            if let Some(name) = dynamic_name(keyword, at.node) {
                self.dynamic.entry(name).or_default().push(at.clone());
            }
        }
        for child in at.draft.subresources_of(at.node) {
            self.declare(&at.schema(child));
        }
    }

    /// The cost of `at`, a schema, or the value of a keyword of [`NAMED`].
    fn walk(&mut self, at: &Place<'r>, names: bool, depth: usize) -> u64 {
        if depth > MAX_COST_DEPTH {
            return u64::MAX;
        }
        let deeper = depth.saturating_add(1);
        match at.node {
            Value::Object(members) => members.iter().fold(1u64, |total, (key, value)| {
                let more = match key.as_str() {
                    _ if names => self.walk(&at.schema(value), false, deeper),
                    "const" | "enum" | "default" | "examples" => 1,
                    unknown if !at.draft.is_known_keyword(unknown) => 0,
                    "$ref" | "$dynamicRef" | "$recursiveRef" => self.follow(key, value, at, deeper),
                    named if NAMED.contains(&named) => self.walk(&at.names(value), true, deeper),
                    _ => self.walk(&at.schema(value), false, deeper),
                };
                total.saturating_add(more)
            }),
            Value::Array(items) => items.iter().fold(0u64, |total, item| {
                total.saturating_add(self.walk(&at.schema(item), false, deeper))
            }),
            _ => 0,
        }
    }

    /// The cost of what a reference leads to: `says` is the value of its
    /// `keyword`, in the schema `at`.
    fn follow(&mut self, keyword: &str, says: &'r Value, at: &Place<'r>, depth: usize) -> u64 {
        let reference = match keyword {
            "$recursiveRef" => "#",
            _ => match says.as_str() {
                Some(reference) => reference,
                None => return u64::MAX,
            },
        };
        let Ok(found) = at.resolver.lookup(reference) else {
            self.unresolved.get_or_insert_with(|| reference.to_owned());
            return 0;
        };
        let (node, resolver, draft) = found.into_inner();
        let name = dynamic_name(keyword, node).filter(|name| self.dynamic.contains_key(name));
        let (target, cost) = if is_bundled(node, &resolver, reference, at) {
            (Target::Bundled, META_SCHEMA_COST)
        } else if let Some(name) = name {
            (Target::Dynamic(name), self.enter_any(name, depth))
        } else {
            let place = Place {
                node,
                draft,
                resolver,
            };
            (Target::Schema(node), self.enter(&place, depth))
        };
        self.targets.insert(address(says), target);
        cost
    }

    fn enter(&mut self, target: &Place<'r>, depth: usize) -> u64 {
        let at = address(target.node);
        if let Some(cost) = self.done.get(&at) {
            return *cost;
        }
        if !self.open.insert(at) {
            return 1;
        }
        let cost = self.walk(target, false, depth);
        self.open.remove(&at);
        self.done.insert(at, cost);
        cost
    }

    /// The highest cost among the schemas that have the dynamic anchor `name`.
    fn enter_any(&mut self, name: &'r str, depth: usize) -> u64 {
        if let Some(cost) = self.named.get(name) {
            return *cost;
        }
        // Met again on the way, it is a cycle, as in `enter`.
        self.named.insert(name, 1);
        let same = self.dynamic.get(name).cloned().unwrap_or_default();
        let costs = same.iter().map(|place| self.enter(place, depth));
        let cost = costs.max().unwrap_or(1);
        self.named.insert(name, cost);
        cost
    }
}

fn address(node: &Value) -> *const Value {
    std::ptr::from_ref(node)
}

/// Whether `node`, to which `reference` leads from `at`, belongs to a
/// meta-schema of JSON Schema that the crate embeds. `lands` is based at the
/// `$id` it has there: read first, it spares a second lookup to the others.
fn is_bundled(node: &Value, lands: &Resolver, reference: &str, at: &Place) -> bool {
    let id = lands.base_uri();
    let site = ["https://json-schema.org/", "http://json-schema.org/"];
    site.iter().any(|site| id.as_str().starts_with(site))
        && SPECIFICATIONS
            .resolver(at.resolver.base_uri().as_ref().clone())
            .lookup(reference)
            .is_ok_and(|embedded| std::ptr::eq(embedded.contents(), node))
}

/// The most memory the crate may take to list the errors of one value. It
/// builds them all before it gives the first, each with its whole path: what
/// serfa keeps of them bounds nothing there. Past it, serfa asks the crate
/// for the verdict alone, which builds no error.
const MAX_LISTING: u64 = 64 << 20;

/// What the crate takes for one error, beside the texts it copies.
const ERROR_BYTES: u64 = 512;

/// What the crate takes for one JSON value it copies, beside its texts.
const VALUE_BYTES: u64 = 128;

/// How many errors a meta-schema of JSON Schema gives for one value, at
/// most: one for its type from each of its eight parts.
const META_ERRORS: u64 = 8;

/// Whether the crate can list every error `value` may have against `root`
/// within [`MAX_LISTING`]. An estimate from above, that counts each keyword
/// that meets a value as an error. It takes no longer than its budget: each
/// step spends some, even one that can give no error.
fn listable(refs: &Refs, root: &Value, value: &Value) -> bool {
    let backtracks = backtracks(root);
    let left = if backtracks {
        MAX_LISTING / MAX_RUNS
    } else {
        MAX_LISTING
    };
    Listing { refs, left }
        .visit(root, value, 0, backtracks, 0)
        .is_some()
}

/// How many lists of errors the crate compares, each with its messages
/// whole, once a pattern reaches the backtracking limit on a value.
const MAX_RUNS: u64 = 64;

/// Whether a pattern of the schema may reach that limit: only one that looks
/// around, or back at a group, is matched by backtracking.
fn backtracks(schema: &Value) -> bool {
    let looks = |pattern: &str| {
        ["(?=", "(?!", "(?<", "\\k"]
            .iter()
            .any(|s| pattern.contains(s))
            || pattern
                .split('\\')
                .skip(1)
                .any(|after| after.starts_with(|c: char| c.is_ascii_digit()))
    };
    let own = schema.as_object().is_some_and(|keywords| {
        let pattern = keywords.get("pattern").and_then(Value::as_str);
        let names = keywords.get("patternProperties").and_then(Value::as_object);
        pattern.is_some_and(looks) || names.is_some_and(|n| n.keys().any(|k| looks(k)))
    });
    own || children(schema).any(|(_, child)| backtracks(child))
}

/// As [`listable`], for a schema checked against [`STRICT`].
fn strictly_listable(schema: &Value) -> bool {
    schema_errors(schema, 0) <= MAX_LISTING
}

/// What the errors of `schema` may take. An unknown keyword is one error,
/// whatever it holds; the options of an `enum` and other data are none.
fn schema_errors(schema: &Value, path: u64) -> u64 {
    let own = ERROR_BYTES.saturating_add(path).saturating_mul(META_ERRORS);
    let below = |under: &Value, path: u64| {
        children(under).fold(0u64, |total, (step, child)| {
            total.saturating_add(schema_errors(child, path.saturating_add(step)))
        })
    };
    let Value::Object(keywords) = schema else {
        return own.saturating_add(below(schema, path));
    };
    keywords.iter().fold(own, |total, (keyword, says)| {
        let path = path.saturating_add(step(keyword));
        let one = ERROR_BYTES.saturating_add(path);
        total.saturating_add(match keyword.as_str() {
            "const" | "enum" | "default" | "examples" => one,
            "properties" | "$defs" | "patternProperties" | "dependentSchemas" | "definitions" => {
                one.saturating_mul(META_ERRORS)
                    .saturating_add(below(says, path))
            }
            // Read as a schema or as a list of names: an error of either
            // comes with a copy.
            "dependencies" => copied(says)
                .saturating_mul(2)
                .saturating_add(below(says, path)),
            known if KEYWORDS.contains(known) => schema_errors(says, path),
            _ => one,
        })
    })
}

/// One error for each value in `value`, itself included, with its path.
fn spread(value: &Value, path: u64) -> u64 {
    children(value).fold(ERROR_BYTES.saturating_add(path), |total, (step, child)| {
        total.saturating_add(spread(child, path.saturating_add(step)))
    })
}

/// The values right under `value`, each with what it adds to the path: a
/// name is escaped there, to twice its length at most.
fn children(value: &Value) -> Box<dyn Iterator<Item = (u64, &Value)> + '_> {
    match value {
        Value::Object(members) => Box::new(members.iter().map(|(k, v)| (step(k), v))),
        Value::Array(items) => Box::new(items.iter().map(|v| (INDEX_STEP, v))),
        _ => Box::new(std::iter::empty()),
    }
}

/// What the index of an array adds to a path.
const INDEX_STEP: u64 = 8;

fn step(name: &str) -> u64 {
    (name.len() as u64).saturating_mul(2).saturating_add(1)
}

/// What a copy of `value` takes.
fn copied(value: &Value) -> u64 {
    let own = match value {
        Value::String(text) => VALUE_BYTES.saturating_add(text.len() as u64),
        _ => VALUE_BYTES,
    };
    children(value).fold(own, |total, (step, child)| {
        total.saturating_add(step).saturating_add(copied(child))
    })
}

struct Listing<'a> {
    refs: &'a Refs<'a>,
    left: u64,
}

impl<'a> Listing<'a> {
    /// `None` once the budget is over: the estimate stops there.
    fn spend(&mut self, bytes: u64) -> Option<()> {
        self.left = self.left.checked_sub(bytes)?;
        Some(())
    }

    /// Spends what the errors of `value` against `schema` may take. An error
    /// below an `anyOf` is `kept` with a copy of the value it is about.
    fn visit(
        &mut self,
        schema: &'a Value,
        value: &Value,
        path: u64,
        kept: bool,
        depth: usize,
    ) -> Option<()> {
        if depth > MAX_COST_DEPTH {
            return None;
        }
        let deeper = depth.saturating_add(1);
        let each =
            ERROR_BYTES
                .saturating_add(path)
                .saturating_add(if kept { copied(value) } else { 0 });
        // No keyword gives no error, but looking at the value took its time.
        let Some(keywords) = schema.as_object().filter(|k| !k.is_empty()) else {
            return self.spend(each);
        };
        for (keyword, says) in keywords {
            self.spend(each.saturating_add(says.as_str().map_or(0, |s| s.len() as u64)))?;
            match (keyword.as_str(), says) {
                ("required", Value::Array(names)) => self.missing(names, each)?,
                ("dependentRequired" | "dependencies" | "dependentSchemas", Value::Object(on)) => {
                    for (name, then) in on {
                        self.spend(step(name))?;
                        match then {
                            Value::Array(names) => self.missing(names, each)?,
                            _ => self.visit(then, value, path, kept, deeper)?,
                        }
                    }
                }
                // Its error holds the subschema.
                ("not", _) => self.spend(copied(says))?,
                ("allOf", Value::Array(all)) => {
                    for one in all {
                        self.visit(one, value, path, kept, deeper)?;
                    }
                }
                ("anyOf" | "oneOf", Value::Array(any)) => {
                    for one in any {
                        self.visit(one, value, path, true, deeper)?;
                    }
                }
                ("then" | "else", _) => self.visit(says, value, path, kept, deeper)?,
                ("$ref" | "$dynamicRef" | "$recursiveRef", _) => {
                    self.follow(says, value, path, kept, deeper)?;
                }
                ("properties", Value::Object(named)) => {
                    for (name, one) in named {
                        self.spend(step(name))?;
                        if let Some(child) = value.get(name) {
                            let path = path.saturating_add(step(name));
                            self.visit(one, child, path, kept, deeper)?;
                        }
                    }
                }
                ("patternProperties", Value::Object(patterns)) if value.is_object() => {
                    for (pattern, one) in patterns {
                        self.spend(step(pattern))?;
                        self.below(one, value, path, kept, deeper)?;
                    }
                }
                ("propertyNames", _) => {
                    for name in value.as_object().into_iter().flat_map(|o| o.keys()) {
                        // An error in the error.
                        self.spend(each)?;
                        let name = Value::String(name.clone());
                        self.visit(says, &name, path, true, deeper)?;
                    }
                }
                // Their error lists the names it refuses.
                ("additionalProperties" | "unevaluatedProperties", _) if value.is_object() => {
                    self.spend(copied(value))?;
                    let named = keywords.get("properties");
                    for (name, child) in value.as_object().into_iter().flatten() {
                        if named.is_none_or(|n| n.get(name).is_none()) {
                            let path = path.saturating_add(step(name));
                            self.visit(says, child, path, kept, deeper)?;
                        }
                    }
                }
                ("items" | "prefixItems", Value::Array(each)) => {
                    let items = value.as_array().into_iter().flatten();
                    for (one, child) in each.iter().zip(items) {
                        let path = path.saturating_add(INDEX_STEP);
                        self.visit(one, child, path, kept, deeper)?;
                    }
                }
                ("items" | "additionalItems", _) if value.is_array() => {
                    self.below(says, value, path, kept, deeper)?;
                }
                ("unevaluatedItems", _) if value.is_array() => {
                    self.spend(copied(value))?;
                    self.below(says, value, path, kept, deeper)?;
                }
                // `contains`, `if` and the like give a verdict, no error.
                _ => {}
            }
        }
        Some(())
    }

    /// One error for each of the `names` a keyword requires.
    fn missing(&mut self, names: &[Value], each: u64) -> Option<()> {
        names
            .iter()
            .try_for_each(|name| self.spend(each.saturating_add(copied(name))))
    }

    /// `schema` against every value right under `value`.
    fn below(
        &mut self,
        schema: &'a Value,
        value: &Value,
        path: u64,
        kept: bool,
        depth: usize,
    ) -> Option<()> {
        children(value).try_for_each(|(step, child)| {
            self.visit(schema, child, path.saturating_add(step), kept, depth)
        })
    }

    fn follow(
        &mut self,
        says: &Value,
        value: &Value,
        path: u64,
        kept: bool,
        depth: usize,
    ) -> Option<()> {
        let refs = self.refs;
        match refs.targets.get(&address(says)) {
            Some(Target::Schema(schema)) => self.visit(schema, value, path, kept, depth),
            Some(Target::Dynamic(name)) => refs
                .dynamic
                .get(name)
                .into_iter()
                .flatten()
                .try_for_each(|place| self.visit(place.node, value, path, kept, depth)),
            Some(Target::Bundled) => self.spend(spread(value, path).saturating_mul(META_ERRORS)),
            None => Some(()),
        }
    }
}

/// What an error says. A value too long to repeat gives its start alone, so
/// that what is wrong with it still shows.
fn message(error: &ValidationError) -> String {
    match error.kind() {
        ValidationErrorKind::BacktrackLimitExceeded { .. } => {
            return "pattern too costly to check on this value (backtracking limit): counted as not matching".into();
        }
        ValidationErrorKind::PropertyNames { error } => return message(error),
        _ => {}
    }
    let max = MAX_ERROR_TEXT.saturating_sub(CUT.len());
    let (text, whole) = start_of(error, max);
    if whole {
        return text;
    }
    let (mut excerpt, whole) = start_of(error.instance(), MAX_EXCERPT);
    if !whole {
        excerpt.push_str(CUT);
    }
    let (text, whole) = start_of(&error.masked_with(excerpt), max);
    if whole { text } else { text + CUT }
}

/// How much of a value a message repeats when it cannot repeat it all, in
/// bytes: enough to recognize it.
const MAX_EXCERPT: usize = 100;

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
        let whole = |message: String| only("", &message);
        let value: Value = serde_json::from_str(&schema.0).map_err(|e| whole(e.to_string()))?;
        if value == Value::Bool(false) {
            return Err(whole(
                "false accepts no answer: use true or {} to accept any".into(),
            ));
        }
        // The cost first: the crate's compilation of a costly schema takes
        // gigabytes before any bound of serfa could stop it.
        match cost(&value) {
            Err(why) | Ok((_, Some(why))) => return Err(whole(why)),
            Ok((n, None)) if n > MAX_SCHEMA_COST => return Err(whole(too_costly())),
            Ok(_) => {}
        }
        let declared = value.get("$schema").and_then(Value::as_str);
        // 2020-12 then, by the strict meta-schema: every error, an unknown
        // keyword or a wrong value, keeps its path.
        if declared.is_none_or(is_2020_12) {
            strict(&value)?;
        }
        build(&value).map_err(|e| only(e.instance_path().as_str(), &message(&e)))?;
        Ok(())
    }

    /// A schema that no longer compiles here, or costs too much, gives a
    /// verdict rather than a failure: the answer is kept, `valid: false`,
    /// with why it was not checked.
    fn validate(&self, schema: &Json, instance: &Json) -> Result<Vec<SchemaError>, String> {
        let unchecked = |why: String| Ok(only("", &format!("not checked: {why}")));
        let parsed: Value = serde_json::from_str(&schema.0).map_err(|e| e.to_string())?;
        let instance: Value = serde_json::from_str(&instance.0).map_err(|e| e.to_string())?;
        let read = with_refs(&parsed, |refs, cost| {
            (cost <= MAX_SCHEMA_COST).then(|| (listable(refs, &parsed, &instance), refs.dangling()))
        });
        let (listable, dangling) = match read {
            Ok(Some(read)) => read,
            Ok(None) => return unchecked(too_costly()),
            Err(why) => {
                return unchecked(format!("the form's schema no longer compiles: {why}"));
            }
        };
        let validator = match build(&parsed) {
            Ok(v) => v,
            Err(e) => {
                let why = dangling.unwrap_or_else(|| message(&e));
                return unchecked(format!("the form's schema no longer compiles: {why}"));
            }
        };
        if !listable {
            return Ok(if validator.is_valid(&instance) {
                Vec::new()
            } else {
                only("", &unlisted("the answer does not match the schema"))
            });
        }
        let mut errors = ErrorList::new();
        for e in validator.iter_errors(&instance) {
            if !errors.push(e.instance_path().as_str(), &message(&e)) {
                break;
            }
        }
        Ok(errors.into_errors())
    }
}

/// A list of one error.
fn only(path: &str, message: &str) -> Vec<SchemaError> {
    let mut errors = ErrorList::new();
    errors.push(path, message);
    errors.into_errors()
}

/// The verdict on a value [`MAX_LISTING`] leaves without its errors.
fn unlisted(verdict: &str) -> String {
    format!("{verdict}: it has too many values, or names too long, to list its errors")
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
    if !strictly_listable(schema) {
        return if STRICT.is_valid(schema) {
            Ok(())
        } else {
            Err(only("", &unlisted("not a schema of JSON Schema 2020-12")))
        };
    }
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
                message: message(&e),
            }],
        })
        .collect();
    // A parent whose subschema fails counts its keyword (`properties`) as
    // unevaluated too: keep only the deepest errors, the real ones. Sorted,
    // a path's descendants follow it: one look each.
    let prefixes: BTreeSet<String> = errors.iter().map(|e| format!("{}/", e.path)).collect();
    let mut deepest = ErrorList::new();
    for e in &errors {
        let own = format!("{}/", e.path);
        let above = prefixes
            .range::<String, _>((Bound::Excluded(&own), Bound::Unbounded))
            .next()
            .is_some_and(|next| next.starts_with(&own));
        if !above && !deepest.push(&e.path, &e.message) {
            break;
        }
    }
    let deepest = deepest.into_errors();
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

    fn total(schema: &serde_json::Value) -> Result<u64, String> {
        super::cost(schema).map(|(cost, _)| cost)
    }

    fn listable(schema: &serde_json::Value, value: &serde_json::Value) -> bool {
        super::with_refs(schema, |refs, _| super::listable(refs, schema, value)).unwrap()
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

    /// What each keyword may cost in errors counts: past the budget, the
    /// verdict comes without its list.
    #[test]
    fn the_listing_counts_every_keyword() {
        use serde_json::json;
        let many = json!(vec![0; 520_000]);
        let held = json!({"a": many});
        let sub = json!({"items": {"type": "string"}});
        let objects = json!(vec![json!({"a": 1}); 10_000]);
        let names: Vec<String> = (0..20).map(|n| format!("n{n}")).collect();
        let texts = json!(vec!["x".repeat(1_000); 40_000]);
        let long = "n".repeat(20_000);
        let named: serde_json::Map<_, _> = (0..70_000).map(|n| (n.to_string(), json!(0))).collect();
        for (schema, value) in [
            (sub.clone(), &many),
            (json!({"allOf": [sub]}), &many),
            (json!({"anyOf": [sub]}), &many),
            (json!({"oneOf": [sub]}), &many),
            (json!({"if": true, "then": sub}), &many),
            (json!({"if": false, "else": sub}), &many),
            (json!({"$ref": "#/$defs/s", "$defs": {"s": sub}}), &many),
            (
                json!({"$dynamicRef": "#s", "$defs": {"s": {"$dynamicAnchor": "s", "allOf": [sub]}}}),
                &many,
            ),
            (json!({"$ref": super::DRAFT_2020_12}), &many),
            (
                json!({"items": {"type": "string"}, "properties": {"a": {"$recursiveRef": "#"}}}),
                &held,
            ),
            (json!({"properties": {"a": sub}}), &held),
            (json!({"patternProperties": {"a": sub}}), &held),
            (json!({"additionalProperties": sub}), &held),
            (json!({"additionalProperties": false}), &held),
            (json!({"unevaluatedProperties": false}), &held),
            (
                json!({"dependentSchemas": {"a": {"properties": {"a": sub}}}}),
                &held,
            ),
            (
                json!({"dependencies": {"a": {"properties": {"a": sub}}}}),
                &held,
            ),
            (json!({"items": sub}), &json!([many])),
            (json!({"items": [sub]}), &json!([many])),
            (json!({"prefixItems": [sub]}), &json!([many])),
            (json!({"additionalItems": sub}), &json!([many])),
            (json!({"unevaluatedItems": false}), &json!([many])),
            (json!({"propertyNames": {"maxLength": 1}}), &json!(named)),
            (json!({"items": {"required": names}}), &objects),
            (
                json!({"items": {"dependentRequired": {"a": names}}}),
                &objects,
            ),
            (json!({"items": {"dependencies": {"a": names}}}), &objects),
            (json!({"items": {"not": {"const": long}}}), &objects),
            (json!({"items": {"pattern": long}}), &objects),
            // Kept with a copy of the text.
            (json!({"items": {"anyOf": [{"type": "null"}]}}), &texts),
            // Each path repeats the names above it.
            (
                json!({"additionalProperties": {"items": {"type": "string"}}}),
                &json!({long.as_str(): vec![0; 4_000]}),
            ),
        ] {
            assert!(!listable(&schema, value), "{:.300}", schema.to_string());
        }
        // The same values against what gives them few errors.
        let named: serde_json::Map<_, _> =
            (0..140_000).map(|n| (n.to_string(), json!(0))).collect();
        let named = json!(named);
        for (schema, value) in [
            // A keyword says nothing of a value of another type.
            (json!({"patternProperties": {"a": sub}}), &many),
            (json!({"additionalProperties": false}), &many),
            (json!({"items": {"type": "string", "minLength": 1}}), &named),
            (json!({"unevaluatedItems": false}), &named),
            (
                json!({"type": "array", "contains": sub, "minItems": 1}),
                &many,
            ),
            (
                json!({"properties": {"a": {"type": "object"}, "b": sub}}),
                &held,
            ),
            (
                json!({"properties": {"a": {}}, "additionalProperties": {"items": sub}}),
                &json!({"a": vec![0; 100_000]}),
            ),
            (json!({"items": {"type": "string"}}), &objects),
            (json!({"items": {"type": "null"}}), &texts),
        ] {
            assert!(listable(&schema, value), "{schema:.300}");
        }
    }

    /// What gives no error still takes time: the estimate stops all the same.
    #[test]
    fn the_listing_counts_every_step() {
        use serde_json::json;
        let named = |says: serde_json::Value| -> serde_json::Map<_, _> {
            (0..70_000).map(|n| (n.to_string(), says.clone())).collect()
        };
        for (schema, value) in [
            (
                json!({"anyOf": vec![json!({}); 10]}),
                json!(vec![0; 100_000]),
            ),
            (
                json!({"items": {"properties": named(json!({}))}}),
                json!(vec![0; 200]),
            ),
            (
                json!({"items": {"patternProperties": named(json!({}))}}),
                json!(vec![json!({}); 200]),
            ),
            (
                json!({"items": {"dependentRequired": named(json!([]))}}),
                json!(vec![0; 200]),
            ),
        ] {
            assert!(!listable(&schema, &value), "{schema:.100}");
            let one = json!([value[0]]);
            assert!(listable(&schema, &one), "{schema:.100}");
        }
    }

    /// The estimate gives up on a value and a schema nested too deep
    /// together, at the same depth as the cost of a schema.
    #[test]
    fn the_listing_stops_at_a_depth() {
        use serde_json::json;
        let mut inner = json!({"$ref": "#"});
        for _ in 0..6 {
            inner = json!({"allOf": [inner]});
        }
        let schema = json!({"items": inner});
        let nested = |levels| (0..levels).fold(json!(0), |value, _| json!([value]));
        assert!(listable(&schema, &nested(64)));
        assert!(!listable(&schema, &nested(65)));
    }

    /// A pattern matched by backtracking may cost many lists.
    #[test]
    fn the_listing_counts_backtracking() {
        use serde_json::json;
        let value = json!([{"a": "x".repeat(100_000)}]);
        for (pattern, backtracks) in [
            ("a(?=b)", true),
            ("a(?!b)", true),
            ("(?<=a)b", true),
            ("(?<n>a)\\k<n>", true),
            ("(a)\\1", true),
            ("^(?:a|\\w)+1$", false),
        ] {
            for schema in [
                json!({"items": {"properties": {"a": {"pattern": pattern, "maxLength": 1}, "b": {"type": "string"}}, "required": vec!["c"; 20]}}),
                json!({"items": {"patternProperties": {pattern: {"type": "null"}}, "required": vec!["c"; 20]}}),
            ] {
                assert_eq!(super::backtracks(&schema), backtracks, "{schema}");
                assert_eq!(listable(&schema, &value), !backtracks, "{schema}");
                // An ordinary answer keeps its list, whatever the pattern.
                assert!(listable(&schema, &json!([{"a": "x"}])), "{schema}");
            }
        }
    }

    /// Too many errors to list: the verdict stays right, either way.
    #[test]
    fn an_unlisted_answer_keeps_its_verdict() {
        let schema = serde_json::json!({"items": {"type": "integer"}});
        let good = vec!["0"; 200_000].join(",");
        assert_eq!(verdict(&schema, &format!("[{good}]")), []);
        let errors = verdict(&schema, &format!("[{good},\"x\"]"));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].path, "");
        assert!(
            errors[0]
                .message
                .starts_with("the answer does not match the schema: it has too many"),
            "{errors:?}"
        );
    }

    /// A large form filled by a person still gets every error, at its place.
    #[test]
    fn an_ordinary_answer_is_listed() {
        use serde_json::json;
        let question = json!({"type": "string", "title": "A question", "enum": ["yes", "no"]});
        let names: Vec<String> = (0..300).map(|n| format!("question_{n}")).collect();
        let properties: serde_json::Map<_, _> = names
            .iter()
            .map(|n| (n.clone(), question.clone()))
            .collect();
        let schema = json!({"type": "object", "properties": properties, "required": names, "additionalProperties": false});
        let answer: serde_json::Map<_, _> =
            names.iter().map(|n| (n.clone(), json!("maybe"))).collect();
        let errors = verdict(&schema, &json!(answer).to_string());
        assert_eq!(errors.len(), crate::bounds::MAX_ERRORS + 1);
        assert_eq!(errors[0].path, "/question_0");
        assert_eq!(errors[0].message, r#""maybe" is not one of "yes" or "no""#);
        assert!(
            errors[100]
                .message
                .starts_with("more errors are not listed")
        );

        let row = json!({"type": "object", "required": ["name"], "properties": {
            "name": {"type": "string"}, "quantity": {"type": "integer", "minimum": 0}}});
        let mut rows = vec![json!({"name": "a", "quantity": 1}); 5_000];
        rows[4_321]["quantity"] = json!(-1);
        let errors = verdict(
            &json!({"type": "array", "items": row}),
            &json!(rows).to_string(),
        );
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].path, "/4321/quantity");
    }

    /// A long value gives its start, and what is wrong with it; a long name
    /// gives the start and the end of the path.
    #[test]
    fn a_long_value_gives_an_excerpt() {
        use crate::bounds::{CUT, MAX_ERROR_TEXT};
        use serde_json::json;
        let long = "x".repeat(10_000);
        let text = json!(long).to_string();
        let start = "x".repeat(super::MAX_EXCERPT - 1);
        let errors = verdict(&json!({"maxLength": 5}), &text);
        assert_eq!(
            errors[0].message,
            format!("\"{start}{CUT} is longer than 5 characters")
        );
        let named = json!({long.as_str(): 1}).to_string();
        let errors = verdict(&json!({"propertyNames": {"maxLength": 5}}), &named);
        assert_eq!(
            errors[0].message,
            format!("\"{start}{CUT} is longer than 5 characters")
        );
        // Too long without the value: cut at its end, the value whole.
        let errors = verdict(&json!({"pattern": long}), "\"a\"");
        let message = &errors[0].message;
        assert!(
            message.starts_with(r#""a" does not match "xxx"#),
            "{message}"
        );
        assert!(
            message.ends_with(CUT) && message.len() <= MAX_ERROR_TEXT,
            "{message}"
        );
        let closed = json!({"properties": {"a": true}, "additionalProperties": false});
        let errors = verdict(&closed, &named);
        let message = &errors[0].message;
        assert!(
            message.starts_with("Additional properties are not allowed ('xxx"),
            "{message}"
        );
        assert!(
            message.ends_with(CUT) && message.len() <= MAX_ERROR_TEXT,
            "{message}"
        );
        let errors = verdict(
            &json!({"additionalProperties": {"items": false}}),
            &json!({long.as_str(): [1]}).to_string(),
        );
        let path = &errors[0].path;
        assert!(path.starts_with("/xxx") && path.ends_with("x/0"), "{path}");
        assert!(path.contains(CUT) && path.len() <= MAX_ERROR_TEXT, "{path}");
    }

    /// A refused schema follows the bounds of an answer.
    #[test]
    fn a_refused_schema_is_bounded() {
        use serde_json::json;
        let unknown = |n: usize| -> serde_json::Value {
            (0..n)
                .map(|k| (format!("k{k}"), json!(0)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        let errors = check(&unknown(150)).unwrap_err();
        assert_eq!(errors.len(), crate::bounds::MAX_ERRORS + 1);
        assert!(
            errors[100]
                .message
                .starts_with("more errors are not listed")
        );
        let reference = format!("#/{}", "r".repeat(10_000));
        let errors = check(&json!({"$ref": reference})).unwrap_err();
        assert!(errors[0].message.len() <= crate::bounds::MAX_ERROR_TEXT);
        assert!(
            errors[0]
                .message
                .ends_with("names a meta-schema of JSON Schema"),
            "{errors:?}"
        );
        // Past what can be listed: a verdict alone, and a right one.
        let wrong = json!({"properties": unknown(40_000)});
        let errors = check(&wrong).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0]
                .message
                .starts_with("not a schema of JSON Schema 2020-12"),
            "{errors:?}"
        );
        let right: serde_json::Map<_, _> = (0..40_000)
            .map(|k| (format!("k{k}"), json!(true)))
            .collect();
        assert_eq!(check(&json!({"properties": right})), Ok(()));
    }

    /// Each keyword that holds schemas counts them; data and unknown
    /// keywords count for one error.
    #[test]
    fn the_listing_of_a_schema_counts_what_it_holds() {
        use serde_json::json;
        let many = |n: usize, value: serde_json::Value| -> serde_json::Value {
            (0..n)
                .map(|k| (format!("k{k}"), value.clone()))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        for keyword in [
            "properties",
            "$defs",
            "patternProperties",
            "dependentSchemas",
            "definitions",
        ] {
            let schema = json!({keyword: many(20_000, json!(0))});
            assert!(!super::strictly_listable(&schema), "{keyword}");
        }
        let text = json!("x".repeat(4_000_000));
        for schema in [
            json!({"allOf": vec![0; 20_000]}),
            json!({"required": vec![0; 20_000]}),
            json!({"items": {"allOf": vec![0; 20_000]}}),
            json!({"dependencies": many(20_000, json!(0))}),
            json!({"dependencies": many(10, text)}),
            json!({"$defs": {"n".repeat(20_000): many(4_000, json!(0))}}),
        ] {
            assert!(!super::strictly_listable(&schema), "{schema:.200}");
        }
        for keyword in ["const", "enum", "default", "examples", "typo"] {
            let schema = json!({keyword: vec![0; 200_000]});
            assert!(super::strictly_listable(&schema), "{keyword}");
        }
        assert!(super::strictly_listable(&many(50_000, json!(1))));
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

    /// The keys under `properties`, `$defs` and the like are names: one
    /// spelled as a keyword costs what any other name does.
    #[test]
    fn a_name_is_never_a_keyword() {
        use serde_json::json;
        let schema = json!({"anyOf": [{"type": "string"}, {"type": "null"}]});
        let names = json!(["other"]);
        for (keyword, value) in [
            ("properties", &schema),
            ("patternProperties", &schema),
            ("$defs", &schema),
            ("definitions", &schema),
            ("dependentSchemas", &schema),
            ("dependencies", &schema),
            ("dependencies", &names),
            ("dependentRequired", &names),
        ] {
            let named = |name: &str| json!({keyword: {name: value}});
            let ordinary = total(&named("color"));
            assert!(ordinary.is_ok(), "{keyword}: {ordinary:?}");
            for name in [
                "$ref",
                "$dynamicRef",
                "$recursiveRef",
                "$id",
                "$schema",
                "const",
                "enum",
                "default",
                "examples",
                "properties",
                "x-note",
            ] {
                assert_eq!(total(&named(name)), ordinary, "{keyword}/{name}");
                assert_eq!(check(&named(name)), Ok(()), "{keyword}/{name}");
            }
        }
        // A field of that name is checked as any other.
        let errors = verdict(
            &json!({"properties": {"$ref": {"type": "string"}}}),
            r#"{"$ref": 1}"#,
        );
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].path, "/$ref");
    }

    /// A schema with an `$id` inside another starts a scope of its own: a
    /// pointer, an anchor and a relative `$id` are read from there, and the
    /// cost is the one of what they lead to.
    #[test]
    fn a_reference_is_read_from_its_own_id() {
        use serde_json::json;
        let number = json!({"type": "integer", "anyOf": [{}, {}, {}]});
        let inner = |id: &str, reference: &str| {
            json!({
                "$id": "https://example.com/form",
                "properties": {"a": {"$ref": id}},
                "$defs": {
                    "inner": {
                        "$id": id,
                        "properties": {"b": {"$ref": reference}},
                        "$defs": {"n": {"$anchor": "n", "allOf": [number]}}
                    },
                    // The same names, for the schema around it.
                    "n": {"$anchor": "n", "type": "string"}
                }
            })
        };
        let expected = total(&inner("https://example.com/inner", "#/$defs/n"));
        assert!(expected.is_ok(), "{expected:?}");
        for (id, reference) in [
            ("https://example.com/inner", "#/$defs/n"),
            ("https://example.com/inner", "#n"),
            ("inner", "#n"),
            ("inner", "inner#n"),
            ("inner", "https://example.com/inner#/$defs/n"),
        ] {
            let schema = inner(id, reference);
            assert_eq!(total(&schema), expected, "{id} {reference}");
            assert_eq!(check(&schema), Ok(()), "{id} {reference}");
            assert_eq!(verdict(&schema, r#"{"a": {"b": 1}}"#), []);
            let errors = verdict(&schema, r#"{"a": {"b": "x"}}"#);
            assert_eq!(errors.len(), 1, "{id} {reference}: {errors:?}");
            assert_eq!(errors[0].path, "/a/b");
        }
        // What the inner schema does not have is not looked for around it.
        let mut schema = inner("inner", "#/$defs/n");
        schema["$defs"]["inner"]["$defs"] = json!({});
        let refused = check(&schema).unwrap_err();
        assert!(
            refused[0]
                .message
                .starts_with(r##"$ref "#/$defs/n" names nothing in the schema"##),
            "{refused:?}"
        );
    }

    /// The validator never meets a reference that nothing leads to: a new
    /// schema with one to nothing is refused, a stored one still judges.
    #[test]
    fn a_stored_reference_to_nothing_counts_only_if_it_is_met() {
        use serde_json::json;
        // `#/$defs/y` is looked up in `x`, which does not have it.
        let mut schema = json!({
            "type": "integer",
            "$defs": {"x": {"$id": "http://e.invalid/x", "$ref": "#/$defs/y"}, "y": {}}
        });
        let refused = check(&schema).unwrap_err();
        assert!(refused[0].message.contains("names nothing"), "{refused:?}");
        assert_eq!(verdict(&schema, "1"), []);
        let errors = verdict(&schema, r#""a""#);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(!errors[0].message.contains("not checked"), "{errors:?}");
        // Met, it does not compile.
        schema["$ref"] = json!("http://e.invalid/x");
        let errors = verdict(&schema, "1");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].message.contains("no longer compiles")
                && errors[0].message.contains("names nothing"),
            "{errors:?}"
        );
    }

    /// Which `$dynamicAnchor` a `$dynamicRef` finds depends on the way taken:
    /// the costliest of that name counts, as for `$recursiveAnchor`.
    #[test]
    fn a_dynamic_reference_counts_the_costliest_target() {
        use serde_json::json;
        let (light, costly) = (json!([{}]), json!([{}, {}, {}, {}, {}]));
        // `b` refers to its own `n`, reached from `a`, which has one too.
        let cost = |keyword: &str, a: &serde_json::Value, b: &serde_json::Value| {
            total(&json!({
                "$ref": "a",
                "$defs": {
                    "a": {"$id": "a", "$ref": "b", "$defs": {"n": {"$dynamicAnchor": "n", "anyOf": a}}},
                    "b": {"$id": "b", "items": {keyword: "#n"},
                          "$defs": {"n": {"$dynamicAnchor": "n", "anyOf": b}}}
                }
            }))
            .unwrap()
        };
        assert!(cost("$dynamicRef", &costly, &light) > cost("$ref", &costly, &light));
        assert_eq!(
            cost("$dynamicRef", &light, &costly),
            cost("$ref", &light, &costly)
        );
        let cost = |anchor: bool, says: &str| {
            total(&json!({
                "$schema": "https://json-schema.org/draft/2019-09/schema",
                "$defs": {
                    "a": {"$id": "a", "$recursiveAnchor": anchor, "anyOf": costly},
                    "b": {"$id": "b", "$recursiveAnchor": true, "$defs": {"c": {"$recursiveRef": says}}}
                }
            }))
            .unwrap()
        };
        assert!(cost(true, "#") > cost(false, "#"));
        // The validator reads `#`, whatever the value says.
        assert_eq!(cost(true, "#/nowhere"), cost(true, "#"));
    }

    /// Only a meta-schema the crate embeds has the fixed cost: a schema that
    /// takes an `$id` beside theirs is counted.
    #[test]
    fn only_an_embedded_meta_schema_has_a_fixed_cost() {
        use serde_json::json;
        for uri in [
            super::DRAFT_2020_12,
            "http://json-schema.org/draft-07/schema#",
            "https://json-schema.org/draft/2020-12/meta/core#/$defs/anchorString",
        ] {
            let cost = total(&json!({"$ref": uri}));
            assert_eq!(cost, Ok(super::META_SCHEMA_COST + 1), "{uri}");
        }
        let own = |id: &str| {
            total(&json!({
                "$ref": id,
                "$defs": {"own": {"$id": id, "anyOf": [{}, {}]}}
            }))
        };
        assert_eq!(
            own("https://json-schema.org/draft/2020-12/own"),
            own("https://example.com/own")
        );
    }

    /// The values of `const`, `enum`, `default` and `examples` are data, and
    /// so are those of the agent's own keys: a `$ref` there is no reference.
    #[test]
    fn data_holds_no_reference() {
        let data = serde_json::json!({"$ref": "#/nowhere"});
        for (keyword, value) in [
            ("const", data.clone()),
            ("enum", serde_json::json!([data])),
            ("default", data.clone()),
            ("examples", serde_json::json!([data])),
            ("x-note", data.clone()),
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
