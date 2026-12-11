//! Versioned, compact snapshot of the workspace library. The trusted storage
//! layer must retain the expected digest/revision separately and enforce CAS.
//! A digest is integrity evidence, not authentication or encryption.
use super::{
    AssignmentKey, Entry, Library, MAX_ASSIGNMENTS, MAX_LIBRARY_BYTES, MAX_SKILLS, OwnedPackage,
    OwnedResource, Result,
};
use crate::skills::{Error, SkillMode, studio};
use ai_domain::{ConversationId, ProjectId};
use ai_tool_broker::Scope;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const MAGIC: &[u8] = b"RAISKILL\x01";
pub const MAX_SNAPSHOT_BYTES: usize = 48 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub revision: u64,
    pub sha256: [u8; 32],
}
pub struct Snapshot {
    receipt: Receipt,
    bytes: Vec<u8>,
}
impl Snapshot {
    pub fn receipt(&self) -> Receipt {
        self.receipt
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Host must write to its private transactional storage, then commit the
    /// receipt atomically with the bytes. A successful write is not a fsync.
    pub fn write_to(&self, mut writer: impl Write) -> std::io::Result<()> {
        writer.write_all(&self.bytes)
    }
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
fn field(out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    let len = u32::try_from(bytes.len()).map_err(|_| Error::Limit)?;
    if out
        .len()
        .checked_add(4)
        .and_then(|n| n.checked_add(bytes.len()))
        .is_none_or(|n| n > MAX_SNAPSHOT_BYTES)
    {
        return Err(Error::Limit);
    }
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}
fn number(out: &mut Vec<u8>, n: usize) -> Result<()> {
    out.extend_from_slice(&u32::try_from(n).map_err(|_| Error::Limit)?.to_le_bytes());
    Ok(())
}
fn option(out: &mut Vec<u8>, text: Option<&str>) -> Result<()> {
    match text {
        Some(s) => {
            out.push(1);
            field(out, s.as_bytes())
        }
        None => {
            out.push(0);
            Ok(())
        }
    }
}
struct Reader<'a> {
    remaining: &'a [u8],
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.remaining.len() {
            return Err(Error::Integrity);
        }
        let (head, rest) = self.remaining.split_at(n);
        self.remaining = rest;
        Ok(head)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().map_err(|_| Error::Integrity)?,
        ))
    }
    fn count(&mut self, limit: usize) -> Result<usize> {
        let n =
            u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| Error::Integrity)?) as usize;
        if n > limit {
            return Err(Error::Limit);
        }
        Ok(n)
    }
    fn bytes(&mut self, limit: usize) -> Result<&'a [u8]> {
        let n = self.count(limit)?;
        self.take(n)
    }
    fn string(&mut self, limit: usize) -> Result<&'a str> {
        std::str::from_utf8(self.bytes(limit)?).map_err(|_| Error::Invalid)
    }
    fn option(&mut self) -> Result<Option<&'a str>> {
        match self.byte()? {
            0 => Ok(None),
            1 => Ok(Some(self.string(128)?)),
            _ => Err(Error::Invalid),
        }
    }
}
impl Library {
    pub fn snapshot(&self) -> Result<Snapshot> {
        let mut bytes = MAGIC.to_vec();
        field(&mut bytes, self.workspace.owner.as_str().as_bytes())?;
        field(&mut bytes, self.workspace.workspace.as_str().as_bytes())?;
        bytes.extend_from_slice(&self.revision.to_le_bytes());
        number(&mut bytes, self.entries.len())?;
        for entry in self.entries.values() {
            let p = &entry.package;
            field(&mut bytes, p.name.as_bytes())?;
            field(&mut bytes, p.origin.as_bytes())?;
            field(&mut bytes, p.source.as_bytes())?;
            field(&mut bytes, entry.review.review_sha256.as_bytes())?;
            number(&mut bytes, p.resources.len())?;
            // Canonicalize resource order without copying bytes.
            let mut resources: Vec<_> = p.resources.iter().collect();
            resources.sort_by(|a, b| a.path.cmp(&b.path));
            for r in resources {
                field(&mut bytes, r.path.as_bytes())?;
                field(&mut bytes, &r.bytes)?;
            }
        }
        number(&mut bytes, self.assignments.len())?;
        for (key, mode) in &self.assignments {
            option(&mut bytes, key.project.as_deref())?;
            option(&mut bytes, key.conversation.as_deref())?;
            field(&mut bytes, key.name.as_bytes())?;
            bytes.push(match mode {
                SkillMode::Off => 0,
                SkillMode::Manual => 1,
                SkillMode::Auto => 2,
            });
        }
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        Ok(Snapshot {
            receipt: Receipt {
                revision: self.revision,
                sha256: digest(&bytes),
            },
            bytes,
        })
    }
    /// Restore the exact durable receipt, never a caller-selected older
    /// revision. The host checks membership for every restored assignment.
    /// Keep the receipt in authenticated storage; do not derive it from input.
    pub fn restore(
        workspace: Scope,
        expected: Receipt,
        bytes: &[u8],
        mut membership: impl FnMut(&Scope) -> bool,
    ) -> Result<Self> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        if digest(bytes) != expected.sha256 {
            return Err(Error::Integrity);
        }
        let mut reader = Reader { remaining: bytes };
        if reader.take(MAGIC.len())? != MAGIC {
            return Err(Error::Invalid);
        }
        let mut library = Self::new(workspace)?;
        if reader.string(128)? != library.workspace.owner.as_str()
            || reader.string(128)? != library.workspace.workspace.as_str()
        {
            return Err(Error::Unavailable);
        }
        let revision = reader.u64()?;
        if revision != expected.revision {
            return Err(Error::Stale);
        }
        let entries = reader.count(MAX_SKILLS)?;
        for _ in 0..entries {
            let name = reader.string(64)?.to_owned();
            let origin = reader.string(128)?.to_owned();
            let source = reader.string(256 * 1024)?.to_owned();
            let reviewed = reader.string(64)?;
            let count = reader.count(128)?;
            let mut resources = Vec::new();
            let mut total = source.len();
            for _ in 0..count {
                let path = reader.string(512)?.to_owned();
                let raw = reader.bytes(2 * 1024 * 1024)?;
                total = total.checked_add(raw.len()).ok_or(Error::Limit)?;
                if total > 8 * 1024 * 1024
                    || library
                        .total_bytes
                        .checked_add(total)
                        .is_none_or(|n| n > MAX_LIBRARY_BYTES)
                {
                    return Err(Error::Limit);
                }
                resources.push(OwnedResource {
                    path,
                    bytes: raw.to_vec(),
                });
            }
            let package = OwnedPackage {
                name: name.clone(),
                origin,
                source,
                resources,
            };
            let review = package.with_package(studio::review_package)?;
            if review.review_sha256 != reviewed {
                return Err(Error::Integrity);
            }
            library.total_bytes = library
                .total_bytes
                .checked_add(review.total_bytes)
                .ok_or(Error::Limit)?;
            if library.total_bytes > MAX_LIBRARY_BYTES {
                return Err(Error::Limit);
            }
            if library
                .entries
                .insert(name, Entry { package, review })
                .is_some()
            {
                return Err(Error::Collision);
            }
        }
        let assignments = reader.count(MAX_ASSIGNMENTS)?;
        for _ in 0..assignments {
            let project = reader.option()?;
            let chat = reader.option()?;
            let name = reader.string(64)?;
            let mode = match reader.byte()? {
                0 => SkillMode::Off,
                1 => SkillMode::Manual,
                2 => SkillMode::Auto,
                _ => return Err(Error::Invalid),
            };
            let mut scope = library.workspace.clone();
            scope.project = project
                .map(ProjectId::parse)
                .transpose()
                .map_err(|_| Error::Invalid)?;
            scope.conversation = chat
                .map(ConversationId::parse)
                .transpose()
                .map_err(|_| Error::Invalid)?;
            if !membership(&scope) || !library.entries.contains_key(name) {
                return Err(Error::Unavailable);
            }
            if library
                .assignments
                .insert(AssignmentKey::new(&scope, name), mode)
                .is_some()
            {
                return Err(Error::Collision);
            }
        }
        if !reader.remaining.is_empty() {
            return Err(Error::Invalid);
        }
        let minimum = u64::try_from(entries + assignments).map_err(|_| Error::Limit)?;
        if revision < minimum {
            return Err(Error::Invalid);
        }
        library.revision = revision;
        // Reject noncanonical encodings and unexpected parser normalization.
        if library.snapshot()?.bytes() != bytes {
            return Err(Error::Integrity);
        }
        Ok(library)
    }
    pub fn restore_from(
        workspace: Scope,
        expected: Receipt,
        reader: impl Read,
        membership: impl FnMut(&Scope) -> bool,
    ) -> Result<Self> {
        let mut bytes = Vec::new();
        reader
            .take((MAX_SNAPSHOT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Integrity)?;
        Self::restore(workspace, expected, &bytes, membership)
    }
}
