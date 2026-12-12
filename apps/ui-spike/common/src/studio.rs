//! Fixture-only Skill Studio and requested tool exposure. No tool schemas,
//! executable paths, imports, network, grants or provider authority.
use crate::{composer::Composer, ComposeCommand, Key, Locale, Text};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StudioSection { #[default] Skills, Marketplace, Toolset }
impl StudioSection {
    pub const ALL: [Self;3]=[Self::Skills,Self::Marketplace,Self::Toolset];
    pub fn label(self)->Text { match self { Self::Skills=>Text::StudioSkills,Self::Marketplace=>Text::StudioMarketplace,Self::Toolset=>Text::StudioToolset } }
    pub fn id(self)->&'static str { match self { Self::Skills=>"studio-skills",Self::Marketplace=>"studio-marketplace",Self::Toolset=>"studio-toolset" } }
    pub fn items(self)->&'static [StudioItem] { match self { Self::Skills=>&StudioItem::SKILLS,Self::Marketplace=>&StudioItem::CONNECTORS,Self::Toolset=>&StudioItem::ALL } }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StudioItem { Review, Explain, TestPlan, Vercel, Stripe, Neon, Clerk, Supabase }
impl StudioItem {
    pub const SKILLS:[Self;3]=[Self::Review,Self::Explain,Self::TestPlan];
    pub const CONNECTORS:[Self;5]=[Self::Vercel,Self::Stripe,Self::Neon,Self::Clerk,Self::Supabase];
    pub const ALL:[Self;8]=[Self::Review,Self::Explain,Self::TestPlan,Self::Vercel,Self::Stripe,Self::Neon,Self::Clerk,Self::Supabase];
    pub fn index(self)->usize { match self { Self::Review=>0,Self::Explain=>1,Self::TestPlan=>2,Self::Vercel=>3,Self::Stripe=>4,Self::Neon=>5,Self::Clerk=>6,Self::Supabase=>7 } }
    pub fn is_skill(self)->bool { self.index()<Self::SKILLS.len() }
    pub fn id(self)->&'static str { match self { Self::Review=>"fixture-review",Self::Explain=>"fixture-explain",Self::TestPlan=>"fixture-test-plan",Self::Vercel=>"studio-vercel",Self::Stripe=>"studio-stripe",Self::Neon=>"studio-neon",Self::Clerk=>"studio-clerk",Self::Supabase=>"studio-supabase" } }
    pub fn label(self)->Text { match self { Self::Review=>Text::StudioReview,Self::Explain=>Text::StudioExplain,Self::TestPlan=>Text::StudioTestPlan,Self::Vercel=>Text::SettingsVercel,Self::Stripe=>Text::SettingsStripe,Self::Neon=>Text::SettingsNeon,Self::Clerk=>Text::SettingsClerk,Self::Supabase=>Text::SettingsSupabase } }
    pub fn detail(self)->Text { match self { Self::Review=>Text::StudioReviewDetail,Self::Explain=>Text::StudioExplainDetail,Self::TestPlan=>Text::StudioTestDetail,Self::Vercel=>Text::StudioVercelDetail,Self::Stripe=>Text::StudioStripeDetail,Self::Neon=>Text::StudioNeonDetail,Self::Clerk=>Text::StudioClerkDetail,Self::Supabase=>Text::StudioSupabaseDetail } }
    fn template(self)->Option<(&'static str,&'static str)> {
        match self {
            Self::Review=>Some(("Review a synthetic diff without applying changes.","# Review\n\nIdentify issues in the supplied fixture. Separate evidence from assumptions. Do not apply changes.\n")),
            Self::Explain=>Some(("Explain a synthetic source sample.","# Explain\n\nDescribe the supplied fixture in plain language. State uncertainty. Do not read other files.\n")),
            Self::TestPlan=>Some(("Draft a test plan for a synthetic fixture.","# Test plan\n\nList positive and negative cases. Do not run commands or claim that tests passed.\n")),
            _=>None,
        }
    }
}

/// Requested exposure, never effective exposure. The same three positions
/// have skill-specific labels Off/Manual/Auto and connector labels
/// Off/On-demand/Always exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Exposure { #[default] Off, OnDemand, Always }
impl Exposure {
    pub const ALL:[Self;3]=[Self::Off,Self::OnDemand,Self::Always];
    pub fn label(self,item:StudioItem)->Text {
        match (self,item.is_skill()) {
            (Self::Off,_)=>Text::StudioOff,(Self::OnDemand,true)=>Text::StudioManual,
            (Self::Always,true)=>Text::StudioAuto,(Self::OnDemand,false)=>Text::StudioOnDemand,
            (Self::Always,false)=>Text::StudioAlways,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RequestedToolset([Exposure;8]);
impl RequestedToolset {
    pub fn mode(self,item:StudioItem)->Exposure { self.0[item.index()] }
    pub fn set(&mut self,item:StudioItem,mode:Exposure) { self.0[item.index()]=mode; }
    pub fn counts(self)->(usize,usize) {
        (self.0.iter().filter(|&&m|m==Exposure::OnDemand).count(),self.0.iter().filter(|&&m|m==Exposure::Always).count())
    }
    pub fn any(self)->bool { self.0.iter().any(|&m|m!=Exposure::Off) }
    pub fn status(self,locale:Locale)->String {
        let (lazy,always)=self.counts();
        format!("{}: {} · {}: {} · {}: 0",locale.text(Text::StudioRequestedLazy),lazy,
            locale.text(Text::StudioRequestedAlways),always,locale.text(Text::StudioEffective))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StudioCommand { Section(StudioSection), Inspect(StudioItem), Back, Mode(StudioItem,Exposure), RequestRevert, ConfirmRevert, CancelRevert }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StudioToken { pub revision:u64, pub item:StudioItem }

pub(crate) struct Studio {
    pub section:StudioSection,
    pub detail:Option<StudioItem>,
    pub revision:u64,
    drafts:[Option<Composer>;3],
    pub reverting:bool,
}
impl Default for Studio {
    fn default()->Self { Self {section:StudioSection::Skills,detail:None,revision:0,drafts:std::array::from_fn(|_|None),reverting:false} }
}
impl Studio {
    pub fn advance(&mut self)->bool {
        let Some(next)=self.revision.checked_add(1) else {return false;};
        self.revision=next;true
    }
    pub fn reset_view(&mut self) { let _=self.advance();self.section=StudioSection::Skills;self.detail=None;self.reverting=false; }
    fn draft(&self,item:StudioItem)->Option<&Composer> { self.drafts.get(item.index())?.as_ref() }
    fn draft_mut(&mut self,item:StudioItem)->Option<&mut Composer> { self.drafts.get_mut(item.index())?.as_mut() }
    pub fn dirty(&self,item:StudioItem)->bool {
        self.draft(item).zip(item.template()).is_some_and(|(d,(_,body))|d.body_text()!=body)
    }
    pub fn any_dirty(&self)->bool { StudioItem::SKILLS.into_iter().any(|i|self.dirty(i)) }
    pub fn edit_token(&self)->Option<StudioToken> {
        if self.section!=StudioSection::Skills || self.reverting || self.revision==u64::MAX {return None;}
        let item=self.detail?;
        self.draft(item)?;
        Some(StudioToken {revision:self.revision,item})
    }
    pub fn body_excerpt(&self)->String { self.detail.and_then(|i|self.draft(i)).map_or_else(String::new,Composer::excerpt) }
    pub fn selected_text(&self,token:StudioToken)->Option<String> {
        if self.edit_token()!=Some(token) {return None;}
        self.draft(token.item)?.selected_text().map(str::to_owned)
    }
    pub fn key(&mut self,token:StudioToken,key:Key<'_>)->bool {
        if self.edit_token()!=Some(token) {return false;}
        if !self.draft_mut(token.item).is_some_and(|d|d.key(key)) {return false;}
        self.advance()
    }
    pub fn portable(&self,token:StudioToken)->Option<String> {
        if self.edit_token()!=Some(token) {return None;}
        let (description,_)=token.item.template()?;
        let body=self.draft(token.item)?.body_text();
        if body.trim().is_empty() {return None;}
        // Fixed ASCII metadata, no arbitrary YAML, no manifest or scripts.
        Some(format!("---\nname: {}\ndescription: {}\n---\n\n{}",token.item.id(),description,body))
    }
    pub fn allowed(&self,command:StudioCommand,composer:&Composer)->bool {
        if self.revision==u64::MAX {return false;}
        if self.reverting {return matches!(command,StudioCommand::ConfirmRevert|StudioCommand::CancelRevert);}
        match command {
            StudioCommand::Section(section)=>section!=self.section || self.detail.is_some(),
            StudioCommand::Inspect(item)=>self.detail.is_none() && self.section.items().contains(&item),
            StudioCommand::Back=>self.detail.is_some(),
            StudioCommand::Mode(item,mode)=>self.section==StudioSection::Toolset && self.detail==Some(item)
                && composer.enabled(ComposeCommand::Exposure(item,mode)),
            StudioCommand::RequestRevert=>self.section==StudioSection::Skills && self.detail.is_some_and(|i|self.dirty(i)),
            StudioCommand::ConfirmRevert|StudioCommand::CancelRevert=>false,
        }
    }
    pub fn apply(&mut self,command:StudioCommand,composer:&mut Composer)->bool {
        if !self.allowed(command,composer) || !self.advance() {return false;}
        match command {
            StudioCommand::Section(section)=>{self.section=section;self.detail=None;}
            StudioCommand::Inspect(item)=>{
                if self.section==StudioSection::Skills {
                    let Some((_,body))=item.template() else {return false;};
                    let Some(slot)=self.drafts.get_mut(item.index()) else {return false;};
                    if slot.is_none() {*slot=Some(Composer::from_body(body));}
                }
                self.detail=Some(item);
            }
            StudioCommand::Back=>self.detail=None,
            StudioCommand::Mode(item,mode)=>return composer.apply(ComposeCommand::Exposure(item,mode)),
            StudioCommand::RequestRevert=>self.reverting=true,
            StudioCommand::CancelRevert=>self.reverting=false,
            StudioCommand::ConfirmRevert=>{
                let Some(item)=self.detail else {return false;};
                let Some((_,body))=item.template() else {return false;};
                let Some(slot)=self.drafts.get_mut(item.index()) else {return false;};
                *slot=Some(Composer::from_body(body));self.reverting=false;
            }
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_ids_are_unique_and_portable_metadata_is_fixed() {
        let mut ids=std::collections::HashSet::new();
        for item in StudioItem::ALL {assert!(ids.insert(item.id()));}
        let mut s=Studio::default();let mut c=Composer::default();
        assert!(s.apply(StudioCommand::Inspect(StudioItem::Review),&mut c));
        let token=s.edit_token().expect("edit");
        let text=s.portable(token).expect("portable");
        assert!(text.starts_with("---\nname: fixture-review\ndescription: "));
        assert!(!text.contains("scripts:"));
        assert!(s.key(token,Key::SelectAll));
        let token=s.edit_token().expect("edit");
        assert!(s.key(token,Key::Backspace));
        assert!(s.portable(s.edit_token().expect("edit")).is_none());
    }
    #[test]
    fn draft_survives_view_changes_and_revert_requires_confirmation() {
        let mut s=Studio::default();let mut c=Composer::default();
        assert!(s.apply(StudioCommand::Inspect(StudioItem::Explain),&mut c));
        let token=s.edit_token().expect("edit");
        assert!(s.key(token,Key::Insert("extra")));
        assert!(!s.key(token,Key::Insert("stale")));
        assert!(s.any_dirty());
        s.reset_view();
        assert!(s.apply(StudioCommand::Inspect(StudioItem::Explain),&mut c));
        assert!(s.body_excerpt().contains("extra"));
        assert!(!s.apply(StudioCommand::ConfirmRevert,&mut c));
        assert!(s.apply(StudioCommand::RequestRevert,&mut c));
        assert!(s.edit_token().is_none());
        assert!(s.apply(StudioCommand::CancelRevert,&mut c));
        assert!(s.any_dirty());
        assert!(s.apply(StudioCommand::RequestRevert,&mut c));
        assert!(s.apply(StudioCommand::ConfirmRevert,&mut c));
        assert!(!s.any_dirty());
    }
    #[test]
    fn requested_modes_never_enable_actual_tools_and_are_scoped() {
        let mut s=Studio::default();let mut c=Composer::default();
        assert!(!s.apply(StudioCommand::Inspect(StudioItem::Stripe),&mut c));
        assert!(s.apply(StudioCommand::Section(StudioSection::Toolset),&mut c));
        assert!(s.apply(StudioCommand::Inspect(StudioItem::Stripe),&mut c));
        assert!(!s.apply(StudioCommand::Mode(StudioItem::Neon,Exposure::Always),&mut c));
        assert!(s.apply(StudioCommand::Mode(StudioItem::Stripe,Exposure::OnDemand),&mut c));
        assert_eq!(c.exposure(StudioItem::Stripe),Exposure::OnDemand);
        assert!(c.has_draft());
        assert!(c.toolset_status(Locale::En).ends_with(": 0"));
        assert!(s.apply(StudioCommand::Mode(StudioItem::Stripe,Exposure::Off),&mut c));
        assert!(!c.has_draft());
    }
}
