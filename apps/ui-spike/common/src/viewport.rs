//! Explicit geometry for the Floem laboratory's unwrapped source views.
//! Rich Markdown and unsupported text retain natural layout.
use crate::{ChatMode, Display, Panel, Row, PAGE_SIZE};

pub const SOURCE_ROW_HEIGHT: u32 = 36;
pub const RAW_HEADER_HEIGHT: u32 = 36;
pub const RAW_LINE_HEIGHT: u32 = 24;
pub const RAW_PADDING: u32 = 8;
const MAX_COLUMNS: usize = 160;
const MAX_RAW_LINES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RowGeometry { pub height: u32, pub width: u32 }

fn columns(text: &str) -> Option<usize> {
    // No tabs or control characters in an explicitly sized row.
    if text.chars().any(char::is_control) { return None; }
    let count = text.chars().count();
    (count <= MAX_COLUMNS).then_some(count)
}

/// Preserve blank and final empty physical lines. The original source itself
/// is untouched and remains the only clipboard payload.
pub fn raw_lines(source: &str) -> impl Iterator<Item = &str> {
    source.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line))
}

pub fn row_geometry(row: &Row, panel: Panel, mode: ChatMode) -> Option<RowGeometry> {
    match panel {
        Panel::Source => {
            let width = if let Some(code) = &row.code {
                // Notices are still in the horizontal row, so reserve space
                // for both localized labels as well as gutters and span gaps.
                let mut count = 0usize;
                for span in &code.spans { count = count.checked_add(columns(&span.text)?)?; }
                if count > MAX_COLUMNS || code.spans.len() > MAX_COLUMNS { return None; }
                160 + count as u32 * 24 + code.spans.len() as u32 * 4
                    + if code.collapsed || code.lexical_limited { 640 } else { 0 }
            } else {
                32 + columns(&row.text)? as u32 * 24
            };
            Some(RowGeometry { height: SOURCE_ROW_HEIGHT, width: width.max(240) })
        }
        Panel::Chat if mode == ChatMode::Source => {
            let msg = row.chat.as_ref()?;
            let mut width = 0usize;
            let mut lines = 0usize;
            for line in raw_lines(&msg.source) {
                width = width.max(columns(line)?);
                lines += 1;
                if lines > MAX_RAW_LINES { return None; }
            }
            Some(RowGeometry {
                height: RAW_HEADER_HEIGHT + lines as u32 * RAW_LINE_HEIGHT + 2 * RAW_PADDING,
                // Fixed-height header reserves room for role, copy and
                // message-selection controls in either supported locale.
                width: (32 + width as u32 * 24).max(520),
            })
        }
        _ => None,
    }
}

