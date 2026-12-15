# F01 Windows principal / Codex runtime integration

The PR 11 implementation adds the candidate `crates/persistence/migrations/0045_windows_provider_owner.sql` after F01's 0044 credential journal migration. This branch is still based on F01 v12. **Do not run the SQL manually** or bypass schema checks. The merge owner must incorporate it in F01's ordered migration array (renumber if another migration has taken 0045), exact schema verification, backup inventory and restore policy. A restored SID binding is metadata, not permission to move credentials or trust a rollback.

- Retain the single F01 Instance writer lease. Linux keeps its UID binding; Windows uses an immutable owner ID derived from the verified SID, never a fake UID. The candidate migration prohibits both bindings and cross-owner credential journal birth.
- Only a fresh Windows instance may register. No automatic migration of a Linux-bound DB or existing unbound chat history.
- Windows runtime requires pre-reviewed private local directories (including an empty protected `codex-authority` directory for provisioning), pinned installed PowerShell, native credential backend and an independent installation identity. No credentials in SQLite or application backups.
- Build feature `windows-codex-store` enables explicit **suspended** lab init/inventory routes; they do not activate or launch inference. No operating system store has been modified in development.
- Chat operations are shared and owner-scoped in the same SQL transaction. Startup recovery retires queued provider prompts and unfinished provider runs without replay after independent worker cleanup review.
- Still required: reconcile all F01 schema/backup/restore checks and other principal-specific APIs with Windows, native IPC/peer SID and UI, concrete session observer and conversation authority. The F01 runtime still cannot be used end-to-end before those gates.
- Tests in this branch are source only, not executed. The v12 fixture uses minimal broker tables to exercise the candidate migration, not full product migration verification.
