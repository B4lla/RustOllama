use ai_workspace::sync::{
    Delta, Encoding, Error, File, Hash, LineEndings, Manifest, Mirror, Node, Path, Revision, Scope,
    patch::{self, Plan},
    transfer::Receiver,
};
use sha2::{Digest, Sha256};

fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
fn scope() -> Scope {
    Scope {
        workspace: [1; 32],
        project: [2; 32],
        policy: [3; 32],
        epoch: [4; 32],
    }
}
fn file(name: &str, bytes: &[u8]) -> File {
    File {
        path: Path {
            root: "root".into(),
            relative: name.into(),
        },
        sha256: hash(bytes),
        bytes: bytes.len() as u64,
        executable: false,
        encoding: Encoding::Binary,
        line_endings: LineEndings::Unknown,
    }
}
fn rev(parent: Option<&Revision>, files: Vec<File>) -> Result<Revision, Error> {
    Revision::new(
        scope(),
        parent.map_or(1, |r| r.sequence() + 1),
        parent.map(Revision::hash),
        [5; 32],
        Manifest::new(vec!["root".into()], files, true)?,
    )
}
fn mirror() -> Result<Mirror, Error> {
    Mirror::new(
        scope(),
        Node {
            id: [6; 32],
            epoch: [7; 32],
        },
        0,
    )
}
#[test]
fn resume_replay_and_finish() -> Result<(), Error> {
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"abcd")])?, None, true, 100)?;
    let mut rx = Receiver::begin(&mut m, 1, stage.clone(), hash(b"abcd"))?;
    assert_eq!(
        rx.receive(&mut m, 2, &stage, 0, b"ab", hash(b"ab"))?
            .received,
        2
    );
    assert_eq!(rx.resume(&mut m, 3, &stage)?.received, 2);
    assert_eq!(
        rx.receive(&mut m, 4, &stage, 0, b"ab", hash(b"ab"))?
            .received,
        2
    );
    assert_eq!(
        rx.receive(&mut m, 5, &stage, 0, b"xx", hash(b"xx")),
        Err(Error::Conflict)
    );
    assert_eq!(
        rx.receive(&mut m, 6, &stage, 3, b"d", hash(b"d")),
        Err(Error::Stale)
    );
    assert!(
        rx.receive(&mut m, 7, &stage, 2, b"cd", hash(b"cd"))?
            .complete
    );
    assert_eq!(rx.finish(&mut m, 8, &stage)?, b"abcd");
    assert_eq!(m.missing(&stage)?.len(), 1); // Not a CAS receipt.
    Ok(())
}
#[test]
fn corrupt_blob_resets_and_expiry_blocks() -> Result<(), Error> {
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"ab")])?, None, true, 10)?;
    let mut rx = Receiver::begin(&mut m, 1, stage.clone(), hash(b"ab"))?;
    assert_eq!(
        rx.receive(&mut m, 2, &stage, 0, b"xx", hash(b"ab")),
        Err(Error::Evidence)
    );
    assert_eq!(
        rx.receive(&mut m, 3, &stage, 0, b"xx", hash(b"xx")),
        Err(Error::Evidence)
    );
    assert_eq!(rx.resume(&mut m, 4, &stage)?.received, 0);
    assert!(
        rx.receive(&mut m, 5, &stage, 0, b"ab", hash(b"ab"))?
            .complete
    );
    assert_eq!(rx.finish(&mut m, 10, &stage), Err(Error::State));
    Ok(())
}
#[test]
fn stage_scope_and_empty_blob() -> Result<(), Error> {
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"")])?, None, true, 100)?;
    assert!(matches!(
        Receiver::begin(&mut m, 1, stage.clone(), hash(b"other")),
        Err(Error::Scope)
    ));
    let rx = Receiver::begin(&mut m, 2, stage.clone(), hash(b""))?;
    let mut wrong = stage.clone();
    wrong.id += 1;
    assert_eq!(rx.resume(&mut m, 3, &wrong), Err(Error::Scope));
    assert!(rx.resume(&mut m, 4, &stage)?.complete);
    assert!(rx.finish(&mut m, 5, &stage)?.is_empty());
    Ok(())
}
#[test]
fn incomplete_and_revoked_stage_cannot_finish() -> Result<(), Error> {
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"ab")])?, None, true, 100)?;
    let rx = Receiver::begin(&mut m, 1, stage.clone(), hash(b"ab"))?;
    assert_eq!(rx.finish(&mut m, 2, &stage), Err(Error::State));
    let rx = Receiver::begin(&mut m, 3, stage.clone(), hash(b"ab"))?;
    m.revoke();
    assert_eq!(rx.resume(&mut m, 4, &stage), Err(Error::State));
    Ok(())
}
#[test]
fn disjoint_patch_preserves_local_changes() -> Result<(), Error> {
    let base = rev(None, vec![file("a", b"a"), file("b", b"b")])?;
    let local = rev(Some(&base), vec![file("a", b"local"), file("b", b"b")])?;
    let remote = rev(Some(&base), vec![file("a", b"a"), file("b", b"remote")])?;
    let patch = Delta::between(&base, &remote)?;
    let expected = Manifest::new(
        vec!["root".into()],
        vec![file("a", b"local"), file("b", b"remote")],
        true,
    )?;
    assert_eq!(
        patch::plan(&base, &local, &remote, &patch)?,
        Plan::Ready(expected)
    );
    Ok(())
}
#[test]
fn delete_edit_conflict_and_identical_changes() -> Result<(), Error> {
    let base = rev(None, vec![file("a", b"a")])?;
    let local = rev(Some(&base), vec![file("a", b"local")])?;
    let remote = rev(Some(&base), vec![])?;
    let patch = Delta::between(&base, &remote)?;
    match patch::plan(&base, &local, &remote, &patch)? {
        Plan::Conflicts(items) => {
            assert_eq!(items.len(), 1);
            assert!(items[0].remote.is_none());
            assert_eq!(items[0].current, Some(file("a", b"local")));
        }
        Plan::Ready(_) => panic!("must not overwrite local edits"),
    }
    assert_eq!(
        patch::plan(&base, &remote, &remote, &patch)?,
        Plan::Ready(remote.manifest().clone())
    );
    Ok(())
}
#[test]
fn structural_collision_and_tampered_delta_are_rejected() -> Result<(), Error> {
    let base = rev(None, vec![])?;
    let local = rev(Some(&base), vec![file("a", b"local")])?;
    let remote = rev(Some(&base), vec![file("a/b", b"remote")])?;
    let mut patch = Delta::between(&base, &remote)?;
    assert_eq!(
        patch::plan(&base, &local, &remote, &patch),
        Err(Error::Path)
    );
    patch.changes.clear();
    assert_eq!(
        patch::plan(&base, &local, &remote, &patch),
        Err(Error::Conflict)
    );
    Ok(())
}