/// A virtual stack needs an explicit size for every item. Never mix guessed
/// heights into a natural-layout page; use the existing dynamic stack instead.
pub fn virtual_page_width(page: &Display, mode: ChatMode) -> Option<u32> {
    if page.loading || page.error.is_some() || page.rows.is_empty() || page.rows.len() > PAGE_SIZE {
        return None;
    }
    page.rows.iter().try_fold(0, |width, row| {
        Some(width.max(row_geometry(row, page.panel, mode)?.width))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing { Top, Bottom }

#[derive(Default)]
pub struct PageLanding {
    last: Option<(Panel, Option<String>, usize)>,
}
impl PageLanding {
    /// Only accepted nonempty pages can establish an anchor. Loading another
    /// page of the same view keeps the last anchor until its completion.
    pub fn observe(&mut self, page: Option<&Display>) -> Option<Landing> {
        let Some(page) = page else { self.last = None; return None; };
        if page.loading {
            if self.last.as_ref().is_some_and(|(panel, name, _)| {
                *panel != page.panel || *name != page.source_name
            }) { self.last = None; }
            return None;
        }
        if page.error.is_some() || page.rows.is_empty() {
            self.last = None;
            return None;
        }
        let next = (page.panel, page.source_name.clone(), page.start);
        if self.last.as_ref() == Some(&next) { return None; }
        let backward = self.last.as_ref().is_some_and(|(panel, name, start)| {
            *panel == page.panel && *name == page.source_name
                && page.panel != Panel::Explorer
                && page.start.checked_add(PAGE_SIZE) == Some(*start)
        });
        self.last = Some(next);
        Some(if backward { Landing::Bottom } else { Landing::Top })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChatMessage, ChatRole, CodeLine, CodeSpan, CodeKind, plain_row};
    use std::{io, sync::Arc};
    fn page(panel: Panel, start: usize) -> io::Result<Display> {
        Ok(Display { panel, start, rows: Arc::new(vec![plain_row(start, "text".into())?]),
            has_more: true, error: None, source_name: (panel == Panel::Source).then(|| "large.rs".into()), loading: false })
    }
    #[test]
    fn source_rows_support_unicode_and_reject_tabs_and_long_lines() -> io::Result<()> {
        let mut p = page(Panel::Source, 0)?;
        let mut row = plain_row(0, "日本語".into())?;
        assert_eq!(row_geometry(&row, Panel::Source, ChatMode::Rendered).map(|g| g.height), Some(SOURCE_ROW_HEIGHT));
        row.text = "\ttext".into();
        assert!(row_geometry(&row, Panel::Source, ChatMode::Rendered).is_none());
        row.text = "x".repeat(MAX_COLUMNS+1);
        p.rows = Arc::new(vec![row]);
        assert!(virtual_page_width(&p, ChatMode::Rendered).is_none());
        Ok(())
    }
    #[test]
    fn decorated_source_reserves_gutter_and_notice_width() -> io::Result<()> {
        let mut row = plain_row(0, "x".into())?;
        row.code = Some(CodeLine { number: 1, spans: vec![CodeSpan {
            text: "fn main()".into(), kind: CodeKind::Keyword, selected: true,
            matched: false, caret: false }], active: true, fold_end: Some(3),
            collapsed: false, lexical_limited: false });
        let plain = row_geometry(&row, Panel::Source, ChatMode::Rendered).ok_or_else(|| crate::invalid("geometry"))?;
        if let Some(code) = row.code.as_mut() { code.collapsed = true; code.lexical_limited = true; }
        let notice = row_geometry(&row, Panel::Source, ChatMode::Rendered).ok_or_else(|| crate::invalid("geometry"))?;
        assert!(notice.width > plain.width);
        assert_eq!(notice.height, plain.height);
        Ok(())
    }
    #[test]
    fn raw_chat_variable_height_keeps_blank_lines_and_original() -> io::Result<()> {
        let mut row = plain_row(0, "chat".into())?;
        row.chat = Some(ChatMessage::new(ChatRole::Assistant, "a\r\n\n日本語\n")?);
        assert_eq!(raw_lines("a\r\n\n日本語\n").collect::<Vec<_>>(), vec!["a", "", "日本語", ""]);
        assert_eq!(row_geometry(&row, Panel::Chat, ChatMode::Source).map(|g| g.height),
            Some(RAW_HEADER_HEIGHT + 4*RAW_LINE_HEIGHT + 2*RAW_PADDING));
        assert!(row_geometry(&row, Panel::Chat, ChatMode::Source).is_some_and(|g|g.width>=520));
        assert!(row_geometry(&row, Panel::Chat, ChatMode::Rendered).is_none());
        row.chat = Some(ChatMessage::new(ChatRole::User, "a\tb")?);
        assert!(row_geometry(&row, Panel::Chat, ChatMode::Source).is_none());
        Ok(())
    }
    #[test]
    fn loading_and_same_page_do_not_reissue_landing() -> io::Result<()> {
        let mut state = PageLanding::default();
        let mut p = page(Panel::Source, 100)?;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        assert_eq!(state.observe(Some(&p)), None);
        p.start = 0; p.loading = true;
        assert_eq!(state.observe(Some(&p)), None);
        p.loading = false;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Bottom));
        assert_eq!(state.observe(Some(&p)), None);
        p.start = 100;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        Ok(())
    }
    #[test]
    fn landing_resets_on_hidden_error_or_other_source() -> io::Result<()> {
        let mut state = PageLanding::default();
        let mut p = page(Panel::Source, 100)?;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        p.source_name = Some("other.rs".into()); p.start = 0; p.loading = true;
        assert_eq!(state.observe(Some(&p)), None);
        p.loading = false;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        p.start = 100;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        assert_eq!(state.observe(None), None);
        p.start = 0;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        p.error = Some("error".into());
        assert_eq!(state.observe(Some(&p)), None);
        p.error = None;
        assert_eq!(state.observe(Some(&p)), Some(Landing::Top));
        Ok(())
    }
}
