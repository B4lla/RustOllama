//! Exact byte-range edits and conservative three-way merge for trusted fixtures.
//! No effects until a separately reviewed single-file patch is applied.
use super::{
    EditResult, Error, MAX_FILE, Result, Workspace, as_text, digest, segments, valid_hash,
};
use serde::{Deserialize, Serialize};

const MAX_EDITS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeEdit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub path: String,
    pub expected_sha256: String,
    pub edits: Vec<RangeEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hunk {
    pub start: usize,
    pub end: usize,
    pub start_line: usize,
    pub removed: String,
    pub inserted: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatchReview {
    pub path: String,
    pub before_sha256: String,
    pub after_sha256: String,
    pub before_bytes: usize,
    pub after_bytes: usize,
    pub hunks: Vec<Hunk>,
    pub review_sha256: String,
}

/// Each range is measured in the original UTF-8 bytes, not in the
/// progressively edited output. Adjacent replacements are allowed; two
/// edits sharing a starting offset are ambiguous and rejected.
fn render(original: &str, edits: &[RangeEdit]) -> Result<(String, Vec<Hunk>)> {
    as_text(original.as_bytes())?;
    if original.len() > MAX_FILE || edits.is_empty() || edits.len() > MAX_EDITS {
        return Err(Error::Limit);
    }
    let mut previous_end = 0;
    let mut previous_start = None;
    let mut size = original.len();
    let mut inserted_bytes = 0_usize;
    for edit in edits {
        if edit.start > edit.end
            || edit.start < previous_end
            || previous_start == Some(edit.start)
            || original.get(edit.start..edit.end).is_none()
        {
            return Err(Error::Conflict);
        }
        as_text(edit.replacement.as_bytes())?;
        inserted_bytes = inserted_bytes
            .checked_add(edit.replacement.len())
            .ok_or(Error::Limit)?;
        if inserted_bytes > MAX_FILE {
            return Err(Error::Limit);
        }
        size = size
            .checked_sub(edit.end - edit.start)
            .ok_or(Error::Limit)?
            .checked_add(edit.replacement.len())
            .ok_or(Error::Limit)?;
        previous_start = Some(edit.start);
        previous_end = edit.end;
    }
    if size > MAX_FILE {
        return Err(Error::Limit);
    }
    let mut output = String::with_capacity(size);
    let mut hunks = Vec::with_capacity(edits.len());
    let mut cursor = 0;
    let mut line = 1_usize;
    for edit in edits {
        let between = original.get(cursor..edit.start).ok_or(Error::Conflict)?;
        let removed = original.get(edit.start..edit.end).ok_or(Error::Conflict)?;
        output.push_str(between);
        output.push_str(&edit.replacement);
        line += between.bytes().filter(|b| *b == b'\n').count();
        hunks.push(Hunk {
            start: edit.start,
            end: edit.end,
            start_line: line,
            removed: removed.to_owned(),
            inserted: edit.replacement.clone(),
        });
        line += removed.bytes().filter(|b| *b == b'\n').count();
        cursor = edit.end;
    }
    output.push_str(original.get(cursor..).ok_or(Error::Conflict)?);
    Ok((output, hunks))
}

impl Workspace {
    fn prepare_patch(&self, patch: &Patch) -> Result<(PatchReview, String)> {
        segments(&patch.path)?;
        if !valid_hash(&patch.expected_sha256) {
            return Err(Error::Conflict);
        }
        let bytes = self.bytes(&patch.path)?;
        if digest(&bytes) != patch.expected_sha256 {
            return Err(Error::Conflict);
        }
        let (output, hunks) = render(as_text(&bytes)?, &patch.edits)?;
        let after = digest(output.as_bytes());
        if after == patch.expected_sha256 {
            return Err(Error::Unsupported);
        }
        let review_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-workspace-patch-review-v1",
            digest(self.root.as_os_str().as_encoded_bytes()),
            patch,
            &after,
        ))?);
        Ok((
            PatchReview {
                path: patch.path.clone(),
                before_sha256: patch.expected_sha256.clone(),
                after_sha256: after,
                before_bytes: bytes.len(),
                after_bytes: output.len(),
                hunks,
                review_sha256,
            },
            output,
        ))
    }

    /// Does not write source or checkpoints. Returns exact original byte
    /// offsets and removed/inserted text for local review.
    pub fn review_patch(&self, patch: &Patch) -> Result<PatchReview> {
        Ok(self.prepare_patch(patch)?.0)
    }

    /// Explicit confirmation, same root, same patch and same source hash.
    /// Reuses the existing checkpoint and replacement path; NOT atomic CAS
    /// against non-cooperating writers and NOT multi-file transactional.
    pub fn apply_patch(
        &self,
        patch: &Patch,
        expected_review: &str,
        confirmed: bool,
    ) -> Result<EditResult> {
        if !confirmed || !valid_hash(expected_review) {
            return Err(Error::Conflict);
        }
        let (fresh, output) = self.prepare_patch(patch)?;
        if fresh.review_sha256 != expected_review {
            return Err(Error::Conflict);
        }
        self.replace(&patch.path, &patch.expected_sha256, output.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeInput {
    pub base_sha256: String,
    pub base: String,
    pub local: String,
    pub incoming: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MergeOutcome {
    Unchanged {
        sha256: String,
    },
    Merged {
        text: String,
        sha256: String,
    },
    Conflict {
        local: RangeEdit,
        incoming: RangeEdit,
    },
}

/// Find the conservative envelope of all changes in one side. Common
/// prefix/suffix are measured at UTF-8 character boundaries. Multiple
/// separated changes on one side may widen this envelope and cause a false
/// conflict rather than silently dropping edits.
fn envelope(base: &str, side: &str) -> RangeEdit {
    let prefix = base
        .chars()
        .zip(side.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let suffix = base[prefix..]
        .chars()
        .rev()
        .zip(side[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    RangeEdit {
        start: prefix,
        end: base.len() - suffix,
        replacement: side[prefix..side.len() - suffix].to_owned(),
    }
}

fn independent(a: &RangeEdit, b: &RangeEdit) -> bool {
    if a.start == b.start {
        return false;
    }
    let (left, right) = if a.start < b.start { (a, b) } else { (b, a) };
    // Insertion exactly at another edit's end is conservative conflict.
    left.end < right.start || (left.end == right.start && right.start != right.end)
}

/// Pure preview. No implicit conflict markers, writes, checkout or merge
/// strategy selection. The caller must separately review any resulting patch.
pub fn merge_preview(input: &MergeInput) -> Result<MergeOutcome> {
    for s in [&input.base, &input.local, &input.incoming] {
        if s.len() > MAX_FILE {
            return Err(Error::Limit);
        }
        as_text(s.as_bytes())?;
    }
    if !valid_hash(&input.base_sha256) || digest(input.base.as_bytes()) != input.base_sha256 {
        return Err(Error::Conflict);
    }
    let merged = if input.local == input.incoming || input.incoming == input.base {
        return Ok(MergeOutcome::Unchanged {
            sha256: digest(input.local.as_bytes()),
        });
    } else if input.local == input.base {
        input.incoming.clone()
    } else {
        let local = envelope(&input.base, &input.local);
        let incoming = envelope(&input.base, &input.incoming);
        if !independent(&local, &incoming) {
            return Ok(MergeOutcome::Conflict { local, incoming });
        }
        let mut edits = vec![local, incoming];
        edits.sort_by_key(|e| e.start);
        render(&input.base, &edits)?.0
    };
    if merged == input.local {
        Ok(MergeOutcome::Unchanged {
            sha256: digest(merged.as_bytes()),
        })
    } else {
        Ok(MergeOutcome::Merged {
            sha256: digest(merged.as_bytes()),
            text: merged,
        })
    }
}
