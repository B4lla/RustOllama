//! Selective reset to inherited preferences, never reset permissions,
//! credentials, jobs or data. Preview is a read-only transaction.
use super::*;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ResetDiff{
    pub field:Field,pub previous_override:Option<String>,
    pub previous_effective:Option<(String,PreferenceScope)>,pub next_effective:Option<(String,PreferenceScope)>,
}
pub struct ResetPreview{uid:u32,scope:PreferenceScope,fields:Vec<Field>,prior:Snapshot,after:Snapshot,projected:Profile,diffs:Vec<ResetDiff>,fingerprint:[u8;32]}
impl ResetPreview{
    pub fn fields(&self)->&[Field]{&self.fields}
    pub fn scope(&self)->&PreferenceScope{&self.scope}
    pub fn projected(&self)->&Profile{&self.projected}
    pub fn diffs(&self)->&[ResetDiff]{&self.diffs}
    pub fn fingerprint(&self)->[u8;32]{self.fingerprint}
}
fn ordered(fields:&[Field])->Result<Vec<Field>>{
    if fields.is_empty()||fields.len()>Field::ALL.len(){return Err(Error::Invalid);}
    let result:Vec<_>=Field::ALL.into_iter().filter(|f|fields.contains(f)).collect();
    if result.len()!=fields.len(){return Err(Error::Invalid);}Ok(result)
}
fn basic(f:Field)->Option<SettingKey>{match f{Field::Theme=>Some(SettingKey::Theme),Field::Language=>Some(SettingKey::Language),_=>None}}
fn value(s:&Snapshot,f:Field)->Option<(String,PreferenceScope)>{
    match f{
        Field::Theme=>s.theme.as_ref().map(|v|(v.value.parts().1.to_owned(),v.source.clone())),
        Field::Language=>s.language.as_ref().map(|v|(v.value.parts().1.to_owned(),v.source.clone())),
        _=>s.advanced.values.iter().find(|v|v.field==f).map(|v|(v.value.clone(),v.source.clone())),
    }
}
fn override_value(s:&Snapshot,f:Field)->Option<String>{
    match f{
        Field::Theme=>s.theme_override.map(|v|v.parts().1.to_owned()),
        Field::Language=>s.language_override.map(|v|v.parts().1.to_owned()),
        _=>s.advanced.overrides.iter().find(|(k,_)|*k==f).map(|(_,v)|v.clone()),
    }
}
fn fingerprint(uid:u32,scope:&PreferenceScope,fields:&[Field],prior:&Snapshot,after:&Snapshot)->[u8;32]{
    let mut h=Sha256::new();h.update(b"f17-selective-reset-v1");h.update(uid.to_le_bytes());scope_hash(&mut h,scope);
    h.update((fields.len() as u64).to_le_bytes());for f in fields{h.update([*f as u8]);}
    hash_snapshot(&mut h,prior);hash_snapshot(&mut h,after);h.finalize().into()
}
impl Instance{
    /// Fields are explicit; global removal means unset, never an invented
    /// default. Reject unsupported advanced reset before making changes.
    pub async fn preview_settings_reset(&self,uid:u32,scope:&PreferenceScope,fields:&[Field])->Result<ResetPreview>{
        let fields=ordered(fields)?;
        let mut tx=self.pool.begin().await?;
        let prior=read(&mut tx,uid,scope).await?;
        if !prior.advanced.supported&&fields.iter().any(|f|basic(*f).is_none()){return Err(Error::Unsupported);}
        let after=read_excluding(&mut tx,uid,scope,&fields).await?;
        let projected=effective(&after)?;projected.validate_values()?;
        let diffs=fields.iter().map(|&f|ResetDiff{field:f,previous_override:override_value(&prior,f),previous_effective:value(&prior,f),next_effective:value(&after,f)}).collect();
        let fingerprint=fingerprint(uid,scope,&fields,&prior,&after);
        tx.commit().await?;Ok(ResetPreview{uid,scope:scope.clone(),fields,prior,after,projected,diffs,fingerprint})
    }
    pub async fn apply_settings_reset(&mut self,uid:u32,scope:&PreferenceScope,preview:ResetPreview,confirmed:[u8;32],authorized:bool)->Result<Applied>{
        if !authorized||uid!=preview.uid||scope!=&preview.scope{return Err(Error::Denied);}
        if confirmed!=preview.fingerprint{return Err(Error::Unreviewed);}
        let mut tx=self.pool.begin().await?;
        let prior=read(&mut tx,uid,scope).await?;
        let after=read_excluding(&mut tx,uid,scope,&preview.fields).await?;
        if prior!=preview.prior||after!=preview.after||fingerprint(uid,scope,&preview.fields,&prior,&after)!=confirmed{return Err(Error::Stale);}
        let(k,id)=scope.parts();let mut changed=0usize;
        for f in preview.fields{
            let expected=u64::from(override_value(&prior,f).is_some());
            let n=if let Some(key)=basic(f){
                sqlx::query(include_str!("../../queries/owner_preference_clear.sql")).bind(i64::from(uid)).bind(k).bind(id).bind(key.name()).execute(&mut *tx).await?.rows_affected()
            }else{
                sqlx::query("DELETE FROM owner_advanced_preference WHERE owner_id=? AND scope_kind=? AND scope_id=? AND key=?")
                    .bind(&prior.owner).bind(k).bind(id).bind(advanced::key(f)?).execute(&mut *tx).await?.rows_affected()
            };
            if n!=expected{return Err(Error::Stale);}changed+=n as usize;
        }
        let actual=read(&mut tx,uid,scope).await?;
        if actual!=after{return Err(Error::Stale);}
        effective(&actual)?.validate_values()?;
        tx.commit().await?;Ok(Applied{changed,fingerprint:confirmed})
    }
}
