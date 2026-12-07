//! Bounded SGR playback, not a VT emulator or process interface.
use std::io;
use crate::{invalid, Palette, MAX_LINE_BYTES};

const MAX_SGR: usize = 128;
const MAX_SPANS: usize = 64;
const MAX_PARAMS: usize = 24;
const MAX_ESCAPE_BYTES: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TerminalColor { #[default] Default, Red, Green, Yellow, Indexed(u8), Rgb(u8,u8,u8) }

impl TerminalColor {
    fn resolve(self, default: u32, palette: Palette) -> u32 {
        match self {
            Self::Default => default,
            Self::Red => palette.removed,
            Self::Green => palette.added,
            Self::Yellow => palette.terminal_yellow,
            Self::Rgb(r,g,b) => rgb(r,g,b),
            Self::Indexed(n) => match n {
                0..=15 => [0x161616, palette.removed, palette.added, palette.terminal_yellow,
                    0x5289d8,0xb36bd2,0x259ba8,0xc0c0c0,0x808080,0xff6666,0x65d879,0xffd966,
                    0x80aaff,0xdd9aff,0x73dfeb,0xffffff][usize::from(n)],
                16..=231 => {
                    let i = n-16;
                    let level = |v: u8| if v == 0 { 0 } else { 55+40*v };
                    rgb(level(i/36),level(i/6%6),level(i%6))
                }
                _ => { let v = 8+10*(n-232); rgb(v,v,v) }
            }
        }
    }
    pub fn foreground(self, palette: Palette) -> u32 { self.resolve(palette.text,palette) }
}
fn rgb(r: u8,g: u8,b: u8) -> u32 { u32::from(r)<<16 | u32::from(g)<<8 | u32::from(b) }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TerminalStyle {
    pub color: TerminalColor,
    pub background: TerminalColor,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}
impl TerminalStyle {
    pub fn colors(self, palette: Palette) -> (u32,u32) {
        let fg = self.color.resolve(palette.text,palette);
        let bg = self.background.resolve(palette.surface,palette);
        if self.inverse { (bg,fg) } else { (fg,bg) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalSpan {
    pub text: String,
    pub color: TerminalColor,
    pub style: TerminalStyle,
}
impl TerminalSpan {
    pub fn plain(text: String) -> Self {
        Self { text, color: TerminalColor::Default, style: TerminalStyle::default() }
    }
}
fn basic(n: u16) -> TerminalColor {
    match n {
        1 => TerminalColor::Red, 2 => TerminalColor::Green, 3 => TerminalColor::Yellow,
        _ => TerminalColor::Indexed(n as u8),
    }
}
fn extended(params: &[u16], i: &mut usize) -> io::Result<TerminalColor> {
    let get = |n: usize| params.get(n).copied().and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| invalid("invalid extended SGR color"));
    match params.get(*i+1) {
        Some(5) => { let c = TerminalColor::Indexed(get(*i+2)?); *i += 2; Ok(c) }
        Some(2) => { let c = TerminalColor::Rgb(get(*i+2)?,get(*i+3)?,get(*i+4)?); *i += 4; Ok(c) }
        _ => Err(invalid("unsupported extended SGR color")),
    }
}
fn apply(style: &mut TerminalStyle, code: &str) -> io::Result<()> {
    if code.len() > MAX_ESCAPE_BYTES { return Err(invalid("SGR escape budget")); }
    let params = code.split(';').map(|s| {
        if s.is_empty() { return Ok(0); }
        if !s.bytes().all(|b| b.is_ascii_digit()) { return Err(invalid("invalid SGR number")); }
        s.parse::<u16>().map_err(|_| invalid("invalid SGR number"))
    }).collect::<io::Result<Vec<_>>>()?;
    if params.len() > MAX_PARAMS { return Err(invalid("SGR parameter budget")); }
    let mut i = 0;
    while i < params.len() {
        match params[i] {
            0 => *style = TerminalStyle::default(),
            1 => style.bold = true, 3 => style.italic = true, 4 => style.underline = true, 7 => style.inverse = true,
            22 => style.bold = false, 23 => style.italic = false, 24 => style.underline = false, 27 => style.inverse = false,
            n @ 30..=37 => style.color = basic(n-30),
            39 => style.color = TerminalColor::Default,
            n @ 40..=47 => style.background = basic(n-40),
            49 => style.background = TerminalColor::Default,
            n @ 90..=97 => style.color = TerminalColor::Indexed((n-90+8) as u8),
            n @ 100..=107 => style.background = TerminalColor::Indexed((n-100+8) as u8),
            38 => style.color = extended(&params,&mut i)?,
            48 => style.background = extended(&params,&mut i)?,
            _ => return Err(invalid("unsupported fixture SGR")),
        }
        i += 1;
    }
    Ok(())
}
pub(crate) fn parse_state(line: &str, initial: TerminalStyle) -> io::Result<(Vec<TerminalSpan>, TerminalStyle)> {
    if line.len() > MAX_LINE_BYTES { return Err(invalid("terminal line too long")); }
    let mut remaining = line;
    let mut style = initial;
    let mut spans: Vec<TerminalSpan> = Vec::new();
    let mut controls = 0;
    loop {
        let (text, escape) = remaining.split_once('\x1b').map_or((remaining, None), |(a,b)| (a,Some(b)));
        if text.chars().any(|c| c.is_control() && c != '\t') { return Err(invalid("unsupported fixture control")); }
        if !text.is_empty() {
            if let Some(last) = spans.last_mut().filter(|last| last.style == style) {
                last.text.push_str(text);
            } else {
                if spans.len() >= MAX_SPANS { return Err(invalid("too many terminal spans")); }
                spans.push(TerminalSpan { text: text.to_owned(), color: style.color, style });
            }
        }
        let Some(escape) = escape else { break; };
        controls += 1;
        if controls > MAX_SGR { return Err(invalid("too many terminal controls")); }
        let (code, rest) = escape.strip_prefix('[').and_then(|s| s.split_once('m'))
            .ok_or_else(|| invalid("unsupported fixture escape"))?;
        apply(&mut style,code)?;
        remaining = rest;
    }
    Ok((spans,style))
}
/// Legacy independent-row decoder retained for the isolated reader tests.
pub(crate) fn parse(line: &str) -> io::Result<Vec<TerminalSpan>> {
    let (spans, style) = parse_state(line, TerminalStyle::default())?;
    if style != TerminalStyle::default() { return Err(invalid("terminal row missing reset")); }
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
    fn resets_are_required_only_for_legacy_rows_and_redundant_controls_merge() -> io::Result<()> {
        assert!(parse("\x1b[32mgreen").is_err());
        assert_eq!(parse("a\x1b[0mb")?, vec![TerminalSpan::plain("ab".into())]);
        assert!(parse("").is_ok());
        let (_, state) = parse_state("\x1b[1;32mgreen", TerminalStyle::default())?;
        let (next, reset) = parse_state("continued\x1b[0m",state)?;
        assert!(next[0].style.bold);
        assert_eq!(next[0].color,TerminalColor::Green);
        assert_eq!(reset,TerminalStyle::default());
        Ok(())
    }
    #[test]
    fn rejects_cursor_osc_incomplete_and_hidden_controls() {
        for line in ["\x1b[2J", "\x1b]8;;https://example.test\x07link", "\x1b[32",
            "\x1b[38;2;256;0;0m", "\x1b[48;5m", "\x1b[8mhide", "a\u{0085}b", "a\rb"] {
            assert!(parse_state(line,TerminalStyle::default()).is_err(), "{line:?}");
        }
    }
    #[test]
    fn bounds_spans_controls_and_bytes() {
        assert!(parse(&"\x1b[32ma\x1b[0mb".repeat(MAX_SPANS / 2 + 1)).is_err());
        assert!(parse(&"\x1b[0m".repeat(MAX_SGR + 1)).is_err());
        assert!(parse(&"a".repeat(MAX_LINE_BYTES + 1)).is_err());
    }
    #[test]
    fn combined_colors_flags_and_partial_resets() -> io::Result<()> {
        let spans = parse("\x1b[1;3;4;38;2;12;34;56;48;5;201mA\x1b[7;22;23;24mB\x1b[27;39;49mC")?;
        assert_eq!(spans[0].style.color,TerminalColor::Rgb(12,34,56));
        assert_eq!(spans[0].style.background,TerminalColor::Indexed(201));
        assert!(spans[0].style.bold && spans[0].style.italic && spans[0].style.underline);
        assert!(spans[1].style.inverse && !spans[1].style.bold && !spans[1].style.italic && !spans[1].style.underline);
        assert_eq!(spans[2].style,TerminalStyle::default());
        assert_eq!(parse("a\tb")?[0].text,"a\tb");
        Ok(())
    }
}
