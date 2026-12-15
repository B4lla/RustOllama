//! Existing model integration and contract tests, kept together with their fixture helpers.
    use super::*;
    use std::io::Cursor;

    #[test]
    fn exact_boundary_and_one_lookahead() -> io::Result<()> {
        let input = "line\n".repeat(201);
        let (first, more) = read_page(Cursor::new(&input), 0, 201, plain_row)?;
        assert_eq!(first.len(), PAGE_SIZE);
        assert!(more);
        let (last, more) = read_page(Cursor::new(&input), 200, 201, plain_row)?;
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].index, 200);
        assert!(!more);
        let (exact, more) = read_page(Cursor::new("x\n".repeat(100)), 0, 100, plain_row)?;
        assert_eq!(exact.len(), 100);
        assert!(!more);
        Ok(())
    }

    #[test]
    fn malformed_oversized_and_extra_rows_fail() {
        assert!(read_page(Cursor::new("x".repeat(MAX_LINE_BYTES + 1)), 0, 100, plain_row).is_err());
        assert!(read_page(Cursor::new(vec![255, b'\n']), 0, 100, plain_row).is_err());
        assert!(read_page(Cursor::new("a\nb\n"), 0, 1, plain_row).is_err());
        assert!(message_row(0, r#"{"id":1,"role":"user","text":"wrong"}"#.to_owned()).is_err());
        assert!(terminal_row(0, "\x1b[2J".to_owned()).is_err());
    }

    #[test]
    fn terminal_explicit_range_crosses_pages_and_copy_uses_current_revision()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let plain=(0..205).map(|i|format!("line {i}\r\n")).collect::<String>();
        fs::write(root.join("terminal.ansi"),format!("\x1b[32m{plain}\x1b[0m"))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let row=m.presentation_display().rows[98].action.ok_or_else(||invalid("row"))?;
        assert!(m.dispatch(row));
        let old=m.terminal_copy_token(true).ok_or_else(||invalid("copy"))?;
        let range=m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?;
        assert!(m.dispatch(range));
        assert!(!m.dispatch(range));
        assert!(m.terminal_copy(old).is_none());
        assert!(m.dispatch(Action::Next));
        assert!(m.terminal_range_mode());
        let target=m.presentation_display().rows[2].action.ok_or_else(||invalid("target"))?;
        assert!(m.dispatch(target));
        assert!(!m.dispatch(target));
        let token=m.terminal_copy_token(true).ok_or_else(||invalid("selection"))?;
        let expected=(98..=102).map(|i|format!("line {i}\r\n")).collect::<String>();
        assert_eq!(m.review_copy(ReviewCopy::Terminal(token)).as_deref(),Some(expected.as_str()));
        assert!(m.terminal_status().contains("99–103"));
        let select=m.terminal_action(TerminalCommand::SelectPage).ok_or_else(||invalid("select"))?;
        assert!(m.dispatch(select));
        assert!(m.terminal_copy(token).is_none());
        assert_eq!(m.terminal_bounds(),Some((100,199)));
        let range=m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?;
        assert!(m.dispatch(range));
        assert!(m.dispatch(Action::Previous));
        assert!(m.terminal_copy_token(true).is_none());
        Ok(())
    }

    #[test]
    fn terminal_range_background_and_view_reuse_are_guarded()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"line\n".repeat(201))?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token=m.terminal_token().ok_or_else(||invalid("token"))?;
        let rows=Arc::clone(&m.presentation_display().rows);
        assert!(m.terminal_key(token,Key::Insert("x")));
        assert!(Arc::ptr_eq(&rows,&m.presentation_display().rows));
        let select=m.terminal_action(TerminalCommand::SelectPage).ok_or_else(||invalid("page"))?;
        assert!(m.dispatch(select));
        let range=m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?;
        assert!(m.dispatch(range));
        assert!(m.dispatch(Action::Next));
        assert!(m.terminal_copy_token(true).is_none());
        finish_fixture_read(&mut m)?;
        assert_eq!(m.terminal_bounds(),Some((0,99)));
        let row=m.presentation_display().rows[1].action.ok_or_else(||invalid("row"))?;
        assert!(m.dispatch(row));
        assert_eq!(m.terminal_bounds(),Some((0,101)));
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(!m.terminal_range_mode());
        assert!(m.terminal_copy_token(true).is_none());
        assert!(!m.dispatch(row));
        Ok(())
    }

    #[test]
    fn review_controls_and_copy_tokens_follow_panel_and_generation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"same\"}\n")?;
        fs::write(root.join("terminal.ansi"),"line\n")?;
        fs::write(root.join("changes.diff"),"--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.chat_controls().is_empty()&&m.terminal_controls().is_empty()&&m.diff_controls().is_empty());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.chat_token().ok_or_else(||invalid("chat"))?;
        assert_eq!(m.chat_copy_at(token,0,"same").as_deref(),Some("same"));
        assert!(m.chat_controls().iter().any(|c|c.label==Text::ChatRendered&&c.selected&&c.action.is_none()));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.chat_copy_at(token,0,"same").is_none());
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        assert!(m.chat_controls().is_empty());
        let copy=m.review_copy_controls()[0].token;
        assert_eq!(m.review_copy(copy).as_deref(),Some("line\n"));
        assert!(m.terminal_controls().iter().any(|c|c.label==Text::TerminalSelectPage&&c.action.is_some()));
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert!(m.terminal_controls().is_empty());
        assert!(m.review_copy(copy).is_none());
        let copy=m.review_copy_controls()[0].token;
        let raw=m.review_copy(copy).ok_or_else(||invalid("diff copy"))?;
        assert!(m.diff_controls().iter().any(|c|c.label==Text::DiffUnified&&c.selected&&c.action.is_none()));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.review_copy(copy).as_deref(),Some(raw.as_str()));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.review_copy(copy).is_none());
        Ok(())
    }

    #[test]
    fn terminal_search_selection_copy_and_recording_switch_are_guarded() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),format!("\x1b[32mINFO\x1b[0m\r\n{}ERROR\r\nERROR", "line\r\n".repeat(99)))?;
        fs::write(root.join("terminal-build.ansi"),"build\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        let page = m.terminal_copy_token(false).ok_or_else(|| invalid("copy"))?;
        assert!(m.terminal_copy(page).is_some_and(|s| s.starts_with("INFO\r\n") && !s.contains('\x1b')));
        m.terminal_find(token,"ERROR").map_err(|_| invalid("find"))?;
        assert_eq!(m.display().start,100);
        assert!(m.terminal_copy(page).is_none());
        assert_eq!(m.terminal_focus_row(),Some(0));
        let step = m.terminal_step(true).ok_or_else(|| invalid("step"))?;
        assert!(m.dispatch(step));
        assert_eq!(m.terminal_focus_row(),Some(1));
        assert!(!m.dispatch(step));
        let first = m.presentation_display().rows[0].action.ok_or_else(|| invalid("row"))?;
        assert!(m.dispatch(first));
        let range = m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(|| invalid("range"))?;
        assert!(m.dispatch(range));
        let second = m.presentation_display().rows[1].action.ok_or_else(|| invalid("row"))?;
        assert!(m.dispatch(second));
        let copy = m.terminal_copy_token(true).ok_or_else(|| invalid("selection copy"))?;
        assert_eq!(m.terminal_copy(copy).as_deref(),Some("ERROR\r\nERROR"));
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Build)));
        assert_eq!(m.display().start,0);
        assert!(m.terminal_copy(copy).is_none());
        assert!(m.terminal_search_status().is_empty());
        assert!(m.display().rows[0].text.contains("build"));
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Test)));
        assert!(m.display().error.is_some());
        assert!(m.terminal_token().is_none());
        Ok(())
    }
    #[test]
    fn terminal_export_all_matching_lines_beyond_navigation_cap_and_tokens()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let matching="needle needle\r\n".repeat(MAX_MATCHES+2);
        let raw=format!("\x1b[38:5:10m{matching}\x1b[0mskip\nneedle");
        fs::write(root.join("terminal.ansi"),&raw)?;
        fs::write(root.join("terminal-build.ansi"),"build\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let token=m.terminal_token().ok_or_else(||invalid("terminal"))?;
        let full=m.terminal_export_token(TerminalExportKind::Recording).ok_or_else(||invalid("export"))?;
        assert_eq!(m.terminal_export(full),Some(format!("{matching}skip\nneedle")));
        m.terminal_find(token,"needle").map_err(|_|invalid("find"))?;
        let export=m.terminal_export_token(TerminalExportKind::MatchingLines).ok_or_else(||invalid("matches"))?;
        assert_eq!(m.review_copy(ReviewCopy::TerminalExport(export)),Some(format!("{matching}needle")));
        assert!(m.dispatch(m.terminal_action(TerminalCommand::Last).ok_or_else(||invalid("last"))?));
        assert!(m.terminal_export(export).is_none());
        let last=m.presentation_display().rows.last().ok_or_else(||invalid("row"))?;
        assert!(matches!(last.action,Some(Action::Terminal{command:TerminalCommand::Row{matched:true,..},..})));
        let export=m.terminal_export_token(TerminalExportKind::MatchingLines).ok_or_else(||invalid("matches"))?;
        assert!(m.dispatch(m.terminal_action(TerminalCommand::ClearSearch).ok_or_else(||invalid("clear"))?));
        assert!(m.terminal_export(export).is_none());
        let full=m.terminal_export_token(TerminalExportKind::Recording).ok_or_else(||invalid("export"))?;
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Build)));
        assert!(m.terminal_export(full).is_none());
        Ok(())
    }

    #[test]
    fn terminal_line_jump_is_guarded_and_preserves_search_and_cross_page_range()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"needle\n".repeat(205))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let token=m.terminal_token().ok_or_else(||invalid("terminal"))?;
        m.terminal_find(token,"needle").map_err(|_|invalid("find"))?;
        assert!(m.dispatch(m.presentation_display().rows[0].action.ok_or_else(||invalid("row"))?));
        assert!(m.dispatch(m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?));
        assert!(m.terminal_key(token,Key::Line));
        assert!(!m.terminal_key(token,Key::Insert("x")));
        assert!(m.terminal_key(token,Key::Insert("204")));
        let stale=m.terminal_line_action().ok_or_else(||invalid("jump"))?;
        assert!(m.terminal_key(token,Key::Backspace));
        assert!(!m.dispatch(stale));
        assert!(m.terminal_key(token,Key::Insert("4")));
        assert!(!m.dispatch(stale));
        assert!(m.dispatch(m.terminal_line_action().ok_or_else(||invalid("jump"))?));
        assert_eq!(m.display.start,200);
        assert_eq!(m.terminal_focus_row(),Some(3));
        assert_eq!(m.terminal_bounds(),Some((0,0)));
        assert!(m.terminal_export_token(TerminalExportKind::MatchingLines).is_some());
        assert!(m.dispatch(m.presentation_display().rows[3].action.ok_or_else(||invalid("row"))?));
        assert_eq!(m.terminal_bounds(),Some((0,203)));
        let token=m.terminal_token().ok_or_else(||invalid("terminal"))?;
        assert!(m.terminal_key(token,Key::Line));
        assert!(m.terminal_key(token,Key::Insert("206")));
        assert!(m.terminal_line_action().is_none());
        assert!(!m.terminal_key(token,Key::Enter));
        assert!(m.terminal_key(token,Key::Escape));
        assert_eq!(m.terminal_draft(),"needle");
        Ok(())
    }

    #[test]
    fn terminal_background_jump_cancels_pending_search_and_refresh_revokes_landing()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"needle\n".repeat(205))?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token=m.terminal_token().ok_or_else(||invalid("terminal"))?;
        m.terminal_find(token,"needle").map_err(|_|invalid("find"))?;
        let stale=m.take_read().ok_or_else(||invalid("search worker"))?;
        assert!(m.terminal_key(token,Key::Line));
        assert!(!m.complete_read(stale.run()));
        assert!(m.terminal_key(token,Key::Paste("205")));
        assert!(m.terminal_key(token,Key::Enter));
        assert!(m.display.loading);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.terminal_focus_row(),Some(4));
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(m.terminal_focus_row().is_none());
        assert!(!m.terminal_line_mode());
        assert!(m.terminal_export_token(TerminalExportKind::MatchingLines).is_none());
        Ok(())
    }

    #[test]
    fn terminal_background_refresh_invalidates_old_tokens_and_rejects_bad_recording() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"hello\n")?;
        fs::write(root.join("terminal-test.ansi"),"test\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Test)));
        assert!(!m.complete_read(request.run()));
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        assert!(m.display().rows[0].text.contains("test"));
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        assert!(m.terminal_key(token,Key::Insert("e\u{301}")));
        assert!(m.terminal_key(token,Key::Backspace));
        assert_eq!(m.terminal_draft(),"");
        assert!(m.terminal_key(token,Key::Insert("test")));
        assert!(m.terminal_key(token,Key::Enter));
        assert_eq!(m.terminal_search_status(),m.text(Text::HistorySearching));
        finish_fixture_read(&mut m)?;
        assert!(m.terminal_search_status().contains("1 / 1"));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.terminal_key(token,Key::Insert("late")));
        fs::write(root.join("terminal-test.ansi"),"\x1b[2J\n")?;
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        assert!(m.display().error.is_some());
        assert!(m.terminal_copy_token(false).is_none());
        Ok(())
    }
    #[test]
    fn terminal_pages_keep_color_metadata_and_reject_bad_visible_rows() -> io::Result<()> {
        let input = "\x1b[32mINFO\x1b[0m fixture\n".repeat(101);
        let (first, more) = read_page(std::io::Cursor::new(&input), 0, 101, terminal_row)?;
        assert_eq!(first.len(), PAGE_SIZE);
        assert!(more);
        let (last, more) = read_page(std::io::Cursor::new(&input), 100, 101, terminal_row)?;
        assert!(!more);
        assert_eq!(last[0].text, "00101  INFO fixture");
        let spans = last[0].terminal.as_ref().ok_or_else(|| invalid("missing terminal spans"))?;
        assert_eq!(spans[1].color, TerminalColor::Green);
        assert!(last[0].action.is_none());
        assert!(read_page(std::io::Cursor::new("\x1b[2J\n"), 0, 101, terminal_row).is_err());
        Ok(())
    }

    #[test]
    fn message_text_and_known_ansi() -> io::Result<()> {
        let row = message_row(0, r#"{"id":0,"role":"user","text":"código 日本語\nline 2"}"#.to_owned())?;
        assert_eq!(row.text, "user · 1\ncódigo 日本語\nline 2");
        assert_eq!(terminal_row(0, "\x1b[32mINFO\x1b[0m".to_owned())?.text, "00001  INFO");
        Ok(())
    }

    #[test]
    fn background_model_publishes_only_latest_request_and_retains_page_handles() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"), "{\"id\":0,\"role\":\"user\",\"text\":\"ok\"}\n")?;
        fs::write(root.join("terminal.ansi"), "first\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.display().loading);
        assert!(m.display().rows.is_empty());
        assert!(!m.dispatch(Action::Next));
        let stale = m.take_read().ok_or_else(|| invalid("no first request"))?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        assert!(m.take_read().is_none());
        assert!(!m.complete_read(stale.run()));
        let latest = m.take_read().ok_or_else(|| invalid("no latest request"))?;
        assert!(m.complete_read(latest.run()));
        assert_eq!(m.display().panel, Panel::Terminal);
        assert!(m.display().rows[0].text.contains("first"));
        let rows = std::sync::Arc::clone(&m.display().rows);
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(std::sync::Arc::ptr_eq(&rows, &m.display().rows));
        assert!(m.dispatch(Action::Refresh));
        let pending = m.take_read().ok_or_else(|| invalid("no refresh"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.complete_read(pending.run()));
        assert_eq!(m.display().panel, Panel::Overview);
        Ok(())
    }

    #[test]
    fn closing_last_source_tab_queues_explorer_again() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "let x = 1;\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.read_ready());
        let job = m.take_read().ok_or_else(|| invalid("no explorer request"))?;
        assert!(!m.read_ready());
        assert!(m.complete_read(job.run()));
        // Expanding a fixture folder requires the deterministic fixture children.
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "let x = 1;\n")?;
        }
        assert!(m.dispatch(Action::ToggleFolder(0)));
        let job = m.take_read().ok_or_else(|| invalid("no expanded request"))?;
        assert!(m.complete_read(job.run()));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(m.display().loading);
        let job = m.take_read().ok_or_else(|| invalid("no source request"))?;
        assert!(m.complete_read(job.run()));
        let token = m.source_token().ok_or_else(|| invalid("no source"))?;
        assert!(m.dispatch(Action::CloseTab(token.tab)));
        assert_eq!(m.display().panel, Panel::Explorer);
        assert!(m.display().loading && m.read_ready());
        let job = m.take_read().ok_or_else(|| invalid("no return request"))?;
        assert!(m.complete_read(job.run()));
        assert!(!m.display().loading);
        Ok(())
    }

    fn finish_fixture_read(model: &mut Model) -> io::Result<()> {
        let job = model.take_read().ok_or_else(|| invalid("no pending read"))?;
        assert!(model.complete_read(job.run()));
        Ok(())
    }

    #[test]
    fn background_large_source_open_page_and_stale_delivery() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("large.rs"), "source\n".repeat(202))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Source)));
        assert!(m.display().loading && m.display().rows.is_empty());
        assert!(m.tabs().is_empty());
        finish_fixture_read(&mut m)?;
        assert_eq!(m.tabs().len(), 1);
        assert!(m.source_token().is_none());
        assert_eq!(m.display().rows.len(), PAGE_SIZE);
        assert!(m.dispatch(Action::Next));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().rows[0].index, 100);
        assert!(m.dispatch(Action::Next));
        let stale = m.take_read().ok_or_else(|| invalid("no source page"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.complete_read(stale.run()));
        assert_eq!(m.display().panel, Panel::Overview);
        Ok(())
    }

    #[test]
    fn background_source_index_reuses_offsets_and_refresh_invalidates_them() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("large.rs"), "source\n".repeat(202))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Source)));
        finish_fixture_read(&mut m)?;
        let old = std::sync::Arc::clone(&m.source_indexes[0].1);
        assert!(m.dispatch(Action::Next));
        finish_fixture_read(&mut m)?;
        assert!(std::sync::Arc::ptr_eq(&old, &m.source_indexes[0].1));
        fs::write(root.join("large.rs"), "changed\n".repeat(202))?;
        assert!(m.dispatch(Action::Next));
        finish_fixture_read(&mut m)?;
        assert!(m.display().error.is_some());
        assert!(m.display().rows.is_empty());
        assert!(m.dispatch(Action::Refresh));
        assert!(m.source_indexes.is_empty());
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start, 0);
        assert!(m.display().error.is_none());
        assert!(!std::sync::Arc::ptr_eq(&old, &m.source_indexes[0].1));
        assert!(m.display().rows[0].text.ends_with("changed"));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.source_indexes.is_empty());
        Ok(())
    }

    #[test]
    fn background_split_and_primary_share_index_without_retaining_hidden_cache() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("large.rs"), "source\n".repeat(202))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Source)));
        finish_fixture_read(&mut m)?;
        let first = std::sync::Arc::clone(&m.source_indexes[0].1);
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        finish_fixture_read(&mut m)?;
        assert!(split_cmd(&mut m, SplitCommand::Next)?);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.source_indexes.len(), 1);
        assert!(std::sync::Arc::ptr_eq(&first, &m.source_indexes[0].1));
        assert_eq!(m.split_display().map(|p| p.start), Some(100));
        assert_eq!(m.display().start, 0);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.source_indexes.is_empty());
        Ok(())
    }

    #[test]
    fn background_refresh_preserves_dirty_text_and_blocks_edit_during_load() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        m.enable_background_reads();
        let token = m.source_token().ok_or_else(|| invalid("no token"))?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("no edit"))?;
        assert!(m.dispatch(edit));
        let dirty = m.source_token().ok_or_else(|| invalid("dirty token"))?;
        assert_ne!(token, dirty);
        fs::remove_file(temp.path().join("tree/dir-000/file-000.rs"))?;
        assert!(m.dispatch(Action::Refresh));
        assert!(m.display().loading);
        assert!(m.source_token().is_none());
        assert_eq!(m.replace_editor_text(dirty.tab, dirty.revision, 0..0, "x"), Err(EditError::Stale));
        assert!(!m.dispatch(Action::Edit { tab: dirty.tab, revision: dirty.revision, command: EditCommand::Undo }));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.source_token(), Some(dirty));
        assert!(m.tabs()[0].dirty);
        assert!(m.editor_status().contains(m.text(Text::External)));
        assert!(m.display().error.is_none());
        Ok(())
    }

    #[test]
    fn conflict_review_cancel_navigation_and_refresh_revoke_old_actions()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("source"))?;
        m.replace_editor_text(token.tab,token.revision,0..0,"local ").map_err(|_|invalid("edit"))?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),"external\n")?;
        assert!(m.dispatch(Action::Refresh));
        let first=m.conflict_token().ok_or_else(||invalid("conflict"))?;
        assert!(m.conflict_resolve_action(ConflictChoice::UseObserved).is_none());
        assert_eq!(m.review_copy(ReviewCopy::ObservedDocument(first)).as_deref(),Some("external\n"));
        assert!(m.dispatch(m.conflict_review_action().ok_or_else(||invalid("review"))?));
        let action=m.conflict_resolve_action(ConflictChoice::UseObserved).ok_or_else(||invalid("resolve"))?;
        assert!(m.dispatch(m.conflict_cancel_action().ok_or_else(||invalid("cancel"))?));
        assert!(!m.dispatch(action));
        assert!(m.dispatch(m.conflict_review_action().ok_or_else(||invalid("review"))?));
        let action=m.conflict_resolve_action(ConflictChoice::UseObserved).ok_or_else(||invalid("resolve"))?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::Select(Panel::Source)));
        assert!(!m.dispatch(action));
        assert!(m.dispatch(m.conflict_review_action().ok_or_else(||invalid("review"))?));
        let action=m.conflict_resolve_action(ConflictChoice::UseObserved).ok_or_else(||invalid("resolve"))?;
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(action));
        assert!(m.tabs()[0].dirty);
        Ok(())
    }

    #[test]
    fn conflict_use_observed_preserves_volatile_local_copy_without_writing_disk()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("source"))?;
        let original=m.document_copy(token,false).ok_or_else(||invalid("text"))?;
        m.replace_editor_text(token.tab,token.revision,0..0,"local ").map_err(|_|invalid("edit"))?;
        let path=temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path,"external\r\n")?;
        assert!(m.dispatch(Action::Refresh));
        assert!(m.dispatch(m.conflict_review_action().ok_or_else(||invalid("review"))?));
        let action=m.conflict_resolve_action(ConflictChoice::UseObserved).ok_or_else(||invalid("resolve"))?;
        assert!(m.dispatch(action));
        assert!(!m.dispatch(action));
        let token=m.source_token().ok_or_else(||invalid("source"))?;
        assert_eq!(m.document_copy(token,false).as_deref(),Some("external\r\n"));
        assert_eq!(m.review_copy(ReviewCopy::RecoveryDocument(token)),Some(format!("local {original}")));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(fs::read_to_string(path)?,"external\r\n");
        assert!(m.editor_action(EditCommand::Undo).is_none());
        Ok(())
    }

    #[test]
    fn background_split_pages_are_independent_and_close_discards_completion() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("large.rs"), "large\n".repeat(202))?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::OpenLargeSource));
        finish_fixture_read(&mut m)?;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.split_display().is_some_and(|p| p.loading));
        assert!(!m.display().loading);
        finish_fixture_read(&mut m)?;
        assert!(split_cmd(&mut m, SplitCommand::Next)?);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.split_display().map(|p| p.start), Some(100));
        assert_eq!(m.display().start, 0);
        let text_tab = m.tabs().iter().find(|t| t.name != "large.rs").ok_or_else(|| invalid("text tab"))?.id;
        assert!(m.dispatch(Action::SelectTab(text_tab)));
        assert!(!m.read_ready());
        let page = std::sync::Arc::clone(&m.split_display().ok_or_else(|| invalid("no split"))?.rows);
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("no edit"))?;
        assert!(m.dispatch(edit));
        assert!(std::sync::Arc::ptr_eq(&page, &m.split_display().ok_or_else(|| invalid("no split"))?.rows));
        assert!(split_cmd(&mut m, SplitCommand::Next)?);
        let stale = m.take_read().ok_or_else(|| invalid("no preview request"))?;
        assert!(split_cmd(&mut m, SplitCommand::Close)?);
        assert!(!m.complete_read(stale.run()));
        assert!(m.split_display().is_none());
        assert!(m.source_token().is_some());
        Ok(())
    }

    #[test]
    fn background_split_spawn_failure_does_not_clear_primary() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("large.rs"), "large\n".repeat(202))?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::OpenLargeSource));
        finish_fixture_read(&mut m)?;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        let job = m.take_read().ok_or_else(|| invalid("no preview request"))?;
        assert!(m.read_start_failed(job.generation()));
        drop(job);
        assert!(m.display().error.is_none());
        assert!(m.split_display().is_some_and(|p| p.error.is_some() && !p.loading));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        finish_fixture_read(&mut m)?;
        assert!(m.split_display().is_some_and(|p| p.error.is_none() && !p.loading));
        Ok(())
    }

    #[test]
    fn background_read_spawn_failure_can_retry_and_page_directly() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"), "line\n".repeat(101))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let failed = m.take_read().ok_or_else(|| invalid("no read"))?;
        assert!(m.read_start_failed(failed.generation()));
        drop(failed);
        assert!(!m.display().loading);
        assert!(m.display().error.is_some());
        assert!(m.dispatch(Action::Refresh));
        let job = m.take_read().ok_or_else(|| invalid("no retry"))?;
        assert!(m.complete_read(job.run()));
        assert!(m.dispatch(Action::Next));
        let job = m.take_read().ok_or_else(|| invalid("no next"))?;
        assert!(m.complete_read(job.run()));
        assert_eq!(m.display().rows[0].index, 100);
        assert!(!m.display().has_more);
        Ok(())
    }

    #[test]
    fn cross_page_folds_skip_hidden_pages_and_reveal_on_navigation()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        let text=format!("fn main() {{\n{} }}\nend\n","    x;\n".repeat(350));
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),&text)?;
        assert!(m.dispatch(Action::Refresh));
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let fold=m.display.rows[0].fold_action.ok_or_else(||invalid("fold"))?;
        assert!(m.dispatch(fold));
        assert_eq!(m.display.rows.len(),1);
        assert!(m.display.can_next());
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.display.start,300);
        assert_eq!(m.display.rows[0].index,351);
        assert!(!m.display.can_next());
        assert!(m.dispatch(Action::Previous));
        assert_eq!(m.display.start,0);
        assert!(!m.display.can_previous());
        m.goto_line(token,201).map_err(|_|invalid("goto"))?;
        assert_eq!(m.display.start,200);
        assert_eq!(m.display.rows[0].index,200);
        assert!(m.tabs().iter().all(|t|!t.dirty));
        assert_eq!(m.source_token(),Some(token));
        assert_eq!(fs::read_to_string(temp.path().join("tree/dir-000/file-000.rs"))?,text);
        Ok(())
    }

    #[test]
    fn batch_fold_skips_selection_and_rejects_stale_actions()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),"{\na\n}\n{\nb\n}\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        m.goto_line(token,2).map_err(|_|invalid("goto"))?;
        let batch=m.fold_batch_action(true).ok_or_else(||invalid("batch"))?;
        assert!(m.dispatch(batch));
        assert!(!m.dispatch(batch));
        assert_eq!(m.display.rows.iter().map(|r|r.index).collect::<Vec<_>>(),vec![0,1,2,3,5,6]);
        let expand=m.fold_batch_action(false).ok_or_else(||invalid("expand"))?;
        m.goto_line(token,5).map_err(|_|invalid("goto"))?;
        assert!(!m.dispatch(expand));
        assert!(m.fold_batch_action(false).is_none());
        assert_eq!(m.display.rows.len(),7);
        let find=m.editor_input_action(true).ok_or_else(||invalid("find input"))?;
        assert!(m.dispatch(find));
        assert_eq!(m.input_mode(),Some(InputMode::Find));
        assert!(!m.dispatch(find));
        assert!(m.keyboard_input(token,Key::Escape));
        assert!(m.editor_controls().iter().any(|c|c.label==Text::GoToLine&&c.action.is_some()));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.editor_controls().is_empty());
        assert!(m.editor_search_controls().is_empty());
        assert!(m.editor_split_controls().is_empty());
        Ok(())
    }

    #[test]
    fn folded_primary_swap_from_raw_hidden_page_lands_on_visible_anchor()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),format!("{{\n{} }}\n","x\n".repeat(350)))?;
        assert!(m.dispatch(Action::Refresh));
        let fold=m.display.rows[0].fold_action.ok_or_else(||invalid("fold"))?;
        assert!(m.dispatch(fold));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        let next=m.split_action(SplitCommand::Next).ok_or_else(||invalid("next split"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.split_display().map(|p|p.start),Some(100));
        assert_eq!(m.split_display().map(|p|p.rows.len()),Some(100));
        let swap=m.split_action(SplitCommand::Swap).ok_or_else(||invalid("swap"))?;
        assert!(m.dispatch(swap));
        assert_eq!(m.display.start,0);
        assert_eq!(m.display.rows.len(),1);
        assert_eq!(m.tabs.get(m.source).map(|t|t.start),Some(0));
        Ok(())
    }

    #[test]
    fn source_decoration_folding_navigation_and_revision_invalidation() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "fn main() {\n    let x = 1;\n    x;\n}\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        let fold = m.display().rows[0].fold_action.ok_or_else(|| invalid("missing fold"))?;
        assert!(m.dispatch(fold));
        assert_eq!(m.display().rows.iter().map(|r| r.index).collect::<Vec<_>>(), vec![0,3,4]);
        assert!(!m.dispatch(fold));
        m.goto_line(token, 2).map_err(|_| invalid("goto failed"))?;
        assert_eq!(m.display().rows.len(), 5);
        m.find_text(token, "let").map_err(|_| invalid("find failed"))?;
        let code = m.display().rows[1].code.as_ref().ok_or_else(|| invalid("missing code"))?;
        assert!(code.spans.iter().any(|s| s.selected && s.matched && s.text == "let"));
        assert!(m.keyboard_input(token, Key::Insert("const")));
        assert!(!m.dispatch(fold));
        Ok(())
    }

    #[test]
    fn layout_resize_preserves_visible_page_and_split_identity() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Next));
        let rows = std::sync::Arc::clone(&m.display().rows);
        let token = m.source_token();
        let secondary = m.split_display().map(|p| p.start);
        assert!(m.observe_viewport(500., 700.));
        assert_eq!(m.layout_plan().split_axis, Some(SplitAxis::Stacked));
        assert_eq!(m.split_axis(), Some(SplitAxis::SideBySide));
        assert!(m.dispatch(Action::Layout(LayoutCommand::PrimaryLarger)));
        assert_eq!(m.layout_plan().primary_share, 55);
        assert!(std::sync::Arc::ptr_eq(&rows, &m.display().rows));
        assert_eq!(m.source_token(), token);
        assert_eq!(m.split_display().map(|p| p.start), secondary);
        assert!(m.observe_viewport(1600., 900.));
        assert_eq!(m.layout_plan().split_axis, Some(SplitAxis::SideBySide));
        assert!(!m.observe_viewport(1600., 900.));
        Ok(())
    }

    #[test]
    fn forked_window_inherits_only_preferences_and_owns_independent_state() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::Layout(LayoutCommand::ToggleContext)));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.keyboard_input(token, Key::Insert("private draft")));
        let child = m.fork_window()?;
        assert_eq!(child.display().panel, Panel::Overview);
        assert!(child.tabs().is_empty());
        assert!(!child.session_enabled());
        assert_eq!(child.preferences(), m.preferences());
        assert_eq!(child.layout_prefs(), m.layout_prefs());
        assert_eq!(m.window_count(), 2);
        let child2 = child.fork_window()?;
        let child3 = m.fork_window()?;
        assert!(!m.can_new_window());
        assert!(m.fork_window().is_err());
        drop(child2);
        assert!(child.can_new_window());
        drop(child3);
        drop(child);
        assert_eq!(m.window_count(), 1);
        assert!(m.tabs()[0].dirty);
        Ok(())
    }

    #[test]
    fn explicit_session_restores_clean_tabs_preferences_and_split() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::Layout(LayoutCommand::NavWider)));
        assert!(m.dispatch(Action::Layout(LayoutCommand::ToggleContext)));
        assert!(m.observe_viewport(1300., 780.));
        assert!(m.dispatch(Action::Next));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 1 }));
        let original = m.session_snapshot();
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionSaved);
        let mut restored = Model::new(temp.path().to_path_buf())?;
        restored.attach_session(dir.path())?;
        assert_eq!(restored.session_snapshot(), original);
        assert_eq!(restored.layout_prefs(), m.layout_prefs());
        assert_eq!(restored.window_size(), Some(WindowSize { width: 1300, height: 780 }));
        assert_eq!(restored.session_status, Text::SessionRestored);
        assert_eq!(restored.tabs().len(), 2);
        assert_eq!(restored.split_axis(), Some(SplitAxis::Stacked));
        assert_eq!(restored.split_display().map(|p| p.start), Some(PAGE_SIZE));
        assert!(restored.tabs().iter().all(|t| !t.dirty));
        Ok(())
    }

    #[test]
    fn session_does_not_save_dirty_or_loading_state() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.keyboard_input(token, Key::Insert("unsaved secret")));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionDirty);
        assert!(fs::read_dir(dir.path())?.next().is_none());
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.keyboard_input(token, Key::Undo));
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.display.loading);
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionBusy);
        assert!(fs::read_dir(dir.path())?.next().is_none());
        assert!(fs::read_to_string(temp.path().join("tree/dir-000/file-000.rs"))?.starts_with("fixture 0"));
        Ok(())
    }

    #[test]
    fn session_missing_tab_and_shrunken_source_restore_safely() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::Next));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 1 }));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionSaved);
        fs::remove_file(temp.path().join("tree/dir-000/file-001.rs"))?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "short")?;
        let mut restored = Model::new(temp.path().to_path_buf())?;
        restored.attach_session(dir.path())?;
        assert_eq!(restored.session_status, Text::SessionPartial);
        assert_eq!(restored.tabs().len(), 1);
        assert_eq!(restored.display().start, 0);
        assert_eq!(restored.split_display().map(|p| p.start), Some(0));
        assert!(restored.display().rows[0].text.contains("short"));
        Ok(())
    }

    #[test]
    fn session_background_startup_queues_non_source_panel() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::SaveSession));
        let mut restored = Model::new(temp.path().to_path_buf())?;
        restored.enable_background_reads();
        restored.attach_session(dir.path())?;
        assert_eq!(restored.display().panel, Panel::Explorer);
        assert!(restored.display().loading);
        let request = restored.take_read().ok_or_else(|| invalid("missing startup request"))?;
        assert!(restored.complete_read(request.run()));
        assert!(!restored.display().loading);
        Ok(())
    }

    #[test]
    fn empty_buffer_and_final_newline_have_real_editable_rows() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let path = temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path, "")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.display().rows.len(), 1);
        assert!(m.pointer_select(token, 1, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Enter));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.display().rows.len(), 2);
        assert!(m.display().rows[1].code.as_ref().is_some_and(|c| c.active));
        assert!(m.keyboard_input(token, Key::Insert("日")));
        assert!(m.display().rows[1].text.contains("日"));
        assert_eq!(fs::read_to_string(path)?, "");
        Ok(())
    }
    #[test]
    fn trailing_empty_line_at_page_boundary_is_reachable() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "x\n".repeat(PAGE_SIZE))?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.display().rows.len(), 1);
        assert_eq!(m.display().rows[0].index, PAGE_SIZE);
        assert!(!m.display().has_more);
        assert!(m.pointer_select(token, PAGE_SIZE+1, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Backspace));
        assert_eq!(m.display().start, 0);
        assert!(!m.display().has_more);
        Ok(())
    }
    #[test]
    fn native_utf16_direct_commit_replaces_exact_range_and_preserves_caret() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let path = temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path, "a😀é\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_replace(token, Some(1..2), "x"), Err(EditError::InvalidRange));
        assert_eq!(m.native_replace(token, Some(1..3), "日"), Ok(true));
        let next = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_replace(token, None, "stale"), Err(EditError::Stale));
        let p = m.native_text(next).ok_or_else(|| invalid("projection"))?;
        assert_eq!(p.text, "a日é\n");
        assert_eq!(p.selected, 2..2);
        assert!(m.keyboard_input(next, Key::Undo));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(fs::read_to_string(path)?, "a😀é\n");
        Ok(())
    }
    #[test]
    fn native_mark_projects_text_then_commits_as_single_edit() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "abc\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.pointer_select(token, 1, 1, PointerSelection::Caret));
        assert_eq!(m.native_mark(token, None, "😀", Some(0..1)), Err(EditError::InvalidRange));
        assert_eq!(m.native_mark(token, None, "😀", Some(2..2)), Ok(()));
        let p = m.native_text(token).ok_or_else(|| invalid("projection"))?;
        assert_eq!(p.text, "a😀bc\n");
        assert_eq!(p.marked, Some(1..3));
        assert_eq!(p.selected, 3..3);
        assert_eq!(m.native_mark(token, Some(1..2), "日", None), Err(EditError::InvalidRange));
        assert_eq!(m.native_mark(token, Some(1..3), "日本", None), Ok(()));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(m.native_replace(token, Some(1..3), "日本"), Ok(true));
        let next = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_text(next).map(|p| p.text), Some("a日本bc\n".into()));
        assert!(m.keyboard_input(next, Key::Undo));
        assert!(!m.tabs()[0].dirty);
        Ok(())
    }
    #[test]
    fn native_input_rejects_readonly_drafts_and_partial_graphemes() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "e\u{301}\r\n")?;
        fs::write(temp.path().join("large.rs"), "large\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_replace(token, Some(0..1), "x"), Err(EditError::InvalidRange));
        assert_eq!(m.native_replace(token, Some(3..3), "x"), Err(EditError::InvalidRange));
        assert!(m.keyboard_input(token, Key::Find));
        assert!(m.native_text(token).is_none());
        assert_eq!(m.native_mark(token, None, "日", None), Err(EditError::Stale));
        assert!(m.keyboard_input(token, Key::Escape));
        assert!(m.dispatch(Action::OpenLargeSource));
        assert!(m.native_text(token).is_none());
        assert_eq!(m.native_replace(token, None, "x"), Err(EditError::Stale));
        Ok(())
    }
    #[test]
    fn composition_preview_commit_and_undo_are_transactional() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let path = temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path, "abc\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.pointer_select(token, 1, 1, PointerSelection::Caret));
        assert_eq!(m.composition_update(token, "に", Some((0,3))), Ok(()));
        assert_eq!(m.composition_update(token, "日本", Some((3,6))), Ok(()));
        assert!(m.input_status().contains("IME: 日本"));
        assert_eq!(m.source_token(), Some(token));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(m.composition_update(token, "", None), Ok(()));
        assert_eq!(m.composition_commit(token, "日本"), Ok(true));
        let revised = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_ne!(token, revised);
        assert!(m.display().rows[0].text.contains("a日本bc"));
        assert!(m.composition().is_none());
        assert!(m.keyboard_input(revised, Key::Undo));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(fs::read_to_string(path)?, "abc\n");
        Ok(())
    }
    #[test]
    fn composition_cancels_on_navigation_and_rejects_late_commits() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.composition_update(token, "日", None).is_ok());
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.composition_commit(token, "日"), Err(EditError::Stale));
        assert!(m.composition_update(token, "語", None).is_ok());
        assert!(m.keyboard_input(token, Key::Escape));
        assert!(m.composition().is_none());
        assert_eq!(m.composition_commit(token, "語"), Err(EditError::Stale));
        assert!(!m.tabs()[0].dirty);
        Ok(())
    }
    #[test]
    fn pointer_drag_crosses_rows_and_reverses_without_text_mutation() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "one\r\ntwo\r\nthree\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.pointer_begin(token, 2, 1, PointerSelection::Caret));
        assert!(m.pointer_active());
        assert!(m.pointer_move(token, 3, 2));
        assert_eq!(m.selected_text(token).as_deref(), Some("wo\r\nth"));
        assert!(!m.pointer_move(token, 3, 2));
        assert!(m.pointer_move(token, 1, 1));
        assert_eq!(m.selected_text(token).as_deref(), Some("ne\r\nt"));
        assert!(m.pointer_end());
        assert!(!m.pointer_move(token, 3, 0));
        assert!(!m.tabs()[0].dirty);
        Ok(())
    }
    #[test]
    fn pointer_drag_cancels_on_navigation_key_or_revision_change() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.pointer_begin(token, 1, 0, PointerSelection::Caret));
        assert!(m.dispatch(Action::Next));
        assert!(!m.pointer_active());
        assert!(!m.pointer_move(token, 101, 2));
        assert!(m.pointer_begin(token, 101, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Move(Motion::Right, false)));
        assert!(!m.pointer_active());
        assert!(m.pointer_begin(token, 101, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Insert("x")));
        assert!(!m.pointer_active());
        assert!(!m.pointer_move(token, 101, 2));
        Ok(())
    }
    #[test]
    fn drag_reveals_intermediate_fold_and_can_select_across_it() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "before\nfn x() {\n  a;\n}\nafter\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        let fold = m.display().rows[1].fold_action.ok_or_else(|| invalid("missing fold"))?;
        assert!(m.dispatch(fold));
        assert_eq!(m.display().rows.len(), 5);
        assert!(m.pointer_begin(token, 1, 0, PointerSelection::Caret));
        assert!(!m.pointer_move(token, 3, 1));
        assert!(m.pointer_move(token, 5, 5));
        assert_eq!(m.selected_text(token).as_deref(), Some("before\nfn x() {\n  a;\n}\nafter"));
        assert_eq!(m.display().rows.len(), 6);
        Ok(())
    }
    #[test]
    fn native_word_delete_is_one_undoable_edit_and_page_selection_is_read_only() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "é_名  next\n".repeat(202))?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.keyboard_input(token, Key::DeleteWordForward));
        let revised = m.source_token().ok_or_else(|| invalid("missing revision"))?;
        assert_ne!(token, revised);
        assert!(m.input_status().contains("│next"));
        assert!(m.keyboard_input(revised, Key::Undo));
        let token = m.source_token().ok_or_else(|| invalid("missing undo revision"))?;
        assert!(m.keyboard_input(token, Key::Move(Motion::PageDown, true)));
        assert_eq!(m.display().start, PAGE_SIZE);
        assert_eq!(m.source_token(), Some(token));
        assert!(!m.tabs()[0].dirty);
        assert!(m.selected_text(token).is_some());
        Ok(())
    }
    #[test]
    fn pointer_selection_visible_utf8_and_revision_guards() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "é alpha\r\n日本語 beta\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing source token"))?;
        assert!(!m.pointer_select(token, 1, 1, PointerSelection::Caret));
        assert!(m.pointer_select(token, 1, 3, PointerSelection::Word));
        assert_eq!(m.selected_text(token).as_deref(), Some("alpha"));
        assert!(m.pointer_select(token, 2, 3, PointerSelection::Extend));
        assert_eq!(m.selected_text(token).as_deref(), Some("alpha\r\n日"));
        assert_eq!(m.source_token(), Some(token));
        assert!(!m.tabs()[0].dirty);
        assert!(m.keyboard_input(token, Key::Insert("x")));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        Ok(())
    }

    #[test]
    fn pointer_selection_rejects_drafts_hidden_lines_and_read_only_views() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let root = temp.path();
        fs::write(root.join("tree/dir-000/file-000.rs"), "fn main() {\n    x;\n}\n")?;
        fs::write(root.join("large.rs"), "read only\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing source token"))?;
        assert!(m.keyboard_input(token, Key::Find));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Escape));
        let fold = m.display().rows[0].fold_action.ok_or_else(|| invalid("missing fold"))?;
        assert!(m.dispatch(fold));
        assert!(!m.pointer_select(token, 2, 0, PointerSelection::Caret));
        assert!(m.dispatch(Action::OpenLargeSource));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        Ok(())
    }

    #[test]
    fn native_keyboard_edits_search_line_and_rejects_stale_tokens() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "é alpha\n日本語 beta\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing source token"))?;
        assert!(m.keyboard_input(token, Key::Move(Motion::Right, true)));
        assert_eq!(m.selected_text(token).as_deref(), Some("é"));
        assert!(m.keyboard_input(token, Key::Insert("x")));
        assert!(!m.keyboard_input(token, Key::Insert("stale")));
        let token = m.source_token().ok_or_else(|| invalid("missing revised token"))?;
        assert!(m.keyboard_input(token, Key::Find));
        assert!(m.keyboard_input(token, Key::Insert("日本語")));
        assert!(m.keyboard_input(token, Key::Enter));
        assert_eq!(m.selected_text(token).as_deref(), Some("日本語"));
        assert!(m.keyboard_input(token, Key::Line));
        assert!(m.keyboard_input(token, Key::Insert("1")));
        assert!(m.keyboard_input(token, Key::Enter));
        assert!(m.input_status().contains("│x alpha"));
        assert!(m.keyboard_input(token, Key::Undo));
        assert!(m.input_status().contains("│é alpha"));
        assert_eq!(fs::read_to_string(root.join("tree/dir-000/file-000.rs"))?, "é alpha\n日本語 beta\n");
        Ok(())
    }

    #[test]
    fn native_keyboard_invalid_draft_and_read_only_are_safe() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "one\n")?;
        fs::write(root.join("large.rs"), "read only\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.keyboard_input(token, Key::Line));
        assert!(m.keyboard_input(token, Key::Insert("99")));
        assert!(m.keyboard_input(token, Key::Enter));
        assert_eq!(m.input_mode(), Some(InputMode::Line));
        assert!(m.input_status().contains("99"));
        assert!(m.keyboard_input(token, Key::Escape));
        assert!(m.dispatch(Action::OpenLargeSource));
        assert!(m.source_token().is_none());
        assert!(!m.keyboard_input(token, Key::Insert("wrong")));
        Ok(())
    }

    #[test]
    fn audit_revision_guards_and_copy_scope_are_window_local()->io::Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Audit)));assert!(!m.read_ready());
        let old=m.audit_copy_token().ok_or_else(||invalid("copy"))?;
        let next=m.audit_action(AuditCommand::Next).ok_or_else(||invalid("page"))?;
        assert!(m.dispatch(next));assert!(!m.dispatch(next));assert!(m.audit_export(old).is_none());
        let inspect=m.audit_action(AuditCommand::Inspect(7)).ok_or_else(||invalid("detail"))?;
        assert!(m.dispatch(inspect));
        let copy=m.audit_copy_token().ok_or_else(||invalid("copy"))?;
        let out=m.audit_export(copy).ok_or_else(||invalid("export"))?;
        assert!(out.contains("event-07"));assert!(!out.contains("event-08"));
        let child=m.fork_window()?;assert!(child.audit.detail.is_none());
        assert_eq!(m.session_snapshot().panel,Panel::Overview);
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.audit_export(copy).is_none());
        assert!(m.dispatch(Action::Select(Panel::Audit)));assert!(!m.dispatch(inspect));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn audit_locale_and_query_rebuild_projection_without_io()->io::Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Audit)));
        let tok=m.audit_token().ok_or_else(||invalid("query"))?;
        assert!(m.audit_key(tok,Key::Insert("sample-checks")));
        assert!(!m.audit_key(tok,Key::Backspace));
        let action=m.audit_action(AuditCommand::Inspect(8)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(action));
        assert!(m.display.rows.iter().any(|r|r.text.contains("event-08")));
        assert!(!m.display.rows.iter().any(|r|r.text.contains("event-01")));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn browser_panel_review_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Browser)));assert!(!m.read_ready());
        for command in [BrowserCommand::OpenWeb,BrowserCommand::Navigate(PageExample::WebArticle),BrowserCommand::View(BrowserView::Inspect),BrowserCommand::Review] {
            let action=m.browser_action(command).ok_or_else(||invalid("browser control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.browser.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.browser.reviewed());assert_eq!(child.browser.tab_count(),0);
        assert!(m.dispatch(Action::Refresh));assert!(!m.browser.reviewed());assert_eq!(m.browser.tab_count(),1);
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn browser_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Browser)));
        let old=m.browser_action(BrowserCommand::OpenWeb).ok_or_else(||invalid("browser open"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.browser_action(BrowserCommand::OpenWeb).is_none());
        Ok(())
    }
    #[test]
    fn provider_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Providers)));assert!(!m.read_ready());
        for command in [ProviderCommand::View(ProvidersView::Session),ProviderCommand::Provider(ProviderExample::Codex),ProviderCommand::Account(AccountExample::Personal),ProviderCommand::Model(ProviderModelExample::new(ProviderExample::Codex,false)),ProviderCommand::Preview,ProviderCommand::Review] {
            let action=m.provider_action(command).ok_or_else(||invalid("provider control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.providers.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.providers.reviewed());assert!(!child.providers.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.providers.reviewed());assert!(m.providers.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn provider_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Providers)));
        let old=m.provider_action(ProviderCommand::Provider(ProviderExample::Claude)).ok_or_else(||invalid("provider select"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.provider_action(ProviderCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn security_panel_review_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Security)));assert!(!m.read_ready());
        for command in [SecurityCommand::View(SecurityView::Recovery),SecurityCommand::Example(RecoveryExample::Restore),SecurityCommand::Check(ReviewCheck::Scope),SecurityCommand::Check(ReviewCheck::Evidence),SecurityCommand::Check(ReviewCheck::Impact),SecurityCommand::Review] {
            let action=m.security_action(command).ok_or_else(||invalid("security control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.security.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.security.reviewed());assert!(!child.security.has_example());
        assert!(m.dispatch(Action::Refresh));assert!(!m.security.reviewed());assert!(m.security.has_example());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn security_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Security)));
        let old=m.security_action(SecurityCommand::Permission(PermissionKind::Read)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sin autoridad")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.security_action(SecurityCommand::Review).is_none());
        Ok(())
    }
    #[test]
    fn performance_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Performance)));assert!(!m.read_ready());
        for command in [PerformanceCommand::View(PerformanceView::Memory),PerformanceCommand::Scenario(MemoryScenario::Distributed),PerformanceCommand::Context(MemoryContext::Long),PerformanceCommand::Preview,PerformanceCommand::Review] {
            let action=m.performance_action(command).ok_or_else(||invalid("performance control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.performance.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.performance.reviewed());assert!(!child.performance.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.performance.reviewed());assert!(m.performance.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn performance_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Performance)));
        let old=m.performance_action(PerformanceCommand::Inspect(SampleId::LocalCold)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.performance_action(PerformanceCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn cluster_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Cluster)));assert!(!m.read_ready());
        for command in [ClusterCommand::View(ClusterView::Plan),ClusterCommand::Mode(PlacementMode::Layers),ClusterCommand::Target(NodeExample::Intel),ClusterCommand::Profile(PlacementProfile::Manual),ClusterCommand::Weight(RemoteWeight::Half),ClusterCommand::Preview,ClusterCommand::Review] {
            let action=m.cluster_action(command).ok_or_else(||invalid("cluster control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.cluster.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.cluster.reviewed());assert!(!child.cluster.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.cluster.reviewed());assert!(m.cluster.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn cluster_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Cluster)));
        let old=m.cluster_action(ClusterCommand::InspectNode(NodeExample::Primary)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.cluster_action(ClusterCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn jobs_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Jobs)));assert!(!m.read_ready());
        for command in [JobCommand::View(JobsView::Schedule),JobCommand::Template(JobTemplate::Maintenance),JobCommand::Recurrence(Recurrence::Weekly),JobCommand::Preview,JobCommand::Review] {
            let action=m.job_action(command).ok_or_else(||invalid("job control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.jobs.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.jobs.reviewed());assert!(!child.jobs.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.jobs.reviewed());assert!(m.jobs.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn jobs_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Jobs)));
        let old=m.job_action(JobCommand::Inspect(JobExample::Queued)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.job_action(JobCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn model_panel_offline_request_is_revision_bound_and_window_local() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Models)));assert!(!m.read_ready());
        for command in [ModelCommand::Inspect(ModelExample::Compact),ModelCommand::UseInPlan,ModelCommand::Backend(RequestedBackend::Cuda),ModelCommand::Review] {
            let action=m.model_action(command).ok_or_else(||invalid("model control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.models.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.models.reviewed());assert!(!child.models.has_request());
        assert!(m.dispatch(Action::Refresh));assert!(!m.models.reviewed());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn model_panel_localization_invalidates_old_actions() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Models)));
        let old=m.model_action(ModelCommand::Inspect(ModelExample::Compact)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticas")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.model_action(ModelCommand::Review).is_none());
        Ok(())
    }
    #[test]
    fn active_toolbar_projects_exactly_one_existing_panel() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(!m.has_active_panel_controls());assert!(m.active_panel_controls().is_empty());
        let panels=[Panel::Studio,Panel::Context,Panel::Visual,Panel::Agents,Panel::Library,Panel::Audit,Panel::Models,Panel::Jobs,Panel::Cluster,Panel::Performance,Panel::Security,Panel::Providers,Panel::Browser];
        for panel in panels{
            assert!(m.dispatch(Action::Select(panel)));assert!(m.has_active_panel_controls());
            let source=Model::panel_control_source(panel).ok_or_else(||invalid("panel control source"))?;
            let actual=m.active_panel_controls();
            assert_eq!(actual,source(&m).into_iter().map(ControlSpec::from).collect::<Vec<_>>());
            assert!(!actual.is_empty());assert!(!m.read_ready());
            let mut ids=std::collections::HashSet::new();
            for spec in actual{assert!(ids.insert(spec.id));assert_eq!(spec.state().enabled,spec.action.is_some());}
        }
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.active_panel_controls().is_empty());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn active_toolbar_preserves_revision_and_disabled_semantics() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Browser)));
        let controls=m.active_panel_controls();
        let pages=controls.iter().find(|c|c.id=="browser-pages").ok_or_else(||invalid("pages"))?;
        assert!(pages.selected);assert!(pages.action.is_none());
        let open=controls.iter().find(|c|c.id=="browser-open-web").and_then(|c|c.action).ok_or_else(||invalid("open"))?;
        assert!(m.dispatch(Action::Refresh));assert!(!m.dispatch(open));
        let fresh=m.active_panel_controls().iter().find(|c|c.id=="browser-open-web").and_then(|c|c.action).ok_or_else(||invalid("fresh open"))?;
        assert!(m.dispatch(fresh));assert!(!m.dispatch(fresh));
        assert!(m.dispatch(Action::Select(Panel::Security)));assert!(!m.dispatch(fresh));
        assert!(m.active_panel_controls().iter().all(|c|!c.id.starts_with("browser-")));
        Ok(())
    }
    #[test]
    fn quick_navigation_resets_search_and_opens_only_unique_result() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Browser)));assert_eq!(m.navigation_group(),NavGroup::Code);
        assert!(m.dispatch(Action::OpenNavigation));assert!(m.library_navigation_active());assert!(!m.read_ready());
        assert_eq!(m.navigation_group(),NavGroup::Home);
        let token=m.library_token().ok_or_else(||invalid("navigation token"))?;
        assert!(m.library_enter_action(token).is_none());
        assert!(m.library_key(token,Key::Insert("codex cuenta")));
        assert!(m.library_enter_action(token).is_none());
        let next=m.library_token().ok_or_else(||invalid("navigation token"))?;
        let action=m.library_enter_action(next).ok_or_else(||invalid("unique navigation"))?;
        assert!(m.dispatch(action));assert!(!m.dispatch(action));assert_eq!(m.display.panel,Panel::Providers);
        assert_eq!(m.navigation_group(),NavGroup::Runtime);
        assert!(m.dispatch(Action::OpenNavigation));assert!(m.library_query().is_empty());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn quick_navigation_explicit_cursor_resolves_ambiguous_results_without_guessing()->io::Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::OpenNavigation));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_key(token,Key::Insert("runtime")));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_enter_action(token).is_none());
        assert!(m.library_key(token,Key::Move(Motion::Down,false)));
        assert!(m.library_enter_action(token).is_none());
        let row=m.primary_focus_row().ok_or_else(||invalid("focus"))?;
        assert!(m.display.rows[row].text.starts_with("▸ "));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        let action=m.library_enter_action(token).ok_or_else(||invalid("selected"))?;
        assert_eq!(m.display.rows[row].action,Some(action));
        assert!(m.dispatch(action));
        assert_eq!(m.navigation_group(),NavGroup::Runtime);
        assert!(m.library_return_action().is_none());
        Ok(())
    }
    #[test]
    fn quick_navigation_return_preserves_dirty_tab_and_is_revision_bound()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        let source=m.source_token().ok_or_else(||invalid("source"))?;
        assert!(m.dispatch(Action::OpenNavigation));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        let old=m.library_return_action().ok_or_else(||invalid("return"))?;
        assert!(m.library_key(token,Key::Insert("no match")));
        assert!(!m.dispatch(old));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_escape_action(token).is_none());
        assert!(m.library_key(token,Key::Escape));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_key(token,Key::Move(Motion::Down,false)));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_escape_action(token).is_none());
        assert!(m.library_key(token,Key::Escape));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        let back=m.library_escape_action(token).ok_or_else(||invalid("return"))?;
        assert!(m.dispatch(back));
        assert!(!m.dispatch(back));
        assert_eq!(m.source_token(),Some(source));
        assert!(m.tabs().iter().any(|t|t.dirty));
        assert!(m.dispatch(Action::OpenNavigation));
        let change=m.library_action(LibraryCommand::View(LibraryView::Projects)).ok_or_else(||invalid("view"))?;
        assert!(m.dispatch(change));
        assert!(m.library_return_action().is_none());
        Ok(())
    }
    #[test]
    fn quick_navigation_does_not_open_ambiguous_search() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::OpenNavigation));
        let token=m.library_token().ok_or_else(||invalid("navigation token"))?;
        assert!(m.library_key(token,Key::Insert("runtime")));
        let token=m.library_token().ok_or_else(||invalid("navigation token"))?;
        assert!(m.library_enter_action(token).is_none());
        assert!(m.dispatch(Action::OpenNavigation));assert!(m.library_query().is_empty());
        assert!(m.library_enter_action(token).is_none());
        assert!(m.navigation_panels().iter().any(|(p,selected)|*p==Panel::Library&&*selected));
        Ok(())
    }
    #[test]
    fn library_navigation_opens_only_existing_fixture_and_keeps_draft() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let original="{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n";
        fs::write(root.join("messages.jsonl"),original)?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("draft")));
        assert!(m.dispatch(Action::Select(Panel::Library)));
        for command in [LibraryCommand::View(LibraryView::History),LibraryCommand::Inspect(LibraryDetail::Conversation(Conversation::Review))] {
            let action=m.library_action(command).ok_or_else(||invalid("library"))?;assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.library_action(LibraryCommand::Open(Panel::Chat)).is_none());
        let back=m.library_action(LibraryCommand::Back).ok_or_else(||invalid("back"))?;assert!(m.dispatch(back));
        let inspect=m.library_action(LibraryCommand::Inspect(LibraryDetail::Conversation(Conversation::Fixture))).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));
        let open=m.library_action(LibraryCommand::Open(Panel::Chat)).ok_or_else(||invalid("open"))?;
        assert!(m.dispatch(open));assert!(!m.dispatch(open));
        assert_eq!(m.display.panel,Panel::Chat);assert!(m.compose_excerpt().contains("draft"));
        assert_eq!(fs::read_to_string(root.join("messages.jsonl"))?,original);
        Ok(())
    }
    #[test]
    fn library_query_favorites_and_actions_are_window_local() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Library)));assert!(!m.read_ready());
        let token=m.library_token().ok_or_else(||invalid("query"))?;
        assert!(m.library_key(token,Key::Insert("design")));assert!(!m.library_key(token,Key::Insert("stale")));
        let inspect=m.library_action(LibraryCommand::Inspect(LibraryDetail::Project(Project::Design))).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));let favorite=m.library_action(LibraryCommand::Favorite).ok_or_else(||invalid("favorite"))?;
        assert!(m.dispatch(favorite));assert!(!m.dispatch(favorite));
        let child=m.fork_window()?;assert!(!child.library.favorite(LibraryDetail::Project(Project::Design)));assert!(child.library.query().is_empty());
        assert_eq!(m.session_snapshot().panel,Panel::Overview);
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.dispatch(Action::Select(Panel::Library)));
        assert!(!m.dispatch(inspect));assert!(m.library.favorite(LibraryDetail::Project(Project::Design)));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn agent_view_rejects_stale_actions_and_never_grants_permissions() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Agents)));assert!(!m.read_ready());
        let open=m.agent_action(AgentCommand::View(AgentView::Approvals)).ok_or_else(||invalid("view"))?;
        assert!(m.dispatch(open));assert!(!m.dispatch(open));
        for i in 0..3 {
            let action=m.agent_action(AgentCommand::ToggleReview(i)).ok_or_else(||invalid("review"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        let stale=m.agent_action(AgentCommand::ConfirmReview).ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.dispatch(Action::Select(Panel::Agents)));
        assert!(!m.dispatch(stale));assert!(m.agent_action(AgentCommand::ConfirmReview).is_none());
        for i in 0..3 {let action=m.agent_action(AgentCommand::ToggleReview(i)).ok_or_else(||invalid("review"))?;assert!(m.dispatch(action));}
        let confirm=m.agent_action(AgentCommand::ConfirmReview).ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(confirm));assert!(!m.dispatch(confirm));assert!(m.agents.reviewed());
        assert_eq!(TaskId::Implement.state(),TaskState::WaitingApproval);
        let child=m.fork_window()?;assert!(!child.agents.reviewed());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn agent_resource_projection_has_no_actions_or_measured_values() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Agents)));
        let filter=m.agent_action(AgentCommand::Filter(AgentFilter::Attention)).ok_or_else(||invalid("filter"))?;
        assert!(m.dispatch(filter));assert!(m.agent_action(AgentCommand::Inspect(TaskId::Explore)).is_none());
        let action=m.agent_action(AgentCommand::View(AgentView::Resources)).ok_or_else(||invalid("view"))?;
        assert!(m.dispatch(action));assert!(m.display.rows.iter().all(|r|r.action.is_none()));
        assert!(m.display.rows.iter().any(|r|r.text.contains("VRAM") && r.text.contains("Unknown")));
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.display.rows.iter().any(|r|r.text.contains("VRAM") && r.text.contains("Desconocido")));
        Ok(())
    }
    #[test]
    fn visual_controls_are_revision_bound_and_answers_are_window_local() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Visual)));assert!(!m.read_ready());
        let select=m.visual_action(VisualCommand::Sample(VisualSample::Question)).ok_or_else(||invalid("sample"))?;
        assert!(m.dispatch(select));assert!(!m.dispatch(select));
        assert!(m.visual_action(VisualCommand::Submit).is_none());
        let pick=m.visual_action(VisualCommand::Single(0)).ok_or_else(||invalid("pick"))?;
        assert!(m.dispatch(pick));
        let submit=m.visual_action(VisualCommand::Submit).ok_or_else(||invalid("submit"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.dispatch(Action::Select(Panel::Visual)));assert!(!m.dispatch(submit));
        let submit=m.visual_action(VisualCommand::Submit).ok_or_else(||invalid("submit"))?;
        assert!(m.dispatch(submit));assert!(!m.dispatch(submit));
        assert_eq!(m.visual.question,QuestionState::Answered);
        assert!(m.display.rows.iter().all(|r|r.action.is_none()));
        let child=m.fork_window()?;assert_eq!(child.visual.question,QuestionState::Pending);
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn visual_native_and_text_views_preserve_chart_values() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Visual)));
        for command in [VisualCommand::Sample(VisualSample::Data),VisualCommand::Sort(VisualSort::Descending)] {
            let action=m.visual_action(command).ok_or_else(||invalid("data"))?;assert!(m.dispatch(action));
        }
        assert!(m.visual_lines().iter().any(|r|r.mark==VisualMark::Bar(100)));
        let fallback=m.visual_action(VisualCommand::Fallback).ok_or_else(||invalid("fallback"))?;
        assert!(m.dispatch(fallback));assert!(m.visual_lines().iter().all(|r|r.mark==VisualMark::Plain));
        assert!(m.display.rows.iter().any(|r|r.text.contains("25 items")));
        assert!(m.visual_action(VisualCommand::Table).is_none());
        Ok(())
    }
    #[test]
    fn context_preview_and_rollback_preserve_chat_history_and_pins() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let original="{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n";
        fs::write(root.join("messages.jsonl"),original)?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("hola")));
        let action=m.open_context_action().ok_or_else(||invalid("shortcut"))?;
        assert!(m.dispatch(action));assert!(!m.dispatch(action));
        for command in [ContextCommand::ToggleReference(ContextRef::Source),ContextCommand::ToggleReference(ContextRef::Changes),
            ContextCommand::TogglePin(ContextRef::Source),ContextCommand::Preview,ContextCommand::Apply] {
            let action=m.context_action(command).ok_or_else(||invalid("context"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.compose_has_context(ContextRef::Source));assert!(!m.compose_has_context(ContextRef::Changes));
        let undo=m.context_action(ContextCommand::Undo).ok_or_else(||invalid("undo"))?;
        assert!(m.dispatch(undo));assert!(m.compose_has_context(ContextRef::Changes));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.compose_action(ComposeCommand::ToggleContext(ContextRef::Source)).is_none());
        assert_eq!(m.display.rows.len(),1);
        assert_eq!(fs::read_to_string(root.join("messages.jsonl"))?,original);
        assert!(m.compose_excerpt().contains("hola"));
        Ok(())
    }
    #[test]
    fn context_policy_is_unverified_and_reset_on_route_change_or_clear() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Context)));
        assert!(m.context_action(ContextCommand::Policy(CompactPolicy::Absolute400k)).is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let route=m.compose_action(ComposeCommand::Route(Route::Local)).ok_or_else(||invalid("route"))?;
        assert!(m.dispatch(route));assert!(m.dispatch(Action::Select(Panel::Context)));
        let policy=m.context_action(ContextCommand::Policy(CompactPolicy::Absolute400k)).ok_or_else(||invalid("policy"))?;
        assert!(m.dispatch(policy));
        assert!(m.display.rows.iter().any(|r|r.text.contains("400,000")));
        assert!(m.display.rows.iter().any(|r|r.text.contains(m.text(Text::ContextAppliedPolicy)) && r.text.contains(m.text(Text::ContextUnknown))));
        let add=m.context_action(ContextCommand::ToggleReference(ContextRef::Terminal)).ok_or_else(||invalid("ref"))?;
        assert!(m.dispatch(add));let preview=m.context_action(ContextCommand::Preview).ok_or_else(||invalid("preview"))?;
        assert!(m.dispatch(preview));
        let apply=m.context_action(ContextCommand::Apply).ok_or_else(||invalid("apply"))?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));assert!(m.dispatch(Action::Select(Panel::Context)));
        assert!(!m.dispatch(apply));assert!(m.compose_has_context(ContextRef::Terminal));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let route=m.compose_action(ComposeCommand::Route(Route::Codex)).ok_or_else(||invalid("route"))?;
        assert!(m.dispatch(route));assert_eq!(m.composer.context_policy(),CompactPolicy::NativeDefault);
        let child=m.fork_window()?;assert_eq!(child.composer.context_count(),0);
        for command in [ComposeCommand::RequestClear,ComposeCommand::ConfirmClear] {
            let action=m.compose_action(command).ok_or_else(||invalid("clear"))?;assert!(m.dispatch(action));
        }
        assert_eq!(m.composer.context_count(),0);
        Ok(())
    }
    #[test]
    fn studio_draft_isolated_from_chat_and_checkpoint() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixture");let session=temp.path().join("session");
        fs::create_dir(&root)?;fs::create_dir(&session)?;
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.clone())?;m.attach_session(&session)?;
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        let inspect=m.studio_action(StudioCommand::Inspect(StudioItem::Review)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));
        let token=m.studio_token().ok_or_else(||invalid("edit"))?;
        assert!(m.studio_key(token,Key::Insert("extra")));
        assert!(!m.studio_key(token,Key::Insert("stale")));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status(),m.text(Text::StudioCheckpointBlocked));
        assert!(!m.composer.has_draft());
        let child=m.fork_window()?;assert!(!child.studio.any_dirty());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.studio_token().is_none());
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        assert!(!m.dispatch(inspect));
        assert!(m.studio.any_dirty());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn studio_toolset_updates_chat_draft_and_clear_removes_requests() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        for command in [StudioCommand::Section(StudioSection::Toolset),StudioCommand::Inspect(StudioItem::Vercel),
            StudioCommand::Mode(StudioItem::Vercel,Exposure::Always)] {
            let action=m.studio_action(command).ok_or_else(||invalid("studio action"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert_eq!(m.requested_exposure(StudioItem::Vercel),Exposure::Always);
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.toolset_status().ends_with(": 0"));
        let shortcut=m.open_toolset_action().ok_or_else(||invalid("toolset shortcut"))?;
        assert!(m.dispatch(shortcut));
        assert_eq!(m.studio_section(),StudioSection::Toolset);
        assert!(!m.dispatch(shortcut));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        for command in [ComposeCommand::RequestClear,ComposeCommand::ConfirmClear] {
            let action=m.compose_action(command).ok_or_else(||invalid("clear"))?;
            assert!(m.dispatch(action));
        }
        assert_eq!(m.requested_exposure(StudioItem::Vercel),Exposure::Off);
        assert_eq!(m.display.rows.len(),1);
        Ok(())
    }
    #[test]
    fn settings_catalog_never_reads_fixtures_and_rejects_stale_actions() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        assert!(!m.read_ready());
        let action=m.settings_action(SettingsCommand::Section(SettingsSection::Connectors)).ok_or_else(||invalid("section"))?;
        assert!(m.dispatch(action));
        assert!(!m.dispatch(action));
        assert_eq!(m.display.rows.len(),6);
        let inspect=m.settings_action(SettingsCommand::Inspect(CatalogEntry::Stripe)).ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(inspect));
        assert_eq!(m.settings_detail(),Some(CatalogEntry::Stripe));
        assert!(m.display.rows.iter().all(|r|r.action.is_none()));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.settings_detail().is_none());
        assert!(!m.dispatch(inspect));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.settings_action(SettingsCommand::Back).is_none());
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        assert!(!m.dispatch(action));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }

    #[test]
    fn startup_slot_argument_is_bounded_and_requires_session_directory(){
        let parse=|args:&[&str]|parse_model_args(args.iter().map(|s|std::ffi::OsString::from(*s)));
        assert!(parse(&["fixtures"]).is_ok());
        assert_eq!(parse(&["fixtures","--session-dir","state","--session-slot","00"]).ok().map(|v|v.2),Some(Some(0)));
        assert_eq!(parse(&["fixtures","--session-dir","state","--session-slot","31"]).ok().map(|v|v.2),Some(Some(31)));
        for args in [
            vec!["fixtures","--session-slot","0"],
            vec!["fixtures","--session-dir","state","--session-slot","32"],
            vec!["fixtures","--session-dir","state","--session-slot","-1"],
            vec!["fixtures","--session-dir","state","--session-slot","+1"],
            vec!["fixtures","--session-dir","state","--session-slot"],
            vec!["fixtures","--session-dir","state","--session-slot","1","extra"],
        ]{assert!(parse(&args).is_err());}
    }
    #[test]
    fn settings_checkpoint_catalog_is_explicit_read_only_and_older_startup_is_opt_in()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        let dir=tempfile::tempdir()?;
        m.session=Some(SessionStore::new(dir.path(),&m.root)?);
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::SaveSession));
        assert!(m.dispatch(Action::SetTheme(Theme::Light)));
        assert!(m.dispatch(Action::SaveSession));
        fs::write(dir.path().join("rust-ai-ui-session-02.json"),b"{")?;
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let section=m.settings_action(SettingsCommand::Section(SettingsSection::Sessions)).ok_or_else(||invalid("section"))?;
        assert!(m.dispatch(section));
        assert!(m.settings.checkpoints.is_none());
        let scan=m.settings_action(SettingsCommand::ScanSessions).ok_or_else(||invalid("scan"))?;
        assert!(m.dispatch(scan));
        assert!(!m.dispatch(scan));
        assert_eq!(m.settings.checkpoints.as_ref().map(Vec::len),Some(3));
        assert!(m.settings_action(SettingsCommand::PreviewSession(2)).is_none());
        let preview=m.settings_action(SettingsCommand::PreviewSession(0)).ok_or_else(||invalid("preview"))?;
        assert!(m.dispatch(preview));
        assert_eq!(m.preferences.theme,Theme::Light);
        assert!(m.display.rows.iter().any(|r|r.text=="--session-slot 0"));
        let back=m.settings_action(SettingsCommand::Back).ok_or_else(||invalid("back"))?;
        assert!(m.dispatch(back));
        assert!(!m.dispatch(preview));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.settings.checkpoints.is_none());
        assert_eq!(fs::read(dir.path().join("rust-ai-ui-session-02.json"))?,b"{");
        let mut restored=Model::new(temp.path().to_path_buf())?;
        assert!(restored.attach_session(dir.path()).is_err());
        restored.attach_session_slot(dir.path(),Some(0))?;
        assert_eq!(restored.preferences.theme,Theme::Dark);
        assert!(restored.dispatch(Action::SaveSession));
        assert_eq!(restored.session_status,Text::SessionFailed);
        Ok(())
    }
    #[test]
    fn appearance_reset_is_window_local_and_preserves_dirty_tabs()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let chat=m.settings_action(SettingsCommand::ChatMode(ChatMode::Source)).ok_or_else(||invalid("chat"))?;
        assert!(m.dispatch(chat));
        let layout=m.settings_action(SettingsCommand::Layout(LayoutCommand::PrimaryLarger)).ok_or_else(||invalid("layout"))?;
        assert!(m.dispatch(layout));
        let child=m.fork_window()?;
        assert_eq!(child.chat_mode(),ChatMode::Source);
        let reset=m.settings_action(SettingsCommand::ResetAppearance).ok_or_else(||invalid("reset"))?;
        assert!(m.dispatch(reset));
        assert!(!m.dispatch(reset));
        assert_eq!(m.preferences,Preferences::default());
        assert_eq!(m.chat_mode(),ChatMode::default());
        assert_eq!(m.layout,LayoutPrefs::default());
        assert_eq!(child.chat_mode(),ChatMode::Source);
        assert!(m.tabs().iter().any(|t|t.dirty));
        assert!(child.tabs().is_empty()&&!child.session_enabled());
        Ok(())
    }

    #[test]
    fn settings_appearance_updates_live_and_checkpoints_keep_old_schema() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixture");
        let session=temp.path().join("session");
        fs::create_dir(&root)?;
        fs::create_dir(&session)?;
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.clone())?;
        m.attach_session(&session)?;
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let dark=m.settings_action(SettingsCommand::Theme(Theme::Dark)).ok_or_else(||invalid("theme"))?;
        assert!(m.dispatch(dark));
        assert_eq!(m.preferences().theme,Theme::Dark);
        assert!(!m.dispatch(dark));
        let spanish=m.settings_action(SettingsCommand::Locale(Locale::Es)).ok_or_else(||invalid("locale"))?;
        assert!(m.dispatch(spanish));
        assert!(m.display.rows[0].text.contains("Oscuro"));
        let layout=m.settings_action(SettingsCommand::Layout(LayoutCommand::ToggleContext)).ok_or_else(||invalid("layout"))?;
        assert!(m.dispatch(layout));
        assert!(!m.layout.context_visible);
        assert!(m.dispatch(Action::SaveSession));
        let mut restored=Model::new(root)?;
        restored.attach_session(&session)?;
        assert_eq!(restored.display.panel,Panel::Overview);
        assert_eq!(restored.preferences(),m.preferences());
        assert_eq!(restored.layout,m.layout);
        Ok(())
    }

    #[test]
    fn settings_policy_is_read_only_and_windows_are_independent() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        fs::write(temp.path().join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(temp.path().to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let privacy=m.settings_action(SettingsCommand::Section(SettingsSection::Privacy)).ok_or_else(||invalid("section"))?;
        assert!(m.dispatch(privacy));
        assert!(m.settings_action(SettingsCommand::Theme(Theme::Dark)).is_none());
        assert!(m.settings_action(SettingsCommand::Inspect(CatalogEntry::Vercel)).is_none());
        let budget=m.settings_action(SettingsCommand::Inspect(CatalogEntry::ApiBudget)).ok_or_else(||invalid("budget"))?;
        assert!(m.dispatch(budget));
        assert!(m.display.rows.iter().any(|r|r.text.contains("0 EUR")));
        let child=m.fork_window()?;
        assert_eq!(child.display.panel,Panel::Overview);
        assert_eq!(child.settings_section(),SettingsSection::Appearance);
        assert!(child.settings_detail().is_none());
        Ok(())
    }

    #[test]
    fn composer_draft_is_window_local_and_survives_panel_navigation() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.composer_token().is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(|| invalid("composer token"))?;
        assert!(m.compose_key(token,Key::Insert("private draft")));
        assert!(!m.compose_key(token,Key::Insert("stale")));
        let route=m.compose_action(ComposeCommand::Route(Route::Local)).ok_or_else(|| invalid("route"))?;
        assert!(m.dispatch(route));
        let prepare=m.compose_action(ComposeCommand::Prepare).ok_or_else(|| invalid("prepare"))?;
        assert!(m.dispatch(prepare));
        assert!(m.compose_prepared());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.composer_token().is_none());
        assert!(!m.dispatch(prepare));
        let child=m.fork_window()?;
        assert!(!child.composer.has_draft());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.compose_excerpt().contains("private draft"));
        assert!(!m.compose_prepared());
        assert!(!m.dispatch(route));
        assert_eq!(m.display().rows.len(),1);
        assert_eq!(m.display().rows[0].chat.as_ref().map(|c|c.source.as_str()),Some("fixture"));
        Ok(())
    }

    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]
    fn history_targets_park_drafts_and_fence_old_composer_tokens()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        let (_,Some(config))=history_ipc::split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),root.as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        m.service_review.configure_history_ipc(config)?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.display().rows.is_empty());assert!(m.chat_token().is_none());
        assert!(m.chat_copy(0,"fixture").is_none());
        let title=m.history_title_token().ok_or_else(||invalid("title"))?;
        assert!(m.history_title_key(title,Key::Insert("First title")));
        assert!(!m.history_title_key(title,Key::Insert("stale")));
        let title=m.history_title_token().ok_or_else(||invalid("title"))?;
        assert!(!m.history_title_key(title,Key::Paste("bad\nline")));
        assert!(!m.history_title_key(title,Key::Paste(&"x".repeat(257))));
        assert!(!m.history_title_key(title,Key::Enter));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("first")));
        let route=m.compose_action(ComposeCommand::Route(Route::Local)).ok_or_else(||invalid("route"))?;
        assert!(m.dispatch(route));
        let old=m.composer_token().ok_or_else(||invalid("composer"))?;
        let tabs=m.history_tabs();assert_eq!(tabs.len(),2);assert!(tabs[0].active&&tabs[0].draft);assert!(tabs[0].select.is_none());
        let next=tabs[1].select.ok_or_else(||invalid("next"))?;
        assert!(m.dispatch(next));assert_eq!(m.composer.body_text(),"");
        assert_eq!(m.history_title.body_text(),"");
        assert!(!m.history_title_key(title,Key::Insert("stale")));
        let tabs=m.history_tabs();assert!(tabs[1].active&&!tabs[1].draft);assert!(tabs[0].draft);
        assert!(!m.compose_key(old,Key::Insert("stale")));
        assert!(m.any_composer_draft());assert!(!m.request_window_close());
        let close=m.close_confirm_action().ok_or_else(||invalid("close"))?;
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("second")));
        assert_ne!(m.close_confirm_action(),Some(close));
        let previous=m.service_review.action(Panel::Chat,ServiceReviewCommand::HistoryChatPrevious).ok_or_else(||invalid("previous"))?;
        assert!(m.dispatch(previous));assert_eq!(m.composer.body_text(),"first");assert_eq!(m.composer.route(),Route::Local);
        assert_eq!(m.history_title.body_text(),"First title");
        assert!(!m.dispatch(next));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Undo));assert_eq!(m.composer.body_text(),"");
        let next=m.service_review.action(Panel::Chat,ServiceReviewCommand::HistoryChatNext).ok_or_else(||invalid("next"))?;
        assert!(m.dispatch(next));assert_eq!(m.composer.body_text(),"second");
        let child=m.fork_window()?;assert!(!child.any_composer_draft());Ok(())
    }

    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]
    fn observed_catalog_preserves_drafts_and_rejects_removing_parked_draft()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        let (_,Some(config))=history_ipc::split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),root.as_os_str().to_owned(),"a,b".into()])?else{panic!("config")};
        m.configure_history_with_drafts(config)?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("draft a")));
        let switch=m.history_tabs()[1].select.ok_or_else(||invalid("tab b"))?;
        assert!(m.dispatch(switch));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("draft b")));
        m.service_review.test_history_catalog("c,b")?;
        assert!(!m.history_catalog_adoptable());
        assert_eq!(m.history_tabs().len(),2);
        m.service_review.test_history_catalog("c,b,a")?;
        assert!(m.history_catalog_adoptable());
        let adopt=m.service_review.action(Panel::Chat,ServiceReviewCommand::HistoryIpcAdoptGrants).ok_or_else(||invalid("adopt"))?;
        assert!(m.dispatch(adopt));assert!(!m.dispatch(adopt));
        let tabs=m.history_tabs();assert_eq!(tabs.len(),3);
        assert!(tabs[1].active&&tabs[1].draft&&tabs[2].draft);
        assert_eq!(m.composer.body_text(),"draft b");
        let select=tabs[2].select.ok_or_else(||invalid("select a"))?;
        assert!(m.dispatch(select));assert_eq!(m.composer.body_text(),"draft a");
        m.service_review.test_history_catalog("a,b")?;
        let adopt=m.service_review.action(Panel::Chat,ServiceReviewCommand::HistoryIpcAdoptGrants).ok_or_else(||invalid("remove empty c"))?;
        assert!(m.dispatch(adopt));assert_eq!(m.history_tabs().len(),2);
        assert_eq!(m.composer.body_text(),"draft a");Ok(())
    }

    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]
    fn live_history_composer_does_not_depend_on_fixture_chat_index()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        // No messages.jsonl: the live history path must never require it.
        let mut m=Model::new(root.to_path_buf())?;
        let (_,Some(config))=history_ipc::split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),root.as_os_str().to_owned(),"a".into()])?else{panic!("config")};
        m.service_review.configure_history_ipc(config)?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.display().error.is_none());assert!(m.display().rows.is_empty());
        assert!(m.chat_token().is_none());assert!(m.chat_copy(0,"fixture").is_none());
        assert!(m.chat_edge_action(true).is_none());
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("independent")));
        assert!(m.dispatch(Action::Select(Panel::Settings)));assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(!m.compose_key(token,Key::Insert("stale")));
        assert_eq!(m.composer.body_text(),"independent");
        assert!(m.display().rows.is_empty());Ok(())
    }

    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]
    fn explicit_checkpoint_restores_text_by_chat_and_acknowledged_revision()->io::Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let temp=tempfile::tempdir()?;let daemon=tempfile::tempdir()?;let journal=tempfile::tempdir()?;
        for dir in [daemon.path(),journal.path()]{fs::set_permissions(dir,fs::Permissions::from_mode(0o700))?;}
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let args=||vec![root.as_os_str().to_owned(),"--history-ipc".into(),daemon.path().as_os_str().to_owned(),"a,b".into(),
            "--durable-outbox".into(),journal.path().as_os_str().to_owned()];
        {
            let mut m=model_from_startup_args(args())?;
            assert!(m.dispatch(Action::Select(Panel::Chat)));
            let token=m.composer_token().ok_or_else(||invalid("composer"))?;
            assert!(m.compose_key(token,Key::Insert("first")));
            m.service_review.restore_history_saved_revision(m.chat_generation,Some(m.composer.revision()));
            let title=m.history_title_token().ok_or_else(||invalid("title"))?;
            assert!(m.history_title_key(title,Key::Insert("One")));
            let next=m.history_tabs()[1].select.ok_or_else(||invalid("next"))?;assert!(m.dispatch(next));
            let token=m.composer_token().ok_or_else(||invalid("composer"))?;
            assert!(m.compose_key(token,Key::Insert("second")));
            let action=m.diagnostic_controls().into_iter().find(|c|c.id=="history-draft-checkpoint").and_then(|c|c.action).ok_or_else(||invalid("checkpoint"))?;
            assert!(m.dispatch(action));assert_eq!(m.history_checkpoint_status,Some((false,true)));
        }
        let mut m=model_from_startup_args(args())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));assert_eq!(m.composer.body_text(),"first");
        assert_eq!(m.history_title.body_text(),"One");
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.service_review.action(Panel::Chat,ServiceReviewCommand::HistoryIpcStage(token)).is_none());
        let next=m.history_tabs()[1].select.ok_or_else(||invalid("next"))?;assert!(m.dispatch(next));
        assert_eq!(m.composer.body_text(),"second");
        let action=m.diagnostic_controls().into_iter().find(|c|c.id=="history-draft-remove").and_then(|c|c.action).ok_or_else(||invalid("remove"))?;
        assert!(m.dispatch(action));assert_eq!(m.history_checkpoint_status,Some((true,true)));
        assert_eq!(m.composer.body_text(),"second");drop(m);
        let m=model_from_startup_args(args())?;assert!(!m.any_composer_draft());Ok(())
    }

    #[cfg(all(target_os="linux",feature="history-ipc"))]
    #[test]
    fn encrypted_checkpoint_native_controls_restore_exact_drafts_and_reject_wrong_key()->io::Result<()>{
        use std::{io::Write,os::unix::fs::{PermissionsExt,OpenOptionsExt}};
        let temp=tempfile::tempdir()?;let daemon=tempfile::tempdir()?;let journal=tempfile::tempdir()?;let keys=tempfile::tempdir()?;
        for dir in [daemon.path(),journal.path(),keys.path()]{fs::set_permissions(dir,fs::Permissions::from_mode(0o700))?;}
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let key=keys.path().join("key");let wrong=keys.path().join("wrong");
        for (path,value) in [(&key,1u8),(&wrong,2u8)]{
            let mut f=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
            f.write_all(&[value;32])?;f.sync_all()?;
        }
        let args=|grants:&str,path:&std::path::Path|vec![root.as_os_str().to_owned(),"--history-ipc".into(),daemon.path().as_os_str().to_owned(),grants.into(),
            "--encrypted-outbox".into(),journal.path().as_os_str().to_owned(),path.as_os_str().to_owned()];
        {
            let mut m=model_from_startup_args(args("a,b",&key))?;
            assert!(m.dispatch(Action::Select(Panel::Chat)));
            let token=m.composer_token().ok_or_else(||invalid("composer"))?;
            assert!(m.compose_key(token,Key::Insert("first")));
            let title=m.history_title_token().ok_or_else(||invalid("title"))?;
            assert!(m.history_title_key(title,Key::Insert("One")));
            let next=m.history_tabs()[1].select.ok_or_else(||invalid("next"))?;assert!(m.dispatch(next));
            let token=m.composer_token().ok_or_else(||invalid("composer"))?;
            assert!(m.compose_key(token,Key::Insert("second")));
            let control=m.diagnostic_controls().into_iter().find(|c|c.id=="history-draft-checkpoint").ok_or_else(||invalid("checkpoint"))?;
            assert_eq!(control.label,Text::HistoryDraftCheckpointEncrypted);
            assert!(m.dispatch(control.action.ok_or_else(||invalid("action"))?));
            assert_eq!(m.history_checkpoint_status,Some((false,true)));
        }
        assert!(model_from_startup_args(args("a,b",&wrong)).is_err());
        let mut plain=args("a,b",&key);plain.pop();let flag=plain.len()-2;plain[flag]="--durable-outbox".into();
        assert!(model_from_startup_args(plain).is_err());
        assert!(model_from_startup_args(args("a,c",&key)).is_err());
        let mut m=model_from_startup_args(args("b,a",&key))?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));assert_eq!(m.composer.body_text(),"second");
        let next=m.history_tabs()[1].select.ok_or_else(||invalid("next"))?;assert!(m.dispatch(next));
        assert_eq!(m.composer.body_text(),"first");assert_eq!(m.history_title.body_text(),"One");
        let action=m.diagnostic_controls().into_iter().find(|c|c.id=="history-draft-remove").and_then(|c|c.action).ok_or_else(||invalid("remove"))?;
        assert!(m.dispatch(action));assert_eq!(m.history_checkpoint_status,Some((true,true)));
        assert_eq!(m.composer.body_text(),"first");drop(m);
        let m=model_from_startup_args(args("a,b",&key))?;assert!(!m.any_composer_draft());Ok(())
    }

    #[test]
    fn chat_reuse_edit_and_quote_do_not_change_original_history()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let fixture=format!("{}\n{}\n",serde_json::json!({"id":0,"role":"user","text":"old user\r\nline"}),serde_json::json!({"id":1,"role":"assistant","text":"answer"}));
        fs::write(root.join("messages.jsonl"),&fixture)?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("private draft")));
        assert!(m.dispatch(m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("pick"))?));
        assert!(m.dispatch(m.chat_reuse_action(ChatReuseMode::EditUser).ok_or_else(||invalid("review"))?));
        assert_eq!(m.composer.body_text(),"private draft");
        let confirm=m.chat_reuse_confirm_action().ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(confirm));assert!(!m.dispatch(confirm));
        assert_eq!(m.composer.body_text(),"old user\nline");
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert_eq!(m.review_copy(ReviewCopy::Draft(token)).as_deref(),Some("old user\nline"));
        assert!(m.dispatch(m.compose_action(ComposeCommand::Undo).ok_or_else(||invalid("undo"))?));
        assert!(m.compose_copy(token).is_none());
        assert_eq!(m.composer.body_text(),"private draft");
        assert!(m.dispatch(m.chat_pick(1).and_then(|c|c.action).ok_or_else(||invalid("pick"))?));
        assert!(m.chat_reuse_action(ChatReuseMode::EditUser).is_none());
        assert!(m.dispatch(m.chat_reuse_action(ChatReuseMode::QuoteSelection).ok_or_else(||invalid("review"))?));
        assert!(m.dispatch(m.chat_reuse_confirm_action().ok_or_else(||invalid("confirm"))?));
        assert_eq!(m.composer.body_text(),"private draft\n\n> [user #0]\n> old user\n> line\n\n> [assistant #1]\n> answer\n");
        assert_eq!(fs::read_to_string(root.join("messages.jsonl"))?,fixture);
        assert_eq!(m.display.rows[0].chat.as_ref().map(|m|m.source.as_str()),Some("old user\r\nline"));
        assert_eq!(m.display.rows.len(),2);
        Ok(())
    }

    #[test]
    fn chat_reuse_reviews_revoked_by_cancel_draft_selection_and_refresh()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.dispatch(m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("pick"))?));
        let review=m.chat_reuse_action(ChatReuseMode::EditUser).ok_or_else(||invalid("review"))?;
        assert!(m.dispatch(review));
        let confirm=m.chat_reuse_confirm_action().ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(m.chat_reuse_cancel_action().ok_or_else(||invalid("cancel"))?));
        assert!(!m.dispatch(confirm));assert!(!m.dispatch(review));
        assert!(m.dispatch(m.chat_reuse_action(ChatReuseMode::EditUser).ok_or_else(||invalid("review"))?));
        let confirm=m.chat_reuse_confirm_action().ok_or_else(||invalid("confirm"))?;
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("new")));
        assert!(!m.dispatch(confirm));
        assert!(m.dispatch(m.chat_reuse_action(ChatReuseMode::EditUser).ok_or_else(||invalid("review"))?));
        let confirm=m.chat_reuse_confirm_action().ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("deselect"))?));
        assert!(!m.dispatch(confirm));
        assert!(m.dispatch(m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("pick"))?));
        assert!(m.dispatch(m.chat_reuse_action(ChatReuseMode::EditUser).ok_or_else(||invalid("review"))?));
        let confirm=m.chat_reuse_confirm_action().ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(confirm));
        assert_eq!(m.composer.body_text(),"new");
        Ok(())
    }

    #[test]
    fn chat_reuse_rejects_assistant_edit_and_over_budget_quotes()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let body="x".repeat(MAX_DRAFT_BYTES);
        fs::write(root.join("messages.jsonl"),format!("{}\n",serde_json::json!({"id":0,"role":"assistant","text":body})))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.dispatch(m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("pick"))?));
        assert!(m.chat_reuse_action(ChatReuseMode::EditUser).is_none());
        assert!(m.chat_reuse_action(ChatReuseMode::QuoteSelection).is_none());
        assert!(m.composer.body_text().is_empty());
        Ok(())
    }

    #[test]
    fn composer_checkpoint_never_serializes_draft() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixture");
        let session=temp.path().join("session");
        fs::create_dir(&root)?;
        fs::create_dir(&session)?;
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"")?;
        let mut m=Model::new(root)?;
        m.attach_session(&session)?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(|| invalid("composer token"))?;
        assert!(m.compose_key(token,Key::Insert("not persisted")));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status(),m.text(Text::ComposeSessionBlocked));
        assert_eq!(fs::read_dir(session)?.count(),0);
        Ok(())
    }

    #[test]
    fn chat_background_search_replaces_running_query_without_hiding_page() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        use std::io::Write;
        for i in 0..201 {
            let text = if i == 200 { "new" } else { "old" };
            writeln!(file,r#"{{"id":{i},"role":"user","text":"{text}"}}"#)?;
        }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        finish_fixture_read(&mut m)?;
        let token = m.chat_token().ok_or_else(|| invalid("token"))?;
        let rows = Arc::clone(&m.display().rows);
        assert!(m.chat_key(token,Key::Insert("old")));
        assert!(m.chat_key(token,Key::Enter));
        let stale = m.take_read().ok_or_else(|| invalid("search"))?;
        assert_eq!(m.chat_review_status(),m.text(Text::HistorySearching));
        assert!(Arc::ptr_eq(&rows,&m.display().rows));
        assert_eq!(m.chat_token(),Some(token));
        assert!(m.chat_key(token,Key::Escape));
        assert!(m.chat_key(token,Key::Insert("new")));
        assert!(m.chat_key(token,Key::Enter));
        assert!(m.take_read().is_none());
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert!(m.display().loading);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start,200);
        assert_eq!(m.chat_match_marker(200),"▸ ");
        assert!(!m.read_ready());
        Ok(())
    }

    #[test]
    fn chat_background_scope_page_refresh_and_worker_failure_are_isolated() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        use std::io::Write;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..101 { writeln!(file,r#"{{"id":{i},"role":"assistant","text":"hello"}}"#)?; }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        finish_fixture_read(&mut m)?;
        let token = m.chat_token().ok_or_else(|| invalid("token"))?;
        assert!(m.chat_key(token,Key::Insert("hello")));
        assert!(m.chat_key(token,Key::Enter));
        let work = m.take_read().ok_or_else(|| invalid("worker"))?;
        let scope = m.chat_review_action(ChatCommand::Scope(ChatScope::Assistant)).ok_or_else(|| invalid("scope"))?;
        assert!(m.dispatch(scope));
        assert!(!m.complete_read(work.run()));
        assert!(m.chat_key(token,Key::Enter));
        let work = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.read_start_failed(work.generation()));
        drop(work);
        assert_eq!(m.chat_review_status(),m.text(Text::ChatSearchFailed));
        assert!(m.display().error.is_none());
        assert_eq!(m.chat_token(),Some(token));
        assert!(m.chat_key(token,Key::Enter));
        let stale = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.dispatch(Action::Next));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start,100);
        assert!(m.chat_review_status().is_empty());
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_draft().is_empty());
        Ok(())
    }

    #[test]
    fn terminal_background_search_keeps_selection_until_page_changes_and_rejects_old_recording() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),format!("{}needle\nneedle", "line\n".repeat(100)))?;
        fs::write(root.join("terminal-build.ansi"),"build\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        let row = m.presentation_display().rows[0].action.ok_or_else(|| invalid("row"))?;
        assert!(m.dispatch(row));
        let copy = m.terminal_copy_token(true).ok_or_else(|| invalid("copy"))?;
        m.terminal_find(token,"needle").map_err(|_| invalid("search"))?;
        assert_eq!(m.terminal_search_status(),m.text(Text::HistorySearching));
        assert_eq!(m.terminal_copy(copy).as_deref(),Some("line\n"));
        assert!(!m.display().loading);
        finish_fixture_read(&mut m)?;
        assert!(m.display().loading);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start,100);
        assert_eq!(m.terminal_focus_row(),Some(0));
        assert!(m.terminal_copy(copy).is_none());
        let next = m.terminal_step(true).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.terminal_focus_row(),Some(1));
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        m.terminal_find(token,"needle").map_err(|_| invalid("search"))?;
        let stale = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Build)));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert!(m.terminal_search_status().is_empty());
        assert!(m.display().rows[0].text.contains("build"));
        Ok(())
    }

    #[test]
    fn terminal_background_cancel_and_start_failure_preserve_visible_recording() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"first\nsecond\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        m.terminal_find(token,"first").map_err(|_| invalid("search"))?;
        let stale = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.terminal_key(token,Key::Backspace));
        assert!(!m.complete_read(stale.run()));
        assert!(m.terminal_search_status().is_empty());
        assert!(m.terminal_step(true).is_none());
        m.terminal_find(token,"second").map_err(|_| invalid("search"))?;
        let job = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.read_start_failed(job.generation()));
        drop(job);
        assert_eq!(m.terminal_search_status(),m.text(Text::ChatSearchFailed));
        assert_eq!(m.terminal_token(),Some(token));
        assert!(m.display().error.is_none());
        assert!(m.terminal_key(token,Key::Escape));
        assert!(m.terminal_search_status().is_empty());
        Ok(())
    }

    #[test]
    fn chat_review_crosses_pages_and_rejects_stale_actions() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..201 {
            let text = if i==0 || i==200 { "needle" } else { "other" };
            writeln!(file,r#"{{"id":{i},"role":"user","text":"{text}"}}"#)?;
        }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token = m.chat_token().ok_or_else(|| invalid("chat token"))?;
        assert!(m.chat_key(token,Key::Insert("needle")));
        assert!(m.chat_key(token,Key::Enter));
        assert_eq!(m.chat_focus_row(),Some(0));
        let next = m.chat_review_step(true).ok_or_else(|| invalid("next result"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.display.start,200);
        assert_eq!(m.chat_match_marker(200),"▸ ");
        assert!(!m.dispatch(next));
        assert!(!m.chat_key(token,Key::Escape));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.chat_review.is_none());
        assert!(!m.dispatch(next));
        Ok(())
    }

    #[test]
    fn chat_review_scope_and_draft_invalidate_results() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"), "{\"id\":0,\"role\":\"assistant\",\"text\":\"yes\"}\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token = m.chat_token().ok_or_else(|| invalid("chat token"))?;
        let scope = m.chat_review_action(ChatCommand::Scope(ChatScope::Assistant)).ok_or_else(|| invalid("scope"))?;
        assert!(m.dispatch(scope));
        assert!(!m.dispatch(scope));
        assert!(m.chat_key(token,Key::Enter));
        assert_eq!(m.chat_match_marker(0),"▸ ");
        assert!(!m.chat_key(token,Key::Paste("\n")));
        assert!(m.chat_key(token,Key::Insert("no")));
        assert_eq!(m.chat_match_marker(0),"");
        assert!(m.chat_key(token,Key::Enter));
        assert_eq!(m.chat_focus_row(),None);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert_eq!(m.chat_scope(),ChatScope::All);
        assert!(m.chat_draft().is_empty());
        Ok(())
    }

    #[test]
    fn chat_mode_edges_refresh_and_hidden_index() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..201 { writeln!(file, "{{\"id\":{i},\"role\":\"assistant\",\"text\":\"**fixture**\"}}")?; }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        assert!(!m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let edge = m.chat_edge_action(true).ok_or_else(|| invalid("missing last page"))?;
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert_eq!(m.display().start, 0);
        assert!(m.dispatch(edge));
        assert_eq!(m.display().start, 200);
        assert!(!m.dispatch(edge));
        assert!(m.chat_edge_action(true).is_none());
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(edge)); // previous generation
        assert_eq!(m.chat_mode(), ChatMode::Source);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.chat.is_none());
        assert!(m.chat_edge_action(true).is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert_eq!(m.chat_mode(), ChatMode::Source);
        Ok(())
    }

    #[test]
    fn chat_selection_exports_exact_bodies_in_physical_order_and_guards_revision()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let original=["**á**\r\nline","日本語","quote \" test"];
        let mut file=File::create(root.join("messages.jsonl"))?;
        use std::io::Write;
        for (i,body) in original.iter().enumerate(){
            writeln!(file,"{}",serde_json::json!({"id":i,"role":if i==1{"assistant"}else{"user"},"text":body}))?;
        }
        drop(file);
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let row=m.chat_pick(2).and_then(|c|c.action).ok_or_else(||invalid("pick"))?;
        assert!(m.dispatch(row));
        assert!(!m.dispatch(row));
        let old=m.chat_selection_copy_token().ok_or_else(||invalid("copy"))?;
        let row=m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("pick"))?;
        assert!(m.dispatch(row));
        assert!(m.chat_copy_selected(old).is_none());
        let token=m.chat_selection_copy_token().ok_or_else(||invalid("copy"))?;
        let payload=m.review_copy(ReviewCopy::Chat(token)).ok_or_else(||invalid("payload"))?;
        let items=payload.lines().map(serde_json::from_str::<serde_json::Value>).collect::<Result<Vec<_>,_>>()
            .map_err(|_|invalid("jsonl"))?;
        assert_eq!(items.len(),2);
        assert_eq!(items[0]["id"].as_u64(),Some(0));
        assert_eq!(items[0]["text"].as_str(),Some(original[0]));
        assert_eq!(items[1]["id"].as_u64(),Some(2));
        assert_eq!(items[1]["text"].as_str(),Some(original[2]));
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert_eq!(m.chat_copy_selected(token).as_deref(),Some(payload.as_str()));
        let clear=m.chat_selection_action(ChatSelectionCommand::Clear).ok_or_else(||invalid("clear"))?;
        assert!(m.dispatch(clear));
        assert!(m.chat_copy_selected(token).is_none());
        assert!(!m.dispatch(clear));
        assert!(m.review_copy_controls().is_empty());
        Ok(())
    }

    #[test]
    fn chat_select_page_clears_on_navigation_refresh_and_not_search_draft()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut file=File::create(root.join("messages.jsonl"))?;
        use std::io::Write;
        for i in 0..101{writeln!(file,r#"{{"id":{i},"role":"assistant","text":"fixture"}}"#)?;}
        drop(file);
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        finish_fixture_read(&mut m)?;
        let select=m.chat_selection_action(ChatSelectionCommand::SelectPage).ok_or_else(||invalid("select"))?;
        assert!(m.dispatch(select));
        assert!(m.chat_selection_action(ChatSelectionCommand::SelectPage).is_none());
        assert_eq!(m.chat_selection.count(),100);
        let copy=m.chat_selection_copy_token().ok_or_else(||invalid("copy"))?;
        assert_eq!(m.chat_copy_selected(copy).ok_or_else(||invalid("payload"))?.lines().count(),100);
        let token=m.chat_token().ok_or_else(||invalid("token"))?;
        assert!(m.chat_key(token,Key::Insert("fixture")));
        assert!(m.chat_copy_selected(copy).is_some());
        assert!(m.chat_key(token,Key::Enter));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_copy_selected(copy).is_some());
        assert!(m.chat_key(token,Key::Escape));
        assert!(m.chat_copy_selected(copy).is_some());
        assert!(m.dispatch(Action::Next));
        assert!(m.chat_selection_copy_token().is_none());
        finish_fixture_read(&mut m)?;
        assert!(m.chat_pick(0).is_none());
        assert!(!m.dispatch(select));
        let select=m.chat_selection_action(ChatSelectionCommand::SelectPage).ok_or_else(||invalid("select"))?;
        assert!(m.dispatch(select));
        assert_eq!(m.chat_selection.count(),1);
        assert!(m.dispatch(Action::Previous));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_copy_selected(copy).is_none());
        assert!(m.chat_selection_copy_token().is_none());
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_selection_copy_token().is_none());
        Ok(())
    }

    #[test]
    fn chat_code_copy_is_literal_bounded_to_visible_rendered_block_and_generation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let body="before\r\n~~~rust\r\n  let x = **raw**;\r\n\r\n~~~\r\nafter";
        fs::write(root.join("messages.jsonl"),format!("{}\n",serde_json::json!({"id":0,"role":"assistant","text":body})))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.chat_code_token(0,0).is_none());
        assert!(m.chat_code_token(0,2).is_none());
        assert!(m.chat_code_token(1,1).is_none());
        let token=m.chat_code_token(0,1).ok_or_else(||invalid("code"))?;
        assert_eq!(m.review_copy(ReviewCopy::ChatCode(token)).as_deref(),Some("  let x = **raw**;\n"));
        assert_eq!(m.chat_copy_at(token.page,0,body).as_deref(),Some(body));
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert!(m.chat_copy_code(token).is_none());
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Rendered)));
        assert_eq!(m.chat_copy_code(token).as_deref(),Some("  let x = **raw**;\n"));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.chat_copy_code(token).is_none());
        let next=m.chat_code_token(0,1).ok_or_else(||invalid("new code"))?;
        assert_ne!(token,next);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.chat_copy_code(next).is_none());
        Ok(())
    }

    #[test]
    fn chat_copy_is_visible_exact_and_independent_of_render_mode() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..101 {
            writeln!(file, "{{\"id\":{i},\"role\":\"assistant\",\"text\":\"**á**\\r\\nline\"}}")?;
        }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        let source = "**á**\r\nline";
        assert!(m.chat_copy(0, source).is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert_eq!(m.chat_copy(0, source).as_deref(), Some(source));
        assert!(m.chat_copy(0, "wrong").is_none());
        assert!(m.chat_copy(100, source).is_none());
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert_eq!(m.chat_copy(0, source).as_deref(), Some(source));
        assert!(m.dispatch(Action::Next));
        assert!(m.chat_copy(0, source).is_none());
        assert_eq!(m.chat_copy(100, source).as_deref(), Some(source));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.chat_copy(100, source).is_none());
        Ok(())
    }

    #[test]
    fn chat_refresh_recovers_from_changed_file_and_rejects_bad_messages() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let path = root.join("messages.jsonl");
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(&path)?;
        for i in 0..101 { writeln!(file, "{{\"id\":{i},\"role\":\"user\",\"text\":\"ok\"}}")?; }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        fs::OpenOptions::new().append(true).open(&path)?.write_all(b"bad\n")?;
        assert!(m.dispatch(Action::Next));
        assert!(m.display().error.is_some());
        assert!(m.display().rows.is_empty());
        assert!(m.dispatch(Action::Refresh));
        assert_eq!(m.display().rows.len(), PAGE_SIZE);
        assert!(m.dispatch(Action::Next));
        assert!(m.display().error.is_some());
        assert!(m.display().rows.is_empty());
        assert!(message_row(0, r#"{"id":0,"role":"user","text":"\u0000"}"#.into()).is_err());
        Ok(())
    }

    #[test]
    fn lazy_navigation_clears_failed_panel_and_recovers() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        assert!(Model::new(root.to_path_buf()).is_err());
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut model = Model::new(root.to_path_buf())?;
        assert_eq!(model.display().panel, Panel::Overview);
        assert!(!model.dispatch(Action::Next));
        fs::write(root.join("changes.diff"), format!("--- a/x\n+++ b/x\n@@ -1,49 +1,49 @@\n{}{}", "-old\n".repeat(49), "+new\n".repeat(49)))?;
        assert!(model.dispatch(Action::Select(Panel::Changes)));
        assert_eq!(model.display().rows.len(), 100);
        assert!(model.dispatch(Action::Next));
        assert_eq!(model.display().rows.len(), 1);
        assert!(!model.dispatch(Action::Next));
        assert!(model.dispatch(Action::Previous));
        assert_eq!(model.display().start, 0);
        assert!(model.dispatch(Action::Select(Panel::Chat)));
        assert!(model.display().error.is_some());
        assert!(model.display().rows.is_empty());
        fs::write(root.join("messages.jsonl"), r#"{"id":0,"role":"assistant","text":"fixture"}"#)?;
        assert!(model.dispatch(Action::Refresh));
        assert_eq!(model.display().rows.len(), 1);
        assert!(model.display().error.is_none());
        Ok(())
    }

    fn fixture_tree(root: &Path) -> io::Result<()> {
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        for folder in 0..FOLDER_COUNT {
            fs::create_dir_all(root.join(format!("tree/dir-{folder:03}")))?;
        }
        Ok(())
    }

    #[test]
    fn explorer_search_open_return_and_reveal_preserve_dirty_buffer()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let first=m.tabs()[0].id;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let token=m.explorer_token().ok_or_else(||invalid("token"))?;
        assert!(m.explorer_key(token,Key::Insert("dir-000 file-000")));
        assert!(m.explorer_key(token,Key::Enter));
        assert!(!m.explorer_key(token,Key::Escape));
        assert_eq!(m.display.rows.len(),1);
        let open=m.display.rows[0].action.ok_or_else(||invalid("open"))?;
        assert!(m.dispatch(open));
        assert_eq!(m.tabs()[0].id,first);
        assert!(m.tabs()[0].dirty);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert_eq!(m.display.rows[0].action,Some(open));
        assert!(m.dispatch(open));
        let reveal=m.reveal_source_action().ok_or_else(||invalid("reveal"))?;
        assert!(m.dispatch(reveal));
        assert!(m.explorer_plan.is_none());
        assert!(!m.dispatch(open));
        assert!(m.display.rows.iter().any(|r|r.action==Some(Action::OpenFile{folder:0,file:0})));
        assert!(m.dispatch(Action::OpenFile{folder:0,file:0}));
        assert!(m.tabs()[0].dirty);
        assert!(m.display.rows.iter().any(|r|r.text.contains("UI spike edit")));
        Ok(())
    }

    #[test]
    fn explorer_background_replaces_filter_and_query_and_retains_tree_offset()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-001.rs"),"fixture")?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        finish_fixture_read(&mut m)?;
        let token=m.explorer_token().ok_or_else(||invalid("token"))?;
        assert!(m.explorer_key(token,Key::Insert("dir-000 file-001")));
        assert!(m.explorer_key(token,Key::Enter));
        let stale=m.take_read().ok_or_else(||invalid("read"))?;
        let filter=m.explorer_filter_action(ExplorerFilter::Folders).ok_or_else(||invalid("filter"))?;
        assert!(m.dispatch(filter));
        assert!(!m.dispatch(filter));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert!(m.display.rows.is_empty() && m.display.error.is_none());
        let filter=m.explorer_filter_action(ExplorerFilter::Files).ok_or_else(||invalid("files"))?;
        assert!(m.dispatch(filter));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display.rows.len(),1);
        let clear=m.explorer_clear_action().ok_or_else(||invalid("clear"))?;
        assert!(m.dispatch(clear));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display.rows.len(),FOLDER_COUNT);
        assert_eq!(m.explorer_start,0);
        assert!(!m.dispatch(clear));
        Ok(())
    }

    #[test]
    fn content_search_opens_exact_dirty_buffer_match_and_preserves_original()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("source"))?;
        let original=m.document_copy(token,true).ok_or_else(||invalid("original"))?;
        m.replace_editor_text(token.tab,token.revision,0..0,"é specialneedle\r\n").map_err(|_|invalid("edit"))?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(m.explorer_filter_action(ExplorerFilter::Content).ok_or_else(||invalid("content"))?));
        let token=m.explorer_token().ok_or_else(||invalid("explorer"))?;
        assert!(m.explorer_key(token,Key::Insert("specialneedle")));
        assert!(m.explorer_key(token,Key::Enter));
        assert_eq!(m.display.rows.len(),1);
        let open=m.display.rows[0].action.ok_or_else(||invalid("hit"))?;
        assert!(m.dispatch(open));
        let token=m.source_token().ok_or_else(||invalid("source"))?;
        assert_eq!(m.selected_text(token).as_deref(),Some("specialneedle"));
        assert_eq!(m.document_copy(token,true).as_deref(),Some(original.as_str()));
        assert!(m.tabs()[0].dirty);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(open));
        Ok(())
    }

    #[test]
    fn content_search_latest_worker_and_stale_disk_hit_do_not_select_wrong_text()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fixture_tree(root)?;
        let path=root.join("tree/dir-000/file-001.rs");
        fs::write(&path,"old needle\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        finish_fixture_read(&mut m)?;
        let token=m.explorer_token().ok_or_else(||invalid("token"))?;
        assert!(m.explorer_key(token,Key::Insert("needle")));
        assert!(m.dispatch(m.explorer_filter_action(ExplorerFilter::Content).ok_or_else(||invalid("filter"))?));
        let stale=m.take_read().ok_or_else(||invalid("worker"))?;
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        let action=m.display.rows[0].action.ok_or_else(||invalid("hit"))?;
        fs::write(path,"different text\n")?;
        assert!(m.dispatch(action));
        finish_fixture_read(&mut m)?;
        let token=m.source_token().ok_or_else(||invalid("source"))?;
        assert!(m.selected_text(token).is_none());
        assert!(m.editor_notice().contains("Stale"));
        Ok(())
    }

    #[test]
    fn explorer_does_not_read_collapsed_children_and_checks_visible_files() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        let mut expanded = [false; FOLDER_COUNT];
        let (rows, more) = explorer_page(root, &expanded, 0)?;
        assert_eq!(rows.len(), 100);
        assert!(!more);
        assert_eq!(rows[99].action, Some(Action::ToggleFolder(99)));
        expanded[99] = true;
        assert!(explorer_page(root, &expanded, 100).is_err());
        let folder = root.join("tree/dir-099");
        for index in 0..FILES_PER_FOLDER {
            fs::write(folder.join(format!("file-{index:03}.rs")), "fixture")?;
        }
        let (rows, more) = explorer_page(root, &expanded, 100)?;
        assert_eq!(rows.len(), 100);
        assert!(!more);
        assert_eq!(rows[99].action, Some(Action::OpenFile { folder: 99, file: 99 }));
        fs::remove_file(folder.join("file-099.rs"))?;
        assert!(explorer_page(root, &expanded, 100).is_err());
        Ok(())
    }

    #[test]
    fn folder_expansion_and_file_preview_keep_explorer_position() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "const VALUE: u8 = 1;\n")?;
        }
        fs::write(root.join("large.rs"), "large source\n")?;
        let mut model = Model::new(root.to_path_buf())?;
        assert!(model.dispatch(Action::Select(Panel::Explorer)));
        assert!(!model.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.dispatch(Action::ToggleFolder(0)));
        assert!(model.display().can_next());
        assert_eq!(model.display().rows[1].action, Some(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.dispatch(Action::Next));
        assert_eq!(model.display().start, 100);
        assert!(!model.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.dispatch(Action::OpenFile { folder: 0, file: 99 }));
        assert_eq!(model.display().heading(), "Source · dir-000/file-099.rs");
        assert!(model.display().rows[0].text.contains("const VALUE"));
        assert!(model.can_open_large_source());
        assert!(model.dispatch(Action::OpenLargeSource));
        assert_eq!(model.display().heading(), "Source · large.rs");
        assert!(model.dispatch(Action::Select(Panel::Explorer)));
        assert_eq!(model.display().start, 100);
        assert!(model.dispatch(Action::Previous));
        assert!(model.dispatch(Action::ToggleFolder(0)));
        assert!(!model.display().can_next());
        Ok(())
    }

    fn split_fixture() -> io::Result<(tempfile::TempDir, Model)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), format!("fixture {file}\n").repeat(202))?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        Ok((temp, model))
    }
    fn split_cmd(model: &mut Model, command: SplitCommand) -> io::Result<bool> {
        let action = model.split_action(command).ok_or_else(|| invalid("split action unavailable"))?;
        Ok(model.dispatch(action))
    }

    #[test]
    fn split_uses_same_buffer_with_independent_pages_and_swap() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert_eq!(model.tabs().len(), 1);
        assert!(split_cmd(&mut model, SplitCommand::Next)?);
        assert_eq!(model.display().start, 0);
        assert_eq!(model.split_display().map(|p| p.start), Some(100));
        assert!(split_cmd(&mut model, SplitCommand::Swap)?);
        assert_eq!(model.display().start, 100);
        assert_eq!(model.split_display().map(|p| p.start), Some(0));
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        assert_eq!(model.split_axis(), Some(SplitAxis::Stacked));
        assert_eq!(model.split_display().map(|p| p.start), Some(0));
        assert!(model.split_display().is_some_and(|p| p.rows.iter().all(|r| r.action.is_none())));
        Ok(())
    }

    #[test]
    fn split_tracks_revision_and_clamps_after_buffer_shrinks() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        split_cmd(&mut model, SplitCommand::Next)?;
        split_cmd(&mut model, SplitCommand::Next)?;
        let stale = model.split_action(SplitCommand::Previous).ok_or_else(|| invalid("previous"))?;
        let token = model.source_token().ok_or_else(|| invalid("token"))?;
        let length = "fixture 0\n".repeat(202).len();
        model.replace_editor_text(token.tab, token.revision, 0..length, "short\n")
            .map_err(|_| invalid("edit"))?;
        assert_eq!(model.split_display().map(|p| p.start), Some(0));
        assert!(model.split_display().is_some_and(|p| p.rows[0].text.contains("short")));
        assert!(!model.dispatch(stale));
        assert_eq!(model.tabs().len(), 1);
        Ok(())
    }

    #[test]
    fn split_retains_other_tab_and_releases_when_closed() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        let first = model.source_token().ok_or_else(|| invalid("token"))?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        model.dispatch(Action::Select(Panel::Explorer));
        assert!(model.split_display().is_none());
        assert!(model.dispatch(Action::OpenFile { folder: 0, file: 1 }));
        assert!(model.display().heading().contains("file-001"));
        assert!(model.split_display().is_some_and(|p| p.heading().contains("file-000")));
        assert!(split_cmd(&mut model, SplitCommand::Swap)?);
        assert!(model.display().heading().contains("file-000"));
        assert!(model.split_display().is_some_and(|p| p.heading().contains("file-001")));
        assert!(split_cmd(&mut model, SplitCommand::PinActive)?);
        assert!(model.split_display().is_some_and(|p| p.heading().contains("file-000")));
        assert!(model.dispatch(Action::CloseTab(first.tab)));
        assert!(model.split_display().is_none() && model.split_axis().is_none());
        assert_eq!(model.tabs().len(), 1);
        Ok(())
    }

    #[test]
    fn diff_section_tokens_follow_focused_file_and_hunk_not_presentation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let a="--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -5 +5 @@\n-c\n+d\n";
        let b="--- a/y\n+++ b/y\n@@ -1 +1 @@\n-e\n+f";
        fs::write(root.join("changes.diff"),format!("{a}{b}"))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        let file=m.diff_section_token(false).ok_or_else(||invalid("file"))?;
        let hunk=m.diff_section_token(true).ok_or_else(||invalid("hunk"))?;
        assert_eq!(m.review_copy(ReviewCopy::DiffSection(file)).as_deref(),Some(a));
        assert_eq!(m.diff_copy_section(hunk).as_deref(),Some("@@ -1 +1 @@\n-a\n+b\n"));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert!(m.dispatch(m.diff_context_action(true).ok_or_else(||invalid("fold"))?));
        assert_eq!(m.diff_copy_section(file).as_deref(),Some(a));
        assert!(m.dispatch(m.diff_action(DiffJump::NextHunk).ok_or_else(||invalid("first hunk"))?));
        assert!(m.dispatch(m.diff_action(DiffJump::NextHunk).ok_or_else(||invalid("next hunk"))?));
        assert!(m.diff_copy_section(hunk).is_none());
        let next=m.diff_section_token(true).ok_or_else(||invalid("next hunk"))?;
        assert_eq!(m.diff_copy_section(next).as_deref(),Some("@@ -5 +5 @@\n-c\n+d\n"));
        assert!(m.diff_hunk_status().contains("2/2"));
        assert!(m.dispatch(m.diff_file_step(true).ok_or_else(||invalid("next file"))?));
        assert!(m.diff_copy_section(file).is_none());
        assert!(m.diff_copy_section(next).is_none());
        let other=m.diff_section_token(false).ok_or_else(||invalid("other file"))?;
        assert_eq!(m.diff_copy_section(other).as_deref(),Some(b));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.diff_copy_section(other).is_none());
        Ok(())
    }

    #[test]
    fn terminal_range_worker_start_failure_clears_selection()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"line\n".repeat(201))?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        assert!(m.dispatch(m.terminal_action(TerminalCommand::SelectPage).ok_or_else(||invalid("select"))?));
        assert!(m.dispatch(m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?));
        assert!(m.dispatch(Action::Next));
        let work=m.take_read().ok_or_else(||invalid("worker"))?;
        assert!(m.read_start_failed(work.generation()));
        drop(work);
        assert!(m.display.error.is_some());
        assert!(!m.terminal_range_mode());
        assert!(m.terminal_bounds().is_none());
        assert!(m.review_copy_controls().is_empty());
        Ok(())
    }

    #[test]
    fn diff_mode_projection_keeps_physical_page_and_guarded_copy() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let text = "--- a/x\r\n+++ b/x\r\n@@ -1 +1 @@\r\n-old\r\n+new";
        fs::write(root.join("changes.diff"), text)?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        let token = m.diff_copy_token().ok_or_else(|| invalid("copy token"))?;
        let raw = std::sync::Arc::clone(&m.display().rows);
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert!(std::sync::Arc::ptr_eq(&raw, &m.display().rows));
        assert_eq!(m.presentation_display().rows.len(), 4);
        assert_eq!(m.diff_copy_page(token).as_deref(), Some(text));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::Unified)));
        assert!(std::sync::Arc::ptr_eq(&raw, &m.presentation_display().rows));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.diff_copy_page(token).is_none());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.diff_copy_token().is_none());
        assert!(!m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        Ok(())
    }
    #[test]
    fn file_focus_navigates_same_page_and_rejects_stale_events() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n--- a/y\n+++ b/y\n@@ -1,100 +1,100 @@\n{}-c\n+d\n--- a/z\n+++ b/z\n@@ -1 +1 @@\n-e\n+f\n", " x\n".repeat(99));
        fs::write(root.join("changes.diff"), patch)?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert_eq!(m.diff_file_count(), 3);
        let next = m.diff_file_step(true).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.diff_file_index(), Some(1));
        assert_eq!(m.display().start, 0);
        assert_eq!(m.diff_focus_row(), Some(5));
        assert!(!m.dispatch(next));
        let next = m.diff_file_step(true).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.display().start, 100);
        assert_eq!(m.diff_file_index(), Some(2));
        assert!(m.diff_file_status().contains("b/z"));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(next));
        Ok(())
    }
    #[test]
    fn mixed_diff_file_navigation_keeps_hunk_copy_scoped_and_localized() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let binary="diff --git a/a b/a\nindex aa..bb\nBinary files a/a and b/a differ\n";
        let moved="diff --git a/x b/y\nsimilarity index 90%\nrename from x\nrename to y\nindex aa..bb\n--- a/x\n+++ b/y\n@@ -1 +1 @@\n-a\n+b\n";
        fs::write(root.join("changes.diff"),format!("{binary}{moved}"))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert!(m.diff_file_status().contains("Binary"));
        assert!(m.diff_section_token(true).is_none());
        let old=m.diff_section_token(false).ok_or_else(||invalid("file token"))?;
        assert_eq!(m.diff_copy_section(old).as_deref(),Some(binary));
        assert!(m.dispatch(m.diff_file_step(true).ok_or_else(||invalid("next file"))?));
        assert!(m.diff_file_status().contains("Rename with edits"));
        assert!(m.diff_copy_section(old).is_none());
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.diff_file_status().contains("Renombrado con cambios"));
        let h=m.diff_section_token(true).ok_or_else(||invalid("hunk token"))?;
        assert_eq!(m.diff_copy_section(h).as_deref(),Some("@@ -1 +1 @@\n-a\n+b\n"));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.diff_copy_section(h).as_deref(),Some("@@ -1 +1 @@\n-a\n+b\n"));
        Ok(())
    }

    #[test]
    fn background_diff_projection_and_copy_follow_accepted_generation() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("changes.diff"), "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert!(m.diff_copy_token().is_none());
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        let token = m.diff_copy_token().ok_or_else(|| invalid("token"))?;
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.presentation_display().rows.len(), 4);
        assert!(m.dispatch(Action::Refresh));
        assert!(m.presentation_display().rows.is_empty());
        assert!(m.diff_copy_page(token).is_none());
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        assert_eq!(m.presentation_display().rows.len(), 4);
        assert!(m.diff_copy_page(token).is_none());
        Ok(())
    }
    #[test]
    fn diff_exact_navigation_and_fold_are_independent_of_copy_and_mode() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,13 +1,13 @@\n-a\n+b\n{}-c\n+d\n@@ -20 +20 @@\n-e\n+f\n", " x\n".repeat(11));
        fs::write(root.join("changes.diff"), &patch)?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        let copy = m.diff_copy_token().ok_or_else(|| invalid("copy"))?;
        let raw = std::sync::Arc::clone(&m.display().rows);
        let first = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("first"))?;
        assert!(m.dispatch(first));
        assert_eq!(m.diff_focus_row(), Some(3));
        let next = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert!(!m.dispatch(next));
        assert_eq!(m.diff_focus_row(), Some(16));
        let collapse = m.diff_context_action(true).ok_or_else(|| invalid("collapse"))?;
        assert!(m.dispatch(collapse));
        assert!(!m.dispatch(collapse));
        assert!(m.diff_context_collapsed());
        assert_eq!(m.diff_focus_row(), Some(12));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.diff_focus_row(), Some(11));
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.presentation_display().rows.iter().any(|r| r.text.contains(m.text(Text::DiffHiddenContext))));
        assert_eq!(m.diff_copy_page(copy).as_deref(), Some(patch.as_str()));
        assert!(std::sync::Arc::ptr_eq(&raw, &m.display().rows));
        let expand = m.diff_context_action(false).ok_or_else(|| invalid("expand"))?;
        assert!(m.dispatch(expand));
        assert_eq!(m.diff_focus_row(), Some(15));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(collapse));
        assert!(m.diff_copy_page(copy).is_none());
        assert!(!m.diff_context_collapsed());
        Ok(())
    }

    #[test]
    fn diff_background_jump_keeps_focus_only_for_accepted_page() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100));
        fs::write(root.join("changes.diff"), patch)?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        finish_fixture_read(&mut m)?;
        let first = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("first"))?;
        assert!(m.dispatch(first));
        let collapse = m.diff_context_action(true).ok_or_else(|| invalid("collapse"))?;
        assert!(m.dispatch(collapse));
        let jump = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("jump"))?;
        assert!(m.dispatch(jump));
        assert!(m.display().loading);
        assert!(m.diff_focus_row().is_none());
        assert!(!m.dispatch(jump));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start, PAGE_SIZE);
        assert_eq!(m.diff_focus_row(), Some(4));
        assert!(m.diff_context_collapsed());
        assert!(!m.dispatch(collapse));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.diff_focus_row().is_none());
        assert!(!m.diff_context_collapsed());
        Ok(())
    }

    #[test]
    fn global_pair_review_page_navigation_copy_and_refresh_keep_physical_authority() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let raw=format!("--- a/x\n+++ b/x\n@@ -1,97 +1,97 @@\n{}{}", "-old\n".repeat(97),"+new\n".repeat(97));
        fs::write(root.join("changes.diff"),&raw)?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.presentation_display().rows.len(),100);
        let first=m.diff_copy_token().ok_or_else(||invalid("first page token"))?;
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.display().start,100);
        assert_eq!(m.presentation_display().rows.len(),1);
        assert!(m.presentation_display().rows[0].text.contains("earlier pages"));
        assert!(m.diff_copy_page(first).is_none());
        let second=m.diff_copy_token().ok_or_else(||invalid("second page token"))?;
        assert_eq!(m.diff_copy_page(second).as_deref(),Some("+new\n".repeat(97).as_str()));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::Unified)));
        assert_eq!(m.presentation_display().rows.len(),97);
        assert!(m.dispatch(Action::Refresh));
        assert!(m.diff_copy_page(second).is_none());
        Ok(())
    }

    #[test]
    fn diff_snapshot_refresh_and_stale_jump() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100));
        fs::write(root.join("changes.diff"), &patch)?;
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Changes));
        assert!(model.diff_status().contains("+2 / −2"));
        let first = model.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("first jump"))?;
        assert!(model.dispatch(first));
        assert_eq!(model.diff_focus_row(), Some(3));
        assert!(!model.dispatch(first));
        let jump = model.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("jump"))?;
        fs::write(root.join("changes.diff"), "broken")?;
        assert!(model.dispatch(jump));
        assert_eq!(model.display().start, 100);
        assert!(!model.dispatch(jump));
        assert!(model.dispatch(Action::Refresh));
        assert!(model.display().error.is_some());
        assert!(model.display().rows.is_empty());
        assert!(model.diff_status().is_empty());
        fs::write(root.join("changes.diff"), patch)?;
        assert!(model.dispatch(Action::Refresh));
        assert_eq!(model.display().start, 0);
        assert!(!model.dispatch(jump));
        model.dispatch(Action::Select(Panel::Overview));
        assert!(model.diff.is_none());
        Ok(())
    }

    #[test]
    fn replace_review_is_atomic_and_undo_restores_exact_original()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        m.replace_editor_text(token.tab,token.revision,0..m.document_copy(token,false).ok_or_else(||invalid("text"))?.len(),"é é\r\né\n").map_err(|_|invalid("edit"))?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        m.find_text(token,"é").map_err(|_|invalid("find"))?;
        assert!(m.dispatch(m.open_replace_action().ok_or_else(||invalid("replace"))?));
        assert!(m.keyboard_input(token,Key::Insert("日本")));
        assert!(m.replacement_action(true).is_none());
        assert!(m.keyboard_input(token,Key::Enter));
        assert_eq!(m.document_copy(token,false).as_deref(),Some("é é\r\né\n"));
        let action=m.replacement_action(true).ok_or_else(||invalid("review"))?;
        assert!(m.dispatch(action));
        assert!(!m.dispatch(action));
        let changed=m.source_token().ok_or_else(||invalid("changed"))?;
        assert_eq!(m.document_copy(changed,false).as_deref(),Some("日本 日本\r\n日本\n"));
        assert!(m.document_copy(token,false).is_none());
        assert!(m.dispatch(m.editor_action(EditCommand::Undo).ok_or_else(||invalid("undo"))?));
        let restored=m.source_token().ok_or_else(||invalid("restored"))?;
        assert_eq!(m.document_copy(restored,false).as_deref(),Some("é é\r\né\n"));
        Ok(())
    }

    #[test]
    fn replacement_review_invalidates_on_draft_search_and_navigation()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let len=m.document_copy(token,false).ok_or_else(||invalid("text"))?.len();
        m.replace_editor_text(token.tab,token.revision,0..len,"one one").map_err(|_|invalid("edit"))?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        m.find_text(token,"one").map_err(|_|invalid("find"))?;
        assert!(m.keyboard_input(token,Key::Replace));
        assert!(m.keyboard_input(token,Key::Insert("two")));
        assert!(m.keyboard_input(token,Key::Enter));
        let stale=m.replacement_action(true).ok_or_else(||invalid("review"))?;
        assert!(m.keyboard_input(token,Key::Backspace));
        assert!(!m.dispatch(stale));
        assert!(m.keyboard_input(token,Key::Enter));
        let stale=m.replacement_action(false).ok_or_else(||invalid("review"))?;
        assert!(m.dispatch(m.match_action(true).ok_or_else(||invalid("step"))?));
        assert!(!m.dispatch(stale));
        assert!(m.keyboard_input(token,Key::Enter));
        let stale=m.replacement_action(true).ok_or_else(||invalid("review"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.dispatch(Action::Select(Panel::Source)));
        assert!(!m.dispatch(stale));
        assert_eq!(m.document_copy(token,false).as_deref(),Some("one one"));
        Ok(())
    }

    #[test]
    fn replacement_all_covers_matches_beyond_navigation_cap_and_empty_draft_deletes()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let len=m.document_copy(token,false).ok_or_else(||invalid("text"))?.len();
        let text="a\n".repeat(crate::MAX_MATCHES+5);
        m.replace_editor_text(token.tab,token.revision,0..len,&text).map_err(|_|invalid("edit"))?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        m.find_text(token,"a").map_err(|_|invalid("find"))?;
        assert!(m.keyboard_input(token,Key::Replace));
        assert!(m.keyboard_input(token,Key::Enter));
        assert!(m.dispatch(m.replacement_action(true).ok_or_else(||invalid("review"))?));
        let token=m.source_token().ok_or_else(||invalid("new token"))?;
        assert_eq!(m.document_copy(token,false),Some("\n".repeat(crate::MAX_MATCHES+5)));
        Ok(())
    }

    #[test]
    fn document_clipboard_distinguishes_original_from_dirty_and_rejects_stale_revision()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let original=m.document_copy(token,true).ok_or_else(||invalid("original"))?;
        assert_eq!(m.review_copy(ReviewCopy::Document(token,false)).as_deref(),Some(original.as_str()));
        assert!(m.replace_editor_text(token.tab,token.revision,0..0,"changed ").map_err(|_|invalid("edit"))?);
        assert!(m.review_copy(ReviewCopy::Document(token,true)).is_none());
        let next=m.source_token().ok_or_else(||invalid("next"))?;
        assert_eq!(m.document_copy(next,true).as_deref(),Some(original.as_str()));
        assert_eq!(m.document_copy(next,false),Some(format!("changed {original}")));
        assert_eq!(m.review_copy_controls().len(),2);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.review_copy(ReviewCopy::Document(next,false)).is_none());
        Ok(())
    }

    #[test]
    fn theme_and_locale_preserve_buffers_and_split() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        let token = model.source_token().ok_or_else(|| invalid("token"))?;
        model.find_text(token, "fixture").map_err(|_| invalid("find"))?;
        let edit = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(model.dispatch(edit));
        let before = model.display().clone();
        let secondary = model.split_display().cloned();
        let token = model.source_token();
        assert!(model.dispatch(Action::SetLocale(Locale::Es)));
        assert!(model.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(!model.dispatch(Action::SetLocale(Locale::Es)));
        assert!(!model.dispatch(Action::SetTheme(Theme::Dark)));
        assert_eq!(model.display(), &before);
        assert_eq!(model.split_display(), secondary.as_ref());
        assert_eq!(model.source_token(), token);
        assert!(model.tabs()[0].dirty);
        assert!(model.display().heading_for(model.locale()).starts_with("Código · "));
        assert!(model.editor_status_for(model.locale()).contains("Modificado"));
        assert!(model.dispatch(Action::CloseTab(model.tabs()[0].id)));
        assert_eq!(model.localized_notice(), "Deshaz o descarta los cambios antes de cerrar.");
        Ok(())
    }

    #[test]
    fn closing_split_never_closes_dirty_buffer() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        let edit = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(model.dispatch(edit));
        let close = model.split_action(SplitCommand::Close).ok_or_else(|| invalid("close"))?;
        assert!(model.dispatch(close));
        assert_eq!(model.tabs().len(), 1);
        assert!(model.tabs()[0].dirty);
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        assert!(!model.dispatch(close));
        Ok(())
    }

    #[test]
    fn find_jumps_pages_and_revision_invalidates_matches() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n".repeat(202))?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        let token = model.source_token().ok_or_else(|| invalid("missing token"))?;
        model.find_text(token, "fixture").map_err(|_| invalid("find"))?;
        assert!(model.search_status().contains("1 / 202"));
        let previous = model.match_action(false).ok_or_else(|| invalid("step"))?;
        assert!(model.dispatch(previous));
        assert_eq!(model.display().start, 200);
        assert!(model.display().rows[1].text.starts_with("▶ "));
        assert!(!model.dispatch(previous));
        let next = model.match_action(true).ok_or_else(|| invalid("next"))?;
        assert!(model.dispatch(next));
        assert_eq!(model.display().start, 0);
        let old_clear = model.clear_find_action().ok_or_else(|| invalid("clear"))?;
        model.find_text(token, "missing").map_err(|_| invalid("find"))?;
        assert!(model.search_status().contains("no matches"));
        assert!(!model.dispatch(old_clear));
        model.goto_line(token, 201).map_err(|_| invalid("goto"))?;
        assert_eq!(model.display().start, 200);
        model.goto_line(token, 203).map_err(|_| invalid("trailing line"))?;
        assert_eq!(model.goto_line(token, 204), Err(EditError::InvalidRange));
        let edit = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(model.dispatch(edit));
        assert!(model.search_status().is_empty());
        assert_eq!(model.find_text(token, "fixture"), Err(EditError::Stale));
        assert_eq!(model.goto_line(token, 1), Err(EditError::Stale));
        Ok(())
    }

    #[test]
    fn search_is_tab_local_and_clean_refresh_invalidates_old_token() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n")?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        let first = model.source_token().ok_or_else(|| invalid("token"))?;
        model.find_text(first, "fixture").map_err(|_| invalid("find"))?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::OpenFile { folder: 0, file: 1 });
        assert!(model.search_status().is_empty());
        assert_eq!(model.goto_line(first, 1), Err(EditError::Stale));
        assert!(model.dispatch(Action::SelectTab(first.tab)));
        assert!(model.search_status().contains("1 / 1"));
        fs::write(root.join("tree/dir-000/file-000.rs"), "changed\n")?;
        assert!(model.dispatch(Action::Refresh));
        assert!(model.search_status().is_empty());
        assert_eq!(model.find_text(first, "fixture"), Err(EditError::Stale));
        Ok(())
    }

    #[test]
    fn reviewed_dirty_tab_close_and_discard_are_distinct_and_single_use() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let source = m.source_token().ok_or_else(|| invalid("token"))?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        let discard = m.editor_action(EditCommand::Discard).ok_or_else(|| invalid("discard"))?;
        assert!(m.dispatch(discard));
        assert!(m.tabs()[0].dirty);
        assert_eq!(m.close_review_scope(),Some(CloseScope::Discard(source.tab)));
        let old = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        let cancel = m.close_cancel_action().ok_or_else(|| invalid("cancel"))?;
        assert!(m.dispatch(cancel));
        assert!(!m.dispatch(old));
        assert!(m.dispatch(discard));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert_ne!(old,confirm);
        assert!(m.dispatch(confirm));
        assert!(!m.tabs()[0].dirty);
        assert!(!m.dispatch(confirm));
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::CloseTab(source.tab)));
        assert!(m.tabs()[0].dirty);
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(confirm));
        assert!(m.tabs().is_empty());
        assert_eq!(m.display.panel,Panel::Explorer);
        assert!(!m.dispatch(confirm));
        Ok(())
    }

    #[test]
    fn stale_close_review_cannot_discard_a_new_revision_or_different_panel() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        let id = m.tabs()[0].id;
        assert!(m.dispatch(Action::CloseTab(id)));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.replace_editor_text(token.tab,token.revision,0..0,"more ").is_ok());
        assert!(m.close_confirm_action().is_none());
        assert_eq!(m.close_review_summary(),m.text(Text::CloseReviewStale));
        assert!(!m.dispatch(confirm));
        assert!(m.dispatch(Action::CloseTab(id)));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.dispatch(confirm));
        assert!(m.dispatch(Action::Select(Panel::Source)));
        assert!(m.close_review_scope().is_none());
        assert!(!m.dispatch(confirm));
        assert!(m.tabs()[0].dirty);
        Ok(())
    }

    #[test]
    fn close_others_and_all_reconcile_active_and_pinned_preview() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let keep = m.tabs()[0].id;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile { folder:0,file:1 }));
        let other = m.tabs().iter().find(|t|t.id!=keep).ok_or_else(|| invalid("other"))?.id;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::RequestClose(CloseScope::Others(other))));
        assert_eq!(m.close_review_tabs().len(),1);
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(confirm));
        assert_eq!(m.tabs().len(),1);
        assert_eq!(m.tabs()[0].id,other);
        assert!(m.tabs()[0].dirty && m.tabs()[0].active);
        assert!(m.split_axis().is_none());
        assert!(m.dispatch(Action::RequestClose(CloseScope::AllTabs)));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(confirm));
        assert!(m.tabs().is_empty());
        assert_eq!(m.display.panel,Panel::Explorer);
        Ok(())
    }

    #[test]
    fn window_close_requires_explicit_review_for_hidden_editor_and_chat_drafts() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token = m.composer_token().ok_or_else(|| invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("draft")));
        assert!(!m.request_window_close());
        let Some(Action::ConfirmClose(id)) = m.close_confirm_action() else { return Err(invalid("confirm")); };
        assert!(!m.request_window_close());
        assert_eq!(m.close_confirm_action(),Some(Action::ConfirmClose(id)));
        assert!(m.close_review_summary().contains(m.text(Text::CloseChatDraft)));
        assert!(!m.dispatch(Action::ConfirmClose(id)));
        let token = m.composer_token().ok_or_else(|| invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert(" newer")));
        assert!(!m.confirm_window_close(id));
        assert!(!m.request_window_close());
        let Some(Action::ConfirmClose(next)) = m.close_confirm_action() else { return Err(invalid("confirm")); };
        assert_ne!(next,id);
        assert!(m.confirm_window_close(next));
        assert!(!m.confirm_window_close(next));
        assert!(m.tabs()[0].dirty); // native effect, not a destructive model mutation
        let mut child = m.fork_window()?;
        assert!(child.request_window_close());
        Ok(())
    }

    #[test]
    fn tab_order_and_navigation_preserve_dirty_buffer_split_and_revision() -> io::Result<()> {
        let (_temp, mut m)=split_fixture()?;
        let first=m.tabs()[0].id;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile{folder:0,file:1}));
        let second=m.tabs()[1].id;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let rows=Arc::clone(&m.display().rows);
        let move_left=m.tab_navigation_action(false,true).ok_or_else(||invalid("move"))?;
        assert!(m.dispatch(Action::RequestClose(CloseScope::AllTabs)));
        let old=m.close_confirm_action().ok_or_else(||invalid("review"))?;
        assert!(m.dispatch(move_left));
        assert_eq!(m.tabs().iter().map(|t|t.id).collect::<Vec<_>>(),vec![second,first]);
        assert_eq!(m.source_token(),Some(token));
        assert!(Arc::ptr_eq(&rows,&m.display().rows));
        assert!(!m.dispatch(move_left));
        assert!(!m.dispatch(old));
        assert!(m.tabs()[0].dirty && m.tabs()[0].active);
        let next=m.tab_navigation_action(true,false).ok_or_else(||invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.source_token().map(|t|t.tab),Some(first));
        assert!(!m.dispatch(next));
        let previous=m.tab_navigation_action(false,false).ok_or_else(||invalid("previous"))?;
        assert!(m.dispatch(previous));
        assert_eq!(m.source_token(),Some(token));
        assert!(m.split_axis().is_some());
        Ok(())
    }

    #[test]
    fn hidden_skill_drafts_require_window_review_and_cancel_preserves_them() -> io::Result<()> {
        let (_temp, mut m)=split_fixture()?;
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        let inspect=m.studio_action(StudioCommand::Inspect(StudioItem::Review)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));
        let token=m.studio_token().ok_or_else(||invalid("token"))?;
        assert!(m.studio_key(token,Key::Insert("extra")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.request_window_close());
        assert!(m.close_review_summary().contains(m.text(Text::CloseSkillDrafts)));
        let Some(Action::ConfirmClose(id))=m.close_confirm_action() else {return Err(invalid("review"));};
        let cancel=m.close_cancel_action().ok_or_else(||invalid("cancel"))?;
        assert!(m.dispatch(cancel));
        assert!(m.studio.any_dirty());
        assert!(!m.confirm_window_close(id));
        assert!(!m.request_window_close());
        let Some(Action::ConfirmClose(next))=m.close_confirm_action() else {return Err(invalid("review"));};
        assert_ne!(id,next);
        assert!(m.confirm_window_close(next));
        Ok(())
    }

    #[test]
    fn tab_edits_survive_navigation_and_never_write_fixture() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n")?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        let action = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit unavailable"))?;
        assert!(model.dispatch(action));
        assert!(!model.dispatch(action));
        let first = model.tabs()[0].id;
        assert!(model.tabs()[0].dirty);
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::OpenFile { folder: 0, file: 1 });
        assert_eq!(model.tabs().len(), 2);
        model.dispatch(Action::SelectTab(first));
        assert!(model.display().rows.iter().any(|r| r.text.contains("UI spike edit")));
        assert!(model.dispatch(Action::CloseTab(first)));
        assert_eq!(model.tabs().len(), 2);
        assert!(!model.editor_notice().is_empty());
        let undo = model.editor_action(EditCommand::Undo).ok_or_else(|| invalid("undo unavailable"))?;
        assert!(model.dispatch(undo));
        assert!(!model.tabs()[0].dirty);
        assert!(model.dispatch(Action::CloseTab(first)));
        assert_eq!(model.tabs().len(), 1);
        assert_eq!(fs::read_to_string(root.join("tree/dir-000/file-000.rs"))?, "fixture\n");
        Ok(())
    }

    #[test]
    fn preview_failure_does_not_show_previous_file_and_keeps_identity() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n")?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        fs::remove_file(root.join("tree/dir-000/file-000.rs"))?;
        assert!(model.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.display().error.is_some());
        assert!(model.display().rows.is_empty());
        assert_eq!(model.display().heading(), "Source · dir-000/file-000.rs");
        fs::write(root.join("tree/dir-000/file-000.rs"), "recovered")?;
        assert!(model.dispatch(Action::Refresh));
        assert!(model.display().error.is_none());
        assert!(model.display().rows[0].text.contains("recovered"));
        Ok(())
    }


    #[test]
    fn git_capture_view_isolated_from_fixture_diff_and_new_windows() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("changes.diff"), "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n")?;
        let capture = root.join("status.z");
        fs::write(&capture, b"# branch.oid (initial)\0# branch.head develop\0? real-file.rs\0")?;
        let mut model = Model::new(root.to_path_buf())?;
        model.git_capture.configure(capture);
        assert!(model.dispatch(Action::Select(Panel::Changes)));
        let old_diff = model.diff_copy_token().ok_or_else(|| invalid("diff token"))?;
        let action = |m: &Model, id| m.git_capture_controls().into_iter()
            .find(|spec| spec.id == id).and_then(|spec| spec.action)
            .ok_or_else(|| invalid("capture control unavailable"));
        let old_open = action(&model, "git-capture-open")?;
        assert!(model.dispatch(Action::Select(Panel::Overview)));
        assert!(model.dispatch(Action::Select(Panel::Changes)));
        assert!(!model.dispatch(old_open));
        assert!(model.dispatch(action(&model, "git-capture-open")?));
        assert!(model.git_capture_active());
        assert!(model.diff_copy_token().is_none());
        assert!(model.diff_copy_page(old_diff).is_none());
        assert!(!model.dispatch(Action::Refresh));
        assert!(!model.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert!(!model.git_capture_ready());
        assert!(model.dispatch(action(&model, "git-capture-load")?));
        let request = model.take_git_capture().ok_or_else(|| invalid("capture request"))?;
        assert!(model.complete_git_capture(request.run()));
        assert!(model.presentation_display().rows.iter().any(|row| row.text.contains("real-file.rs")));
        assert!(!model.display().rows.iter().any(|row| row.text.contains("real-file.rs")));
        let mut child = model.fork_window()?;
        assert!(child.dispatch(Action::Select(Panel::Changes)));
        assert!(child.git_capture_controls().is_empty());
        assert!(model.dispatch(action(&model, "git-capture-close")?));
        assert!(!model.git_capture_active());
        assert!(model.diff_copy_token().is_some());
        assert!(model.diff_copy_page(old_diff).is_none());
        assert!(!model.presentation_display().rows.iter().any(|row| row.text.contains("real-file.rs")));
        Ok(())
    }


    #[test]
    fn workspace_native_view_is_separate_from_fixture_explorer_and_child_window() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let fixture=temp.path().join("fixture");let source=temp.path().join("source");let control=temp.path().join("control");
        fs::create_dir(&fixture)?;fs::create_dir(&source)?;fs::create_dir(&control)?;
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("private.txt"),"workspace text")?;
        let mut model=Model::new(fixture)?;
        model.workspace_view.configure(source,control);
        assert!(model.dispatch(Action::Select(Panel::Explorer)));
        let old=model.explorer_token().ok_or_else(||invalid("explorer token"))?;
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(model.dispatch(get(&model,"workspace-open")?));
        assert!(model.explorer_token().is_none());
        assert!(!model.explorer_key(old,Key::Insert("old")));
        assert!(!model.dispatch(Action::Refresh));
        assert!(model.dispatch(get(&model,"workspace-load")?));
        let request=model.take_workspace().ok_or_else(||invalid("workspace request"))?;
        assert!(model.complete_workspace(request.run()));
        assert!(model.presentation_display().rows.iter().any(|r|r.text.contains("private.txt")));
        assert!(!model.display().rows.iter().any(|r|r.text.contains("private.txt")));
        let mut child=model.fork_window()?;
        assert!(child.dispatch(Action::Select(Panel::Explorer)));
        assert!(child.workspace_controls().is_empty());
        assert!(model.dispatch(get(&model,"workspace-close")?));
        assert!(!model.workspace_active());
        assert!(model.explorer_token().is_some());
        Ok(())
    }


    #[test]
    fn workspace_draft_participates_in_window_close_and_is_not_checkpointed()->io::Result<()>{
        let t=tempfile::tempdir()?;let fixture=t.path().join("fixture");let source=t.path().join("source");
        let control=t.path().join("control");let session=t.path().join("session");
        for dir in [&fixture,&source,&control,&session]{fs::create_dir(dir)?;}
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("a.txt"),"original")?;
        let mut m=Model::new(fixture)?;m.attach_session(&session)?;m.workspace_view.configure(source,control);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(m.dispatch(get(&m,"workspace-open")?));
        assert!(m.dispatch(get(&m,"workspace-load")?));
        let req=m.take_workspace().ok_or_else(||invalid("workspace request"))?;assert!(m.complete_workspace(req.run()));
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(action));
        let req=m.take_workspace().ok_or_else(||invalid("workspace request"))?;assert!(m.complete_workspace(req.run()));
        assert!(m.dispatch(get(&m,"workspace-begin-draft")?));
        let token=m.workspace_draft_token().ok_or_else(||invalid("draft token"))?;
        assert!(m.workspace_draft_key(token,Key::Insert("modified "),));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.dispatch(Action::SaveSession));assert_eq!(m.session_status,Text::WorkspaceSessionBlocked);
        assert!(!m.request_window_close());assert!(m.close_review_summary().contains("Unsaved workspace draft"));
        let confirm=m.close_confirm_action().ok_or_else(||invalid("close confirmation"))?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(get(&m,"workspace-open")?));
        assert!(m.workspace_draft_token().is_some());
        assert!(!matches!(confirm,Action::ConfirmClose(id) if m.confirm_window_close(id)));
        let child=m.fork_window()?;assert!(!child.workspace_view.dirty_state().1);
        Ok(())
    }


    #[test]
    fn workspace_write_dispatch_blocks_panel_and_application_close_until_completion()->io::Result<()>{
        let t=tempfile::tempdir()?;let fixture=t.path().join("fixture");let source=t.path().join("source");
        let control=t.path().join("control");
        for dir in [&fixture,&source,&control]{fs::create_dir(dir)?;}
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("a.txt"),"before")?;
        let mut m=Model::new(fixture)?;m.workspace_view.configure(source.clone(),control);
        m.workspace_view.enable_write_lab();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(m.dispatch(get(&m,"workspace-open")?));
        assert!(m.dispatch(get(&m,"workspace-load")?));
        let r=m.take_workspace().ok_or_else(||invalid("request"))?;assert!(m.complete_workspace(r.run()));
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(action));
        let r=m.take_workspace().ok_or_else(||invalid("request"))?;assert!(m.complete_workspace(r.run()));
        assert!(m.dispatch(get(&m,"workspace-begin-draft")?));
        let token=m.workspace_draft_token().ok_or_else(||invalid("draft"))?;
        assert!(m.workspace_draft_key(token,Key::Insert("after ")));
        assert!(m.dispatch(get(&m,"workspace-review-save")?));
        assert!(m.dispatch(get(&m,"workspace-confirm-write")?));
        assert!(!m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.request_window_close());
        assert_eq!(fs::read_to_string(source.join("a.txt"))?,"before");
        let r=m.take_workspace().ok_or_else(||invalid("request"))?;assert!(m.complete_workspace(r.run()));
        assert_eq!(fs::read_to_string(source.join("a.txt"))?,"after before");
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.request_window_close());
        Ok(())
    }


    #[test]
    fn workspace_parked_dirty_draft_blocks_window_close_and_checkpoint()->io::Result<()>{
        let t=tempfile::tempdir()?;let fixture=t.path().join("fixture");let source=t.path().join("source");
        let control=t.path().join("control");let session=t.path().join("session");
        for dir in [&fixture,&source,&control,&session]{fs::create_dir(dir)?;}
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("a.txt"),"original")?;
        let mut m=Model::new(fixture)?;m.attach_session(&session)?;m.workspace_view.configure(source,control);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(m.dispatch(get(&m,"workspace-open")?));assert!(m.dispatch(get(&m,"workspace-load")?));
        let r=m.take_workspace().ok_or_else(||invalid("request"))?;assert!(m.complete_workspace(r.run()));
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(action));
        let r=m.take_workspace().ok_or_else(||invalid("request"))?;assert!(m.complete_workspace(r.run()));
        assert!(m.dispatch(get(&m,"workspace-begin-draft")?));
        let token=m.workspace_draft_token().ok_or_else(||invalid("draft"))?;
        assert!(m.workspace_draft_key(token,Key::Insert("local ")));
        assert!(m.dispatch(get(&m,"workspace-open-drafts")?));assert!(m.workspace_draft_token().is_none());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.dispatch(Action::SaveSession));assert_eq!(m.session_status,Text::WorkspaceSessionBlocked);
        assert!(!m.request_window_close());
        assert!(m.close_review_tabs().iter().any(|row|row.contains("a.txt")));
        let child=m.fork_window()?;assert!(!child.workspace_view.dirty_state().1);
        Ok(())
    }


    #[test]
    fn workspace_tabs_and_secondary_pane_are_separate_from_fixture_split()->io::Result<()>{
        let t=tempfile::tempdir()?;let fixture=t.path().join("fixture");let source=t.path().join("source");
        let control=t.path().join("control");
        for dir in [&fixture,&source,&control]{fs::create_dir(dir)?;}
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("a.txt"),"a line\n".repeat(120))?;
        fs::write(source.join("b.txt"),"b line")?;
        let mut m=Model::new(fixture)?;m.workspace_view.configure(source,control);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(m.dispatch(get(&m,"workspace-open")?));assert!(m.dispatch(get(&m,"workspace-load")?));
        let req=m.take_workspace().ok_or_else(||invalid("workspace read"))?;assert!(m.complete_workspace(req.run()));
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(action));
        let req=m.take_workspace().ok_or_else(||invalid("workspace read"))?;assert!(m.complete_workspace(req.run()));
        assert!(m.dispatch(get(&m,"workspace-begin-draft")?));
        assert!(m.dispatch(get(&m,"workspace-browse")?));
        let req=m.take_workspace().ok_or_else(||invalid("workspace read"))?;assert!(m.complete_workspace(req.run()));
        let action=m.presentation_display().rows[1].action.ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(action));
        let req=m.take_workspace().ok_or_else(||invalid("workspace read"))?;assert!(m.complete_workspace(req.run()));
        assert!(m.dispatch(get(&m,"workspace-begin-draft")?));
        let pin=m.workspace_tabs().into_iter().find(|t|!t.active).and_then(|t|t.pin).ok_or_else(||invalid("pin"))?;
        assert!(m.dispatch(pin));assert!(m.split_display().is_some());assert!(m.layout_plan().split_axis.is_some());
        assert!(m.secondary_caption().contains("a.txt"));assert!(m.split_axis_action(SplitAxis::Stacked).is_none());
        let next=m.split_action(SplitCommand::Next).ok_or_else(||invalid("next"))?;
        assert!(m.dispatch(next));assert_eq!(m.split_display().map(|p|p.start),Some(50));
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.split_display().is_none());assert!(m.workspace_tabs().is_empty());
        assert!(m.dispatch(Action::Select(Panel::Explorer)));assert!(m.dispatch(get(&m,"workspace-open")?));
        assert!(m.split_display().is_some());assert!(m.workspace_tabs().iter().any(|t|t.pinned));
        let close=m.split_action(SplitCommand::Close).ok_or_else(||invalid("close pin"))?;
        assert!(m.dispatch(close));assert!(m.split_display().is_none());assert_eq!(m.workspace_tabs().len(),2);
        Ok(())
    }


    #[test]
    fn workspace_search_projection_routes_actions_and_focus_without_fixture_editor()->io::Result<()>{
        let t=tempfile::tempdir()?;let fixture=t.path().join("fixture");let source=t.path().join("source");
        let control=t.path().join("control");
        for dir in [&fixture,&source,&control]{fs::create_dir(dir)?;}
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("a.txt"),format!("{}needle\n","line\n".repeat(60)))?;
        let mut m=Model::new(fixture)?;m.workspace_view.configure(source,control);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(m.dispatch(get(&m,"workspace-open")?));assert!(m.dispatch(get(&m,"workspace-load")?));
        let req=m.take_workspace().ok_or_else(||invalid("workspace read"))?;assert!(m.complete_workspace(req.run()));
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(action));
        let req=m.take_workspace().ok_or_else(||invalid("workspace read"))?;assert!(m.complete_workspace(req.run()));
        assert!(m.dispatch(get(&m,"workspace-begin-draft")?));
        assert!(m.dispatch(get(&m,"workspace-find")?));assert_eq!(m.workspace_draft_hint(),Text::WorkspaceFindHint);
        let token=m.workspace_draft_token().ok_or_else(||invalid("input token"))?;
        assert!(m.workspace_draft_key(token,Key::Paste("needle")));
        assert!(m.dispatch(get(&m,"workspace-submit-input")?));
        assert_eq!(m.presentation_display().start,50);assert_eq!(m.primary_focus_row(),Some(10));
        assert_eq!(m.workspace_draft_hint(),Text::WorkspaceInput);
        let token=m.workspace_draft_token().ok_or_else(||invalid("selection"))?;
        assert_eq!(m.workspace_draft_selection(token).as_deref(),Some("needle"));
        assert!(m.source_token().is_none());
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("focus row"))?;
        assert!(m.dispatch(action));assert_eq!(m.primary_focus_row(),Some(0));
        assert!(m.workspace_draft_selection(token).is_none());
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.workspace_draft_token().is_none());
        Ok(())
    }


    #[test]
    fn workspace_global_input_is_dispatched_through_existing_native_presentation()->io::Result<()>{
        let t=tempfile::tempdir()?;let fixture=t.path().join("fixture");let source=t.path().join("source");
        let control=t.path().join("control");
        for dir in [&fixture,&source,&control]{fs::create_dir(dir)?;}
        fs::write(fixture.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(source.join("a.txt"),"needle")?;
        let mut m=Model::new(fixture)?;m.workspace_view.configure(source,control);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let get=|m:&Model,id|m.workspace_controls().into_iter().find(|s|s.id==id)
            .and_then(|s|s.action).ok_or_else(||invalid("workspace control"));
        assert!(m.dispatch(get(&m,"workspace-open")?));
        assert!(m.dispatch(get(&m,"workspace-global-find")?));
        assert_eq!(m.workspace_draft_hint(),Text::WorkspaceGlobalHint);
        let token=m.workspace_draft_token().ok_or_else(||invalid("global input"))?;
        assert!(m.workspace_draft_key(token,Key::Paste("needle")));
        let token=m.workspace_draft_token().ok_or_else(||invalid("global input"))?;
        assert!(m.workspace_draft_key(token,Key::Enter));assert!(m.workspace_ready());
        let r=m.take_workspace().ok_or_else(||invalid("scan"))?;assert!(m.complete_workspace(r.run()));
        let action=m.presentation_display().rows[0].action.ok_or_else(||invalid("hit"))?;
        assert!(m.dispatch(action));let r=m.take_workspace().ok_or_else(||invalid("hit read"))?;
        assert!(m.complete_workspace(r.run()));assert_eq!(m.primary_focus_row(),Some(0));
        assert!(m.dispatch(get(&m,"workspace-back-results")?));assert!(!m.workspace_ready());
        assert!(m.presentation_display().rows[0].text.contains("a.txt:1"));
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.workspace_draft_token().is_none());
        Ok(())
    }
