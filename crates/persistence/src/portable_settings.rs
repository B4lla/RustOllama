//! D19/D140: portable allowlisted settings and atomic owner-scoped import.
//! No credentials, account IDs, paths, commands or permission-policy fields.
//! Advanced fields apply only when the coordinated schema is installed.
use crate::{Instance,PreferenceScope,Setting,SettingKey,Theme,Language,PortablePreferences,ResolvedPreference,StoreError};
use serde::{Serialize,Deserialize};
use sha2::{Digest,Sha256};
use sqlx::{Sqlite,Transaction};
mod advanced;
pub mod execution;
pub mod reset;
pub mod named_profiles;
pub use advanced::{AdvancedValue,AdvancedDiff};
const MAX_JSON:usize=16*1024;
#[derive(Debug)]
pub enum Error{Invalid,Unsupported,Denied,Stale,Unreviewed,Store(StoreError)}
impl From<StoreError> for Error{fn from(e:StoreError)->Self{Self::Store(e)}}
impl From<sqlx::Error> for Error{fn from(e:sqlx::Error)->Self{Self::Store(StoreError::Sql(e))}}
type Result<T>=std::result::Result<T,Error>;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Appearance{System,Light,Dark}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Locale{En,Es}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Density{Compact,Comfortable}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Compaction{Native,Manual,Percent75,Percent85,Absolute400k}
/// Optional user-requested preferences. No invented operational defaults.
/// Advanced settings require the coordinated schema; operational effects require host admission.
#[derive(Debug,Clone,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile{
    pub theme:Option<Appearance>,pub language:Option<Locale>,
    pub density:Option<Density>,pub reduced_motion:Option<bool>,pub high_contrast:Option<bool>,
    pub editor_font_percent:Option<u16>,pub show_line_numbers:Option<bool>,pub wrap_lines:Option<bool>,
    pub compaction:Option<Compaction>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub context_tokens:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub max_output_tokens:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub context_margin_tokens:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub threads:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub gpu_layers:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub startup_timeout_ms:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub generation_timeout_ms:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub temperature_milli:Option<u16>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub top_p_milli:Option<u16>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub top_k:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub seed:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub agent_model_steps:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub agent_tool_calls:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub agent_total_tokens:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub agent_deadline_ms:Option<u64>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub agent_repeats:Option<u32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub parallel_children:Option<u16>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub parallel_jobs:Option<u16>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub continue_jobs_on_close:Option<bool>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub show_usage:Option<bool>,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire{version:u16,settings:Profile}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Field{Theme,Language,Density,ReducedMotion,HighContrast,EditorFont,LineNumbers,WrapLines,Compaction,ContextTokens,MaxOutputTokens,ContextMarginTokens,Threads,GpuLayers,StartupTimeout,GenerationTimeout,Temperature,TopP,TopK,Seed,AgentModelSteps,AgentToolCalls,AgentTotalTokens,AgentDeadline,AgentRepeats,ParallelChildren,ParallelJobs,ContinueJobsOnClose,ShowUsage}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ApplyMode{LivePreference,PendingSchema}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Entry{pub field:Field,pub mode:ApplyMode}
