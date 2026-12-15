//! Offline non-secret preferences; UID is obtained from the OS.
use crate::parse_id;
use ai_domain::{Project, Session, Workspace};
use ai_persistence::{Instance, Language, PreferenceScope, Setting, SettingKey, StoreError, Theme};
use std::{ffi::OsString, path::Path, io::{self, Read, Write}};
use ai_persistence::portable_settings::{self as portable, Field};

fn scope(kind: &OsString, id: &OsString) -> Result<PreferenceScope, StoreError> {
    match kind.to_str() {
        Some("global") if id == "global" => Ok(PreferenceScope::Global),
        Some("workspace") => Ok(PreferenceScope::Workspace(parse_id::<Workspace>(id)?)),
        Some("project") => Ok(PreferenceScope::Project(parse_id::<Project>(id)?)),
        Some("session") => Ok(PreferenceScope::Session(parse_id::<Session>(id)?)),
        _ => Err(StoreError::InvalidScope),
    }
}
fn key(raw: &OsString) -> Result<SettingKey, StoreError> {
    match raw.to_str() { Some("theme") => Ok(SettingKey::Theme), Some("language") => Ok(SettingKey::Language), _ => Err(StoreError::InvalidScope) }
}
fn value(k: SettingKey, raw: &OsString) -> Result<Setting, StoreError> {
    match (k, raw.to_str()) {
        (SettingKey::Theme, Some("system")) => Ok(Setting::Theme(Theme::System)),
        (SettingKey::Theme, Some("light")) => Ok(Setting::Theme(Theme::Light)),
        (SettingKey::Theme, Some("dark")) => Ok(Setting::Theme(Theme::Dark)),
        (SettingKey::Language, Some("en")) => Ok(Setting::Language(Language::English)),
        (SettingKey::Language, Some("es")) => Ok(Setting::Language(Language::Spanish)),
        _ => Err(StoreError::InvalidScope),
    }
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    #[cfg(feature = "marketplace-sync-lab")]
    if crate::marketplace_operator::run(args).await? { return Ok(true); }
    #[cfg(any(feature = "model-marketplace",feature = "credential-marketplace"))]
    if catalog_cache_command(args).await? { return Ok(true); }
    #[cfg(feature = "model-marketplace")]
    if library_observation_command(args).await? { return Ok(true); }
    if safety_settings_command(args).await? { return Ok(true); }
    if default_model_command(args).await? { return Ok(true); }
    if operational_command(args).await? { return Ok(true); }
    if profile_command(args).await? { return Ok(true); }
    if portable_command(args).await? { return Ok(true); }
    let [cmd, dir, kind, id, raw_key, rest @ ..] = args else { return Ok(false); };
    let Some(command) = cmd.to_str() else { return Ok(false); };
    if !matches!((command,rest), ("lab-set-preference", [_]) | ("lab-clear-preference" | "lab-resolve-preference", [])) { return Ok(false); }
    let scope = scope(kind,id)?;
    let key = key(raw_key)?;
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        match (command,rest) {
            ("lab-set-preference", [raw]) => db.set_owner_preference(uid,&scope,value(key,raw)?).await?,
            ("lab-clear-preference", []) => db.clear_owner_preference(uid,&scope,key).await?,
            ("lab-resolve-preference", []) => {
                match db.resolve_owner_preference(uid,&scope,key).await? {
                    Some(row) => {
                        let (kind,id) = match &row.source {
                            PreferenceScope::Global => ("global","global"),
                            PreferenceScope::Workspace(id) => ("workspace",id.as_str()),
                            PreferenceScope::Project(id) => ("project",id.as_str()),
                            PreferenceScope::Session(id) => ("session",id.as_str()),
                        };
                        let v = match row.value {
                            Setting::Theme(Theme::System) => "system", Setting::Theme(Theme::Light) => "light", Setting::Theme(Theme::Dark) => "dark",
                            Setting::Language(Language::English) => "en", Setting::Language(Language::Spanish) => "es",
                        };
                        println!("value={v} source_kind={kind} source_id={id}");
                    }
                    None => println!("value=unset"),
                }
            }
            _ => return Err(StoreError::InvalidScope),
        }
        Ok::<(), StoreError>(())
    }.await;
    db.close().await;
    result?;
    Ok(true)
}

