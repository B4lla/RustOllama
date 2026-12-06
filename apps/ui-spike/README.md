# F00a — Native UI candidates (development only)

Two standalone native windows share the exact same fixture reader and page-navigation model. No application database, runtime, browser, PTY, LSP, network request, provider or background task is connected. Both offer Overview, Chat, Explorer, Source, Changes and Terminal, plus a fixture context panel and previous/next/refresh. Opening the shell checks only the fixture marker; panels retain up to 100 rows; Chat indexes on-disk positions, Changes holds a bounded snapshot, and other paged text panels scan earlier lines without retaining them. Both models enforce page boundaries, with disabled Previous/Next controls. The Floem adapter uses a single model signal and borrows metadata without cloning the page for status labels; the render tree still owns its displayed rows. The explorer displays 100 collapsed folders initially; expanding one exposes children in the same paged list. Only visible folder and file metadata is read. Selecting a file opens its actual read-only source, while returning to Explorer preserves its expansion and page. Large fixture returns to large.rs. Numeric node identities, not labels, resolve paths; only current visible row actions are accepted. Fifty-three common tests cover the original model, tree/preview, editor buffers, search/navigation, split previews, presentation and structured diff. No text is fabricated at render time; the inputs are generated synthetic files.

## Editor laboratory limits

Eight open tabs, 64 KiB per editable buffer, 16 undo and 16 redo snapshots per tab: provisional laboratory limits, not product defaults. Tab IDs are monotonic within a model, not durable. Closing the window loses edits; closing a dirty tab is blocked. Discard explicitly returns to its original snapshot; refresh picks up external content. Refresh is observational, not a watcher or atomic conflict prevention. Large files use paged preview; small unsupported/binary files are not rendered as text. Keyboard selection and explicit clipboard adapters are laboratory-only; IME, save and product integration are not implemented.

## Search and line navigation

Search is literal, case-sensitive, single-line and non-overlapping, over the current small UTF-8 buffer (including unsaved edits). Queries are at most 256 bytes; all matches are counted within the bounded buffer, with only the first 1024 stored and navigable. Counts and truncation are explicit. Previous/next wrap within retained matches and move to the matching page. Rows mark the current selected line and other retained match lines; byte offsets are reported for the current match, not inline glyph highlighting. Each tab keeps its own search/line selection. Text changes and clean reloads invalidate results and stale revision tokens; search generation and current index reject outdated match navigation. The shared model accepts arbitrary queries and exact one-based line numbers. Both native adapters expose fixture terms, free keyboard query/line drafts, first/last line, visible row selection, clear and match navigation; regex, large-file search and full input widgets remain pending. No new dependencies or filesystem writes.

## Split preview laboratory

Both native candidates expose side-by-side or stacked two-pane layouts. Opening a split pins the current tab and page; selecting another tab in the primary pane retains the pinned tab. Independent Previous/Next for the preview, Pin active, Swap panes and Close split are available. Swap makes the previously pinned source/page the primary editable context. The secondary view reads the existing buffer rather than copying it, contains no editor actions and retains at most one additional page (100 rows). Edits or clean reloads rebuild it against the current revision, clamping the page on shrink. Hidden previews release their rows; closing the pinned tab removes the split; closing the split never closes a tab. Generation checks invalidate stale split actions. These are fixed-size laboratory panes, not a fully independent two-editor workbench: search/undo/selection belong to the tab, only the primary pane edits, no drag resize or persisted layout. Large source is still synchronous paged read-only I/O.

## Shared presentation

Typed English/Spanish catalog, light/dark semantic palettes, shared logical spacing, pane widths and control radius are defined in the common crate. Both candidates expose explicit language and theme switches. The presentation state is per-window/model and memory-only, defaults to English/light, and never rebuilds or mutates fixture buffers when changed. Static shell labels, panel descriptions, page status, editor status, notices and search status use the shared catalog. File names, source text, fixture messages, query literals, OS error kinds and technical error variants are deliberately not translated. Theme adapters use the shared palette for major surfaces and controls; framework-specific hover/focus/scrollbar rendering, exact sizing, high contrast, system theme, persistence, keyboard access and accessibility/DPI acceptance are still open. Numeric contrast tests target 4.5:1 for normal text pairs, not a claim of accessibility compliance.

