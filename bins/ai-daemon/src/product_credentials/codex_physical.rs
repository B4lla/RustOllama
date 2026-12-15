//! Linux local observations for the native provider boundary. No secrets,
//! account entitlement, remote identity or sandbox guarantee are inferred.
//! Trust root-installed release digests supplied by the principal; reject
//! mutable or substituted artifacts, unprivate profiles and fake cgroups.
use super::{cli_error, installation_hex};
use ai_provider_gateway::{Negotiated, codex::wire_v2::startup, lifecycle::{Digest, process::{self,cgroup}}};
use fs2::FileExt;
use sha2::{Digest as _, Sha256};
use std::{ffi::OsString, fs::{self, File, Metadata}, io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt}, path::{Path, PathBuf}};
use rustix::fs::{self as rx, Mode, OFlags};

const CGROUP2_MAGIC: i64 = 0x63677270;
const MAX_BINARY: u64 = 512 * 1024 * 1024;
const MAX_CONFIG: u64 = 1024 * 1024;
const LOCK: &str = ".rustollama-profile-custody.lock";

fn denied() -> io::Error { io::Error::other("Codex local boundary refused") }
fn canonical(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path == Path::new("/") || path.as_os_str().as_bytes().len() > 4096
        || fs::canonicalize(path)? != path { return Err(denied()); }
    Ok(())
}
fn same_inode(a: &Metadata, b: &Metadata) -> bool { a.dev() == b.dev() && a.ino() == b.ino() }
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    same_inode(a,b) && a.is_file() && b.is_file() && a.uid()==b.uid() && a.mode()==b.mode()
        && a.nlink()==b.nlink() && a.len()==b.len() && a.mtime()==b.mtime()
        && a.mtime_nsec()==b.mtime_nsec() && a.ctime()==b.ctime() && a.ctime_nsec()==b.ctime_nsec()
}
fn directories(path: &Path, uid: u32) -> io::Result<()> {
    canonical(path)?;
    for p in path.ancestors() {
        let m=fs::symlink_metadata(p)?;
        if !m.is_dir() || (m.uid()!=0 && m.uid()!=uid) || m.mode() & 0o022 != 0 { return Err(denied()); }
    }
    Ok(())
}
fn open_read(path: &Path, directory: bool) -> io::Result<File> {
    let mut flags=OFlags::RDONLY|OFlags::NOFOLLOW|OFlags::CLOEXEC|OFlags::NONBLOCK;
    if directory { flags |= OFlags::DIRECTORY; }
    Ok(File::from(rx::open(path, flags, Mode::empty())?))
}
fn digest_file(mut f: &File, limit: u64) -> io::Result<Digest> {
    let mut h=Sha256::new();
    let mut total=0u64;
    let mut bytes=[0u8;65536];
    use std::io::{Seek,SeekFrom};
    f.seek(SeekFrom::Start(0))?;
    loop {
        let n=f.read(&mut bytes)?;
        if n==0 {break;}
        total=total.checked_add(n as u64).filter(|v|*v<=limit).ok_or_else(denied)?;
        h.update(&bytes[..n]);
    }
    Ok(h.finalize().into())
}
struct Artifact {
    path: PathBuf,
    file: File,
    original: Metadata,
    digest: Digest,
    executable: bool,
}
impl Artifact {
    fn open(path: &Path, uid: u32, expected: Digest, executable: bool) -> io::Result<Self> {
        canonical(path)?;
        directories(path.parent().ok_or_else(denied)?, if executable { 0 } else { uid })?;
        let original=fs::symlink_metadata(path)?;
        let limit=if executable { MAX_BINARY } else { MAX_CONFIG };
        if !original.is_file() || original.nlink()!=1 || original.len()==0 || original.len()>limit
            || original.uid()!=(if executable {0} else {uid})
            || original.mode() & (if executable {0o7022} else {0o077}) != 0
            || (executable && original.mode() & 0o111 == 0) || expected==[0;32] {
            return Err(denied());
        }
        let file=open_read(path,false)?;
        if !same_file(&original,&file.metadata()?) {return Err(denied());}
        if executable {
            let mut magic=[0u8;4]; (&file).read_exact(&mut magic)?;
            if magic!=*b"\x7fELF" {return Err(denied());}
        }
        if digest_file(&file,limit)?!=expected {return Err(denied());}
        let a=Self{path:path.to_owned(),file,original,digest:expected,executable};
        a.check()?;
        Ok(a)
    }
    fn check(&self)->io::Result<()> {
        canonical(&self.path)?;
        directories(self.path.parent().ok_or_else(denied)?,if self.executable{0}else{self.original.uid()})?;
        if !same_file(&self.original,&self.file.metadata()?)
            || !same_file(&self.original,&fs::symlink_metadata(&self.path)?) {return Err(denied());}
        Ok(())
    }
    fn rehash(&self)->io::Result<()> {
        self.check()?;
        if digest_file(&self.file, if self.executable { MAX_BINARY } else { MAX_CONFIG })? != self.digest {
            return Err(denied());
        }
        self.check()
    }
}
struct Dir {
    path: PathBuf, file: File, original: Metadata,
}
impl Dir {
    fn open(path:&Path)->io::Result<Self>{
        canonical(path)?;
        let original=fs::symlink_metadata(path)?;
        let file=open_read(path,true)?;
        if !original.is_dir() || !same_inode(&original,&file.metadata()?) {return Err(denied());}
        Ok(Self{path:path.to_owned(),file,original})
    }
    fn check(&self)->io::Result<()> {
        canonical(&self.path)?;
        let current=fs::symlink_metadata(&self.path)?;
        let handle=self.file.metadata()?;
        if !current.is_dir()||!same_inode(&self.original,&current)||!same_inode(&current,&handle)
            ||current.uid()!=self.original.uid()||current.mode()!=self.original.mode(){return Err(denied());}
        Ok(())
    }
}
/// Retain the actual profile lock and file/directory handles. The lock is
/// cooperative: it does not prevent an unrelated same-UID program from
/// accessing the profile. OS containment remains separately reviewed.
pub struct PhysicalBoundary {
    uid:u32, executable:Artifact, gate:Artifact, config:Artifact,
    profile:Dir, workspace:Dir, group:Dir, lock:File,
}
impl PhysicalBoundary {
    #[allow(clippy::too_many_arguments)]
    pub fn open(executable:&Path,binary:Digest,gate:&Path,gate_digest:Digest,
        profile:&Path,config_digest:Digest,workspace:&Path,group:&Path)->io::Result<Self>{
        let uid=super::linux::local_uid().map_err(|_|denied())?;
        if uid==0 || profile.starts_with(workspace)||workspace.starts_with(profile)
            ||executable==gate || executable.starts_with(profile)||executable.starts_with(workspace)
            ||gate.starts_with(profile)||gate.starts_with(workspace){return Err(denied());}
        directories(profile,uid)?;
        directories(workspace,uid)?;
        let profile=Dir::open(profile)?;
        if profile.original.uid()!=uid||profile.original.mode()&0o777!=0o700{return Err(denied());}
        let workspace=Dir::open(workspace)?;
        let executable=Artifact::open(executable,uid,binary,true)?;
        let gate=Artifact::open(gate,uid,gate_digest,true)?;
        let config=Artifact::open(&profile.path.join("config.toml"),uid,config_digest,false)?;
        let root=Path::new("/sys/fs/cgroup");
        if group==root||!group.starts_with(root){return Err(denied());}
        let group=Dir::open(group)?;
        let root=open_read(root,true)?;
        if rx::fstatfs(&root)?.f_type as i64!=CGROUP2_MAGIC
            ||rx::fstatfs(&group.file)?.f_type as i64!=CGROUP2_MAGIC
            ||root.metadata()?.dev()!=group.original.dev(){return Err(denied());}
        // No arbitrary PID or destructive cgroup operation in preflight.
        let lock=File::from(rx::openat(&profile.file,LOCK,OFlags::RDWR|OFlags::CREATE|OFlags::NOFOLLOW|OFlags::CLOEXEC|OFlags::NONBLOCK,Mode::from_bits_truncate(0o600))?);
        FileExt::try_lock_exclusive(&lock).map_err(|_|denied())?;
        let result=Self{uid,executable,gate,config,profile,workspace,group,lock};
        result.check()?;
        Ok(result)
    }
    /// Duplicate the reviewed workspace directory handle for local file
    /// import only. Never return the profile, vault or cgroup handles.
    #[cfg(feature="codex-attachment-service")]
    pub(super) fn attachment_root(&self)->io::Result<(File,PathBuf,u32)>{
        self.check()?;
        Ok((self.workspace.file.try_clone()?,self.workspace.path.clone(),self.uid))
    }
    /// Recheck all retained paths and handles without rereading credentials.
    pub fn check(&self)->io::Result<()> {
        self.executable.check()?;self.gate.check()?;self.config.check()?;
        self.profile.check()?;self.workspace.check()?;self.group.check()?;
        directories(&self.profile.path,self.uid)?;
        directories(&self.workspace.path,self.uid)?;
        let link=fs::symlink_metadata(self.profile.path.join(LOCK))?;
        let m=self.lock.metadata()?;
        if !m.is_file()||!link.is_file()||!same_inode(&m,&link)||m.nlink()!=1
            ||m.uid()!=self.uid||m.mode()&0o777!=0o600
            ||rx::fstatfs(&self.group.file)?.f_type as i64!=CGROUP2_MAGIC{return Err(denied());}
        Ok(())
    }
    pub fn check_launch(&self,exe:&Path,binary:Digest,profile:&Path,workspace:&Path,
        group:&cgroup::Group)->io::Result<()> {
        self.check()?;
        self.executable.rehash()?;self.gate.rehash()?;self.config.rehash()?;
        if exe!=self.executable.path.as_path()||binary!=self.executable.digest||profile!=self.profile.path.as_path()
            ||workspace!=self.workspace.path.as_path(){return Err(denied());}
        group.matches_local_boundary(&self.group.path,self.group.original.dev(),self.group.original.ino(),
            &self.gate.path,self.gate.digest).map_err(|_|denied())
    }
    /// Compare the reported CODEX_HOME to the actual locked directory.
    /// The caller still verifies the provider release independently.
    pub fn check_initialize(&self, server: &startup::InitializeResponse) -> bool {
        self.check().is_ok() && server.platform_family()=="unix" && server.platform_os()=="linux"
            && Path::new(server.codex_home())==self.profile.path.as_path()
    }
    /// Read kernel population state from the exact retained cgroup handle.
    /// Empty is not evidence that escaped descendants or effects are absent.
    pub fn observe_empty(&self) -> io::Result<bool> {
        self.group.check()?;
        let read = |name:&str| -> io::Result<String> {
            let file=File::from(rx::openat(&self.group.file,name,
                OFlags::RDONLY|OFlags::NOFOLLOW|OFlags::CLOEXEC|OFlags::NONBLOCK,Mode::empty())?);
            if rx::fstatfs(&file)?.f_type as i64!=CGROUP2_MAGIC {return Err(denied());}
            let mut s=String::new();
            file.take(262145).read_to_string(&mut s)?;
            if s.len()>262144{return Err(denied());}
            Ok(s)
        };
        let events=read("cgroup.events")?;
        let mut populated=None;
        for line in events.lines(){
            let mut parts=line.split_ascii_whitespace();
            let name=parts.next().ok_or_else(denied)?;
            let value=parts.next().ok_or_else(denied)?;
            if parts.next().is_some(){return Err(denied());}
            if name=="populated"{
                if populated.is_some(){return Err(denied());}
                populated=Some(match value{"0"=>false,"1"=>true,_=>return Err(denied())});
            }
        }
        let procs=read("cgroup.procs")?;
        self.group.check()?;
        Ok(!populated.ok_or_else(denied)? && procs.trim().is_empty())
    }
    /// Construct a group only with separate reviewed delegation and
    /// migration restrictions. Local fstatfs does not prove containment.
    pub fn open_group(&self,fingerprint:Digest,review:cgroup::Review,gate_review:cgroup::GateReview)->io::Result<cgroup::Group>{
        self.check()?;
        if review.fingerprint!=fingerprint||gate_review.fingerprint!=fingerprint
            ||gate_review.executable!=self.gate.path||gate_review.digest!=self.gate.digest{
            return Err(denied());
        }
        let group=cgroup::Group::open(&self.group.path,review).map_err(|_|denied())?;
        let group=group.with_gate(gate_review).map_err(|_|denied())?;
        self.check_launch(&self.executable.path,self.executable.digest,&self.profile.path,&self.workspace.path,&group)?;
        Ok(group)
    }
}
/// Enforce the local boundary at every bootstrap callback, while still
/// delegating authenticated account and model entitlement to an independent host.
pub(super) struct CheckedStartup<'a,H> {
    pub boundary: &'a PhysicalBoundary,
    pub inner: &'a mut H,
}
impl<H:startup::Host> startup::Host for CheckedStartup<'_,H>{
    fn verify_initialize(&mut self, server:&startup::InitializeResponse,release:Digest)->bool{
        self.boundary.check_initialize(server)&&self.inner.verify_initialize(server,release)
            &&self.boundary.check().is_ok()
    }
    fn verify_account(&mut self,account:startup::AccountView<'_>)->Result<startup::AccountVerification,process::Error>{
        self.boundary.check().map_err(|_|process::Error::Review)?;
        let result=self.inner.verify_account(account)?;
        self.boundary.check().map_err(|_|process::Error::Review)?;
        Ok(result)
    }
    fn selected_wire_model(&mut self,expected:&Negotiated)->Result<(String,String),process::Error>{
        self.boundary.check().map_err(|_|process::Error::Review)?;
        let result=self.inner.selected_wire_model(expected)?;
        self.boundary.check().map_err(|_|process::Error::Review)?;
        Ok(result)
    }
    fn verify_model(&mut self,model:startup::ModelView<'_>,expected:&Negotiated)->Result<startup::ModelVerification,process::Error>{
        self.boundary.check().map_err(|_|process::Error::Review)?;
        let result=self.inner.verify_model(model,expected)?;
        self.boundary.check().map_err(|_|process::Error::Review)?;
        Ok(result)
    }
}
pub(super) fn review_cli(args:&[OsString])->io::Result<bool>{
    let [_,_,exe,binary,gate,gate_hash,profile,config,workspace,group]=args else{return Err(cli_error());};
    let hash=|v:&OsString|v.to_str().and_then(installation_hex).ok_or_else(cli_error);
    let boundary=PhysicalBoundary::open(Path::new(exe),hash(binary)?,Path::new(gate),hash(gate_hash)?,
        Path::new(profile),hash(config)?,Path::new(workspace),Path::new(group)?)?;
    boundary.check()?;
    let empty=boundary.observe_empty()?;
    println!("local_artifacts_verified=true private_profile_lock=true cgroup_v2_verified=true cgroup_empty={empty}");
    println!("identity_verified=false entitlement_verified=false containment_verified=false execution_enabled=false");
    Ok(true)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn file_identity_rejects_replaced_inode(){
        let d=tempfile::tempdir().unwrap();
        let p=d.path().join("a");fs::write(&p,b"x").unwrap();
        let a=fs::metadata(&p).unwrap();fs::rename(&p,d.path().join("old")).unwrap();
        fs::write(&p,b"x").unwrap();assert!(!same_file(&a,&fs::metadata(&p).unwrap()));
    }
}
