//! Read-only cell projection of one human PTY's replay. Lab only:
//! no GUI, callbacks, I/O, input synthesis, or terminal capabilities.
use super::{Error, OutputView, Size};
use crate::replay::ReplayPage;
use std::num::NonZeroU16;

/// Limits per viewport, independent of the raw replay cap.
pub const MAX_ROWS: u16 = 128;
pub const MAX_COLS: u16 = 256;
pub const MAX_HISTORY_ROWS: usize = 256;
pub const MAX_TICK_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Geometry {
    rows: NonZeroU16,
    cols: NonZeroU16,
}

impl Geometry {
    pub fn new(size: Size) -> Result<Self, Error> {
        if size.rows > MAX_ROWS || size.cols > MAX_COLS {
            return Err(Error::Invalid);
        }
        Ok(Self {
            rows: NonZeroU16::new(size.rows).ok_or(Error::Invalid)?,
            cols: NonZeroU16::new(size.cols).ok_or(Error::Invalid)?,
        })
    }

    pub fn size(self) -> Size {
        Size {
            rows: self.rows.get(),
            cols: self.cols.get(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Update {
    Hidden,
    Sample {
        applied_bytes: usize,
        gap_bytes: u64,
        /// Backlog known at sampling time, not an EOF indicator.
        remaining_bytes: u64,
    },
}

/// Tied to one OutputView for its entire life. Use a fresh viewport when
/// switching sessions; a byte offset has no meaning in another terminal.
pub struct Viewport {
    source: OutputView,
    projection: Projection,
    visible: bool,
}

impl Viewport {
    pub fn new(source: OutputView, geometry: Geometry, history_rows: usize) -> Result<Self, Error> {
        Ok(Self {
            source,
            projection: Projection::new(geometry, history_rows)?,
            visible: true,
        })
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Does not fetch or parse anything while hidden. For a visible tab,
    /// consumes at most one bounded raw page, outside the replay lock.
    pub fn tick(&mut self) -> Result<Update, Error> {
        if !self.visible {
            return Ok(Update::Hidden);
        }
        let page = self.source.page(self.projection.next, MAX_TICK_BYTES)?;
        Ok(self.projection.apply(page))
    }

    /// Update the local geometry only after the native resize was accepted.
    /// The backend does not timestamp native bytes versus resize; unread
    /// earlier bytes may therefore be interpreted at the new size.
    pub fn resize_projection(&mut self, geometry: Geometry) {
        self.projection.geometry = geometry;
        self.projection
            .parser
            .set_size(geometry.rows, geometry.cols);
    }

    /// Rows back from the live bottom, clamped to retained history.
    pub fn scroll_to(&mut self, rows_back: usize) {
        self.projection
            .parser
            .screen_mut()
            .set_scrollback(rows_back);
    }

    /// Borrow the currently projected cells; no copy or read of new bytes.
    pub fn frame(&self) -> Option<Frame<'_>> {
        self.visible.then(|| self.projection.frame())
    }
}

struct Projection {
    geometry: Geometry,
    history_rows: usize,
    parser: vt100::Parser,
    next: u64,
    lost: u64,
}

impl Projection {
    fn new(geometry: Geometry, history_rows: usize) -> Result<Self, Error> {
        if history_rows > MAX_HISTORY_ROWS {
            return Err(Error::Invalid);
        }
        Ok(Self {
            geometry,
            history_rows,
            parser: vt100::Parser::new(geometry.rows, geometry.cols, history_rows),
            next: 0,
            lost: 0,
        })
    }

    fn apply(&mut self, page: ReplayPage) -> Update {
        if page.gap_bytes > 0 {
            // A missing prefix may contain UTF-8 bytes, an escape terminator,
            // or screen changes. Never apply the suffix to the old state.
            self.parser =
                vt100::Parser::new(self.geometry.rows, self.geometry.cols, self.history_rows);
            self.lost = self.lost.saturating_add(page.gap_bytes);
        }
        // vt100 is built without std -> vte's bounded OSC storage.
        // No callbacks are registered (including clipboard and resize).
        if !page.bytes.is_empty() {
            self.parser.process(&page.bytes);
        }
        self.next = page.next;
        Update::Sample {
            applied_bytes: page.bytes.len(),
            gap_bytes: page.gap_bytes,
            remaining_bytes: page.available_through - page.next,
        }
    }

    fn frame(&self) -> Frame<'_> {
        Frame {
            geometry: self.geometry,
            screen: self.parser.screen(),
            byte_cursor: self.next,
            lost_bytes: self.lost,
        }
    }
}

/// Read-only cell grid. Text is application output, not trusted UI labels,
/// markup, clipboard content, commands, or bytes for another terminal.
pub struct Frame<'a> {
    geometry: Geometry,
    screen: &'a vt100::Screen,
    pub byte_cursor: u64,
    /// Sticky discontinuity: a suffix can render but cannot reconstruct
    /// the original terminal. A viewport must visibly distinguish it.
    pub lost_bytes: u64,
}

impl<'a> Frame<'a> {
    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Zero-based visible cursor, hidden when looking back in history.
    pub fn cursor(&self) -> Option<(u16, u16)> {
        let size = self.geometry.size();
        let (row, col) = self.screen.cursor_position();
        if self.screen.hide_cursor() || self.screen.scrollback() != 0 || row >= size.rows {
            None
        } else {
            // A wrap-pending cursor can sit just past the final cell.
            Some((row, col.min(size.cols - 1)))
        }
    }

    /// (Current offset, retained history length), in rows.
    pub fn history(&self) -> (usize, usize) {
        (self.screen.scrollback(), self.screen.scrollback_len())
    }

    pub fn is_alternate(&self) -> bool {
        self.screen.alternate_screen()
    }

    pub fn row_wrapped(&self, row: u16) -> bool {
        row < self.geometry.rows.get() && self.screen.row_wrapped(row)
    }

    pub fn cell(&self, row: u16, col: u16) -> Option<Cell<'a>> {
        if row >= self.geometry.rows.get() || col >= self.geometry.cols.get() {
            return None;
        }
        let cell = self.screen.cell(row, col)?;
        Some(Cell {
            text: cell.contents(),
            width: if cell.is_wide_continuation() {
                CellWidth::Continuation
            } else if cell.is_wide() {
                CellWidth::Wide
            } else {
                CellWidth::Single
            },
            foreground: cell.fgcolor().into(),
            background: cell.bgcolor().into(),
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl From<vt100::Color> for Color {
    fn from(value: vt100::Color) -> Self {
        match value {
            vt100::Color::Default => Self::Default,
            vt100::Color::Idx(i) => Self::Indexed(i),
            vt100::Color::Rgb(r, g, b) => Self::Rgb(r, g, b),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellWidth {
    Single,
    Wide,
    Continuation,
}

/// Borrowed glyph and styles, deliberately not Debug to avoid accidental
/// logging of terminal output. Empty text can still have visible styling.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell<'a> {
    pub text: &'a str,
    pub width: CellWidth,
    pub foreground: Color,
    pub background: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::pty::{ReaderState, Shared};
    use crate::replay::ReplayBuffer;
    use std::sync::{Arc, Mutex};

    fn geom(rows: u16, cols: u16) -> Geometry {
        Geometry::new(Size { rows, cols }).unwrap()
    }

    fn view(capacity: usize) -> OutputView {
        OutputView {
            inner: Arc::new(Mutex::new(Shared {
                replay: ReplayBuffer::new(capacity).unwrap(),
                state: ReaderState::Reading,
                #[cfg(windows)]
                startup_ready: false,
            })),
        }
    }

    fn send(view: &OutputView, bytes: &[u8]) {
        view.inner.lock().unwrap().replay.append(bytes).unwrap();
    }

    #[test]
    fn split_utf8_and_sgr_keep_their_state_across_pages() {
        let source = view(128);
        let mut screen = Viewport::new(source.clone(), geom(4, 12), 4).unwrap();
        send(&source, b"\x1b[38;2;12;34");
        screen.tick().unwrap();
        let wide = "界".as_bytes();
        send(&source, b";56;1m");
        send(&source, &wide[..1]);
        screen.tick().unwrap();
        send(&source, &wide[1..]);
        send(&source, "e\u{301}\x1b[0m!".as_bytes());
        screen.tick().unwrap();
        let frame = screen.frame().unwrap();
        let first = frame.cell(0, 0).unwrap();
        assert_eq!(first.text, "界");
        assert!(first.bold);
        assert_eq!(first.foreground, Color::Rgb(12, 34, 56));
        assert_eq!(first.width, CellWidth::Wide);
        assert_eq!(frame.cell(0, 1).unwrap().width, CellWidth::Continuation);
        assert_eq!(frame.cell(0, 2).unwrap().text, "e\u{301}");
        assert_eq!(frame.cell(0, 3).unwrap().text, "!");
        assert_eq!(frame.cell(0, 3).unwrap().foreground, Color::Default);
        assert_eq!(frame.cursor(), Some((0, 4)));
    }

    #[test]
    fn hidden_view_keeps_cursor_and_gap_resets_grid_and_parser() {
        let source = view(16);
        let mut screen = Viewport::new(source.clone(), geom(3, 10), 1).unwrap();
        send(&source, b"old\x1b[31");
        screen.tick().unwrap();
        assert_eq!(screen.frame().unwrap().byte_cursor, 7);
        screen.set_visible(false);
        send(&source, b"xxxxxxxxxxxxxxxx\x1b[2Jnew");
        assert_eq!(screen.tick().unwrap(), Update::Hidden);
        assert!(screen.frame().is_none());
        screen.set_visible(true);
        assert_eq!(screen.frame().unwrap().byte_cursor, 7);
        assert_eq!(
            screen.tick().unwrap(),
            Update::Sample {
                applied_bytes: 16,
                gap_bytes: 7,
                remaining_bytes: 0,
            }
        );
        let frame = screen.frame().unwrap();
        assert_eq!(frame.lost_bytes, 7);
        // The visible suffix cannot restore old screen state or SGR.
        assert_eq!(frame.cell(1, 0).unwrap().foreground, Color::Default);
        send(&source, b"\x1b[Hnew");
        screen.tick().unwrap();
        let frame = screen.frame().unwrap();
        assert_eq!(frame.cell(0, 0).unwrap().text, "n");
        assert_eq!(frame.lost_bytes, 7);
    }

    #[test]
    fn scrollback_is_bounded_and_alternate_screen_stays_separate() {
        let source = view(128);
        let mut screen = Viewport::new(source.clone(), geom(2, 8), 2).unwrap();
        send(&source, b"0\r\n1\r\n2\r\n3\r\n4");
        screen.tick().unwrap();
        screen.scroll_to(usize::MAX);
        let frame = screen.frame().unwrap();
        assert_eq!(frame.history(), (2, 2));
        assert_eq!(frame.cell(0, 0).unwrap().text, "1");
        assert_eq!(frame.cursor(), None);
        screen.scroll_to(0);
        send(&source, b"\x1b[?1049h\x1b[Halt");
        screen.tick().unwrap();
        let frame = screen.frame().unwrap();
        assert!(frame.is_alternate());
        assert_eq!(frame.history(), (0, 0));
        assert_eq!(frame.cell(0, 0).unwrap().text, "a");
        send(&source, b"\x1b[?1049l");
        screen.tick().unwrap();
        let frame = screen.frame().unwrap();
        assert!(!frame.is_alternate());
        assert_eq!(frame.cell(1, 0).unwrap().text, "4");
        assert_eq!(frame.history(), (0, 2));
    }

    #[test]
    fn one_update_is_bounded_and_external_controls_never_become_cells() {
        let source = view(MAX_TICK_BYTES * 3);
        let mut screen = Viewport::new(source.clone(), geom(2, 8), 0).unwrap();
        // OSC title/clipboard payload split over pages, then a terminal
        // query/resize request. The no-callback adapter has no such authority.
        send(&source, b"\x1b]52;c;");
        send(&source, &vec![b'X'; MAX_TICK_BYTES * 2]);
        send(
            &source,
            b"\x07\x1b]2;not-a-label\x1b\\\x1b[8;999;999t\x1b[6nOK",
        );
        let first = screen.tick().unwrap();
        assert!(
            matches!(first, Update::Sample { applied_bytes: MAX_TICK_BYTES, remaining_bytes, .. } if remaining_bytes > MAX_TICK_BYTES as u64)
        );
        screen.tick().unwrap();
        screen.tick().unwrap();
        let frame = screen.frame().unwrap();
        assert_eq!(frame.geometry().size(), Size { rows: 2, cols: 8 });
        assert_eq!(frame.cell(0, 0).unwrap().text, "O");
        assert_eq!(frame.cell(0, 1).unwrap().text, "K");
        assert_eq!(frame.cell(0, 2).unwrap().text, "");
    }

    #[test]
    fn dimensions_and_history_are_capped_and_resize_preserves_cells() {
        assert_eq!(
            Geometry::new(Size { rows: 0, cols: 2 }),
            Err(Error::Invalid)
        );
        assert_eq!(
            Geometry::new(Size {
                rows: MAX_ROWS + 1,
                cols: 2
            }),
            Err(Error::Invalid)
        );
        assert_eq!(
            Geometry::new(Size {
                rows: 1,
                cols: MAX_COLS + 1
            }),
            Err(Error::Invalid)
        );
        let source = view(128);
        assert!(matches!(
            Viewport::new(source.clone(), geom(2, 8), MAX_HISTORY_ROWS + 1),
            Err(Error::Invalid)
        ));
        let mut screen = Viewport::new(source.clone(), geom(2, 8), 0).unwrap();
        send(&source, "A界".as_bytes());
        screen.tick().unwrap();
        screen.resize_projection(geom(2, 2));
        send(&source, b"\x1b[2GZ");
        screen.tick().unwrap();
        let frame = screen.frame().unwrap();
        assert_eq!(frame.cell(0, 0).unwrap().text, "A");
        assert_eq!(frame.cell(0, 1).unwrap().text, "Z");
        assert!(frame.cell(0, 2).is_none());
    }
}
