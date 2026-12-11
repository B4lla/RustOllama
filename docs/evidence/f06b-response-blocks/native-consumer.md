# F06b/F06c native consumer increment

Implemented in agent-core: literal code blocks, bounded declarative file-change previews, exact revision/owner clipboard payloads, broker-backed live question view and edits, and read-only run-level tool history sourced from verified harness records. The file previews are not patches and no model data can execute a command. No clipboard access, file mutation, provider submission or native renderer is performed by this crate.

Four regression tests added; not executed in this connector environment. Run `cargo test -p ai-agent-core --test response_blocks` and `cargo check -p ai-agent-core`. Native UI wiring, persisted conversations, actual provider delivery, live tool output, and cross-branch integration remain pending. No new dependencies or SQL migrations.
