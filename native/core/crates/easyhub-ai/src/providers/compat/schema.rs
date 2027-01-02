//! Tool input schemas on a wire (`lib/claude-bridge-schema.mjs
//! acceptedWireTools`). A schema the wire accepts as written is sent as
//! written (byte-identical, so the prompt cache holds). Only a schema that
//! fails validation is repaired — draft-07/04 constructs lowered to 2020-12
//! (tuple `items`, `definitions`, `dependencies`, boolean exclusive bounds,
//! keywords beside `$ref`) and a missing root `type` filled in — and
//! re-validated; what still fails is left out and reported.
//!
//! "Accepted" means: valid under the JSON Schema 2020-12 meta-schema, every
//! `$ref` resolvable, and the wire's root rule. `$schema` is not validated
//! against: the provider reads the keywords, not the dialect.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use easyhub_core_api::domain::provider::RequestOptions;
use easyhub_core_api::domain::provider::ToolDefinition;
use easyhub_core_api::domain::provider::ToolExclusionReport;
use easyhub_protocol::{JsonObject, JsonValue};
use serde_json::json;

use super::ajv_meta;

/// The root rule of a wire.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Rule {
    /// Object root, no root combinators.
    Anthropic,
    /// Object root.
    OpenAi,
    /// Object root, or no type at all.
    Gemini,
}

/// Why a schema is unacceptable: a JSON pointer into it and the reason.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Problem {
    pub pointer: String,
    pub reason: String,
}

fn problem(pointer: impl Into<String>, reason: impl Into<String>) -> Problem {
    Problem { pointer: pointer.into(), reason: reason.into() }
}

/// A tool left out of a request, with the report the agent loop records.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ToolExclusion {
    pub name: String,
    pub index: usize,
    pub pointer: String,
    pub reason: String,
    pub message: String,
}

const MAP_KEYS: [&str; 5] = ["properties", "patternProperties", "$defs", "definitions", "dependentSchemas"];
const NODE_KEYS: [&str; 11] =
    ["items", "additionalProperties", "unevaluatedItems", "unevaluatedProperties", "contains", "propertyNames", "not", "if", "then", "else", "contentSchema"];
const LIST_KEYS: [&str; 4] = ["prefixItems", "allOf", "anyOf", "oneOf"];
const ROOT_FORBIDDEN_KEYS: [&str; 4] = ["anyOf", "oneOf", "allOf", "not"];
// WHY: bounds recursive schema property-name validation against hostile deeply nested MCP schemas.
const MAX_SCHEMA_PROPERTY_DEPTH: usize = 64;
// WHY: Anthropic Messages API rejects tool schema property names longer than 64 chars or outside `[a-zA-Z0-9_.-]`.
const MAX_ANTHROPIC_PROPERTY_NAME_BYTES: usize = 64;

/// Carries OpenAPI's type-level `nullable` into JSON Schema without weakening
/// sibling constraints such as `enum`. Literal values and property names are not schemas.
pub(crate) fn lower_openapi_nullable(schema: &mut JsonValue) {
    let Some(map) = schema.as_object_mut() else { return };
    if map.get("nullable") == Some(&JsonValue::Bool(true))
        && let Some(kind) = map.get("type").and_then(JsonValue::as_str)
        && kind != "null"
    {
        let types = json!([kind, "null"]);
        map.insert("type".into(), types);
        map.shift_remove("nullable");
    }
    for (key, value) in map {
        if MAP_KEYS.contains(&key.as_str()) || key == "dependencies" {
            if let Some(children) = value.as_object_mut() {
                children.values_mut().for_each(lower_openapi_nullable);
            }
        } else if LIST_KEYS.contains(&key.as_str()) || (key == "items" && value.is_array()) {
            if let Some(children) = value.as_array_mut() {
                children.iter_mut().for_each(lower_openapi_nullable);
            }
        } else if NODE_KEYS.contains(&key.as_str()) || key == "additionalItems" {
            lower_openapi_nullable(value);
        }
    }
}

pub(crate) fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

#[derive(Clone, Copy)]
struct Lowering {
    drop_ref_siblings: bool,
    rename_defs: bool,
}

fn is_resource_id(node: &JsonObject) -> bool {
    node.get("$id").and_then(JsonValue::as_str).is_some_and(|id| !id.starts_with('#'))
}

