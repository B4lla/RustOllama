use std::io::{self, Read};

#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u32,
    pub tensors: u64,
    pub metadata: u64,
}

/// Read exactly 24 bytes. Not a complete integrity or compatibility check.
/// The laboratory reader accepts little-endian v2/v3 headers only.
pub fn read_header(mut reader: impl Read) -> io::Result<Header> {
    let mut magic = [0; 4];
    let mut version = [0; 4];
    let mut tensors = [0; 8];
    let mut metadata = [0; 8];
    reader.read_exact(&mut magic)?;
    reader.read_exact(&mut version)?;
    reader.read_exact(&mut tensors)?;
    reader.read_exact(&mut metadata)?;
    let version = u32::from_le_bytes(version);
    let tensors = u64::from_le_bytes(tensors);
    if &magic != b"GGUF" || !matches!(version, 2 | 3) || tensors == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported GGUF header",
        ));
    }
    Ok(Header {
        version,
        tensors,
        metadata: u64::from_le_bytes(metadata),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_header_only() -> io::Result<()> {
        let mut data = b"GGUF".to_vec();
        data.extend_from_slice(&3_u32.to_le_bytes());
        data.extend_from_slice(&1_u64.to_le_bytes());
        data.extend_from_slice(&2_u64.to_le_bytes());
        assert_eq!(
            read_header(data.as_slice())?,
            Header {
                version: 3,
                tensors: 1,
                metadata: 2
            }
        );
        assert!(read_header(&data[..23]).is_err());
        data[0] = b'X';
        assert!(read_header(data.as_slice()).is_err());
        Ok(())
    }
}

/// Untrusted, declared metadata; never proof of runtime capability or license.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub version: u32,
    pub tensors: u64,
    pub entries: u64,
    pub name: Option<String>,
    pub architecture: Option<String>,
    pub license: Option<String>,
    pub file_type: Option<u32>,
    pub context_length: Option<u64>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unsupported or malformed GGUF metadata",
    )
}
fn u32le(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn u64le(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
// Candidate defensive cap for selected strings and keys, not a GGUF format limit.
fn string(r: &mut impl Read) -> io::Result<String> {
    let len = u64le(r)?;
    if len > 4096 {
        return Err(invalid());
    }
    let mut bytes = vec![0; usize::try_from(len).map_err(|_| invalid())?];
    r.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| invalid())
}
fn skip(r: &mut io::Take<impl Read>, n: u64) -> io::Result<()> {
    if n > r.limit() {
        return Err(invalid());
    }
    if io::copy(&mut r.take(n), &mut io::sink())? != n {
        return Err(invalid());
    }
    Ok(())
}
fn width(kind: u32) -> Option<u64> {
    match kind {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}
fn skip_value(r: &mut io::Take<impl Read>, kind: u32) -> io::Result<()> {
    if let Some(n) = width(kind) {
        return skip(r, n);
    }
    match kind {
        8 => {
            let len = u64le(r)?;
            skip(r, len)
        }
        9 => {
            let item = u32le(r)?;
            let count = u64le(r)?;
            if let Some(n) = width(item) {
                return skip(r, n.checked_mul(count).ok_or_else(invalid)?);
            }
            // Nested arrays deliberately unsupported in this initial reader.
            if item != 8 || count > r.limit() / 8 {
                return Err(invalid());
            }
            for _ in 0..count {
                let len = u64le(r)?;
                skip(r, len)?;
            }
            Ok(())
        }
        _ => Err(invalid()),
    }
}

/// Reads only the metadata prefix; no tensor parsing, no model execution.
/// The caller supplies the byte budget (including the header). Unknown values
/// are streamed/discarded rather than allocating token vocabulary arrays.
pub fn read_metadata(reader: impl Read, budget: u64) -> io::Result<Metadata> {
    Ok(read_prefix(reader, budget, false)?.0)
}

/// Declared standard Llama decoder layer count for the strict lab profile.
/// This is not a tensor audit or a claim that the model executes on a device.
pub fn read_llama_block_count(reader: impl Read, budget: u64) -> io::Result<u32> {
    let (meta, blocks) = read_prefix(reader, budget, true)?;
    if meta.architecture.as_deref() != Some("llama") {
        return Err(invalid());
    }
    blocks.filter(|n| *n > 0).ok_or_else(invalid)
}

fn read_prefix(
    reader: impl Read,
    budget: u64,
    read_llama: bool,
) -> io::Result<(Metadata, Option<u32>)> {
    let mut r = reader.take(budget);
    let h = read_header(&mut r)?;
    if h.metadata > r.limit() / 13 {
        return Err(invalid());
    }
    let mut out = Metadata {
        version: h.version,
        tensors: h.tensors,
        entries: h.metadata,
        name: None,
        architecture: None,
        license: None,
        file_type: None,
        context_length: None,
    };
    let mut contexts = std::collections::BTreeMap::new();
    let mut blocks = None;
    // Bound the number of retained architecture context candidates independently.
    for _ in 0..h.metadata {
        let key = string(&mut r)?;
        let kind = u32le(&mut r)?;
        let target = match key.as_str() {
            "general.name" => Some(&mut out.name),
            "general.architecture" => Some(&mut out.architecture),
            "general.license" => Some(&mut out.license),
            _ => None,
        };
        if let Some(target) = target {
            if kind != 8 || target.is_some() {
                return Err(invalid());
            }
            *target = Some(string(&mut r)?);
        } else if key == "general.file_type" {
            if kind != 4 || out.file_type.is_some() {
                return Err(invalid());
            }
            out.file_type = Some(u32le(&mut r)?);
        } else if read_llama && key == "llama.block_count" {
            if kind != 4 || blocks.is_some() {
                return Err(invalid());
            }
            blocks = Some(u32le(&mut r)?);
        } else if key.ends_with(".context_length") && matches!(kind, 4 | 10) {
            let n = if kind == 4 {
                u64::from(u32le(&mut r)?)
            } else {
                u64le(&mut r)?
            };
            if contexts.len() >= 128 || contexts.insert(key, n).is_some() {
                return Err(invalid());
            }
        } else {
            skip_value(&mut r, kind)?;
        }
    }
    if let Some(arch) = &out.architecture {
        out.context_length = contexts.get(&format!("{arch}.context_length")).copied();
    }
    // At least one byte must follow the metadata (tensor descriptors/data).
    // This does NOT establish that the descriptor block or tensors are valid.
    let mut next = [0; 1];
    r.read_exact(&mut next)?;
    Ok((out, blocks))
}

#[cfg(test)]
mod metadata_tests {
    use super::*;

    fn prefix(entries: u64) -> Vec<u8> {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend_from_slice(&3_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u64.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes
    }
    fn key(bytes: &mut Vec<u8>, name: &str, kind: u32) {
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&kind.to_le_bytes());
    }
    #[test]
    fn arc_lab_reads_only_unambiguous_standard_llama_blocks() {
        let fixture = |arch: &str, counts: &[u32]| {
            let mut data = prefix(1 + counts.len() as u64);
            for n in counts {
                key(&mut data, "llama.block_count", 4);
                data.extend_from_slice(&n.to_le_bytes());
            }
            key(&mut data, "general.architecture", 8);
            data.extend_from_slice(&(arch.len() as u64).to_le_bytes());
            data.extend_from_slice(arch.as_bytes());
            data.push(0);
            data
        };
        assert!(matches!(
            read_llama_block_count(fixture("llama", &[2]).as_slice(), 1024),
            Ok(2)
        ));
        for data in [
            fixture("qwen", &[2]),
            fixture("llama", &[]),
            fixture("llama", &[0]),
            fixture("llama", &[2, 2]),
        ] {
            assert!(read_llama_block_count(data.as_slice(), 1024).is_err());
        }
    }

    #[test]
    fn rejects_metadata_only() {
        let data = prefix(0);
        assert!(read_metadata(data.as_slice(), 1024).is_err());
    }
    #[test]
    fn rejects_array_size_overflow() {
        let mut data = prefix(1);
        key(&mut data, "test", 9);
        data.extend_from_slice(&10_u32.to_le_bytes());
        data.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(read_metadata(data.as_slice(), 1024).is_err());
    }
    #[test]
    fn unknown_values_are_skipped_and_missing_fields_remain_unknown() -> io::Result<()> {
        let mut data = prefix(1);
        key(&mut data, "test", 9);
        data.extend_from_slice(&4_u32.to_le_bytes());
        data.extend_from_slice(&2_u64.to_le_bytes());
        data.extend_from_slice(&1_u32.to_le_bytes());
        data.extend_from_slice(&2_u32.to_le_bytes());
        data.push(0);
        let meta = read_metadata(data.as_slice(), data.len() as u64)?;
        assert_eq!(meta.entries, 1);
        assert_eq!(meta.architecture, None);
        assert_eq!(meta.context_length, None);
        assert_eq!(meta.license, None);
        Ok(())
    }
}
