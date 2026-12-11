# F07 · Native context inspector

Isolated GPUI 0.2.2 candidate, matching PR #3's pinned candidate. Not a
selection of the final toolkit. The toolkit-neutral controller lives in
`ai_context_engine::selection::panel_view` and is usable from Floem too.

The component uses the real F07 dashboard (not ContextPlan synthetic refs).
It provides overview, model/slot/effective limits, measured/unknown/over-budget
occupancy, categories, included files and instructions/skills, source paths,
line ranges, versions, previous/next and refresh. English/Spanish and
light/dark palette are supplied by the host.

## Embed

Instantiate `ContextPanel::new(source, Language::Spanish, Palette::DARK)`
in a GPUI entity. Call `refresh(cx)` when the authorized session is ready
and `invalidate(cx)` synchronously on logout, revocation, project/chat switch
or host lease loss. A host retains the authoritative durable session and
implements `PanelSource` by delegating to `capture_included`,
`dashboard_page`, or F10 `capture_with_skills` / `skill_panel_page`.
`SessionSource` is an owned read-only adapter for an authorized local Session.

Never expose a Cursor to IPC or infer authority from a row. The component
has no model calls, filesystem access, background processes, provider calls,
or mutation controls. A host must move slow authorization/database work off
the render thread before product integration. Refresh/navigation are explicit
and paint itself is I/O-free. No production transport is provided.

## Verification

```sh
cargo test --locked -p ai-context-engine --test panel_view
cargo check --manifest-path apps/ui-spike/context-panel/Cargo.toml --all-targets
cargo run --manifest-path apps/ui-spike/context-panel/Cargo.toml --example preview
```

The standalone preview is explicitly labeled synthetic; its engine generates the dashboard and no tokenizer receipt is fabricated. This separate native candidate has its own dependency resolution; review and
version its lockfile when the UI toolkit is selected. No GUI build or
visual acceptance claimed yet. Integrate with the workbench after reconciling
PR #3, and connect F01/F06 authority/notifications before enabling product
data. Do not send private context over the diagnostic IPC.
