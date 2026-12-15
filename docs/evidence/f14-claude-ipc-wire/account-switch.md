# Explicit account switch (Linux daemon)

Development only. Trusted local UI selects a different registered account and a fresh epoch in the same scope. Call begin_account_switch; stop admission even when shutdown reports an error, keep ownership and drain/reconcile until quiescent. finish_account_switch refuses to release an unresolved service and returns it intact. On success it yields a single-use SwitchReady; open or pinned::open_after_switch reopens the exact account through the existing fresh catalog/authority checks and new broker. Failed authentication does not select another account. No session, approval, transcript or credential is carried over. A competing local owner can acquire the lease between close and open; the new open must then fail normally. This is not a continuous atomic account switch.

Active and retired profile homes are excluded as unrelated workspace/managed settings sources; prepared launch rejects workspaces/executables overlapping other active profiles and catalog selection also rejects retired homes. These are path checks, not OS credential-store isolation.

Added regression tests for request identity/scope and cross-profile inventory. No tests, builds or manual CI executed. Native launcher, native login/logout, real UI gesture source, Windows and actual Claude execution remain pending. No changes to Codex or provider usage limits.
