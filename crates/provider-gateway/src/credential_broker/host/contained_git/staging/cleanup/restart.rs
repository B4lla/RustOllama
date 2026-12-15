//! Same-boot recovery of an anchored, original HTTPS credential
//! inventory. No credential read or replay. Device/inode values can be
//! reused after process death: independent continuous directory custody,
//! mount/namespace identity and stopped-writer evidence are mandatory.
//! Reboot, changed mount, missing custody or ambiguous aliases fail closed.
use super::{Lease, Artifact, Error, private_dir, private_file, directory,
    still_directory, tmpfs, absent, same, list, check_time, BUDGET};
use crate::credential_broker::{Access, Grant, Operation, recovery::{Effect,LinuxGitInventory},
    local_process::linux_tree::EmptyGroupWitness};
use std::{fs::{self, File}, io::Read, os::unix::fs::MetadataExt,
    path::Path, ffi::OsString, time::{Duration,Instant}};

fn boot_id() -> Result<String,Error> {
    let mut text=String::new();
    File::open("/proc/sys/kernel/random/boot_id").map_err(|_|Error::Recovery)?
        .take(128).read_to_string(&mut text).map_err(|_|Error::Recovery)?;
    Ok(text.trim_end_matches('\n').to_owned())
}

pub(super) fn capture(lease:&Lease)->Result<LinuxGitInventory,Error>{
    lease.check_inventory(Instant::now()+BUDGET)?;
    let Operation::Git(op)=&lease.access.operation else {return Err(Error::Configuration);};
    let record=LinuxGitInventory {
        boot_id:boot_id()?,
        root:lease.root.to_str().ok_or(Error::Configuration)?.to_owned(),
        mount_id:lease.mount.0, device:lease.mount.1,
        directory_inode:lease.directory.metadata().map_err(|_|Error::Recovery)?.ino(),
        uid:lease.uid,
        credential_inode:lease.files.get(&Artifact::Credential).ok_or(Error::Recovery)?
            .file.metadata().map_err(|_|Error::Recovery)?.ino(),
        marker_inode:lease.files.get(&Artifact::SessionMarker).ok_or(Error::Recovery)?
            .file.metadata().map_err(|_|Error::Recovery)?.ino(),
        staging:lease.staging, repository:op.repository,
    };
    if !record.valid(){return Err(Error::Configuration);}
    Ok(record)
}

/// Independently authenticated daemon/operator observation for THIS
/// exact recovered effect. Inode matching alone cannot exclude reuse,
/// bind aliases, leaked handles, a surviving helper or external copies.
/// The observer must prove continuous custody since the original launch,
/// including already absent artifacts, before authorizing any unlink.
pub struct Evidence {
    pub effect: Effect,
    pub inventory: LinuxGitInventory,
    pub continuous_original_directory_custody: bool,
    pub missing_originals_have_no_links_or_handles: bool,
    pub all_writers_and_helpers_stopped: bool,
    pub no_external_credential_copies: bool,
    pub no_pending_external_effects: bool,
}
pub trait Observer {
    /// Called only after final empty inventory and external observation.
    /// A retained slot may preserve this proof across a failed final CAS.
    fn seal_cleared(&mut self,_effect:&Effect,_inventory:&LinuxGitInventory)->Result<(),Error>{
        Ok(())
    }
    fn observe<'a>(&'a mut self,effect:&'a Effect,inventory:&'a LinuxGitInventory)
        -> impl std::future::Future<Output=Result<Evidence,Error>> + 'a;
}
fn matches(e:&Evidence,effect:&Effect,inventory:&LinuxGitInventory)->bool{
    e.effect==*effect && e.inventory==*inventory
        && e.continuous_original_directory_custody
        && e.missing_originals_have_no_links_or_handles
        && e.all_writers_and_helpers_stopped && e.no_external_credential_copies
        && e.no_pending_external_effects
}

/// Retained by the principal daemon BEFORE launching Git, not reopened
/// from the checkpoint after the original daemon has died. The caller
/// keeps this guard outside the replaceable broker/service instance.
/// Original fds are never read. Keep exclusive mount/UID policy in force.
pub struct Custody {
    inventory: LinuxGitInventory,
    grant: Grant,
    access: Access,
    directory: File,
    namespace: std::sync::Arc<super::NamespaceWitness>,
    credential: Option<File>,
    marker: Option<File>,
    execution: EmptyGroupWitness,
    probe: EmptyGroupWitness,
}

