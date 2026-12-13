//! Ephemeral terminal screen for a trusted local renderer. No scrollback,
//! hyperlinks, clipboard, device responses, terminal queries or export.
//! Deliberately limited VT subset: unsupported sequences are discarded.
//! Unicode cells are conservative single-column approximations, not full
//! grapheme/width support; a complete native renderer remains separate.
use super::{View, ViewError};
const MAX_ROWS: usize = 80;
const MAX_COLS: usize = 240;
const MAX_PARAMS: usize = 8;
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub character: char,
    pub foreground: u8,
    pub background: u8,
    pub bold: bool,
}
impl Default for Cell {
    fn default() -> Self {
        Self {
            character: ' ',
            foreground: 7,
            background: 0,
            bold: false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Parse {
    Text,
    Escape,
    Csi,
    String,
    StringEscape,
    EscapeTail,
}
pub struct Screen {
    rows: usize,
    cols: usize,
    cells: Vec<Cell>,
    row: usize,
    col: usize,
    style: Cell,
    parse: Parse,
    params: [u16; MAX_PARAMS],
    count: usize,
    invalid: bool,
    utf8: [u8; 4],
    utf8_len: usize,
    utf8_need: usize,
    wrap: bool,
    top: usize,
    bottom: usize,
    saved: Option<(usize, usize, Cell)>,
    autowrap: bool,
    cursor_visible: bool,
    private: bool,
}
impl Screen {
    pub fn new(rows: usize, cols: usize) -> Result<Self, ViewError> {
        if rows == 0 || rows > MAX_ROWS || cols == 0 || cols > MAX_COLS {
            return Err(ViewError::Failed);
        }
        Ok(Self {
            rows,
            cols,
            cells: vec![Cell::default(); rows * cols],
            row: 0,
            col: 0,
            style: Cell::default(),
            parse: Parse::Text,
            params: [0; MAX_PARAMS],
            count: 1,
            invalid: false,
            utf8: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
            wrap: false,
            top: 0,
            bottom: rows - 1,
            saved: None,
            autowrap: true,
            cursor_visible: true,
            private: false,
        })
    }
    /// Only the currently visible cells, borrowed for synchronous painting
    /// inside the trusted local UI. No raw bytes or history.
    pub fn visible(&self) -> (&[Cell], usize, usize) {
        (&self.cells, self.rows, self.cols)
    }
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }
    fn scroll_up(&mut self, top: usize, bottom: usize, n: usize) {
        let n = n.min(bottom - top + 1);
        let start = top * self.cols;
        let end = (bottom + 1) * self.cols;
        let shift = n * self.cols;
        self.cells.copy_within(start + shift..end, start);
        self.cells[end - shift..end].fill(Cell::default());
    }
    fn scroll_down(&mut self, top: usize, bottom: usize, n: usize) {
        let n = n.min(bottom - top + 1);
        let start = top * self.cols;
        let end = (bottom + 1) * self.cols;
        let shift = n * self.cols;
        self.cells.copy_within(start..end - shift, start + shift);
        self.cells[start..start + shift].fill(Cell::default());
    }
    fn newline(&mut self) {
        self.wrap = false;
        if self.row == self.bottom {
            self.scroll_up(self.top, self.bottom, 1);
        } else {
            self.row = self.row.saturating_add(1).min(self.rows - 1);
        }
    }
    fn reverse_index(&mut self) {
        self.wrap = false;
        if self.row == self.top {
            self.scroll_down(self.top, self.bottom, 1);
        } else {
            self.row = self.row.saturating_sub(1);
        }
    }
    fn save_cursor(&mut self) {
        self.saved = Some((self.row, self.col, self.style));
    }
    fn restore_cursor(&mut self) {
        if let Some((r, c, style)) = self.saved {
            self.row = r.min(self.rows - 1);
            self.col = c.min(self.cols - 1);
            self.style = style;
        }
        self.wrap = false;
    }
    fn put(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        if self.wrap {
            self.col = 0;
            self.newline();
        }
        let mut cell = self.style;
        cell.character = ch;
        self.cells[self.row * self.cols + self.col] = cell;
        if self.col + 1 == self.cols {
            self.wrap = self.autowrap;
        } else {
            self.col += 1;
        }
    }
    fn reset_utf8(&mut self) {
        self.utf8.fill(0);
        self.utf8_len = 0;
        self.utf8_need = 0;
    }
    fn text_byte(&mut self, b: u8) {
        if self.utf8_need != 0 {
            if b & 0xc0 == 0x80 {
                self.utf8[self.utf8_len] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_need {
                    let ch = std::str::from_utf8(&self.utf8[..self.utf8_len])
                        .ok()
                        .and_then(|s| s.chars().next())
                        .unwrap_or('\u{fffd}');
                    self.reset_utf8();
                    self.put(ch);
                }
                return;
            }
            self.reset_utf8();
            self.put('\u{fffd}');
        }
        match b {
            0x1b => self.parse = Parse::Escape,
            b'\r' => {
                self.col = 0;
                self.wrap = false;
            }
            b'\n' | 0x0b | 0x0c => self.newline(),
            8 => {
                self.col = self.col.saturating_sub(1);
                self.wrap = false;
            }
            b'\t' => {
                self.col = ((self.col / 8 + 1) * 8).min(self.cols - 1);
                self.wrap = false;
            }
            0x20..=0x7e => self.put(char::from(b)),
            0xc2..=0xdf | 0xe0..=0xef | 0xf0..=0xf4 => {
                self.utf8[0] = b;
                self.utf8_len = 1;
                self.utf8_need = if b < 0xe0 {
                    2
                } else if b < 0xf0 {
                    3
                } else {
                    4
                };
            }
            // C1 forms of CSI and string commands must not leak payload
            // characters into the human surface. UTF-8 continuations were
            // handled above, so these branches are standalone C1 bytes.
            0x9b => self.csi_start(),
            0x90 | 0x98 | 0x9d | 0x9e | 0x9f => self.parse = Parse::String,
            0x84 => self.newline(),
            0x85 => {
                self.col = 0;
                self.newline();
            }
            0x8d => self.reverse_index(),
            0x80..=0x9f => {}
            0xa0..=0xff => self.put('\u{fffd}'),
            _ => {}
        }
    }
    fn csi_start(&mut self) {
        self.params.fill(0);
        self.count = 1;
        self.invalid = false;
        self.private = false;
        self.parse = Parse::Csi;
    }
    fn csi(&mut self, b: u8) {
        if b == 0x1b {
            self.parse = Parse::Escape;
            return;
        }
        if matches!(b, 0x18 | 0x1a) {
            self.parse = Parse::Text;
            return;
        }
        match b {
            b'?' if self.count == 1 && self.params[0] == 0 && !self.private && !self.invalid => {
                self.private = true
            }
            b'0'..=b'9' => {
                let p = &mut self.params[self.count - 1];
                match p
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(u16::from(b - b'0')))
                {
                    Some(v) => *p = v,
                    None => self.invalid = true,
                }
            }
            b';' => {
                if self.count == MAX_PARAMS {
                    self.invalid = true;
                } else {
                    self.count += 1;
                }
            }
            0x40..=0x7e => {
                if !self.invalid {
                    self.execute(b);
                }
                self.parse = Parse::Text;
            }
            _ => self.invalid = true,
        }
    }
    fn execute(&mut self, b: u8) {
        if self.private {
            if matches!(b, b'h' | b'l') {
                let enable = b == b'h';
                for i in 0..self.count {
                    match self.params[i] {
                        7 => {
                            self.autowrap = enable;
                            self.wrap = false;
                        }
                        25 => self.cursor_visible = enable,
                        // Alternate-screen transitions intentionally discard
                        // the previous grid; no hidden second transcript.
                        47 | 1047 | 1049 => {
                            self.cells.fill(Cell::default());
                            self.row = 0;
                            self.col = 0;
                            self.saved = None;
                            self.wrap = false;
                            self.top = 0;
                            self.bottom = self.rows - 1;
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        let n = usize::from(self.params[0].max(1));
        match b {
            b'A' => self.row = self.row.saturating_sub(n),
            b'B' => self.row = self.row.saturating_add(n).min(self.rows - 1),
            b'C' => self.col = self.col.saturating_add(n).min(self.cols - 1),
            b'D' => self.col = self.col.saturating_sub(n),
            b'E' => {
                self.row = self.row.saturating_add(n).min(self.rows - 1);
                self.col = 0;
            }
            b'F' => {
                self.row = self.row.saturating_sub(n);
                self.col = 0;
            }
            b'G' | b'`' => self.col = (n - 1).min(self.cols - 1),
            b'd' => self.row = (n - 1).min(self.rows - 1),
            b'H' | b'f' => {
                self.row = (n - 1).min(self.rows - 1);
                self.col = (usize::from(self.params[1].max(1)) - 1).min(self.cols - 1);
            }
            b'J' => {
                let at = self.row * self.cols + self.col;
                match self.params[0] {
                    0 => self.cells[at..].fill(Cell::default()),
                    1 => self.cells[..=at].fill(Cell::default()),
                    2 | 3 => self.cells.fill(Cell::default()),
                    _ => {}
                }
            }
            b'K' => {
                let start = self.row * self.cols;
                let at = start + self.col;
                let end = start + self.cols;
                match self.params[0] {
                    0 => self.cells[at..end].fill(Cell::default()),
                    1 => self.cells[start..=at].fill(Cell::default()),
                    2 => self.cells[start..end].fill(Cell::default()),
                    _ => {}
                }
            }
            b'@' | b'P' | b'X' => {
                let start = self.row * self.cols + self.col;
                let end = (self.row + 1) * self.cols;
                let n = n.min(end - start);
                match b {
                    b'@' => {
                        self.cells.copy_within(start..end - n, start + n);
                        self.cells[start..start + n].fill(Cell::default());
                    }
                    b'P' => {
                        self.cells.copy_within(start + n..end, start);
                        self.cells[end - n..end].fill(Cell::default());
                    }
                    _ => self.cells[start..start + n].fill(Cell::default()),
                }
            }
            b'L' if self.row >= self.top && self.row <= self.bottom => {
                self.scroll_down(self.row, self.bottom, n)
            }
            b'M' if self.row >= self.top && self.row <= self.bottom => {
                self.scroll_up(self.row, self.bottom, n)
            }
            b'S' => self.scroll_up(self.top, self.bottom, n),
            b'T' => self.scroll_down(self.top, self.bottom, n),
            b'r' => {
                let top = (n - 1).min(self.rows - 1);
                let bottom = if self.params[1] == 0 {
                    self.rows - 1
                } else {
                    (usize::from(self.params[1]) - 1).min(self.rows - 1)
                };
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.row = 0;
                    self.col = 0;
                }
            }
            b's' => self.save_cursor(),
            b'u' => self.restore_cursor(),
            b'm' => {
                self.sgr();
                return;
            }
            _ => return, // Never answer device queries or perform external actions.
        }
        self.wrap = false;
    }
    fn sgr(&mut self) {
        let mut i = 0;
        while i < self.count {
            match self.params[i] {
                0 => self.style = Cell::default(),
                1 => self.style.bold = true,
                22 => self.style.bold = false,
                30..=37 => self.style.foreground = (self.params[i] - 30) as u8,
                40..=47 => self.style.background = (self.params[i] - 40) as u8,
                90..=97 => self.style.foreground = (self.params[i] - 90 + 8) as u8,
                100..=107 => self.style.background = (self.params[i] - 100 + 8) as u8,
                39 => self.style.foreground = 7,
                49 => self.style.background = 0,
                38 | 48 => {
                    let fg = self.params[i] == 38;
                    let color = match self.params.get(i + 1).filter(|_| i + 1 < self.count) {
                        Some(5) if i + 2 < self.count => {
                            let value = u8::try_from(self.params[i + 2]).ok();
                            i += 2;
                            value
                        }
                        Some(2) if i + 4 < self.count => {
                            let rgb = &self.params[i + 2..=i + 4];
                            let value = if rgb.iter().all(|v| *v <= 255) {
                                // Approximate RGB in the xterm 6x6x6 cube.
                                let q = |v: u16| ((v * 5 + 127) / 255) as u8;
                                Some(16 + 36 * q(rgb[0]) + 6 * q(rgb[1]) + q(rgb[2]))
                            } else {
                                None
                            };
                            i += 4;
                            value
                        }
                        _ => break,
                    };
                    if let Some(color) = color {
                        if fg {
                            self.style.foreground = color;
                        } else {
                            self.style.background = color;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    fn byte(&mut self, b: u8) {
        match self.parse {
            Parse::Text => self.text_byte(b),
            Parse::Escape => match b {
                b'[' => self.csi_start(),
                b']' | b'P' | b'X' | b'^' | b'_' => self.parse = Parse::String,
                b'7' => {
                    self.save_cursor();
                    self.parse = Parse::Text;
                }
                b'8' => {
                    self.restore_cursor();
                    self.parse = Parse::Text;
                }
                b'D' => {
                    self.newline();
                    self.parse = Parse::Text;
                }
                b'E' => {
                    self.col = 0;
                    self.newline();
                    self.parse = Parse::Text;
                }
                b'M' => {
                    self.reverse_index();
                    self.parse = Parse::Text;
                }
                b'c' => self.wipe(),
                0x20..=0x2f => self.parse = Parse::EscapeTail,
                0x1b => {}
                _ => self.parse = Parse::Text,
            },
            Parse::EscapeTail => {
                if b == 0x1b {
                    self.parse = Parse::Escape;
                } else if !(0x20..=0x2f).contains(&b) {
                    self.parse = Parse::Text;
                }
            }
            Parse::Csi => self.csi(b),
            // OSC/DCS/APC/PM/SOS: discard through terminator, across chunks.
            Parse::String => match b {
                7 | 0x18 | 0x1a => self.parse = Parse::Text,
                0x1b => self.parse = Parse::StringEscape,
                _ => {}
            },
            Parse::StringEscape => match b {
                b'\\' | 7 | 0x18 | 0x1a => self.parse = Parse::Text,
                0x1b => {}
                _ => self.parse = Parse::String,
            },
        }
    }
    fn wipe(&mut self) {
        self.cells.fill(Cell::default());
        self.row = 0;
        self.col = 0;
        self.wrap = false;
        self.style = Cell::default();
        self.parse = Parse::Text;
        self.params.fill(0);
        self.count = 1;
        self.invalid = false;
        self.private = false;
        self.reset_utf8();
        self.top = 0;
        self.bottom = self.rows - 1;
        self.saved = None;
        self.autowrap = true;
        self.cursor_visible = true;
    }
}
impl View for Screen {
    fn render_live(&mut self, bytes: &[u8]) -> Result<(), ViewError> {
        if bytes.len() > super::MAX_CHUNK {
            return Err(ViewError::Failed);
        }
        for &b in bytes {
            self.byte(b);
        }
        Ok(())
    }
    fn clear(&mut self) -> Result<(), ViewError> {
        self.wipe();
        Ok(())
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        self.wipe();
    }
}