const MAX_PROFILE: u64 = 16 * 1024;
fn rejected() -> io::Error { io::Error::other("settings request rejected or unavailable") }
fn fingerprint(raw: &OsString) -> io::Result<[u8;32]> {
    let raw = raw.to_str().ok_or_else(rejected)?;
    if raw.len()!=64 || !raw.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return Err(rejected()); }
    let mut out=[0;32];
    for (i,pair) in raw.as_bytes().chunks_exact(2).enumerate() {
        let s=std::str::from_utf8(pair).map_err(|_|rejected())?;
        let n=u8::from_str_radix(s,16).map_err(|_|rejected())?;
        *out.get_mut(i).ok_or_else(rejected)?=n;
    }
    Ok(out)
}
fn hex(value:[u8;32])->String { value.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("") }
fn read_profile()->io::Result<Vec<u8>> {
    let mut raw=Vec::new();
    io::stdin().lock().take(MAX_PROFILE+1).read_to_end(&mut raw)?;
    if raw.len() as u64>MAX_PROFILE {return Err(rejected());}
    // Validate before taking the offline DB lease; never echo raw input.
    portable::Profile::parse(&raw).map_err(|_|rejected())?;
    Ok(raw)
}
fn field(raw:&OsString)->io::Result<Field>{
    Ok(match raw.to_str().ok_or_else(rejected)?{
        "theme"=>Field::Theme,"language"=>Field::Language,"density"=>Field::Density,
        "reduced_motion"=>Field::ReducedMotion,"high_contrast"=>Field::HighContrast,
        "editor_font_percent"=>Field::EditorFont,"show_line_numbers"=>Field::LineNumbers,"wrap_lines"=>Field::WrapLines,
        "compaction"=>Field::Compaction,"context_tokens"=>Field::ContextTokens,"max_output_tokens"=>Field::MaxOutputTokens,
        "context_margin_tokens"=>Field::ContextMarginTokens,"threads"=>Field::Threads,"gpu_layers"=>Field::GpuLayers,
        "startup_timeout_ms"=>Field::StartupTimeout,"generation_timeout_ms"=>Field::GenerationTimeout,
        "temperature_milli"=>Field::Temperature,"top_p_milli"=>Field::TopP,"top_k"=>Field::TopK,"seed"=>Field::Seed,
        "agent_model_steps"=>Field::AgentModelSteps,"agent_tool_calls"=>Field::AgentToolCalls,
        "agent_total_tokens"=>Field::AgentTotalTokens,"agent_deadline_ms"=>Field::AgentDeadline,"agent_repeats"=>Field::AgentRepeats,
        "parallel_children"=>Field::ParallelChildren,"parallel_jobs"=>Field::ParallelJobs,
        "continue_jobs_on_close"=>Field::ContinueJobsOnClose,"show_usage"=>Field::ShowUsage,
        _=>return Err(rejected()),
    })
}
fn show_preview(p:&portable::Preview){
    println!("fingerprint={}",hex(p.fingerprint()));
    show_preview_details(p);
}
fn show_preview_details(p:&portable::Preview){
    println!("blocked={:?}",p.blocked());
    for d in p.diffs(){println!("change={d:?}");}
    for d in p.advanced_diffs(){println!("change={d:?}");}
    println!("projected={:?}",p.projected());
}
/// Offline command integration. UID never comes from argv. Preview and
/// apply may run in separate processes; apply recomputes the exact review
/// under the exclusive Instance lease and requires the displayed hash.
async fn portable_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    let [cmd,dir,kind,id,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-show-effective-settings"|"lab-export-settings"|"lab-preview-settings"|"lab-apply-settings"|"lab-preview-reset-settings"|"lab-apply-reset-settings"){return Ok(false);}
    let scope=scope(kind,id)?;
    let (confirmation,fields,raw)=match (command,rest){
        ("lab-export-settings"|"lab-show-effective-settings",[]) => (None,Vec::new(),None),
        ("lab-preview-settings",[]) => (None,Vec::new(),Some(read_profile()?)),
        ("lab-apply-settings",[hash]) => (Some(fingerprint(hash)?),Vec::new(),Some(read_profile()?)),
        ("lab-preview-reset-settings",fields) if (1..=29).contains(&fields.len()) =>
            (None,fields.iter().map(field).collect::<io::Result<Vec<_>>>()?,None),
        ("lab-apply-reset-settings",[hash,fields @ ..]) if (1..=29).contains(&fields.len()) =>
            (Some(fingerprint(hash)?),fields.iter().map(field).collect::<io::Result<Vec<_>>>()?,None),
        _=>return Err(rejected().into()),
    };
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    let mut db=Instance::open(&dir).await?;
    let result=async{
        match command{
            "lab-show-effective-settings"=>{
                let effective=db.effective_settings(uid,&scope).await.map_err(|_|rejected())?;
                println!("advanced_schema={} profile={:?}",effective.advanced_schema,effective.profile);
                for (field,source) in effective.sources {println!("field={field:?} source={source:?}");}
            },
            "lab-export-settings"=>{
                let bytes=db.export_portable_settings(uid,&scope).await.map_err(|_|rejected())?;
                io::stdout().lock().write_all(&bytes)?;
            },
            "lab-preview-settings"|"lab-apply-settings"=>{
                let p=db.preview_portable_settings(uid,&scope,raw.as_deref().ok_or_else(rejected)?).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    let a=db.apply_portable_settings(uid,&scope,p,h,true).await.map_err(|_|rejected())?;
                    println!("changed={} fingerprint={}",a.changed,hex(a.fingerprint));
                }else{show_preview(&p);}
            },
            "lab-preview-reset-settings"|"lab-apply-reset-settings"=>{
                let p=db.preview_settings_reset(uid,&scope,&fields).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    let a=db.apply_settings_reset(uid,&scope,p,h,true).await.map_err(|_|rejected())?;
                    println!("changed={} fingerprint={}",a.changed,hex(a.fingerprint));
                }else{
                    println!("fingerprint={}",hex(p.fingerprint()));
                    for d in p.diffs(){println!("reset={d:?}");}
                    println!("projected={:?}",p.projected());
                }
            },
            _=>return Err(rejected()),
        }
        Ok::<(),io::Error>(())
    }.await;
    db.close().await;result?;Ok(true)
}

