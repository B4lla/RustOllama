//! One-way metadata for an already-authorized, inherited local pipe.
//! This is not a request protocol, replay log, or authentication mechanism.
use std::io::{self, Read};

pub const SIZE: usize = 12;
const MAGIC: &[u8; 4] = b"F15V";
const MAX_PROMPT: u16 = 511;
const MAX_SAMPLED: u16 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Update {
    Started,
    LoadingModel,
    EvaluatingPrompt(u16),
    Generating { prompt: u16, sampled: u16 },
    AwaitingReview { prompt: u16, completion: u16 },
    Cancelled,
    TimedOut,
    Failed,
    AuthorizationLost,
    UnconfirmedExit,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid delegation progress stream",
    )
}

impl Update {
    fn fields(self) -> (u8, u16, u16) {
        match self {
            Self::Started => (1, 0, 0),
            Self::LoadingModel => (2, 0, 0),
            Self::EvaluatingPrompt(prompt) => (3, prompt, 0),
            Self::Generating { prompt, sampled } => (4, prompt, sampled),
            Self::AwaitingReview { prompt, completion } => (5, prompt, completion),
            Self::Cancelled => (6, 0, 0),
            Self::TimedOut => (7, 0, 0),
            Self::Failed => (8, 0, 0),
            Self::AuthorizationLost => (9, 0, 0),
            Self::UnconfirmedExit => (10, 0, 0),
        }
    }

    fn from_fields(phase: u8, prompt: u16, count: u16) -> io::Result<Self> {
        if prompt > MAX_PROMPT || count > MAX_SAMPLED || prompt + count > 512 {
            return Err(invalid());
        }
        Ok(match (phase, prompt, count) {
            (1, 0, 0) => Self::Started,
            (2, 0, 0) => Self::LoadingModel,
            (3, 1.., 0) => Self::EvaluatingPrompt(prompt),
            (4, 1.., 1..) => Self::Generating {
                prompt,
                sampled: count,
            },
            (5, 1.., 1..) => Self::AwaitingReview {
                prompt,
                completion: count,
            },
            (6, 0, 0) => Self::Cancelled,
            (7, 0, 0) => Self::TimedOut,
            (8, 0, 0) => Self::Failed,
            (9, 0, 0) => Self::AuthorizationLost,
            (10, 0, 0) => Self::UnconfirmedExit,
            _ => return Err(invalid()),
        })
    }

    pub fn terminal(self) -> bool {
        self.fields().0 >= 5
    }

    pub fn encode(self) -> io::Result<[u8; SIZE]> {
        let (phase, prompt, count) = self.fields();
        Self::from_fields(phase, prompt, count)?;
        let mut bytes = [0; SIZE];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[4] = 1;
        bytes[5] = phase;
        bytes[6..8].copy_from_slice(&prompt.to_le_bytes());
        bytes[8..10].copy_from_slice(&count.to_le_bytes());
        Ok(bytes)
    }

    pub fn decode(bytes: [u8; SIZE]) -> io::Result<Self> {
        if &bytes[..4] != MAGIC || bytes[4] != 1 || bytes[10..] != [0, 0] {
            return Err(invalid());
        }
        Self::from_fields(
            bytes[5],
            u16::from_le_bytes([bytes[6], bytes[7]]),
            u16::from_le_bytes([bytes[8], bytes[9]]),
        )
    }
}

const CORRELATION_MAGIC: &[u8; 4] = b"F15K";
const CORRELATION_HEADER: usize = 38;
const MAX_TASK_ID: usize = 128;

/// The same run generation and task identifier used by the private status
/// catalog. Not an account, session, worker handle or proof of authorization.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Correlation {
    run_key: [u8; 32],
    task: String,
}