struct Sink {
    hit: bool,
    fail: bool,
    calls: usize,
}
impl ai_workspace::sync::transfer::ingress::BlobSink for Sink {
    fn lookup_and_pin(
        &mut self,
        _: &ai_workspace::sync::Stage,
        _: Hash,
        _: u64,
    ) -> Result<Option<ai_workspace::sync::transfer::ingress::Stored>, Error> {
        self.calls += 1;
        if self.fail {
            return Err(Error::Evidence);
        }
        Ok(self
            .hit
            .then_some(ai_workspace::sync::transfer::ingress::Stored {
                evidence: [9; 32],
                durable_and_pinned: true,
            }))
    }
    fn store_and_pin(
        &mut self,
        _: &ai_workspace::sync::Stage,
        _: Hash,
        bytes: &[u8],
    ) -> Result<ai_workspace::sync::transfer::ingress::Stored, Error> {
        self.calls += 1;
        assert_eq!(bytes, b"abcd");
        Ok(ai_workspace::sync::transfer::ingress::Stored {
            evidence: [10; 32],
            durable_and_pinned: !self.fail,
        })
    }
}
#[test]
fn ingress_reuses_scoped_hit_or_accepts_verified_bytes() -> Result<(), Error> {
    use ai_workspace::sync::transfer::ingress;
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"abcd")])?, None, true, 100)?;
    let mut sink = Sink {
        hit: false,
        fail: false,
        calls: 0,
    };
    assert_eq!(ingress::reuse(&mut m, 1, &stage, &mut sink)?, 0);
    let mut rx = Receiver::begin(&mut m, 2, stage.clone(), hash(b"abcd"))?;
    rx.receive(&mut m, 3, &stage, 0, b"abcd", hash(b"abcd"))?;
    ingress::accept(&mut m, 4, &stage, rx, &mut sink)?;
    assert!(m.missing(&stage)?.is_empty());
    assert_eq!(sink.calls, 2);
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"abcd")])?, None, true, 100)?;
    sink.hit = true;
    assert_eq!(ingress::reuse(&mut m, 1, &stage, &mut sink)?, 1);
    assert!(m.missing(&stage)?.is_empty());
    Ok(())
}
#[test]
fn ingress_reconciles_uncertain_cas_effects() -> Result<(), Error> {
    use ai_workspace::sync::transfer::ingress;
    let mut m = mirror()?;
    let stage = m.stage(0, rev(None, vec![file("a", b"abcd")])?, None, true, 100)?;
    let mut sink = Sink {
        hit: false,
        fail: true,
        calls: 0,
    };
    let mut rx = Receiver::begin(&mut m, 1, stage.clone(), hash(b"abcd"))?;
    rx.receive(&mut m, 2, &stage, 0, b"abcd", hash(b"abcd"))?;
    assert_eq!(
        ingress::accept(&mut m, 3, &stage, rx, &mut sink),
        Err(Error::Evidence)
    );
    assert_eq!(m.uncertain_stage(), Some(&stage));
    Ok(())
}
