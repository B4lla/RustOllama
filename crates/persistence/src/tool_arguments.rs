//! Conservative v1 argument validation profile. Not a general JSON Schema
//! implementation. Reject unsupported schema keywords even on unused paths.
//! Exact UTF-8 bytes are hashed; never claim RFC8785 canonicalization.
use crate::schema_document::validate_schema_document;
use crate::{Result, StoreError};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_ARGS: usize = 64 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_PROPERTIES: usize = 128;
const MAX_ARRAY: usize = 1024;
const MAX_STRING: usize = 16384;
fn denied() -> StoreError {
    StoreError::AuthorityTransition
}
fn object(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().ok_or_else(denied)
}
fn bounded(v: Option<&Value>, max: usize) -> Result<Option<usize>> {
    v.map(|v| {
        v.as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= max)
            .ok_or_else(denied)
    })
    .transpose()
}
fn bounds(m: &Map<String, Value>, min: &str, max: &str, cap: usize) -> Result<(usize, usize)> {
    let low = bounded(m.get(min), cap)?.unwrap_or(0);
    let high = bounded(m.get(max), cap)?.unwrap_or(cap);
    if low > high {
        return Err(denied());
    }
    Ok((low, high))
}
fn int_bounds(m: &Map<String, Value>) -> Result<(i64, i64)> {
    let min = m
        .get("minimum")
        .map(|v| v.as_i64().ok_or_else(denied))
        .transpose()?
        .unwrap_or(i64::MIN);
    let max = m
        .get("maximum")
        .map(|v| v.as_i64().ok_or_else(denied))
        .transpose()?
        .unwrap_or(i64::MAX);
    if min > max {
        return Err(denied());
    }
    Ok((min, max))
}
fn kind(m: &Map<String, Value>) -> Result<&str> {
    m.get("type").and_then(Value::as_str).ok_or_else(denied)
}
fn required<'a>(
    m: &'a Map<String, Value>,
    props: &Map<String, Value>,
) -> Result<BTreeSet<&'a str>> {
    let mut keys = BTreeSet::new();
    if let Some(v) = m.get("required") {
        let list = v.as_array().ok_or_else(denied)?;
        if list.len() > MAX_PROPERTIES {
            return Err(denied());
        }
        for v in list {
            let k = v.as_str().ok_or_else(denied)?;
            if !props.contains_key(k) || !keys.insert(k) {
                return Err(denied());
            }
        }
    }
    Ok(keys)
}
fn compile(v: &Value, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(denied());
    }
    let m = object(v)?;
    let t = kind(m)?;
    let allowed: &[&str] = match t {
        "object" => &["properties", "required", "additionalProperties"],
        "array" => &["items", "minItems", "maxItems"],
        "string" => &["minLength", "maxLength"],
        "integer" => &["minimum", "maximum"],
        "boolean" | "null" => &[],
        _ => return Err(denied()),
    };
    for (k, v) in m {
        if k == "type" {
            continue;
        }
        if matches!(k.as_str(), "title" | "description") {
            if !v.is_string() {
                return Err(denied());
            }
            continue;
        }
        if !allowed.contains(&k.as_str()) {
            return Err(denied());
        }
    }
    match t {
        "object" => {
            // Never silently accept unconstrained fields. Empty object schemas
            // still need explicit properties and additionalProperties:false.
            if m.get("additionalProperties") != Some(&Value::Bool(false)) {
                return Err(denied());
            }
            let props = object(m.get("properties").ok_or_else(denied)?)?;
            if props.len() > MAX_PROPERTIES {
                return Err(denied());
            }
            required(m, props)?;
            for (k, sub) in props {
                if k.is_empty() || k.len() > 128 || k.chars().any(char::is_control) {
                    return Err(denied());
                }
                compile(sub, depth + 1)?;
            }
        }
        "array" => {
            bounds(m, "minItems", "maxItems", MAX_ARRAY)?;
            compile(m.get("items").ok_or_else(denied)?, depth + 1)?;
        }
        "string" => {
            bounds(m, "minLength", "maxLength", MAX_STRING)?;
        }
        "integer" => {
            int_bounds(m)?;
        }
        _ => {}
    }
    Ok(())
}
fn check(schema: &Value, value: &Value, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(denied());
    }
    let m = object(schema)?;
    match kind(m)? {
        "object" => {
            let actual = object(value)?;
            let props = object(m.get("properties").ok_or_else(denied)?)?;
            if actual.len() > MAX_PROPERTIES
                || required(m, props)?.iter().any(|k| !actual.contains_key(*k))
            {
                return Err(denied());
            }
            for (k, v) in actual {
                check(props.get(k).ok_or_else(denied)?, v, depth + 1)?;
            }
        }
        "array" => {
            let actual = value.as_array().ok_or_else(denied)?;
            let (min, max) = bounds(m, "minItems", "maxItems", MAX_ARRAY)?;
            if !(min..=max).contains(&actual.len()) {
                return Err(denied());
            }
            let sub = m.get("items").ok_or_else(denied)?;
            for v in actual {
                check(sub, v, depth + 1)?;
            }
        }
        "string" => {
            let actual = value.as_str().ok_or_else(denied)?;
            let (min, max) = bounds(m, "minLength", "maxLength", MAX_STRING)?;
            if !(min..=max).contains(&actual.chars().count()) {
                return Err(denied());
            }
        }
        "integer" => {
            let n = value.as_i64().ok_or_else(denied)?;
            let (min, max) = int_bounds(m)?;
            if !(min..=max).contains(&n) {
                return Err(denied());
            }
        }
        "boolean" if value.is_boolean() => {}
        "null" if value.is_null() => {}
        _ => return Err(denied()),
    }
    Ok(())
}
/// Returns SHA-256 of exactly the supplied argument bytes after validation.
/// Both documents must be bounded JSON objects without duplicate keys.
/// V1 accepts only explicit closed objects, homogeneous arrays, strings,
/// signed i64 integers, booleans and null; no refs/combinators/coercion.
pub fn validate_tool_arguments(schema: &str, args: &str) -> Result<[u8; 32]> {
    if args.is_empty() || args.len() > MAX_ARGS {
        return Err(denied());
    }
    validate_schema_document(schema)?;
    crate::schema_document::validate_argument_document(args)?;
    let schema: Value = serde_json::from_str(schema).map_err(|_| denied())?;
    let args_value: Value = serde_json::from_str(args).map_err(|_| denied())?;
    if kind(object(&schema)?)? != "object" {
        return Err(denied());
    }
    compile(&schema, 0)?;
    check(&schema, &args_value, 0)?;
    Ok(Sha256::digest(args.as_bytes()).into())
}
