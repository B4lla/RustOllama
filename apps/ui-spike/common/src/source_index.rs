//! Sparse page index for trusted synthetic source files. No persistent file
//! handle, no source text retained, and no authenticated snapshot claim.
use std::{fs::File, io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    sync::{Arc, atomic::AtomicBool}, time::SystemTime};
use crate::{chat_index::check_cancel, invalid, plain_row, regular_file, source_path,
    Display, Panel, Source, MAX_FILE_BYTES, MAX_LINE_BYTES, MAX_SOURCE_LINES, PAGE_SIZE};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
struct Stamp { bytes: u64, modified: SystemTime }
fn stamp(file: &File) -> io::Result<Stamp> {
    let m = file.metadata()?;
    if !m.is_file() || m.len() > MAX_FILE_BYTES { return Err(invalid("source file budget")); }
    Ok(Stamp { bytes: m.len(), modified: m.modified()? })
}
fn physical_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<usize> {
    bytes.clear();
    let n = reader.take((MAX_LINE_BYTES + 1) as u64).read_until(b'\n', bytes)?;
    if n > MAX_LINE_BYTES { return Err(invalid("source line budget")); }
    Ok(n)
}

pub(crate) struct SourceIndex {
    offsets: Vec<u64>, // one per page, including zero even for empty files
    count: usize,
    stamp: Stamp,
}
impl SourceIndex {
    fn build(file: &mut File, cancel: Option<&AtomicBool>) -> io::Result<Self> {
        check_cancel(cancel)?;
        let before = stamp(file)?;
        file.seek(SeekFrom::Start(0))?;
        let mut reader = BufReader::new(&mut *file);
        let mut bytes = Vec::with_capacity(MAX_LINE_BYTES + 1);
        let mut offsets = vec![0];
        let mut count = 0usize;
        let mut offset = 0u64;
        loop {
            check_cancel(cancel)?;
            let n = physical_line(&mut reader, &mut bytes)?;
            if n == 0 { break; }
            if count >= MAX_SOURCE_LINES { return Err(invalid("source row budget")); }
            if count != 0 && count % PAGE_SIZE == 0 { offsets.push(offset); }
            count += 1;
            offset += n as u64;
            if offset > MAX_FILE_BYTES { return Err(invalid("source byte budget")); }
        }
        drop(reader);
        check_cancel(cancel)?;
        if offset != before.bytes || stamp(file)? != before {
            return Err(invalid("source changed during indexing"));
        }
        Ok(Self { offsets, count, stamp: before })
    }

    fn page(&self, file: &mut File, source: Source, start: usize,
        cancel: Option<&AtomicBool>) -> io::Result<Display> {
        check_cancel(cancel)?;
        if stamp(file)? != self.stamp { return Err(invalid("source changed; refresh required")); }
        if start % PAGE_SIZE != 0 || (start != 0 && start >= self.count) {
            return Err(invalid("source page outside index"));
        }
        let page = start / PAGE_SIZE;
        let offset = *self.offsets.get(page).ok_or_else(|| invalid("source page missing"))?;
        let expected_end = self.offsets.get(page + 1).copied().unwrap_or(self.stamp.bytes);
        let end = (start + PAGE_SIZE).min(self.count);
        file.seek(SeekFrom::Start(offset))?;
        let mut reader = BufReader::new(&mut *file);
        let mut bytes = Vec::with_capacity(MAX_LINE_BYTES + 1);
        let mut rows = Vec::with_capacity(end - start);
        let mut observed = offset;
        for line in start..end {
            check_cancel(cancel)?;
            let n = physical_line(&mut reader, &mut bytes)?;
            if n == 0 { return Err(invalid("source index no longer matches file")); }
            observed += n as u64;
            if bytes.last() == Some(&b'\n') { let _ = bytes.pop(); }
            if bytes.last() == Some(&b'\r') { let _ = bytes.pop(); }
            let text = std::str::from_utf8(&bytes).map_err(|_| invalid("invalid source UTF-8"))?;
            rows.push(plain_row(line, text.to_owned())?);
        }
        drop(reader);
        check_cancel(cancel)?;
        if observed != expected_end || stamp(file)? != self.stamp {
            return Err(invalid("source changed during page read"));
        }
        Ok(Display { panel: Panel::Source, start, rows: Arc::new(rows), has_more: end < self.count,
            error: None, source_name: Some(source.name()), loading: false })
    }
}

