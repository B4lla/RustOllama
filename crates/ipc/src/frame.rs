//! D04 byte framing for an already-established stream. This module deliberately
//! has no listener, authentication, protobuf decoder or deadline policy.
//! A partial or invalid frame poisons the connection: close it, do not resync.
use std::{
    fmt,
    io::{self, Read, Write},
};

pub const MAX_CONTROL_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BLOB_CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Control,
    BlobChunk,
}
impl FrameKind {
    fn limit(self) -> usize {
        match self {
            Self::Control => MAX_CONTROL_BYTES,
            Self::BlobChunk => MAX_BLOB_CHUNK_BYTES,
        }
    }
}

#[derive(Debug)]
pub enum FrameError {
    Empty,
    TooLarge,
    Truncated,
    Allocation,
    Io(io::Error),
}
impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty IPC frame",
            Self::TooLarge => "IPC frame exceeds limit",
            Self::Truncated => "truncated IPC frame",
            Self::Allocation => "IPC frame allocation failed",
            Self::Io(_) => "IPC frame I/O failed",
        })
    }
}
impl std::error::Error for FrameError {}

fn map_read(err: io::Error) -> FrameError {
    if err.kind() == io::ErrorKind::UnexpectedEof {
        FrameError::Truncated
    } else {
        FrameError::Io(err)
    }
}
fn validate(len: usize, kind: FrameKind) -> Result<(), FrameError> {
    if len == 0 {
        return Err(FrameError::Empty);
    }
    if len > kind.limit() {
        return Err(FrameError::TooLarge);
    }
    Ok(())
}

/// Returns None only for clean EOF before any header byte. An incomplete
/// header/body is an error. Read deadlines must be applied by the transport.
/// The trusted negotiated protocol chooses the kind; never let a peer increase
/// the allowed size by labelling its own data differently.
pub fn read_frame(reader: &mut impl Read, kind: FrameKind) -> Result<Option<Vec<u8>>, FrameError> {
    read_frame_limited(reader, kind, kind.limit())
}

/// The negotiated endpoint may further reduce, never raise, the hard cap.
pub fn read_frame_limited(
    reader: &mut impl Read,
    kind: FrameKind,
    limit: usize,
) -> Result<Option<Vec<u8>>, FrameError> {
    if limit == 0 || limit > kind.limit() {
        return Err(FrameError::TooLarge);
    }
    let mut header = [0_u8; 4];
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameError::Io(err)),
        }
    }
    reader.read_exact(&mut header[1..]).map_err(map_read)?;
    let len = usize::try_from(u32::from_be_bytes(header)).map_err(|_| FrameError::TooLarge)?;
    validate(len, kind)?;
    if len > limit {
        return Err(FrameError::TooLarge);
    }
    let mut payload = Vec::new();
    payload
        .try_reserve_exact(len)
        .map_err(|_| FrameError::Allocation)?;
    payload.resize(len, 0);
    reader.read_exact(&mut payload).map_err(map_read)?;
    Ok(Some(payload))
}

/// Writes one frame; invalid lengths cause no I/O. If a valid write fails,
/// the caller must close the stream rather than replaying into a partial frame.
/// Flushing/batching is the transport's responsibility.
pub fn write_frame(
    writer: &mut impl Write,
    kind: FrameKind,
    payload: &[u8],
) -> Result<(), FrameError> {
    validate(payload.len(), kind)?;
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::TooLarge)?;
    writer
        .write_all(&len.to_be_bytes())
        .map_err(FrameError::Io)?;
    writer.write_all(payload).map_err(FrameError::Io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    struct OneByte<R>(R);
    impl<R: Read> Read for OneByte<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = buf.len().min(1);
            self.0.read(&mut buf[..len])
        }
    }
    struct OneByteWriter(Vec<u8>);
    impl Write for OneByteWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let len = buf.len().min(1);
            self.0.extend_from_slice(&buf[..len]);
            Ok(len)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn partial_io_and_multiple_frames() -> Result<(), FrameError> {
        let mut writer = OneByteWriter(Vec::new());
        write_frame(&mut writer, FrameKind::Control, b"abc")?;
        write_frame(&mut writer, FrameKind::BlobChunk, b"d")?;
        assert_eq!(writer.0, [0, 0, 0, 3, b'a', b'b', b'c', 0, 0, 0, 1, b'd']);
        let mut reader = OneByte(Cursor::new(writer.0));
        assert_eq!(
            read_frame(&mut reader, FrameKind::Control)?,
            Some(b"abc".to_vec())
        );
        assert_eq!(
            read_frame(&mut reader, FrameKind::BlobChunk)?,
            Some(b"d".to_vec())
        );
        assert_eq!(read_frame(&mut reader, FrameKind::Control)?, None);
        Ok(())
    }
    #[test]
    fn truncated_headers_and_bodies() {
        for bytes in [&[0_u8][..], &[0, 0, 0][..], &[0, 0, 0, 2, 7][..]] {
            assert!(matches!(
                read_frame(&mut Cursor::new(bytes), FrameKind::Control),
                Err(FrameError::Truncated)
            ));
        }
    }
    #[test]
    fn invalid_lengths_are_rejected_before_body_io() {
        let mut oversized = Cursor::new([0xff_u8; 4]);
        assert!(matches!(
            read_frame(&mut oversized, FrameKind::Control),
            Err(FrameError::TooLarge)
        ));
        assert_eq!(oversized.position(), 4);
        assert!(matches!(
            read_frame(&mut Cursor::new([0_u8; 4]), FrameKind::Control),
            Err(FrameError::Empty)
        ));
        let mut writer = Vec::new();
        assert!(matches!(
            write_frame(&mut writer, FrameKind::Control, &[]),
            Err(FrameError::Empty)
        ));
        assert!(matches!(
            write_frame(
                &mut writer,
                FrameKind::BlobChunk,
                &vec![0; MAX_BLOB_CHUNK_BYTES + 1]
            ),
            Err(FrameError::TooLarge)
        ));
        assert!(writer.is_empty());
    }
    #[test]
    fn exact_boundaries() -> Result<(), FrameError> {
        for (kind, len) in [
            (FrameKind::Control, MAX_CONTROL_BYTES),
            (FrameKind::BlobChunk, MAX_BLOB_CHUNK_BYTES),
        ] {
            let mut wire = Vec::new();
            let bytes = vec![42; len];
            write_frame(&mut wire, kind, &bytes)?;
            assert_eq!(read_frame(&mut Cursor::new(wire), kind)?, Some(bytes));
        }
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn actual_unix_stream_pair() -> Result<(), Box<dyn std::error::Error>> {
        use std::{os::unix::net::UnixStream, time::Duration};
        let (mut client, mut server) = UnixStream::pair()?;
        client.set_write_timeout(Some(Duration::from_secs(2)))?;
        server.set_read_timeout(Some(Duration::from_secs(2)))?;
        write_frame(&mut client, FrameKind::Control, b"frame")?;
        assert_eq!(
            read_frame(&mut server, FrameKind::Control)?,
            Some(b"frame".to_vec())
        );
        drop(client);
        assert_eq!(read_frame(&mut server, FrameKind::Control)?, None);
        Ok(())
    }
}
