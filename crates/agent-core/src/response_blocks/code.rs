//! Declarative code and file-change previews, never executable or applicable.
use super::{Error, id, text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const MAX_SOURCE: usize = 32 * 1024;
const MAX_FILES: usize = 16;
const MAX_LINES: usize = 512;

fn literal(s: &str, max: usize) -> bool {
    s.len() <= max
        && !s.chars().any(|c| {
            c.is_control() && !matches!(c, '\n' | '\t' | '\r')
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
fn relative(s: &str) -> bool {
    text(s, 512)
        && !s.contains(['\\', ':', '\n', '\t'])
        && s.split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && p.trim() == p)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    pub language: String,
    pub source: String,
}
impl Code {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if !id(&self.language) || self.language.len() > 32 || !literal(&self.source, MAX_SOURCE) {
            return Err(Error::Schema);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Added,
    Removed,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub kind: LineKind,
    pub text: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
    pub lines: Vec<Line>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileChanges {
    pub files: Vec<FileChange>,
}
impl FileChanges {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if self.files.is_empty() || self.files.len() > MAX_FILES {
            return Err(Error::Bounds);
        }
        let mut paths = BTreeSet::new();
        let mut lines = 0usize;
        for f in &self.files {
            if !relative(&f.path) || !paths.insert(&f.path) || f.lines.is_empty() {
                return Err(Error::Schema);
            }
            lines = lines.saturating_add(f.lines.len());
            if lines > MAX_LINES {
                return Err(Error::Bounds);
            }
            let mut changed = false;
            for l in &f.lines {
                if !literal(&l.text, 2048) || l.text.contains(['\n', '\r']) {
                    return Err(Error::Schema);
                }
                match (f.kind, l.kind) {
                    (ChangeKind::Added, LineKind::Added)
                    | (ChangeKind::Removed, LineKind::Removed)
                    | (ChangeKind::Modified, LineKind::Added | LineKind::Removed) => changed = true,
                    (ChangeKind::Modified, LineKind::Context) => {}
                    _ => return Err(Error::Schema),
                }
            }
            if !changed {
                return Err(Error::Schema);
            }
        }
        Ok(())
    }
    pub(super) fn plain(&self) -> String {
        let mut out = String::from("File change preview (not an applicable patch)");
        for f in &self.files {
            out.push_str(&format!("\n{} ({:?})", f.path, f.kind));
            for l in &f.lines {
                out.push('\n');
                out.push(match l.kind {
                    LineKind::Context => ' ',
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                });
                out.push_str(&l.text);
            }
        }
        out
    }
}
