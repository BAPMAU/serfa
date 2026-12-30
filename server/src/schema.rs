//! Schema validator adapter: the `jsonschema` crate, built without its file
//! and network resolvers: a `$ref` or `$schema` outside the schema itself
//! is refused. The draft follows the schema's `$schema`, else 2020-12, set
//! here rather than left to the crate: an upgrade of the crate does not
//! change what a schema means. `format` is always checked (Baptou's choice):
//! an agent who writes `format: email` expects it checked.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use jsonschema::error::{ValidationError, ValidationErrorKind};
use referencing::{Draft, Registry, Resolver, SPECIFICATIONS, Uri};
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
const MAX_SCHEMA_COST: u64 = 100_000;

/// The most text the crate may copy to read a schema, in bytes: see [`text`].
const MAX_SCHEMA_TEXT: u64 = 16 << 20;

/// Why a schema is not checked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The crate could take too long, or too much memory: a stored form keeps
    /// its answers, unchecked.
    Costly(String),
    /// The crate refuses it too.
    Broken(String),
}

impl Refusal {
    fn why(self) -> String {
        match self {
            Refusal::Costly(why) | Refusal::Broken(why) => why,
        }
    }
}

fn outside(reference: &str) -> String {
    format!(
        "$ref {reference:?} names nothing in the schema: a reference stays inside it, \
         or names a meta-schema of JSON Schema"
    )
}

fn too_costly() -> Refusal {
    Refusal::Costly(format!(
        "too costly to check: its $refs expand to more than {MAX_SCHEMA_COST} subschemas \
         (a subschema referenced twice from one place counts twice)"
    ))
}

fn too_long() -> Refusal {
    Refusal::Costly(format!(
        "too costly to check: its $ids and the names of its fields are too long for \
         how often they repeat (more than {MAX_SCHEMA_TEXT} bytes in all): shorten them"
    ))
}

/// How deep `serfa` follows subschemas and references before it gives up.
const MAX_COST_DEPTH: usize = 512;

/// What a reference to a meta-schema of JSON Schema costs: they are
/// embedded, and checking against one is bounded.
const META_SCHEMA_COST: u64 = 1_000;

/// The keywords whose value maps names to schemas, or to lists of names. The
/// keys there are names, never keywords.
const NAMED: [&str; 5] = [
    "properties",
    "patternProperties",
    "dependentSchemas",
    "dependentRequired",
    "dependencies",
];

/// The keywords that follow a reference.
const REFERENCES: [&str; 3] = ["$ref", "$dynamicRef", "$recursiveRef"];

/// The keywords that apply schemas to the value itself. The others apply
/// them to the values below it.
const SAME_VALUE: [&str; 9] = [
    "allOf",
    "anyOf",
    "oneOf",
    "not",
    "if",
    "then",
    "else",
    "dependentSchemas",
    "dependencies",
];

/// The keywords that ask what the others left: see [`Tally::mark`].
const UNEVALUATED: [&str; 2] = ["unevaluatedProperties", "unevaluatedItems"];

/// The keywords whose schemas the crate compiles, and for some checks, once
/// more to know what is left.
const AGAIN: [&str; 12] = [
    "allOf",
    "anyOf",
    "oneOf",
    "if",
    "additionalProperties",
    "patternProperties",
    "unevaluatedProperties",
    "items",
    "prefixItems",
    "additionalItems",
    "contains",
    "unevaluatedItems",
];

/// The URI of a schema without an `$id`, as the crate has it.
const DEFAULT_BASE: &str = "json-schema:///";

/// Which references [`with_refs`] reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Those a value may meet. Another one to nothing harms nothing.
    Met,
    /// All of them.
    All,
}

/// Gives `read` the references of `root`, resolved, and the cost of `root`:
/// how many subschemas checking one value may go through ([`Tally`]).
///
/// The crate resolves the references, and says which keywords the draft has.
/// The values of `const`, `enum`, `default` and `examples`, and of a keyword
/// the draft does not have, are data, not schemas.
fn with_refs<T>(
    root: &Value,
    scope: Scope,
    read: impl FnOnce(&Refs, u64) -> T,
) -> Result<T, Refusal> {
    with_refs_within(MAX_SCHEMA_TEXT, root, scope, read)
}

fn with_refs_within<T>(
    max_text: u64,
    root: &Value,
    scope: Scope,
    read: impl FnOnce(&Refs, u64) -> T,
) -> Result<T, Refusal> {
    // First: the registry already copies the identifiers.
    if text(root) > max_text {
        return Err(too_long());
    }
    let draft = Draft::default().detect(root);
    let resource = draft.create_resource_ref(root);
    let broken = |e| {
        Refusal::Broken(match e {
            referencing::Error::Unretrievable { uri, .. } => outside(&uri),
            e => e.to_string(),
        })
    };
    let base = referencing::uri::from_str(resource.id().unwrap_or(DEFAULT_BASE)).map_err(broken)?;
    let registry = Registry::new()
        .draft(draft)
        .add(base.as_str(), resource)
        .and_then(|schemas| schemas.prepare())
        .map_err(broken)?;
    let root = Place {
        node: root,
        draft,
        resolver: registry.resolver(base),
    };
    let mut refs = Refs::default();
    refs.declare(&root);
    refs.collect(MAX_SCHEMA_COST, root, scope)?;
    let cost = Tally::of(&refs.nodes)?;
    Ok(read(&refs, cost))
}

/// How much text the crate copies to read `root`, at most, in bytes. It keeps
/// the path of every subschema and keyword, and the whole URI a reference, an
/// anchor or an `$id` is read from: one long name costs its length as many
/// times as the schema has things under it.
fn text(root: &Value) -> u64 {
    let mut names = Names::default();
    names.read(root, Draft::default(), DEFAULT_BASE.len() as u64, 0);
    names
        .uses
        .saturating_mul(names.longest)
        .saturating_add(names.paths)
}

#[derive(Default)]
struct Names {
    /// The length of the longest URI of a subschema.
    longest: u64,
    /// How many copies of such a URI there may be.
    uses: u64,
    /// The length of all the paths.
    paths: u64,
}

