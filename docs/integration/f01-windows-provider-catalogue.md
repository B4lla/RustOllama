# Windows product account catalogue and offline view
Base #30 `016b065e2dcf1fa0dae27c2722c4da76fb6fb242`. The existing #31/#32 product_credentials request/reply grammar is reused unchanged for status, historical and latest account pages, exact account lookup and local native profiles. The Windows host is suspended/recovery only; diagnostic, login, activation, usage and runtime requests are not synthesized. The handler is in-process; no authenticated Windows IPC listener is added.

Canonical selection pages expose one latest revision per logical session with historical state, no thread/vault/path references. Windows offline provider review retains the existing exclusive product lock, requires actual SID and ACL and opens SQL read-only (SQLite may manage sidecars). It cannot open while the daemon owns the instance. No automatic schema changes, credentials or provider requests. The subsequent UI adapter consumes this existing offline-review contract.

No builds, test execution, validation or manual CI. Lockfiles/checksums outstanding.