Adapter API references (pinned versions): https://docs.rs/crate/gpui/0.2.2/source/src/styled.rs and https://docs.rs/crate/floem/0.2.0/source/src/style.rs.

## Structured diff laboratory

The Changes panel parses a single-file unified diff with two file headers and one or more hunks. It checks declared old/new counts, range ordering, UTF-8, line limits and newline markers. Each row has an explicit type and original/modified line number; additions/removals have semantic colors in both themes and keep textual signs. Summary counts additions, deletions, hunks and contiguous change groups. Jump buttons target the previous/next page containing a hunk or change group (anchors already on the current page are skipped, no wrap). The existing 5000-change fixture has a single hunk/group; extra test fixtures cover multiple groups. A bounded immutable UTF-8 snapshot (at most 4 MiB and 5003 physical rows) plus compact line metadata is retained only while Changes is open, with at most 100 rendered rows. Paging never reopens the file; explicit refresh replaces the snapshot or clears it on failure, and stale jump actions are rejected by generation/page. File content is never applied or written. No Git integration, multi-file/binary/rename parsing, side-by-side diff alignment, intraline highlighting or patch application. Snapshot creation is synchronous; validation of real adapters is deferred.

## Terminal playback laboratory

Both adapters render bounded colored text spans using the same line-local SGR parser. Only reset/default foreground (0/39), red (31), green (32) and yellow (33) are accepted; every row must reset its foreground, allowing independent pages. Unknown escapes, cursor movement, OSC hyperlinks, combined/extended SGR, control characters, incomplete sequences and over-limit lines fail closed when decoded. Up to 64 content spans and 128 SGR controls per line, plus one neutral line-number span, within the existing 4096-byte physical line cap. Adjacent spans of equal color merge; plain text remains available in the row model. Theme-aware colors target 4.5:1 against the surface. Both candidates render the same spans without executing anything; no PTY, terminal input, scrollback streaming, cursor state, full ANSI emulation, clipboard or real visual acceptance. Skipped earlier rows and lookahead retain the existing bounded pagination behavior; only decoded rows are validated. Five tests added, not run.

## Indexed chat and native Markdown laboratory

Opening Chat scans the bounded JSONL once to retain byte offsets (at most 10,001 u64 values, including the end sentinel), not the history. Subsequent pages seek directly to the indexed range, decode at most 100 messages and verify IDs, row lengths and file length/mtime before and after the read. The open handle is released on leaving Chat; explicit refresh rebuilds the index from the current path and returns to the first page. First/last controls use page/generation checks. Same-length, timestamp-preserving external edits are not reliably detected; this is trusted synthetic read-only data, not a production database or snapshot authentication. Index creation and page decoding remain synchronous. Malformed visible rows clear the page, and the index never authorizes or executes anything.

Rendered/source modes retain the exact original message, localize role labels, and use native GPUI StyledText and Floem rich text layouts with UTF-8 byte ranges. The shared non-recursive subset recognizes ATX headings, simple unordered/ordered lists, quotes, blank lines, single/double asterisk emphasis, inline backticks and closed triple-backtick code fences with optional short language labels. Unsupported complex syntax, link/image/HTML-like lines and escapes remain literal; nothing is fetched, opened, executed or interpreted as HTML. Limits: existing 4096-byte physical JSONL row cap, 128 decoded lines and 128 styled spans per message; incomplete fences or excess formatting use explicit source fallback, forbidden controls reject the row. Code remains plain text with a distinct surface, not syntax highlighting. Exact rich-text wrapping, selection/copy, fonts and accessibility need both real adapters. The generator now cycles varied synthetic messages without changing the JSONL schema or count; regenerate identical inputs for both candidates before comparing. Eleven common tests and one fixture-generator test added; none run.

## Keyboard editor laboratory

