//! Strict JSON structural guard for offline schema bytes. Not JSON Schema
//! semantics, canonicalization, argument validation or a reference resolver.
use crate::{Result, StoreError};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::{collections::BTreeSet, fmt};

pub const MAX_SCHEMA_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 32;
struct Node {
    depth: usize,
    object: bool,
    reference: bool,
    schema: bool,
}
impl<'de> DeserializeSeed<'de> for Node {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        if self.depth > MAX_DEPTH {
            return Err(de::Error::custom("schema depth"));
        }
        d.deserialize_any(self)
    }
}
impl Node {
    fn scalar<E: de::Error>(&self) -> std::result::Result<(), E> {
        if self.object || self.reference {
            Err(E::custom("schema shape"))
        } else {
            Ok(())
        }
    }
}
impl<'de> Visitor<'de> for Node {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON schema object")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        self.scalar()
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        self.scalar()
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        self.scalar()
    }
    fn visit_f64<E: de::Error>(self, n: f64) -> std::result::Result<(), E> {
        if !n.is_finite() {
            return Err(E::custom("nonfinite"));
        }
        self.scalar()
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        self.scalar()
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<(), E> {
        if self.object || (self.reference && !v.starts_with('#')) {
            return Err(E::custom("nonlocal schema reference"));
        }
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<(), A::Error> {
        self.scalar()?;
        while a
            .next_element_seed(Node {
                depth: self.depth + 1,
                object: false,
                reference: false,
                schema: self.schema,
            })?
            .is_some()
        {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<(), A::Error> {
        if self.reference {
            return Err(de::Error::custom("schema reference shape"));
        }
        let mut keys = BTreeSet::new();
        while let Some(k) = a.next_key::<String>()? {
            // Reject base-URI changes and nonlocal references. Conservative:
            // names matching these keys inside ordinary data are also checked.
            let reference = self.schema
                && matches!(k.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef" | "$id");
            if !keys.insert(k) {
                return Err(de::Error::custom("duplicate schema key"));
            }
            a.next_value_seed(Node {
                depth: self.depth + 1,
                object: false,
                reference,
                schema: self.schema,
            })?;
        }
        Ok(())
    }
}
pub fn validate_schema_document(body: &str) -> Result<()> {
    validate_document(body, true)
}
pub(super) fn validate_argument_document(body: &str) -> Result<()> {
    validate_document(body, false)
}
fn validate_document(body: &str, schema: bool) -> Result<()> {
    if body.is_empty() || body.len() > MAX_SCHEMA_BYTES {
        return Err(StoreError::CasLimit);
    }
    let mut d = serde_json::Deserializer::from_str(body);
    Node {
        depth: 0,
        object: true,
        reference: false,
        schema,
    }
    .deserialize(&mut d)
    .map_err(|_| StoreError::ExtensionTransition)?;
    d.end().map_err(|_| StoreError::ExtensionTransition)?;
    Ok(())
}