impl Custody {
    pub(super) fn pin(lease: &Lease, execution: &Path, probe: &Path) -> Result<Self,Error> {
        let inventory = capture(lease)?;
        let execution = EmptyGroupWitness::pin(execution).map_err(|_|Error::Recovery)?;
        let probe = EmptyGroupWitness::pin(probe).map_err(|_|Error::Recovery)?;
        if !execution.distinct(&probe).map_err(|_|Error::Recovery)? { return Err(Error::Configuration); }
        let clone = |kind| lease.files.get(&kind).ok_or(Error::Recovery)?
            .file.try_clone().map_err(|_|Error::Recovery);
        Ok(Self {
            inventory, grant: lease.grant, access: lease.access.clone(),
            directory: lease.directory.try_clone().map_err(|_|Error::Recovery)?,
            namespace: lease.namespace.clone(),
            credential: Some(clone(Artifact::Credential)?),
            marker: Some(clone(Artifact::SessionMarker)?),
            execution, probe,
        })
    }

    pub fn inventory(&self) -> &LinuxGitInventory { &self.inventory }

    fn exact(&self,effect:&Effect,inventory:&LinuxGitInventory)->bool {
        self.inventory==*inventory && effect.git_inventory.as_ref()==Some(inventory)
            && effect.epoch==self.grant.broker_epoch && effect.grant_id==self.grant.id
            && effect.node==self.access.node.id && effect.job==self.access.job.id
            && effect.locator==self.access.credential.id
            && effect.generation==self.access.credential.generation
            && effect.account==self.access.credential.account
            && effect.service==crate::credential_broker::Service::Git
    }

    fn check(&mut self,effect:&Effect,inventory:&LinuxGitInventory)->Result<(),Error>{
        if !self.exact(effect,inventory){return Err(Error::Recovery);}
        self.check_physical(inventory)
    }

    fn check_physical(&mut self,inventory:&LinuxGitInventory)->Result<(),Error>{
        if self.inventory != *inventory { return Err(Error::Recovery); }
        self.namespace.check()?;
        root_check(inventory,&self.directory,Instant::now()+BUDGET)?;
        self.execution.require_empty().map_err(|_|Error::Recovery)?;
        self.probe.require_empty().map_err(|_|Error::Recovery)?;
        // An absent pathname must refer to an unlinked, empty original
        // inode. If it has vanished but remains readable, fail closed.
        // On success drop our own handles to those absent originals.
        for (kind,ino,slot) in [
            (Artifact::Credential,inventory.credential_inode,&mut self.credential),
            (Artifact::SessionMarker,inventory.marker_inode,&mut self.marker),
        ] {
            let path=Path::new(&inventory.root).join(kind.name());
            if absent(&path)? {
                if let Some(fd)=slot.as_ref(){
                    let meta=fd.metadata().map_err(|_|Error::Recovery)?;
                    if meta.ino()!=ino || meta.dev()!=inventory.device || meta.nlink()!=0
                        || (kind==Artifact::Credential && meta.len()!=0)
                    {return Err(Error::Recovery);}
                }
                *slot=None;
            } else {
                let fd=slot.as_ref().ok_or(Error::Recovery)?;
                let meta=fs::symlink_metadata(&path).map_err(|_|Error::Recovery)?;
                if meta.ino()!=ino || !private_file(&meta,inventory.uid,inventory.device)
                    || !same(&meta,&fd.metadata().map_err(|_|Error::Recovery)?)
                {return Err(Error::Recovery);}
            }
        }
        self.namespace.check()?;
        Ok(())
    }

    /// A concrete local observer for a retained service restart. It
    /// independently verifies the two original process groups and inode
    /// custody; still needs evidence of external effects, namespace/UID
    /// exclusivity, and copies/handles outside these retained fds.
    pub fn observer<'a,B: Boundary>(&'a mut self,boundary:&'a mut B)->RetainedObserver<'a,B>{
        RetainedObserver { custody:self,boundary,closure_verified:None }
    }
}