enum ProfileAction {
    List,
    Show { id: String },
    Save { id: String, revision: u64, name: String, profile: portable::Profile, confirmation: Option<[u8;32]> },
    Delete { id: String, revision: u64, confirmation: Option<[u8;32]> },
    Apply { id: String, revision: u64, scope: PreferenceScope, confirmation: Option<[u8;32]> },
}
fn profile_id(raw:&OsString)->io::Result<String>{
    let s=raw.to_str().ok_or_else(rejected)?;
    if s.is_empty()||s.len()>64||!s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-')){return Err(rejected());}
    Ok(s.to_owned())
}
fn profile_name(raw:&OsString)->io::Result<String>{
    let s=raw.to_str().ok_or_else(rejected)?;
    if s.is_empty()||s.len()>128||s!=s.trim()||s.chars().any(char::is_control){return Err(rejected());}
    Ok(s.to_owned())
}
fn revision(raw:&OsString)->io::Result<u64>{
    let s=raw.to_str().ok_or_else(rejected)?;
    let value=s.parse::<u64>().map_err(|_|rejected())?;
    if value>i64::MAX as u64||s!=value.to_string(){return Err(rejected());}
    Ok(value)
}
impl ProfileAction {
    fn parse(command:&str,args:&[OsString])->io::Result<Self>{
        match(command,args){
            ("lab-list-settings-profiles",[])=>Ok(Self::List),
            ("lab-show-settings-profile",[id])=>Ok(Self::Show{id:profile_id(id)?}),
            ("lab-preview-save-settings-profile",[id,rev,name])|
            ("lab-save-settings-profile",[id,rev,name,_])=>{
                let id=profile_id(id)?;let revision=revision(rev)?;let name=profile_name(name)?;
                let confirmation=args.get(3).map(fingerprint).transpose()?;
                let profile=portable::Profile::parse(&read_profile()?).map_err(|_|rejected())?;
                Ok(Self::Save{id,revision,name,profile,confirmation})
            },
            ("lab-preview-delete-settings-profile",[id,rev])|
            ("lab-delete-settings-profile",[id,rev,_])=>{
                let revision=revision(rev)?;if revision==0{return Err(rejected());}
                Ok(Self::Delete{id:profile_id(id)?,revision,confirmation:args.get(2).map(fingerprint).transpose()?})
            },
            ("lab-preview-apply-settings-profile",[id,rev,kind,target])|
            ("lab-apply-settings-profile",[id,rev,kind,target,_])=>{
                let revision=revision(rev)?;if revision==0{return Err(rejected());}
                Ok(Self::Apply{id:profile_id(id)?,revision,scope:scope(kind,target).map_err(|_|rejected())?,
                    confirmation:args.get(4).map(fingerprint).transpose()?})
            },
            _=>Err(rejected()),
        }
    }
}
fn show_profile(r:&portable::named_profiles::Record){
    // Debug formatting escapes control characters. No arbitrary imported
    // JSON, filesystem path, credential or account data is echoed.
    println!("id={} name={:?} revision={} digest={}",r.id,r.name,r.revision,hex(r.digest));
    println!("profile={:?}",r.profile);
}
async fn profile_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    let [cmd,dir,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-list-settings-profiles"|"lab-show-settings-profile"|
        "lab-preview-save-settings-profile"|"lab-save-settings-profile"|
        "lab-preview-delete-settings-profile"|"lab-delete-settings-profile"|
        "lab-preview-apply-settings-profile"|"lab-apply-settings-profile"){return Ok(false);}
    let action=ProfileAction::parse(command,rest)?;
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    let mut db=Instance::open(&dir).await?;
    let result=async{
        match action{
            ProfileAction::List=>{
                for row in db.list_settings_profiles(uid).await.map_err(|_|rejected())?{
                    println!("id={} name={:?} revision={} digest={}",row.id,row.name,row.revision,hex(row.digest));
                }
            },
            ProfileAction::Show{id}=>{
                let row=db.settings_profile(uid,&id).await.map_err(|_|rejected())?.ok_or_else(rejected)?;
                show_profile(&row);
            },
            ProfileAction::Save{id,revision,name,profile,confirmation}=>{
                let plan=db.preview_save_settings_profile(uid,&id,revision,&name,profile).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    let row=db.apply_settings_profile_change(uid,plan,h,true).await.map_err(|_|rejected())?.ok_or_else(rejected)?;
                    println!("saved=true applied_to_scope=false");show_profile(&row);
                }else{
                    println!("fingerprint={} operation={:?}",hex(plan.fingerprint()),plan.operation());
                    if let Some(prior)=plan.previous(){println!("previous:");show_profile(prior);}
                    if let Some(next)=plan.next(){println!("requested:");show_profile(next);}
                }
            },
            ProfileAction::Delete{id,revision,confirmation}=>{
                let plan=db.preview_delete_settings_profile(uid,&id,revision).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    if db.apply_settings_profile_change(uid,plan,h,true).await.map_err(|_|rejected())?.is_some(){return Err(rejected());}
                    println!("retired=true active_settings_unchanged=true");
                }else{
                    println!("fingerprint={} operation={:?}",hex(plan.fingerprint()),plan.operation());
                    if let Some(prior)=plan.previous(){show_profile(prior);}
                }
            },
            ProfileAction::Apply{id,revision,scope,confirmation}=>{
                let plan=db.preview_named_settings_application(uid,&id,revision,&scope).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    let a=db.apply_named_settings_profile(uid,&scope,plan,h,true).await.map_err(|_|rejected())?;
                    println!("changed={} fingerprint={}",a.changed,hex(a.fingerprint));
                }else{
                    // Only the profile application fingerprint authorizes
                    // the outer operation; never print the nested import hash.
                    println!("fingerprint={}",hex(plan.fingerprint()));
                    show_profile(plan.record());show_preview_details(plan.preview());
                }
            },
        }
        Ok::<(),io::Error>(())
    }.await;
    db.close().await;result?;Ok(true)
}

