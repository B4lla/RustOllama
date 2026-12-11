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
    println!("fingerprint={} blocked={:?}",hex(p.fingerprint()),p.blocked());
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
    if !matches!(command,"lab-export-settings"|"lab-preview-settings"|"lab-apply-settings"|"lab-preview-reset-settings"|"lab-apply-reset-settings"){return Ok(false);}
    let scope=scope(kind,id)?;
    let (confirmation,fields,raw)=match (command,rest){
        ("lab-export-settings",[]) => (None,Vec::new(),None),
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
