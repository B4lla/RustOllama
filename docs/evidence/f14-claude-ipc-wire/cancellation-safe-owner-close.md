# Borrowed owner close and final Windows preflight

Service::finish_account_switch, Service::close and RecoveryService::close now borrow an Option<Self> owner slot rather than consume an unresolved service in the async function arguments. The readiness check and ownership move occur synchronously on the first poll, and only after stop/quiescence or resolved recovery. An unpolled/cancelled future or refused gate leaves the caller's slot intact. After quiescence, cancellation during SQLite close may lose the handoff but does not abandon a live session. Callers must migrate to the borrowed-slot API; no automatic reopen or credential transfer.

The Windows external foreground adapter now rechecks the exact profile, both AppData directories, runtime installation, workspace, hash, owner/store and persistent fence after marker publication, immediately before starting the process. A failure leaves the marker in place for explicit recovery. No concrete Windows Access implementation is claimed.

One owner-slot regression written (drop counter, cancellation before poll, refusal and successful take). Not executed. No dependency or lockfile change, no compile or CI.
