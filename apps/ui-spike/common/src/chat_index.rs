//! Bounded on-disk fixture index: retain byte offsets, not the chat history.
//! Metadata change detection is advisory, not authenticated immutability.
use std::{fs::File, io::{self, BufRead, BufReader, Read, Seek, SeekFrom}, time::SystemTime};
use crate::{invalid, message_row, Row, MAX_FILE_BYTES, MAX_LINE_BYTES, PAGE_SIZE};
use ai_performance::MESSAGE_COUNT;

#[derive(PartialEq, Eq)]
struct Stamp { bytes: u64, modified: SystemTime }
fn stamp(file: &File) -> io::Result<Stamp> {
    let m = file.metadata()?;
    if !m.is_file() || m.len() > MAX_FILE_BYTES { return Err(invalid("chat fixture exceeds file budget")); }
    Ok(Stamp { bytes: m.len(), modified: m.modified()? })
}

fn physical_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<usize> {
    bytes.clear();
    let n = reader.take((MAX_LINE_BYTES+1) as u64).read_until(b'\n', bytes)?;
    if n > MAX_LINE_BYTES { return Err(invalid("chat fixture line too long")); }
    Ok(n)
}

pub(crate) struct ChatIndex {
    file: File,
    offsets: Vec<u64>, // includes end sentinel
    stamp: Stamp,
}
impl ChatIndex {
    pub(crate) fn build(mut file: File) -> io::Result<Self> {
        let before = stamp(&file)?;
        file.seek(SeekFrom::Start(0))?;
        let mut offsets = vec![0u64];
        let mut reader = BufReader::new(&file);
        let mut bytes = Vec::with_capacity(MAX_LINE_BYTES+1);
        let mut offset = 0u64;
        loop {
            let n = physical_line(&mut reader, &mut bytes)?;
            if n == 0 { break; }
            offset += n as u64;
            if offset > MAX_FILE_BYTES || offsets.len() > MESSAGE_COUNT {
                return Err(invalid("chat fixture index budget exceeded"));
            }
            offsets.push(offset);
        }
        drop(reader);
        if offset != before.bytes || stamp(&file)? != before { return Err(invalid("chat changed during indexing")); }
        Ok(Self { file, offsets, stamp: before })
    }
    pub(crate) fn count(&self) -> usize { self.offsets.len()-1 }
    pub(crate) fn last_start(&self) -> usize { self.count().saturating_sub(1)/PAGE_SIZE*PAGE_SIZE }
    pub(crate) fn page(&self, start: usize) -> io::Result<(Vec<Row>, bool)> {
        if stamp(&self.file)? != self.stamp { return Err(invalid("chat changed; refresh required")); }
        let count = self.count();
        if (count == 0 && start != 0) || (count != 0 && start >= count) {
            return Err(invalid("chat page outside fixture bounds"));
        }
        let end = (start + PAGE_SIZE).min(count);
        let mut file = self.file.try_clone()?;
        file.seek(SeekFrom::Start(self.offsets[start]))?;
        let mut reader = BufReader::new(file);
        let mut bytes = Vec::with_capacity(MAX_LINE_BYTES+1);
        let mut rows = Vec::with_capacity(end-start);
        for index in start..end {
            let n = physical_line(&mut reader, &mut bytes)?;
            if n as u64 != self.offsets[index+1]-self.offsets[index] {
                return Err(invalid("chat index no longer matches file"));
            }
            if bytes.last() == Some(&b'\n') { let _ = bytes.pop(); }
            if bytes.last() == Some(&b'\r') { let _ = bytes.pop(); }
            let line = std::str::from_utf8(&bytes).map_err(|_| invalid("invalid chat UTF-8"))?;
            rows.push(message_row(index, line.to_owned())?);
        }
        if stamp(&self.file)? != self.stamp { return Err(invalid("chat changed during page read")); }
        Ok((rows, end < count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    #[test]
    fn exact_pages_and_direct_last_page() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        for i in 0..201 {
            writeln!(file, "{{\"id\":{i},\"role\":\"assistant\",\"text\":\"fixture\"}}")?;
        }
        let index = ChatIndex::build(file)?;
        assert_eq!(index.count(), 201);
        assert_eq!(index.last_start(), 200);
        let (last, more) = index.page(200)?;
        assert_eq!(last[0].index, 200);
        assert!(!more);
        assert_eq!(index.page(0)?.0.len(), PAGE_SIZE);
        assert!(index.page(201).is_err());
        Ok(())
    }
    #[test]
    fn only_visible_rows_decode_and_empty_is_valid() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        for i in 0..100 { writeln!(file, "{{\"id\":{i},\"role\":\"user\",\"text\":\"ok\"}}")?; }
        writeln!(file, "bad JSON")?;
        let index = ChatIndex::build(file)?;
        assert!(index.page(0)?.1);
        assert!(index.page(100).is_err());
        let empty = ChatIndex::build(tempfile::tempfile()?)?;
        assert_eq!(empty.page(0)?, (Vec::new(), false));
        Ok(())
    }
    #[test]
    fn changed_file_and_overlong_lines_fail_closed() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chat");
        fs::write(&path, "{\"id\":0,\"role\":\"user\",\"text\":\"ok\"}\n")?;
        let index = ChatIndex::build(File::open(&path)?)?;
        fs::OpenOptions::new().append(true).open(&path)?.write_all(b"new\n")?;
        assert!(index.page(0).is_err());
        drop(index);
        fs::write(&path, "x".repeat(MAX_LINE_BYTES+1))?;
        assert!(ChatIndex::build(File::open(&path)?).is_err());
        Ok(())
    }
}