/// `#/definitions` → `#/$defs` for the first occurrence that names the table
/// itself (followed by `/` or the end).
fn rewrite_ref(reference: &str) -> String {
    const OLD: &str = "#/definitions";
    let Some(at) = reference.find(OLD) else {
        return reference.to_owned();
    };
    let end = at + OLD.len();
    if reference[end..].is_empty() || reference[end..].starts_with('/') {
        format!("{}#/$defs{}", &reference[..at], &reference[end..])
    } else {
        reference.to_owned()
    }
}

fn translate_map(map: &JsonObject, ptr: &str, ctx: Lowering) -> Result<JsonValue, Problem> {
    let mut out = JsonObject::new();
    for (name, child) in map {
        out.insert(name.clone(), translate(child, &format!("{ptr}/{}", escape_pointer(name)), false, ctx)?);
    }
    Ok(JsonValue::Object(out))
}

fn translate_list(list: &[JsonValue], ptr: &str, ctx: Lowering) -> Result<JsonValue, Problem> {
    list.iter().enumerate().map(|(i, child)| translate(child, &format!("{ptr}/{i}"), false, ctx)).collect::<Result<Vec<_>, _>>().map(JsonValue::Array)
}

/// The standard draft-07 → 2020-12 keyword mapping, applied recursively.
fn translate(node: &JsonValue, ptr: &str, is_root: bool, ctx: Lowering) -> Result<JsonValue, Problem> {
    let JsonValue::Object(node) = node else {
        return Ok(node.clone());
    };
    let resource = is_root || is_resource_id(node);
    let tuple = node.get("items").is_some_and(JsonValue::is_array);
    let mut out = JsonObject::new();
    let mut legacy_defs: Option<(JsonValue, String)> = None;
    // Draft-07 ignores every keyword beside `$ref`; 2020-12 evaluates them. Only
    // the reference (and `definitions`, which a pointer ref may still resolve
    // into) is kept, so the translated schema accepts what the original did.
    let is_ref = ctx.drop_ref_siblings && node.get("$ref").is_some_and(JsonValue::is_string);
    for (key, value) in node {
        if is_ref && key != "$ref" && key != "definitions" {
            continue;
        }
        let at = format!("{ptr}/{}", escape_pointer(key));
        // Draft-04 boolean bounds: `minimum: n, exclusiveMinimum: true` is
        // 2020-12's `exclusiveMinimum: n`; `false` is the default.
        if matches!(key.as_str(), "exclusiveMinimum" | "exclusiveMaximum")
            && let JsonValue::Bool(flag) = value
        {
            let bound = if key == "exclusiveMinimum" { "minimum" } else { "maximum" };
            if *flag && let Some(n) = node.get(bound).filter(|n| n.is_number()) {
                out.insert(key.clone(), n.clone());
            }
            continue;
        }
        if value.is_number()
            && ((key == "minimum" && node.get("exclusiveMinimum") == Some(&JsonValue::Bool(true)))
                || (key == "maximum" && node.get("exclusiveMaximum") == Some(&JsonValue::Bool(true))))
        {
            continue;
        }
        match (key.as_str(), value) {
            ("items", JsonValue::Array(list)) if tuple => {
                if node.contains_key("prefixItems") {
                    return Err(problem(at, "tuple \"items\" array conflicts with \"prefixItems\""));
                }
                out.insert("prefixItems".into(), translate_list(list, &at, ctx)?);
            }
            ("additionalItems", _) if tuple => {
                out.insert("items".into(), translate(value, &at, false, ctx)?);
            }
            ("dependencies", JsonValue::Object(deps)) => {
                if node.contains_key("dependentRequired") || node.contains_key("dependentSchemas") {
                    return Err(problem(at, "\"dependencies\" conflicts with dependentRequired/dependentSchemas"));
                }
                for (name, dep) in deps {
                    let target = if dep.is_array() { "dependentRequired" } else { "dependentSchemas" };
                    let lowered = if dep.is_array() { dep.clone() } else { translate(dep, &format!("{at}/{}", escape_pointer(name)), false, ctx)? };
                    out.entry(target.to_owned())
                        .or_insert_with(|| JsonValue::Object(JsonObject::new()))
                        .as_object_mut()
                        .expect("an object was just inserted")
                        .insert(name.clone(), lowered);
                }
            }
            ("definitions", JsonValue::Object(defs)) if resource && ctx.rename_defs => {
                legacy_defs = Some((translate_map(defs, &at, ctx)?, at));
            }
            ("$ref", JsonValue::String(reference)) => {
                let reference = if ctx.rename_defs { rewrite_ref(reference) } else { reference.clone() };
                out.insert(key.clone(), reference.into());
            }
            (k, JsonValue::Object(map)) if MAP_KEYS.contains(&k) => {
                out.insert(key.clone(), translate_map(map, &at, ctx)?);
            }
            (k, _) if NODE_KEYS.contains(&k) => {
                out.insert(key.clone(), translate(value, &at, false, ctx)?);
            }
            (k, JsonValue::Array(list)) if LIST_KEYS.contains(&k) => {
                out.insert(key.clone(), translate_list(list, &at, ctx)?);
            }
            _ => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some((defs, at)) = legacy_defs {
        if out.contains_key("$defs") {
            return Err(problem(at, "\"definitions\" and \"$defs\" are both present"));
        }
        out.insert("$defs".into(), defs);
    }
    Ok(JsonValue::Object(out))
}

fn ensure_object_properties(obj: &mut JsonObject) {
    if !obj.contains_key("properties") && !ROOT_FORBIDDEN_KEYS.iter().any(|k| obj.contains_key(*k)) {
        obj.insert("properties".into(), json!({}));
    }
}

fn repair_root(schema: JsonValue) -> JsonValue {
    let JsonValue::Object(mut map) = schema else {
        return schema;
    };
    match map.get("type") {
        Some(JsonValue::Array(types)) if types.iter().any(|t| t == "object") => {
            map.insert("type".into(), "object".into());
            ensure_object_properties(&mut map);
            JsonValue::Object(map)
        }
        Some(JsonValue::String(kind)) if kind == "object" => {
            ensure_object_properties(&mut map);
            JsonValue::Object(map)
        }
        Some(_) => JsonValue::Object(map),
        None if map.contains_key("$ref") => JsonValue::Object(map),
        None => {
            let mut out = JsonObject::new();
            out.insert("type".into(), "object".into());
            out.extend(map);
            ensure_object_properties(&mut out);
            JsonValue::Object(out)
        }
    }
}

/// Whether any `$ref` points into a draft-07 `#/definitions` table.
fn refs_into_definitions(node: &JsonValue) -> bool {
    match node {
        JsonValue::Array(list) => list.iter().any(refs_into_definitions),
        JsonValue::Object(map) => map.iter().any(|(key, value)| {
            (key == "$ref" && value.as_str().is_some_and(|r| r.strip_prefix("#/definitions").is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))))
                || refs_into_definitions(value)
        }),
        _ => false,
    }
}

