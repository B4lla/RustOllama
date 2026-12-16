//! Deliberately restricted, fail-closed JSON Schema laboratory subset.
//! Not a general JSON Schema implementation. No refs, regex, union, defaults,
//! coercion, remote resolution, floating-point, or extension keywords.
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

const MAX_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_NODES: usize = 4096;
const MAX_MEMBERS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Size,
    Json,
    Unsupported,
    Schema,
    Argument,
    Limit,
}

struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bounded JSON without duplicate keys or floats")
            }
            fn visit_bool<E: de::Error>(self, x: bool) -> Result<Strict, E> {
                Ok(Strict(Value::Bool(x)))
            }
            fn visit_i64<E: de::Error>(self, x: i64) -> Result<Strict, E> {
                Ok(Strict(Value::from(x)))
            }
            fn visit_u64<E: de::Error>(self, x: u64) -> Result<Strict, E> {
                if x > i64::MAX as u64 {
                    return Err(E::custom("integer range"));
                }
                Ok(Strict(Value::from(x)))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Strict, E> {
                Err(E::custom("float unsupported"))
            }
            fn visit_str<E: de::Error>(self, x: &str) -> Result<Strict, E> {
                if x.contains('\0') {
                    return Err(E::custom("nul"));
                }
                Ok(Strict(Value::String(x.to_owned())))
            }
            fn visit_string<E: de::Error>(self, x: String) -> Result<Strict, E> {
                self.visit_str(&x)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E: de::Error>(self) -> Result<Strict, E> {
                self.visit_unit()
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                let mut out = Vec::new();
                while let Some(Strict(v)) = a.next_element::<Strict>()? {
                    if out.len() >= MAX_MEMBERS {
                        return Err(de::Error::custom("array limit"));
                    }
                    out.push(v);
                }
                Ok(Strict(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                let mut out = Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if key.contains('\0') || out.len() >= MAX_MEMBERS || out.contains_key(&key) {
                        return Err(de::Error::custom("duplicate or invalid object key"));
                    }
                    out.insert(key, a.next_value::<Strict>()?.0);
                }
                Ok(Strict(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}
fn count(v: &Value, depth: usize, nodes: &mut usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Limit);
    }
    *nodes += 1;
    if *nodes > MAX_NODES {
        return Err(Error::Limit);
    }
    match v {
        Value::Array(a) => {
            for x in a {
                count(x, depth + 1, nodes)?;
            }
        }
        Value::Object(o) => {
            for x in o.values() {
                count(x, depth + 1, nodes)?;
            }
        }
        _ => {}
    }
    Ok(())
}
pub(crate) fn parse(raw: &str) -> Result<Value, Error> {
    if raw.is_empty() || raw.len() > MAX_BYTES {
        return Err(Error::Size);
    }
    // serde_json's built-in recursion limit remains enabled. The tighter
    // lab depth/node caps are checked before interpreting the tree.
    let Strict(v) = serde_json::from_str(raw).map_err(|_| Error::Json)?;
    count(&v, 0, &mut 0)?;
    Ok(v)
}

#[derive(Debug, Clone)]
enum Kind {
    Object {
        fields: BTreeMap<String, Kind>,
        required: BTreeSet<String>,
    },
    Array {
        items: Box<Kind>,
        min: usize,
        max: usize,
    },
    String {
        min: usize,
        max: usize,
    },
    Integer {
        min: i64,
        max: i64,
    },
    Bool,
    Null,
}
fn only(o: &Map<String, Value>, allowed: &[&str]) -> Result<(), Error> {
    if o.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(Error::Unsupported);
    }
    Ok(())
}
fn size(o: &Map<String, Value>, key: &str, default: usize, limit: usize) -> Result<usize, Error> {
    match o.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= limit)
            .ok_or(Error::Schema),
    }
}
fn integer(o: &Map<String, Value>, key: &str, default: i64) -> Result<i64, Error> {
    o.get(key)
        .map_or(Ok(default), |v| v.as_i64().ok_or(Error::Schema))
}
fn compile(v: &Value, depth: usize) -> Result<Kind, Error> {
    if depth > 8 {
        return Err(Error::Limit);
    }
    let o = v.as_object().ok_or(Error::Schema)?;
    // Descriptions are untrusted metadata, never permissions. No other
    // annotations or dialect identifiers are silently ignored.
    if o.get("description")
        .is_some_and(|d| d.as_str().is_none_or(|s| s.len() > 1024))
    {
        return Err(Error::Schema);
    }
    match o.get("type").and_then(Value::as_str).ok_or(Error::Schema)? {
        "object" => {
            only(
                o,
                &[
                    "type",
                    "description",
                    "properties",
                    "required",
                    "additionalProperties",
                ],
            )?;
            if o.get("additionalProperties") != Some(&Value::Bool(false)) {
                return Err(Error::Schema);
            }
            let props = o
                .get("properties")
                .and_then(Value::as_object)
                .ok_or(Error::Schema)?;
            let mut fields = BTreeMap::new();
            for (key, value) in props {
                if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
                    return Err(Error::Schema);
                }
                fields.insert(key.clone(), compile(value, depth + 1)?);
            }
            let mut required = BTreeSet::new();
            if let Some(r) = o.get("required") {
                for name in r.as_array().ok_or(Error::Schema)? {
                    let name = name.as_str().ok_or(Error::Schema)?;
                    if !fields.contains_key(name) || !required.insert(name.to_owned()) {
                        return Err(Error::Schema);
                    }
                }
            }
            Ok(Kind::Object { fields, required })
        }
        "array" => {
            only(o, &["type", "description", "items", "minItems", "maxItems"])?;
            let min = size(o, "minItems", 0, MAX_MEMBERS)?;
            let max = size(o, "maxItems", MAX_MEMBERS, MAX_MEMBERS)?;
            if min > max {
                return Err(Error::Schema);
            }
            Ok(Kind::Array {
                items: Box::new(compile(o.get("items").ok_or(Error::Schema)?, depth + 1)?),
                min,
                max,
            })
        }
        "string" => {
            only(o, &["type", "description", "minLength", "maxLength"])?;
            let min = size(o, "minLength", 0, MAX_BYTES)?;
            let max = size(o, "maxLength", MAX_BYTES, MAX_BYTES)?;
            if min > max {
                return Err(Error::Schema);
            }
            Ok(Kind::String { min, max })
        }
        "integer" => {
            only(o, &["type", "description", "minimum", "maximum"])?;
            let min = integer(o, "minimum", i64::MIN)?;
            let max = integer(o, "maximum", i64::MAX)?;
            if min > max {
                return Err(Error::Schema);
            }
            Ok(Kind::Integer { min, max })
        }
        "boolean" => {
            only(o, &["type", "description"])?;
            Ok(Kind::Bool)
        }
        "null" => {
            only(o, &["type", "description"])?;
            Ok(Kind::Null)
        }
        _ => Err(Error::Unsupported),
    }
}
fn validate(kind: &Kind, v: &Value) -> Result<(), Error> {
    let valid = match kind {
        Kind::Object { fields, required } => {
            let o = v.as_object().ok_or(Error::Argument)?;
            if required.iter().any(|k| !o.contains_key(k)) {
                return Err(Error::Argument);
            }
            for (k, v) in o {
                validate(fields.get(k).ok_or(Error::Argument)?, v)?;
            }
            true
        }
        Kind::Array { items, min, max } => {
            let a = v.as_array().ok_or(Error::Argument)?;
            if !(*min..=*max).contains(&a.len()) {
                return Err(Error::Argument);
            }
            for v in a {
                validate(items, v)?;
            }
            true
        }
        Kind::String { min, max } => v
            .as_str()
            .is_some_and(|s| (*min..=*max).contains(&s.chars().count())),
        Kind::Integer { min, max } => v.as_i64().is_some_and(|n| (*min..=*max).contains(&n)),
        Kind::Bool => v.is_boolean(),
        Kind::Null => v.is_null(),
    };
    if valid { Ok(()) } else { Err(Error::Argument) }
}
fn canonical(v: &Value, out: &mut String) -> Result<(), Error> {
    match v {
        Value::Object(o) => {
            out.push('{');
            let sorted: BTreeMap<_, _> = o.iter().collect();
            for (i, (k, v)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).map_err(|_| Error::Json)?);
                out.push(':');
                canonical(v, out)?;
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(v, out)?;
            }
            out.push(']');
        }
        _ => out.push_str(&serde_json::to_string(v).map_err(|_| Error::Json)?),
    }
    if out.len() > MAX_BYTES {
        return Err(Error::Size);
    }
    Ok(())
}
pub struct Schema {
    kind: Kind,
    digest: [u8; 32],
}
/// Canonicalization is version-local, not RFC 8785. No raw arguments in Debug.
pub struct Arguments {
    canonical: String,
    digest: [u8; 32],
}
impl Arguments {
    pub fn canonical(&self) -> &str {
        &self.canonical
    }
    pub fn sha256(&self) -> [u8; 32] {
        self.digest
    }
}
impl Schema {
    pub fn parse(raw: &str) -> Result<Self, Error> {
        let v = parse(raw)?;
        let kind = compile(&v, 0)?;
        if !matches!(kind, Kind::Object { .. }) {
            return Err(Error::Schema);
        }
        Ok(Self {
            kind,
            digest: Sha256::digest(raw.as_bytes()).into(),
        })
    }
    pub fn sha256(&self) -> [u8; 32] {
        self.digest
    }
    pub fn arguments(&self, raw: &str) -> Result<Arguments, Error> {
        let v = parse(raw)?;
        validate(&self.kind, &v)?;
        let mut text = String::new();
        canonical(&v, &mut text)?;
        let digest = Sha256::digest(text.as_bytes()).into();
        Ok(Arguments {
            canonical: text,
            digest,
        })
    }
}
