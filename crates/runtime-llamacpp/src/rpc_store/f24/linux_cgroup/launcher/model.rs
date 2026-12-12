//! Explicit immutable GGUF pin for the privileged Linux laboratory.
//! Model-store remains the authoritative product catalog; no import, copy,
//! chmod or CAS is introduced here. The approved model digest for this
//! narrow path MUST be the SHA-256 of the entire single GGUF blob.
//! Only trusted root can mutate the reviewed tree. Mapping is evidence of
//! file identity, not proof of tensor placement or use in every token.
use super::*;

const MAX_METADATA: u64 = 64 * 1024 * 1024;
const MAX_MAPS: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    path: PathBuf,
    sha256: [u8; 32],
    bytes: u64,
    dev: u64,
    ino: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
    gid: u32,
}
impl Record {
    pub(super) fn digest(&self) -> [u8;32] { self.sha256 }
    fn same(&self, m: &fs::Metadata) -> bool {
        m.is_file() && m.uid() == 0 && m.gid() == self.gid
            && matches!(m.mode() & 0o7777, 0o440 | 0o640)
            && m.nlink() == 1 && m.len() == self.bytes
            && m.dev() == self.dev && m.ino() == self.ino
            && m.mtime() == self.mtime && m.mtime_nsec() == self.mtime_nsec
            && m.ctime() == self.ctime && m.ctime_nsec() == self.ctime_nsec
    }
    pub(super) fn check_file(&self) -> Result<(), Error> {
        trusted_tree(&self.path, false)?;
        if !self.same(&fs::symlink_metadata(&self.path)?) { return Err(Error::Invalid); }
        Ok(())
    }
    pub(super) fn matches(&self, c: &Correlation, review: &Review) -> bool {
        self.sha256 == c.manifest.key.model && self.sha256 != [0; 32]
            && self.gid == review.gid && self.gid != 0 && self.bytes > 24 && self.ino != 0
            && model_arg(&review.args).is_some_and(|p| p == self.path)
    }
    pub(super) fn mapped_by(&self, pid: u32) -> Result<bool, Error> {
        self.check_file()?;
        let path = Path::new("/proc").join(pid.to_string()).join("maps");
        mapped(&small_text(&path, MAX_MAPS)?, self.dev, self.ino, &self.path)
    }
}

/// One explicit model flag. Alternate model sources, multi-model router
/// mode, adapters, downloads and non-mmap execution are not supported here.
/// Other reviewed flags are still host responsibility, not model input.
fn model_arg(args: &[String]) -> Option<PathBuf> {
    let mut result = None;
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        match a.as_str() {
            "--model" => {
                let p = PathBuf::from(iter.next()?);
                if !p.is_absolute() || result.replace(p).is_some() { return None; }
            }
            "-m" | "--no-mmap" | "--model-url" | "--hf-repo" | "--hf-file" |
            "-hf" | "--lora" | "--lora-scaled" | "--mmproj" | "--models-dir" |
            "--draft-model" | "--model-draft" | "--config" => return None,
            a if a.starts_with("--model=") || a.starts_with("--model-")
                || a.starts_with("--hf-") || a.starts_with("--lora")
                || a.starts_with("--mmproj") || a.starts_with("--draft-model")
                || a.starts_with("--models-") || a.starts_with("--config=") => return None,
            _ => {}
        }
    }
    result
}

// Linux dev_t encoding (glibc major/minor layout). Match maps' device
// numbers as well as inode/path; a same-number inode on another fs fails.
fn device(dev: u64) -> (u64, u64) {
    (((dev >> 8) & 0xfff) | ((dev >> 32) & 0xfffff000),
        (dev & 0xff) | ((dev >> 12) & 0xffffff00))
}
fn mapped(text: &str, dev: u64, ino: u64, path: &Path) -> Result<bool, Error> {
    let expected = path.to_str().ok_or(Error::Invalid)?;
    // Reject ambiguous proc maps escaping rather than normalize a pathname.
    if expected.bytes().any(|b| b.is_ascii_whitespace() || b == b'\\') {
        return Err(Error::Invalid);
    }
    let mut found = false;
    for line in text.lines() {
        let mut p = line.split_whitespace();
        let _range = p.next().ok_or(Error::Invalid)?;
        let perms = p.next().ok_or(Error::Invalid)?;
        let _offset = p.next().ok_or(Error::Invalid)?;
        let d = p.next().ok_or(Error::Invalid)?;
        let i: u64 = p.next().and_then(|v| v.parse().ok()).ok_or(Error::Invalid)?;
        if i != ino { continue; }
        let (major, minor) = d.split_once(':').ok_or(Error::Invalid)?;
        let actual = (u64::from_str_radix(major, 16).map_err(|_| Error::Invalid)?,
            u64::from_str_radix(minor, 16).map_err(|_| Error::Invalid)?);
        if actual != device(dev) { continue; }
        if p.next() != Some(expected) || p.next().is_some()
            || !perms.starts_with('r') || perms.as_bytes().get(1) != Some(&b'-') {
            return Err(Error::Invalid);
        }
        found = true;
    }
    Ok(found)
}