impl Names {
    /// Reads all of `node`, data included: a reference may lead anywhere.
    fn read(&mut self, node: &Value, draft: Draft, base: u64, path: u64) {
        let mut draft = draft;
        let mut base = base;
        if let Value::Object(members) = node {
            draft = draft.detect(node);
            if let Some(id) = draft.create_resource_ref(node).id() {
                // At most: a relative `$id` replaces the end of the URI.
                base = base.saturating_add(id.len() as u64);
                self.uses = self.uses.saturating_add(ID_COPIES);
            }
            let named =
                |key: &&String| REFERENCES.contains(&key.as_str()) || key.ends_with("nchor");
            let uses = members.keys().filter(named).count() as u64;
            self.uses = self.uses.saturating_add(uses);
            self.longest = self.longest.max(base);
            let copies = (members.len() as u64).saturating_add(1);
            self.paths = self.paths.saturating_add(path.saturating_mul(copies));
        }
        for (step, child) in children(node) {
            self.read(child, draft, base, path.saturating_add(step));
        }
    }
}

/// How many times the crate copies the URI an `$id` gives.
const ID_COPIES: u64 = 3;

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

/// A subschema, for its cost.
#[derive(Default)]
struct Node {
    /// What it counts by itself: one, and one for each boolean schema or map
    /// of names it holds.
    own: u64,
    /// It has a keyword of [`UNEVALUATED`].
    marks: bool,
    /// A reference leads to it.
    named: bool,
    /// What it applies to the value itself.
    same: Vec<Step>,
    /// What it applies to the values below: by a keyword of [`AGAIN`], or by
    /// another. Apart, so that no step is met for nothing: a wide subschema
    /// is met many times.
    below_again: Vec<Step>,
    below: Vec<Step>,
}

impl Node {
    fn add(&mut self, step: Step) {
        match step {
            Step { below: false, .. } => self.same.push(step),
            Step { again: true, .. } => self.below_again.push(step),
            _ => self.below.push(step),
        }
    }

    fn steps(&self) -> impl Iterator<Item = &Step> {
        self.same.iter().chain(&self.below_again).chain(&self.below)
    }
}

/// From a subschema to one it applies.
#[derive(Clone, Copy)]
struct Step {
    to: usize,
    /// How many levels down, for [`MAX_COST_DEPTH`].
    down: usize,
    /// It applies to the values below, not to the value itself.
    below: bool,
    /// Its keyword is one of [`AGAIN`].
    again: bool,
}

#[derive(Default)]
struct Refs<'r> {
    /// The schemas with a `$dynamicAnchor`, by its name; those with a
    /// `$recursiveAnchor`, by [`RECURSIVE`].
    dynamic: HashMap<&'r str, Vec<Place<'r>>>,
    /// Where each reference met leads, by the address of its value. One that
    /// is not there belongs to another draft, or names nothing: it does
    /// nothing.
    targets: HashMap<*const Value, Target<'r>>,
    /// The subschemas found, the root first, and the index of each by its
    /// address.
    nodes: Vec<Node>,
    known: HashMap<*const Value, usize>,
    /// Those whose keywords are still to read.
    pending: Vec<(usize, Place<'r>)>,
    /// How many steps the subschemas found take. Those the root leads to
    /// count for one each, at least: past the bound, the rest is not read.
    steps: u64,
    /// The first reference that names nothing in the schema.
    unresolved: Option<String>,
    /// The URIs the `$id`s give, and the first subschema whose own is there
    /// already.
    ids: HashSet<Arc<Uri<String>>>,
    twice: Option<&'r Value>,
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

    /// The path in `root` of the first subschema whose `$id` is taken.
    fn repeated(&self, root: &Value) -> Option<String> {
        let id = self.twice?;
        path_to(id, root)
    }

    /// Finds the dynamic anchors and the `$id`s of `at` and of the schemas
    /// under it.
    fn declare(&mut self, at: &Place<'r>) {
        if at.draft.create_resource_ref(at.node).id().is_some()
            && !self.ids.insert(at.resolver.base_uri())
        {
            self.twice.get_or_insert(at.node);
        }
        for keyword in ["$dynamicRef", "$recursiveRef"] {
            if let Some(name) = dynamic_name(keyword, at.node) {
                self.dynamic.entry(name).or_default().push(at.clone());
            }
        }
        for child in at.draft.subresources_of(at.node) {
            self.declare(&at.schema(child));
        }
    }

    /// Finds the subschemas `root` leads to, itself first, by `max` steps at
    /// most.
    fn collect(&mut self, max: u64, root: Place<'r>, scope: Scope) -> Result<(), Refusal> {
        self.index(root);
        let mut unused = Vec::new();
        self.read_pending(max, &mut unused, true)?;
        while let Some(definition) = unused.pop().filter(|_| scope == Scope::All) {
            self.index(definition);
            self.read_pending(max, &mut unused, false)?;
        }
        Ok(())
    }

    /// The index of the subschema `at`, found now or before.
    fn index(&mut self, at: Place<'r>) -> usize {
        let new = self.nodes.len();
        let index = *self.known.entry(address(at.node)).or_insert(new);
        if index == new {
            self.nodes.push(Node::default());
            self.pending.push((index, at));
        }
        index
    }

    /// Reads the keywords of what is pending, and of what that leads to. The
    /// definitions go to `unused`: only a reference applies one. What is not
    /// `met` is read for its references alone, and costs nothing.
    fn read_pending(
        &mut self,
        max: u64,
        unused: &mut Vec<Place<'r>>,
        met: bool,
    ) -> Result<(), Refusal> {
        while let Some((index, at)) = self.pending.pop() {
            let node = self.read(&at, unused, met);
            self.steps = self.steps.saturating_add(node.steps().count() as u64);
            if !met {
                continue;
            }
            if self.steps > max {
                return Err(too_costly());
            }
            if let Some(empty) = self.nodes.get_mut(index) {
                let named = empty.named;
                *empty = Node { named, ..node };
            }
        }
        Ok(())
    }

    fn read(&mut self, at: &Place<'r>, unused: &mut Vec<Place<'r>>, met: bool) -> Node {
        let mut node = Node {
            own: 1,
            ..Node::default()
        };
        for (key, value) in at.node.as_object().into_iter().flatten() {
            let keyword = key.as_str();
            match keyword {
                "const" | "enum" | "default" | "examples" => continue,
                unknown if !at.draft.is_known_keyword(unknown) => continue,
                "$defs" | "definitions" => {
                    let schemas = value.as_object().into_iter().flatten();
                    unused.extend(schemas.map(|(_, schema)| at.schema(schema)));
                    continue;
                }
                _ if REFERENCES.contains(&keyword) => {
                    self.follow(keyword, value, at, &mut node, met);
                    continue;
                }
                _ => {}
            }
            let named = NAMED.contains(&keyword);
            node.own = node.own.saturating_add(u64::from(named));
            node.marks |= UNEVALUATED.contains(&keyword);
            let (schemas, down) = match value {
                Value::Object(names) if named => (names.values().collect(), 2),
                Value::Array(items) => (items.iter().collect(), 2),
                schema => (vec![schema], 1),
            };
            for schema in schemas {
                match schema {
                    Value::Bool(_) => node.own = node.own.saturating_add(1),
                    Value::Object(_) => node.add(Step {
                        to: self.index(at.schema(schema)),
                        down,
                        below: !SAME_VALUE.contains(&keyword),
                        again: AGAIN.contains(&keyword),
                    }),
                    _ => {}
                }
            }
        }
        node
    }

    /// Adds to `node` what a reference leads to: `says` is the value of its
    /// `keyword`, in the schema `at`. All that a dynamic one may lead to
    /// counts, if it is `met`; if not, the other targets are read where they
    /// are declared.
    fn follow(
        &mut self,
        keyword: &str,
        says: &'r Value,
        at: &Place<'r>,
        node: &mut Node,
        met: bool,
    ) {
        let reference = match keyword {
            "$recursiveRef" => "#",
            _ => match says.as_str() {
                Some(reference) => reference,
                // The crate refuses it.
                None => return,
            },
        };
        let Ok(found) = at.resolver.lookup(reference) else {
            self.unresolved.get_or_insert_with(|| reference.to_owned());
            return;
        };
        let (found, resolver, draft) = found.into_inner();
        let name = dynamic_name(keyword, found).filter(|name| self.dynamic.contains_key(name));
        let (target, places) = if is_bundled(found, &resolver, reference, at) {
            node.own = node.own.saturating_add(META_SCHEMA_COST);
            (Target::Bundled, Vec::new())
        } else {
            let place = Place {
                node: found,
                draft,
                resolver,
            };
            match name {
                Some(name) if met => {
                    let any = self.dynamic.get(name).cloned().unwrap_or_default();
                    (Target::Dynamic(name), any)
                }
                Some(name) => (Target::Dynamic(name), vec![place]),
                None => (Target::Schema(found), vec![place]),
            }
        };
        self.targets.insert(address(says), target);
        for place in places {
            let to = self.index(place);
            if let Some(target) = self.nodes.get_mut(to) {
                target.named = true;
            }
            node.add(Step {
                to,
                down: 1,
                below: false,
                again: false,
            });
        }
    }
}

