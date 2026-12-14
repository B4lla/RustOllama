//! Bounded laboratory tool contract; validation is not filesystem containment.
use ai_tool_broker::Action;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_WIRE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolKind {
    Read,
    Search,
    Replace,
    Test,
    Create,
    Command,
    GitInspect,
    GitMutation,
}
impl ToolKind {
    pub fn requires_review(self) -> bool {
        matches!(
            self,
            Self::Create | Self::Command | Self::GitInspect | Self::GitMutation
        )
    }
    pub fn invalidates_tests(self) -> bool {
        matches!(
            self,
            Self::Replace | Self::Create | Self::Command | Self::GitMutation
        )
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Search => "search",
            Self::Replace => "replace",
            Self::Test => "test",
            Self::Create => "create",
            Self::Command => "command",
            Self::GitInspect => "git_inspect",
            Self::GitMutation => "git_mutation",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "tool",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ToolCall {
    Read(ReadArgs),
    Search(SearchArgs),
    Replace(ReplaceArgs),
    Test(TestArgs),
    Create(CreateArgs),
    Command(ProfileArgs),
    GitInspect(ProfileArgs),
    GitMutation(ProfileArgs),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadArgs {
    pub path: String,
    pub start_line: u32,
    pub lines: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    pub path: String,
    pub needle: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaceArgs {
    pub path: String,
    pub expected_sha256: String,
    pub content: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestArgs {
    pub profile: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    pub path: String,
    pub content: String,
}
/// A host-reviewed profile, not a command line, URL, refspec, or executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileArgs {
    pub profile: String,
}

pub(crate) fn profile_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolError {
    Size,
    Schema,
    Path,
    Range,
    Argument,
    Hash,
    Disabled,
}

pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn path_ok(path: &str) -> bool {
    // Deliberately narrow portable relative paths. F04 must still validate OS handles.
    !path.is_empty()
        && path.len() <= 1024
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.starts_with('.')
                && !segment.ends_with('.')
                && !segment.ends_with(' ')
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                && !matches!(
                    segment
                        .split('.')
                        .next()
                        .unwrap_or("")
                        .to_ascii_uppercase()
                        .as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                )
        })
}
impl ToolCall {
    pub fn parse(raw: &str) -> Result<Self, ToolError> {
        if raw.len() > MAX_WIRE_BYTES {
            return Err(ToolError::Size);
        }
        let call: Self = serde_json::from_str(raw).map_err(|_| ToolError::Schema)?;
        call.validate()?;
        Ok(call)
    }
    pub fn kind(&self) -> ToolKind {
        match self {
            Self::Read(_) => ToolKind::Read,
            Self::Search(_) => ToolKind::Search,
            Self::Replace(_) => ToolKind::Replace,
            Self::Test(_) => ToolKind::Test,
            Self::Create(_) => ToolKind::Create,
            Self::Command(_) => ToolKind::Command,
            Self::GitInspect(_) => ToolKind::GitInspect,
            Self::GitMutation(_) => ToolKind::GitMutation,
        }
    }
    pub fn action(&self) -> Action {
        match self.kind() {
            ToolKind::Read | ToolKind::Search | ToolKind::GitInspect => Action::Read,
            ToolKind::Replace | ToolKind::Create => Action::Write,
            ToolKind::Test | ToolKind::Command => Action::Execute,
            ToolKind::GitMutation => Action::GitMutation,
        }
    }
    pub fn external_profile(&self) -> Option<&str> {
        match self {
            Self::Command(a) | Self::GitInspect(a) | Self::GitMutation(a) => Some(&a.profile),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<(), ToolError> {
        let path = match self {
            Self::Read(a) => {
                if a.start_line == 0
                    || !(1..=4096).contains(&a.lines)
                    || a.start_line.checked_add(a.lines - 1).is_none()
                {
                    return Err(ToolError::Range);
                }
                Some(&a.path)
            }
            Self::Search(a) => {
                if a.needle.is_empty() || a.needle.len() > 1024 || a.needle.contains('\0') {
                    return Err(ToolError::Argument);
                }
                Some(&a.path)
            }
            Self::Replace(a) => {
                if a.expected_sha256.len() != 64
                    || !a
                        .expected_sha256
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                {
                    return Err(ToolError::Hash);
                }
                if a.content.len() > 32 * 1024 || a.content.contains('\0') {
                    return Err(ToolError::Size);
                }
                Some(&a.path)
            }
            Self::Create(a) => {
                if a.content.len() > 32 * 1024 || a.content.contains('\0') {
                    return Err(ToolError::Size);
                }
                Some(&a.path)
            }
            Self::Command(a) | Self::GitInspect(a) | Self::GitMutation(a) => {
                if !profile_ok(&a.profile) {
                    return Err(ToolError::Argument);
                }
                None
            }
            Self::Test(a) => {
                if a.profile.is_empty()
                    || a.profile.len() > 128
                    || !a
                        .profile
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                {
                    return Err(ToolError::Argument);
                }
                None
            }
        };
        if path.is_some_and(|p| !path_ok(p)) {
            return Err(ToolError::Path);
        }
        Ok(())
    }
    /// Typed serialization normalizes key order/whitespace; this is version-local, not a wire standard.
    pub fn fingerprint(&self) -> Result<[u8; 32], ToolError> {
        self.validate()?;
        serde_json::to_vec(self)
            .map(|v| digest(&v))
            .map_err(|_| ToolError::Schema)
    }
}