/// Single principal-local custody slot. The daemon owns this handle
/// independently of a replaceable service or RegisteredRun. Copies
/// share the same slot; there is never a second admitted inventory.
/// Dropping the last handle loses custody and requires fail-closed
/// external recovery. No pathname-based reconstruction.
#[derive(Clone,Default)]
pub struct CustodySlot {
    inner: std::sync::Arc<tokio::sync::Mutex<Option<Pending>>>,
}
struct Pending {
    custody: Custody,
    // Set before the inventory is handed to the authority journal.
    // Once set, no unstarted discard is allowed, even if a CAS fails.
    claimed: bool,
    // Set only by the actual physical collector or retained recovery
    // before durable close. Never reconstructed from a path or IPC.
    closure_verified: bool,
}
impl CustodySlot {
    pub fn new() -> Self { Self::default() }

    pub fn occupied(&self) -> bool {
        self.inner.try_lock().map(|slot|slot.is_some()).unwrap_or(true)
    }

    pub(crate) fn same_slot(&self,other:&Self)->bool {
        std::sync::Arc::ptr_eq(&self.inner,&other.inner)
    }

    pub(crate) fn require_unclaimed(&self,grant:&Grant,access:&Access)->Result<LinuxGitInventory,Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if pending.claimed || pending.custody.grant!=*grant || pending.custody.access!=*access{
            return Err(Error::Recovery);
        }
        let inventory=pending.custody.inventory.clone();
        pending.custody.check_physical(&inventory)?;
        for fd in [&pending.custody.credential,&pending.custody.marker] {
            if fd.as_ref().ok_or(Error::Recovery)?.metadata()
                .map_err(|_|Error::Recovery)?.len()!=0
            {return Err(Error::Recovery);}
        }
        Ok(inventory)
    }

    pub(super) fn retain(&self,custody:Custody)->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        if slot.is_some(){return Err(Error::Recovery);}
        *slot=Some(Pending{custody,claimed:false,closure_verified:false});
        Ok(())
    }

    pub(super) fn claim(&self,grant:&Grant,access:&Access,inventory:&LinuxGitInventory)
        ->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if pending.claimed || pending.custody.grant!=*grant
            || pending.custody.access!=*access || pending.custody.inventory!=*inventory
        {return Err(Error::Recovery);}
        pending.custody.check_physical(inventory)?;
        if pending.custody.credential.is_none() || pending.custody.marker.is_none(){
            return Err(Error::Recovery);
        }
        pending.claimed=true;
        Ok(())
    }

    pub(super) fn require_claimed(&self,grant:&Grant,access:&Access,inventory:&LinuxGitInventory)
        ->Result<(crate::credential_broker::local_process::linux_tree::GroupIdentity,
            crate::credential_broker::local_process::linux_tree::GroupIdentity),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if !pending.claimed || pending.custody.grant!=*grant
            || pending.custody.access!=*access || pending.custody.inventory!=*inventory
        {return Err(Error::Recovery);}
        pending.custody.check_physical(inventory)?;
        if pending.custody.credential.is_none() || pending.custody.marker.is_none(){
            return Err(Error::Recovery);
        }
        Ok((pending.custody.execution.identity().map_err(|_|Error::Recovery)?,
            pending.custody.probe.identity().map_err(|_|Error::Recovery)?))
    }

    /// Called only after independently observed physical cleanup.
    pub(in crate::credential_broker::host::contained_git) fn seal_closed(
        &self,grant:&Grant,access:&Access,
    )->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if !pending.claimed || pending.custody.grant!=*grant || pending.custody.access!=*access{
            return Err(Error::Recovery);
        }
        Self::verify_empty(pending)?;
        pending.closure_verified=true;
        Ok(())
    }

    fn verify_empty(pending:&mut Pending)->Result<(),Error>{
        let inventory=pending.custody.inventory.clone();
        pending.custody.check_physical(&inventory)?;
        if pending.custody.credential.is_some() || pending.custody.marker.is_some()
            || !list(Path::new(&inventory.root),Instant::now()+BUDGET)?.is_empty()
        {return Err(Error::Recovery);}
        Ok(())
    }

    /// The host checks both authenticated journals are idle and the
    /// service is suspended. Never infer closure from missing files alone.
    pub(crate) fn require_sealed(&self,grant:&Grant,effect:&Effect)->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        let inventory=effect.git_inventory.as_ref().ok_or(Error::Recovery)?;
        if !pending.claimed || !pending.closure_verified || pending.custody.grant!=*grant
            || !pending.custody.exact(effect,inventory){
            return Err(Error::Recovery);
        }
        Self::verify_empty(pending)
    }

    pub(crate) fn release_sealed(&self,grant:&Grant)->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if !pending.claimed || !pending.closure_verified || pending.custody.grant!=*grant{
            return Err(Error::Recovery);
        }
        Self::verify_empty(pending)?;
        *slot=None;
        Ok(())
    }

    /// Only after the registered broker's terminal/reconciled CAS and
    /// exact registry release. Check both groups and original fds again.
    pub(in crate::credential_broker::host::contained_git) fn release_closed(
        &self,grant:&Grant,access:&Access,
    )->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if !pending.claimed || !pending.closure_verified
            || pending.custody.grant!=*grant || pending.custody.access!=*access {
            return Err(Error::Recovery);
        }
        Self::verify_empty(pending)?;
        *slot=None;
        Ok(())
    }

    /// Explicit local management escape hatch ONLY before the authority
    /// has claimed an inventory. No credential could have been delivered
    /// by this slot. Leave the two empty original files to the provisioner.
    pub(crate) fn discard_unclaimed(&self,grant:&Grant)->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        if pending.claimed || pending.custody.grant!=*grant{return Err(Error::Recovery);}
        let inventory=pending.custody.inventory.clone();
        pending.custody.check_physical(&inventory)?;
        for fd in [&pending.custody.credential,&pending.custody.marker] {
            if fd.as_ref().ok_or(Error::Recovery)?.metadata()
                .map_err(|_|Error::Recovery)?.len()!=0
            {return Err(Error::Recovery);}
        }
        *slot=None;
        Ok(())
    }

    /// Review exact identity without inventing a registered handle.
    /// A slot that has not been claimed may be recovered only before
    /// the journal has recorded the Use dependency.
    pub(crate) fn review_unregistered(&self,grant:&Grant,effect:&Effect)->Result<(),Error>{
        let slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_ref().ok_or(Error::Recovery)?;
        let inventory=effect.git_inventory.as_ref().ok_or(Error::Recovery)?;
        if pending.custody.grant!=*grant || !pending.custody.exact(effect,inventory)
            || (effect.vault_use && !pending.claimed)
        {return Err(Error::Recovery);}
        Ok(())
    }

    /// Only the suspended authority may call this, after checking the
    /// exact hold and both anchored journals. Retain all original fds
    /// on cancellation or partial cleanup; never restart the process.
    pub(crate) async fn clear_unregistered(
        &self,grant:&Grant,effect:&Effect,boundary:&mut impl Boundary,
    )->Result<(),Error>{
        let mut slot=self.inner.lock().await;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        let inventory=effect.git_inventory.as_ref().ok_or(Error::Recovery)?;
        if pending.custody.grant!=*grant || !pending.custody.exact(effect,inventory)
            || (effect.vault_use && !pending.claimed)
        {return Err(Error::Recovery);}
        // Seal the slot even if physical cleanup subsequently fails.
        pending.claimed=true;
        let mut observer=pending.custody.observer(boundary);
        clear(effect,inventory,&mut observer).await?;
        Self::verify_empty(pending)?;
        pending.closure_verified=true;
        Ok(())
    }

    /// The host calls this only after live reconciliation closed both
    /// journals. No scope/identity may be supplied by a worker.
    pub(crate) fn release_unregistered(&self,grant:&Grant,effect:&Effect)->Result<(),Error>{
        let mut slot=self.inner.try_lock().map_err(|_|Error::Recovery)?;
        let pending=slot.as_mut().ok_or(Error::Recovery)?;
        let inventory=effect.git_inventory.as_ref().ok_or(Error::Recovery)?;
        if !pending.claimed || !pending.closure_verified || pending.custody.grant!=*grant
            || !pending.custody.exact(effect,inventory)
        {return Err(Error::Recovery);}
        Self::verify_empty(pending)?;
        *slot=None;
        Ok(())
    }

    /// Hold the single slot during the asynchronous recovery. Cancellation
    /// or an error does not remove its original custody. The recovery
    /// session owns the canonical F01 writer lease throughout this call.
    pub(crate) async fn reconcile<B:crate::credential_vault::OsStore>(
        &self,session:crate::credential_broker::recovery::Session<B>,now:u64,
        approval:crate::credential_broker::recovery::Approval,boundary:&mut impl Boundary,
    )->Result<crate::credential_broker::host::Service<B>,crate::credential_broker::recovery::Error>{
        use crate::credential_broker::recovery::Error as RecoveryError;
        let mut slot=self.inner.lock().await;
        let pending=slot.as_mut().ok_or(RecoveryError::Mismatch)?;
        // A crash between redemption CAS and secret Use can retain an
        // unclaimed slot; its inventory is already anchored. A Use
        // dependency without the local claim is contradictory.
        let effect=approval.plan.effect.as_ref().ok_or(RecoveryError::Mismatch)?;
        let inventory=effect.git_inventory.as_ref().ok_or(RecoveryError::Mismatch)?;
        if !pending.custody.exact(effect,inventory) || (effect.vault_use && !pending.claimed){
            return Err(RecoveryError::Mismatch);
        }
        if session.plan().await?!=approval.plan{return Err(RecoveryError::Mismatch);}
        pending.claimed=true;
        // The physical clear must seal the original slot BEFORE either
        // journal advances. Cancellation after a final CAS can then
        // be resolved using the retained, already verified closure.
        let mut observer=RetainedObserver{custody:&mut pending.custody,boundary,
            closure_verified:Some(&mut pending.closure_verified)};
        let mut service=session.reconcile_git_inventory(now,approval,&mut observer).await?;
        *slot=None;
        drop(slot);
        service.restore_git_custody(self).map_err(|_|RecoveryError::Host)?;
        Ok(service)
    }
}