/// Counts the subschemas the crate may go through to check one value, by
/// going through them as it does, one by one: `allOf: [{$ref: x}, {$ref: x}]`
/// counts `x` twice, and a chain of them doubles at each link. It stops at
/// [`MAX_SCHEMA_COST`], so it takes no longer than what it allows, and at
/// [`MAX_COST_DEPTH`], which bounds the stack. Each step it takes spends one
/// at least, so that its time follows what it counts, not how wide a subschema
/// is.
///
/// Nothing counted on the way is kept for later: what a subschema costs
/// depends on the references being followed when the crate gets there.
///
/// A schema that comes back to itself follows the value, whose depth is
/// bounded. Each way in counts, for every subschema of the loop that a
/// reference leads to, all it applies to one value, and to the values right
/// below when they hold nothing: the crate remembers its verdict on an object
/// or an array, not on the rest.
struct Tally<'g> {
    nodes: &'g [Node],
    /// The loop each subschema belongs to, if it does.
    loops: Vec<Option<usize>>,
    /// The subschemas of each loop that a reference leads to.
    entries: Vec<Vec<usize>>,
    left: u64,
    /// What is being checked, for the same value: met again, the crate stops
    /// there, past its [`LOOKAHEAD`].
    checking: Vec<usize>,
    /// What is being marked, for any value: the crate compiles it once.
    marking: Vec<usize>,
    /// How many steps were taken: never more than what was spent.
    #[cfg(test)]
    walked: u64,
}

/// How far the crate follows the references and the `allOf` of a branch to
/// tell it from the others, without a look at whether it was there before.
const LOOKAHEAD: usize = 16;

/// Where the value being checked is, from the way into a loop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// The value the loop was entered with.
    Entry,
    /// Below it, in what the schema spells out there. Where a reference leads
    /// back into the loop is another way in, counted by itself.
    Below,
    /// Below it, past such a reference: a value that holds nothing.
    Leaf,
}

impl<'g> Tally<'g> {
    /// The cost of the first of `nodes`.
    fn of(nodes: &'g [Node]) -> Result<u64, Refusal> {
        let mut tally = Self::within(MAX_SCHEMA_COST, nodes).ok_or_else(too_costly)?;
        tally.enter(0, 0).ok_or_else(too_costly)?;
        Ok(MAX_SCHEMA_COST.saturating_sub(tally.left))
    }

    fn within(left: u64, nodes: &'g [Node]) -> Option<Self> {
        let (loops, entries) = Loops::of(nodes)?;
        Some(Self {
            nodes,
            loops,
            entries,
            left,
            checking: Vec::new(),
            marking: Vec::new(),
            #[cfg(test)]
            walked: 0,
        })
    }

    fn walk(&mut self) {
        #[cfg(test)]
        {
            self.walked += 1;
        }
    }

    /// `None` past the bound: the count stops there.
    fn spend(&mut self, cost: u64) -> Option<()> {
        self.left = self.left.checked_sub(cost)?;
        Some(())
    }

