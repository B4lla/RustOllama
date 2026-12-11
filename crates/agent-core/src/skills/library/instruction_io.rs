//! Read AGENTS.md only from explicit host-approved roots and target ancestors.
//! No recursive repository scan, no automatic authority, no sandbox guarantee.
use super::{Result, package_io};
use crate::skills::{
    Error,
    instructions::{self, Candidate, InstructionPlan, InstructionRef, Level},
};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const MAX_TOTAL: usize = 256 * 1024;
const MAX_TEXT: usize = 64 * 1024;
pub struct Roots<'a> {
    pub global: Option<&'a Path>,
    pub workspace: Option<&'a Path>,
    pub project: &'a Path,
}
#[derive(Debug)]
pub struct Source {
    pub reference: InstructionRef,
    pub text: String,
}
pub struct Discovery {
    pub plan: InstructionPlan,
    sources: Vec<Source>,
}
impl Discovery {
    pub fn candidates(&self) -> Vec<Candidate<'_>> {
        self.sources
            .iter()
            .map(|s| Candidate {
                reference: s.reference.clone(),
                text: &s.text,
            })
            .collect()
    }
    pub fn revalidate(&self, scope: &Scope, roots: &Roots<'_>) -> Result<()> {
        let fresh = discover(scope, &self.plan.target, roots)?;
        if fresh.plan != self.plan {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
fn load(
    root: &Path,
    level: Level,
    dir: &str,
    origin: &str,
    total: &mut usize,
    sources: &mut Vec<Source>,
) -> Result<()> {
    package_io::ancestors(root).map_err(|_| Error::Unavailable)?;
    let path = root.join("AGENTS.md");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(Error::Unavailable),
        Ok(_) => (),
    }
    let raw = package_io::read(&path, MAX_TEXT).map_err(|_| Error::Unavailable)?;
    *total = total.checked_add(raw.len()).ok_or(Error::Limit)?;
    if *total > MAX_TOTAL {
        return Err(Error::Limit);
    }
    let text = String::from_utf8(raw).map_err(|_| Error::Invalid)?;
    let reference = InstructionRef {
        level,
        origin: origin.into(),
        directory: dir.into(),
        sha256: Sha256::digest(text.as_bytes()).into(),
    };
    sources.push(Source { reference, text });
    Ok(())
}
/// Target is a portable project-relative file path, not a directory.
/// Project root AGENTS is Level::Project, descendants are Level::Directory.
pub fn discover(scope: &Scope, target: &str, roots: &Roots<'_>) -> Result<Discovery> {
    instructions::resolve(scope, target, &[])?;
    // Narrow portable components before interacting with the filesystem.
    for part in target.split('/') {
        if part.starts_with('.')
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return Err(Error::Invalid);
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
        if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            || (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit()
        {
            return Err(Error::Invalid);
        }
    }
    let mut total = 0;
    let mut sources = Vec::new();
    if let Some(root) = roots.global {
        load(root, Level::Global, "", "global", &mut total, &mut sources)?;
    }
    if let Some(root) = roots.workspace {
        load(
            root,
            Level::Workspace,
            "",
            "workspace",
            &mut total,
            &mut sources,
        )?;
    }
    load(
        roots.project,
        Level::Project,
        "",
        "project",
        &mut total,
        &mut sources,
    )?;
    let mut relative = String::new();
    let mut dir = roots.project.to_path_buf();
    let mut components = target.split('/').peekable();
    while let Some(part) = components.next() {
        if components.peek().is_none() {
            break;
        }
        dir.push(part);
        if !relative.is_empty() {
            relative.push('/');
        }
        relative.push_str(part);
        // Missing directories are permitted for a future file; symlinks and
        // access errors fail closed. No more existing ancestors are possible.
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return Err(Error::Unavailable),
            Ok(_) => (),
        }
        load(
            &dir,
            Level::Directory,
            &relative,
            "directory",
            &mut total,
            &mut sources,
        )?;
    }
    let candidates: Vec<_> = sources
        .iter()
        .map(|s| Candidate {
            reference: s.reference.clone(),
            text: &s.text,
        })
        .collect();
    let plan = instructions::resolve(scope, target, &candidates)?;
    Ok(Discovery { plan, sources })
}
