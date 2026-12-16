# Owner-bound project schedule view

Build feature `linux-scheduler-project-view` on ai-daemon. The view links
the F01 live catalog to the already imported F16 scheduler journal. It
derives owner/workspace/project from the authenticated Linux UID instead
of accepting scope IDs from the CLI. The product lease is retained while
the existing F16 editor lock and verified read-only journal are used.
Both roots must be private, existing, and disjoint. Missing locks and
mismatched or retired project scopes fail closed.

Queries return versioned JSON, metadata only, for jobs, occurrences and
history. The operator still selects an existing laboratory root. This is
not a canonical F01 root binding, IPC, a live service, or authorization
to execute or restore a task. No prompts, results or credential material
are returned. No new SQL schema or dependencies introduced. Physical
workers and global policy remain gated.

Tests written, not executed:
```sh
cargo test -p ai-persistence --features tool-scope --test catalog
cargo test -p ai-daemon --features linux-scheduler-project-view --test scheduler_project_view
```

The previous #5 import added external dependencies while keeping the
baseline Cargo.lock. Re-resolve and verify it before using --locked.
No CI or builds run in this increment.