impl Profile{
    /// Direct single-field edit. The same canonical allowlist, value checks
    /// and inherited preview/apply transaction are used as portable import.
    /// No path, model/provider ID, credential or grant accepted.
    pub fn single_field(field:Field,value:&str)->Result<Self>{
        if value.len()>128{return Err(Error::Invalid);}
        let (key,typed)=match field{
            Field::Theme=>("theme",serde_json::Value::String(value.to_owned())),
            Field::Language=>("language",serde_json::Value::String(value.to_owned())),
            f=>{
                advanced::validate_field(f,value)?;
                let typed=match f{
                    Field::Density|Field::Compaction=>serde_json::Value::String(value.to_owned()),
                    Field::ReducedMotion|Field::HighContrast|Field::LineNumbers|Field::WrapLines|
                    Field::ContinueJobsOnClose|Field::ShowUsage=>serde_json::Value::Bool(value=="true"),
                    _=>serde_json::Value::from(value.parse::<u64>().map_err(|_|Error::Invalid)?),
                };
                (advanced::key(f)?,typed)
            }
        };
        let mut settings=serde_json::Map::new();settings.insert(key.to_owned(),typed);
        let p:Self=serde_json::from_value(serde_json::Value::Object(settings)).map_err(|_|Error::Invalid)?;
        p.validate()?;Ok(p)
    }
    pub fn validate(&self)->Result<()>{
        if self.editor_font_percent.is_some_and(|n|!(50..=200).contains(&n)){return Err(Error::Invalid);}
        if self.fields().is_empty(){return Err(Error::Invalid);}
        self.validate_values()
    }
    /// Effective inherited combinations must be checked before activation too:
    /// another scope can change independently after a preference is stored.
    pub fn validate_values(&self)->Result<()>{
        for (f,v) in advanced::requested(self){advanced::validate_field(f,&v)?;}
        if let Some(window)=self.context_tokens{
            let output=self.max_output_tokens.unwrap_or(0);
            let margin=self.context_margin_tokens.unwrap_or(0);
            if output.checked_add(margin).is_none_or(|n|n>=window){return Err(Error::Invalid);}
        }
        Ok(())
    }
    pub fn overlay(&self,overrides:&Self)->Self{
        let mut next=self.clone();
        if overrides.theme.is_some(){next.theme=overrides.theme;}
        if overrides.language.is_some(){next.language=overrides.language;}
        if overrides.density.is_some(){next.density=overrides.density;}
        if overrides.reduced_motion.is_some(){next.reduced_motion=overrides.reduced_motion;}
        if overrides.high_contrast.is_some(){next.high_contrast=overrides.high_contrast;}
        if overrides.editor_font_percent.is_some(){next.editor_font_percent=overrides.editor_font_percent;}
        if overrides.show_line_numbers.is_some(){next.show_line_numbers=overrides.show_line_numbers;}
        if overrides.wrap_lines.is_some(){next.wrap_lines=overrides.wrap_lines;}
        if overrides.compaction.is_some(){next.compaction=overrides.compaction;}
        if overrides.context_tokens.is_some(){next.context_tokens=overrides.context_tokens;}
        if overrides.max_output_tokens.is_some(){next.max_output_tokens=overrides.max_output_tokens;}
        if overrides.context_margin_tokens.is_some(){next.context_margin_tokens=overrides.context_margin_tokens;}
        if overrides.threads.is_some(){next.threads=overrides.threads;}
        if overrides.gpu_layers.is_some(){next.gpu_layers=overrides.gpu_layers;}
        if overrides.startup_timeout_ms.is_some(){next.startup_timeout_ms=overrides.startup_timeout_ms;}
        if overrides.generation_timeout_ms.is_some(){next.generation_timeout_ms=overrides.generation_timeout_ms;}
        if overrides.temperature_milli.is_some(){next.temperature_milli=overrides.temperature_milli;}
        if overrides.top_p_milli.is_some(){next.top_p_milli=overrides.top_p_milli;}
        if overrides.top_k.is_some(){next.top_k=overrides.top_k;}
        if overrides.seed.is_some(){next.seed=overrides.seed;}
        if overrides.agent_model_steps.is_some(){next.agent_model_steps=overrides.agent_model_steps;}
        if overrides.agent_tool_calls.is_some(){next.agent_tool_calls=overrides.agent_tool_calls;}
        if overrides.agent_total_tokens.is_some(){next.agent_total_tokens=overrides.agent_total_tokens;}
        if overrides.agent_deadline_ms.is_some(){next.agent_deadline_ms=overrides.agent_deadline_ms;}
        if overrides.agent_repeats.is_some(){next.agent_repeats=overrides.agent_repeats;}
        if overrides.parallel_children.is_some(){next.parallel_children=overrides.parallel_children;}
        if overrides.parallel_jobs.is_some(){next.parallel_jobs=overrides.parallel_jobs;}
        if overrides.continue_jobs_on_close.is_some(){next.continue_jobs_on_close=overrides.continue_jobs_on_close;}
        if overrides.show_usage.is_some(){next.show_usage=overrides.show_usage;}
        next
    }
    pub fn fields(&self)->Vec<Entry>{
        let mut r=Vec::new();
        for(field,present,mode)in [
            (Field::Theme,self.theme.is_some(),ApplyMode::LivePreference),
            (Field::Language,self.language.is_some(),ApplyMode::LivePreference),
            (Field::Density,self.density.is_some(),ApplyMode::PendingSchema),
            (Field::ReducedMotion,self.reduced_motion.is_some(),ApplyMode::PendingSchema),
            (Field::HighContrast,self.high_contrast.is_some(),ApplyMode::PendingSchema),
            (Field::EditorFont,self.editor_font_percent.is_some(),ApplyMode::PendingSchema),
            (Field::LineNumbers,self.show_line_numbers.is_some(),ApplyMode::PendingSchema),
            (Field::WrapLines,self.wrap_lines.is_some(),ApplyMode::PendingSchema),
            (Field::Compaction,self.compaction.is_some(),ApplyMode::PendingSchema),
            (Field::ContextTokens,self.context_tokens.is_some(),ApplyMode::PendingSchema),
            (Field::MaxOutputTokens,self.max_output_tokens.is_some(),ApplyMode::PendingSchema),
            (Field::ContextMarginTokens,self.context_margin_tokens.is_some(),ApplyMode::PendingSchema),
            (Field::Threads,self.threads.is_some(),ApplyMode::PendingSchema),
            (Field::GpuLayers,self.gpu_layers.is_some(),ApplyMode::PendingSchema),
            (Field::StartupTimeout,self.startup_timeout_ms.is_some(),ApplyMode::PendingSchema),
            (Field::GenerationTimeout,self.generation_timeout_ms.is_some(),ApplyMode::PendingSchema),
            (Field::Temperature,self.temperature_milli.is_some(),ApplyMode::PendingSchema),
            (Field::TopP,self.top_p_milli.is_some(),ApplyMode::PendingSchema),
            (Field::TopK,self.top_k.is_some(),ApplyMode::PendingSchema),
            (Field::Seed,self.seed.is_some(),ApplyMode::PendingSchema),
            (Field::AgentModelSteps,self.agent_model_steps.is_some(),ApplyMode::PendingSchema),
            (Field::AgentToolCalls,self.agent_tool_calls.is_some(),ApplyMode::PendingSchema),
            (Field::AgentTotalTokens,self.agent_total_tokens.is_some(),ApplyMode::PendingSchema),
            (Field::AgentDeadline,self.agent_deadline_ms.is_some(),ApplyMode::PendingSchema),
            (Field::AgentRepeats,self.agent_repeats.is_some(),ApplyMode::PendingSchema),
            (Field::ParallelChildren,self.parallel_children.is_some(),ApplyMode::PendingSchema),
            (Field::ParallelJobs,self.parallel_jobs.is_some(),ApplyMode::PendingSchema),
            (Field::ContinueJobsOnClose,self.continue_jobs_on_close.is_some(),ApplyMode::PendingSchema),
            (Field::ShowUsage,self.show_usage.is_some(),ApplyMode::PendingSchema),
        ]{if present{r.push(Entry{field,mode});}}
        r
    }
    pub fn encode(&self)->Result<Vec<u8>>{
        self.validate()?;
        serde_json::to_vec(&Wire{version:2,settings:self.clone()}).map_err(|_|Error::Invalid)
    }
    pub fn parse(input:&[u8])->Result<Self>{
        if input.len()>MAX_JSON{return Err(Error::Invalid);}
        if input.starts_with(b"preferences-v1\n"){
            let raw=std::str::from_utf8(input).map_err(|_|Error::Invalid)?;
            let p=PortablePreferences::parse_preview(raw).map_err(|_|Error::Invalid)?;
            return Ok(Self{theme:Some(match p.theme{Theme::System=>Appearance::System,Theme::Light=>Appearance::Light,Theme::Dark=>Appearance::Dark}),
                language:Some(match p.language{Language::English=>Locale::En,Language::Spanish=>Locale::Es}),..Self::default()});
        }
        let w:Wire=serde_json::from_slice(input).map_err(|_|Error::Invalid)?;
        if w.version!=2{return Err(Error::Unsupported);}
        w.settings.validate()?;Ok(w.settings)
    }
    fn settings(&self)->Vec<Setting>{
        let mut r=Vec::new();
        if let Some(t)=self.theme{r.push(Setting::Theme(match t{Appearance::System=>Theme::System,Appearance::Light=>Theme::Light,Appearance::Dark=>Theme::Dark}));}
        if let Some(l)=self.language{r.push(Setting::Language(match l{Locale::En=>Language::English,Locale::Es=>Language::Spanish}));}
        r
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Snapshot{owner:String,theme:Option<ResolvedPreference>,language:Option<ResolvedPreference>,theme_override:Option<Setting>,language_override:Option<Setting>,advanced:advanced::Snapshot}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Diff{pub key:SettingKey,pub previous_effective:Option<ResolvedPreference>,pub previous_override:Option<Setting>,pub requested:Setting}
/// A review is bound to the exact owner, scope, imported fields and prior
/// effective/override values. No paths or raw database contents exposed.
pub struct Preview{uid:u32,scope:PreferenceScope,prior:Snapshot,profile:Profile,projected:Profile,diffs:Vec<Diff>,advanced_diffs:Vec<AdvancedDiff>,fingerprint:[u8;32]}
impl Preview{
    pub fn scope(&self)->&PreferenceScope{&self.scope}
    pub fn profile(&self)->&Profile{&self.profile}
    pub fn projected(&self)->&Profile{&self.projected}
    pub fn diffs(&self)->&[Diff]{&self.diffs}
    pub fn fingerprint(&self)->[u8;32]{self.fingerprint}
    pub fn advanced_diffs(&self)->&[AdvancedDiff]{&self.advanced_diffs}
    pub fn blocked(&self)->Vec<Field>{if self.prior.advanced.supported{Vec::new()}else{self.profile.fields().into_iter().filter(|e|e.mode==ApplyMode::PendingSchema).map(|e|e.field).collect()}}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Applied{pub changed:usize,pub fingerprint:[u8;32]}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn scope_hash(h:&mut Sha256,s:&PreferenceScope){let(k,id)=s.parts();h.update(k.to_le_bytes());field(h,id.as_bytes());}
fn setting_hash(h:&mut Sha256,v:Option<Setting>){
    if let Some(s)=v{h.update([1]);let(k,v)=s.parts();field(h,k.name().as_bytes());field(h,v.as_bytes());}else{h.update([0]);}
}
fn resolved_hash(h:&mut Sha256,v:&Option<ResolvedPreference>){
    if let Some(v)=v{h.update([1]);scope_hash(h,&v.source);setting_hash(h,Some(v.value));}else{h.update([0]);}
}
fn hash_snapshot(h:&mut Sha256,prior:&Snapshot){
    field(h,prior.owner.as_bytes());
    resolved_hash(h,&prior.theme);resolved_hash(h,&prior.language);setting_hash(h,prior.theme_override);setting_hash(h,prior.language_override);
    h.update([u8::from(prior.advanced.supported)]);
    for v in &prior.advanced.values{h.update([1,v.field as u8]);scope_hash(h,&v.source);field(h,v.value.as_bytes());}
    h.update([0]);for(f,v)in &prior.advanced.overrides{h.update([1,*f as u8]);field(h,v.as_bytes());}h.update([0]);
}
fn fingerprint(uid:u32,scope:&PreferenceScope,prior:&Snapshot,profile:&Profile)->Result<[u8;32]>{
    let mut h=Sha256::new();h.update(b"f17-portable-settings-v3");h.update(uid.to_le_bytes());scope_hash(&mut h,scope);hash_snapshot(&mut h,prior);
    field(&mut h,&profile.encode()?);Ok(h.finalize().into())
}
async fn read(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope)->Result<Snapshot>{read_excluding(tx,uid,scope,&[]).await}
async fn read_excluding(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,skip:&[Field])->Result<Snapshot>{
    let(k,id)=scope.parts();
    let owner:Option<String>=sqlx::query_scalar("SELECT s.owner_id FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE l.linux_uid=? AND s.kind=? AND s.id=? AND s.live=1")
        .bind(i64::from(uid)).bind(k).bind(id).fetch_optional(&mut **tx).await?;
    let owner=owner.ok_or(Error::Denied)?;
    async fn resolve(tx:&mut Transaction<'_,Sqlite>,uid:u32,k:i64,id:&str,key:SettingKey,skip:bool)->Result<Option<ResolvedPreference>>{
        let base=include_str!("../queries/owner_preference_resolve.sql");
        let filtered;
        let query=if skip{filtered=base.replace("WHERE l.linux_uid", "AND NOT (p.scope_kind=?2 AND p.scope_id=?3)\nWHERE l.linux_uid");filtered.as_str()}else{base};
        let row:Option<(Option<String>,Option<i64>,Option<String>)>=sqlx::query_as(query)
            .bind(i64::from(uid)).bind(k).bind(id).bind(key.name()).fetch_optional(&mut **tx).await?;
        match row{
            Some((None,None,None))=>Ok(None),
            Some((Some(v),Some(k),Some(id)))=>Ok(Some(ResolvedPreference{value:Setting::parse(key,&v)?,source:PreferenceScope::parse(k,&id)?})),
            None=>Err(Error::Denied),_=>Err(Error::Invalid),
        }
    }
    async fn direct(tx:&mut Transaction<'_,Sqlite>,owner:&str,k:i64,id:&str,key:SettingKey)->Result<Option<Setting>>{
        let row:Option<String>=sqlx::query_scalar("SELECT value FROM owner_preference WHERE owner_id=? AND scope_kind=? AND scope_id=? AND key=?")
            .bind(owner).bind(k).bind(id).bind(key.name()).fetch_optional(&mut **tx).await?;
        row.map(|v|Setting::parse(key,&v).map_err(Error::from)).transpose()
    }
    let theme=resolve(tx,uid,k,id,SettingKey::Theme,skip.contains(&Field::Theme)).await?;
    let language=resolve(tx,uid,k,id,SettingKey::Language,skip.contains(&Field::Language)).await?;
    let theme_override=if skip.contains(&Field::Theme){None}else{direct(tx,&owner,k,id,SettingKey::Theme).await?};
    let language_override=if skip.contains(&Field::Language){None}else{direct(tx,&owner,k,id,SettingKey::Language).await?};
    let advanced=advanced::read(tx,uid,scope,&owner,skip).await?;
    Ok(Snapshot{owner,theme,language,theme_override,language_override,advanced})
}
fn effective(s:&Snapshot)->Result<Profile>{
        let theme=match s.theme.as_ref().map(|v|v.value){Some(Setting::Theme(t))=>Some(match t{Theme::System=>Appearance::System,Theme::Light=>Appearance::Light,Theme::Dark=>Appearance::Dark}),None=>None,_=>return Err(Error::Invalid)};
        let language=match s.language.as_ref().map(|v|v.value){Some(Setting::Language(l))=>Some(match l{Language::English=>Locale::En,Language::Spanish=>Locale::Es}),None=>None,_=>return Err(Error::Invalid)};
        let mut profile=Profile{theme,language,..Profile::default()};advanced::export(&s.advanced,&mut profile)?;Ok(profile)
}
/// Resolution is distinct from activation. A host should read this again
/// before a run and validate against the current admitted hardware/budgets.
#[derive(Debug,Clone)]
pub struct EffectiveSettings{pub profile:Profile,pub sources:Vec<(Field,PreferenceScope)>,pub advanced_schema:bool}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Impact{LiveUi,NextRun,RuntimeReload,NextDispatch}
impl Field{
    pub const ALL:[Self;29]=[Self::Theme,Self::Language,Self::Density,Self::ReducedMotion,Self::HighContrast,Self::EditorFont,Self::LineNumbers,Self::WrapLines,Self::Compaction,Self::ContextTokens,Self::MaxOutputTokens,Self::ContextMarginTokens,Self::Threads,Self::GpuLayers,Self::StartupTimeout,Self::GenerationTimeout,Self::Temperature,Self::TopP,Self::TopK,Self::Seed,Self::AgentModelSteps,Self::AgentToolCalls,Self::AgentTotalTokens,Self::AgentDeadline,Self::AgentRepeats,Self::ParallelChildren,Self::ParallelJobs,Self::ContinueJobsOnClose,Self::ShowUsage];
    pub fn impact(self)->Impact{match self{
        Self::Theme|Self::Language|Self::Density|Self::ReducedMotion|Self::HighContrast|Self::EditorFont|Self::LineNumbers|Self::WrapLines|Self::ShowUsage=>Impact::LiveUi,
        Self::Compaction|Self::MaxOutputTokens|Self::ContextMarginTokens|Self::GenerationTimeout|Self::Temperature|Self::TopP|Self::TopK|Self::Seed|Self::AgentModelSteps|Self::AgentToolCalls|Self::AgentTotalTokens|Self::AgentDeadline|Self::AgentRepeats|Self::ParallelChildren=>Impact::NextRun,
        Self::ContextTokens|Self::Threads|Self::GpuLayers|Self::StartupTimeout=>Impact::RuntimeReload,
        Self::ParallelJobs|Self::ContinueJobsOnClose=>Impact::NextDispatch,
    }}
}
impl Instance{
    pub async fn effective_settings(&self,uid:u32,scope:&PreferenceScope)->Result<EffectiveSettings>{
        let mut tx=self.pool.begin().await?;let s=read(&mut tx,uid,scope).await?;tx.commit().await?;
        let profile=effective(&s)?;profile.validate_values()?;
        let mut sources=Vec::new();
        if let Some(v)=&s.theme{sources.push((Field::Theme,v.source.clone()));}
        if let Some(v)=&s.language{sources.push((Field::Language,v.source.clone()));}
        sources.extend(s.advanced.values.iter().map(|v|(v.field,v.source.clone())));
        Ok(EffectiveSettings{profile,sources,advanced_schema:s.advanced.supported})
    }
    /// Export only explicit effective values; do not substitute defaults.
    /// If neither is set, return an empty-profile error instead of inventing.
    pub async fn export_portable_settings(&self,uid:u32,scope:&PreferenceScope)->Result<Vec<u8>>{
        let mut tx=self.pool.begin().await?;let s=read(&mut tx,uid,scope).await?;tx.commit().await?;
        effective(&s)?.encode()
    }
    pub async fn preview_portable_settings(&self,uid:u32,scope:&PreferenceScope,raw:&[u8])->Result<Preview>{
        let profile=Profile::parse(raw)?;
        let mut tx=self.pool.begin().await?;let prior=read(&mut tx,uid,scope).await?;tx.commit().await?;
        preview_from(uid,scope,prior,profile)
    }
    /// Trusted caller supplies authenticated UID and explicit approval of the
    /// shown diff. Compare exact state again in the same write transaction.
    /// No partial application if advanced fields are not supported.
    pub async fn apply_portable_settings(&mut self,uid:u32,scope:&PreferenceScope,preview:Preview,confirmed:[u8;32],authorized:bool)->Result<Applied>{
        let mut tx=self.pool.begin().await?;
        let applied=apply_in(&mut tx,uid,scope,preview,confirmed,authorized).await?;
        tx.commit().await?;Ok(applied)
    }
}

fn preview_from(uid:u32,scope:&PreferenceScope,prior:Snapshot,profile:Profile)->Result<Preview>{
        let mut diffs=Vec::new();
        for requested in profile.settings(){
            let(key,_)=requested.parts();let(effective,over)=match key{SettingKey::Theme=>(prior.theme.clone(),prior.theme_override),SettingKey::Language=>(prior.language.clone(),prior.language_override)};
            diffs.push(Diff{key,previous_effective:effective,previous_override:over,requested});
        }
        let fingerprint=fingerprint(uid,scope,&prior,&profile)?;
        let advanced_diffs=advanced::diffs(&prior.advanced,&profile);
        let projected=effective(&prior)?.overlay(&profile);projected.validate_values()?;
        Ok(Preview{uid,scope:scope.clone(),prior,profile,projected,diffs,advanced_diffs,fingerprint})
}
async fn apply_in(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,preview:Preview,confirmed:[u8;32],authorized:bool)->Result<Applied>{
        if !authorized||uid!=preview.uid||scope!=&preview.scope{return Err(Error::Denied);}
        if confirmed!=preview.fingerprint{return Err(Error::Unreviewed);}
        if !preview.blocked().is_empty(){return Err(Error::Unsupported);}
        let current=read(tx,uid,scope).await?;
        if current!=preview.prior||fingerprint(uid,scope,&current,&preview.profile)?!=confirmed{return Err(Error::Stale);}
        let(k,id)=scope.parts();let mut changed=0;
        for d in preview.diffs{
            if d.previous_override==Some(d.requested){continue;}
            let(key,value)=d.requested.parts();
            let n=sqlx::query(include_str!("../queries/owner_preference_set.sql"))
                .bind(i64::from(uid)).bind(k).bind(id).bind(key.name()).bind(value).execute(&mut **tx).await?.rows_affected();
            if n!=1{return Err(Error::Denied);}changed+=1;
        }
        changed+=advanced::apply(tx,uid,scope,preview.advanced_diffs).await?;
        let final_state=read(tx,uid,scope).await?;effective(&final_state)?.validate_values()?;
        Ok(Applied{changed,fingerprint:confirmed})
}

#[cfg(test)]
mod advanced_tests{
    #![allow(clippy::unwrap_used,clippy::expect_used)]
    use super::*;
    use ai_domain::OwnerId;
    #[tokio::test]
    async fn staged_schema_allows_atomic_mixed_import_and_export(){
        let d=tempfile::tempdir().unwrap();
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
        let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
        // Fixture ONLY. Product migration coordinator must install the schema.
        sqlx::raw_sql(include_str!("../../../docs/evidence/f17-settings-cache/advanced_preferences.sql")).execute(&db.pool).await.unwrap();
        let scope=PreferenceScope::Global;
        let raw=br#"{"version":2,"settings":{"theme":"dark","density":"compact","editor_font_percent":110,"compaction":"manual"}}"#;
        let plan=db.preview_portable_settings(42,&scope,raw).await.unwrap();
        assert!(plan.blocked().is_empty());assert_eq!(plan.advanced_diffs().len(),3);
        let fp=plan.fingerprint();assert_eq!(db.apply_portable_settings(42,&scope,plan,fp,true).await.unwrap().changed,4);
        let exported=Profile::parse(&db.export_portable_settings(42,&scope).await.unwrap()).unwrap();
        assert_eq!(exported,Profile::parse(raw).unwrap());
    }
}

#[cfg(test)]
mod execution_settings_tests{
    #![allow(clippy::unwrap_used,clippy::expect_used)]
    use super::*;
    use ai_domain::{OwnerId,WorkspaceId};
    #[tokio::test]
    async fn inherited_conflict_is_rejected_and_projected_diff_is_exact(){
        let d=tempfile::tempdir().unwrap();
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
        let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
        sqlx::raw_sql(include_str!("../../../docs/evidence/f17-settings-cache/advanced_preferences.sql")).execute(&db.pool).await.unwrap();
        let global=PreferenceScope::Global;
        let g=br#"{"version":2,"settings":{"context_tokens":4096,"max_output_tokens":512,"context_margin_tokens":128,"agent_tool_calls":32}}"#;
        let plan=db.preview_portable_settings(42,&global,g).await.unwrap();let fp=plan.fingerprint();
        assert_eq!(db.apply_portable_settings(42,&global,plan,fp,true).await.unwrap().changed,4);
        let w=WorkspaceId::parse("workspace").unwrap();db.create_workspace(42,&w).await.unwrap();let target=PreferenceScope::Workspace(w);
        assert!(matches!(db.preview_portable_settings(42,&target,br#"{"version":2,"settings":{"context_tokens":512}}"#).await,Err(Error::Invalid)));
        let plan=db.preview_portable_settings(42,&target,br#"{"version":2,"settings":{"context_tokens":2048,"threads":4}}"#).await.unwrap();
        assert_eq!(plan.projected().max_output_tokens,Some(512));assert_eq!(plan.projected().context_tokens,Some(2048));
        let fp=plan.fingerprint();assert_eq!(db.apply_portable_settings(42,&target,plan,fp,true).await.unwrap().changed,2);
        let settings=db.effective_settings(42,&target).await.unwrap();
        assert_eq!(settings.profile.context_tokens,Some(2048));assert_eq!(settings.profile.agent_tool_calls,Some(32));
        assert!(settings.sources.contains(&(Field::AgentToolCalls,global.clone())));assert!(settings.sources.contains(&(Field::Threads,target)));
        assert_eq!(db.effective_settings(42,&global).await.unwrap().profile.context_tokens,Some(4096));
    }
}

#[cfg(test)]
mod profile_reset_tests{
    #![allow(clippy::unwrap_used,clippy::expect_used)]
    use super::*;
    use ai_domain::{OwnerId,WorkspaceId};
    async fn fixture(staged:bool)->(tempfile::TempDir,Instance){
        let d=tempfile::tempdir().unwrap();
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
        let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
        if staged{sqlx::raw_sql(include_str!("../../../docs/evidence/f17-settings-cache/advanced_preferences.sql")).execute(&db.pool).await.unwrap();}
        (d,db)
    }
    async fn set(db:&mut Instance,scope:&PreferenceScope,raw:&[u8]){
        let p=db.preview_portable_settings(42,scope,raw).await.unwrap();let h=p.fingerprint();db.apply_portable_settings(42,scope,p,h,true).await.unwrap();
    }
    #[tokio::test]
    async fn reset_only_selected_overrides_restores_parent_and_unset(){
        let(_d,mut db)=fixture(true).await;
        let g=PreferenceScope::Global;
        set(&mut db,&g,br#"{"version":2,"settings":{"theme":"light","threads":4}}"#).await;
        let w=WorkspaceId::parse("ws").unwrap();db.create_workspace(42,&w).await.unwrap();let w=PreferenceScope::Workspace(w);
        set(&mut db,&w,br#"{"version":2,"settings":{"theme":"dark","threads":8,"language":"es","density":"compact"}}"#).await;
        let p=db.preview_settings_reset(42,&w,&[Field::Threads,Field::Theme,Field::Density]).await.unwrap();
        assert_eq!(p.projected().theme,Some(Appearance::Light));assert_eq!(p.projected().threads,Some(4));assert_eq!(p.projected().density,None);
        assert_eq!(p.diffs()[0].next_effective,Some(("light".into(),g.clone())));
        let h=p.fingerprint();assert_eq!(db.apply_settings_reset(42,&w,p,h,true).await.unwrap().changed,3);
        let x=db.effective_settings(42,&w).await.unwrap();assert_eq!(x.profile.language,Some(Locale::Es));assert_eq!(x.profile.threads,Some(4));
        let p=db.preview_settings_reset(42,&w,&[Field::Theme]).await.unwrap();let h=p.fingerprint();
        assert_eq!(db.apply_settings_reset(42,&w,p,h,true).await.unwrap().changed,0);
    }
    #[tokio::test]
    async fn reset_rejects_stale_inherited_parent_and_unconfirmed(){
        let(_d,mut db)=fixture(true).await;let g=PreferenceScope::Global;
        set(&mut db,&g,br#"{"version":2,"settings":{"theme":"light","threads":4}}"#).await;
        let w=WorkspaceId::parse("ws").unwrap();db.create_workspace(42,&w).await.unwrap();let w=PreferenceScope::Workspace(w);
        set(&mut db,&w,br#"{"version":2,"settings":{"theme":"dark","threads":8}}"#).await;
        let p=db.preview_settings_reset(42,&w,&[Field::Theme,Field::Threads]).await.unwrap();let h=p.fingerprint();
        set(&mut db,&g,br#"{"version":2,"settings":{"threads":6}}"#).await;
        assert!(matches!(db.apply_settings_reset(42,&w,p,h,true).await,Err(Error::Stale)));
        let p=db.preview_settings_reset(42,&w,&[Field::Theme]).await.unwrap();
        assert!(matches!(db.apply_settings_reset(42,&w,p,[0;32],true).await,Err(Error::Unreviewed)));
        assert_eq!(db.effective_settings(42,&w).await.unwrap().profile.theme,Some(Appearance::Dark));
    }
    #[tokio::test]
    async fn reset_rejects_incompatible_inherited_combination(){
        let(_d,mut db)=fixture(true).await;let g=PreferenceScope::Global;
        set(&mut db,&g,br#"{"version":2,"settings":{"context_tokens":1024}}"#).await;
        let w=WorkspaceId::parse("ws").unwrap();db.create_workspace(42,&w).await.unwrap();let w=PreferenceScope::Workspace(w);
        set(&mut db,&w,br#"{"version":2,"settings":{"context_tokens":4096,"max_output_tokens":2048}}"#).await;
        assert!(matches!(db.preview_settings_reset(42,&w,&[Field::ContextTokens]).await,Err(Error::Invalid)));
        assert_eq!(db.effective_settings(42,&w).await.unwrap().profile.context_tokens,Some(4096));
    }
    #[tokio::test]
    async fn profile_crud_review_application_and_tombstone(){
        let(_d,mut db)=fixture(true).await;let g=PreferenceScope::Global;
        let profile=Profile{theme:Some(Appearance::Dark),threads:Some(4),..Profile::default()};
        let p=db.preview_save_settings_profile(42,"coding",0,"Coding",profile.clone()).await.unwrap();
        let h=p.fingerprint();let r=db.apply_settings_profile_change(42,p,h,true).await.unwrap().unwrap();
        assert_eq!(r.revision,1);assert_eq!(db.list_settings_profiles(42).await.unwrap().len(),1);
        assert_eq!(db.effective_settings(42,&g).await.unwrap().profile.theme,None);
        let app=db.preview_named_settings_application(42,"coding",1,&g).await.unwrap();let h=app.fingerprint();
        assert_eq!(db.apply_named_settings_profile(42,&g,app,h,true).await.unwrap().changed,2);
        let p=db.preview_save_settings_profile(42,"coding",1,"Coding v2",Profile{threads:Some(8),..profile}).await.unwrap();let h=p.fingerprint();
        let r=db.apply_settings_profile_change(42,p,h,true).await.unwrap().unwrap();assert_eq!(r.revision,2);
        assert_eq!(db.effective_settings(42,&g).await.unwrap().profile.threads,Some(4));
        let p=db.preview_delete_settings_profile(42,"coding",2).await.unwrap();let h=p.fingerprint();
        assert!(db.apply_settings_profile_change(42,p,h,true).await.unwrap().is_none());
        assert!(db.settings_profile(42,"coding").await.unwrap().is_none());
        assert!(matches!(db.preview_save_settings_profile(42,"coding",0,"Again",r.profile).await,Err(Error::Stale)));
    }
    #[tokio::test]
    async fn named_application_rejects_changed_profile_and_foreign_owner(){
        let(_d,mut db)=fixture(true).await;
        db.bind_local_owner(43,&OwnerId::parse("bob").unwrap()).await.unwrap();
        let g=PreferenceScope::Global;let p=Profile{theme:Some(Appearance::Dark),..Default::default()};
        let c=db.preview_save_settings_profile(42,"p",0,"P",p.clone()).await.unwrap();let h=c.fingerprint();db.apply_settings_profile_change(42,c,h,true).await.unwrap();
        assert!(db.settings_profile(43,"p").await.unwrap().is_none());
        let plan=db.preview_named_settings_application(42,"p",1,&g).await.unwrap();let h=plan.fingerprint();
        let c=db.preview_save_settings_profile(42,"p",1,"New",p).await.unwrap();let fp=c.fingerprint();db.apply_settings_profile_change(42,c,fp,true).await.unwrap();
        assert!(matches!(db.apply_named_settings_profile(42,&g,plan,h,true).await,Err(Error::Stale)));
        assert_eq!(db.effective_settings(42,&g).await.unwrap().profile.theme,None);
    }
    #[tokio::test]
    async fn absent_schema_blocks_named_profiles_but_basic_reset_works(){
        let(_d,mut db)=fixture(false).await;let g=PreferenceScope::Global;
        set(&mut db,&g,b"preferences-v1\ntheme=dark\nlanguage=es\n").await;
        assert!(matches!(db.list_settings_profiles(42).await,Err(Error::Unsupported)));
        assert!(matches!(db.preview_settings_reset(42,&g,&[Field::Threads]).await,Err(Error::Unsupported)));
        let p=db.preview_settings_reset(42,&g,&[Field::Theme]).await.unwrap();let h=p.fingerprint();
        assert_eq!(db.apply_settings_reset(42,&g,p,h,true).await.unwrap().changed,1);
        let x=db.effective_settings(42,&g).await.unwrap();assert_eq!(x.profile.theme,None);assert_eq!(x.profile.language,Some(Locale::Es));
    }
}