The active editable tab owns a UTF-8 byte selection (anchor/head) and an independent search/line draft. Focus the dedicated keyboard editor with a click or native focus traversal; its status shows cursor byte, selected byte count and a line preview with a caret marker. Left/right/up/down, Home/End, Ctrl/Command+Home/End, Shift selection, Select All, backspace/delete, newline, printable key text, undo/redo, and explicit OS clipboard copy/cut/paste are wired for both candidates. Ctrl/Command+F opens a bounded literal search draft; Ctrl/Command+G opens a decimal line draft; Enter submits, Esc cancels. Search matches select the exact UTF-8 range; line jumps place the caret at the start. Tab remains focus traversal. Paste and edits use the existing revision/range/size checks; clipboard access occurs only on explicit focused key commands. Read-only and hidden panels cannot edit, and no filesystem save is possible. Movement is Unicode scalar based (CRLF treated atomically when crossing it), not grapheme/layout based. Selection/caret are shown in the dedicated preview/status, not drawn as pixel-accurate highlights across the editor; mouse range selection, full IME composition, dead keys/AltGr, indentation, syntax highlighting, horizontal scrolling, OS focus/accessibility and clipboard acceptance remain to validate or implement. Draft input is append/backspace, not a full native text widget. Seven common tests written, none executed.

## Candidate pins, not product approval

| Candidate | Direct crate | Published source metadata | License declared |
|---|---|---|---|
| GPUI | =0.2.2 | 69e2130295c2649963eb639fc70b4f2ee8ea1624, dirty=true | Apache-2.0 |
| Floem | =0.2.0 | 574638db95a4cf898f6156fa1db375de7a1d49c3 | MIT |

GPUI's published archive is not demonstrated identical to its commit. Use the registry archive identity/checksum when resolving the lockfile. Neither transitive dependency audit, MSRV compatibility, Windows support nor successful build is established. The candidate workspaces are intentionally isolated from each other and the product workspace; the shared library is a path dependency. Root workspace dependencies and toolchain are unchanged. Do not add these candidates to product dependencies until F00a/F00b gates pass. No code copied from Zed or Lapce application repositories.

Sources:
- https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml
- https://docs.rs/crate/gpui/0.2.2/source/.cargo_vcs_info.json
- https://docs.rs/crate/floem/0.2.0/source/Cargo.toml
- https://docs.rs/crate/floem/0.2.0/source/.cargo_vcs_info.json

## Deferred commands (from repository root)

First resolve and audit the existing root lockfile per README. Select a toolchain for both candidates only after resolving MSRV and native build prerequisites; do not silently change the product toolchain.

```sh
cargo run --locked -p ai-cli -- perf fixtures benchmarks/generated
cargo generate-lockfile --manifest-path apps/ui-spike/common/Cargo.toml
cargo test --locked --manifest-path apps/ui-spike/common/Cargo.toml
cargo generate-lockfile --manifest-path apps/ui-spike/gpui/Cargo.toml
cargo generate-lockfile --manifest-path apps/ui-spike/floem/Cargo.toml
cargo metadata --locked --manifest-path apps/ui-spike/gpui/Cargo.toml
cargo metadata --locked --manifest-path apps/ui-spike/floem/Cargo.toml
cargo run --locked --manifest-path apps/ui-spike/gpui/Cargo.toml --release -- benchmarks/generated
cargo run --locked --manifest-path apps/ui-spike/floem/Cargo.toml --release -- benchmarks/generated
```

Audit the resolved trees and lockfiles before committing them. These commands have **not** been run. Never point either candidate at sensitive or real project files; marker validation is not authorization or a sandbox.

## What is not yet a full F00a spike

The current spike is a first native workbench with memory-only fixture editing. JSONL persistence uses a transient on-disk offset index, not a product DB. Indexing and other file I/O remain synchronous. Pagination is not per-pixel row virtualization. Chat renders a bounded Markdown subset with source fallback; large/unsupported source is read-only; the terminal renders a strict line-local SGR subset instead of emulating ANSI. The explorer is expandable for the deterministic two-level synthetic fixture, not a general project filesystem tree or watcher. Small supported UTF-8 fixture files have independent in-memory tabs, bounded undo/redo, dirty indicators and protected close. Native adapters expose bounded keyboard editing, selection, clipboard and search/line drafts in a dedicated focus region, plus synthetic comment insertion and undo/redo/discard. Explicit refresh preserves dirty text and reports changed/missing originals; clean buffers reload. No write/save API or persistent recovery exists. Neither candidate has a production editor, IME/selection/accessibility verification, keyboard parity, clipboard, multiwindow, theme/localization, live PTY, real telemetry or inference workload. Floem and GPUI visual controls still need layout parity review. No metrics or framework selection are claimed. See docs/performance/UI_SPIKE.md for all remaining gates.