/// Sealed, non-cloneable preflight result. Full-file hashing is cancellable
/// and explicitly performed outside F20/F19 scheduler critical sections.
pub struct VerifiedModel(Record);
impl VerifiedModel {
    pub fn verify(path: &Path, expected: [u8; 32], gid: u32, max_bytes: u64,
        mut progress: impl FnMut(u64) -> bool) -> Result<Self, Error> {
        if expected == [0; 32] || gid == 0 || max_bytes <= 24 || euid()? != 0 {
            return Err(Error::Invalid);
        }
        trusted_tree(path, false)?;
        let named = fs::symlink_metadata(path)?;
        if named.len() > max_bytes || named.len() <= 24 { return Err(Error::Limit); }
        let record = Record { path: path.to_owned(), sha256: expected, bytes: named.len(),
            dev: named.dev(), ino: named.ino(), mtime: named.mtime(), mtime_nsec: named.mtime_nsec(),
            ctime: named.ctime(), ctime_nsec: named.ctime_nsec(), gid };
        if !record.same(&named) { return Err(Error::Invalid); }
        let mut file = File::open(path)?;
        if !record.same(&file.metadata()?) || !progress(0) { return Err(Error::Unresolved); }
        // Use the existing format parser, not a second GGUF parser.
        let metadata = ai_gguf_format::read_metadata(std::io::BufReader::new(&mut file),
            MAX_METADATA.min(record.bytes))?;
        if metadata.architecture.as_deref().is_none_or(str::is_empty)
            || metadata.file_type.is_none() { return Err(Error::Invalid); }
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(0))?;
        let mut hash = Sha256::new();
        let mut total = 0u64;
        let mut buf = [0; 64 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 { break; }
            total = total.checked_add(n as u64).ok_or(Error::Limit)?;
            if total > record.bytes || !progress(total) { return Err(Error::Unresolved); }
            hash.update(&buf[..n]);
        }
        let actual: [u8; 32] = hash.finalize().into();
        if total != record.bytes || actual != expected || !record.same(&file.metadata()?) {
            return Err(Error::Invalid);
        }
        record.check_file()?;
        Ok(Self(record))
    }
    pub fn digest(&self) -> [u8; 32] { self.0.sha256 }
    pub fn bytes(&self) -> u64 { self.0.bytes }
    pub(super) fn into_record(self) -> Record { self.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapping_must_match_device_inode_path_and_read_only() {
        let path = Path::new("/models/model.gguf");
        let text = "1000-2000 r--p 00000000 08:01 123 /models/model.gguf";
        assert!(matches!(mapped(text, 0x801, 123, path), Ok(true)));
        assert!(matches!(mapped(text, 0x802, 123, path), Ok(false)));
        assert!(matches!(mapped(text, 0x801, 124, path), Ok(false)));
        assert!(mapped(&format!("{text} (deleted)"), 0x801, 123, path).is_err());
        assert!(mapped(&text.replace("r--p","rw-p"), 0x801, 123, path).is_err());
        assert!(mapped(&text.replace("model.gguf","other.gguf"), 0x801, 123, path).is_err());
    }
    #[test]
    fn model_flag_rejects_alternate_or_duplicate_sources() {
        let args = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(model_arg(&args(&["--model","/models/a.gguf"])), Some(PathBuf::from("/models/a.gguf")));
        for bad in [&["--model","/a","--model","/b"][..], &["--model","/a","--hf-repo","x"],
            &["--model","/a","--no-mmap"], &["--model","relative"], &["-m","/a"]] {
            assert!(model_arg(&args(bad)).is_none());
        }
    }
}