pub fn valid_task_id(task: &str) -> bool {
    !task.is_empty()
        && task.len() <= MAX_TASK_ID
        && task
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn display_run_key(key: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in key {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

impl Correlation {
    pub fn new(run_key: [u8; 32], task: &str) -> io::Result<Self> {
        if run_key == [0; 32] || !valid_task_id(task) {
            return Err(invalid());
        }
        Ok(Self {
            run_key,
            task: task.into(),
        })
    }

    pub fn run_key(&self) -> [u8; 32] {
        self.run_key
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(CORRELATION_HEADER + self.task.len());
        bytes.extend_from_slice(CORRELATION_MAGIC);
        bytes.push(1);
        bytes.push(self.task.len() as u8);
        bytes.extend_from_slice(&self.run_key);
        bytes.extend_from_slice(self.task.as_bytes());
        bytes
    }

    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let mut header = [0; CORRELATION_HEADER];
        input.read_exact(&mut header)?;
        let len = usize::from(header[5]);
        if &header[..4] != CORRELATION_MAGIC || header[4] != 1 || !(1..=MAX_TASK_ID).contains(&len)
        {
            return Err(invalid());
        }
        let mut task = [0; MAX_TASK_ID];
        input.read_exact(&mut task[..len])?;
        let key = header[6..].try_into().map_err(|_| invalid())?;
        let task = std::str::from_utf8(&task[..len]).map_err(|_| invalid())?;
        Self::new(key, task)
    }
}

/// Validates phase/counter progression for one inherited pipe. Publishers
/// coalesce intermediate observations, so the first frame and gaps are valid.
/// EOF is successful only after one terminal observation and no trailing data.
#[derive(Default)]
pub struct Reader {
    last: Option<Update>,
    poisoned: bool,
}

impl Reader {
    pub fn next(&mut self, input: &mut impl Read) -> io::Result<Option<Update>> {
        if self.poisoned {
            return Err(invalid());
        }
        let result = self.read(input);
        self.poisoned = result.is_err();
        result
    }

    fn read(&mut self, input: &mut impl Read) -> io::Result<Option<Update>> {
        let mut bytes = [0; SIZE];
        let first = loop {
            match input.read(&mut bytes[..1]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                other => break other?,
            }
        };
        if self.last.is_some_and(Update::terminal) {
            return if first == 0 { Ok(None) } else { Err(invalid()) };
        }
        if first == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "delegation ended without a final status",
            ));
        }
        input.read_exact(&mut bytes[1..])?;
        let update = Update::decode(bytes)?;
        if let Some(previous) = self.last {
            let (before, prompt, count) = previous.fields();
            let (after, other_prompt, other_count) = update.fields();
            if after < before
                || (after == before && (after != 4 || other_count <= count))
                || (prompt != 0 && other_prompt != 0 && prompt != other_prompt)
                || (other_prompt != 0 && other_count < count)
            {
                return Err(invalid());
            }
        }
        self.last = Some(update);
        Ok(Some(update))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coalescing_preserves_order_and_does_not_confirm_a_truncated_stream() -> io::Result<()> {
        let observed = Update::Generating {
            prompt: 5,
            sampled: 3,
        };
        let final_state = Update::AwaitingReview {
            prompt: 5,
            completion: 4,
        };
        let frames = [observed.encode()?, final_state.encode()?].concat();
        let mut reader = Reader::default();
        let mut input = frames.as_slice();
        assert_eq!(reader.next(&mut input)?, Some(observed));
        assert_eq!(reader.next(&mut input)?, Some(final_state));
        assert_eq!(reader.next(&mut input)?, None);

        for bogus in [
            observed.encode()?,
            Update::LoadingModel.encode()?,
            Update::AwaitingReview {
                prompt: 6,
                completion: 4,
            }
            .encode()?,
            Update::AwaitingReview {
                prompt: 5,
                completion: 1,
            }
            .encode()?,
        ] {
            let frames = [observed.encode()?, bogus].concat();
            let mut reader = Reader::default();
            let mut input = frames.as_slice();
            assert!(reader.next(&mut input)?.is_some());
            assert!(reader.next(&mut input).is_err());
            assert!(reader.next(&mut final_state.encode()?.as_slice()).is_err());
        }
        let mut reader = Reader::default();
        let mut truncated = &frames[..SIZE];
        assert_eq!(reader.next(&mut truncated)?, Some(observed));
        assert!(reader.next(&mut truncated).is_err());
        let mut reader = Reader::default();
        let mut terminal = final_state.encode()?.to_vec();
        terminal.push(1);
        let mut input = terminal.as_slice();
        assert_eq!(reader.next(&mut input)?, Some(final_state));
        assert!(reader.next(&mut input).is_err());
        assert!(
            Update::Generating {
                prompt: 511,
                sampled: 2
            }
            .encode()
            .is_err()
        );
        Ok(())
    }
}