/// Only a schema that declares draft-07/04 gets draft-07 `$ref` semantics
/// (keywords beside `$ref` ignored); otherwise siblings are real constraints.
fn declares_legacy_draft(schema: Option<&JsonValue>) -> bool {
    schema.and_then(JsonValue::as_str).is_some_and(|s| ["draft-04", "draft-05", "draft-06", "draft-07"].iter().any(|d| s.contains(d)))
}

/// The lowered copy of a tool input schema for `rule`, or `None` when it
/// cannot be lowered. Never mutates its input.
pub fn repaired_tool_input_schema(input: &JsonValue, rule: Rule) -> Option<JsonValue> {
    let JsonValue::Object(map) = input else {
        return None;
    };
    let mut rest = map.clone();
    let declared = rest.shift_remove("$schema");
    let rest = JsonValue::Object(rest);
    let lowered =
        translate(&rest, "", true, Lowering { drop_ref_siblings: declares_legacy_draft(declared.as_ref()), rename_defs: refs_into_definitions(&rest) }).ok()?;
    Some(if rule == Rule::Gemini { lowered } else { repair_root(lowered) })
}

fn assert_valid_2020_12(schema: &JsonValue) -> Result<(), Problem> {
    // Worded as Ajv words it: the text reaches the user and the model (`ajv_meta`).
    if let Some(error) = ajv_meta::first_error(schema) {
        return Err(problem(error.pointer, format!("not a valid JSON Schema 2020-12 schema: {}", error.message)));
    }
    jsonschema::draft202012::new(schema).map(|_| ()).map_err(|error| ajv_meta::compile_problem(schema, &error.to_string()))
}

fn assert_object_root(schema: &JsonValue, rule: Rule) -> Result<(), Problem> {
    let label = if rule == Rule::Anthropic { "Anthropic input_schema root" } else { "the input schema root" };
    let ty = schema.get("type");
    if rule == Rule::Gemini && ty.is_none() {
        return Ok(());
    }
    if ty != Some(&JsonValue::String("object".into())) {
        return Err(problem("/type", format!("{label} must have type \"object\"")));
    }
    if rule != Rule::Anthropic {
        return Ok(());
    }
    for key in ROOT_FORBIDDEN_KEYS {
        if schema.get(key).is_some() {
            return Err(problem(format!("/{key}"), format!("Anthropic input_schema does not allow a root \"{key}\"")));
        }
    }
    Ok(())
}