/// External fence observation must not be a worker-supplied claim.
/// No new network operation, credential read or replay during recovery.
pub struct BoundaryEvidence {
    pub effect: Effect,
    pub inventory: LinuxGitInventory,
    pub exclusive_mount_and_uid_retained: bool,
    pub no_other_links_or_handles: bool,
    pub all_external_helpers_stopped: bool,
    pub no_external_credential_copies: bool,
    pub no_pending_external_effects: bool,
}
pub trait Boundary {
    fn observe<'a>(&'a mut self,effect:&'a Effect,inventory:&'a LinuxGitInventory)
        -> impl std::future::Future<Output=Result<BoundaryEvidence,Error>> + 'a;
}
pub struct RetainedObserver<'a,B> {
    custody: &'a mut Custody,
    boundary: &'a mut B,
    closure_verified: Option<&'a mut bool>,
}
impl<B:Boundary> Observer for RetainedObserver<'_,B> {
    fn seal_cleared(&mut self,effect:&Effect,inventory:&LinuxGitInventory)->Result<(),Error>{
        self.custody.check(effect,inventory)?;
        if self.custody.credential.is_some() || self.custody.marker.is_some()
            || !list(Path::new(&inventory.root),Instant::now()+BUDGET)?.is_empty(){
            return Err(Error::Recovery);
        }
        if let Some(seal)=self.closure_verified.as_deref_mut(){*seal=true;}
        Ok(())
    }
    async fn observe<'a>(&'a mut self,effect:&'a Effect,inventory:&'a LinuxGitInventory)
        -> Result<Evidence,Error>{
        self.custody.check(effect,inventory)?;
        let proof=self.boundary.observe(effect,inventory).await?;
        if proof.effect!=*effect || proof.inventory!=*inventory
            || !proof.exclusive_mount_and_uid_retained || !proof.no_other_links_or_handles
            || !proof.all_external_helpers_stopped || !proof.no_external_credential_copies
            || !proof.no_pending_external_effects
        {return Err(Error::Recovery);}
        self.custody.check(effect,inventory)?;
        Ok(Evidence { effect:effect.clone(), inventory:inventory.clone(),
            continuous_original_directory_custody:true,
            missing_originals_have_no_links_or_handles:true,
            all_writers_and_helpers_stopped:true,
            no_external_credential_copies:true,no_pending_external_effects:true })
    }
}