    /// `None` past [`MAX_COST_DEPTH`].
    fn node(&self, index: usize, depth: usize) -> Option<&'g Node> {
        self.nodes.get(index).filter(|_| depth <= MAX_COST_DEPTH)
    }

    fn loop_of(&self, index: usize) -> Option<usize> {
        self.loops.get(index).copied().flatten()
    }

    /// Checks a value against `index`, from outside its loop if it has one.
    fn enter(&mut self, index: usize, depth: usize) -> Option<()> {
        let entries = match self.loop_of(index) {
            Some(of) => self.entries.get(of).cloned().unwrap_or_default(),
            None => vec![index],
        };
        entries
            .into_iter()
            .try_for_each(|entry| self.elsewhere(entry, At::Entry, depth))
    }

    /// Checks another value than the one being checked.
    fn elsewhere(&mut self, index: usize, at: At, depth: usize) -> Option<()> {
        let checking = std::mem::take(&mut self.checking);
        self.check(index, at, depth)?;
        self.checking = checking;
        Some(())
    }

    fn check(&mut self, index: usize, at: At, depth: usize) -> Option<()> {
        let node = self.node(index, depth)?;
        let again = self.checking.len() > LOOKAHEAD && self.checking.contains(&index);
        if again && self.loop_of(index).is_some() {
            return self.spend(1);
        }
        self.spend(node.own)?;
        self.checking.push(index);
        for step in &node.same {
            self.walk();
            self.take(index, *step, at, depth)?;
        }
        if at != At::Leaf {
            for step in node.below_again.iter().chain(&node.below) {
                self.walk();
                self.take(index, *step, at, depth)?;
            }
        }
        if node.marks {
            self.mark(index, at, depth)?;
        }
        self.checking.pop();
        Some(())
    }

    /// Checks what `from` applies by `step`.
    fn take(&mut self, from: usize, step: Step, at: At, depth: usize) -> Option<()> {
        let depth = depth.saturating_add(step.down);
        if at == At::Leaf {
            return self.check(step.to, at, depth);
        }
        let of = self.loop_of(from);
        if of.is_none() || of != self.loop_of(step.to) {
            return self.enter(step.to, depth);
        }
        let named = self.nodes.get(step.to)?.named;
        let at = match step.below || at == At::Below {
            true if named => At::Leaf,
            true => At::Below,
            false => At::Entry,
        };
        match step.below {
            true => self.elsewhere(step.to, at, depth),
            false => self.check(step.to, at, depth),
        }
    }

    /// Finds what the keywords beside an `unevaluatedProperties` or an
    /// `unevaluatedItems` left: the crate checks again most of what `index`
    /// applies to the value, at each such keyword on the way down.
    fn mark(&mut self, index: usize, at: At, depth: usize) -> Option<()> {
        let node = self.node(index, depth)?;
        self.spend(1)?;
        if self.loop_of(index).is_some() && self.marking.contains(&index) {
            return Some(());
        }
        self.marking.push(index);
        for step in &node.same {
            self.walk();
            if step.again {
                self.take(index, *step, at, depth)?;
            }
            self.mark(step.to, at, depth.saturating_add(step.down))?;
        }
        if at != At::Leaf {
            for step in &node.below_again {
                self.walk();
                self.take(index, *step, at, depth)?;
            }
        }
        self.marking.pop();
        Some(())
    }
}

/// Finds the subschemas that lead back to themselves (Tarjan's algorithm:
/// the strongly connected components).
struct Loops<'g> {
    nodes: &'g [Node],
    /// The order each was met in, and the first met it leads back to.
    met: Vec<Option<usize>>,
    first: Vec<usize>,
    order: usize,
    /// Met, and in no component yet.
    stack: Vec<usize>,
    loops: Vec<Option<usize>>,
    entries: Vec<Vec<usize>>,
}

impl<'g> Loops<'g> {
    /// From the first of `nodes`; `None` past [`MAX_COST_DEPTH`].
    #[allow(clippy::type_complexity, reason = "read once, right by its caller")]
    fn of(nodes: &'g [Node]) -> Option<(Vec<Option<usize>>, Vec<Vec<usize>>)> {
        let mut found = Self {
            nodes,
            met: vec![None; nodes.len()],
            first: vec![0; nodes.len()],
            order: 0,
            stack: Vec::new(),
            loops: vec![None; nodes.len()],
            entries: Vec::new(),
        };
        found.visit(0, 0)?;
        Some((found.loops, found.entries))
    }

    /// The first met that `index` leads back to.
    fn visit(&mut self, index: usize, depth: usize) -> Option<usize> {
        if depth > MAX_COST_DEPTH {
            return None;
        }
        let order = self.order;
        self.order = order.saturating_add(1);
        *self.met.get_mut(index)? = Some(order);
        *self.first.get_mut(index)? = order;
        self.stack.push(index);
        let node = self.nodes.get(index)?;
        let mut first = order;
        let mut to_itself = false;
        for step in node.steps() {
            to_itself |= step.to == index;
            let back = match *self.met.get(step.to)? {
                None => self.visit(step.to, depth.saturating_add(step.down))?,
                Some(_) => *self.first.get(step.to)?,
            };
            first = first.min(back);
        }
        *self.first.get_mut(index)? = first;
        if first == order {
            let from = self.stack.iter().rposition(|&i| i == index)?;
            let members = self.stack.split_off(from);
            if members.len() > 1 || to_itself {
                let of = Some(self.entries.len());
                let named = |&&i: &&usize| self.nodes.get(i).is_some_and(|n| n.named);
                self.entries
                    .push(members.iter().filter(named).copied().collect());
                for &member in &members {
                    *self.loops.get_mut(member)? = of;
                }
            }
            for member in members {
                // In a component: leads back to nothing still on the way.
                *self.first.get_mut(member)? = usize::MAX;
            }
        }
        Some(first)
    }
}

