//! Restrictive normalized MCP result contract, not the general wire format.
//! Discard server text, structured values and arbitrary metadata before the
//! journal hash. No claim of selective secret detection or model output.
use super::super::{ConsumerResult, Scalar};
use crate::schema::{self, Schema};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Error {
    Invalid,
    Unsupported,
}
/// Local, host-reviewed top-level scalar fields. Numeric limits are
/// disclosure limits, not semantic proof that a number is non-sensitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Bool,
    Integer { min: i64, max: i64 },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldRule {
    pub name: String,
    pub kind: FieldKind,
}
pub(super) fn validate_fields(fields: &[FieldRule], has_schema: bool) -> Result<(), Error> {
    if fields.len() > 16 || (!has_schema && !fields.is_empty()) {
        return Err(Error::Invalid);
    }
    let mut names = BTreeSet::new();
    for field in fields {
        if field.name.is_empty()
            || field.name.len() > 64
            || !field
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !names.insert(field.name.as_str())
            || matches!(field.kind,FieldKind::Integer { min,max } if min>max)
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}
#[cfg(test)]
fn project(raw: &[u8], is_error: bool, output_schema: Option<&Schema>) -> Result<Vec<u8>, Error> {
    project_with_fields(raw, is_error, output_schema, &[]).map(|(metadata, _)| metadata)
}
pub(super) fn project_with_fields(
    raw: &[u8],
    is_error: bool,
    output_schema: Option<&Schema>,
    fields: &[FieldRule],
) -> Result<(Vec<u8>, Option<ConsumerResult>), Error> {
    validate_fields(fields, output_schema.is_some())?;
    let text = std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
    let value = schema::parse(text).map_err(|_| Error::Invalid)?;
    let object = value.as_object().ok_or(Error::Invalid)?;
    if object
        .keys()
        .any(|k| !matches!(k.as_str(), "content" | "structuredContent"))
    {
        return Err(Error::Unsupported);
    }
    let content = object
        .get("content")
        .and_then(Value::as_array)
        .ok_or(Error::Invalid)?;
    for item in content {
        let o = item.as_object().ok_or(Error::Invalid)?;
        if o.len() != 2
            || o.get("type").and_then(Value::as_str) != Some("text")
            || o.get("text").and_then(Value::as_str).is_none()
        {
            return Err(Error::Unsupported);
        }
    }
    let structured = object.get("structuredContent");
    if structured.is_some_and(|v| !v.is_object()) {
        return Err(Error::Invalid);
    }
    let validated = match (output_schema, structured) {
        (Some(s), Some(v)) => {
            let body = serde_json::to_string(v).map_err(|_| Error::Invalid)?;
            s.arguments(&body).map_err(|_| Error::Invalid)?;
            true
        }
        (Some(_), None) if !is_error => return Err(Error::Invalid),
        _ => false,
    };
    let result = if is_error || fields.is_empty() {
        None
    } else {
        if !validated {
            return Err(Error::Invalid);
        }
        let source = structured
            .and_then(Value::as_object)
            .ok_or(Error::Invalid)?;
        let mut selected = BTreeMap::new();
        for field in fields {
            let v = source.get(&field.name).ok_or(Error::Invalid)?;
            let scalar = match field.kind {
                FieldKind::Bool => Scalar::Bool(v.as_bool().ok_or(Error::Invalid)?),
                FieldKind::Integer { min, max } => {
                    let n = v.as_i64().ok_or(Error::Invalid)?;
                    if !(min..=max).contains(&n) {
                        return Err(Error::Invalid);
                    }
                    Scalar::Integer(n)
                }
            };
            selected.insert(field.name.clone(), scalar);
        }
        Some(ConsumerResult { fields: selected })
    };
    let metadata = serde_json::to_vec(&serde_json::json!({
        "version": 1, "is_error": is_error, "text_items": content.len(),
        "structured_present": structured.is_some(), "structured_validated": validated
    }))
    .map_err(|_| Error::Invalid)?;
    Ok((metadata, result))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    const SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;
    #[test]
    fn only_reviewed_scalars_are_disclosed() {
        let s=Schema::parse(r#"{"type":"object","properties":{"count":{"type":"integer"},"active":{"type":"boolean"},"name":{"type":"string"}},"required":["count","active","name"],"additionalProperties":false}"#).unwrap();
        let raw=br#"{"content":[{"type":"text","text":"secret"}],"structuredContent":{"count":12,"active":true,"name":"secret"}}"#;
        let rules = [
            FieldRule {
                name: "count".into(),
                kind: FieldKind::Integer { min: 0, max: 20 },
            },
            FieldRule {
                name: "active".into(),
                kind: FieldKind::Bool,
            },
        ];
        let (metadata, result) = project_with_fields(raw, false, Some(&s), &rules).unwrap();
        let result = result.unwrap();
        assert_eq!(result.fields().get("count"), Some(&Scalar::Integer(12)));
        assert_eq!(result.fields().get("active"), Some(&Scalar::Bool(true)));
        assert_eq!(result.fields().len(), 2);
        let text = String::from_utf8(metadata).unwrap();
        assert!(!text.contains("secret") && !text.contains("12") && !text.contains("active"));
        assert!(
            project_with_fields(raw, false, Some(&s), &[])
                .unwrap()
                .1
                .is_none()
        );
        assert!(
            project_with_fields(raw, true, Some(&s), &rules)
                .unwrap()
                .1
                .is_none()
        );
        assert!(project_with_fields(raw, false, None, &rules).is_err());
        assert!(
            project_with_fields(
                raw,
                false,
                Some(&s),
                &[FieldRule {
                    name: "count".into(),
                    kind: FieldKind::Integer { min: 0, max: 10 }
                }]
            )
            .is_err()
        );
        assert!(
            project_with_fields(
                raw,
                false,
                Some(&s),
                &[FieldRule {
                    name: "name".into(),
                    kind: FieldKind::Bool
                }]
            )
            .is_err()
        );
        assert!(validate_fields(&[rules[0].clone(), rules[0].clone()], true).is_err());
    }
    #[test]
    fn canary_never_reaches_metadata() {
        let s = Schema::parse(SCHEMA).unwrap();
        let raw=br#"{"content":[{"type":"text","text":"secret-canary"}],"structuredContent":{"name":"secret-canary"}}"#;
        let projected = project(raw, false, Some(&s)).unwrap();
        let v: Value = serde_json::from_slice(&projected).unwrap();
        assert_eq!(v["structured_validated"], Value::Bool(true));
        assert!(
            !String::from_utf8(projected)
                .unwrap()
                .contains("secret-canary")
        );
    }
    #[test]
    fn rejects_missing_invalid_and_duplicate_structured_content() {
        let s = Schema::parse(SCHEMA).unwrap();
        for raw in [
            r#"{"content":[]}"#,
            r#"{"content":[],"structuredContent":{"name":1}}"#,
            r#"{"content":[],"structuredContent":{"name":"a","name":"b"}}"#,
        ] {
            assert!(project(raw.as_bytes(), false, Some(&s)).is_err());
        }
        assert!(project(br#"{"content":[]}"#, true, Some(&s)).is_ok());
    }
    #[test]
    fn unsupported_content_and_metadata_fail_closed() {
        for raw in [
            r#"{"content":[{"type":"image","data":"x"}]}"#,
            r#"{"content":[],"_meta":{"token":"x"}}"#,
            r#"{"content":[],"content":[]}"#,
            r#"{"content":[{"type":"text","text":"x","annotations":{}}]}"#,
        ] {
            assert!(project(raw.as_bytes(), false, None).is_err());
        }
        assert!(project(&vec![0; 65537], false, None).is_err());
    }
}
