use serde::Deserialize;
use std::{
    env,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
};

const PAGE_SIZE: usize = 100;
const MAX_MESSAGES: usize = 10_000;
const MAX_LINE_BYTES: u64 = 4096;

pub type FixtureChat = Chat<BufReader<File>>;

#[derive(Clone)]
pub struct Row {
    pub id: usize,
    pub text: String,
}

#[derive(Clone, Copy)]
pub enum Direction {
    Previous,
    Next,
}

#[derive(Deserialize)]
struct Message {
    id: usize,
    role: Role,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    User,
    Assistant,
}

struct Page {
    rows: Vec<Row>,
    next: Option<u64>,
}

pub struct Chat<R> {
    reader: R,
    history: Vec<u64>,
    offset: u64,
    page: Page,
    selected: Option<usize>,
}

pub fn from_args() -> io::Result<Option<FixtureChat>> {
    let mut args = env::args_os().skip(1);
    match (args.next(), args.next(), args.next()) {
        (None, None, None) => Ok(None),
        (Some(flag), Some(path), None) if flag == "--chat" => {
            let file = File::open(path)?;
            if !file.metadata()?.is_file() {
                return Err(io::Error::other("Chat fixture must be a regular file"));
            }
            Chat::new(BufReader::new(file)).map(Some)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: [--chat PATH_TO_MESSAGES_JSONL]",
        )),
    }
}

impl<R: BufRead + Seek> Chat<R> {
    fn new(mut reader: R) -> io::Result<Self> {
        let page = read_page(&mut reader, 0, 0)?;
        Ok(Self {
            reader,
            history: Vec::new(),
            offset: 0,
            page,
            selected: None,
        })
    }

    pub fn rows(&self) -> &[Row] {
        &self.page.rows
    }

    pub fn select(&mut self, id: usize) {
        if self.page.rows.iter().any(|row| row.id == id) {
            self.selected = Some(id);
        }
    }

    pub fn selected_id(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_text(&self) -> Option<&str> {
        let id = self.selected?;
        self.page
            .rows
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.text.as_str())
    }

    pub fn caption(&self) -> String {
        let first = self.history.len() * PAGE_SIZE + 1;
        format!("Messages {first}-{}", first + self.page.rows.len() - 1)
    }

    pub fn can_turn(&self, direction: Direction) -> bool {
        match direction {
            Direction::Previous => !self.history.is_empty(),
            Direction::Next => self.page.next.is_some(),
        }
    }

    pub fn turn(&mut self, direction: Direction) -> io::Result<bool> {
        let (offset, page_index) = match direction {
            Direction::Previous => match self.history.last() {
                Some(&offset) => (offset, self.history.len() - 1),
                None => return Ok(false),
            },
            Direction::Next => match self.page.next {
                Some(offset) => (offset, self.history.len() + 1),
                None => return Ok(false),
            },
        };
        let page = read_page(&mut self.reader, offset, page_index * PAGE_SIZE)?;
        match direction {
            Direction::Previous => {
                self.history.pop();
            }
            Direction::Next => self.history.push(self.offset),
        }
        self.offset = offset;
        self.page = page;
        self.selected = None;
        Ok(true)
    }
}

fn read_page<R: BufRead + Seek>(reader: &mut R, offset: u64, first: usize) -> io::Result<Page> {
    reader.seek(SeekFrom::Start(offset))?;
    let mut rows = Vec::with_capacity(PAGE_SIZE);
    let mut line = Vec::new();
    for id in first..first + PAGE_SIZE {
        line.clear();
        let bytes = reader
            .by_ref()
            .take(MAX_LINE_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if bytes == 0 {
            break;
        }
        if bytes as u64 > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Chat fixture line is too long",
            ));
        }
        let message: Message = serde_json::from_slice(&line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if message.id != id || id >= MAX_MESSAGES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unexpected chat fixture ID",
            ));
        }
        let role = match message.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
        };
        rows.push(Row {
            id,
            text: format!("#{id} {role}\n{}", message.text),
        });
    }
    if rows.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Chat fixture has no messages in this page",
        ));
    }
    let next = if reader.fill_buf()?.is_empty() {
        None
    } else {
        if first + PAGE_SIZE == MAX_MESSAGES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Chat fixture has more than 10,000 rows",
            ));
        }
        Some(reader.stream_position()?)
    };
    Ok(Page { rows, next })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn lines(count: usize) -> Vec<u8> {
        (0..count)
            .flat_map(|id| {
                format!(r#"{{"id":{id},"role":"user","text":"código 日本語\nsecond line"}}"#)
                    .into_bytes()
                    .into_iter()
                    .chain(*b"\n")
            })
            .collect()
    }

    #[test]
    fn reads_only_one_page_at_a_time_and_can_return() -> io::Result<()> {
        let data = lines(MAX_MESSAGES);
        let first_page_bytes = lines(PAGE_SIZE).len() as u64;
        let mut chat = Chat::new(Cursor::new(data))?;
        assert_eq!(chat.reader.position(), first_page_bytes);
        assert_eq!(chat.caption(), "Messages 1-100");
        assert_eq!(chat.rows()[0].text, "#0 User\ncódigo 日本語\nsecond line");
        assert!(!chat.turn(Direction::Previous)?);
        for _ in 1..MAX_MESSAGES / PAGE_SIZE {
            assert!(chat.turn(Direction::Next)?);
            assert_eq!(chat.rows().len(), PAGE_SIZE);
        }
        assert_eq!(chat.caption(), "Messages 9901-10000");
        assert!(!chat.turn(Direction::Next)?);
        assert!(chat.turn(Direction::Previous)?);
        assert_eq!(chat.rows()[0].id, 9800);
        Ok(())
    }

    #[test]
    fn supports_partial_page() -> io::Result<()> {
        let mut chat = Chat::new(Cursor::new(lines(101)))?;
        assert!(chat.turn(Direction::Next)?);
        assert_eq!(chat.caption(), "Messages 101-101");
        assert_eq!(chat.rows().len(), 1);
        assert!(!chat.can_turn(Direction::Next));
        Ok(())
    }

    #[test]
    fn rejects_bad_pages_without_losing_the_current_page() -> io::Result<()> {
        for bad in [
            vec![b'x'; MAX_LINE_BYTES as usize + 1],
            b"{invalid}".to_vec(),
            lines(1),
        ] {
            let mut data = lines(PAGE_SIZE);
            data.extend(bad);
            let mut chat = Chat::new(Cursor::new(data))?;
            assert_eq!(
                chat.turn(Direction::Next).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(chat.caption(), "Messages 1-100");
            assert!(!chat.can_turn(Direction::Previous));
        }
        Ok(())
    }
}