/// The JSON Pointer of `node` in `root`.
fn path_to(node: &Value, root: &Value) -> Option<String> {
    if std::ptr::eq(node, root) {
        return Some(String::new());
    }
    let under = |name: &str, child| {
        let name = name.replace('~', "~0").replace('/', "~1");
        path_to(node, child).map(|rest| format!("/{name}{rest}"))
    };
    match root {
        Value::Object(members) => members.iter().find_map(|(name, child)| under(name, child)),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(index, child)| under(&index.to_string(), child)),
        _ => None,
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
        let read = with_refs(&value, Scope::All, |refs, _| {
            (refs.repeated(&value), refs.dangling())
        });
        match read {
            Err(refused) => return Err(whole(refused.why())),
            Ok((Some(path), _)) => return Err(only(&path, REPEATED)),
            Ok((None, Some(why))) => return Err(whole(why)),
            Ok((None, None)) => {}
        }
        let declared = value.get("$schema").and_then(Value::as_str);
        // 2020-12 then, by the strict meta-schema: every error, an unknown
        // keyword or a wrong value, keeps its path.
        if declared.is_none_or(is_2020_12) {
            strict(&value)?;
        }
        build(&value).map_err(|e| {
            let why = too_large(&e).unwrap_or_else(|| message(&e));
            only(e.instance_path().as_str(), &why)
        })?;
        Ok(())
    }

    /// A schema that no longer compiles here, or costs too much, gives a
    /// verdict rather than a failure: the answer is kept, `valid: false`,
    /// with why it was not checked.
    fn validate(&self, schema: &Json, instance: &Json) -> Result<Vec<SchemaError>, String> {
        let instance: Value = serde_json::from_str(&instance.0).map_err(|e| e.to_string())?;
        let validator = match KEPT.get(&schema.0)? {
            Ok(validator) => validator,
            Err(why) => return Ok(only("", &format!("not checked: {why}"))),
        };
        if validator.is_valid(&instance) {
            return Ok(Vec::new());
        }
        let schema: Value = serde_json::from_str(&schema.0).map_err(|e| e.to_string())?;
        let listable = with_refs(&schema, Scope::Met, |refs, _| {
            listable(refs, &schema, &instance)
        });
        if !matches!(listable, Ok(true)) {
            return Ok(only("", &unlisted("the answer does not match the schema")));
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

const REPEATED: &str = "another subschema has the same $id: a reference to it could mean either";

/// The validators compiled last: a compilation takes far longer than a check,
/// so a form pays for it once. Nothing makes an entry wrong, since it is found
/// by the whole text of its schema; it goes when others take its room, or with
/// the process.
static KEPT: Kept = Kept(Mutex::new(Vec::new()));

/// The most validators serfa keeps, and what they may take in memory. One of
/// the largest schemas serfa accepts fits, alone.
const MAX_KEPT: usize = 64;
const MAX_KEPT_BYTES: u64 = 256 << 20;

struct Kept(Mutex<Vec<Entry>>);

/// Why a schema is not checked, or its validator.
type Compiled = Result<Arc<jsonschema::Validator>, String>;

struct Entry {
    schema: String,
    compiled: Compiled,
    bytes: u64,
}

impl Kept {
    /// The validator of `schema`, compiled now if it is not kept. `Err` when
    /// `schema` is no JSON.
    fn get(&self, schema: &str) -> Result<Compiled, String> {
        if let Some(kept) = self.find(schema) {
            return Ok(kept);
        }
        // Not under the lock: the other forms do not wait for this one.
        let value: Value = serde_json::from_str(schema).map_err(|e| e.to_string())?;
        let (compiled, bytes) = match compile(&value) {
            Ok((validator, bytes)) => (Ok(Arc::new(validator)), bytes),
            Err(Refusal::Costly(why)) => (Err(why), 0),
            Err(Refusal::Broken(why)) => (
                Err(format!("the form's schema no longer compiles: {why}")),
                0,
            ),
        };
        self.keep(Entry {
            schema: schema.to_owned(),
            compiled: compiled.clone(),
            bytes: bytes.saturating_add(schema.len() as u64),
        });
        Ok(compiled)
    }

    fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        // Whole whatever panicked: each change is one call on the list.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last used is the last of the list.
    fn find(&self, schema: &str) -> Option<Compiled> {
        let mut entries = self.entries();
        let at = entries.iter().position(|e| e.schema == schema)?;
        let entry = entries.remove(at);
        let compiled = entry.compiled.clone();
        entries.push(entry);
        Some(compiled)
    }

    fn keep(&self, entry: Entry) {
        let mut entries = self.entries();
        // Compiled twice at once: one is enough.
        entries.retain(|e| e.schema != entry.schema);
        entries.push(entry);
        let mut bytes = 0u64;
        let fitting = entries.iter().rev().take(MAX_KEPT).take_while(|e| {
            bytes = bytes.saturating_add(e.bytes);
            bytes <= MAX_KEPT_BYTES
        });
        let gone = entries.len().saturating_sub(fitting.count());
        entries.drain(..gone);
    }
}

/// The validator of a stored schema, and what it takes in memory, at most.
pub(crate) fn compile(schema: &Value) -> Result<(jsonschema::Validator, u64), Refusal> {
    let (cost, dangling) = with_refs(schema, Scope::Met, |refs, cost| (cost, refs.dangling()))?;
    let validator = build(schema).map_err(|e| match too_large(&e) {
        Some(why) => Refusal::Costly(why),
        None => Refusal::Broken(dangling.unwrap_or_else(|| message(&e))),
    })?;
    let patterns = patterns(schema).len().min(FULL_PATTERNS);
    let pattern = PATTERN_BYTES.saturating_add(PATTERN_CACHE_BYTES);
    let bytes = cost
        .saturating_mul(NODE_BYTES)
        .saturating_add(copied(schema).saturating_mul(2))
        .saturating_add(text(schema))
        .saturating_add(patterns.saturating_mul(pattern) as u64);
    Ok((validator, bytes))
}

/// What the crate keeps for one subschema, beside the texts and values it
/// copies.
const NODE_BYTES: u64 = 512;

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

fn build(schema: &Value) -> Result<jsonschema::Validator, ValidationError<'static>> {
    build_within(PATTERN_BYTES, schema)
}

fn build_within(
    pattern_bytes: usize,
    schema: &Value,
) -> Result<jsonschema::Validator, ValidationError<'static>> {
    let mut options = jsonschema::options().should_validate_formats(true);
    if schema.get("$schema").is_none() {
        options = options.with_draft(jsonschema::Draft::Draft202012);
    }
    // Only then: a limit, even a high one, turns off what the crate does to
    // match ordinary patterns faster.
    let count = patterns(schema).len();
    if count > FULL_PATTERNS {
        let share = |bytes: usize| {
            let all = bytes.saturating_mul(FULL_PATTERNS);
            all.checked_div(count).unwrap_or(bytes)
        };
        options = options.with_pattern_options(
            jsonschema::PatternOptions::fancy_regex()
                .size_limit(share(pattern_bytes))
                .dfa_size_limit(share(PATTERN_CACHE_BYTES)),
        );
    }
    // The crate panics on some schemas that hold the same `$id` twice. A new
    // one is refused before; a restored copy may hold anything.
    std::panic::catch_unwind(AssertUnwindSafe(|| options.build(schema)))
        .unwrap_or_else(|_| Err(ValidationError::custom("the validator failed on it")))
}

/// How many different patterns a schema may have before they share the memory
/// of that many.
const FULL_PATTERNS: usize = 10;

/// What the crate allows one pattern: once compiled, and for its matches.
const PATTERN_BYTES: usize = 10 << 20;
const PATTERN_CACHE_BYTES: usize = 2 << 20;

/// The different patterns of a schema.
fn patterns(schema: &Value) -> HashSet<&str> {
    fn read<'a>(node: &'a Value, found: &mut HashSet<&'a str>) {
        found.extend(node.get("pattern").and_then(Value::as_str));
        let names = node.get("patternProperties").and_then(Value::as_object);
        found.extend(names.into_iter().flat_map(|n| n.keys().map(String::as_str)));
        for (_, child) in children(node) {
            read(child, found);
        }
    }
    let mut found = HashSet::new();
    read(schema, &mut found);
    found
}

