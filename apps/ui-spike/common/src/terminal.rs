//! Bounded, line-local SGR playback for synthetic fixtures, not a terminal emulator.
use std::io;
use crate::{invalid, Palette, MAX_LINE_BYTES};

const MAX_SGR: usize = 128;
const MAX_SPANS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminalColor { Default, Red, Green, Yellow }

impl TerminalColor {
    pub fn foreground(self, palette: Palette) -> u32 {
        match self {
            Self::Default => palette.text,
            Self::Red => palette.removed,
            Self::Green => palette.added,
            Self::Yellow => palette.terminal_yellow,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalSpan {
    pub text: String,
    pub color: TerminalColor,
}

/// Only explicit foreground changes and reset are supported. Every row must
/// return to the default foreground so independently paged rows are safe.
pub(crate) fn parse(line: &str) -> io::Result<Vec<TerminalSpan>> {
    if line.len() > MAX_LINE_BYTES { return Err(invalid("terminal line too long")); }
    let mut remaining = line;
    let mut color = TerminalColor::Default;
    let mut spans: Vec<TerminalSpan> = Vec::new();
    let mut controls = 0;
    loop {
        let (text, escape) = remaining.split_once('\x1b').map_or((remaining, None), |(a,b)| (a,Some(b)));
        if text.chars().any(char::is_control) { return Err(invalid("unsupported fixture control")); }
        if !text.is_empty() {
            if let Some(last) = spans.last_mut().filter(|last| last.color == color) {
                last.text.push_str(text);
            } else {
                if spans.len() >= MAX_SPANS { return Err(invalid("too many terminal spans")); }
                spans.push(TerminalSpan { text: text.to_owned(), color });
            }
        }
        let Some(escape) = escape else { break; };
        controls += 1;
        if controls > MAX_SGR { return Err(invalid("too many terminal controls")); }
        let (code, rest) = escape.strip_prefix('[').and_then(|s| s.split_once('m'))
            .ok_or_else(|| invalid("unsupported fixture escape"))?;
        color = match code {
            "0" | "39" => TerminalColor::Default,
            "31" => TerminalColor::Red,
            "32" => TerminalColor::Green,
            "33" => TerminalColor::Yellow,
            _ => return Err(invalid("unsupported fixture SGR")),
        };
        remaining = rest;
    }
    if color != TerminalColor::Default { return Err(invalid("terminal row missing foreground reset")); }
    Ok(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_unicode_spaces_and_color_boundaries() -> io::Result<()> {
        let spans = parse("前 \x1b[32mINFO\x1b[0m  \x1b[31merror\x1b[39m \x1b[33m注意\x1b[0m")?;
        assert_eq!(spans.iter().map(|s| s.text.as_str()).collect::<String>(), "前 INFO  error 注意");
        assert_eq!(spans.iter().map(|s| s.color).collect::<Vec<_>>(), vec![
            TerminalColor::Default, TerminalColor::Green, TerminalColor::Default,
            TerminalColor::Red, TerminalColor::Default, TerminalColor::Yellow,
        ]);
        Ok(())
    }

    #[test]
    fn resets_are_required_and_redundant_controls_merge() -> io::Result<()> {
        assert!(parse("\x1b[32mgreen").is_err());
        assert_eq!(parse("a\x1b[0mb")?, vec![TerminalSpan { text: "ab".into(), color: TerminalColor::Default }]);
        assert!(parse("").is_ok());
        Ok(())
    }

    #[test]
    fn rejects_cursor_osc_incomplete_and_hidden_controls() {
        for line in ["\x1b[2J", "\x1b]8;;https://example.test\x07link", "\x1b[32",
            "\x1b[1;32mtext\x1b[0m", "\x1b[38;2;0;0;0m", "a\tb", "a\u{0085}b", "a\rb"] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn bounds_spans_controls_and_bytes() {
        assert!(parse(&"\x1b[32ma\x1b[0mb".repeat(MAX_SPANS / 2 + 1)).is_err());
        assert!(parse(&"\x1b[0m".repeat(MAX_SGR + 1)).is_err());
        assert!(parse(&"a".repeat(MAX_LINE_BYTES + 1)).is_err());
    }
}