fn is_valid_anthropic_property_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_ANTHROPIC_PROPERTY_NAME_BYTES && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Single-pass fail-closed check of `properties` keys for Anthropic (`^[a-zA-Z0-9_.-]{1,64}$`),
/// walking only schema positions up to [`MAX_SCHEMA_PROPERTY_DEPTH`] and skipping literal keywords
/// (`const`, `enum`, `default`, `examples`).
fn assert_anthropic_property_names(node: &JsonValue, ptr: &str, depth: usize) -> Result<(), Problem> {
    if depth > MAX_SCHEMA_PROPERTY_DEPTH {
        return Err(problem(ptr, format!("Anthropic input_schema exceeds maximum nesting depth of {MAX_SCHEMA_PROPERTY_DEPTH}")));
    }
    let Some(map) = node.as_object() else {
        return Ok(());
    };
    for (key, value) in map {
        if matches!(key.as_str(), "const" | "enum" | "default" | "examples") {
            continue;
        }
        if key == "properties" {
            if let Some(props) = value.as_object() {
                for (prop_name, prop_schema) in props {
                    let prop_ptr = format!("{ptr}/properties/{}", escape_pointer(prop_name));
                    if !is_valid_anthropic_property_name(prop_name) {
                        return Err(problem(
                            prop_ptr,
                            format!("Anthropic input_schema property name {prop_name:?} must match ^[a-zA-Z0-9_.-]{{1,{MAX_ANTHROPIC_PROPERTY_NAME_BYTES}}}$"),
                        ));
                    }
                    assert_anthropic_property_names(prop_schema, &prop_ptr, depth + 1)?;
                }
            }
        } else if MAP_KEYS.contains(&key.as_str()) || key == "dependencies" {
            if let Some(children) = value.as_object() {
                for (child_key, child_schema) in children {
                    let child_ptr = format!("{ptr}/{}/{}", escape_pointer(key), escape_pointer(child_key));
                    assert_anthropic_property_names(child_schema, &child_ptr, depth + 1)?;
                }
            }
        } else if LIST_KEYS.contains(&key.as_str()) || (key == "items" && value.is_array()) {
            if let Some(children) = value.as_array() {
                for (index, child_schema) in children.iter().enumerate() {
                    let child_ptr = format!("{ptr}/{}/{index}", escape_pointer(key));
                    assert_anthropic_property_names(child_schema, &child_ptr, depth + 1)?;
                }
            }
        } else if NODE_KEYS.contains(&key.as_str()) || key == "additionalItems" {
            let child_ptr = format!("{ptr}/{}", escape_pointer(key));
            assert_anthropic_property_names(value, &child_ptr, depth + 1)?;
        }
    }
    Ok(())
}

/// Why `schema` is not accepted as written on a `rule` wire.
pub(crate) fn wire_problem(schema: &JsonValue, rule: Rule) -> Option<Problem> {
    let JsonValue::Object(map) = schema else {
        return Some(problem("", "the input schema must be a JSON object schema"));
    };
    let mut rest = map.clone();
    rest.shift_remove("$schema");
    let rest = JsonValue::Object(rest);
    let checked = assert_valid_2020_12(&rest).and_then(|()| assert_object_root(&rest, rule));
    let checked = if rule == Rule::Anthropic { checked.and_then(|()| assert_anthropic_property_names(&rest, "", 0)) } else { checked };
    checked.err()
}

/// The schema to send for a tool on a `rule` wire: the input itself when it is
/// accepted as written (with `"properties": {}` ensured on non-Gemini object roots
/// that omit `properties`), else its lowered copy; `Err` when broken even after
/// lowering.
pub fn wire_input_schema(input: &JsonValue, rule: Rule) -> Result<JsonValue, Problem> {
    let Some(problem) = wire_problem(input, rule) else {
        let mut accepted = input.clone();
        if rule != Rule::Gemini
            && let JsonValue::Object(map) = &mut accepted
            && map.get("type") == Some(&JsonValue::String("object".into()))
        {
            ensure_object_properties(map);
        }
        return Ok(accepted);
    };
    match repaired_tool_input_schema(input, rule) {
        Some(repaired) => match wire_problem(&repaired, rule) {
            None => Ok(repaired),
            Some(remaining) => Err(remaining),
        },
        None => Err(problem),
    }
}

