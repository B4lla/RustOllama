# F11 browser on common F01/F07/F17

Source #16 e3eea03f9d9baf9414089b71777ef87d11f9df54. Import the reviewed browser receipt/workbench, fetch
contracts, local/loopback/HTML source, fragment and search projection,
F07 browser context ledger, explicit same-UID browser RPC and Windows
owned offline process, CLI operations and WebView2 helper. Browser scope
is resolved from the live F01 session, conversation and project; the
existing diagnostic/delegation IPC and marketplace domain narrowing
are retained. The daemon's browser commands are opt-in and separate
from diagnostic IPC; imported content is inert, not authority to fetch,
execute JavaScript, or add content to a model.

Do not introduce a context-engine -> agent-core -> context-engine
Cargo cycle: the source resident/browser inference bridge is deferred
until the common prompt boundary can accept reviewed context without
that dependency. No automatic browser startup, public endpoint, or
unreviewed model access. The Windows owned session is not OS principal
authentication. Native WebView2 builds, live HTTPS and F01 migrations,
inference adapter, UI/IPC and lockfile/checksums remain pending.

```sh
cargo test -p ai-tool-broker
cargo test -p ai-context-engine --features browser-context-lab
cargo test -p ai-cli
cargo test -p ai-daemon --features browser-session-lab
cargo test -p ai-persistence --test sessions
```
No compilation, tests or CI run.