struct Pinned {
    kind:Artifact,
    file:File,
}
fn root_check(record:&LinuxGitInventory,dir:&File,deadline:Instant)->Result<(),Error>{
    check_time(deadline)?;
    let root=Path::new(&record.root);
    still_directory(root,dir)?;
    let meta=dir.metadata().map_err(|_|Error::Recovery)?;
    if boot_id()?!=record.boot_id || !private_dir(&meta,record.uid)
        || meta.dev()!=record.device || meta.ino()!=record.directory_inode
        || tmpfs(root)?!=(record.mount_id,record.device)
    {return Err(Error::Recovery);}
    check_time(deadline)
}
fn snapshot(record:&LinuxGitInventory,dir:&File,deadline:Instant)->Result<Vec<Pinned>,Error>{
    root_check(record,dir,deadline)?;
    let root=Path::new(&record.root);
    let mut files=Vec::new();
    let mut names=Vec::new();
    for (kind,ino) in [(Artifact::Credential,record.credential_inode),
        (Artifact::SessionMarker,record.marker_inode)] {
        check_time(deadline)?;
        let path=root.join(kind.name());
        if absent(&path)? {continue;}
        let meta=fs::symlink_metadata(&path).map_err(|_|Error::Recovery)?;
        if !private_file(&meta,record.uid,record.device)||meta.ino()!=ino{
            return Err(Error::Recovery);
        }
        let file=File::open(&path).map_err(|_|Error::Recovery)?;
        let pinned=file.metadata().map_err(|_|Error::Recovery)?;
        if !same(&meta,&pinned)||!private_file(&pinned,record.uid,record.device){
            return Err(Error::Recovery);
        }
        files.push(Pinned{kind,file});
        names.push(OsString::from(kind.name()));
    }
    names.sort();
    if list(root,deadline)?!=names{return Err(Error::Recovery);}
    Ok(files)
}