/// Why the crate refuses a pattern that it takes alone: it is too large
/// beside the others.
fn too_large(error: &ValidationError) -> Option<String> {
    let ValidationErrorKind::Format { format } = error.kind() else {
        return None;
    };
    let alone = serde_json::json!({"pattern": error.instance()});
    (format == "regex" && build(&alone).is_ok()).then(|| {
        format!(
            "too costly to check: past {FULL_PATTERNS} different patterns, those of a schema \
             share {} MiB once compiled, and one takes more than its share: shorten its \
             repetitions, or use fewer patterns",
            PATTERN_BYTES.saturating_mul(FULL_PATTERNS) >> 20
        )
    })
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

    fn total(schema: &serde_json::Value) -> Result<u64, super::Refusal> {
        super::with_refs(schema, super::Scope::All, |_, cost| cost)
    }

    fn listable(schema: &serde_json::Value, value: &serde_json::Value) -> bool {
        super::with_refs(schema, super::Scope::Met, |refs, _| {
            super::listable(refs, schema, value)
        })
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
    /// all those of that name count, as for `$recursiveAnchor`.
    #[test]
    fn a_dynamic_reference_counts_every_target() {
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
        assert!(cost("$dynamicRef", &light, &costly) > cost("$ref", &light, &costly));
        let cost = |anchor: bool, says: &str| {
            total(&json!({
                "$schema": "https://json-schema.org/draft/2019-09/schema",
                "$ref": "b",
                "$defs": {
                    "a": {"$id": "a", "$recursiveAnchor": anchor, "anyOf": costly},
                    "b": {"$id": "b", "$recursiveAnchor": true, "items": {"$recursiveRef": says}}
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

    /// What a loop costs does not depend on where the count comes into it,
    /// nor on the order the schema is written in: each way in counts all that
    /// the loop holds.
    #[test]
    fn a_loop_counts_the_same_from_everywhere() {
        use serde_json::json;
        let held = 7;
        let a = json!({"items": {"$ref": "#/$defs/b"}});
        let b = json!({"items": {"$ref": "#/$defs/a"}, "allOf": vec![json!({}); held]});
        let cost = |first: &str, ways: usize| {
            let (one, two) = if first == "a" { (&a, &b) } else { (&b, &a) };
            let other = if first == "a" { "b" } else { "a" };
            let ways = vec![json!({"$ref": "#/$defs/a"}); ways];
            total(&json!({
                "$defs": {first: one, other: two},
                "properties": {"x": {"$ref": "#/$defs/b"}, "y": {"allOf": ways}}
            }))
            .unwrap()
        };
        for ways in 1..4 {
            assert_eq!(cost("a", ways), cost("b", ways), "{ways}");
            let more = cost("a", ways + 1) - cost("a", ways);
            assert!(more >= held as u64, "{ways}: {more}");
        }
    }

    /// A loop holds what its subschemas spell out, however far below: neither
    /// a name nor a reference has to lead there.
    #[test]
    fn a_loop_counts_what_it_spells_out() {
        use serde_json::json;
        let cost = |held: usize| {
            let inner = json!({"allOf": vec![json!({}); held], "items": {"$ref": "#"}});
            total(&json!({"items": {"items": {"properties": {"a": inner}}}})).unwrap()
        };
        assert_eq!(cost(9) - cost(4), 5);
        // Come back to, it is checked against the values right below too.
        let cost = |held: usize| {
            let own = vec![json!({}); held];
            total(&json!({"allOf": own, "items": {"$ref": "#"}})).unwrap()
        };
        assert_eq!(cost(9) - cost(4), 10);
        // What a loop leads out to counts whole, values below included, and
        // so does another loop.
        let cost = |held: usize, back: serde_json::Value| {
            let own = vec![json!({}); held];
            total(&json!({
                "items": {"$ref": "#"},
                "properties": {"a": {"$ref": "#/$defs/out"}},
                "$defs": {"out": {"items": {"items": {"allOf": own}}, "not": back}}
            }))
            .unwrap()
        };
        assert_eq!(cost(9, json!({})) - cost(4, json!({})), 5);
        let back = json!({"items": {"$ref": "#/$defs/out"}});
        assert_eq!(cost(9, back.clone()) - cost(4, back), 5);
    }

    /// A schema that comes back to itself on the same value is counted, not
    /// followed forever.
    #[test]
    fn a_loop_on_one_value_ends() {
        use serde_json::json;
        let alone = json!({"$ref": "#"});
        assert_eq!(total(&alone), Ok(super::LOOKAHEAD as u64 + 2));
        assert_eq!(check(&alone), Ok(()));
        assert_eq!(verdict(&alone, "1"), []);
        let marked = json!({"$ref": "#", "unevaluatedProperties": false});
        assert!(total(&marked).is_ok());
    }

    /// To know what the others left, the validator goes through them again.
    #[test]
    fn what_is_left_counts_again() {
        use serde_json::json;
        let parts = json!([{"properties": {"a": {}}}, {}]);
        for keyword in ["allOf", "anyOf", "oneOf"] {
            let open = total(&json!({keyword: parts})).unwrap();
            assert_eq!(open, 5, "{keyword}");
            for left in ["unevaluatedProperties", "unevaluatedItems"] {
                // The boolean, twice the parts, and the four places marked:
                // the root, its two parts, and nothing below them.
                let closed = total(&json!({keyword: parts, left: false})).unwrap();
                assert_eq!(closed, open + 1 + (open - 1) + 3, "{keyword} {left}");
            }
        }
        // A reference is not checked again, what it leads to is marked.
        let by_ref = |left| {
            total(&json!({"$ref": "#/$defs/a", "$defs": {"a": {}}, "unevaluatedItems": left}))
        };
        assert_eq!(by_ref(json!(false)), Ok(5));
        // So is what applies to the values below, by the keywords that say
        // which of them are left.
        let below = |keyword: &str| {
            let count = |held: usize| {
                let own = vec![json!({}); held];
                let schema = json!({keyword: {"allOf": own}, "unevaluatedItems": false});
                total(&schema).unwrap()
            };
            count(9) - count(4)
        };
        assert_eq!(below("items"), 10);
        assert_eq!(below("propertyNames"), 5);
        // In a loop too: what it holds is checked twice, and marked.
        let grows = |keyword: &str| {
            let looped = |held: usize| {
                let own = vec![json!({}); held];
                let schema = json!({"allOf": own, "items": {"$ref": "#"}, keyword: false});
                total(&schema).unwrap()
            };
            looped(9) - looped(4)
        };
        assert_eq!(grows("readOnly"), 10);
        assert!(grows("unevaluatedItems") >= 30);
    }

    /// A definition costs what refers to it, and nothing alone.
    #[test]
    fn an_unused_definition_costs_nothing() {
        use serde_json::json;
        for keyword in ["$defs", "definitions"] {
            let schema = json!({
                "$schema": "https://json-schema.org/draft/2019-09/schema",
                keyword: {"a": {"anyOf": [{}, {}, {}]}}
            });
            assert_eq!(total(&schema), Ok(1), "{keyword}");
        }
        // What nothing leads to is still read: a reference to nothing.
        let refused = check(&json!({"$defs": {"a": {"$ref": "#/nowhere"}}})).unwrap_err();
        assert!(refused[0].message.contains("names nothing"), "{refused:?}");
    }

    /// A long `$id` or a long name counts as many times as the validator
    /// copies it, and the bound stops there, that much included.
    #[test]
    fn a_long_name_counts_where_it_repeats() {
        use super::{Refusal, Scope, text, with_refs_within};
        use serde_json::json;
        let by_id = |id: usize, refs: usize| {
            let id = format!("https://example.com/{}", "a".repeat(id));
            json!({"$id": id, "anyOf": vec![json!({"$ref": "#/$defs/x"}); refs], "$defs": {"x": {}}})
        };
        let by_target = |id: usize, refs: usize| {
            let id = format!("https://example.com/{}", "a".repeat(id));
            json!({"anyOf": vec![json!({"$ref": "#/$defs/x"}); refs], "$defs": {"x": {"$id": id}}})
        };
        let by_anchor = |id: usize, anchors: usize| {
            let id = format!("https://example.com/{}", "a".repeat(id));
            let anchors: Vec<_> = (0..anchors)
                .map(|n| json!({"$anchor": format!("n{n}")}))
                .collect();
            json!({"$id": id, "anyOf": anchors})
        };
        let by_field = |name: usize, held: usize| json!({"properties": {"a".repeat(name): {"anyOf": vec![json!({"minimum": 1}); held]}}});
        type Shape<'a> = &'a dyn Fn(usize, usize) -> serde_json::Value;
        let shapes: [Shape; 4] = [&by_id, &by_target, &by_anchor, &by_field];
        for (n, shape) in shapes.into_iter().enumerate() {
            let longer = |times| text(&shape(90, times)) - text(&shape(40, times));
            assert!(longer(12) - longer(4) >= 50 * 8, "shape {n}");
            let schema = shape(40, 4);
            let within = |max| with_refs_within(max, &schema, Scope::All, |_, _| ());
            assert_eq!(within(text(&schema)), Ok(()), "shape {n}");
            let refused = within(text(&schema) - 1).unwrap_err();
            assert!(
                matches!(refused, Refusal::Costly(_)),
                "shape {n}: {refused:?}"
            );
        }
        // Two `$id`s, one in the other: each is resolved, the inner one from
        // the outer.
        let nested = |id: usize| json!({"$id": "a".repeat(id), "items": {"$id": "b".repeat(id)}});
        assert_eq!(text(&nested(90)) - text(&nested(40)), 6 * 100);
    }

    /// The largest form a person may fill is far below the bounds.
    #[test]
    fn a_large_ordinary_form_is_within_the_bounds() {
        use serde_json::json;
        let question = json!({"type": "string", "title": "A question", "enum": ["yes", "no"]});
        let fields: serde_json::Map<_, _> = (0..5_000)
            .map(|n| (format!("question_{n}"), question.clone()))
            .collect();
        let form = json!({
            "$id": "https://example.com/forms/of/the/year.json",
            "properties": {"a_section": {"properties": {"a_part": {"properties": fields}}}}
        });
        assert_eq!(check(&form), Ok(()));
        assert!(super::text(&form) < super::MAX_SCHEMA_TEXT / 4);
    }

    /// Two subschemas with one `$id`: a reference to it is ambiguous, and the
    /// validator may stop there.
    #[test]
    fn an_id_is_taken_once() {
        use serde_json::json;
        let twice = |first: &str, second: &str| {
            json!({
                "$id": "https://example.com/form",
                "$defs": {"a": {"$id": first}, "b/c": [], "d~": {"items": {"$id": second}}}
            })
        };
        for (first, second) in [
            ("x", "x"),
            ("x", "https://example.com/x"),
            ("x", "./y/../x"),
            ("other", "form"),
        ] {
            let errors = check(&twice(first, second)).unwrap_err();
            assert_eq!(errors.len(), 1, "{second}: {errors:?}");
            assert_eq!(errors[0].path, "/$defs/d~0/items", "{second}");
            assert!(errors[0].message.contains("same $id"), "{errors:?}");
        }
        let listed = json!({"$id": "x", "anyOf": [{}, {"$id": "x"}]});
        assert_eq!(check(&listed).unwrap_err()[0].path, "/anyOf/1");
        // Another `$id`, or the word as a name or as data, is not one twice.
        let mut other = twice("x", "y");
        other["$defs"]["b/c"] = json!({"properties": {"$id": {"const": {"$id": "x"}}}});
        assert_eq!(check(&other), Ok(()));
        // Before 2019-09, one that starts with `#` names a place, as an
        // `$anchor` does.
        let anchors = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "$id": "https://example.com/form",
            "definitions": {"a": {"$id": "#a"}, "b": {"$id": "#b"}},
            "allOf": [{"$ref": "#a"}, {"$ref": "#b"}]
        });
        assert_eq!(check(&anchors), Ok(()));
    }

    /// A stored schema with one `$id` twice keeps its verdicts, but where the
    /// validator fails on it.
    #[test]
    fn a_stored_id_taken_twice_never_panics() {
        use super::{Refusal, compile};
        use serde_json::json;
        let schema = |reference: &str| {
            json!({
                "$ref": reference,
                "$defs": {
                    "a": {"$id": "x", "$defs": {"n": {"$anchor": "n", "type": "string"}}},
                    "b": {"$id": "x", "type": "integer"}
                }
            })
        };
        assert_eq!(verdict(&schema("#/$defs/b"), "1"), []);
        assert_eq!(verdict(&schema("#/$defs/b"), r#""a""#)[0].path, "");
        let errors = verdict(&schema("x#n"), r#""a""#);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].message.contains("no longer compiles"),
            "{errors:?}"
        );
        let refused = compile(&schema("x#n")).map(|_| ()).unwrap_err();
        assert!(matches!(refused, Refusal::Broken(_)), "{refused:?}");
    }

    /// Past ten, the patterns of a schema share the memory of ten.
    #[test]
    fn many_patterns_share_their_memory() {
        use super::{build, build_within, too_large};
        use serde_json::json;
        let schema = |patterns: usize| {
            let named: serde_json::Map<_, _> = (0..patterns / 2)
                .map(|n| (format!("^[a-z]+{n}$"), json!({})))
                .collect();
            let own: Vec<_> = (patterns / 2..patterns)
                .map(|n| json!({"pattern": format!("^[a-z]+{n}$")}))
                .collect();
            json!({"patternProperties": named, "allOf": own})
        };
        assert_eq!(super::patterns(&schema(11)).len(), 11);
        assert!(build_within(100, &schema(10)).is_ok());
        let refused = build_within(100, &schema(11)).unwrap_err();
        let why = too_large(&refused).unwrap();
        assert!(why.contains("different patterns"), "{why}");
        assert!(build(&schema(11)).is_ok());
        // A pattern that is none is not one too many.
        let mut broken = schema(11);
        broken["pattern"] = json!("(");
        assert_eq!(too_large(&build(&broken).unwrap_err()), None);
        // The same pattern again is no other one.
        let same = json!({"allOf": vec![json!({"pattern": "^[a-z]+$"}); 40]});
        assert!(build_within(100, &same).is_ok());
    }

    /// A form pays for its compilation once, while it is among those kept.
    #[test]
    fn a_validator_is_kept() {
        use super::{Entry, Kept, MAX_KEPT, MAX_KEPT_BYTES};
        use std::sync::{Arc, Mutex};
        let kept = Kept(Mutex::new(Vec::new()));
        let first = kept.get("{}").unwrap().unwrap();
        let again = kept.get("{}").unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(kept.get("{").is_err());
        assert_eq!(kept.entries().len(), 1);
        assert!(kept.entries()[0].bytes >= super::NODE_BYTES);

        let add = |name: usize, bytes: u64| {
            kept.keep(Entry {
                schema: name.to_string(),
                compiled: Err(String::new()),
                bytes,
            });
        };
        let names = || -> Vec<String> {
            let entries = kept.entries();
            entries.iter().map(|e| e.schema.clone()).collect()
        };
        // The number: the one used last stays, the one before it goes.
        for name in 1..MAX_KEPT {
            add(name, 1);
        }
        assert_eq!(names().len(), MAX_KEPT);
        assert!(kept.find("{}").is_some());
        add(1_000, 1);
        assert_eq!(names().len(), MAX_KEPT);
        assert!(kept.find("1").is_none() && kept.find("2").is_some());
        assert!(kept.find("{}").is_some());
        // The same twice takes one place.
        add(1_000, 1);
        assert_eq!(names().iter().filter(|n| *n == "1000").count(), 1);
        // The memory, to the byte.
        add(1_001, MAX_KEPT_BYTES);
        assert_eq!(names(), ["1001"]);
        add(1_002, 1);
        assert_eq!(names(), ["1002"]);
        add(1_003, MAX_KEPT_BYTES - 1);
        assert_eq!(names(), ["1002", "1003"]);
    }

    /// What serfa counts for a validator it keeps grows with all it holds.
    #[test]
    fn a_kept_validator_counts_its_parts() {
        use serde_json::json;
        let bytes = |schema: serde_json::Value| super::compile(&schema).unwrap().1;
        let plain = bytes(json!({"title": "a"}));
        assert!(bytes(json!({"title": "a".repeat(1_000)})) >= plain + 1_000);
        assert!(bytes(json!({"title": "a", "anyOf": [{}, {}]})) >= plain + 2 * super::NODE_BYTES);
        let pattern = 12 << 20;
        assert!(bytes(json!({"title": "a", "pattern": "a"})) >= plain + pattern);
    }

    /// Reads the references of `schema`, then gives them to `then`.
    fn collected<T>(
        max: u64,
        schema: &serde_json::Value,
        then: impl FnOnce(Result<(), super::Refusal>, &super::Refs) -> T,
    ) -> T {
        use super::{Draft, Place, Refs, Registry, Scope};
        let base = referencing::uri::from_str(super::DEFAULT_BASE).unwrap();
        let draft = Draft::default().detect(schema);
        let resource = draft.create_resource_ref(schema);
        let registry = Registry::new().add(base.as_str(), resource).unwrap();
        let registry = registry.prepare().unwrap();
        let root = Place {
            node: schema,
            draft,
            resolver: registry.resolver(base),
        };
        let mut refs = Refs::default();
        refs.declare(&root);
        let read = refs.collect(max, root, Scope::All);
        then(read, &refs)
    }

    /// The count takes no more steps than it spends: a wide subschema behind
    /// a loop, met again and again, does not make it longer than its budget.
    #[test]
    fn the_count_takes_no_longer_than_its_budget() {
        use serde_json::json;
        for keyword in ["not", "unevaluatedItems"] {
            for (wide, budget) in [(5, 5_000), (50, 5_000), (50, 60)] {
                let many = vec![json!({"$ref": "#/$defs/wide"}); 6];
                let schema = json!({
                    "$ref": "#/$defs/p",
                    "$defs": {
                        "n": {"properties": {"a": {"$ref": "#/$defs/p"}}},
                        "p": {"allOf": [{"$ref": "#/$defs/n"}, {"anyOf": many}], keyword: false},
                        "wide": {
                            "items": {"$ref": "#/$defs/p"},
                            "prefixItems": vec![json!({}); wide],
                            "properties": {"a": {}, "b": {}, "c": {}}
                        }
                    }
                });
                collected(1_000, &schema, |read, refs| {
                    assert_eq!(read, Ok(()));
                    let mut tally = super::Tally::within(budget, &refs.nodes).unwrap();
                    let ends = tally.enter(0, 0).is_some();
                    let (walked, spent) = (tally.walked, budget - tally.left);
                    assert!(
                        0 < walked && walked <= spent,
                        "{keyword} {wide}: {walked} for {spent}"
                    );
                    assert_eq!(ends, budget != 60, "{keyword} {wide}: {spent}");
                });
            }
        }
    }

    /// What the count goes through is bounded before it starts, and a
    /// definition that nothing refers to adds nothing to it.
    #[test]
    fn the_steps_to_count_are_bounded_too() {
        use serde_json::json;
        // Each dynamic reference may lead to every anchor.
        let schema = |anchors: usize, used: bool| {
            let any: Vec<_> = (0..anchors)
                .map(|n| json!({"$id": format!("n{n}"), "$dynamicAnchor": "a"}))
                .collect();
            let refs = vec![json!({"$dynamicRef": "#a"}); 10];
            let mut schema = json!({"$defs": {
                "any": {"anyOf": any},
                "r": {"$id": "r", "$dynamicAnchor": "a", "allOf": refs}
            }});
            if used {
                schema["$ref"] = json!("r");
            }
            schema
        };
        // 1 for the root, 10 for `allOf`, 10 each for `r` and the others. The 9
        // of `any` itself come after, and are not limited.
        let steps = |max, used| {
            collected(max, &schema(9, used), |read, refs| {
                (read.is_ok(), refs.steps)
            })
        };
        assert_eq!(steps(111, true), (true, 111 + 9));
        assert!(!steps(110, true).0);
        // 9 for the others, 10 for `allOf`, and one target each.
        assert_eq!(steps(0, false), (true, 9 + 10 + 10));
    }
}