/// Verdicts by `(tag, schema hash)`, each with the schema it was made for: a lookup hashes the schema in place instead of
/// writing it out as text per tool per request, and a hit is confirmed by comparing the schema itself.
type Verdicts<T> = HashMap<(T, u64), Vec<(JsonValue, Result<JsonValue, Problem>)>>;

/// The order-sensitive hash of `value`: two schemas that differ only in key order are different keys, as their texts were
/// (the verdict keeps the order it was given).
fn schema_hash(value: &JsonValue) -> u64 {
    use std::hash::Hash as _;
    use std::hash::Hasher as _;
    fn feed(value: &JsonValue, h: &mut std::collections::hash_map::DefaultHasher) {
        match value {
            JsonValue::Null => 0u8.hash(h),
            JsonValue::Bool(b) => (1u8, *b).hash(h),
            JsonValue::Number(n) => (2u8, n).hash(h),
            JsonValue::String(text) => (3u8, text).hash(h),
            JsonValue::Array(list) => {
                (4u8, list.len()).hash(h);
                list.iter().for_each(|item| feed(item, h));
            }
            JsonValue::Object(map) => {
                (5u8, map.len()).hash(h);
                for (key, item) in map {
                    key.hash(h);
                    feed(item, h);
                }
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    feed(value, &mut h);
    h.finish()
}

/// `a` and `b` are the same schema with their keys in the same order (`==` on a preserve-order map ignores the order).
fn same_schema(a: &JsonValue, b: &JsonValue) -> bool {
    match (a, b) {
        (JsonValue::Array(x), JsonValue::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_schema(x, y)),
        (JsonValue::Object(x), JsonValue::Object(y)) => x.len() == y.len() && x.iter().zip(y).all(|((kx, vx), (ky, vy))| kx == ky && same_schema(vx, vy)),
        (JsonValue::Array(_) | JsonValue::Object(_), _) | (_, JsonValue::Array(_) | JsonValue::Object(_)) => false,
        _ => a == b,
    }
}

/// The verdict on `schema` under `tag` from `memo`, else made by `make` and kept (the memo is cleared past `MEMO_LIMIT`).
/// Returns `(verdict, cache_hit)`.
fn memoized<T: Eq + std::hash::Hash>(
    memo: &RwLock<Verdicts<T>>,
    tag: T,
    schema: &JsonValue,
    make: impl FnOnce() -> Result<JsonValue, Problem>,
) -> (Result<JsonValue, Problem>, bool) {
    let key = (tag, schema_hash(schema));
    let found = memo.read().ok().and_then(|m| m.get(&key).and_then(|row| row.iter().find(|(kept, _)| same_schema(kept, schema)).map(|(_, v)| v.clone())));
    if let Some(found) = found {
        return (found, true);
    }
    let verdict = make();
    if let Ok(mut memo) = memo.write() {
        if memo.len() >= MEMO_LIMIT {
            memo.clear();
        }
        memo.entry(key).or_default().push((schema.clone(), verdict.clone()));
    }
    (verdict, false)
}

/// The report for a tool left out of request `tools[index]` for `problem`
/// (`reportInvalidTool`); `source` prefixes the message (which route and kind of tool).
pub(crate) fn exclusion(name: &str, index: usize, problem: Problem, source: &str) -> ToolExclusion {
    let Problem { pointer, reason } = problem;
    let at = if pointer.is_empty() { "/".to_owned() } else { pointer };
    let message = format!("{source} \"{name}\" (tools[{index}]) excluded: invalid input schema at \"{at}\": {reason}");
    ToolExclusion { name: name.to_owned(), index, pointer: at, reason, message }
}

#[derive(Default)]
struct SchemaProcessState {
    warned: Mutex<HashSet<String>>,
    memo: SchemaMemo,
}

/// `warned` (`claude-bridge-schema.mjs:382`) plus the process-wide shared schema validator memo,
/// both cleared together by [`reset_warned`] during replay state resets.
static WARNED: LazyLock<SchemaProcessState> = LazyLock::new(SchemaProcessState::default);

/// No exclusion logged yet and no cached schema verdicts, as in a new process.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn reset_warned() {
    WARNED.warned.lock().unwrap_or_else(PoisonError::into_inner).clear();
    WARNED.memo.clear();
}

/// Where an adapter reports a tool it leaves out (`opts.onToolExcluded`): the request's sink, else
/// the log, as Node's default `console.warn`.
pub(crate) fn report_exclusion(options: &RequestOptions, found: ToolExclusion) {
    match &options.on_tool_excluded {
        Some(sink) => {
            sink.report(ToolExclusionReport { name: found.name, index: found.index, pointer: found.pointer, reason: found.reason, message: found.message })
        }
        None => {
            // Node's `console.warn` fires once per distinct message (`warned`).
            if WARNED.warned.lock().unwrap_or_else(PoisonError::into_inner).insert(found.message.clone()) {
                easyhub_rt::node_console_warn!("{}", found.message);
            }
        }
    }
}

/// Cache hit/miss counters for [`SchemaMemo`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchemaMemoStats {
    pub hits: u64,
    pub misses: u64,
}

/// Verdicts by schema and rule: validating a schema compiles it, which a
/// request would repeat for every tool on every turn.
#[derive(Default, Debug)]
pub struct SchemaMemo {
    verdicts: RwLock<Verdicts<Rule>>,
    hits: AtomicU64,
    misses: AtomicU64,
}

// WHY: Bound process-wide memoized schema verdicts so distinct MCP tools stay cached across turns without unbounded growth.
const MEMO_LIMIT: usize = 512;

/// Process-wide shared [`SchemaMemo`] used across OpenAI and Anthropic request builders to avoid
/// re-compiling JSON Schema 2020-12 validators on every turn.
pub fn shared_schema_memo() -> &'static SchemaMemo {
    &WARNED.memo
}

