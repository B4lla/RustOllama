//! Bounded, exact line differences for the local workbench.
use super::{Error, MAX_FILE, Result, as_text, digest};
use serde::{Deserialize, Serialize};

const MAX_CELLS: usize = 1_000_000;
const MAX_LINES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextVersion {
    pub sha256: String,
    pub text: String,
}

impl TextVersion {
    pub fn from_text(text: String) -> Result<Self> {
        if text.len() > MAX_FILE {
            return Err(Error::Limit);
        }
        as_text(text.as_bytes())?;
        Ok(Self {
            sha256: digest(text.as_bytes()),
            text,
        })
    }
    fn validate(&self) -> Result<()> {
        if self.text.len() > MAX_FILE {
            return Err(Error::Limit);
        }
        as_text(self.text.as_bytes())?;
        if digest(self.text.as_bytes()) != self.sha256 {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffInput {
    pub before: TextVersion,
    pub after: TextVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferSide {
    Base,
    Local,
    Disk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffHunk {
    /// Zero-based line positions in the original before/after texts.
    pub before_start: usize,
    pub after_start: usize,
    pub before_lines: usize,
    pub after_lines: usize,
    /// Exact text chunks; coarse hunks may store many lines in one chunk.
    pub removed: Vec<String>,
    pub inserted: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextDiff {
    pub before_sha256: String,
    pub after_sha256: String,
    /// False means exact but coarse replacement, not a minimal edit script.
    pub granular: bool,
    pub hunks: Vec<DiffHunk>,
}

fn hunk(a: &[&str], b: &[&str], i: usize, j: usize) -> DiffHunk {
    DiffHunk {
        before_start: i,
        after_start: j,
        before_lines: a.len(),
        after_lines: b.len(),
        removed: a.iter().map(|s| (*s).to_owned()).collect(),
        inserted: b.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// Line terminators are part of each line; no normalization. Bounded LCS
/// after stripping common prefix/suffix. Beyond the budget, emit an exact
/// coarse replacement rather than dropping changes or allocating unbounded DP.
pub fn diff_text(input: &DiffInput) -> Result<TextDiff> {
    input.before.validate()?;
    input.after.validate()?;
    let mut result = TextDiff {
        before_sha256: input.before.sha256.clone(),
        after_sha256: input.after.sha256.clone(),
        granular: true,
        hunks: Vec::new(),
    };
    if input.before.text == input.after.text {
        return Ok(result);
    }
    // Count before allocating line vectors. For very many lines use whole
    // text as one coarse hunk, preserving bytes without per-line allocation.
    let ac = input.before.text.split_inclusive('\n').count();
    let bc = input.after.text.split_inclusive('\n').count();
    if ac > MAX_LINES || bc > MAX_LINES {
        result.granular = false;
        result.hunks.push(DiffHunk {
            before_start: 0,
            after_start: 0,
            before_lines: ac,
            after_lines: bc,
            removed: if ac == 0 {
                Vec::new()
            } else {
                vec![input.before.text.clone()]
            },
            inserted: if bc == 0 {
                Vec::new()
            } else {
                vec![input.after.text.clone()]
            },
        });
        return Ok(result);
    }
    let a: Vec<_> = input.before.text.split_inclusive('\n').collect();
    let b: Vec<_> = input.after.text.split_inclusive('\n').collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let a = &a[prefix..a.len() - suffix];
    let b = &b[prefix..b.len() - suffix];
    let cols = b.len() + 1;
    let cells = (a.len() + 1).checked_mul(cols).ok_or(Error::Limit)?;
    if cells > MAX_CELLS {
        result.granular = false;
        result.hunks.push(hunk(a, b, prefix, prefix));
        return Ok(result);
    }
    let mut lcs = vec![0_u16; cells];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i * cols + j] = if a[i] == b[j] {
                1 + lcs[(i + 1) * cols + j + 1]
            } else {
                lcs[(i + 1) * cols + j].max(lcs[i * cols + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (start_i, start_j) = (i, j);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                break;
            }
            if i < a.len() && (j == b.len() || lcs[(i + 1) * cols + j] >= lcs[i * cols + j + 1]) {
                i += 1;
            } else {
                j += 1;
            }
        }
        result.hunks.push(hunk(
            &a[start_i..i],
            &b[start_j..j],
            prefix + start_i,
            prefix + start_j,
        ));
    }
    Ok(result)
}
