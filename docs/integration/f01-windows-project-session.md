# F01 Windows canonical project/session metadata and selection

Base #30 `98e4ff1127872bfecfdda00fb7408c45b1eb5136`. The Windows adapter uses existing F01 tables, foreign keys, tombstones and immutable bindings. SQL selectors are adapted from the Linux queries to use the SID binding; no alternate catalog or fake UID. Scope decoding is shared.

The product owner can create, rename and enumerate workspace/project metadata and create project-bound chat/session records in one transaction. Additional sessions and logical close use the existing lifecycle constraints. Mutations require the retained suspended broker, no dispatch hold and checked SID/ACL; reads remain available during recovery. Registration and exact account review now resolve the actual live session scope from F01, not a caller-supplied project/workspace tuple, and recheck after native/broker work. Account epochs remain principal-wide, not session grants.

No physical workspace path authority, provider_session_binding, managed process, conversation history ingestion, IPC or UI is enabled by this change. Local session close is metadata-only, not proof of process stop. Project retirement and deletion remain pending. No new migration or dependencies. No compilation, test execution, validation or manual CI. Lockfiles/checksums outstanding.