impl SchemaMemo {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn clear(&self) {
        if let Ok(mut verdicts) = self.verdicts.write() {
            verdicts.clear();
        }
        self.hits.store(0, Ordering::Relaxed);
        self.misses.store(0, Ordering::Relaxed);
    }

    pub fn stats(&self) -> SchemaMemoStats {
        SchemaMemoStats { hits: self.hits.load(Ordering::Relaxed), misses: self.misses.load(Ordering::Relaxed) }
    }

    pub fn verdict(&self, schema: &JsonValue, rule: Rule) -> Result<JsonValue, Problem> {
        let (verdict, hit) = memoized(&self.verdicts, rule, schema, || wire_input_schema(schema, rule));
        if hit {
            self.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        verdict
    }

    /// `tools` with each unacceptable one left out (reported through
    /// `excluded`) and each repairable one carrying its lowered schema. A tool
    /// without a schema (`Null`) is sent as written. `source` prefixes the
    /// report (which route and kind of tool).
    pub fn accepted_wire_tools(&self, tools: &[ToolDefinition], rule: Rule, source: &str, excluded: &mut dyn FnMut(ToolExclusion)) -> Vec<ToolDefinition> {
        self.accepted_wire_tools_except(tools, rule, source, excluded, &|_| false)
    }

    /// [`accepted_wire_tools`](Self::accepted_wire_tools) where a tool `exempt` names is sent as
    /// written, with no schema check (it goes out without a JSON schema, `isExempt`). A report's
    /// `index` is the tool's place in `tools` whole.
    pub fn accepted_wire_tools_except(
        &self,
        tools: &[ToolDefinition],
        rule: Rule,
        source: &str,
        excluded: &mut dyn FnMut(ToolExclusion),
        exempt: &dyn Fn(&ToolDefinition) -> bool,
    ) -> Vec<ToolDefinition> {
        let mut out = Vec::with_capacity(tools.len());
        for (index, tool) in tools.iter().enumerate() {
            if tool.input_schema.is_null() || exempt(tool) {
                out.push(tool.clone());
                continue;
            }
            match self.verdict(&tool.input_schema, rule) {
                Ok(schema) => out.push(ToolDefinition { input_schema: schema, ..tool.clone() }),
                Err(problem) => excluded(exclusion(&tool.name, index, problem, source)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, schema: JsonValue) -> ToolDefinition {
        ToolDefinition { name: name.into(), description: String::new(), input_schema: schema, defer_loading: false, freeform: None }
    }

    /// The memo's key is the schema itself in its key order, not its text: the same schema with its keys reordered is a
    /// different entry and keeps its own order, and a repeated schema is a hit.
    #[test]
    fn the_memo_tells_apart_key_order_and_hits_a_repeat() {
        let a = json!({ "type": "object", "properties": { "x": { "type": "string" }, "y": { "type": "number" } } });
        let b = json!({ "type": "object", "properties": { "y": { "type": "number" }, "x": { "type": "string" } } });
        assert_eq!(a, b, "preserve-order maps compare without order");
        assert!(!same_schema(&a, &b));
        assert_ne!(schema_hash(&a), schema_hash(&b));
        assert!(same_schema(&a, &a.clone()) && schema_hash(&a) == schema_hash(&a.clone()));
        assert_ne!(schema_hash(&json!([1, [2]])), schema_hash(&json!([[1], 2])));
        let memo = SchemaMemo::default();
        let order = |v: &JsonValue| v["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(order(&memo.verdict(&a, Rule::Anthropic).unwrap()), ["x", "y"]);
        assert_eq!(order(&memo.verdict(&b, Rule::Anthropic).unwrap()), ["y", "x"]);
        assert_eq!(order(&memo.verdict(&a, Rule::Anthropic).unwrap()), ["x", "y"]);
        assert_eq!(memo.verdicts.read().unwrap().values().map(Vec::len).sum::<usize>(), 2);
    }

    fn accept(tools: &[ToolDefinition], rule: Rule) -> (Vec<ToolDefinition>, Vec<ToolExclusion>) {
        let mut report = Vec::new();
        let out = SchemaMemo::default().accepted_wire_tools(tools, rule, "[t] tool", &mut |e| report.push(e));
        (out, report)
    }

    #[test]
    fn an_accepted_schema_is_sent_as_written() {
        let schema = json!({"type":"object","properties":{"b":{"type":"string"},"a":{"type":"integer"}},"required":["a"]});
        let (out, report) = accept(&[tool("t", schema.clone())], Rule::OpenAi);
        assert!(report.is_empty());
        assert_eq!(out[0].input_schema, schema);
        let keys: Vec<_> = out[0].input_schema["properties"].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["b", "a"], "key order is the cache prefix");
    }

    #[test]
    fn draft_07_constructs_are_lowered() {
        let schema = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "definitions": {"n": {"type": "number", "minimum": 0, "exclusiveMinimum": true}},
            "properties": {
                "pair": {"type": "array", "items": [{"type":"string"},{"type":"number"}], "additionalItems": false},
                "n": {"$ref": "#/definitions/n", "description": "ignored beside $ref"},
            },
            "dependencies": {"pair": ["n"]},
        });
        let (out, report) = accept(&[tool("t", schema)], Rule::OpenAi);
        assert!(report.is_empty(), "{report:?}");
        let lowered = &out[0].input_schema;
        assert!(lowered.get("definitions").is_none());
        assert_eq!(lowered["$defs"]["n"], json!({"type": "number", "exclusiveMinimum": 0}));
        assert_eq!(lowered["properties"]["n"], json!({"$ref": "#/$defs/n"}));
        assert_eq!(lowered["properties"]["pair"], json!({"type": "array", "prefixItems": [{"type":"string"},{"type":"number"}], "items": false}));
        assert_eq!(lowered["dependentRequired"], json!({"pair": ["n"]}));
    }

    #[test]
    fn a_missing_root_type_is_filled_and_a_broken_schema_is_left_out() {
        let (out, report) = accept(
            &[
                tool("loose", json!({"description": "no type"})),
                tool("broken", json!({"type": "object", "properties": {"x": {"$ref": "#/$defs/missing"}}})),
                tool("array", json!({"type": "array"})),
                tool("bare", JsonValue::Null),
            ],
            Rule::OpenAi,
        );
        let names: Vec<_> = out.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["loose", "bare"]);
        assert_eq!(out[0].input_schema, json!({"type": "object", "description": "no type", "properties": {}}));
        let reported: Vec<_> = report.iter().map(|e| (e.name.as_str(), e.index)).collect();
        assert_eq!(reported, [("broken", 1), ("array", 2)]);
        assert!(report[1].message.starts_with("[t] tool \"array\" (tools[2]) excluded: invalid input schema at"));
    }

    /// `opts.onToolExcluded`: a tool a request leaves out is reported to the request's sink, with
    /// every field of the report.
    #[test]
    fn an_exclusion_goes_to_the_requests_sink() {
        use std::sync::Arc;
        use std::sync::Mutex;

        use easyhub_core_api::domain::provider::ToolExclusionSink;

        let seen = Arc::new(Mutex::new(Vec::<ToolExclusionReport>::new()));
        let into = Arc::clone(&seen);
        let options = RequestOptions {
            on_tool_excluded: Some(ToolExclusionSink(Arc::new(move |report: ToolExclusionReport| {
                into.lock().unwrap().push(report);
            }))),
            ..RequestOptions::default()
        };
        let problem = Problem { pointer: String::new(), reason: "why".into() };
        report_exclusion(&options, exclusion("t", 2, problem, "[x] tool"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].name.as_str(), seen[0].index, seen[0].pointer.as_str(), seen[0].reason.as_str()), ("t", 2, "/", "why"));
        assert_eq!(seen[0].message, "[x] tool \"t\" (tools[2]) excluded: invalid input schema at \"/\": why");
    }