enum OperationalAction{
    Edit{scope:PreferenceScope,field:Field,raw:Vec<u8>,confirmation:Option<[u8;32]>},
    Execution{scope:PreferenceScope,base:portable::execution::RuntimeProfile,margin:u32,
        budget:portable::execution::RunBudget,ceilings:portable::execution::Ceilings},
    Maintenance,
    MaintenanceEdit{expected:u64,requested:ai_persistence::maintenance_settings::Preferences,confirmation:Option<[u8;32]>},
    Libraries,
}
fn number<T:std::str::FromStr+ToString>(raw:&OsString)->io::Result<T>{
    let s=raw.to_str().ok_or_else(rejected)?;
    let n:T=s.parse().map_err(|_|rejected())?;
    if n.to_string()!=s{return Err(rejected());}
    Ok(n)
}
fn run_budget(a:&[OsString])->io::Result<portable::execution::RunBudget>{
    let [steps,calls,tokens,deadline,repeats,children,jobs]=a else{return Err(rejected());};
    Ok(portable::execution::RunBudget{model_steps:number(steps)?,tool_calls:number(calls)?,
        total_tokens:number(tokens)?,deadline_ms:number(deadline)?,repeats:number(repeats)?,
        parallel_children:number(children)?,parallel_jobs:number(jobs)?})
}
fn execution_arguments(a:&[OsString])->io::Result<OperationalAction>{
    use portable::execution::{RuntimeProfile,BackendRequest,Ceilings};
    use std::time::Duration;
    // Fixed shape and canonical numbers; no arbitrary config, model path,
    // implicit backend, fallback or provider credentials.
    if a.len()!=30{return Err(rejected());}
    let scope=scope(&a[0],&a[1]).map_err(|_|rejected())?;
    let backend=match a[2].to_str(){Some("cpu")=>BackendRequest::Cpu,Some("cuda")=>BackendRequest::Cuda,_=>return Err(rejected())};
    let base=RuntimeProfile{backend,context:number(&a[3])?,max_output:number(&a[4])?,
        threads:number(&a[5])?,gpu_layers:number(&a[6])?,startup_deadline:Duration::from_millis(number(&a[7])?),
        generation_deadline:Duration::from_millis(number(&a[8])?)};
    let margin=number(&a[9])?;
    let budget=run_budget(&a[10..17])?;
    let ceilings=Ceilings{context:number(&a[17])?,max_output:number(&a[18])?,threads:number(&a[19])?,
        gpu_layers:number(&a[20])?,startup_deadline:Duration::from_millis(number(&a[21])?),
        generation_deadline:Duration::from_millis(number(&a[22])?),budget:run_budget(&a[23..30])?};
    Ok(OperationalAction::Execution{scope,base,margin,budget,ceilings})
}
async fn operational_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    let [cmd,dir,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-preview-setting"|"lab-apply-setting"|"lab-preview-execution-settings"|
        "lab-show-maintenance-policy"|"lab-preview-maintenance-settings"|"lab-apply-maintenance-settings"|"lab-list-model-libraries"){return Ok(false);}
    let action=match (command,rest){
        ("lab-preview-setting",[kind,id,key,value])|("lab-apply-setting",[kind,id,key,value,_])=>{
            let scope=scope(kind,id).map_err(|_|rejected())?;
            let field=field(key)?;
            let raw=portable::Profile::single_field(field,value.to_str().ok_or_else(rejected)?)
                .and_then(|p|p.encode()).map_err(|_|rejected())?;
            let confirmation=rest.get(4).map(fingerprint).transpose()?;
            OperationalAction::Edit{scope,field,raw,confirmation}
        },
        ("lab-preview-execution-settings",a)=>execution_arguments(a)?,
        ("lab-show-maintenance-policy",[])=>OperationalAction::Maintenance,
        ("lab-preview-maintenance-settings",[rev,autostart,tray])|
        ("lab-apply-maintenance-settings",[rev,autostart,tray,_])=>{
            let autostart=match autostart.to_str(){Some("on")=>true,Some("off")=>false,_=>return Err(rejected().into())};
            let tray=match tray.to_str(){Some("on")=>Some(true),Some("off")=>Some(false),Some("unset")=>None,_=>return Err(rejected().into())};
            OperationalAction::MaintenanceEdit{expected:revision(rev)?,requested:ai_persistence::maintenance_settings::Preferences{autostart,tray},
                confirmation:rest.get(3).map(fingerprint).transpose()?}
        },
        ("lab-list-model-libraries",[])=>OperationalAction::Libraries,
        _=>return Err(rejected().into()),
    };
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    let mut db=Instance::open(&dir).await?;
    let result=async{
        match action{
            OperationalAction::Edit{scope,field,raw,confirmation}=>{
                let p=db.preview_portable_settings(uid,&scope,&raw).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    let a=db.apply_portable_settings(uid,&scope,p,h,true).await.map_err(|_|rejected())?;
                    println!("field={field:?} impact={:?} changed={} fingerprint={} activated=false",field.impact(),a.changed,hex(a.fingerprint));
                }else{
                    println!("field={field:?} impact={:?} activated=false",field.impact());
                    show_preview(&p);
                }
            },
            OperationalAction::Execution{scope,base,margin,budget,ceilings}=>{
                let resolved=db.prepare_scoped_execution(uid,&scope,base,margin,budget,ceilings).await
                    .map_err(|e|match e{
                        portable::execution::ResolveError::SchemaUnavailable=>io::Error::other("advanced settings schema unavailable"),
                        portable::execution::ResolveError::Execution(e)=>io::Error::other(format!("execution preferences rejected: {e:?}")),
                        _=>rejected(),
                    })?;
                let p=resolved.prepared;
                println!("runtime={:?} budget={:?} context_margin={} input_limit={} compaction={:?}",p.runtime(),p.budget(),p.context_margin(),p.input_limit(),p.compaction());
                for(field,source)in resolved.effective.sources{println!("field={field:?} source={source:?} impact={:?}",field.impact());}
                println!("host_admission_verified=false runtime_activated=false scheduler_changed=false");
            },
            OperationalAction::Maintenance=>{
                use ai_persistence::maintenance_settings as m;
                let s=db.maintenance_settings_status(uid).await.map_err(|_|rejected())?;
                println!("revision={} requested={:?} policy={:?} legacy_autostart_requested={} migration_pending={}",
                    s.owner.revision,s.owner.preferences,m::POLICY,s.legacy_autostart_requested,s.migration_pending());
                println!("service_activated=false backup_encryption_verified=false retention_executed=false");
            },
            OperationalAction::MaintenanceEdit{expected,requested,confirmation}=>{
                let status=db.maintenance_settings_status(uid).await.map_err(|_|rejected())?;
                let review=db.preview_maintenance_settings(uid,expected,requested).await.map_err(|_|rejected())?;
                if let Some(h)=confirmation{
                    let saved=db.apply_maintenance_settings(uid,review,h,true).await.map_err(|_|rejected())?;
                    let observed=db.maintenance_settings_status(uid).await
                        .map_err(|_|io::Error::other("maintenance preference may have been saved; inspect before retrying"))?;
                    if observed.owner!=saved||observed.legacy_autostart_requested!=status.legacy_autostart_requested{
                        return Err(io::Error::other("maintenance preference outcome uncertain; inspect before retrying"));
                    }
                    println!("saved=true revision={} requested={:?} service_activated=false tray_changed=false",saved.revision,saved.preferences);
                }else{
                    println!("saved=false fingerprint={} previous={:?} requested={:?} legacy_autostart_requested={} migration_pending={} service_activated=false",
                        hex(review.fingerprint()),review.previous(),review.requested(),status.legacy_autostart_requested,status.migration_pending());
                }
            },
            OperationalAction::Libraries=>{
                for s in db.model_libraries(uid).await.map_err(|_|rejected())?{
                    println!("library={} volume={} locator={} revision={} policy={:?} binding_verified=false",hex(s.binding.library),hex(s.binding.volume),hex(s.binding.locator),s.revision,s.policy);
                }
            },
        }
        Ok::<(),io::Error>(())
    }.await;
    db.close().await;result?;Ok(true)
}

