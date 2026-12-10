//! Linux-only local consumer for a disposable F16 database. A same-UID
//! hostile process, forged database and physical durability are out of scope.
mod host;
use ai_agent_core::scheduler::durable::sqlite::{
    DeliveryJournal, DeliveryResolution, DrainStop, SqliteCheckpointStore, MAX_DRAIN_STEPS,
};
use ai_agent_core::scheduler::durable::StoreFailure;
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{sqlite::SqliteConnectOptions, Connection, SqliteConnection};
use std::{env, ffi::OsString, fs::{self, File, OpenOptions}, io, os::unix::fs::{MetadataExt, OpenOptionsExt}, path::{Path, PathBuf}, process::ExitCode, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Duration};

const HELP: &str = "F16 Linux notification laboratory (private disposable DB only)
usage:
  ai-daemon-notice-lab <command> <source-dir> <journal-dir> <owner> <workspace> <project|-> <conversation|->
commands:
  init --confirm-private
  status
  receipts <after|-> <through> <limit>
  drain <1..8> --confirm-notify
  resolve <review-sha256> <accepted|discard> --confirm-exclusive
source-dir: existing private directory containing scheduler.sqlite3 (lab v3)
journal-dir: distinct existing private directory; notice-delivery.sqlite3 is created only by init
drain submits generic local notifications to the current UID's session bus via /usr/bin/notify-send.
resolve requires independent confirmation that the old consumer and child submission are no longer active.
No product DB, auto-start, IPC, remote bus, or automatic retry.
";

type Result<T> = std::result::Result<T, LabError>;
#[derive(Debug)]
enum LabError { Arguments, Path, Busy, Unsupported, Store(StoreFailure), Io(io::Error), Sql }
impl std::fmt::Display for LabError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Arguments => f.write_str("invalid arguments"),
            Self::Path => f.write_str("unsafe or incompatible private path"),
            Self::Busy => f.write_str("consumer lease busy"),
            Self::Unsupported => f.write_str("local notification host unavailable"),
            Self::Store(e) => write!(f, "journal or source rejected: {e:?}"),
            Self::Io(e) => write!(f, "local I/O error: {:?}", e.kind()),
            Self::Sql => f.write_str("SQLite connection failed"),
        }
    }
}
impl From<io::Error> for LabError { fn from(e: io::Error) -> Self { Self::Io(e) } }
impl From<StoreFailure> for LabError { fn from(e: StoreFailure) -> Self { Self::Store(e) } }