    #[test]
    fn the_anthropic_rule_forbids_root_combinators() {
        let schema = json!({"type": "object", "anyOf": [{"required": ["a"]}, {"required": ["b"]}]});
        assert!(accept(&[tool("t", schema.clone())], Rule::OpenAi).1.is_empty());
        let (out, report) = accept(&[tool("t", schema)], Rule::Anthropic);
        assert!(out.is_empty());
        assert_eq!(report[0].pointer, "/anyOf");
    }

    #[test]
    fn the_anthropic_rule_pre_gates_invalid_property_names_and_skips_literals() {
        let bad = json!({
            "type": "object",
            "properties": {
                "pipeline": {
                    "type": "object",
                    "properties": {
                        "$vectorSearch": { "type": "object" }
                    }
                }
            }
        });
        assert!(accept(&[tool("mongo", bad.clone())], Rule::OpenAi).1.is_empty());
        let (out, report) = accept(&[tool("mongo", bad)], Rule::Anthropic);
        assert!(out.is_empty());
        assert_eq!(report[0].pointer, "/properties/pipeline/properties/$vectorSearch");

        let too_long = json!({
            "type": "object",
            "properties": {
                "a".repeat(65): { "type": "string" }
            }
        });
        assert!(accept(&[tool("long_key", too_long)], Rule::Anthropic).0.is_empty());

        // Literal values inside const/enum/default/examples are not property definitions.
        let literal_ok = json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["$vectorSearch"],
                    "default": "$vectorSearch",
                    "examples": [{ "properties": { "$not_a_schema": 1 } }]
                }
            }
        });
        assert_eq!(accept(&[tool("ok_literal", literal_ok)], Rule::Anthropic).0.len(), 1);
    }

    #[test]
    fn anthropic_property_gate_fails_closed_past_max_depth() {
        let mut deep = json!({"type": "string"});
        for _ in 0..70 {
            deep = json!({"type": "object", "properties": {"a": deep}});
        }
        let (out, report) = accept(&[tool("deep", deep)], Rule::Anthropic);
        assert!(out.is_empty());
        assert!(report[0].reason.contains("maximum nesting depth"), "{}", report[0].reason);
    }

    #[test]
    fn accepted_object_root_without_properties_gets_empty_properties_for_non_gemini_wires() {
        let bare_object = json!({"type": "object"});
        assert_eq!(wire_input_schema(&bare_object, Rule::Anthropic).unwrap(), json!({"type": "object", "properties": {}}));
        assert_eq!(wire_input_schema(&bare_object, Rule::OpenAi).unwrap(), json!({"type": "object", "properties": {}}));
        assert_eq!(wire_input_schema(&bare_object, Rule::Gemini).unwrap(), bare_object);

        let closed_object = json!({"type": "object", "additionalProperties": false});
        assert_eq!(wire_input_schema(&closed_object, Rule::Anthropic).unwrap(), json!({"type": "object", "additionalProperties": false, "properties": {}}));

        // Root combinator schemas accepted on OpenAI must not receive synthetic empty properties.
        let combinator = json!({"type": "object", "anyOf": [{"required": ["a"]}, {"required": ["b"]}]});
        assert_eq!(wire_input_schema(&combinator, Rule::OpenAi).unwrap(), combinator);
    }

    #[test]
    fn shared_schema_memo_caches_across_openai_and_anthropic_requests() {
        let memo = SchemaMemo::default();
        let schema = json!({
            "type": "object",
            "properties": { "query": { "type": "string" } },
            "required": ["query"]
        });
        let defs = vec![tool("search", schema.clone())];

        // First OpenAI and Anthropic passes miss once each (distinct Rule keys).
        let _ = memo.accepted_wire_tools(&defs, Rule::OpenAi, "[openai] tool", &mut |_| {});
        let _ = memo.verdict(&schema, Rule::Anthropic).unwrap();
        assert_eq!(memo.stats(), SchemaMemoStats { hits: 0, misses: 2 });

        // Subsequent OpenAI and Anthropic turns hit the shared memo without re-validating.
        let _ = memo.accepted_wire_tools(&defs, Rule::OpenAi, "[openai] tool", &mut |_| {});
        let _ = memo.verdict(&schema, Rule::Anthropic).unwrap();
        assert_eq!(memo.stats(), SchemaMemoStats { hits: 2, misses: 2 });
    }
}