async fn default_model_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    use ai_persistence::default_model as m;
    let [cmd,dir,kind,id,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-show-default-model"|"lab-preview-default-model"|"lab-apply-default-model"){return Ok(false);}
    let scope=scope(kind,id).map_err(|_|rejected())?;
    let request=match (command,rest){
        ("lab-show-default-model",[])=>None,
        ("lab-preview-default-model",[rev,inherit])|("lab-apply-default-model",[rev,inherit,_]) if inherit=="inherit"=>
            Some((revision(rev)?,None,rest.get(2).map(fingerprint).transpose()?)),
        ("lab-preview-default-model",[rev,library,manifest])|("lab-apply-default-model",[rev,library,manifest,_])=>
            Some((revision(rev)?,Some(m::Selection{library:fingerprint(library)?,manifest:fingerprint(manifest)?}),
                rest.get(3).map(fingerprint).transpose()?)),
        _=>return Err(rejected().into()),
    };
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;let uid=ai_ipc::linux::local_uid()?;
    let mut db=Instance::open(&dir).await?;
    let result=async{
        if let Some((rev,selection,confirmation))=request{
            let review=db.preview_default_model(uid,&scope,rev,selection).await.map_err(|_|rejected())?;
            if let Some(h)=confirmation{
                let s=db.apply_default_model(uid,review,h,true).await.map_err(|_|rejected())?;
                println!("saved=true snapshot={s:?}");
            }else{
                println!("fingerprint={} previous={:?} requested={:?} projected={:?}",hex(review.fingerprint()),review.previous(),review.requested(),review.projected());
            }
        }else{
            println!("snapshot={:?}",db.default_model(uid,&scope).await.map_err(|_|rejected())?);
        }
        println!("installed_verified=false runtime_activated=false fallback_authorized=false");
        Ok::<(),io::Error>(())
    }.await;
    db.close().await;result?;Ok(true)
}

async fn safety_settings_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    use ai_persistence::operational_settings as s;
    let [cmd,dir,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-show-safety-settings"|"lab-preview-safety-settings"|"lab-apply-safety-settings"){return Ok(false);}
    let request=match (command,rest){
        ("lab-show-safety-settings",[])=>None,
        ("lab-preview-safety-settings",[rev,mask,ms,bytes,redirects,wire,decoded])|
        ("lab-apply-safety-settings",[rev,mask,ms,bytes,redirects,wire,decoded,_])=>
            Some((revision(rev)?,s::Settings{ask_mask:number(mask)?,terminal_ms:number(ms)?,terminal_bytes:number(bytes)?,
                browser_redirects:number(redirects)?,browser_wire:number(wire)?,browser_decoded:number(decoded)?},
                rest.get(7).map(fingerprint).transpose()?)),
        _=>return Err(rejected().into()),
    };
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;let uid=ai_ipc::linux::local_uid()?;
    let mut db=Instance::open(&dir).await?;
    let result=async{
        if let Some((rev,p,confirmed))=request{
            let review=db.preview_operational_settings(uid,rev,p).await.map_err(|_|rejected())?;
            if let Some(h)=confirmed{
                let s=db.apply_operational_settings(uid,review,h,true).await.map_err(|_|rejected())?;
                println!("saved=true snapshot={s:?}");
            }else{
                println!("fingerprint={} previous={:?} requested={:?}",hex(review.fingerprint()),review.previous(),review.requested());
            }
        }else{
            println!("snapshot={:?}",db.operational_settings(uid).await.map_err(|_|rejected())?);
        }
        println!("mask_bits=write:1,execute:2,local_git:4,network:8,credential:16,delete:32,install:64; set=ask_if_authorized,unset=deny");
        println!("grants_created=false runtime_activated=false");
        Ok::<(),io::Error>(())
    }.await;
    db.close().await;result?;Ok(true)
}