/// Open the current path for each request. Reuse offsets only when its
/// observed length and modification time match; a refresh drops the cache.
pub(crate) fn indexed_page(root: &Path, source: Source, start: usize,
    cancel: Option<&AtomicBool>, index: &mut Option<Arc<SourceIndex>>) -> io::Result<Display> {
    check_cancel(cancel)?;
    let mut file = regular_file(&source_path(root, source)?, MAX_FILE_BYTES)?;
    if index.is_none() {
        *index = Some(Arc::new(SourceIndex::build(&mut file, cancel)?));
    }
    index.as_ref().ok_or_else(|| invalid("source index unavailable"))?
        .page(&mut file, source, start, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, sync::atomic::Ordering};
    #[test]
    fn sparse_offsets_seek_exact_boundaries_and_last_unterminated_line() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("large.rs");
        fs::write(&path, format!("{}última", "日本語\r\n".repeat(200)))?;
        let mut index = None;
        let first = indexed_page(dir.path(), Source::Large, 0, None, &mut index)?;
        let saved = Arc::clone(index.as_ref().ok_or_else(|| invalid("missing index"))?);
        assert_eq!(saved.offsets.len(), 3);
        assert_eq!(saved.count, 201);
        assert_eq!(first.rows.len(), PAGE_SIZE);
        assert!(first.has_more);
        let last = indexed_page(dir.path(), Source::Large, 200, None, &mut index)?;
        assert_eq!(last.rows.len(), 1);
        assert_eq!(last.rows[0].index, 200);
        assert!(last.rows[0].text.ends_with("última"));
        assert!(!last.has_more);
        assert!(Arc::ptr_eq(&saved, index.as_ref().ok_or_else(|| invalid("missing index"))?));
        assert!(indexed_page(dir.path(), Source::Large, 201, None, &mut index).is_err());
        assert!(indexed_page(dir.path(), Source::Large, 300, None, &mut index).is_err());
        Ok(())
    }

    #[test]
    fn changed_length_requires_new_index_and_empty_is_valid() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("large.rs");
        fs::write(&path, "x\n".repeat(101))?;
        let mut index = None;
        let _ = indexed_page(dir.path(), Source::Large, 0, None, &mut index)?;
        fs::OpenOptions::new().append(true).open(&path)?.write_all(b"new\n")?;
        assert!(indexed_page(dir.path(), Source::Large, 100, None, &mut index).is_err());
        fs::write(&path, "")?;
        index = None;
        let empty = indexed_page(dir.path(), Source::Large, 0, None, &mut index)?;
        assert!(empty.rows.is_empty() && !empty.has_more);
        Ok(())
    }

    #[test]
    fn cancellation_and_overlong_lines_do_not_publish_pages() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("large.rs");
        fs::write(&path, "x".repeat(MAX_LINE_BYTES + 1))?;
        let mut index = None;
        assert!(indexed_page(dir.path(), Source::Large, 0, None, &mut index).is_err());
        assert!(index.is_none());
        fs::write(&path, "ok\n".repeat(101))?;
        let flag = AtomicBool::new(true);
        assert_eq!(indexed_page(dir.path(), Source::Large, 0, Some(&flag), &mut index)
            .err().map(|e| e.kind()), Some(io::ErrorKind::Interrupted));
        assert!(index.is_none());
        flag.store(false, Ordering::Release);
        let _ = indexed_page(dir.path(), Source::Large, 0, Some(&flag), &mut index)?;
        flag.store(true, Ordering::Release);
        assert_eq!(indexed_page(dir.path(), Source::Large, 100, Some(&flag), &mut index)
            .err().map(|e| e.kind()), Some(io::ErrorKind::Interrupted));
        Ok(())
    }
}
