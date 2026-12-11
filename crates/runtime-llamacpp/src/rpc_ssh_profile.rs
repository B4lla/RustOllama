//! Explicit SSH liveness policy for the opt-in lab transport; never auto-selected.
use serde::Deserialize;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshLiveness {
    #[default]
    Standard,
    Quick,
}

impl SshLiveness {
    pub const MISSES: u8 = 2;

    pub fn interval(self) -> u8 {
        match self {
            Self::Standard => 3,
            Self::Quick => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Quick => "quick",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_is_default_and_quick_is_explicit() {
        assert_eq!(SshLiveness::default(), SshLiveness::Standard);
        assert_eq!(SshLiveness::Standard.interval(), 3);
        assert_eq!(SshLiveness::Quick.interval(), 1);
        assert_eq!(SshLiveness::MISSES, 2);
        assert_eq!(SshLiveness::Standard.label(), "standard");
        assert_eq!(SshLiveness::Quick.label(), "quick");
        assert!(matches!(
            serde_json::from_str::<SshLiveness>("\"quick\""),
            Ok(SshLiveness::Quick)
        ));
        assert!(serde_json::from_str::<SshLiveness>("\"automatic\"").is_err());
    }
}