#[cfg(feature = "model-marketplace")]
async fn library_observation_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    use ai_daemon::model_marketplace::{self as m,linux::Observer};
    let [cmd,dir,owner,library,root,uuid,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-probe-library-binding"|"lab-inspect-model-library"|"lab-assess-model-library"|"lab-verify-preferred-library"|
        "lab-list-library-downloads"|"lab-preview-library-pause"|"lab-apply-library-pause"|
        "lab-preview-library-recovery"|"lab-apply-library-recovery"|"lab-preview-verified-default-library"|
        "lab-apply-verified-default-library"|"lab-preview-preferred-execution"){return Ok(false);}
    let owner=owner.to_str().ok_or_else(rejected)?;
    let library=fingerprint(library)?;
    let uuid=uuid.to_str().ok_or_else(rejected)?;
    enum Action{
        Probe,Inventory,Quota(u64,u64),Preferred(PreferenceScope),
        VerifiedDefault(PreferenceScope,u64,[u8;32],Option<[u8;32]>),
        Execution(OperationalAction),
        Downloads(usize),PreviewPause(usize,String,[u8;32]),
        ApplyPause(usize,String,[u8;32],u64,u64,[u8;32]),
        PreviewRecovery(usize,String,[u8;32]),
        ApplyRecovery(usize,String,[u8;32],u64,u64,[u8;32]),
    }
    let action=match(command,rest){
        ("lab-probe-library-binding",[])=>Action::Probe,
        ("lab-inspect-model-library",[])=>Action::Inventory,
        ("lab-assess-model-library",[reserve,staging])=>Action::Quota(number(reserve)?,number(staging)?),
        ("lab-verify-preferred-library",[kind,id])=>Action::Preferred(scope(kind,id).map_err(|_|rejected())?),
        ("lab-preview-verified-default-library",[kind,id,rev,manifest])|
        ("lab-apply-verified-default-library",[kind,id,rev,manifest,_])=>
            Action::VerifiedDefault(scope(kind,id).map_err(|_|rejected())?,revision(rev)?,fingerprint(manifest)?,
                rest.get(4).map(fingerprint).transpose()?),
        ("lab-preview-preferred-execution",a)=>Action::Execution(execution_arguments(a)?),
        ("lab-list-library-downloads",[max])=>Action::Downloads(number(max)?),
        ("lab-preview-library-pause",[max,job,nonce])=>{
            fingerprint(job)?;
            Action::PreviewPause(number(max)?,job.to_str().ok_or_else(rejected)?.to_owned(),fingerprint(nonce)?)
        },
        ("lab-apply-library-pause",[max,job,nonce,issued,revision,review])=>{
            fingerprint(job)?;
            Action::ApplyPause(number(max)?,job.to_str().ok_or_else(rejected)?.to_owned(),fingerprint(nonce)?,
                number(issued)?,number(revision)?,fingerprint(review)?)
        },
        ("lab-preview-library-recovery",[max,job,nonce])=>{
            fingerprint(job)?;
            Action::PreviewRecovery(number(max)?,job.to_str().ok_or_else(rejected)?.to_owned(),fingerprint(nonce)?)
        },
        ("lab-apply-library-recovery",[max,job,nonce,issued,revision,review])=>{
            fingerprint(job)?;
            Action::ApplyRecovery(number(max)?,job.to_str().ok_or_else(rejected)?.to_owned(),fingerprint(nonce)?,
                number(issued)?,number(revision)?,fingerprint(review)?)
        },
        _=>return Err(rejected().into()),
    };
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    let mut db=Instance::open(&dir).await?;
    let result=async{
        // Resolve OS UID against the stored owner before observing a path.
        let prior=db.model_library_for_owner(uid,owner,library).await.map_err(|_|rejected())?;
        let mut host=Observer::new(uid,owner,library,Path::new(root),uuid).map_err(|_|rejected())?;
        if matches!(&action,Action::Probe){
            let candidate=host.candidate().map_err(|_|rejected())?;
            println!("library={} volume={} locator={} cas_owner={} registered_match={}",
                hex(candidate.binding.library),hex(candidate.binding.volume),hex(candidate.binding.locator),
                hex(candidate.identity.owner),prior.is_some_and(|p|p.binding==candidate.binding));
            println!("registration_performed=false runtime_quiescence_verified=false");
            return Ok::<(),io::Error>(());
        }
        let mut lib=m::open(&db,&mut host,uid,owner,library,true).await.map_err(|_|rejected())?;
        match action{
            Action::Inventory=>{
                let i=lib.inventory(&db,&mut host,||false).await.map_err(|_|rejected())?;
                println!("inventory={} model_count={} unique_model_bytes={}",hex(i.fingerprint()),i.rows().len(),i.unique_model_bytes());
                for row in i.rows(){println!("manifest={} blob={} bytes={} active_aliases={:?} historical_aliases={:?}",row.manifest,row.blob,row.bytes,row.active_aliases,row.historical_aliases);}
            },
            Action::Quota(additional_reservation,staging_copy)=>{
                let a=lib.assess(&db,&mut host,ai_model_store::volume_quota::Demand{additional_reservation,staging_copy},||false).await.map_err(|_|rejected())?;
                println!("assessment={a:?} admitted_logically={} reservation_acquired=false",a.admitted());
            },
            Action::Preferred(scope)=>{
                let o=lib.verify_preferred(&db,&mut host,&scope,|_|true).await.map_err(|_|rejected())?;
                println!("manifest={} blob={} bytes={} inventory={} hash_verified=true",o.manifest,o.blob,o.bytes,hex(o.inventory));
            },
            Action::VerifiedDefault(scope,expected,manifest,confirmation)=>{
                let review=lib.preview_verified_default(&db,&mut host,&scope,expected,manifest,|_|true)
                    .await.map_err(|_|rejected())?;
                if let Some(confirmed)=confirmation{
                    let result=lib.apply_verified_default(&mut db,&mut host,review,confirmed,true,|_|true)
                        .await.map_err(|e|match e{
                            m::Error::ReconciliationRequired=>io::Error::other("default preference outcome uncertain; inspect before retrying"),
                            _=>rejected(),
                        })?;
                    println!("saved=true installed_verified=true snapshot={result:?}");
                }else{
                    println!("saved=false installed_verified=true fingerprint={} previous={:?} projected={:?} manifest={} blob={} bytes={}",
                        hex(review.fingerprint()),review.previous(),review.projected(),review.observed().manifest,
                        review.observed().blob,review.observed().bytes);
                }
            },
            Action::Execution(OperationalAction::Execution{scope,base,margin,budget,ceilings})=>{
                let result=lib.prepare_preferred_execution(&db,&mut host,&scope,base,margin,budget,ceilings,|_|true)
                    .await.map_err(|e|io::Error::other(format!("preferred execution rejected: {e:?}")))?;
                let p=result.execution.prepared;
                println!("manifest={} blob={} bytes={} declared_model_context={} selection_source={:?} selection_revision={} installed_verified=true",
                    result.observed.manifest,result.observed.blob,result.observed.bytes,result.declared_context,
                    result.selected.source,result.selected.revision);
                println!("runtime={:?} budget={:?} context_margin={} input_limit={} compaction={:?}",p.runtime(),p.budget(),p.context_margin(),p.input_limit(),p.compaction());
                for(field,source)in result.execution.effective.sources{println!("field={field:?} source={source:?} impact={:?}",field.impact());}
                println!("host_admission_verified=false scheduler_changed=false");
            },
            Action::Execution(_)=>return Err(rejected()),
            Action::Downloads(max)=>{
                let view=lib.downloads(&db,&mut host,max,||false).await.map_err(|_|rejected())?;
                println!("library_revision={} observed_ms={} inventory={} reserved_bytes={} on_disk_bytes={}",
                    view.revision,view.observed_ms,hex(view.inventory.fingerprint),view.inventory.reserved_bytes,view.inventory.on_disk_bytes);
                for job in &view.inventory.jobs{
                    println!("job={} generation={} received={} total={} on_disk_bytes={} checkpoint={} paused={} readiness={:?} installed=unknown worker_active=unknown",
                        job.id,job.generation,job.progress.received,job.progress.total,job.on_disk_bytes,hex(job.progress.checkpoint),job.paused,view.readiness(job));
                }
            },
            Action::PreviewPause(max,job,nonce)=>{
                let view=lib.preview_download_pause(&db,&mut host,&job,max,nonce,||false).await.map_err(|_|rejected())?;
                println!("applied=false job={} library_revision={} issued_ms={} expires_ms={} review_fingerprint={} generation={} received={} total={} bytes_removed=0",
                    view.job().id,view.revision,view.issued_ms,view.expires_ms(),hex(view.fingerprint()),
                    view.job().generation,view.job().progress.received,view.job().progress.total);
            },
            Action::ApplyPause(max,job,nonce,issued,revision,review)=>{
                let progress=lib.apply_download_pause(&db,&mut host,&job,max,nonce,issued,revision,review,||false)
                    .await.map_err(|e|match e{
                        m::Error::ReconciliationRequired=>io::Error::other("pause outcome uncertain; inspect download inventory before retrying"),
                        _=>rejected(),
                    })?;
                println!("applied=true paused=true job={} received={} total={} checkpoint={} bytes_removed=0",
                    job,progress.received,progress.total,hex(progress.checkpoint));
            },
            Action::PreviewRecovery(max,job,nonce)=>{
                let view=lib.preview_download_recovery(&db,&mut host,&job,max,nonce,||false).await.map_err(|_|rejected())?;
                println!("applied=false job={} library_revision={} issued_ms={} expires_ms={} review_fingerprint={} generation={} committed_bytes={} uncommitted_tail_bytes={} state={:?}",
                    view.job().id,view.revision,view.issued_ms,view.expires_ms(),hex(view.fingerprint()),
                    view.job().generation,view.job().progress.received,view.discarded_tail_bytes(),view.job().state);
            },
            Action::ApplyRecovery(max,job,nonce,issued,revision,review)=>{
                let progress=lib.apply_download_recovery(&db,&mut host,&job,max,nonce,issued,revision,review,||false)
                    .await.map_err(|e|match e{
                        m::Error::ReconciliationRequired=>io::Error::other("recovery outcome uncertain; inspect download inventory before retrying"),
                        _=>rejected(),
                    })?;
                println!("applied=true recovered=true job={} received={} total={} checkpoint={} network_used=false",
                    job,progress.received,progress.total,hex(progress.checkpoint));
            },
            Action::Probe=>return Err(rejected()),
        }
        println!("runtime_activated=false runtime_quiescence_verified=false");
        Ok(())
    }.await;
    db.close().await;result?;Ok(true)
}