/// Explicit physical recovery, called only after anchor/revision and
/// approval checks. No generic filesystem walk or deletion of foreign
/// inodes. Partial cleanup can be reviewed again, never replay Git.
pub(crate) async fn clear(effect:&Effect,record:&LinuxGitInventory,observer:&mut impl Observer)
    ->Result<(),Error>{
    if effect.git_inventory.as_ref()!=Some(record)||!record.valid()
        || boot_id()?!=record.boot_id{return Err(Error::Recovery);}
    let before=tokio::time::timeout(Duration::from_secs(2),observer.observe(effect,record))
        .await.map_err(|_|Error::Recovery)??;
    if !matches(&before,effect,record){return Err(Error::Recovery);}
    let root=Path::new(&record.root);
    let dir=directory(root)?;
    let deadline=Instant::now()+BUDGET;
    let files=snapshot(record,&dir,deadline)?;
    for pinned in &files{
        root_check(record,&dir,deadline)?;
        let path=root.join(pinned.kind.name());
        let meta=fs::symlink_metadata(&path).map_err(|_|Error::Recovery)?;
        if !same(&meta,&pinned.file.metadata().map_err(|_|Error::Recovery)?)
            || !private_file(&meta,record.uid,record.device){return Err(Error::Recovery);}
        // Clear readable credential bytes while the original inode is
        // still pinned. Do not claim cryptographic erase.
        if pinned.kind==Artifact::Credential {
            let output=fs::OpenOptions::new().write(true).open(&path)
                .map_err(|_|Error::Recovery)?;
            if !same(&meta,&output.metadata().map_err(|_|Error::Recovery)?) {
                return Err(Error::Recovery);
            }
            output.set_len(0).map_err(|_|Error::Recovery)?;
            if output.metadata().map_err(|_|Error::Recovery)?.len()!=0 {
                return Err(Error::Recovery);
            }
        }
        fs::remove_file(&path).map_err(|_|Error::Recovery)?;
        if !absent(&path)?||pinned.file.metadata().map_err(|_|Error::Recovery)?.nlink()!=0{
            return Err(Error::Recovery);
        }
    }
    drop(files);
    if !snapshot(record,&dir,deadline)?.is_empty(){return Err(Error::Recovery);}
    let after=tokio::time::timeout(Duration::from_secs(2),observer.observe(effect,record))
        .await.map_err(|_|Error::Recovery)??;
    if !matches(&after,effect,record){return Err(Error::Recovery);}
    if !snapshot(record,&dir,Instant::now()+BUDGET)?.is_empty(){return Err(Error::Recovery);}
    observer.seal_cleared(effect,record)
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    #[test]
    fn slot_clones_share_the_same_exclusion_guard() {
        let slot=CustodySlot::new();
        let alias=slot.clone();
        assert!(!slot.occupied());
        assert!(slot.same_slot(&alias));
        assert!(!slot.same_slot(&CustodySlot::new()));
        let guard=slot.inner.try_lock();
        assert!(guard.is_ok());
        assert!(alias.occupied());
        drop(guard);
        assert!(!alias.occupied());
    }
}
