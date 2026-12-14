# F06b/F06c conversation coordinator

Run-scoped coordinator for the trusted host. It binds structured responses to the active Harness turn, prevents late model frames after an ask or final response, groups historical blocks in stable turn order, exposes scoped read/copy/checklist/question operations and hands a submitted form back to the host exactly once through the existing broker resume path. A separate per-run memory/turn cap is provisional. No database or provider write; historical views do not restore permission or broker state.

Three additional regression tests cover two turns and resume, foreign scope/owner, and stale checklist revisions. Not compiled or executed here. Native UI, durable storage, IPC, actual adapter delivery and crash-safe delivery acknowledgement remain open.