fn arg(a: &OsString) -> Result<&str> { a.to_str().ok_or(LabError::Arguments) }
fn number<T: std::str::FromStr>(a: &OsString) -> Result<T> { arg(a)?.parse().map_err(|_| LabError::Arguments) }
fn scope(a: &[OsString]) -> Result<Scope> {
    let [owner, workspace, project, conversation] = a else { return Err(LabError::Arguments); };
    Ok(Scope {
        owner: OwnerId::parse(arg(owner)?).map_err(|_| LabError::Arguments)?,
        workspace: WorkspaceId::parse(arg(workspace)?).map_err(|_| LabError::Arguments)?,
        project: if project == "-" { None } else { Some(ProjectId::parse(arg(project)?).map_err(|_| LabError::Arguments)?) },
        conversation: if conversation == "-" { None } else { Some(ConversationId::parse(arg(conversation)?).map_err(|_| LabError::Arguments)?) },
    })
}
fn digest(bytes: &[u8;32]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in bytes { let _ = write!(&mut out, "{b:02x}"); }
    out
}
fn checked_file(path: &Path, uid: u32) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() || m.uid() != uid || m.nlink() != 1 || m.mode() & 0o077 != 0 {
        return Err(LabError::Path);
    }
    Ok(m)
}
fn optional_private_file(path: &Path, uid: u32) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => { checked_file(path, uid)?; Ok(()) },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn check_sidecars(dir: &Path, name: &str, uid: u32) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        optional_private_file(&dir.join(format!("{name}{suffix}")), uid)?;
    }
    Ok(())
}
struct Roots { source: PathBuf, journal: PathBuf, uid: u32 }
impl Roots {
    fn open(source: &Path, journal: &Path) -> Result<Self> {
        let uid = ai_ipc::linux::local_uid().map_err(|_| LabError::Path)?;
        let source = ai_ipc::linux::checked_directory(source).map_err(|_| LabError::Path)?;
        let journal = ai_ipc::linux::checked_directory(journal).map_err(|_| LabError::Path)?;
        if source.starts_with(&journal) || journal.starts_with(&source) { return Err(LabError::Path); }
        checked_file(&source.join("scheduler.sqlite3"), uid)?;
        check_sidecars(&source, "scheduler.sqlite3", uid)?;
        check_sidecars(&journal, "notice-delivery.sqlite3", uid)?;
        Ok(Self { source, journal, uid })
    }
    /// All commands, including review, hold the same cooperative lease.
    /// No unlink on drop; an old inode must not be bypassed.
    fn lock(&self) -> Result<File> {
        let p = self.journal.join("consumer.lock");
        optional_private_file(&p, self.uid)?;
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(&p)?;
        let path = checked_file(&p, self.uid)?;
        let handle = f.metadata()?;
        if (path.dev(), path.ino()) != (handle.dev(), handle.ino()) { return Err(LabError::Path); }
        fs2::FileExt::try_lock_exclusive(&f).map_err(|_| LabError::Busy)?;
        let path = checked_file(&p, self.uid)?;
        if (path.dev(), path.ino()) != (handle.dev(), handle.ino()) { return Err(LabError::Path); }
        Ok(f)
    }
    async fn connections(&self, install: bool) -> Result<(SqliteConnection, SqliteConnection)> {
        let path = self.journal.join("notice-delivery.sqlite3");
        if install {
            // Reserve a new path only; no overwrite or auto-reinstall after failure.
            OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        }
        checked_file(&path, self.uid)?;
        let source = SqliteConnectOptions::new().filename(self.source.join("scheduler.sqlite3"))
            .read_only(true).create_if_missing(false).foreign_keys(true).busy_timeout(Duration::from_secs(2));
        let journal = SqliteConnectOptions::new().filename(path)
            .create_if_missing(false).foreign_keys(true).busy_timeout(Duration::from_secs(2))
            .synchronous(sqlx::sqlite::SqliteSynchronous::Full);
        let source = SqliteConnection::connect_with(&source).await.map_err(|_| LabError::Sql)?;
        let journal = SqliteConnection::connect_with(&journal).await.map_err(|_| LabError::Sql)?;
        Ok((source, journal))
    }
}
enum Command { Init, Status, Receipts(Option<u64>,u64,u32), Drain(u32), Resolve(String,DeliveryResolution) }
fn command(name: &OsString, tail: &[OsString]) -> Result<Command> {
    match (arg(name)?,tail) {
        ("init",[confirm]) if confirm=="--confirm-private" => Ok(Command::Init),
        ("status",[]) => Ok(Command::Status),
        ("receipts",[after,through,limit]) => {
            let after=if after=="-" {None} else {Some(number(after)?)};
            let limit=number(limit)?;
            if !(1..=32).contains(&limit) { return Err(LabError::Arguments); }
            Ok(Command::Receipts(after,number(through)?,limit))
        },
        ("drain",[limit,confirm]) if confirm=="--confirm-notify" => {
            let limit=number(limit)?;
            if !(1..=MAX_DRAIN_STEPS).contains(&limit) { return Err(LabError::Arguments); }
            Ok(Command::Drain(limit))
        },
        ("resolve",[hash,resolution,confirm]) if confirm=="--confirm-exclusive" => {
            let hash=arg(hash)?;
            if hash.len()!=64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                return Err(LabError::Arguments);
            }
            let resolution=match arg(resolution)? {
                "accepted"=>DeliveryResolution::ConfirmAccepted, "discard"=>DeliveryResolution::DiscardUncertain,
                _=>return Err(LabError::Arguments),
            };
            Ok(Command::Resolve(hash.into(),resolution))
        },
        _=>Err(LabError::Arguments),
    }
}
async fn run(args: &[OsString]) -> Result<()> {
    if args.is_empty() || (args.len()==1 && args[0]=="--help") { print!("{HELP}"); return Ok(()); }
    if args.len()<7 { return Err(LabError::Arguments); }
    let command=command(&args[0],&args[7..])?;
    let scope=scope(&args[3..7])?;
    let roots=Roots::open(Path::new(&args[1]),Path::new(&args[2]))?;
    let _lease=roots.lock()?;
    let (mut source,mut journal)=roots.connections(matches!(&command,Command::Init)).await?;
    let mut store=SqliteCheckpointStore::open(&mut source).await?;
    if matches!(&command,Command::Init) {
        DeliveryJournal::install(&mut journal,&mut store,&scope).await?;
        println!("initialized; historical notifications not submitted");
        return Ok(());
    }
    let mut consumer=DeliveryJournal::open(&mut journal).await?;
    match command {
        Command::Init=>return Err(LabError::Arguments),
        Command::Status=>{
            let r=consumer.inspect(&mut store,&scope).await?;
            println!("origin={} cursor={} source={} pending={}",r.origin_generation,r.committed_cursor,r.source_generation,r.pending.is_some());
            if let Some(p)=r.pending { println!("review_sha256={}",digest(&p.review_digest)); }
        },
        Command::Receipts(after,through,limit)=>{
            let r=consumer.receipt_page(&mut store,&scope,after,through,limit).await?;
            for row in r.records {
                println!("start={} end={} status={:?} groups={} transitions={} digest={}",row.start_generation,row.end_generation,row.status,row.groups,row.transitions,digest(&row.batch_digest));
            }
            println!("next={}",r.next.map_or_else(||"none".into(),|n|n.to_string()));
        },
        Command::Resolve(expected,resolution)=>{
            let r=consumer.inspect(&mut store,&scope).await?;
            let review=r.pending.ok_or(LabError::Arguments)?;
            if digest(&review.review_digest)!=expected { return Err(LabError::Arguments); }
            let status=consumer.resolve(&mut store,&scope,&review,resolution,true).await?;
            println!("status={status:?}; no replay");
        },
        Command::Drain(limit)=>{
            let mut sink=host::LinuxSink::prepare(roots.uid)?;
            // Register before the drain. Finish an in-flight batch; stop at
            // the next boundary. No task survives this invocation.
            let mut interrupt=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
            let mut terminate=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let stop=Arc::new(AtomicBool::new(false));
            let flag=Arc::clone(&stop);
            let watcher=tokio::spawn(async move {
                tokio::select! { _=interrupt.recv()=>{}, _=terminate.recv()=>{} }
                flag.store(true,Ordering::Release);
            });
            let result=consumer.drain(&mut store,&scope,&mut sink,limit,||stop.load(Ordering::Acquire)).await;
            watcher.abort();
            let _=watcher.await;
            let report=result?;
            println!("through={} batches={}",report.through_generation,report.advanced_batches);
            match report.stop {
                DrainStop::NeedsReview(p)=>println!("stop=needs_review review_sha256={}",digest(&p.review_digest)),
                other=>println!("stop={other:?}"),
            }
        },
    }
    Ok(())
}
pub async fn main() -> ExitCode {
    let args:Vec<_>=env::args_os().skip(1).collect();
    match run(&args).await {
        Ok(())=>ExitCode::SUCCESS,
        Err(e)=>{eprintln!("notice-lab: {e}");ExitCode::FAILURE}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_require_confirmation_and_bounds() {
        let args=|v:&[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(command(&"drain".into(),&args(&["8","--confirm-notify"])).is_ok());
        assert!(command(&"drain".into(),&args(&["9","--confirm-notify"])).is_err());
        assert!(command(&"drain".into(),&args(&["1"])).is_err());
        assert!(command(&"init".into(),&[]).is_err());
        assert!(command(&"resolve".into(),&args(&["bad","discard","--confirm-exclusive"])).is_err());
    }
    #[tokio::test]
    async fn same_journal_lease_cannot_be_acquired_twice() {
        let tmp=tempfile::tempdir().unwrap();
        let uid=ai_ipc::linux::local_uid().unwrap();
        let roots=Roots{source:tmp.path().join("unused"),journal:tmp.path().into(),uid};
        let first=roots.lock().unwrap();
        assert!(matches!(roots.lock(),Err(LabError::Busy)));
        drop(first);
        assert!(roots.lock().is_ok());
    }
}
