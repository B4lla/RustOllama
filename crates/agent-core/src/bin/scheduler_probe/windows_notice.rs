//! Windows desktop toast lab. Fixed WinRT script, no model-generated code,
//! no shell interpolation, no identity registration or elevation. Requires
//! a trusted current-user shortcut and verified private Windows ACLs.
use super::{Root,Result,Scope,Path,PathBuf,File,Read,private_file,optional_file,directory,digest,error,output};
use ai_agent_core::scheduler::{presentation::Notice,durable::sqlite::{DeliveryJournal,DeliveryResolution,DrainStop,NoticeBatch,NoticeSink,SinkResult,SqliteCheckpointStore,MAX_DRAIN_STEPS}};
use serde::Deserialize;
use sha2::{Sha256,Digest};
use sqlx::{Connection,SqliteConnection,sqlite::{SqliteConnectOptions,SqliteJournalMode,SqliteSynchronous}};
use std::{fs::OpenOptions,process::Stdio,time::Duration};
use tokio::{process::Command,io::AsyncWriteExt};

const NAME:&str="scheduler-notice.sqlite3";
const AUMID:&str="RustOllama.Scheduler.Lab";
const TIMEOUT:Duration=Duration::from_secs(8);
// Constant script; body is ASCII aggregate counts on stdin, not an argument
// or code fragment. No activation buttons, URI, task title or prompt.
const SCRIPT:&str=r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try {
    $id = 'RustOllama.Scheduler.Lab'
    $matches = @(Get-StartApps | Where-Object { $_.AppID -ceq $id })
    if ($matches.Count -ne 1) { exit 3 }
    $body = [Console]::In.ReadToEnd()
    if ($body.Length -lt 1 -or $body.Length -gt 256 -or $body -notmatch '^[A-Za-z0-9: \n]+$') { exit 3 }
    [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null
    [Windows.UI.Notifications.ToastNotification, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null
    [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime] > $null
    $xml = [Windows.Data.Xml.Dom.XmlDocument]::new()
    $xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text>RustOllama scheduled tasks</text><text/></binding></visual></toast>')
    $node = $xml.GetElementsByTagName('text').Item(1)
    [void]$node.AppendChild($xml.CreateTextNode($body))
    $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id)
    if ($notifier.Setting.ToString() -ne 'Enabled') { exit 3 }
    $toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
    $notifier.Show($toast)
    exit 0
} catch { exit 4 }
"#;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoticeConfig{pub(super) powershell_sha256:String}
fn message(batch:&NoticeBatch)->Option<String>{
    if batch.records.is_empty()||batch.records.len()>96||batch.scanned_through>batch.through_generation{return None;}
    let mut counts=[0_u64;6];
    for r in &batch.records{
        if r.count==0||r.generation>batch.scanned_through{return None;}
        let i=match r.notice{Notice::Completed=>0,Notice::Failed=>1,Notice::Skipped=>2,Notice::Expired=>3,Notice::Cancelled=>4,Notice::NeedsReview=>5};
        counts[i]=counts[i].checked_add(r.count)?;
    }
    let body=["Completed","Failed","Skipped","Expired","Cancelled","Needs review"].into_iter().zip(counts)
        .filter(|(_,n)|*n>0).map(|(label,n)|format!("{label}: {n}")).collect::<Vec<_>>().join("\n");
    if body.is_empty()||body.len()>256{return None;}Some(body)
}
fn powershell(expected:&str)->Result<(PathBuf,PathBuf)>{
    digest(expected)?;
    let system=std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable")?;
    let system=PathBuf::from(system);
    if !system.is_absolute(){return Err("invalid SystemRoot".into());}
    let system=directory(&system)?;
    let parent=directory(&system.join("System32").join("WindowsPowerShell").join("v1.0"))?;
    if !parent.starts_with(&system){return Err("invalid system path".into());}
    let p=parent.join("powershell.exe");
    let m=private_file(&p)?;
    if m.len()==0||m.len()>64*1024*1024{return Err("invalid system executable size".into());}
    let mut f=File::open(&p)?;let mut h=Sha256::new();let mut b=[0_u8;65536];let mut bytes=0u64;
    loop{let n=f.read(&mut b)?;if n==0{break;}bytes+=n as u64;if bytes>m.len(){return Err("system executable changed".into());}h.update(&b[..n]);}
    if bytes!=m.len()||format!("{:x}",h.finalize())!=expected{return Err("system executable digest mismatch".into());}
    Ok((system,p))
}
pub(super) struct WindowsSink{system:PathBuf,executable:PathBuf,sha:String}
impl WindowsSink{
    pub(super) fn prepare(expected:&str)->Result<Self>{
        let (system,executable)=powershell(expected)?;
        Ok(Self{system,executable,sha:expected.into()})
    }
}
impl NoticeSink for WindowsSink{
    async fn submit(&mut self,batch:&NoticeBatch)->SinkResult{
        let Some(body)=message(batch) else{return SinkResult::NoEffect;};
        if powershell(&self.sha).ok()!=Some((self.system.clone(),self.executable.clone())){return SinkResult::NoEffect;}
        let Some(parent)=self.executable.parent() else{return SinkResult::NoEffect;};
        let system32=self.system.join("System32");
        let Ok(path)=std::env::join_paths([&system32,parent]) else{return SinkResult::NoEffect;};
        let mut cmd=Command::new(&self.executable);
        cmd.env_clear().env("SystemRoot",&self.system).env("WINDIR",&self.system)
            .env("PATH",path).env("PSModulePath",parent.join("Modules"))
            .current_dir(parent).args(["-NoLogo","-NoProfile","-NonInteractive","-Command",SCRIPT])
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        // Current user's desktop identity only; no cloud credentials or
        // arbitrary environment, no policy bypass, no other user's session.
        for key in ["USERPROFILE","APPDATA","LOCALAPPDATA","TEMP","TMP","USERNAME","USERDOMAIN"]{
            if let Some(v)=std::env::var_os(key){cmd.env(key,v);}
        }
        let mut child=match cmd.spawn(){Ok(c)=>c,Err(_)=>return SinkResult::NoEffect};
        let result=tokio::time::timeout(TIMEOUT,async{
            let mut input=child.stdin.take().ok_or_else(||std::io::Error::other("missing stdin"))?;
            input.write_all(body.as_bytes()).await?;input.shutdown().await?;drop(input);
            child.wait().await
        }).await;
        match result{
            Ok(Ok(s)) if s.success()=>SinkResult::Accepted,
            // Even nonzero exit after spawn may be ambiguous. No retry.
            Ok(Ok(_))=>SinkResult::Unknown,
            _=>{let _=child.start_kill();let _=tokio::time::timeout(TIMEOUT,child.wait()).await;SinkResult::Unknown}
        }
    }
}
fn check_paths(root:&Root)->Result<PathBuf>{
    let p=root.path.join(NAME);
    for suffix in ["-wal","-shm","-journal"]{optional_file(&root.path.join(format!("{NAME}{suffix}")))?;}
    Ok(p)
}
async fn journal(root:&Root,install:bool)->Result<SqliteConnection>{
    let p=check_paths(root)?;
    if install{
        for suffix in ["-wal","-shm","-journal"]{
            if root.path.join(format!("{NAME}{suffix}")).exists(){return Err("unexpected notice sidecar".into());}
        }
        OpenOptions::new().write(true).create_new(true).open(&p)?.sync_all()?;
    }
    private_file(&p)?;
    let options=SqliteConnectOptions::new().filename(p).create_if_missing(false).foreign_keys(true)
        .journal_mode(SqliteJournalMode::Delete).synchronous(SqliteSynchronous::Full).busy_timeout(Duration::from_secs(2));
    Ok(SqliteConnection::connect_with(&options).await?)
}
// Fixed journal inside scheduler root; uses same cooperative Root lock
// as editor and service. Source generation anchors reject mismatch. No
// Windows file ID proof, no clone detection or protection of hostile UID.
pub(super) async fn init(root:&Root,scope:&Scope)->Result<()>{
    let mut source=root.connect(false,true).await?;
    let mut store=SqliteCheckpointStore::open(&mut source).await.map_err(error)?;
    let mut conn=journal(root,true).await?;
    DeliveryJournal::install(&mut conn,&mut store,scope).await.map_err(error)?;
    drop(store);source.close().await?;conn.close().await?;
    output(&serde_json::json!({"initialized":true,"app_id":AUMID,"historical_notices_submitted":false}))
}
pub(super) async fn ensure_initialized(root:&Root,scope:&Scope)->Result<()>{
    let mut source=root.connect(false,true).await?;
    let mut store=SqliteCheckpointStore::open(&mut source).await.map_err(error)?;
    let mut conn=journal(root,false).await?;
    let mut j=DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r=j.inspect(&mut store,scope).await.map_err(error)?;
    if r.pending.is_some(){return Err("pending notice requires review".into());}
    Ok(())
}
pub(super) async fn status(root:&Root,scope:&Scope)->Result<()>{
    let mut source=root.connect(false,true).await?;
    let mut store=SqliteCheckpointStore::open(&mut source).await.map_err(error)?;
    let mut conn=journal(root,false).await?;
    let mut j=DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r=j.inspect(&mut store,scope).await.map_err(error)?;
    output(&serde_json::json!({"origin":r.origin_generation,"cursor":r.committed_cursor,"source":r.source_generation,
        "review_sha256":r.pending.map(|p|hex(&p.review_digest)),"display_verified":false}))
}
fn hex(b:&[u8])->String{b.iter().map(|n|format!("{n:02x}")).collect()}
pub(super) async fn resolve(root:&Root,scope:&Scope,expected:&str,resolution:&str)->Result<()>{
    let resolution=match resolution{"accepted"=>DeliveryResolution::ConfirmAccepted,"discard"=>DeliveryResolution::DiscardUncertain,
        _=>return Err("invalid notice resolution".into())};
    let mut source=root.connect(false,true).await?;
    let mut store=SqliteCheckpointStore::open(&mut source).await.map_err(error)?;
    let mut conn=journal(root,false).await?;
    let mut j=DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r=j.inspect(&mut store,scope).await.map_err(error)?.pending.ok_or("no pending notice")?;
    if hex(&r.review_digest)!=expected{return Err("stale notice review".into());}
    let state=j.resolve(&mut store,scope,&r,resolution,true).await.map_err(error)?;
    output(&serde_json::json!({"state":format!("{state:?}"),"replayed":false}))
}
pub(super) async fn drain(root:&Root,scope:&Scope,sink:&mut WindowsSink,limit:u32)->Result<()>{
    if !(1..=MAX_DRAIN_STEPS).contains(&limit){return Err("notice drain bound".into());}
    let mut source=root.connect(false,true).await?;
    let mut store=SqliteCheckpointStore::open(&mut source).await.map_err(error)?;
    let mut conn=journal(root,false).await?;
    let mut j=DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r=j.drain(&mut store,scope,sink,limit,||false).await.map_err(error)?;
    let review=match &r.stop{DrainStop::NeedsReview(p)=>Some(hex(&p.review_digest)),_=>None};
    output(&serde_json::json!({"notice_through":r.through_generation,"batches":r.advanced_batches,
        "stop":match &r.stop{DrainStop::CaughtUp=>"caught_up",DrainStop::Limit=>"limit",DrainStop::Cancelled=>"cancelled",
            DrainStop::NoEffect=>"no_effect",DrainStop::NeedsReview(_)=>"needs_review"},"review_sha256":review,"display_verified":false}))?;
    // No unattended model work after unresolved delivery. Operator may
    // drain a bounded backlog explicitly or resume with a reviewed journal.
    if !matches!(r.stop,DrainStop::CaughtUp){return Err("notice consumer stopped; review status".into());}
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    use ai_agent_core::scheduler::durable::sqlite::NoticeCount;
    #[test]
    fn aggregate_only_and_reject_invalid_bounds(){
        let mut b=NoticeBatch{through_generation:3,scanned_through:3,records:vec![
            NoticeCount{generation:2,notice:Notice::Completed,count:1},
            NoticeCount{generation:3,notice:Notice::Completed,count:2},
            NoticeCount{generation:3,notice:Notice::NeedsReview,count:1}]};
        assert_eq!(message(&b).as_deref(),Some("Completed: 3\nNeeds review: 1"));
        b.records[0].generation=4;assert!(message(&b).is_none());
        b.records[0].generation=2;b.records[0].count=0;assert!(message(&b).is_none());
    }
    #[test]
    fn fixed_identity_and_no_dynamic_script(){
        assert!(SCRIPT.contains(AUMID));assert!(SCRIPT.contains("[Console]::In.ReadToEnd()"));
        assert!(SCRIPT.contains("CreateTextNode"));assert!(!SCRIPT.contains("Invoke-Expression"));
        assert!(!SCRIPT.contains("ExecutionPolicy"));assert!(!SCRIPT.contains("Start-Process"));
    }
}
