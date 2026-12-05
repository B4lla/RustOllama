//! F01 storage foundation. No listener or cross-user authentication is provided.
//! All calls are trusted in-process calls. The instance owns the database lease.
mod events;
mod cursors;
mod product;
mod settings;
mod storage;

pub use events::{EventRecord, RecoveryReport};
pub use product::ProductPreferences;
pub use settings::{Language, PortablePreferences, Scope, Setting, SettingKey, Theme};
pub use storage::{Instance, Status, restore_new};

use std::{error::Error, fmt, io};

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Sql(sqlx::Error),
    Busy,
    UnsafePath,
    MissingDatabase,
    UnsupportedSchema(i64),
    InvalidScope,
    InvalidEvent,
    IntegerRange,
    Integrity,
}

// Deliberately do not render DB statements, values, or filesystem paths.
impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(_) => f.write_str("storage I/O failed"),
            Self::Sql(_) => f.write_str("SQLite operation failed"),
            Self::Busy => f.write_str("data directory already leased"),
            Self::UnsafePath => f.write_str("unsafe or unsupported storage path"),
            Self::MissingDatabase => f.write_str("database does not exist; initialize explicitly"),
            Self::UnsupportedSchema(v) => write!(f, "unsupported schema version: {v}"),
            Self::InvalidScope => f.write_str("invalid or missing configuration scope"),
            Self::InvalidEvent => f.write_str("invalid event identity, sequence, version or state"),
            Self::IntegerRange => f.write_str("integer outside SQLite range"),
            Self::Integrity => f.write_str("database integrity or schema check failed"),
        }
    }
}
impl Error for StoreError {}
impl From<io::Error> for StoreError {
    fn from(value: io::Error) -> Self { Self::Io(value) }
}
impl From<sqlx::Error> for StoreError {
    fn from(value: sqlx::Error) -> Self { Self::Sql(value) }
}

pub type Result<T> = std::result::Result<T, StoreError>;