#[cfg(any(feature = "model-marketplace",feature = "credential-marketplace"))]
async fn catalog_cache_command(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    use ai_daemon::catalog_cache as cc;
    let [cmd,dir,owner,cache_dir,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !matches!(command,"lab-init-marketplace-cache"|"lab-import-model-catalog"|"lab-search-model-catalog"|
        "lab-search-library-catalog"|"lab-mark-model-catalog"|"lab-import-connector-catalog"|"lab-search-connector-catalog"){return Ok(false);}
    let owner=owner.to_str().ok_or_else(rejected)?;
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let cache_dir=ai_ipc::linux::checked_directory(Path::new(cache_dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    let db=Instance::open(&dir).await?;
    let result=async{
        let initialize=command=="lab-init-marketplace-cache";
        if initialize&&(rest.len()!=1||rest[0]!="--confirm"){return Err(rejected());}
        let mut cache=db.marketplace_sidecar(uid,owner,&cache_dir,initialize).await.map_err(|_|rejected())?;
        let work=async{
            let now=u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map_err(|_|rejected())?.as_millis()).map_err(|_|rejected())?;
            match(command,rest){
                ("lab-init-marketplace-cache",[_])=>println!("cache_created=true authoritative_state_changed=false"),
                #[cfg(feature="model-marketplace")]
                ("lab-import-model-catalog",[gen,digest,fetched,expires,confirm]) if confirm=="--confirm"=>{
                    let bytes=bounded_catalog(4*1024*1024)?;
                    let generation=cc::models::import(&mut cache,number(gen)?,cc::Acquisition{bytes:&bytes,
                        hash:fingerprint(digest)?,fetched:number(fetched)?,expires:number(expires)?,now}).await.map_err(|_|rejected())?;
                    println!("generation={generation} network_used=false");
                },
                #[cfg(feature="model-marketplace")]
                ("lab-search-model-catalog",[query,filters @ ..])=>{
                    let mut r=cc::models::load(&mut cache,now).await.map_err(|_|rejected())?;
                    let f=model_catalog_filters(query,filters)?;
                    if f.local_only{return Err(rejected());}
                    print_model_catalog(&mut r,cache.owner(),&f,now)?;
                },
                #[cfg(feature="model-marketplace")]
                ("lab-search-library-catalog",[library,root,uuid,query,filters @ ..])=>{
                    use ai_daemon::model_marketplace::{self as m,linux::Observer};
                    let library=fingerprint(library)?;
                    let mut host=Observer::new(uid,owner,library,Path::new(root),uuid.to_str().ok_or_else(rejected)?).map_err(|_|rejected())?;
                    let lib=m::open(&db,&mut host,uid,owner,library,true).await.map_err(|_|rejected())?;
                    let mut r=cc::models::load(&mut cache,now).await.map_err(|_|rejected())?;
                    let f=model_catalog_filters(query,filters)?;
                    lib.refresh_catalog(&db,&mut host,&mut r.catalog,now,||false).await.map_err(|_|rejected())?;
                    print_model_catalog(&mut r,cache.owner(),&f,now)?;
                },
                #[cfg(feature="model-marketplace")]
                ("lab-mark-model-catalog",[gen,cat_hash,marks,model,version,variant,digest,favorite,expires,confirm,tags @ ..]) if confirm=="--confirm"=>{
                    use ai_model_store::marketplace::Key;
                    if tags.len()>16{return Err(rejected());}
                    let text=|s:&OsString|s.to_str().map(str::to_owned).ok_or_else(rejected);
                    let favorite=match favorite.to_str(){Some("on")=>true,Some("off")=>false,_=>return Err(rejected())};
                    let edit=cc::models::MarkEdit{catalog_generation:number(gen)?,catalog_hash:fingerprint(cat_hash)?,
                        marks_generation:number(marks)?,key:Key{model:text(model)?,version:text(version)?,variant:text(variant)?},
                        digest:fingerprint(digest)?,favorite,tags:tags.iter().map(text).collect::<io::Result<Vec<_>>>()?,expires:number(expires)?};
                    let g=cc::models::mark(&mut cache,edit,now,true).await.map_err(|_|rejected())?;
                    println!("marks_generation={g} catalog_ttl_changed=false");
                },
                #[cfg(feature="credential-marketplace")]
                ("lab-import-connector-catalog",[workspace,project,conversation,gen,digest,fetched,expires,confirm]) if confirm=="--confirm"=>{
                    let scope=cache_scope(owner,workspace,project,conversation)?;
                    let bytes=bounded_catalog(2*1024*1024)?;
                    let generation=cc::connectors::import(&mut cache,&scope,number(gen)?,cc::Acquisition{bytes:&bytes,
                        hash:fingerprint(digest)?,fetched:number(fetched)?,expires:number(expires)?,now}).await.map_err(|_|rejected())?;
                    println!("generation={generation} network_used=false");
                },
                #[cfg(feature="credential-marketplace")]
                ("lab-search-connector-catalog",[workspace,project,conversation,query])=>{
                    use ai_tool_broker::marketplace_catalog::Filter;
                    let scope=cache_scope(owner,workspace,project,conversation)?;
                    let mut r=cc::connectors::load(&mut cache,&scope,now).await.map_err(|_|rejected())?;
                    let f=Filter{query:Some(query.to_str().ok_or_else(rejected)?.to_owned()),..Filter::default()};
                    let mut cursor=None;let expected=r.catalog.revision();
                    loop{
                        let page=r.catalog.page(&scope,expected,&f,cursor.as_ref(),100,now).map_err(|_|rejected())?;
                        for c in page.cards{println!("entry={:?} digest={} freshness={:?} trust=unverified installation=unknown connection=unknown",c.entry,hex(c.digest),c.freshness);}
                        cursor=page.next;if cursor.is_none(){break;}
                    }
                    println!("generation={} digest={} fetched={} expires={} network_used=false",r.generation,hex(r.hash),r.fetched,r.expires);
                },
                _=>return Err(rejected()),
            }
            Ok::<(),io::Error>(())
        }.await;
        let closed=cache.close().await.map_err(|_|rejected());
        work?;closed?;Ok::<(),io::Error>(())
    }.await;
    db.close().await;result?;Ok(true)
}
#[cfg(any(feature="model-marketplace",feature="credential-marketplace"))]
fn bounded_catalog(max:usize)->io::Result<Vec<u8>>{
    let mut bytes=Vec::new();io::stdin().lock().take((max+1) as u64).read_to_end(&mut bytes)?;
    if bytes.is_empty()||bytes.len()>max{return Err(rejected());}Ok(bytes)
}
#[cfg(feature="credential-marketplace")]
fn cache_scope(owner:&str,workspace:&OsString,project:&OsString,conversation:&OsString)->io::Result<ai_tool_broker::Scope>{
    let project=project.to_str().ok_or_else(rejected)?;
    ai_tool_broker::Scope::parse_operator_scope(owner,workspace.to_str().ok_or_else(rejected)?,
        if project=="-"{None}else{Some(project)},conversation.to_str().ok_or_else(rejected)?).map_err(|_|rejected())
}

#[cfg(feature="model-marketplace")]
fn model_catalog_filters(query:&OsString,args:&[OsString])->io::Result<ai_model_store::marketplace::Filter>{
    use ai_model_store::marketplace::Filter;
    if args.len()>20{return Err(rejected());}
    let mut f=Filter{query:Some(query.to_str().ok_or_else(rejected)?.to_owned()),..Filter::default()};
    let mut it=args.iter();let mut seen=std::collections::BTreeSet::new();
    while let Some(k)=it.next(){
        let k=k.to_str().ok_or_else(rejected)?;
        if !seen.insert(k){return Err(rejected());}
        match k{
            "--local-only"=>f.local_only=true,"--favorites"=>f.favorites_only=true,
            "--vision"=>f.claimed_vision=true,"--tools"=>f.claimed_tools=true,
            "--max-bytes"=>f.max_bytes=Some(number(it.next().ok_or_else(rejected)?)?),
            "--min-context"=>f.min_context=Some(number(it.next().ok_or_else(rejected)?)?),
            "--architecture"|"--quantization"|"--license"|"--tag"=>{
                let v=it.next().and_then(|v|v.to_str()).ok_or_else(rejected)?.to_owned();
                match k{"--architecture"=>f.architecture=Some(v),"--quantization"=>f.quantization=Some(v),
                    "--license"=>f.license=Some(v),"--tag"=>f.tag=Some(v),_=>return Err(rejected())}
            },
            _=>return Err(rejected()),
        }
    }Ok(f)
}
#[cfg(feature="model-marketplace")]
fn print_model_catalog(r:&mut ai_daemon::catalog_cache::Restored<ai_model_store::marketplace::Catalog>,owner:[u8;32],
    f:&ai_model_store::marketplace::Filter,now:u64)->io::Result<()>{
    let rev=r.catalog.revision();let mut cursor=None;
    loop{
        let p=r.catalog.page(owner,rev,f,cursor.as_ref(),100,now).map_err(|_|rejected())?;
        for c in p.cards{println!("entry={:?} digest={} expired={} favorite={} tags={:?} availability={:?} hash_verified=false runtime_loaded=unknown",
            c.entry,hex(c.digest),c.expired,c.favorite,c.tags,c.availability);}
        cursor=p.next;if cursor.is_none(){break;}
    }
    println!("generation={} digest={} fetched={} expires={} network_used=false",r.generation,hex(r.hash),r.fetched,r.expires);
    Ok(())
}
