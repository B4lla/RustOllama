//! Native read-only review of an explicitly supplied offline Git status capture.
//! Raw bytes are data, never filesystem targets or executable commands.
use crate::{Action, ControlSpec, Display, Locale, Panel, Row, Text};
use ai_git_inspect::{Branch, Entry, EntryKind, Head, Snapshot, MAX_BYTES, parse_status};
use std::{
    ffi::OsString,
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

const PAGE: usize = 50;
const PREVIEW_BYTES: usize = 120;
const DETAIL_BYTES: usize = 512;

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<PathBuf>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i, a)| (a == "--git-status-capture").then_some(i)).collect();
    if positions.is_empty() { return Ok((args, None)); }
    if positions.len() != 1 || positions[0] == 0 || positions[0].checked_add(2) != Some(args.len()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "--git-status-capture must follow fixture/session arguments and precede optional --diagnostic-dir"));
    }
    let mut tail = args.split_off(positions[0]);
    let path = tail.pop().filter(|v| !v.is_empty() && v != "--session-dir" && v != "--session-slot")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing capture file"))?;
    Ok((args, Some(PathBuf::from(path))))
}

// Operator-selected trusted Git executable. No PATH lookup or automatic root discovery.
#[cfg(all(target_os="linux",feature="offline-db"))]
pub(crate) fn split_project_git(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<(PathBuf,bool)>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--project-git"||a=="--project-git-write-lab").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--project-git requires an existing absolute canonical trusted Git executable");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(2)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let path=PathBuf::from(&tail[1]);
    if !valid_executable(&path){return Err(invalid());}
    Ok((args,Some((path,tail[0]=="--project-git-write-lab"))))
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn valid_executable(path:&Path)->bool{
    use std::os::unix::fs::PermissionsExt;
    path.is_absolute()&&fs::canonicalize(path).is_ok_and(|p|p==path)&&
        fs::symlink_metadata(path).is_ok_and(|m|m.is_file()&&m.permissions().mode()&0o111!=0&&m.permissions().mode()&0o022==0)
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn git_directory(root:&Path)->Result<PathBuf,Failure>{
    // Require an exact repository root, not parent discovery, a linked
    // worktree, submodule gitfile, or aliased .git directory.
    if !root.is_absolute()||fs::canonicalize(root).map_err(|_|Failure::Io)?!=root||
        !fs::symlink_metadata(root).map_err(|_|Failure::Io)?.is_dir(){return Err(Failure::UnsafeFile);}
    let git=root.join(".git");
    if !fs::symlink_metadata(&git).map_err(|_|Failure::Repository)?.is_dir()||
        fs::canonicalize(&git).map_err(|_|Failure::Repository)?!=git{return Err(Failure::Repository);}
    Ok(git)
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn run_git(root:&Path,binary:&Path,args:&[&str],flag:&AtomicBool)->Result<Vec<u8>,Failure>{
    use std::{process::{Command,Stdio},sync::mpsc,time::{Duration,Instant}};
    check_cancel(flag)?;
    if !valid_executable(binary){return Err(Failure::UnsafeFile);}
    let git=git_directory(root)?;
    // Fixed argv only, no shell. The operator must trust the repository and
    // its local config/filters; these flags are not a process sandbox.
    let mut child=Command::new(binary).current_dir(root).env_clear()
        .env("GIT_DIR",&git).env("GIT_WORK_TREE",root)
        .env("GIT_CONFIG_NOSYSTEM","1").env("GIT_CONFIG_GLOBAL","/dev/null")
        .env("GIT_TERMINAL_PROMPT","0").env("GIT_OPTIONAL_LOCKS","0").env("LC_ALL","C")
        .env("GIT_ALLOW_PROTOCOL","").env("GIT_NO_LAZY_FETCH","1")
        .args(["--no-pager","--no-optional-locks","--literal-pathspecs","-c","core.fsmonitor=false","-c","core.hooksPath=/dev/null",
            "-c","core.untrackedCache=false","-c","core.preloadIndex=false","-c","status.submoduleSummary=false",
            "-c","color.ui=false","-c","core.quotePath=true"])
        .args(args)
        .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(|_|Failure::Worker)?;
    let result=(||{
        let stdout=child.stdout.take().ok_or(Failure::Worker)?;
        let(tx,rx)=mpsc::sync_channel(1);
        std::thread::Builder::new().name("rust-ai-git-output".into()).spawn(move||{
            let mut raw=Vec::new();
            let result=stdout.take((MAX_BYTES+1) as u64).read_to_end(&mut raw).map_err(|_|Failure::Io)
                .and_then(|_|if raw.len()>MAX_BYTES{Err(Failure::Limit)}else{Ok(raw)});
            let _=tx.send(result);
        }).map_err(|_|Failure::Worker)?;
        let deadline=Instant::now()+Duration::from_secs(8);
        let mut bytes=None;let mut status=None;
        loop{
            check_cancel(flag)?;
            if Instant::now()>=deadline{return Err(Failure::Timeout);}
            if bytes.is_none(){
                match rx.try_recv(){
                    Ok(result)=>bytes=Some(result?),
                    Err(mpsc::TryRecvError::Empty)=>{},
                    Err(mpsc::TryRecvError::Disconnected)=>return Err(Failure::Worker),
                }
            }
            if status.is_none(){
                status=child.try_wait().map_err(|_|Failure::Io)?;
                if status.as_ref().is_some_and(|s|!s.success()){return Err(Failure::Repository);}
            }
            if status.is_some()&&bytes.is_some(){
                let raw=bytes.take().ok_or(Failure::Io)?;
                check_cancel(flag)?;return Ok(raw);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err(){let _=child.kill();let _=child.wait();}
    result
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn read_live(root:&Path,binary:&Path,flag:&AtomicBool)->Result<Snapshot,Failure>{
    parse(&run_git(root,binary,&["status","--porcelain=v2","--branch","-z","--untracked-files=all","--ignore-submodules=all"],flag)?)
}
#[derive(Clone,PartialEq,Eq)]
struct LocalBranch{name:String,oid:String}
#[derive(Clone)]
struct BranchPlan{target:LocalBranch,observed:Snapshot,fast_forward:bool}
fn parse_local_branches(raw:&[u8])->Result<Vec<LocalBranch>,Failure>{parse_branch_refs(raw,"refs/heads/")}
fn parse_branch_refs(raw:&[u8],prefix:&str)->Result<Vec<LocalBranch>,Failure>{
    if raw.len()>MAX_BYTES{return Err(Failure::Limit);}
    if !raw.is_empty()&&!raw.ends_with(b"\n"){return Err(Failure::Invalid);}
    let text=std::str::from_utf8(raw).map_err(|_|Failure::Invalid)?;
    let mut branches:Vec<LocalBranch>=Vec::new();
    for line in text.split_terminator('\n'){
        if branches.len()>=ai_git_inspect::MAX_RECORDS{return Err(Failure::Limit);}
        let (reference,oid)=line.split_once('\0').ok_or(Failure::Invalid)?;
        let name=reference.strip_prefix(prefix).ok_or(Failure::Invalid)?;
        if name.is_empty()||name.len()>1024||name.chars().any(|c|c.is_control())||
            !matches!(oid.len(),40|64)||!oid.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))||
            branches.last().is_some_and(|b|b.name.as_str()>=name){return Err(Failure::Invalid);}
        branches.push(LocalBranch{name:name.to_owned(),oid:oid.to_owned()});
    }
    Ok(branches)
}
fn switchable_name(name:&str)->bool{
    // Deliberately narrower than Git's ref grammar; never revision syntax,
    // a previous-checkout expression, option, ambiguous HEAD or path argument.
    !name.is_empty()&&!name.starts_with('-')&&name!="HEAD"&&name!="@"&&
    name.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'/'|b'-'|b'_'|b'.'))&&
    !name.contains("..")&&name.split('/').all(|p|!p.is_empty()&&!p.starts_with('.')&&!p.ends_with('.')&&!p.ends_with(".lock"))
}
fn clean_for_switch(s:&Snapshot,target:&LocalBranch)->bool{
    s.entries.is_empty()&&matches!(&s.head,Head::Commit(_))&&
        matches!(&s.branch,Branch::Named(name) if name!=target.name.as_bytes())&&switchable_name(&target.name)
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn read_local_branches(root:&Path,binary:&Path,flag:&AtomicBool)->Result<Vec<LocalBranch>,Failure>{
    let raw=run_git(root,binary,&["for-each-ref","--sort=refname","--format=%(refname)%00%(objectname)","refs/heads/"],flag)?;
    parse_local_branches(&raw)
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn read_remote_branches(root:&Path,binary:&Path,flag:&AtomicBool)->Result<Vec<LocalBranch>,Failure>{
    let raw=run_git(root,binary,&["for-each-ref","--sort=refname","--format=%(refname)%00%(objectname)","refs/remotes/"],flag)?;
    parse_branch_refs(&raw,"refs/remotes/")
}
#[derive(Clone)]
struct ComparePlan{target:LocalBranch,head:String,remote:bool}
#[derive(Clone)]
struct BranchComparison{target:LocalBranch,head:String,ahead:u64,behind:u64}
fn parse_divergence(raw:&[u8])->Result<(u64,u64),Failure>{
    let s=std::str::from_utf8(raw).map_err(|_|Failure::Invalid)?.strip_suffix('\n').ok_or(Failure::Invalid)?;
    let (a,b)=s.split_once('\t').ok_or(Failure::Invalid)?;
    let number=|v:&str|if !v.is_empty()&&v.len()<=20&&v.bytes().all(|c|c.is_ascii_digit()){v.parse::<u64>().map_err(|_|Failure::Invalid)}else{Err(Failure::Invalid)};
    Ok((number(a)?,number(b)?))
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn compare_branches(root:&Path,binary:&Path,plan:ComparePlan,flag:&AtomicBool)->Result<BranchComparison,Failure>{
    let verify=||->Result<(),Failure>{
        let current=read_live(root,binary,flag)?;
        if current.head!=Head::Commit(plan.head.clone()){return Err(Failure::Changed);}
        let refs=if plan.remote{read_remote_branches(root,binary,flag)?}else{read_local_branches(root,binary,flag)?};
        if !refs.contains(&plan.target){return Err(Failure::Changed);}Ok(())
    };
    // Only observed full object IDs, never user-supplied revision expressions.
    let valid=|id:&str|matches!(id.len(),40|64)&&id.bytes().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f'));
    if !valid(&plan.head)||!valid(&plan.target.oid){return Err(Failure::Invalid);}
    verify()?;
    let range=format!("{}...{}",plan.head,plan.target.oid);
    let (ahead,behind)=parse_divergence(&run_git(root,binary,&["rev-list","--left-right","--count",&range,"--"],flag)?)?;
    verify()?;Ok(BranchComparison{target:plan.target,head:plan.head,ahead,behind})
}
fn fast_forward_eligible(s:&Snapshot,target:&LocalBranch)->bool{
    branch_creation_eligible(s)&&switchable_name(&target.name)&&target.name.contains('/')&&!target.name.ends_with("/HEAD")&&
    s.tracking.as_ref().is_some_and(|t|t.upstream==target.name.as_bytes()&&t.ahead==Some(0)&&t.behind.is_some_and(|n|n>0))
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn fast_forward(root:&Path,binary:&Path,plan:BranchPlan,flag:&AtomicBool)->GitResult{
    let reject=||GitResult::Index(IndexReceipt::Rejected,None);
    let uncertain=||GitResult::Index(IndexReceipt::Uncertain,None);
    let strict=||parse(&run_git(root,binary,&["status","--porcelain=v2","--branch","-z","--untracked-files=all","--ignore-submodules=none"],flag)?);
    let idle=||->bool{
        let Ok(dir)=git_directory(root)else{return false;};
        ["MERGE_HEAD","CHERRY_PICK_HEAD","REVERT_HEAD","rebase-apply","rebase-merge","sequencer","BISECT_START","index.lock"].iter().all(|name|matches!(fs::symlink_metadata(dir.join(name)),Err(e) if e.kind()==io::ErrorKind::NotFound))
    };
    let Ok(fresh)=strict()else{return reject();};
    if fresh!=plan.observed||!idle()||!fast_forward_eligible(&fresh,&plan.target){return reject();}
    let Head::Commit(head)=&fresh.head else{return reject();};
    let Branch::Named(current)=&fresh.branch else{return reject();};
    let Ok(upstream)=run_git(root,binary,&["rev-parse","--symbolic-full-name","@{upstream}"],flag)else{return reject();};
    if upstream!=format!("refs/remotes/{}\n",plan.target.name).as_bytes(){return reject();}
    let Ok(comparison)=compare_branches(root,binary,ComparePlan{target:plan.target.clone(),head:head.clone(),remote:true},flag)else{return reject();};
    if comparison.ahead!=0||fresh.tracking.as_ref().and_then(|t|t.behind)!=Some(comparison.behind){return reject();}
    let Ok(before)=read_local_branches(root,binary,flag)else{return reject();};
    if !before.iter().any(|b|b.name.as_bytes()==current&&b.oid==*head){return reject();}
    if !idle()||strict().ok().as_ref()!=Some(&fresh){return reject();}
    // Merge the exact observed cached commit, never a remote URL or mutable branch name.
    if run_git(root,binary,&["-c","submodule.recurse=false","-c","merge.autostash=false","merge","--ff-only","--no-overwrite-ignore","--no-autostash","--no-edit","--no-stat","--",&plan.target.oid],flag).is_err(){return uncertain();}
    let Ok(after)=strict()else{return uncertain();};
    let mut expected=before;
    for b in &mut expected{if b.name.as_bytes()==current{b.oid=plan.target.oid.clone();}}
    if after.branch!=fresh.branch||after.head!=Head::Commit(plan.target.oid.clone())||!after.entries.is_empty()||!idle()||
       !after.tracking.as_ref().is_some_and(|t|t.upstream==plan.target.name.as_bytes()&&t.ahead==Some(0)&&t.behind==Some(0))||
       !read_local_branches(root,binary,flag).is_ok_and(|b|b==expected)||!read_remote_branches(root,binary,flag).is_ok_and(|b|b.contains(&plan.target)){return uncertain();}
    GitResult::Index(IndexReceipt::Applied,Some(after))
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn switch_branch(root:&Path,binary:&Path,plan:BranchPlan,flag:&AtomicBool)->GitResult{
    let reject=||GitResult::Index(IndexReceipt::Rejected,None);
    let uncertain=||GitResult::Index(IndexReceipt::Uncertain,None);
    let Ok(fresh)=read_live(root,binary,flag)else{return reject();};
    if fresh!=plan.observed||!clean_for_switch(&fresh,&plan.target){return reject();}
    let Ok(branches)=read_local_branches(root,binary,flag)else{return reject();};
    if !branches.contains(&plan.target){return reject();}
    // Status used by the normal view ignores submodules. Independently
    // insist on no tracked submodule changes before changing the worktree.
    let Ok(raw)=run_git(root,binary,&["status","--porcelain=v2","--branch","-z","--untracked-files=all","--ignore-submodules=none"],flag)else{return reject();};
    let Ok(strict)=parse(&raw)else{return reject();};
    if strict!=fresh{return reject();}
    if run_git(root,binary,&["switch","--no-guess","--no-recurse-submodules","--no-overwrite-ignore","--",&plan.target.name],flag).is_err(){return uncertain();}
    let Ok(after)=read_live(root,binary,flag)else{return uncertain();};
    if after.branch!=Branch::Named(plan.target.name.into_bytes())||after.head!=Head::Commit(plan.target.oid)||!after.entries.is_empty(){return uncertain();}
    GitResult::Index(IndexReceipt::Applied,Some(after))
}
#[derive(Clone)]
struct CommitPlan{message:String,observed:Snapshot,create_branch:bool}
fn branch_creation_eligible(s:&Snapshot)->bool{
    matches!(&s.head,Head::Commit(_))&&matches!(&s.branch,Branch::Named(_))&&s.entries.is_empty()
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn create_local_branch(root:&Path,binary:&Path,plan:CommitPlan,flag:&AtomicBool)->GitResult{
    let reject=||GitResult::Index(IndexReceipt::Rejected,None);
    let uncertain=||GitResult::Index(IndexReceipt::Uncertain,None);
    if !switchable_name(&plan.message)||plan.message.len()>1024{return reject();}
    let Ok(fresh)=read_live(root,binary,flag)else{return reject();};
    if fresh!=plan.observed||!branch_creation_eligible(&fresh){return reject();}
    let Head::Commit(oid)=&fresh.head else{return reject();};
    let Ok(before)=read_local_branches(root,binary,flag)else{return reject();};
    if before.iter().any(|b|b.name==plan.message||b.name.starts_with(&format!("{}/",plan.message))||plan.message.starts_with(&format!("{}/",b.name))){return reject();}
    // Explicit object ID, no force, no checkout and no upstream configuration.
    if run_git(root,binary,&["branch","--no-track","--",&plan.message,oid],flag).is_err(){return uncertain();}
    let Ok(after)=read_live(root,binary,flag)else{return uncertain();};
    let Ok(branches)=read_local_branches(root,binary,flag)else{return uncertain();};
    let mut expected=before;expected.push(LocalBranch{name:plan.message,oid:oid.clone()});expected.sort_by(|a,b|a.name.cmp(&b.name));
    if after!=fresh||branches!=expected{return uncertain();}
    GitResult::Index(IndexReceipt::Applied,Some(after))
}
fn commit_eligible(s:&Snapshot)->bool{
    matches!(&s.head,Head::Commit(_))&&matches!(&s.branch,Branch::Named(_))&&!s.entries.is_empty()&&
        s.entries.iter().all(|e|e.staged()&&!e.unstaged()&&e.kind==EntryKind::Ordinary&&literal_file(e).is_some())
}
fn valid_commit_message(s:&str)->bool{
    !s.trim().is_empty()&&s.len()<=1024&&!s.chars().any(|c|c.is_control()||
        matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn oid_line(raw:&[u8])->Option<&str>{
    let s=std::str::from_utf8(raw).ok()?.strip_suffix('\n')?;
    (matches!(s.len(),40|64)&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).then_some(s)
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn commit_index(root:&Path,binary:&Path,plan:CommitPlan,flag:&AtomicBool)->GitResult{
    let reject=||GitResult::Index(IndexReceipt::Rejected,None);
    let uncertain=||GitResult::Index(IndexReceipt::Uncertain,None);
    let Ok(git)=git_directory(root)else{return reject();};
    // Refuse merge/rebase/cherry-pick/revert/am/bisect or a sequencer.
    for marker in ["MERGE_HEAD","CHERRY_PICK_HEAD","REVERT_HEAD","REBASE_HEAD","rebase-merge","rebase-apply","sequencer","BISECT_LOG"]{
        match fs::symlink_metadata(git.join(marker)){
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
            _=>return reject(),
        }
    }
    let Ok(raw)=run_git(root,binary,&["status","--porcelain=v2","--branch","-z","--untracked-files=all","--ignore-submodules=none"],flag)else{return reject();};
    let Ok(fresh)=parse(&raw)else{return reject();};
    if fresh!=plan.observed||!commit_eligible(&fresh)||!valid_commit_message(&plan.message){return reject();}
    let Head::Commit(parent)=&fresh.head else{return reject();};
    // Explicit confirmed operation: write-tree may create local tree objects;
    // no branch or index transition is claimed until the commit is verified.
    let Ok(tree_raw)=run_git(root,binary,&["write-tree"],flag)else{return reject();};
    let Some(tree)=oid_line(&tree_raw)else{return reject();};
    if run_git(root,binary,&["commit","--no-gpg-sign","--no-verify","--cleanup=verbatim","-m",&plan.message,"--"],flag).is_err(){return uncertain();}
    let Ok(after)=read_live(root,binary,flag)else{return uncertain();};
    if after.branch!=fresh.branch||after.head==fresh.head||!after.entries.is_empty(){return uncertain();}
    let Head::Commit(new_head)=&after.head else{return uncertain();};
    let Ok(meta)=run_git(root,binary,&["show","-s","--no-notes","--format=%T%x00%P",new_head,"--"],flag)else{return uncertain();};
    let expected=format!("{tree}\0{parent}\n");
    if meta!=expected.as_bytes(){return uncertain();}
    GitResult::Index(IndexReceipt::Applied,Some(after))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum IndexKind{Stage,Unstage}
#[derive(Clone)]
struct IndexPlan{kind:IndexKind,entry:Entry,observed:Snapshot}
#[derive(Clone,Copy,PartialEq,Eq)]
enum IndexReceipt{Applied,Rejected,Uncertain}
fn literal_file(entry:&Entry)->Option<&str>{
    let path=std::str::from_utf8(&entry.path).ok()?;
    if path.len()>1024||path.contains('\\')||path.chars().any(|c|c.is_control())||
        path.split('/').any(|p|p.is_empty()||p=="."||p==".."||p.eq_ignore_ascii_case(".git")){return None;}
    if !matches!(entry.kind,EntryKind::Ordinary|EntryKind::Untracked)||entry.submodule.is_some()||
        entry.original_path.is_some()||entry.modes.iter().any(|m|!matches!(m.as_str(),"100644"|"100755"|"000000")){return None;}
    Some(path)
}
fn index_plan(snapshot:&Snapshot,entry:&Entry,kind:IndexKind)->Option<IndexPlan>{
    literal_file(entry)?;
    match kind{
        IndexKind::Stage if entry.unstaged()||entry.kind==EntryKind::Untracked=>{},
        IndexKind::Unstage if entry.staged()&&matches!(&snapshot.head,Head::Commit(_))=>{},
        _=>return None,
    }
    Some(IndexPlan{kind,entry:entry.clone(),observed:snapshot.clone()})
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn stage_target(root:&Path,entry:&Entry)->Result<(),Failure>{
    let logical=literal_file(entry).ok_or(Failure::UnsafeFile)?;
    let path=root.join(logical);
    let parent=path.parent().ok_or(Failure::UnsafeFile)?;
    if fs::canonicalize(parent).map_err(|_|Failure::UnsafeFile)?!=parent{return Err(Failure::UnsafeFile);}
    match fs::symlink_metadata(&path){
        Ok(m) if m.is_file()&&fs::canonicalize(&path).is_ok_and(|p|p==path)=>Ok(()),
        Err(e) if e.kind()==io::ErrorKind::NotFound&&entry.xy.is_some_and(|xy|xy[1]==b'D')=>Ok(()),
        _=>Err(Failure::UnsafeFile),
    }
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn mutate_index(root:&Path,binary:&Path,plan:IndexPlan,flag:&AtomicBool)->GitResult{
    let reject=||GitResult::Index(IndexReceipt::Rejected,None);
    let uncertain=||GitResult::Index(IndexReceipt::Uncertain,None);
    let Some(path)=literal_file(&plan.entry)else{return reject();};
    // Reject changes in the entire observed porcelain snapshot. This is
    // not a content hash or atomic index CAS; the repo must be quiescent.
    let Ok(fresh)=read_live(root,binary,flag)else{return reject();};
    if fresh!=plan.observed||!fresh.entries.contains(&plan.entry){return reject();}
    if plan.kind==IndexKind::Stage&&stage_target(root,&plan.entry).is_err(){return reject();}
    let args=match plan.kind{
        IndexKind::Stage=>vec!["add","--",path],
        IndexKind::Unstage=>vec!["restore","--staged","--source=HEAD","--no-recurse-submodules","--",path],
    };
    if run_git(root,binary,&args,flag).is_err(){return uncertain();}
    let Ok(after)=read_live(root,binary,flag)else{return uncertain();};
    if after.head!=fresh.head||after.branch!=fresh.branch{return uncertain();}
    let selected=after.entries.iter().find(|e|e.path==plan.entry.path);
    let verified=match plan.kind{
        IndexKind::Stage=>selected.is_none_or(|e|e.kind==EntryKind::Ordinary&&e.staged()&&!e.unstaged()),
        IndexKind::Unstage=>selected.is_none_or(|e|!e.staged()&&matches!(e.kind,EntryKind::Ordinary|EntryKind::Untracked)),
    };
    if !verified{return uncertain();}
    // Never claim a verified operation if unrelated status entries changed.
    if !fresh.entries.iter().filter(|e|e.path!=plan.entry.path).eq(after.entries.iter().filter(|e|e.path!=plan.entry.path)){return uncertain();}
    GitResult::Index(IndexReceipt::Applied,Some(after))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
pub enum ProjectDiffKind{Staged,Unstaged}
enum DiffReview{
    Empty,
    Parsed(crate::diff::Diff),
    Escaped(Vec<String>),
}
impl DiffReview{
    fn from_bytes(raw:Vec<u8>)->Result<Self,Failure>{
        if raw.is_empty(){return Ok(Self::Empty);}
        if raw.len()>MAX_BYTES{return Err(Failure::Limit);}
        // Never render terminal, bidi or other control characters from a patch.
        if let Ok(text)=std::str::from_utf8(&raw){
            if !text.chars().any(|c| (c.is_control()&&!matches!(c,'\n'|'\t'))||
                matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){
                if let Ok(diff)=crate::diff::Diff::parse(text.to_owned()){return Ok(Self::Parsed(diff));}
            }
        }
        // Bounded reversible ASCII chunks; no truncation and no extra
        // interpretation of unsupported syntax, filenames or invalid UTF-8.
        let rows=raw.chunks(96).map(|part|escaped(part,96)).collect();
        Ok(Self::Escaped(rows))
    }
    fn page(&self,start:usize)->(Vec<Row>,bool){
        match self{
            Self::Empty=>(Vec::new(),false),
            Self::Parsed(diff)=>diff.page(start).unwrap_or_default(),
            Self::Escaped(rows)=>{
                let end=start.saturating_add(crate::PAGE_SIZE).min(rows.len());
                let page=rows.get(start..end).unwrap_or_default().iter().enumerate().map(|(i,text)|Row{
                    index:start+i,text:format!("{:08x}  {}",(start+i)*96,text),
                    action:None,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None,
                }).collect();(page,end<rows.len())
            }
        }
    }
}
#[cfg(all(target_os="linux",feature="offline-db"))]
fn read_project_diff(root:&Path,binary:&Path,kind:ProjectDiffKind,flag:&AtomicBool)->Result<DiffReview,Failure>{
    // Entire repository, fixed options: no model- or status-derived pathspec,
    // revision expression, external diff, textconv or submodule traversal.
    let mut args=vec!["diff","--no-ext-diff","--no-textconv","--no-color","--no-renames",
        "--ignore-submodules=all","--src-prefix=a/","--dst-prefix=b/","--unified=3"];
    if kind==ProjectDiffKind::Staged{args.push("--cached");}
    args.push("--");
    let raw=run_git(root,binary,&args,flag)?;
    check_cancel(flag)?;DiffReview::from_bytes(raw)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GitCaptureFilter { #[default] All, Staged, Unstaged, Conflict, Untracked, Ignored }
impl GitCaptureFilter {
    const ALL: [Self; 6] = [Self::All, Self::Staged, Self::Unstaged, Self::Conflict, Self::Untracked, Self::Ignored];
    fn index(self) -> usize {
        match self { Self::All=>0, Self::Staged=>1, Self::Unstaged=>2, Self::Conflict=>3, Self::Untracked=>4, Self::Ignored=>5 }
    }
    fn matches(self, entry: &Entry) -> bool {
        match self {
            Self::All => true,
            Self::Staged => entry.staged(),
            Self::Unstaged => entry.unstaged(),
            Self::Conflict => entry.kind == EntryKind::Unmerged,
            Self::Untracked => entry.kind == EntryKind::Untracked,
            Self::Ignored => entry.kind == EntryKind::Ignored,
        }
    }
    fn label(self) -> Text {
        match self {
            Self::All=>Text::GitCaptureAll, Self::Staged=>Text::GitCaptureStaged, Self::Unstaged=>Text::GitCaptureUnstaged,
            Self::Conflict=>Text::GitCaptureConflict, Self::Untracked=>Text::GitCaptureUntracked, Self::Ignored=>Text::GitCaptureIgnored,
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::All=>"git-capture-all", Self::Staged=>"git-capture-staged", Self::Unstaged=>"git-capture-unstaged",
            Self::Conflict=>"git-capture-conflict", Self::Untracked=>"git-capture-untracked", Self::Ignored=>"git-capture-ignored",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitCaptureCommand { Open, Close, Load, Cancel, Filter(GitCaptureFilter), Previous, Next, Select(usize), DiffStaged, DiffUnstaged, DiffBack, DiffPrevious, DiffNext, PrepareStage, PrepareUnstage, ConfirmIndex, DiscardIndex, Branches, BranchBack, BranchPrevious, BranchNext, BranchSelect(usize), RemoteBranches, CompareBranch, PrepareFastForward, PrepareSwitch, ConfirmSwitch, DiscardSwitch, BeginCommit, BeginBranch, ReviewCommit, ConfirmCommit, DiscardCommit }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure { Io, UnsafeFile, Changed, Limit, Invalid, Worker, Cancelled, Repository, Timeout }

fn tr(locale: Locale, en: &'static str, es: &'static str) -> &'static str {
    match locale { Locale::En => en, Locale::Es => es }
}
fn failure_text(locale: Locale, failure: Failure) -> &'static str {
    match failure {
        Failure::Io=>tr(locale,"Capture I/O failed","Fallo de E/S de la captura"),
        Failure::UnsafeFile=>tr(locale,"Expected a regular capture file","Se requiere un archivo de captura regular"),
        Failure::Changed=>tr(locale,"Capture changed during read","La captura cambió durante la lectura"),
        Failure::Limit=>tr(locale,"Capture exceeds parser limits","La captura excede los límites del parser"),
        Failure::Invalid=>tr(locale,"Invalid or incomplete porcelain v2 capture","Captura porcelain v2 inválida o incompleta"),
        Failure::Worker=>tr(locale,"Worker unavailable","Worker no disponible"),
        Failure::Cancelled=>tr(locale,"Read cancelled; no snapshot retained","Lectura cancelada; no se conserva ninguna captura"),
        Failure::Repository=>tr(locale,"Git status failed or no supported repository at this root","Falló Git status o no hay un repositorio compatible en esta raíz"),
        Failure::Timeout=>tr(locale,"Git status exceeded its deadline","Git status excedió su plazo"),
    }
}

// Reversible ASCII byte escape, with an explicit bounded-preview suffix.
// Controls, invalid UTF-8 and Unicode bidi controls cannot reach text rendering.
pub(crate) fn escaped(raw: &[u8], cap: usize) -> String {
    use std::fmt::Write as _;
    let mut text = String::from("\"");
    for &b in raw.iter().take(cap) {
        match b {
            b'\\' => text.push_str("\\\\"),
            b'"' => text.push_str("\\\""),
            0x20..=0x7e => text.push(char::from(b)),
            _ => { let _ = write!(text, "\\x{b:02x}"); }
        }
    }
    text.push('"');
    if raw.len() > cap { let _ = write!(text, " … [{} bytes]", raw.len()); }
    text
}
fn code(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::Untracked => "??".into(),
        EntryKind::Ignored => "!!".into(),
        _ => entry.xy.map_or_else(|| "??".into(), |xy| escaped(&xy, 2).trim_matches('"').to_owned()),
    }
}
fn kind(locale: Locale, entry: &Entry) -> &'static str {
    match entry.kind {
        EntryKind::Ordinary=>tr(locale,"Tracked","Con seguimiento"),
        EntryKind::Rename=>tr(locale,"Rename","Renombrado"),
        EntryKind::Copy=>tr(locale,"Copy","Copia"),
        EntryKind::Unmerged=>tr(locale,"Conflict","Conflicto"),
        EntryKind::Untracked=>tr(locale,"Untracked","Sin seguimiento"),
        EntryKind::Ignored=>tr(locale,"Ignored","Ignorado"),
    }
}
fn regular(meta: &Metadata) -> bool {
    if !meta.file_type().is_file() { return false; }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return false; }
    }
    true
}
fn same_observation(a: &Metadata, b: &Metadata) -> bool {
    if !regular(a) || !regular(b) || a.len() != b.len() { return false; }
    match (a.modified(), b.modified()) {
        (Ok(a), Ok(b)) if a == b => {}
        _ => return false,
    }
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino(), a.ctime(), a.ctime_nsec()) != (b.dev(), b.ino(), b.ctime(), b.ctime_nsec()) { return false; }
    }
    true
}
fn check_cancel(flag: &AtomicBool) -> Result<(), Failure> {
    if flag.load(Ordering::Acquire) { Err(Failure::Cancelled) } else { Ok(()) }
}
fn parse(raw: &[u8]) -> Result<Snapshot, Failure> {
    parse_status(raw).map_err(|error| {
        if error == ai_git_inspect::ParseError::Limit { Failure::Limit } else { Failure::Invalid }
    })
}
fn read_capture(path: &Path, flag: &AtomicBool) -> Result<Snapshot, Failure> {
    check_cancel(flag)?;
    let before = fs::symlink_metadata(path).map_err(|_| Failure::Io)?;
    if !regular(&before) { return Err(Failure::UnsafeFile); }
    if before.len() > MAX_BYTES as u64 { return Err(Failure::Limit); }
    let mut file = File::open(path).map_err(|_| Failure::Io)?;
    if !same_observation(&before, &file.metadata().map_err(|_| Failure::Io)?) { return Err(Failure::Changed); }
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        check_cancel(flag)?;
        let n = file.read(&mut chunk).map_err(|_| Failure::Io)?;
        if n == 0 { break; }
        if n > MAX_BYTES.saturating_sub(bytes.len()) { return Err(Failure::Limit); }
        bytes.extend_from_slice(&chunk[..n]);
    }
    if bytes.len() as u64 != before.len()
        || !same_observation(&before, &file.metadata().map_err(|_| Failure::Io)?)
        || !same_observation(&before, &fs::symlink_metadata(path).map_err(|_| Failure::Io)?) {
        return Err(Failure::Changed);
    }
    check_cancel(flag)?;
    let snapshot = parse(&bytes)?;
    check_cancel(flag)?;
    Ok(snapshot)
}

pub struct GitCaptureRequest { revision: u64, path: PathBuf, cancel: Arc<AtomicBool>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    scope:Option<Option<crate::db_review::OperationScope>>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    live_binary:Option<PathBuf>,
    diff_kind:Option<ProjectDiffKind>,
    index_plan:Option<IndexPlan>,
    branch_list:bool,
    remote_list:bool,
    compare_plan:Option<ComparePlan>,
    branch_plan:Option<BranchPlan>,
    commit_plan:Option<CommitPlan>,
}
enum GitResult{Status(Snapshot),Diff(ProjectDiffKind,DiffReview),Index(IndexReceipt,Option<Snapshot>),Branches(Vec<LocalBranch>),Comparison(BranchComparison)}
pub struct GitCaptureCompletion { revision: u64, result: Result<GitResult, Failure> }
impl GitCaptureRequest {
    pub fn revision(&self) -> u64 { self.revision }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn bind_scope(&mut self,scope:Option<crate::db_review::OperationScope>){self.scope=Some(scope);}
    pub fn run(self) -> GitCaptureCompletion {
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if let Some(scope)=&self.scope{
            let write=self.commit_plan.is_some()||self.branch_plan.is_some()||self.index_plan.is_some();
            if !scope.as_ref().is_some_and(|s|s.verify(&self.path,None,write,&self.cancel).is_ok()){
                let result=if write{Ok(GitResult::Index(IndexReceipt::Rejected,None))}else{Err(Failure::Changed)};
                return GitCaptureCompletion{revision:self.revision,result};
            }
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if let Some(binary)=&self.live_binary{
            let result=if let Some(plan)=self.commit_plan{
                Ok(if plan.create_branch{create_local_branch(&self.path,binary,plan,&self.cancel)}else{commit_index(&self.path,binary,plan,&self.cancel)})
            }else if let Some(plan)=self.branch_plan{
                Ok(if plan.fast_forward{fast_forward(&self.path,binary,plan,&self.cancel)}else{switch_branch(&self.path,binary,plan,&self.cancel)})
            }else if let Some(plan)=self.compare_plan{
                compare_branches(&self.path,binary,plan,&self.cancel).map(GitResult::Comparison)
            }else if self.branch_list{
                if self.remote_list{read_remote_branches(&self.path,binary,&self.cancel).map(GitResult::Branches)}else{read_local_branches(&self.path,binary,&self.cancel).map(GitResult::Branches)}
            }else if let Some(plan)=self.index_plan{
                Ok(mutate_index(&self.path,binary,plan,&self.cancel))
            }else if let Some(kind)=self.diff_kind{
                read_project_diff(&self.path,binary,kind,&self.cancel).map(|d|GitResult::Diff(kind,d))
            }else{read_live(&self.path,binary,&self.cancel).map(GitResult::Status)};
            return GitCaptureCompletion{revision:self.revision,result};
        }
        GitCaptureCompletion { revision: self.revision, result: read_capture(&self.path, &self.cancel).map(GitResult::Status) }
    }
}

pub(crate) struct GitCapture {
    path: Option<PathBuf>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    live_binary:Option<PathBuf>,
    project_scope:Option<String>,
    git_write_opt_in:bool,
    scope_write:bool,
    index_plan:Option<IndexPlan>,
    index_inflight:bool,
    index_receipt:Option<IndexReceipt>,
    branches:Option<Vec<LocalBranch>>,
    branch_loading:bool,
    remote_list:bool,
    comparison_loading:bool,
    comparison:Option<BranchComparison>,
    branch_start:usize,
    branch_selected:Option<usize>,
    branch_plan:Option<BranchPlan>,
    switch_receipt:bool,
    fast_forward_receipt:bool,
    commit_receipt:bool,
    create_receipt:bool,
    branch_draft:bool,
    commit_draft:Option<String>,
    commit_plan:Option<CommitPlan>,
    active: bool,
    revision: u64,
    pending: Option<GitCaptureRequest>,
    running: Option<(u64, Arc<AtomicBool>)>,
    failure: Option<Failure>,
    snapshot: Option<Snapshot>,
    diff:Option<(ProjectDiffKind,DiffReview)>,
    diff_loading:Option<ProjectDiffKind>,
    diff_start:usize,
    counts: [usize; 6],
    indices: Vec<usize>,
    filter: GitCaptureFilter,
    start: usize,
    selected: Option<usize>,
    view: Display,
}
impl Default for GitCapture {
    fn default() -> Self {
        Self { path:None, #[cfg(all(target_os="linux",feature="offline-db"))] live_binary:None, project_scope:None, git_write_opt_in:false,scope_write:false,index_plan:None,index_inflight:false,index_receipt:None,branches:None,branch_loading:false,remote_list:false,comparison_loading:false,comparison:None,branch_start:0,branch_selected:None,branch_plan:None,switch_receipt:false,fast_forward_receipt:false,commit_receipt:false,create_receipt:false,branch_draft:false,commit_draft:None,commit_plan:None, active:false, revision:0, pending:None, running:None, failure:None,
            snapshot:None, diff:None,diff_loading:None,diff_start:0, counts:[0;6], indices:Vec::new(), filter:GitCaptureFilter::All, start:0,
            selected:None, view:Display::empty(Panel::Changes,0) }
    }
}
impl Drop for GitCapture {
    fn drop(&mut self) {
        if let Some((_, flag)) = &self.running { flag.store(true, Ordering::Release); }
    }
}
impl GitCapture {
    pub(crate) fn configure(&mut self, path: PathBuf) { self.path = Some(path); }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn configure_project_git(&mut self,binary:PathBuf,write:bool){self.live_binary=Some(binary);self.git_write_opt_in=write;}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn can_unmap_project(&self)->bool{
        self.project_scope.is_none()||(!self.index_inflight&&self.revision<u64::MAX&&self.index_receipt!=Some(IndexReceipt::Uncertain))
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn unmap_project(&mut self)->bool{
        if !self.can_unmap_project(){return false;}
        if self.project_scope.is_none(){return true;}
        self.leave();self.path=None;self.project_scope=None;self.scope_write=false;self.index_receipt=None;self.switch_receipt=false;self.fast_forward_receipt=false;self.commit_receipt=false;self.create_receipt=false;
        self.clear_snapshot();self.view=Display::empty(Panel::Changes,0);true
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn can_map_project(&self,root:&Path,scope:&str,write:bool)->bool{
        self.live_binary.is_none()||(self.path.as_deref()==Some(root)&&self.project_scope.as_deref()==Some(scope)&&self.scope_write==write)||self.can_unmap_project()
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn map_project(&mut self,root:PathBuf,scope:String,write:bool){
        if self.live_binary.is_none()||self.index_inflight||!self.can_map_project(&root,&scope,write){return;}
        if self.path.as_ref()==Some(&root)&&self.project_scope.as_ref()==Some(&scope)&&self.scope_write==write{return;}
        self.leave();
        // Keep the old worker draining with its cancellation flag. Its
        // completion cannot be accepted as a snapshot of the new root.
        self.path=Some(root);self.project_scope=Some(scope);self.scope_write=write;self.index_receipt=None;self.switch_receipt=false;self.fast_forward_receipt=false;self.commit_receipt=false;self.create_receipt=false;
    }
    pub(crate) fn mutation_in_flight(&self)->bool{self.index_inflight}
    fn commit_allowed(&self)->bool{
        self.git_write_opt_in&&self.scope_write&&self.project_scope.is_some()&&!self.busy()&&
        self.index_receipt!=Some(IndexReceipt::Uncertain)&&self.snapshot.as_ref().is_some_and(commit_eligible)
    }
    fn branch_creation_allowed(&self)->bool{
        self.git_write_opt_in&&self.scope_write&&self.project_scope.is_some()&&!self.busy()&&
        self.index_receipt!=Some(IndexReceipt::Uncertain)&&self.snapshot.as_ref().is_some_and(branch_creation_eligible)
    }
    fn draft_valid(&self,draft:&str)->bool{
        if self.branch_draft{self.branch_creation_allowed()&&draft.len()<=1024&&switchable_name(draft)}else{self.commit_allowed()&&valid_commit_message(draft)}
    }
    pub(crate) fn commit_token(&self)->Option<u64>{
        (self.active&&self.commit_draft.is_some()&&self.commit_plan.is_none()&&!self.index_inflight&&self.revision<u64::MAX).then_some(self.revision)
    }
    pub(crate) fn commit_input(&self)->String{self.commit_draft.clone().unwrap_or_default()}
    pub(crate) fn commit_key(&mut self,revision:u64,key:crate::Key<'_>,locale:Locale)->bool{
        if self.commit_token()!=Some(revision){return false;}
        if key==crate::Key::Escape{return self.apply(revision,GitCaptureCommand::DiscardCommit,locale);}
        if key==crate::Key::Enter{return self.apply(revision,GitCaptureCommand::ReviewCommit,locale);}
        let Some(mut draft)=self.commit_draft.clone()else{return false;};
        match key{
            crate::Key::Insert(text)|crate::Key::Paste(text)=>{
                if text.is_empty()||draft.len().saturating_add(text.len())>1024{return false;}
                draft.push_str(text);
                if !valid_commit_message(&draft)&&!draft.chars().all(|c|c==' '){return false;}
            }
            crate::Key::Backspace=>{if draft.pop().is_none(){return false;}},
            _=>return false,
        }
        if !self.advance(){return false;}
        self.commit_draft=Some(draft);self.rebuild(locale);true
    }
    fn selected_comparison(&self)->Option<ComparePlan>{
        if self.project_scope.is_none()||self.busy(){return None;}
        let Head::Commit(head)=&self.snapshot.as_ref()?.head else{return None;};
        let target=self.branches.as_ref()?.get(self.branch_selected?)?.clone();
        Some(ComparePlan{target,head:head.clone(),remote:self.remote_list})
    }
    fn selected_branch_plan(&self)->Option<BranchPlan>{
        if self.remote_list||!self.git_write_opt_in||!self.scope_write||self.project_scope.is_none()||
            self.busy()||self.index_receipt==Some(IndexReceipt::Uncertain){return None;}
        let snapshot=self.snapshot.as_ref()?;
        let target=self.branches.as_ref()?.get(self.branch_selected?)?;
        clean_for_switch(snapshot,target).then(||BranchPlan{target:target.clone(),observed:snapshot.clone(),fast_forward:false})
    }
    fn selected_fast_forward(&self)->Option<BranchPlan>{
        if !self.remote_list||!self.git_write_opt_in||!self.scope_write||self.project_scope.is_none()||self.busy()||self.index_receipt==Some(IndexReceipt::Uncertain){return None;}
        let snapshot=self.snapshot.as_ref()?;let target=self.branches.as_ref()?.get(self.branch_selected?)?;let compared=self.comparison.as_ref()?;
        if !fast_forward_eligible(snapshot,target)||compared.target!=*target||snapshot.head!=Head::Commit(compared.head.clone())||compared.ahead!=0||snapshot.tracking.as_ref()?.behind!=Some(compared.behind){return None;}
        Some(BranchPlan{target:target.clone(),observed:snapshot.clone(),fast_forward:true})
    }
    fn selected_plan(&self,kind:IndexKind)->Option<IndexPlan>{
        if !self.git_write_opt_in||!self.scope_write||self.project_scope.is_none()||
            self.busy()||self.index_receipt==Some(IndexReceipt::Uncertain){return None;}
        let snapshot=self.snapshot.as_ref()?;
        index_plan(snapshot,snapshot.entries.get(self.selected?)?,kind)
    }
    pub(crate) fn active(&self) -> bool { self.active }
    pub(crate) fn display(&self) -> &Display { &self.view }
    fn advance(&mut self) -> bool {
        let Some(next) = self.revision.checked_add(1) else { return false; };
        self.revision = next; true
    }
    pub(crate) fn busy(&self) -> bool { self.pending.is_some() || self.running.is_some() }
    fn cancelling(&self) -> bool {
        self.running.as_ref().is_some_and(|(_, flag)| flag.load(Ordering::Acquire))
    }
    fn can(&self, command: GitCaptureCommand) -> bool {
        use GitCaptureCommand::*;
        if self.path.is_none() || self.revision == u64::MAX || self.index_inflight { return false; }
        if self.commit_plan.is_some(){return self.active&&!self.busy()&&matches!(command,ConfirmCommit|DiscardCommit);}
        if let Some(draft)=&self.commit_draft{return self.active&&!self.busy()&&(command==DiscardCommit||(command==ReviewCommit&&self.draft_valid(draft)));}
        if self.index_plan.is_some(){return self.active&&!self.busy()&&matches!(command,ConfirmIndex|DiscardIndex);}
        if self.branch_plan.is_some(){return self.active&&!self.busy()&&matches!(command,ConfirmSwitch|DiscardSwitch);}
        if self.branches.is_some()||self.branch_loading{
            return match command{
                Close=>self.active,Cancel=>self.active&&self.busy()&&!self.cancelling(),
                BranchBack=>self.active&&!self.busy(),
                BranchPrevious=>self.active&&!self.busy()&&self.branch_start>0,
                BranchNext=>self.active&&!self.busy()&&self.branches.as_ref().is_some_and(|b|self.branch_start.saturating_add(PAGE)<b.len()),
                BranchSelect(i)=>self.active&&!self.busy()&&self.branches.as_ref().is_some_and(|b|i<b.len()&&i>=self.branch_start&&i<self.branch_start.saturating_add(PAGE))&&self.branch_selected!=Some(i),
                CompareBranch=>self.active&&self.selected_comparison().is_some(),
                PrepareSwitch=>self.active&&self.selected_branch_plan().is_some(),
                PrepareFastForward=>self.active&&self.selected_fast_forward().is_some(),
                _=>false,
            };
        }
        if self.diff.is_some()||self.diff_loading.is_some(){
            return match command{
                Close=>self.active,
                Cancel=>self.active&&self.busy()&&!self.cancelling(),
                DiffBack=>self.active&&!self.busy(),
                DiffPrevious=>self.active&&!self.busy()&&self.diff_start>0,
                DiffNext=>self.active&&!self.busy()&&self.diff.as_ref().is_some_and(|(_,d)|d.page(self.diff_start).1),
                _=>false,
            };
        }
        match command {
            DiffStaged|DiffUnstaged=>self.active&&!self.busy()&&self.project_scope.is_some()&&self.snapshot.is_some(),
            PrepareStage=>self.active&&self.selected_plan(IndexKind::Stage).is_some(),
            PrepareUnstage=>self.active&&self.selected_plan(IndexKind::Unstage).is_some(),
            BeginCommit=>self.active&&self.commit_allowed(),
            BeginBranch=>self.active&&self.branch_creation_allowed(),
            ReviewCommit|ConfirmCommit|DiscardCommit=>false,
            Branches|RemoteBranches=>self.active&&!self.busy()&&self.project_scope.is_some()&&self.snapshot.is_some(),
            BranchBack|BranchPrevious|BranchNext|BranchSelect(_)|CompareBranch|PrepareFastForward|PrepareSwitch|ConfirmSwitch|DiscardSwitch|ConfirmIndex|DiscardIndex|DiffBack|DiffPrevious|DiffNext=>false,
            Open => !self.active,
            Close => self.active,
            Load => self.active && !self.busy(),
            Cancel => self.active && self.busy() && !self.cancelling(),
            Filter(filter) => self.active && self.snapshot.is_some() && self.filter != filter,
            Previous => self.active && self.start > 0,
            Next => self.active && self.start.saturating_add(PAGE) < self.indices.len(),
            Select(index) => self.active && self.snapshot.is_some() && self.selected != Some(index)
                && self.indices.get(self.start..self.start.saturating_add(PAGE).min(self.indices.len()))
                    .is_some_and(|page| page.contains(&index)),
        }
    }
    fn action(&self, command: GitCaptureCommand) -> Option<Action> {
        self.can(command).then_some(Action::GitCapture { revision:self.revision, command })
    }
    pub(crate) fn controls(&self) -> Vec<ControlSpec> {
        use GitCaptureCommand::*;
        if self.path.is_none() { return Vec::new(); }
        let spec = |id, label, command, selected| ControlSpec { id, label, action:self.action(command), selected };
        if self.index_inflight{return Vec::new();}
        if self.commit_plan.is_some(){return vec![spec("git-commit-confirm",if self.branch_draft{Text::GitCreateBranchConfirm}else{Text::GitCommitConfirm},ConfirmCommit,false),spec("git-commit-discard",if self.branch_draft{Text::GitCreateBranchDiscard}else{Text::GitCommitDiscard},DiscardCommit,false)];}
        if self.commit_draft.is_some(){return vec![spec("git-commit-review",if self.branch_draft{Text::GitCreateBranchReview}else{Text::GitCommitReview},ReviewCommit,false),spec("git-commit-discard",if self.branch_draft{Text::GitCreateBranchDiscard}else{Text::GitCommitDiscard},DiscardCommit,false)];}
        if self.index_plan.is_some(){return vec![spec("git-index-confirm",Text::GitIndexConfirm,ConfirmIndex,false),spec("git-index-discard",Text::GitIndexDiscard,DiscardIndex,false)];}
        if let Some(plan)=&self.branch_plan{return vec![spec("git-branch-confirm",if plan.fast_forward{Text::GitFastForwardConfirm}else{Text::GitBranchConfirm},ConfirmSwitch,false),spec("git-branch-discard",Text::GitBranchDiscard,DiscardSwitch,false)];}
        if !self.active {
            return vec![spec("git-capture-open", if self.project_scope.is_some(){Text::GitProjectOpen}else{Text::GitCaptureOpen}, Open, false)];
        }
        let mut controls = vec![
            spec("git-capture-close", Text::GitCaptureClose, Close, false),
            spec("git-capture-load", if self.project_scope.is_some(){Text::GitProjectLoad}else{Text::GitCaptureLoad}, Load, false),
            spec("git-capture-cancel", Text::GitCaptureCancel, Cancel, false),
        ];
        if self.branches.is_some()||self.branch_loading{
            controls.retain(|c|c.id!="git-capture-load");
            controls.push(spec("git-branch-back",Text::GitProjectDiffBack,BranchBack,false));
            controls.push(spec("git-branch-prev",Text::Previous,BranchPrevious,false));
            controls.push(spec("git-branch-next",Text::Next,BranchNext,false));
            controls.push(spec("git-branch-compare",Text::GitCompareBranch,CompareBranch,false));
            if self.git_write_opt_in&&self.scope_write{
                if self.remote_list{controls.push(spec("git-ff-prepare",Text::GitFastForwardPrepare,PrepareFastForward,false));}
                else{controls.push(spec("git-branch-prepare",Text::GitBranchPrepare,PrepareSwitch,false));}
            }
            return controls;
        }
        if self.diff.is_some()||self.diff_loading.is_some(){
            controls.retain(|c|c.id!="git-capture-load");
            controls.push(spec("git-diff-back",Text::GitProjectDiffBack,DiffBack,false));
            controls.push(spec("git-diff-prev",Text::Previous,DiffPrevious,false));
            controls.push(spec("git-diff-next",Text::Next,DiffNext,false));
            return controls;
        }
        if self.snapshot.is_some() {
            if self.project_scope.is_some(){
                controls.push(spec("git-branches",Text::GitBranches,Branches,false));
                controls.push(spec("git-remote-branches",Text::GitRemoteBranches,RemoteBranches,false));
                controls.push(spec("git-diff-staged",Text::GitProjectDiffStaged,DiffStaged,false));
                controls.push(spec("git-diff-unstaged",Text::GitProjectDiffUnstaged,DiffUnstaged,false));
                if self.git_write_opt_in&&self.scope_write{
                    controls.push(spec("git-stage",Text::GitStage,PrepareStage,false));
                    controls.push(spec("git-unstage",Text::GitUnstage,PrepareUnstage,false));
                    controls.push(spec("git-commit-begin",Text::GitCommitBegin,BeginCommit,false));
                    controls.push(spec("git-branch-create",Text::GitCreateBranchBegin,BeginBranch,false));
                }
            }
            controls.extend(GitCaptureFilter::ALL.into_iter().map(|filter|
                spec(filter.id(), filter.label(), Filter(filter), self.filter == filter)));
            controls.push(spec("git-capture-prev", Text::Previous, Previous, false));
            controls.push(spec("git-capture-next", Text::Next, Next, false));
        }
        controls
    }
    fn clear_snapshot(&mut self) {
        self.commit_draft=None;self.commit_plan=None;self.branch_draft=false;
        self.branches=None;self.branch_loading=false;self.remote_list=false;self.comparison_loading=false;self.comparison=None;self.branch_start=0;self.branch_selected=None;self.branch_plan=None;
        self.index_plan=None;self.diff=None;self.diff_loading=None;self.diff_start=0;
        self.snapshot = None; self.indices.clear(); self.counts = [0;6]; self.start = 0;
        self.filter = GitCaptureFilter::All; self.selected = None;
    }
    fn cancel(&mut self) {
        self.pending = None;
        if let Some((_, flag)) = &self.running { flag.store(true, Ordering::Release); }
        self.clear_snapshot();
        self.failure = Some(Failure::Cancelled);
    }
    pub(crate) fn leave(&mut self) {
        if self.index_inflight{return;}
        if !self.active { let _ = self.advance(); return; }
        self.cancel();
        self.active = false;
        self.failure = None;
        self.view = Display::empty(Panel::Changes,0);
        let _ = self.advance();
    }
    fn reindex(&mut self) {
        self.indices = self.snapshot.as_ref().map_or_else(Vec::new, |snapshot|
            snapshot.entries.iter().enumerate().filter_map(|(i,e)| self.filter.matches(e).then_some(i)).collect());
        self.start = 0;
        self.selected = None;
    }
    pub(crate) fn apply(&mut self, revision: u64, command: GitCaptureCommand, locale: Locale) -> bool {
        use GitCaptureCommand::*;
        if revision != self.revision || !self.can(command) || !self.advance() { return false; }
        match command {
            Open => { self.active = true; self.failure = None; }
            Close => { self.cancel(); self.active = false; self.failure = None; }
            Load => {
                let Some(path) = self.path.clone() else { return false; };
                self.clear_snapshot(); self.failure = None;
                self.pending = Some(GitCaptureRequest { #[cfg(all(target_os="linux",feature="offline-db"))] scope:None, revision:self.revision, path, cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),
                    diff_kind:None,index_plan:None,branch_list:false,remote_list:false,compare_plan:None,branch_plan:None,commit_plan:None,
                });
            }
            BeginCommit|BeginBranch=>{self.branch_draft=command==BeginBranch;self.commit_draft=Some(String::new());},
            ReviewCommit=>{
                let Some(message)=self.commit_draft.clone()else{return false;};
                let Some(observed)=self.snapshot.clone()else{return false;};
                self.commit_plan=Some(CommitPlan{message,observed,create_branch:self.branch_draft});
            }
            DiscardCommit=>{self.commit_draft=None;self.commit_plan=None;self.branch_draft=false;},
            ConfirmCommit=>{
                let Some(path)=self.path.clone()else{return false;};
                let Some(plan)=self.commit_plan.take()else{return false;};
                let create_branch=plan.create_branch;
                self.clear_snapshot();self.failure=None;self.index_receipt=None;self.index_inflight=true;self.switch_receipt=false;self.fast_forward_receipt=false;self.commit_receipt=!create_branch;self.create_receipt=create_branch;
                self.pending=Some(GitCaptureRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,path,cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),diff_kind:None,index_plan:None,branch_list:false,remote_list:false,compare_plan:None,branch_plan:None,commit_plan:Some(plan)});
            }
            Branches|RemoteBranches=>{
                let Some(path)=self.path.clone()else{return false;};
                self.remote_list=command==RemoteBranches;self.comparison=None;
                self.branches=None;self.branch_loading=true;self.branch_start=0;self.branch_selected=None;self.failure=None;
                self.pending=Some(GitCaptureRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,path,cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),diff_kind:None,index_plan:None,branch_list:true,remote_list:self.remote_list,compare_plan:None,branch_plan:None,commit_plan:None});
            }
            BranchBack=>{self.branches=None;self.branch_loading=false;self.remote_list=false;self.comparison=None;self.branch_start=0;self.branch_selected=None;self.failure=None;},
            BranchPrevious=>{self.branch_start=self.branch_start.saturating_sub(PAGE);self.branch_selected=None;self.comparison=None;},
            BranchNext=>{self.branch_start=self.branch_start.saturating_add(PAGE);self.branch_selected=None;self.comparison=None;},
            BranchSelect(i)=>{self.branch_selected=Some(i);self.comparison=None;self.failure=None;},
            CompareBranch=>{
                let Some(path)=self.path.clone()else{return false;};let Some(plan)=self.selected_comparison()else{return false;};
                self.comparison=None;self.comparison_loading=true;self.failure=None;
                self.pending=Some(GitCaptureRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,path,cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),diff_kind:None,index_plan:None,branch_list:false,remote_list:false,compare_plan:Some(plan),branch_plan:None,commit_plan:None});
            }
            PrepareSwitch|PrepareFastForward=>{self.branch_plan=if command==PrepareFastForward{self.selected_fast_forward()}else{self.selected_branch_plan()};if self.branch_plan.is_none(){return false;}},
            DiscardSwitch=>self.branch_plan=None,
            ConfirmSwitch=>{
                let Some(path)=self.path.clone()else{return false;};
                let Some(plan)=self.branch_plan.take()else{return false;};
                self.clear_snapshot();self.failure=None;self.index_receipt=None;self.index_inflight=true;self.switch_receipt=!plan.fast_forward;self.fast_forward_receipt=plan.fast_forward;self.commit_receipt=false;self.create_receipt=false;
                self.pending=Some(GitCaptureRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,path,cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),diff_kind:None,index_plan:None,branch_list:false,remote_list:false,compare_plan:None,branch_plan:Some(plan),commit_plan:None});
            }
            PrepareStage|PrepareUnstage=>{
                let kind=if command==PrepareStage{IndexKind::Stage}else{IndexKind::Unstage};
                self.index_plan=self.selected_plan(kind);
                if self.index_plan.is_none(){return false;}
            }
            DiscardIndex=>{self.index_plan=None;},
            ConfirmIndex=>{
                let Some(path)=self.path.clone()else{return false;};
                let Some(plan)=self.index_plan.take()else{return false;};
                self.clear_snapshot();self.failure=None;self.index_receipt=None;self.index_inflight=true;self.switch_receipt=false;self.fast_forward_receipt=false;self.commit_receipt=false;self.create_receipt=false;
                self.pending=Some(GitCaptureRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,path,cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),diff_kind:None,index_plan:Some(plan),branch_list:false,remote_list:false,compare_plan:None,branch_plan:None,commit_plan:None});
            }
            DiffStaged|DiffUnstaged=>{
                let Some(path)=self.path.clone()else{return false;};
                let kind=if command==DiffStaged{ProjectDiffKind::Staged}else{ProjectDiffKind::Unstaged};
                self.diff=None;self.diff_start=0;self.diff_loading=Some(kind);self.failure=None;
                self.pending=Some(GitCaptureRequest{#[cfg(all(target_os="linux",feature="offline-db"))] scope:None,revision:self.revision,path,cancel:Arc::new(AtomicBool::new(false)),
                    #[cfg(all(target_os="linux",feature="offline-db"))]
                    live_binary:self.live_binary.clone(),
                    diff_kind:Some(kind),index_plan:None,branch_list:false,remote_list:false,compare_plan:None,branch_plan:None,commit_plan:None,
                });
            }
            DiffBack=>{self.diff=None;self.diff_loading=None;self.diff_start=0;self.failure=None;},
            DiffPrevious=>self.diff_start=self.diff_start.saturating_sub(crate::PAGE_SIZE),
            DiffNext=>self.diff_start=self.diff_start.saturating_add(crate::PAGE_SIZE),
            Cancel => self.cancel(),
            Filter(filter) => { self.filter = filter; self.reindex(); }
            Previous => { self.start = self.start.saturating_sub(PAGE); self.selected = None; }
            Next => { self.start += PAGE; self.selected = None; }
            Select(index) => self.selected = Some(index),
        }
        self.rebuild(locale);
        true
    }
    pub(crate) fn ready(&self) -> bool { self.pending.is_some() && self.running.is_none() }
    pub(crate) fn take(&mut self) -> Option<GitCaptureRequest> {
        if !self.ready() { return None; }
        let request = self.pending.take()?;
        self.running = Some((request.revision, Arc::clone(&request.cancel)));
        Some(request)
    }
    pub(crate) fn complete(&mut self, completion: GitCaptureCompletion, locale: Locale) -> bool {
        let Some((running, flag)) = &self.running else { return false; };
        if *running != completion.revision { return false; }
        let cancelled = flag.load(Ordering::Acquire) || !self.active;
        self.running = None;
        if self.index_inflight{
            self.index_inflight=false;self.clear_snapshot();
            match completion.result{
                Ok(GitResult::Index(receipt,snapshot))=>{
                    self.index_receipt=Some(receipt);
                    if let Some(s)=snapshot{
                        for entry in &s.entries{for filter in GitCaptureFilter::ALL{
                            if filter.matches(entry){self.counts[filter.index()]+=1;}
                        }}
                        self.snapshot=Some(s);self.reindex();
                    }
                }
                _=>self.index_receipt=Some(IndexReceipt::Uncertain),
            }
            if self.index_receipt!=Some(IndexReceipt::Applied){self.failure=Some(Failure::Changed);}
            let _=self.advance();self.rebuild(locale);return true;
        }
        if self.comparison_loading{
            self.comparison_loading=false;self.comparison=None;self.failure=None;
            if cancelled{self.clear_snapshot();if self.active{self.failure=Some(Failure::Cancelled);}}
            else{match completion.result{Ok(GitResult::Comparison(c))=>self.comparison=Some(c),Ok(_)=>self.failure=Some(Failure::Invalid),Err(f)=>self.failure=Some(f)}}
            let _=self.advance();self.rebuild(locale);return true;
        }
        if self.branch_loading{
            self.branch_loading=false;self.branch_start=0;self.branch_selected=None;self.failure=None;
            if cancelled{self.clear_snapshot();if self.active{self.failure=Some(Failure::Cancelled);}}
            else{match completion.result{Ok(GitResult::Branches(b))=>self.branches=Some(b),Ok(_)=>self.failure=Some(Failure::Invalid),Err(f)=>self.failure=Some(f)}}
            let _=self.advance();self.rebuild(locale);return true;
        }
        let requested_diff=self.diff_loading.take();
        self.failure = None;
        if let Some(kind)=requested_diff{
            self.diff=None;self.diff_start=0;
            if cancelled{self.clear_snapshot();if self.active{self.failure=Some(Failure::Cancelled);}}
            else{match completion.result{
                Ok(GitResult::Diff(observed,d)) if observed==kind=>self.diff=Some((kind,d)),
                Ok(_)=>self.failure=Some(Failure::Invalid),
                Err(f)=>self.failure=Some(f),
            }}
            let _=self.advance();self.rebuild(locale);return true;
        }
        self.clear_snapshot();
        if cancelled {
            if self.active { self.failure = Some(Failure::Cancelled); }
        } else {
            match completion.result {
                Ok(GitResult::Status(snapshot)) => {
                    for entry in &snapshot.entries {
                        for filter in GitCaptureFilter::ALL {
                            if filter.matches(entry) { self.counts[filter.index()] += 1; }
                        }
                    }
                    self.snapshot = Some(snapshot);
                    self.index_receipt=None;self.switch_receipt=false;self.fast_forward_receipt=false;self.commit_receipt=false;self.create_receipt=false;
                    self.reindex();
                }
                Ok(GitResult::Diff(..)|GitResult::Index(..)|GitResult::Branches(..)|GitResult::Comparison(..))=>self.failure=Some(Failure::Invalid),
                Err(failure) => self.failure = Some(failure),
            }
        }
        let _ = self.advance();
        self.rebuild(locale);
        true
    }
    pub(crate) fn failed(&self)->bool{self.active&&self.failure.is_some_and(|f|f!=Failure::Cancelled)}
    pub(crate) fn start_failed(&mut self, revision: u64, locale: Locale) -> bool {
        self.complete(GitCaptureCompletion { revision, result:Err(Failure::Worker) }, locale)
    }
    pub(crate) fn rebuild(&mut self, locale: Locale) {
        let mut view = Display::empty(Panel::Changes,self.start);
        if self.active {
            view.loading = self.busy();
            if !view.loading {
                view.error = self.failure.map(|e| failure_text(locale,e).into());
            }
            if let Some(branches)=&self.branches{
                let end=self.branch_start.saturating_add(PAGE).min(branches.len());
                let rows=branches.get(self.branch_start..end).unwrap_or_default().iter().enumerate().map(|(slot,b)|{
                    let i=self.branch_start+slot;
                    let current=!self.remote_list&&self.snapshot.as_ref().is_some_and(|s|s.branch==Branch::Named(b.name.as_bytes().to_vec()));
                    Row{index:i,text:format!("{}{} · {}",if current{"* "}else if self.branch_selected==Some(i){"▶ "}else{"  "},escaped(b.name.as_bytes(),1024),b.oid),
                        action:self.action(GitCaptureCommand::BranchSelect(i)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}
                }).collect();
                view=Display::empty(Panel::Changes,self.branch_start);view.rows=Arc::new(rows);view.has_more=end<branches.len();self.view=view;return;
            }
            if self.branch_loading{self.view=view;return;}
            if let Some((_,diff))=&self.diff{
                let (rows,more)=diff.page(self.diff_start);
                view=Display::empty(Panel::Changes,self.diff_start);
                view.rows=Arc::new(rows);view.has_more=more;
                self.view=view;return;
            }
            if self.diff_loading.is_some(){self.view=view;return;}
            if let Some(snapshot) = &self.snapshot {
                let end = self.start.saturating_add(PAGE).min(self.indices.len());
                let rows = self.indices.get(self.start..end).unwrap_or_default().iter().filter_map(|&index| {
                    let entry = snapshot.entries.get(index)?;
                    let mark = if self.selected == Some(index) { "▶ " } else { "  " };
                    let original = entry.original_path.as_ref().map_or_else(String::new, |old|
                        format!(" ← {}",escaped(old,PREVIEW_BYTES)));
                    Some(Row { index, text:format!("{mark}{} · {} · {}{original}",code(entry),kind(locale,entry),escaped(&entry.path,PREVIEW_BYTES)),
                        action:self.action(GitCaptureCommand::Select(index)), diff:None, diff_pair:None, terminal:None,
                        chat:None, code:None, fold_action:None })
                }).collect();
                view.rows = Arc::new(rows);
                view.has_more = end < self.indices.len();
            }
        }
        self.view = view;
    }
    pub(crate) fn summary(&self, locale: Locale) -> Vec<String> {
        if !self.active { return Vec::new(); }
        let mut lines = if let Some(scope)=&self.project_scope{
            vec![format!("{}: {scope}",tr(locale,"Mapped project Git status (local observation)","Estado Git del proyecto asociado (observación local)"))]
        }else{vec![tr(locale,"Offline Git status capture · not a live repository",
            "Captura Git offline · no es un repositorio en vivo").into()]};
        if self.index_inflight{
            lines.push(if self.fast_forward_receipt{tr(locale,"Confirmed cached upstream fast-forward in progress; do not terminate.","Avance rápido desde upstream en caché confirmado en curso; no termines el proceso.")}else if self.create_receipt{tr(locale,"Confirmed local branch creation in progress; do not terminate.","Creación confirmada de rama local en curso; no termines el proceso.")}else if self.commit_receipt{tr(locale,"Confirmed local commit in progress; do not terminate.","Commit local confirmado en curso; no termines el proceso.")}else if self.switch_receipt{tr(locale,"Confirmed branch switch in progress; do not terminate.","Cambio de rama confirmado en curso; no termines el proceso.")}else{tr(locale,"Confirmed Git index operation in progress; do not terminate.","Operación confirmada del índice Git en curso; no termines el proceso.")}.into());return lines;
        }
        if let Some(plan)=&self.commit_plan{
            if plan.create_branch{
                lines.push(format!("{}: {}",tr(locale,"New local branch","Nueva rama local"),escaped(plan.message.as_bytes(),1024)));
                if let Head::Commit(oid)=&plan.observed.head{lines.push(format!("HEAD: {oid}"));}
                lines.push(tr(locale,"Create only at the observed commit; keep current branch and worktree unchanged. No push.","Crear solo en el commit observado; conserva la rama actual y el árbol de trabajo. Sin push.").into());return lines;
            }
            lines.push(format!("{}: {}",tr(locale,"Commit message","Mensaje de commit"),escaped(plan.message.as_bytes(),1024)));
            lines.push(format!("{}: {}",tr(locale,"Staged entries","Archivos preparados"),plan.observed.entries.len()));
            for e in plan.observed.entries.iter().take(16){lines.push(escaped(&e.path,512));}
            if plan.observed.entries.len()>16{lines.push(tr(locale,"Additional staged entries included; review staged diff first.","Se incluyen más archivos preparados; revisa antes el diff preparado.").into());}
            lines.push(tr(locale,"Commit the entire observed index locally; no push. Requires repository-local author identity.",
                "Crea un commit local de todo el índice observado; sin push. Requiere identidad de autor configurada en el repositorio.").into());return lines;
        }
        if self.commit_draft.is_some(){lines.push(if self.branch_draft{tr(locale,"Enter a new local branch name, then review.","Introduce el nombre de la nueva rama local y revisa.")}else{tr(locale,"Enter a one-line commit message, then review. No automatic commit.","Introduce un mensaje de commit de una línea y revisa. Sin commit automático.")}.into());return lines;}
        if let Some(plan)=&self.branch_plan{
            if plan.fast_forward{
                lines.push(format!("{}: {} · {}",tr(locale,"Advance current branch to cached upstream","Avanzar rama actual a upstream en caché"),escaped(plan.target.name.as_bytes(),1024),plan.target.oid));
                if let Head::Commit(oid)=&plan.observed.head{lines.push(format!("HEAD: {oid}"));}
                lines.push(tr(locale,"Fast-forward only; no fetch, push, merge commit or rebase. Requires clean worktree and unchanged upstream.","Solo fast-forward; sin fetch, push, commit de merge ni rebase. Requiere árbol limpio y upstream sin cambios.").into());return lines;
            }
            lines.push(format!("{}: {} · {}",tr(locale,"Switch to local branch","Cambiar a rama local"),escaped(plan.target.name.as_bytes(),1024),plan.target.oid));
            lines.push(tr(locale,"Changes working tree and HEAD; only a clean repository and the same observed target commit are accepted.",
                "Cambia árbol de trabajo y HEAD; solo se acepta un repositorio limpio y el mismo commit de destino observado.").into());return lines;
        }
        if let Some(plan)=&self.index_plan{
            lines.push(format!("{}: {}",match plan.kind{IndexKind::Stage=>tr(locale,"Stage entire file (including any unstaged edits)","Preparar archivo completo (incluye cambios sin preparar)"),IndexKind::Unstage=>tr(locale,"Unstage entire file; keep working tree","Quitar archivo completo del índice; conservar árbol de trabajo")},escaped(&plan.entry.path,1024)));
            lines.push(tr(locale,"Review the file before confirming. Fresh status must match; contents may change without status changes. No atomic CAS.",
                "Revisa el archivo antes de confirmar. El estado debe coincidir; el contenido puede cambiar sin cambiar el estado. Sin CAS atómico.").into());return lines;
        }
        if let Some(receipt)=self.index_receipt{
            lines.push(match receipt{
                IndexReceipt::Applied=>if self.fast_forward_receipt{tr(locale,"Local branch advanced to the observed upstream commit; status refreshed.","Rama local avanzada al commit upstream observado; estado actualizado.")}else if self.create_receipt{tr(locale,"Local branch created at observed commit; current branch unchanged.","Rama local creada en el commit observado; rama actual sin cambios.")}else if self.commit_receipt{tr(locale,"Local commit observed successfully; status refreshed.","Commit local observado correctamente; estado actualizado.")}else if self.switch_receipt{tr(locale,"Branch switch observed successfully; status refreshed.","Cambio de rama observado correctamente; estado actualizado.")}else{tr(locale,"Index operation observed successfully; status refreshed.","Operación del índice observada correctamente; estado actualizado.")},
                IndexReceipt::Rejected=>tr(locale,"Git preflight rejected; read status again.","Comprobación previa de Git rechazada; consulta el estado de nuevo."),
                IndexReceipt::Uncertain=>tr(locale,"Git operation outcome uncertain; inspect current status before any further operation. No automatic retry.","Resultado de la operación Git incierto; consulta el estado actual antes de otra operación. Sin reintento automático."),
            }.into());
        }
        if self.busy() {
            lines.push(if self.cancelling() { tr(locale,"Cancelling; waiting for current I/O","Cancelando; esperando a la E/S actual") }
                else if self.project_scope.is_some(){tr(locale,"Reading repository status…","Consultando estado del repositorio…")}
                else { tr(locale,"Reading capture…","Leyendo captura…") }.into());
            return lines;
        }
        if let Some(failure) = self.failure {
            lines.push(failure_text(locale,failure).into());
            return lines;
        }
        if let Some(branches)=&self.branches{
            lines.push(format!("{}: {}",if self.remote_list{tr(locale,"Remote-tracking refs (local cache)","Referencias remotas (caché local)")}else{tr(locale,"Local branches (observed)","Ramas locales (observadas)")},branches.len()));
            lines.push(if self.remote_list{tr(locale,"Cached refs may be stale or symbolic aliases. No network request, checkout or push.","Las referencias en caché pueden estar obsoletas o ser alias simbólicos. Sin conexión de red, checkout ni push.")}else{tr(locale,"* current branch. Select a branch to compare or switch with both write permissions and a clean repository.","* rama actual. Selecciona una rama para comparar o cambiar con ambos permisos de escritura y repositorio limpio.")}.into());
            if let Some(c)=&self.comparison{
                lines.push(format!("HEAD {} · {} {}",c.head,escaped(c.target.name.as_bytes(),1024),c.target.oid));
                lines.push(format!("{}: {} · {}: {}",tr(locale,"HEAD-only commits","Commits solo en HEAD"),c.ahead,tr(locale,"Target-only commits","Commits solo en destino"),c.behind));
                lines.push(tr(locale,"Local commit graph observation, not a server or mergeability check.","Observación del grafo local de commits, no consulta del servidor ni comprobación de fusionabilidad.").into());
            }
            return lines;
        }
        if let Some((kind,review))=&self.diff{
            lines.push(match kind{ProjectDiffKind::Staged=>tr(locale,"Staged repository diff","Diff preparado del repositorio"),
                ProjectDiffKind::Unstaged=>tr(locale,"Unstaged repository diff","Diff sin preparar del repositorio")}.into());
            lines.push(match review{
                DiffReview::Empty=>tr(locale,"No differences returned","No se encontraron diferencias").into(),
                DiffReview::Parsed(d)=>format!("+{} / -{} · {} {}",d.summary.added,d.summary.removed,d.summary.hunks,tr(locale,"hunks","bloques")),
                DiffReview::Escaped(_)=>tr(locale,"Unsupported patch syntax or bytes; complete escaped source","Sintaxis o bytes no admitidos; origen escapado completo").into(),
            });
            lines.push(tr(locale,"Read-only observation; untracked files and submodules omitted. Refresh status after changes.",
                "Observación de solo lectura; omite archivos sin seguimiento y submódulos. Actualiza el estado después de cambios.").into());
            return lines;
        }
        let Some(snapshot) = &self.snapshot else {
            lines.push(if self.project_scope.is_some(){tr(locale,"Read current Git status explicitly. No staging, commit, fetch or push.",
                "Consulta explícitamente el estado Git. Sin staging, commit, fetch ni push.")}else{tr(locale,"Read the configured file explicitly. No Git command will run.",
                "Lee explícitamente el archivo configurado. No se ejecutará ningún comando Git.")}.into());
            return lines;
        };
        let branch = match &snapshot.branch {
            Branch::Named(name) => escaped(name,PREVIEW_BYTES),
            Branch::Detached => tr(locale,"Detached HEAD","HEAD separado").into(),
        };
        let head = match &snapshot.head {
            Head::Unborn => tr(locale,"No commit yet","Sin commit todavía").into(),
            Head::Commit(id) => escaped(id.as_bytes(),64),
        };
        lines.push(format!("{}: {branch} · HEAD: {head}",tr(locale,"Branch","Rama")));
        if let Some(tracking) = &snapshot.tracking {
            let count = |n: Option<u64>| n.map_or_else(|| tr(locale,"unknown","desconocido").into(), |v| v.to_string());
            lines.push(format!("{}: {} · +{} / -{}",tr(locale,"Upstream","Remota"),escaped(&tracking.upstream,PREVIEW_BYTES),
                count(tracking.ahead),count(tracking.behind)));
        } else {
            lines.push(tr(locale,"No upstream reported","No se informa de rama remota").into());
        }
        lines.push(GitCaptureFilter::ALL.into_iter().map(|filter|
            format!("{}: {}",locale.text(filter.label()),self.counts[filter.index()])).collect::<Vec<_>>().join(" · "));
        lines.push(format!("{}: {} · {}–{} / {} · {}",tr(locale,"Filter","Filtro"),locale.text(self.filter.label()),
            if self.indices.is_empty(){0}else{self.start+1}, self.start.saturating_add(PAGE).min(self.indices.len()),self.indices.len(),
            tr(locale,"Staged and unstaged may overlap","Preparadas y sin preparar pueden solaparse")));
        if let Some(entry) = self.selected.and_then(|index| snapshot.entries.get(index)) {
            lines.push(format!("{}: {} · {}",tr(locale,"Selected","Seleccionada"),code(entry),escaped(&entry.path,DETAIL_BYTES)));
            if let Some(old) = &entry.original_path { lines.push(format!("{}: {}",tr(locale,"Original path","Ruta original"),escaped(old,DETAIL_BYTES))); }
            if let Some(score) = entry.similarity { lines.push(format!("{}: {score}%",tr(locale,"Similarity","Similitud"))); }
            if !entry.modes.is_empty() {
                lines.push(format!("{}: {}", tr(locale,"Modes in capture order","Modos en orden de captura"),entry.modes.join(" / ")));
            }
            if !entry.objects.is_empty() {
                lines.push(format!("{}: {}", tr(locale,"Object IDs in capture order","IDs de objetos en orden de captura"),entry.objects.join(" / ")));
            }
            if let Some(sub) = entry.submodule {
                lines.push(format!("{}: {}={} · {}={} · {}={}",tr(locale,"Submodule","Submódulo"),
                    tr(locale,"commit changed","commit cambiado"),sub.commit_changed,
                    tr(locale,"tracked dirty","cambios con seguimiento"),sub.tracked_dirty,
                    tr(locale,"untracked dirty","cambios sin seguimiento"),sub.untracked_dirty));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn raw(entries: &[u8]) -> Vec<u8> {
        let mut v = b"# branch.oid (initial)\0# branch.head develop\0".to_vec();
        v.extend_from_slice(entries); v
    }
    fn configured() -> GitCapture {
        let mut c=GitCapture::default(); c.configure(PathBuf::from("capture")); c
    }
    fn apply(c: &mut GitCapture, command: GitCaptureCommand) -> bool { c.apply(c.revision,command,Locale::En) }
    fn inject(c: &mut GitCapture, snapshot: Snapshot) {
        assert!(apply(c,GitCaptureCommand::Open));
        assert!(apply(c,GitCaptureCommand::Load));
        let Some(request)=c.take() else { panic!("missing capture work"); };
        assert!(c.complete(GitCaptureCompletion{revision:request.revision,result:Ok(GitResult::Status(snapshot))},Locale::En));
    }
    #[test]
    fn escaped_bytes_never_render_controls_or_ambiguous_backslash() {
        assert_eq!(escaped(b"a\\b\"\x1b\n\xff",20), "\"a\\\\b\\\"\\x1b\\x0a\\xff\"");
        assert!(escaped("a\u{202e}".as_bytes(),20).is_ascii());
        assert_eq!(escaped(b"abcdef",3),"\"abc\" … [6 bytes]");
    }
    #[test]
    fn complete_porcelain_required_and_counts_overlap() -> Result<(), Failure> {
        let oid="0".repeat(40);
        let input=format!("1 MM N... 100644 100644 100644 {oid} {oid} both.rs\0? new\0! ignored\0");
        let s=parse(&raw(input.as_bytes()))?;
        let mut c=configured(); inject(&mut c,s);
        assert_eq!(c.counts,[3,1,1,0,1,1]);
        assert!(c.summary(Locale::En).join(" ").contains("may overlap"));
        assert!(parse(&raw(b"? incomplete")).is_err());
        Ok(())
    }
    #[test]
    fn pages_filters_and_selection_use_exact_revision() -> Result<(), Failure> {
        let entries=(0..103).map(|i|format!("? file-{i}\0")).collect::<String>();
        let mut c=configured(); inject(&mut c,parse(&raw(entries.as_bytes()))?);
        assert_eq!(c.display().rows.len(),50);
        let rev=c.revision;
        assert!(apply(&mut c,GitCaptureCommand::Next));
        assert!(!c.apply(rev,GitCaptureCommand::Select(0),Locale::En));
        assert!(!apply(&mut c,GitCaptureCommand::Select(0)));
        assert!(apply(&mut c,GitCaptureCommand::Select(50)));
        assert!(c.summary(Locale::Es).join(" ").contains("file-50"));
        assert!(apply(&mut c,GitCaptureCommand::Next));
        assert_eq!(c.display().rows.len(),3);
        assert!(!apply(&mut c,GitCaptureCommand::Next));
        assert!(apply(&mut c,GitCaptureCommand::Filter(GitCaptureFilter::Conflict)));
        assert!(c.display().rows.is_empty());
        assert!(c.summary(Locale::En).join(" ").contains("0–0 / 0"));
        Ok(())
    }
    #[test]
    fn cancelled_result_never_returns_after_reopen() -> Result<(), Failure> {
        let mut c=configured(); assert!(apply(&mut c,GitCaptureCommand::Open));
        assert!(apply(&mut c,GitCaptureCommand::Load));
        let Some(request)=c.take() else { panic!("missing capture work"); };
        c.leave(); assert!(request.cancel.load(Ordering::Acquire));
        assert!(apply(&mut c,GitCaptureCommand::Open));
        assert!(!apply(&mut c,GitCaptureCommand::Load));
        assert!(c.complete(GitCaptureCompletion{revision:request.revision,result:Ok(GitResult::Status(parse(&raw(b"? late\0"))?))},Locale::En));
        assert!(c.snapshot.is_none());
        assert!(!c.complete(GitCaptureCompletion{revision:request.revision,result:Err(Failure::Worker)},Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::Load));
        Ok(())
    }
    #[test]
    fn failed_reload_clears_previous_snapshot_and_releases_worker() -> Result<(), Failure> {
        let mut c=configured(); inject(&mut c,parse(&raw(b"? old\0"))?);
        assert!(apply(&mut c,GitCaptureCommand::Load)); assert!(c.snapshot.is_none());
        let Some(request)=c.take() else { panic!("missing capture work"); };
        assert!(!c.start_failed(request.revision()+1,Locale::En));
        assert!(c.start_failed(request.revision(),Locale::En));
        assert!(c.display().error.is_some()); assert!(apply(&mut c,GitCaptureCommand::Load));
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn project_mapping_drops_old_snapshot_and_drains_old_worker()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),false);
        c.map_project(PathBuf::from("/first"),"w/p".into(),false);
        assert!(!c.ready());inject(&mut c,parse(&raw(b"? old\0"))?);
        assert!(apply(&mut c,GitCaptureCommand::Load));let old=c.take().ok_or(Failure::Worker)?;
        let old_rev=c.revision;
        c.map_project(PathBuf::from("/second"),"w/q".into(),false);
        assert!(old.cancel.load(Ordering::Acquire));assert!(c.snapshot.is_none());
        assert!(!c.apply(old_rev,GitCaptureCommand::Open,Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::Open));assert!(!apply(&mut c,GitCaptureCommand::Load));
        assert!(c.complete(GitCaptureCompletion{revision:old.revision,result:Ok(GitResult::Status(parse(&raw(b"? late\0"))?))},Locale::En));
        assert!(c.snapshot.is_none());assert!(apply(&mut c,GitCaptureCommand::Load));
        let next=c.take().ok_or(Failure::Worker)?;assert_eq!(next.path,PathBuf::from("/second"));Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn mapped_git_root_rejects_gitfiles_and_symlinks()->io::Result<()>{
        let t=tempfile::tempdir()?;let root=fs::canonicalize(t.path())?;
        assert!(matches!(git_directory(&root),Err(Failure::Repository)));
        fs::write(root.join(".git"),"gitdir: /other")?;
        assert!(matches!(git_directory(&root),Err(Failure::Repository)));
        fs::remove_file(root.join(".git"))?;
        let other=root.join("other");fs::create_dir(&other)?;
        std::os::unix::fs::symlink(&other,root.join(".git"))?;
        assert!(matches!(git_directory(&root),Err(Failure::Repository)));
        fs::remove_file(root.join(".git"))?;fs::create_dir(root.join(".git"))?;
        assert_eq!(git_directory(&root).ok(),Some(root.join(".git")));Ok(())
    }
    #[test]
    fn diff_review_escapes_unsupported_bytes_and_pages_without_truncation()->Result<(),Failure>{
        assert!(matches!(DiffReview::from_bytes(Vec::new())?,DiffReview::Empty));
        let raw=vec![0xff;96*(crate::PAGE_SIZE+1)];
        let review=DiffReview::from_bytes(raw)?;
        assert!(matches!(&review,DiffReview::Escaped(rows) if rows.len()==crate::PAGE_SIZE+1));
        assert!(review.page(0).1);assert_eq!(review.page(crate::PAGE_SIZE).0.len(),1);
        assert!(review.page(0).0[0].text.contains("\\xff"));
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn mapped_diff_uses_explicit_kind_and_returns_to_status()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),false);
        c.map_project(PathBuf::from("/first"),"w/p".into(),false);
        inject(&mut c,parse(&raw(b"? old\0"))?);
        assert!(apply(&mut c,GitCaptureCommand::DiffStaged));
        let req=c.take().ok_or(Failure::Worker)?;
        assert_eq!(req.diff_kind,Some(ProjectDiffKind::Staged));
        assert!(!apply(&mut c,GitCaptureCommand::DiffUnstaged));
        assert!(c.complete(GitCaptureCompletion{revision:req.revision,result:Ok(GitResult::Diff(ProjectDiffKind::Staged,DiffReview::Empty))},Locale::En));
        assert!(c.snapshot.is_some());assert!(c.diff.is_some());
        assert!(apply(&mut c,GitCaptureCommand::DiffBack));
        assert!(c.diff.is_none());assert_eq!(c.display().rows.len(),1);
        Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn index_controls_require_both_permissions_and_explicit_confirmation()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);
        c.map_project(PathBuf::from("/first"),"w/p".into(),false);
        inject(&mut c,parse(&raw(b"? file\0"))?);
        assert!(apply(&mut c,GitCaptureCommand::Select(0)));
        assert!(!apply(&mut c,GitCaptureCommand::PrepareStage));
        c.map_project(PathBuf::from("/first"),"w/p".into(),true);
        inject(&mut c,parse(&raw(b"? file\0"))?);
        assert!(apply(&mut c,GitCaptureCommand::Select(0)));
        assert!(!apply(&mut c,GitCaptureCommand::ConfirmIndex));
        assert!(apply(&mut c,GitCaptureCommand::PrepareStage));
        let old=c.revision;assert!(apply(&mut c,GitCaptureCommand::DiscardIndex));
        assert!(!c.apply(old,GitCaptureCommand::ConfirmIndex,Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::PrepareStage));
        assert!(apply(&mut c,GitCaptureCommand::ConfirmIndex));assert!(c.mutation_in_flight());
        assert!(!apply(&mut c,GitCaptureCommand::Cancel));c.leave();assert!(c.active());
        let request=c.take().ok_or(Failure::Worker)?;
        assert!(request.index_plan.is_some());
        assert!(c.complete(GitCaptureCompletion{revision:request.revision,result:Ok(GitResult::Index(IndexReceipt::Uncertain,None))},Locale::En));
        assert!(!c.mutation_in_flight());assert!(c.snapshot.is_none());
        assert!(!apply(&mut c,GitCaptureCommand::PrepareStage));assert!(apply(&mut c,GitCaptureCommand::Load));Ok(())
    }
    #[test]
    fn index_plan_refuses_git_paths_and_unborn_unstage()->Result<(),Failure>{
        let s=parse(&raw(b"? .git/config\0? ordinary\0"))?;
        assert!(index_plan(&s,&s.entries[0],IndexKind::Stage).is_none());
        assert!(index_plan(&s,&s.entries[1],IndexKind::Stage).is_some());
        assert!(index_plan(&s,&s.entries[1],IndexKind::Unstage).is_none());
        Ok(())
    }
    #[test]
    fn branch_parser_and_switch_eligibility_are_bounded()->Result<(),Failure>{
        let oid="a".repeat(40);
        let b=parse_local_branches(format!("refs/heads/develop\0{oid}\nrefs/heads/topic/one\0{oid}\n").as_bytes())?;
        assert_eq!(b.len(),2);assert!(switchable_name(&b[1].name));
        assert!(!switchable_name("-unsafe"));assert!(!switchable_name("HEAD"));assert!(!switchable_name("@{-1}"));
        assert!(parse_local_branches(format!("refs/heads/z\0{oid}\nrefs/heads/a\0{oid}\n").as_bytes()).is_err());
        let mut s=parse(&raw(b""))?;assert!(!clean_for_switch(&s,&b[1]));
        s.head=Head::Commit(oid);assert!(clean_for_switch(&s,&b[1]));assert!(!clean_for_switch(&s,&b[0]));
        s.entries=parse(&raw(b"? dirty\0"))?.entries;assert!(!clean_for_switch(&s,&b[1]));Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn fast_forward_requires_exact_cached_upstream_and_review()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);c.map_project(PathBuf::from("/first"),"w/p".into(),true);
        let mut status=parse(&raw(b""))?;status.head=Head::Commit("a".repeat(40));status.tracking=Some(ai_git_inspect::Tracking{upstream:b"origin/develop".to_vec(),ahead:Some(0),behind:Some(2)});
        let target=LocalBranch{name:"origin/develop".into(),oid:"b".repeat(40)};assert!(fast_forward_eligible(&status,&target));
        let mut divergent=status.clone();if let Some(t)=&mut divergent.tracking{t.ahead=Some(1);}assert!(!fast_forward_eligible(&divergent,&target));
        let wrong=LocalBranch{name:"origin/main".into(),oid:target.oid.clone()};assert!(!fast_forward_eligible(&status,&wrong));
        inject(&mut c,status);c.remote_list=true;c.branches=Some(vec![target.clone()]);c.branch_selected=Some(0);
        assert!(!apply(&mut c,GitCaptureCommand::PrepareFastForward));
        c.comparison=Some(BranchComparison{target,head:"a".repeat(40),ahead:0,behind:2});
        assert!(apply(&mut c,GitCaptureCommand::PrepareFastForward));let rev=c.revision;assert!(apply(&mut c,GitCaptureCommand::DiscardSwitch));assert!(!c.apply(rev,GitCaptureCommand::ConfirmSwitch,Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::PrepareFastForward));assert!(apply(&mut c,GitCaptureCommand::ConfirmSwitch));assert!(c.mutation_in_flight());assert!(!apply(&mut c,GitCaptureCommand::Cancel));
        assert!(c.take().ok_or(Failure::Worker)?.branch_plan.is_some_and(|p|p.fast_forward));Ok(())
    }
    #[test]
    fn remote_refs_and_divergence_are_bounded()->Result<(),Failure>{
        let oid="a".repeat(40);let bytes=format!("refs/remotes/origin/main\0{oid}\n");
        assert_eq!(parse_branch_refs(bytes.as_bytes(),"refs/remotes/")?[0].name,"origin/main");assert!(parse_local_branches(bytes.as_bytes()).is_err());
        assert_eq!(parse_divergence(b"12\t3\n")?,(12,3));assert!(parse_divergence(b"1\t2\textra\n").is_err());assert!(parse_divergence(b"-1\t2\n").is_err());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn remote_catalog_cannot_switch_and_comparison_is_revision_bound()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);c.map_project(PathBuf::from("/first"),"w/p".into(),true);
        let mut status=parse(&raw(b""))?;status.head=Head::Commit("a".repeat(40));inject(&mut c,status);
        assert!(apply(&mut c,GitCaptureCommand::RemoteBranches));let req=c.take().ok_or(Failure::Worker)?;assert!(req.remote_list);
        let target=LocalBranch{name:"origin/main".into(),oid:"b".repeat(40)};
        assert!(c.complete(GitCaptureCompletion{revision:req.revision,result:Ok(GitResult::Branches(vec![target.clone()]))},Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::BranchSelect(0)));assert!(!apply(&mut c,GitCaptureCommand::PrepareSwitch));
        let rev=c.revision;assert!(apply(&mut c,GitCaptureCommand::CompareBranch));assert!(!c.apply(rev,GitCaptureCommand::CompareBranch,Locale::En));
        let req=c.take().ok_or(Failure::Worker)?;assert!(req.compare_plan.as_ref().is_some_and(|p|p.remote&&p.target==target));
        assert!(c.complete(GitCaptureCompletion{revision:req.revision,result:Ok(GitResult::Comparison(BranchComparison{target,head:"a".repeat(40),ahead:2,behind:3}))},Locale::En));
        assert!(c.comparison.is_some());assert!(apply(&mut c,GitCaptureCommand::BranchBack));assert!(c.comparison.is_none());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn branch_switch_review_is_revision_bound_and_blocks_other_actions()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);
        c.map_project(PathBuf::from("/first"),"w/p".into(),true);
        let mut status=parse(&raw(b""))?;status.head=Head::Commit("a".repeat(40));
        inject(&mut c,status);
        assert!(apply(&mut c,GitCaptureCommand::Branches));
        let req=c.take().ok_or(Failure::Worker)?;assert!(req.branch_list);
        let target=LocalBranch{name:"topic".into(),oid:"b".repeat(40)};
        assert!(c.complete(GitCaptureCompletion{revision:req.revision,result:Ok(GitResult::Branches(vec![target]))},Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::BranchSelect(0)));
        assert!(apply(&mut c,GitCaptureCommand::PrepareSwitch));
        let rev=c.revision;assert!(apply(&mut c,GitCaptureCommand::DiscardSwitch));
        assert!(!c.apply(rev,GitCaptureCommand::ConfirmSwitch,Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::PrepareSwitch));assert!(apply(&mut c,GitCaptureCommand::ConfirmSwitch));
        assert!(c.mutation_in_flight());assert!(!apply(&mut c,GitCaptureCommand::Cancel));
        let req=c.take().ok_or(Failure::Worker)?;assert!(req.branch_plan.is_some());Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn commit_requires_staged_only_index_message_and_exact_confirmation()->Result<(),Failure>{
        let oid="a".repeat(40);
        let mut status=parse(&raw(format!("1 M. N... 100644 100644 100644 {oid} {oid} file\0").as_bytes()))?;
        status.head=Head::Commit(oid);
        assert!(commit_eligible(&status));assert!(!valid_commit_message(" \n"));assert!(!valid_commit_message("\u{202e}"));
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);
        c.map_project(PathBuf::from("/first"),"w/p".into(),true);inject(&mut c,status);
        assert!(apply(&mut c,GitCaptureCommand::BeginCommit));
        let rev=c.commit_token().ok_or(Failure::Invalid)?;
        assert!(c.commit_key(rev,crate::Key::Insert("Fix file"),Locale::En));
        assert!(!c.commit_key(rev,crate::Key::Insert("stale"),Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::ReviewCommit));assert!(c.commit_token().is_none());
        assert!(apply(&mut c,GitCaptureCommand::ConfirmCommit));assert!(c.mutation_in_flight());
        let request=c.take().ok_or(Failure::Worker)?;
        assert!(request.commit_plan.is_some_and(|p|p.message=="Fix file"));Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn branch_creation_is_reviewed_and_distinct_from_commit()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);
        c.map_project(PathBuf::from("/first"),"w/p".into(),true);
        let mut status=parse(&raw(b""))?;status.head=Head::Commit("a".repeat(40));inject(&mut c,status);
        assert!(!apply(&mut c,GitCaptureCommand::BeginCommit));assert!(apply(&mut c,GitCaptureCommand::BeginBranch));
        let rev=c.commit_token().ok_or(Failure::Invalid)?;assert!(c.commit_key(rev,crate::Key::Insert("topic/"),Locale::En));
        assert!(!apply(&mut c,GitCaptureCommand::ReviewCommit));
        let rev=c.commit_token().ok_or(Failure::Invalid)?;assert!(c.commit_key(rev,crate::Key::Insert("new"),Locale::En));
        assert!(apply(&mut c,GitCaptureCommand::ReviewCommit));let old=c.revision;
        assert!(apply(&mut c,GitCaptureCommand::ConfirmCommit));assert!(!c.apply(old,GitCaptureCommand::ConfirmCommit,Locale::En));
        assert!(c.mutation_in_flight());assert!(!apply(&mut c,GitCaptureCommand::Cancel));
        let request=c.take().ok_or(Failure::Worker)?;assert!(request.commit_plan.is_some_and(|p|p.create_branch&&p.message=="topic/new"));Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]
    fn mapped_git_unmap_requires_resolved_receipt_and_revokes_old_controls()->Result<(),Failure>{
        let mut c=GitCapture::default();c.configure_project_git(PathBuf::from("/usr/bin/git"),true);
        c.map_project(PathBuf::from("/first"),"w/p".into(),true);
        inject(&mut c,parse(&raw(b""))?);let rev=c.revision;
        c.index_receipt=Some(IndexReceipt::Uncertain);assert!(!c.unmap_project());
        assert!(!c.can_map_project(Path::new("/second"),"w/q",true));
        c.index_receipt=None;assert!(c.unmap_project());assert!(c.path.is_none());assert!(c.controls().is_empty());
        assert!(!c.apply(rev,GitCaptureCommand::Load,Locale::En));Ok(())
    }
    #[test]
    fn startup_configuration_is_passive_and_requires_final_pair() -> io::Result<()> {
        let args=|v:&[&str]| v.iter().map(|x|OsString::from(*x)).collect();
        let (rest,path)=split_startup_args(args(&["fixture","--git-status-capture","status.z"]))?;
        assert_eq!(rest,vec![OsString::from("fixture")]);
        assert_eq!(path,Some(PathBuf::from("status.z")));
        assert!(split_startup_args(args(&["fixture","--git-status-capture"])).is_err());
        assert!(split_startup_args(args(&["fixture","--git-status-capture","x","--git-status-capture","y"])).is_err());
        let c=configured(); assert!(!c.active()); assert!(!c.ready());
        Ok(())
    }
    #[test]
    fn reads_only_bounded_regular_capture_and_honors_cancel() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let path=temp.path().join("capture");
        fs::write(&path,raw(b"? test\0"))?;
        let flag=AtomicBool::new(false);
        assert!(read_capture(&path,&flag).is_ok_and(|s|s.entries.len()==1));
        assert!(matches!(read_capture(temp.path(),&flag),Err(Failure::UnsafeFile)));
        fs::write(&path,vec![0;MAX_BYTES+1])?;
        assert!(matches!(read_capture(&path,&flag),Err(Failure::Limit)));
        flag.store(true,Ordering::Release);
        assert!(matches!(read_capture(&path,&flag),Err(Failure::Cancelled)));
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn final_symlink_is_rejected() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let path=temp.path().join("capture"); fs::write(&path,raw(b"? test\0"))?;
        let alias=temp.path().join("alias"); std::os::unix::fs::symlink(&path,&alias)?;
        assert!(matches!(read_capture(&alias,&AtomicBool::new(false)),Err(Failure::UnsafeFile)));
        Ok(())
    }
}
