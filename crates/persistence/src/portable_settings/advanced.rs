//! Internal advanced preference storage for the coordinated migration.
//! No schema creation at runtime. Reject unknown or incomplete schema.
use super::{Profile,Density,Compaction,Field,Error,Result,PreferenceScope};
use sqlx::{Sqlite,Transaction};
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AdvancedValue{pub field:Field,pub value:String,pub source:PreferenceScope}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AdvancedDiff{pub field:Field,pub previous_effective:Option<AdvancedValue>,pub previous_override:Option<String>,pub requested:String}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct Snapshot{pub(super) supported:bool,pub(super) values:Vec<AdvancedValue>,pub(super) overrides:Vec<(Field,String)>}
const FIELDS:[(Field,&str);7]=[
    (Field::Density,"density"),(Field::ReducedMotion,"reduced_motion"),(Field::HighContrast,"high_contrast"),
    (Field::EditorFont,"editor_font_percent"),(Field::LineNumbers,"show_line_numbers"),(Field::WrapLines,"wrap_lines"),(Field::Compaction,"compaction"),
];
fn key(field:Field)->Result<&'static str>{FIELDS.iter().find(|(f,_)|*f==field).map(|(_,k)|*k).ok_or(Error::Invalid)}
fn value(field:Field,v:&str)->Result<()>{
    let valid=match field{
        Field::Density=>matches!(v,"compact"|"comfortable"),
        Field::ReducedMotion|Field::HighContrast|Field::LineNumbers|Field::WrapLines=>matches!(v,"true"|"false"),
        Field::EditorFont=>v.parse::<u16>().is_ok_and(|n|(50..=200).contains(&n)&&n.to_string()==v),
        Field::Compaction=>matches!(v,"native"|"manual"|"percent75"|"percent85"|"absolute400k"),
        _=>false,
    };if valid{Ok(())}else{Err(Error::Invalid)}
}
pub(super) fn requested(p:&Profile)->Vec<(Field,String)>{
    let mut r=Vec::new();
    if let Some(v)=p.density{r.push((Field::Density,match v{Density::Compact=>"compact",Density::Comfortable=>"comfortable"}.into()));}
    for(f,v)in[(Field::ReducedMotion,p.reduced_motion),(Field::HighContrast,p.high_contrast),(Field::LineNumbers,p.show_line_numbers),(Field::WrapLines,p.wrap_lines)]{
        if let Some(b)=v{r.push((f,b.to_string()));}
    }
    if let Some(v)=p.editor_font_percent{r.push((Field::EditorFont,v.to_string()));}
    if let Some(v)=p.compaction{r.push((Field::Compaction,match v{Compaction::Native=>"native",Compaction::Manual=>"manual",Compaction::Percent75=>"percent75",Compaction::Percent85=>"percent85",Compaction::Absolute400k=>"absolute400k"}.into()));}
    r
}
pub(super) async fn read(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,owner:&str)->Result<Snapshot>{
    let objects:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name='owner_advanced_preference') OR (type='trigger' AND name IN ('owner_advanced_preference_insert_guard','owner_advanced_preference_update_guard'))")
        .fetch_one(&mut **tx).await?;
    let mut snapshot=Snapshot{supported:objects==3,values:Vec::new(),overrides:Vec::new()};
    if objects==0{return Ok(snapshot);}
    if !snapshot.supported{return Err(Error::Invalid);}
    let(k,id)=scope.parts();
    for(field,name)in FIELDS{
        let row:Option<(String,i64,String)>=sqlx::query_as("SELECT p.value,p.scope_kind,p.scope_id FROM owner_preference_scope s JOIN local_owner l USING(owner_id) JOIN owner_advanced_preference p ON p.owner_id=s.owner_id AND p.key=?4 AND ((p.scope_kind=0 AND p.scope_id='global') OR (p.scope_kind=1 AND p.scope_id=s.workspace_id) OR (p.scope_kind=2 AND p.scope_id=s.project_id) OR (p.scope_kind=3 AND s.kind=3 AND p.scope_id=s.id)) WHERE l.linux_uid=?1 AND s.kind=?2 AND s.id=?3 AND s.live=1 ORDER BY p.scope_kind DESC LIMIT 1")
            .bind(i64::from(uid)).bind(k).bind(id).bind(name).fetch_optional(&mut **tx).await?;
        if let Some((v,k,id))=row{value(field,&v)?;snapshot.values.push(AdvancedValue{field,value:v,source:PreferenceScope::parse(k,&id)?});}
        let row:Option<String>=sqlx::query_scalar("SELECT value FROM owner_advanced_preference WHERE owner_id=? AND scope_kind=? AND scope_id=? AND key=?")
            .bind(owner).bind(k).bind(id).bind(name).fetch_optional(&mut **tx).await?;
        if let Some(v)=row{value(field,&v)?;snapshot.overrides.push((field,v));}
    }
    Ok(snapshot)
}
pub(super) fn diffs(s:&Snapshot,p:&Profile)->Vec<AdvancedDiff>{
    requested(p).into_iter().map(|(field,requested)|AdvancedDiff{field,requested,
        previous_effective:s.values.iter().find(|v|v.field==field).cloned(),
        previous_override:s.overrides.iter().find(|(f,_)|*f==field).map(|(_,v)|v.clone())}).collect()
}
pub(super) async fn apply(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,diffs:Vec<AdvancedDiff>)->Result<usize>{
    let(k,id)=scope.parts();let mut changed=0;
    for d in diffs{
        if d.previous_override.as_ref()==Some(&d.requested){continue;}
        value(d.field,&d.requested)?;
        let n=sqlx::query("INSERT INTO owner_advanced_preference(owner_id,scope_kind,scope_id,key,value) SELECT s.owner_id,s.kind,s.id,?4,?5 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE l.linux_uid=?1 AND s.kind=?2 AND s.id=?3 AND s.live=1 ON CONFLICT(owner_id,scope_kind,scope_id,key) DO UPDATE SET value=excluded.value")
            .bind(i64::from(uid)).bind(k).bind(id).bind(key(d.field)?).bind(d.requested).execute(&mut **tx).await?.rows_affected();
        if n!=1{return Err(Error::Denied);}changed+=1;
    }Ok(changed)
}
pub(super) fn export(s:&Snapshot,p:&mut Profile)->Result<()>{
    for v in &s.values{
        value(v.field,&v.value)?;
        match v.field{
            Field::Density=>p.density=Some(if v.value=="compact"{Density::Compact}else{Density::Comfortable}),
            Field::ReducedMotion=>p.reduced_motion=Some(v.value=="true"),
            Field::HighContrast=>p.high_contrast=Some(v.value=="true"),
            Field::LineNumbers=>p.show_line_numbers=Some(v.value=="true"),
            Field::WrapLines=>p.wrap_lines=Some(v.value=="true"),
            Field::EditorFont=>p.editor_font_percent=Some(v.value.parse().map_err(|_|Error::Invalid)?),
            Field::Compaction=>p.compaction=Some(match v.value.as_str(){"native"=>Compaction::Native,"manual"=>Compaction::Manual,"percent75"=>Compaction::Percent75,"percent85"=>Compaction::Percent85,"absolute400k"=>Compaction::Absolute400k,_=>return Err(Error::Invalid)}),
            _=>return Err(Error::Invalid),
        }
    }Ok(())
}
