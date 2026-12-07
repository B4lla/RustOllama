//! Native settings/catalog projection. No discovery, credentials, connection,
//! runtime, filesystem changes or permission grants are possible here.
use crate::{LayoutCommand, Locale, Theme, Text,ChatMode,session::Checkpoint};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsSection { #[default] Appearance, Models, Providers, Connectors, Privacy, Lifecycle, Sessions }
impl SettingsSection {
    pub const ALL: [Self;7] = [Self::Appearance,Self::Models,Self::Providers,Self::Connectors,Self::Privacy,Self::Lifecycle,Self::Sessions];
    pub fn id(self)->&'static str{match self{
        Self::Appearance=>"settings-appearance",Self::Models=>"settings-models",Self::Providers=>"settings-providers",
        Self::Connectors=>"settings-connectors",Self::Privacy=>"settings-privacy",Self::Lifecycle=>"settings-lifecycle",Self::Sessions=>"settings-sessions",
    }}
    pub fn label(self) -> Text {
        match self { Self::Appearance=>Text::SettingsAppearance,Self::Models=>Text::SettingsModels,
            Self::Providers=>Text::SettingsProviders,Self::Connectors=>Text::SettingsConnectors,
            Self::Privacy=>Text::SettingsPrivacy,Self::Lifecycle=>Text::SettingsLifecycle,Self::Sessions=>Text::SettingsSessions }
    }
    pub fn entries(self) -> &'static [CatalogEntry] {
        use CatalogEntry::*;
        match self {
            Self::Appearance|Self::Sessions=>&[],
            Self::Models=>&[LocalLibrary,GgufImport,OllamaCatalog,HuggingFace],
            Self::Providers=>&[LocalInference,Codex,Claude],
            Self::Connectors=>&[Vercel,Stripe,Neon,Clerk,Supabase],
            Self::Privacy=>&[PermissionPolicy,ApiBudget,HistoryRetention,Backups],
            Self::Lifecycle=>&[Autostart,ContinueTasks,PrivateDistribution],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogEntry {
    LocalLibrary,GgufImport,OllamaCatalog,HuggingFace,LocalInference,Codex,Claude,
    Vercel,Stripe,Neon,Clerk,Supabase,PermissionPolicy,ApiBudget,HistoryRetention,Backups,
    Autostart,ContinueTasks,PrivateDistribution,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogStatus { Unknown, NotConnected, PolicyOnly }
impl CatalogStatus {
    pub fn label(self) -> Text {
        match self { Self::Unknown=>Text::SettingsUnknown,Self::NotConnected=>Text::SettingsNotConnected,Self::PolicyOnly=>Text::SettingsPolicyOnly }
    }
}
impl CatalogEntry {
    pub fn title(self) -> Text {
        use CatalogEntry::*;
        match self {
            LocalLibrary=>Text::SettingsLocalLibrary,GgufImport=>Text::SettingsGguf,OllamaCatalog=>Text::SettingsOllama,
            HuggingFace=>Text::SettingsHuggingFace,LocalInference=>Text::ComposeLocal,Codex=>Text::ComposeCodex,Claude=>Text::ComposeClaude,
            Vercel=>Text::SettingsVercel,Stripe=>Text::SettingsStripe,Neon=>Text::SettingsNeon,Clerk=>Text::SettingsClerk,Supabase=>Text::SettingsSupabase,
            PermissionPolicy=>Text::SettingsAsk,ApiBudget=>Text::SettingsBudget,HistoryRetention=>Text::SettingsRetention,
            Backups=>Text::SettingsBackup,Autostart=>Text::SettingsAutostart,ContinueTasks=>Text::SettingsContinue,PrivateDistribution=>Text::SettingsPrivate,
        }
    }
    pub fn status(self) -> CatalogStatus {
        use CatalogEntry::*;
        match self {
            LocalLibrary|GgufImport|LocalInference=>CatalogStatus::Unknown,
            OllamaCatalog|HuggingFace|Codex|Claude|Vercel|Stripe|Neon|Clerk|Supabase=>CatalogStatus::NotConnected,
            _=>CatalogStatus::PolicyOnly,
        }
    }
    pub fn detail(self) -> Text {
        use CatalogEntry::*;
        match self {
            LocalLibrary=>Text::SettingsLibraryDetail,GgufImport=>Text::SettingsGgufDetail,
            OllamaCatalog|HuggingFace=>Text::SettingsRegistryDetail,LocalInference=>Text::SettingsRuntimeDetail,
            Codex|Claude=>Text::SettingsSubscriptionDetail,
            Vercel|Stripe|Neon|Clerk|Supabase=>Text::SettingsConnectorDetail,
            PermissionPolicy=>Text::SettingsAskDetail,ApiBudget=>Text::SettingsBudgetDetail,
            HistoryRetention=>Text::SettingsRetentionDetail,Backups=>Text::SettingsBackupDetail,
            Autostart=>Text::SettingsAutostartDetail,ContinueTasks=>Text::SettingsContinueDetail,
            PrivateDistribution=>Text::SettingsPrivateDetail,
        }
    }
    pub fn gate(self) -> &'static str {
        use CatalogEntry::*;
        match self {
            LocalLibrary|GgufImport|OllamaCatalog|HuggingFace=>"F03",
            LocalInference=>"F02",
            Codex|Claude=>"F12 / A2",
            Vercel|Stripe|Neon|Clerk|Supabase=>"F10 / A3",
            PermissionPolicy=>"A3",ApiBudget=>"A2",HistoryRetention|Backups=>"A4",
            Autostart|ContinueTasks=>"A5",PrivateDistribution=>"A1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsCommand {
    Section(SettingsSection), Inspect(CatalogEntry), Back,
    Theme(Theme), Locale(Locale), Layout(LayoutCommand), ChatMode(ChatMode), ResetAppearance,
    ScanSessions, PreviewSession(u8),
}
#[derive(Default)]
pub(crate) struct Settings {
    pub section: SettingsSection,
    pub detail: Option<CatalogEntry>,
    pub revision: u64,
    pub checkpoints:Option<Vec<Checkpoint>>,
    pub checkpoint_failed:bool,
    pub checkpoint_preview:Option<u8>,
}
impl Settings {
    pub fn advance(&mut self) -> bool {
        let Some(next)=self.revision.checked_add(1) else { return false; };
        self.revision=next;
        true
    }
    pub fn clear_checkpoints(&mut self){
        self.checkpoints=None;self.checkpoint_failed=false;self.checkpoint_preview=None;
    }
    pub fn reset_view(&mut self) {
        let _=self.advance();
        self.section=SettingsSection::Appearance;
        self.detail=None;
        self.clear_checkpoints();
    }
    pub fn navigation_allowed(&self, command: SettingsCommand) -> bool {
        if self.revision==u64::MAX { return false; }
        match command {
            SettingsCommand::Section(section)=>section!=self.section || self.detail.is_some() || self.checkpoint_preview.is_some(),
            SettingsCommand::Inspect(entry)=>self.detail.is_none() && self.section.entries().contains(&entry),
            SettingsCommand::Back=>self.detail.is_some()||self.checkpoint_preview.is_some(),
            _=>false,
        }
    }
    pub fn navigate(&mut self, command: SettingsCommand) -> bool {
        if !self.navigation_allowed(command) || !self.advance() { return false; }
        match command {
            SettingsCommand::Section(section)=>{ self.section=section; self.detail=None; self.clear_checkpoints(); }
            SettingsCommand::Inspect(entry)=>self.detail=Some(entry),
            SettingsCommand::Back=>{self.detail=None;self.checkpoint_preview=None;},
            _=>return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_is_grouped_without_duplicate_ids_and_has_localized_details() {
        let mut seen=std::collections::HashSet::new();
        for section in SettingsSection::ALL {
            for &entry in section.entries() {
                assert!(seen.insert(entry));
                assert!(!entry.gate().is_empty());
                for locale in [Locale::En,Locale::Es] {
                    assert!(!locale.text(entry.title()).is_empty());
                    assert!(!locale.text(entry.detail()).is_empty());
                    assert!(!locale.text(entry.status().label()).is_empty());
                }
            }
        }
        assert_eq!(seen.len(),19);
    }
    #[test]
    fn no_catalog_entry_claims_availability_or_authority() {
        assert_eq!(CatalogEntry::LocalLibrary.status(),CatalogStatus::Unknown);
        assert_eq!(CatalogEntry::Codex.status(),CatalogStatus::NotConnected);
        assert_eq!(CatalogEntry::Stripe.status(),CatalogStatus::NotConnected);
        assert_eq!(CatalogEntry::ApiBudget.status(),CatalogStatus::PolicyOnly);
        assert_eq!(CatalogEntry::Backups.status(),CatalogStatus::PolicyOnly);
    }
    #[test]
    fn navigation_rejects_cross_section_and_stale_detail() {
        let mut s=Settings::default();
        assert!(!s.navigate(SettingsCommand::Inspect(CatalogEntry::Stripe)));
        assert!(s.navigate(SettingsCommand::Section(SettingsSection::Connectors)));
        assert!(s.navigate(SettingsCommand::Inspect(CatalogEntry::Stripe)));
        assert!(!s.navigate(SettingsCommand::Inspect(CatalogEntry::Neon)));
        assert!(s.navigate(SettingsCommand::Back));
        assert!(s.navigate(SettingsCommand::Inspect(CatalogEntry::Neon)));
        s.reset_view();
        assert_eq!(s.section,SettingsSection::Appearance);
        assert!(s.detail.is_none());
        s.revision=u64::MAX;
        assert!(!s.navigate(SettingsCommand::Section(SettingsSection::Models)));
    }
}
