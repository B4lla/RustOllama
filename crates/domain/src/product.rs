//! A1–A5, approved 2026-12-05. Non-overridable product restrictions.
//! These constants do not represent installed services, grants or capabilities.
pub const NAME: &str = "Rust AI";
pub const DISTRIBUTION: &str = "private";
pub const LICENSE: &str = "Apache-2.0";
pub const CODEX_MODE: &str = "subscription";
pub const CLAUDE_MODE: &str = "subscription";
pub const LOCAL_GIT_DEFAULT: bool = true;
pub const AUTOSTART_CONFIGURABLE: bool = true;
pub const ADDITIONAL_API_BUDGET_EUR: u32 = 0;
pub const BILLABLE_API_ENABLED: bool = false;
pub const AUTO_PAID_FALLBACK: bool = false;
pub const AUTO_PUSH: bool = false;
pub const CONNECTOR_POLICY: &str = "ask";
pub const EXTERNAL_WRITE_CONFIRMATION: bool = true;
pub const HISTORY_RETENTION: &str = "until_manual_deletion";
pub const BACKUPS_ENABLED_REQUIRED: bool = true;
pub const BACKUP_TARGET: &str = "local";
pub const BACKUP_ENCRYPTION_REQUIRED: bool = true;
pub const BACKUP_EXCLUDE_SECRETS: bool = true;
pub const CONTINUE_ACTIVE_TASKS_ON_UI_CLOSE: bool = true;
