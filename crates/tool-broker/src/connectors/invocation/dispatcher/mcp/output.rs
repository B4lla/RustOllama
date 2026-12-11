//! Restrictive normalized MCP result contract, not the general wire format.
//! Discard server text, structured values and arbitrary metadata before the
//! journal hash. No claim of selective secret detection or model output.
use crate::schema::{self, Schema};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Error { Invalid, Unsupported }
pub(super) fn project(raw: &[u8], is_error: bool, output_schema: Option<&Schema>) -> Result<Vec<u8>, Error> {
    let text = std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
    let value = schema::parse(text).map_err(|_| Error::Invalid)?;
    let object = value.as_object().ok_or(Error::Invalid)?;
    if object.keys().any(|k| !matches!(k.as_str(), "content" | "structuredContent")) {
        return Err(Error::Unsupported);
    }
    let content = object.get("content").and_then(Value::as_array).ok_or(Error::Invalid)?;
    for item in content {
        let o = item.as_object().ok_or(Error::Invalid)?;
        if o.len() != 2 || o.get("type").and_then(Value::as_str) != Some("text")
            || o.get("text").and_then(Value::as_str).is_none() {
            return Err(Error::Unsupported);
        }
    }
    let structured = object.get("structuredContent");
    if structured.is_some_and(|v| !v.is_object()) { return Err(Error::Invalid); }
    let validated = match (output_schema, structured) {
        (Some(s), Some(v)) => {
            let body = serde_json::to_string(v).map_err(|_| Error::Invalid)?;
            s.arguments(&body).map_err(|_| Error::Invalid)?;
            true
        }
        (Some(_), None) if !is_error => return Err(Error::Invalid),
        _ => false,
    };
    serde_json::to_vec(&serde_json::json!({
        "version": 1, "is_error": is_error, "text_items": content.len(),
        "structured_present": structured.is_some(), "structured_validated": validated
    })).map_err(|_| Error::Invalid)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    const SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;
    #[test]
    fn canary_never_reaches_metadata() {
        let s=Schema::parse(SCHEMA).unwrap();
        let raw=br#"{"content":[{"type":"text","text":"secret-canary"}],"structuredContent":{"name":"secret-canary"}}"#;
        let projected=project(raw,false,Some(&s)).unwrap();
        let v:Value=serde_json::from_slice(&projected).unwrap();
        assert_eq!(v["structured_validated"],Value::Bool(true));
        assert!(!String::from_utf8(projected).unwrap().contains("secret-canary"));
    }
    #[test]
    fn rejects_missing_invalid_and_duplicate_structured_content() {
        let s=Schema::parse(SCHEMA).unwrap();
        for raw in [r#"{"content":[]}"#,r#"{"content":[],"structuredContent":{"name":1}}"#,
            r#"{"content":[],"structuredContent":{"name":"a","name":"b"}}"#] {
            assert!(project(raw.as_bytes(),false,Some(&s)).is_err());
        }
        assert!(project(br#"{"content":[]}"#,true,Some(&s)).is_ok());
    }
    #[test]
    fn unsupported_content_and_metadata_fail_closed() {
        for raw in [r#"{"content":[{"type":"image","data":"x"}]}"#,
            r#"{"content":[],"_meta":{"token":"x"}}"#,r#"{"content":[],"content":[]}"#,
            r#"{"content":[{"type":"text","text":"x","annotations":{}}]}"#] {
            assert!(project(raw.as_bytes(),false,None).is_err());
        }
        assert!(project(&vec![0;65537],false,None).is_err());
    }
}
