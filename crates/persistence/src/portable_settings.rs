//! D19/D140: portable allowlisted settings and atomic owner-scoped import.
//! No credentials, account IDs, paths, commands or permission-policy fields.
//! Advanced fields apply only when the coordinated schema is installed.
use crate::{Instance,PreferenceScope,Setting,SettingKey,Theme,Language,PortablePreferences,ResolvedPreference,StoreError};
use serde::{Serialize,Deserialize};
use sha2::{Digest,Sha256};
use sqlx::{Sqlite,Transaction};
mod advanced;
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
/// Advanced settings cannot be applied through this storage version.
#[derive(Debug,Clone,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile{
    pub theme:Option<Appearance>,pub language:Option<Locale>,
    pub density:Option<Density>,pub reduced_motion:Option<bool>,pub high_contrast:Option<bool>,
    pub editor_font_percent:Option<u16>,pub show_line_numbers:Option<bool>,pub wrap_lines:Option<bool>,
    pub compaction:Option<Compaction>,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire{version:u16,settings:Profile}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Field{Theme,Language,Density,ReducedMotion,HighContrast,EditorFont,LineNumbers,WrapLines,Compaction}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ApplyMode{LivePreference,PendingSchema}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Entry{pub field:Field,pub mode:ApplyMode}
impl Profile{
    pub fn validate(&self)->Result<()>{
        if self.editor_font_percent.is_some_and(|n|!(50..=200).contains(&n)){return Err(Error::Invalid);}
        if self.fields().is_empty(){return Err(Error::Invalid);}Ok(())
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
pub struct Preview{uid:u32,scope:PreferenceScope,prior:Snapshot,profile:Profile,diffs:Vec<Diff>,advanced_diffs:Vec<AdvancedDiff>,fingerprint:[u8;32]}
impl Preview{
    pub fn scope(&self)->&PreferenceScope{&self.scope}
    pub fn profile(&self)->&Profile{&self.profile}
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
fn fingerprint(uid:u32,scope:&PreferenceScope,prior:&Snapshot,profile:&Profile)->Result<[u8;32]>{
    let mut h=Sha256::new();h.update(b"f17-portable-settings-v2");h.update(uid.to_le_bytes());field(&mut h,prior.owner.as_bytes());scope_hash(&mut h,scope);
    resolved_hash(&mut h,&prior.theme);resolved_hash(&mut h,&prior.language);setting_hash(&mut h,prior.theme_override);setting_hash(&mut h,prior.language_override);
    h.update([u8::from(prior.advanced.supported)]);
    for v in &prior.advanced.values{h.update([1,v.field as u8]);scope_hash(&mut h,&v.source);field(&mut h,v.value.as_bytes());}
    h.update([0]);for(f,v)in &prior.advanced.overrides{h.update([1,*f as u8]);field(&mut h,v.as_bytes());}h.update([0]);
    field(&mut h,&profile.encode()?);Ok(h.finalize().into())
}
async fn read(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope)->Result<Snapshot>{
    let(k,id)=scope.parts();
    let owner:Option<String>=sqlx::query_scalar("SELECT s.owner_id FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE l.linux_uid=? AND s.kind=? AND s.id=? AND s.live=1")
        .bind(i64::from(uid)).bind(k).bind(id).fetch_optional(&mut **tx).await?;
    let owner=owner.ok_or(Error::Denied)?;
    async fn resolve(tx:&mut Transaction<'_,Sqlite>,uid:u32,k:i64,id:&str,key:SettingKey)->Result<Option<ResolvedPreference>>{
        let row:Option<(Option<String>,Option<i64>,Option<String>)>=sqlx::query_as(include_str!("../queries/owner_preference_resolve.sql"))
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
    let theme=resolve(tx,uid,k,id,SettingKey::Theme).await?;
    let language=resolve(tx,uid,k,id,SettingKey::Language).await?;
    let theme_override=direct(tx,&owner,k,id,SettingKey::Theme).await?;
    let language_override=direct(tx,&owner,k,id,SettingKey::Language).await?;
    let advanced=advanced::read(tx,uid,scope,&owner).await?;
    Ok(Snapshot{owner,theme,language,theme_override,language_override,advanced})
}
impl Instance{
    /// Export only explicit effective values; do not substitute defaults.
    /// If neither is set, return an empty-profile error instead of inventing.
    pub async fn export_portable_settings(&self,uid:u32,scope:&PreferenceScope)->Result<Vec<u8>>{
        let mut tx=self.pool.begin().await?;let s=read(&mut tx,uid,scope).await?;tx.commit().await?;
        let theme=match s.theme.map(|v|v.value){Some(Setting::Theme(t))=>Some(match t{Theme::System=>Appearance::System,Theme::Light=>Appearance::Light,Theme::Dark=>Appearance::Dark}),None=>None,_=>return Err(Error::Invalid)};
        let language=match s.language.map(|v|v.value){Some(Setting::Language(l))=>Some(match l{Language::English=>Locale::En,Language::Spanish=>Locale::Es}),None=>None,_=>return Err(Error::Invalid)};
        let mut profile=Profile{theme,language,..Profile::default()};advanced::export(&s.advanced,&mut profile)?;profile.encode()
    }
    pub async fn preview_portable_settings(&self,uid:u32,scope:&PreferenceScope,raw:&[u8])->Result<Preview>{
        let profile=Profile::parse(raw)?;
        let mut tx=self.pool.begin().await?;let prior=read(&mut tx,uid,scope).await?;tx.commit().await?;
        let mut diffs=Vec::new();
        for requested in profile.settings(){
            let(key,_)=requested.parts();let(effective,over)=match key{SettingKey::Theme=>(prior.theme.clone(),prior.theme_override),SettingKey::Language=>(prior.language.clone(),prior.language_override)};
            diffs.push(Diff{key,previous_effective:effective,previous_override:over,requested});
        }
        let fingerprint=fingerprint(uid,scope,&prior,&profile)?;
        let advanced_diffs=advanced::diffs(&prior.advanced,&profile);
        Ok(Preview{uid,scope:scope.clone(),prior,profile,diffs,advanced_diffs,fingerprint})
    }
    /// Trusted caller supplies authenticated UID and explicit approval of the
    /// shown diff. Compare exact state again in the same write transaction.
    /// No partial application if advanced fields are not supported.
    pub async fn apply_portable_settings(&mut self,uid:u32,scope:&PreferenceScope,preview:Preview,confirmed:[u8;32],authorized:bool)->Result<Applied>{
        if !authorized||uid!=preview.uid||scope!=&preview.scope{return Err(Error::Denied);}
        if confirmed!=preview.fingerprint{return Err(Error::Unreviewed);}
        if !preview.blocked().is_empty(){return Err(Error::Unsupported);}
        let mut tx=self.pool.begin().await?;
        let current=read(&mut tx,uid,scope).await?;
        if current!=preview.prior||fingerprint(uid,scope,&current,&preview.profile)?!=confirmed{return Err(Error::Stale);}
        let(k,id)=scope.parts();let mut changed=0;
        for d in preview.diffs{
            if d.previous_override==Some(d.requested){continue;}
            let(key,value)=d.requested.parts();
            let n=sqlx::query(include_str!("../queries/owner_preference_set.sql"))
                .bind(i64::from(uid)).bind(k).bind(id).bind(key.name()).bind(value).execute(&mut *tx).await?.rows_affected();
            if n!=1{return Err(Error::Denied);}changed+=1;
        }
        changed+=advanced::apply(&mut tx,uid,scope,preview.advanced_diffs).await?;
        tx.commit().await?;Ok(Applied{changed,fingerprint:confirmed})
    }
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
