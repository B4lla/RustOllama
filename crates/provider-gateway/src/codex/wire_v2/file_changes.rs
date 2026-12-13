//! Bounded file-item projection of the pinned schema. No patch application,
//! filesystem operations, trust in wire paths or raw evidence persistence.
use super::{
    Error,
    events::{EffectStatus, Key, Stage},
};
use crate::lifecycle::Digest;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::collections::HashSet;

const MAX_CHANGES: usize = 128;
const MAX_PATH: usize = 4096;
const MAX_PATCH: usize = 128 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum ChangeKind {
    Add,
    Delete,
    Update { move_path: Option<String> },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
    pub diff: String,
}
/// Borrowed provider observations; host must canonicalize paths, validate
/// symlink/reparse/alias boundaries, compare pre/post content and stage a
/// redacted receipt. This does not authorize applying the patch.
pub struct View<'a> {
    pub key: Key,
    pub stage: Stage,
    pub timestamp_ms: u64,
    pub status: EffectStatus,
    pub changes: &'a [Change],
    pub patch_digest: Digest,
}
fn path(s: &str) -> Result<(), Error> {
    if s.is_empty()
        || s.len() > MAX_PATH
        || s.chars().any(char::is_control)
        || s.split(['/', '\\']).any(|c| c == ".." || c == ".")
    {
        return Err(Error::Decode);
    }
    Ok(())
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_le_bytes());
    h.update(data);
}
pub(super) fn view(
    key: Key,
    stage: Stage,
    timestamp_ms: u64,
    status: EffectStatus,
    changes: &[Change],
) -> Result<View<'_>, Error> {
    if changes.len() > MAX_CHANGES {
        return Err(Error::Limit);
    }
    let mut total = 0usize;
    let mut paths = HashSet::new();
    let mut h = Sha256::new();
    field(&mut h, b"rust-ai/codex-file-changes/v1");
    for c in changes {
        path(&c.path)?;
        if !paths.insert(c.path.as_str()) {
            return Err(Error::Correlation);
        }
        field(&mut h, c.path.as_bytes());
        match &c.kind {
            ChangeKind::Add => field(&mut h, b"add"),
            ChangeKind::Delete => field(&mut h, b"delete"),
            ChangeKind::Update { move_path } => {
                field(&mut h, b"update");
                if let Some(target) = move_path {
                    path(target)?;
                    if target == &c.path || !paths.insert(target.as_str()) {
                        return Err(Error::Correlation);
                    }
                    field(&mut h, target.as_bytes());
                } else {
                    field(&mut h, b"");
                }
            }
        }
        total = total.checked_add(c.diff.len()).ok_or(Error::Limit)?;
        if total > MAX_PATCH || c.diff.contains('\0') {
            return Err(Error::Limit);
        }
        field(&mut h, c.diff.as_bytes());
    }
    Ok(View {
        key,
        stage,
        timestamp_ms,
        status,
        changes,
        patch_digest: h.finalize().into(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn digest(s: &str) -> Result<Digest, Error> {
        let changes: Vec<Change> = serde_json::from_str(s).map_err(|_| Error::Decode)?;
        Ok(view(
            Key::new("item").unwrap(),
            Stage::Started,
            1,
            EffectStatus::InProgress,
            &changes,
        )?
        .patch_digest)
    }
    #[test]
    fn path_kind_and_patch_are_bound() {
        let a = r#"[{"path":"src/a.rs","kind":{"type":"update","move_path":null},"diff":"a"}]"#;
        let d = digest(a).unwrap();
        for other in [
            a.replace("src/a.rs", "src/b.rs"),
            a.replace("\"a\"", "\"b\""),
            a.replace("\"move_path\":null", "\"move_path\":\"src/b.rs\""),
        ] {
            assert_ne!(digest(&other).unwrap(), d);
        }
    }
    #[test]
    fn traversal_duplicates_and_move_collisions_rejected() {
        for s in [
            r#"[{"path":"../a","kind":{"type":"add"},"diff":"x"}]"#,
            r#"[{"path":"dir\\..\\a","kind":{"type":"add"},"diff":"x"}]"#,
            r#"[{"path":"a","kind":{"type":"add"},"diff":"x"},{"path":"a","kind":{"type":"delete"},"diff":"y"}]"#,
            r#"[{"path":"a","kind":{"type":"update","move_path":"b"},"diff":"x"},{"path":"b","kind":{"type":"add"},"diff":"y"}]"#,
        ] {
            assert!(digest(s).is_err());
        }
    }
    #[test]
    fn oversized_and_unknown_change_shapes_rejected() {
        let s =
            serde_json::json!([{"path":"a","kind":{"type":"add"},"diff":"x".repeat(MAX_PATCH+1)}]);
        assert_eq!(digest(&s.to_string()), Err(Error::Limit));
        assert!(digest(r#"[{"path":"a","kind":{"type":"unknown"},"diff":"x"}]"#).is_err());
    }
}
