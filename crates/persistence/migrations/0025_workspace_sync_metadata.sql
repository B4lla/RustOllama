-- F04/F08/F19c: logical roots and immutable sync/patch metadata.
-- No filesystem handles, paths, credentials, transfer or patch application.
CREATE TABLE project_root_revision (
 owner_id TEXT NOT NULL, project_id TEXT NOT NULL, root_id TEXT NOT NULL CHECK(length(root_id) BETWEEN 1 AND 128 AND root_id NOT GLOB '*[^a-zA-Z0-9_-]*'), revision_no INTEGER NOT NULL CHECK(revision_no>0),
 root_identity_hash BLOB NOT NULL CHECK(length(root_identity_hash)=32), policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32), review_ref TEXT NOT NULL CHECK(length(review_ref) BETWEEN 1 AND 128 AND review_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0), retired INTEGER NOT NULL CHECK(retired IN (0,1)),
 PRIMARY KEY(owner_id,project_id,root_id,revision_no),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;
CREATE TABLE workspace_delta (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, delta_id TEXT NOT NULL CHECK(length(delta_id) BETWEEN 1 AND 128 AND delta_id NOT GLOB '*[^a-zA-Z0-9_-]*'), base_revision TEXT NOT NULL, target_revision TEXT NOT NULL,
 scope_kind INTEGER NOT NULL DEFAULT 1 CHECK(scope_kind=1), namespace TEXT NOT NULL DEFAULT 'revision' CHECK(namespace='revision'),
 manifest_ref TEXT NOT NULL, manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,workspace_id,delta_id), UNIQUE(owner_id,workspace_id,base_revision,target_revision),
 FOREIGN KEY(owner_id,workspace_id,base_revision) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,workspace_id,target_revision) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,scope_kind,workspace_id,namespace,manifest_ref,manifest_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash),
 CHECK(base_revision<>target_revision)
) STRICT;
CREATE TABLE workspace_snapshot_lease (
 owner_id TEXT NOT NULL, snapshot_id TEXT NOT NULL CHECK(length(snapshot_id) BETWEEN 1 AND 128 AND snapshot_id NOT GLOB '*[^a-zA-Z0-9_-]*'), workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL,
 node_id TEXT NOT NULL, epoch INTEGER NOT NULL, work_ref TEXT NOT NULL CHECK(length(work_ref) BETWEEN 1 AND 128 AND work_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32),
 bytes INTEGER NOT NULL CHECK(bytes>=0), acquired_ms INTEGER NOT NULL CHECK(acquired_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(expires_ms>acquired_ms), released_ms INTEGER CHECK(released_ms>=acquired_ms), release_evidence BLOB CHECK(length(release_evidence)=32),
 PRIMARY KEY(owner_id,snapshot_id), UNIQUE(owner_id,snapshot_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,workspace_id,revision_id) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,node_id,epoch) REFERENCES node_identity_epoch(owner_id,node_id,epoch),
 CHECK((released_ms IS NULL)=(release_evidence IS NULL))
) STRICT;
CREATE INDEX workspace_snapshot_held ON workspace_snapshot_lease(owner_id,workspace_id,revision_id) WHERE released_ms IS NULL;
CREATE TABLE workspace_transfer_receipt (
 owner_id TEXT NOT NULL, snapshot_id TEXT NOT NULL, receipt_id TEXT NOT NULL CHECK(length(receipt_id) BETWEEN 1 AND 128 AND receipt_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32), bytes_received INTEGER NOT NULL CHECK(bytes_received>=0),
 status TEXT NOT NULL CHECK(status IN ('verified','failed','unknown')), evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,snapshot_id), UNIQUE(owner_id,receipt_id),
 FOREIGN KEY(owner_id,snapshot_id) REFERENCES workspace_snapshot_lease(owner_id,snapshot_id)
) STRICT;
CREATE TABLE patch_bundle (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, patch_id TEXT NOT NULL CHECK(length(patch_id) BETWEEN 1 AND 128 AND patch_id NOT GLOB '*[^a-zA-Z0-9_-]*'), snapshot_id TEXT NOT NULL, base_revision TEXT NOT NULL,
 scope_kind INTEGER NOT NULL DEFAULT 1 CHECK(scope_kind=1), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 patch_ref TEXT NOT NULL, patch_hash BLOB NOT NULL CHECK(length(patch_hash)=32), precondition_hash BLOB NOT NULL CHECK(length(precondition_hash)=32), postcondition_hash BLOB NOT NULL CHECK(length(postcondition_hash)=32), evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,workspace_id,patch_id),
 FOREIGN KEY(owner_id,snapshot_id,workspace_id,base_revision) REFERENCES workspace_snapshot_lease(owner_id,snapshot_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,scope_kind,workspace_id,namespace,patch_ref,patch_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE patch_review (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, patch_id TEXT NOT NULL, review_id TEXT NOT NULL CHECK(length(review_id) BETWEEN 1 AND 128 AND review_id NOT GLOB '*[^a-zA-Z0-9_-]*'), actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 decision TEXT NOT NULL CHECK(decision IN ('accepted','rejected')), review_hash BLOB NOT NULL CHECK(length(review_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,workspace_id,patch_id), UNIQUE(owner_id,review_id),
 FOREIGN KEY(owner_id,workspace_id,patch_id) REFERENCES patch_bundle(owner_id,workspace_id,patch_id)
) STRICT;
-- At most one durable apply intent per bundle. Accepted review is not approval
-- of an external effect: an independently bound tool call must have dispatch intent.
CREATE TABLE patch_apply_intent (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, patch_id TEXT NOT NULL, call_id TEXT NOT NULL,
 idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'), expected_revision TEXT NOT NULL, recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,workspace_id,patch_id), UNIQUE(owner_id,call_id), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,workspace_id,patch_id) REFERENCES patch_review(owner_id,workspace_id,patch_id),
 FOREIGN KEY(owner_id,workspace_id,expected_revision) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,call_id) REFERENCES tool_call_intent(owner_id,call_id)
) STRICT;
CREATE TABLE patch_apply_receipt (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, patch_id TEXT NOT NULL,
 status TEXT NOT NULL CHECK(status IN ('applied','conflict','failed')), result_revision TEXT,
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,workspace_id,patch_id),
 FOREIGN KEY(owner_id,workspace_id,patch_id) REFERENCES patch_apply_intent(owner_id,workspace_id,patch_id),
 FOREIGN KEY(owner_id,workspace_id,result_revision) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 CHECK((status='applied')=(result_revision IS NOT NULL))
) STRICT;
CREATE TRIGGER project_root_birth BEFORE INSERT ON project_root_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM project_root_revision WHERE owner_id=NEW.owner_id AND project_id=NEW.project_id AND root_id=NEW.root_id),0)+1
 OR (NEW.revision_no=1 AND NEW.retired=1)
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=2 AND s.id=NEW.project_id AND (s.live=1 OR NEW.retired=1))
 OR EXISTS(SELECT 1 FROM project_root_revision p WHERE p.owner_id=NEW.owner_id AND p.project_id=NEW.project_id AND p.root_id=NEW.root_id AND p.revision_no=NEW.revision_no-1 AND (p.retired=1 OR p.recorded_ms>NEW.recorded_ms OR p.root_identity_hash<>NEW.root_identity_hash))
BEGIN SELECT RAISE(ABORT,'root revision unavailable'); END;
CREATE TRIGGER workspace_delta_birth BEFORE INSERT ON workspace_delta
WHEN EXISTS(SELECT 1 FROM workspace_delta WHERE owner_id=NEW.owner_id AND workspace_id=NEW.workspace_id AND base_revision=NEW.base_revision AND target_revision=NEW.target_revision)
 OR NOT EXISTS(SELECT 1 FROM workspace_revision b JOIN workspace_revision t USING(owner_id,workspace_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=1 AND s.id=b.workspace_id
 JOIN cas_ref c ON c.owner_id=b.owner_id AND c.scope_kind=1 AND c.scope_id=b.workspace_id AND c.namespace='revision' AND c.object_id=NEW.manifest_ref AND c.blob_hash=NEW.manifest_hash
 WHERE b.owner_id=NEW.owner_id AND b.workspace_id=NEW.workspace_id AND b.revision_id=NEW.base_revision AND t.revision_id=NEW.target_revision AND t.epoch=b.epoch AND t.seq>b.seq AND t.created_ms<=NEW.created_ms AND c.created_ms<=NEW.created_ms AND s.live=1)
BEGIN SELECT RAISE(ABORT,'delta unavailable'); END;
CREATE TRIGGER workspace_snapshot_birth BEFORE INSERT ON workspace_snapshot_lease
WHEN NEW.released_ms IS NOT NULL OR EXISTS(SELECT 1 FROM workspace_snapshot_lease WHERE owner_id=NEW.owner_id AND snapshot_id=NEW.snapshot_id)
 OR NOT EXISTS(SELECT 1 FROM workspace_revision r JOIN owner_preference_scope s ON s.owner_id=r.owner_id AND s.kind=1 AND s.id=r.workspace_id
 JOIN node_identity_epoch n ON n.owner_id=r.owner_id WHERE r.owner_id=NEW.owner_id AND r.workspace_id=NEW.workspace_id AND r.revision_id=NEW.revision_id AND r.created_ms<=NEW.acquired_ms AND s.live=1
 AND n.node_id=NEW.node_id AND n.epoch=NEW.epoch AND n.revoked_ms IS NULL AND n.paired_ms<=NEW.acquired_ms AND NEW.expires_ms<=n.expires_ms)
BEGIN SELECT RAISE(ABORT,'snapshot lease unavailable'); END;
CREATE TRIGGER workspace_snapshot_release BEFORE UPDATE ON workspace_snapshot_lease
WHEN OLD.released_ms IS NOT NULL OR NEW.released_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.snapshot_id<>OLD.snapshot_id OR NEW.workspace_id<>OLD.workspace_id OR NEW.revision_id<>OLD.revision_id OR NEW.node_id<>OLD.node_id OR NEW.epoch<>OLD.epoch OR NEW.work_ref<>OLD.work_ref OR NEW.policy_hash<>OLD.policy_hash OR NEW.bytes<>OLD.bytes OR NEW.acquired_ms<>OLD.acquired_ms OR NEW.expires_ms<>OLD.expires_ms
 OR EXISTS(SELECT 1 FROM workspace_transfer_receipt r WHERE r.owner_id=OLD.owner_id AND r.snapshot_id=OLD.snapshot_id AND r.recorded_ms>NEW.released_ms)
 OR EXISTS(SELECT 1 FROM patch_bundle p WHERE p.owner_id=OLD.owner_id AND p.snapshot_id=OLD.snapshot_id AND p.created_ms>NEW.released_ms)
BEGIN SELECT RAISE(ABORT,'snapshot release only'); END;
CREATE TRIGGER workspace_snapshot_no_delete BEFORE DELETE ON workspace_snapshot_lease BEGIN SELECT RAISE(ABORT,'snapshot lease retained'); END;
CREATE TRIGGER workspace_transfer_birth BEFORE INSERT ON workspace_transfer_receipt
WHEN EXISTS(SELECT 1 FROM workspace_transfer_receipt WHERE owner_id=NEW.owner_id AND receipt_id=NEW.receipt_id)
 OR NOT EXISTS(SELECT 1 FROM workspace_snapshot_lease l JOIN workspace_revision w USING(owner_id,workspace_id,revision_id)
 JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
 WHERE l.owner_id=NEW.owner_id AND l.snapshot_id=NEW.snapshot_id AND l.released_ms IS NULL AND l.acquired_ms<=NEW.recorded_ms AND NEW.bytes_received<=l.bytes
 AND (NEW.status<>'verified' OR (NEW.manifest_hash=w.manifest_hash AND NEW.recorded_ms<l.expires_ms AND n.revoked_ms IS NULL)))
BEGIN SELECT RAISE(ABORT,'transfer receipt unavailable'); END;
CREATE TRIGGER patch_bundle_birth BEFORE INSERT ON patch_bundle
WHEN NOT EXISTS(SELECT 1 FROM workspace_snapshot_lease l JOIN workspace_transfer_receipt r USING(owner_id,snapshot_id)
 JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
 JOIN cas_ref c ON c.owner_id=l.owner_id AND c.scope_kind=1 AND c.scope_id=l.workspace_id AND c.namespace='artifact' AND c.object_id=NEW.patch_ref AND c.blob_hash=NEW.patch_hash
 WHERE l.owner_id=NEW.owner_id AND l.snapshot_id=NEW.snapshot_id AND l.workspace_id=NEW.workspace_id AND l.revision_id=NEW.base_revision AND r.status='verified' AND r.recorded_ms<=NEW.created_ms AND c.created_ms<=NEW.created_ms AND l.released_ms IS NULL AND NEW.created_ms<l.expires_ms AND n.revoked_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'patch bundle unavailable'); END;
CREATE TRIGGER patch_review_birth BEFORE INSERT ON patch_review
WHEN EXISTS(SELECT 1 FROM patch_review WHERE owner_id=NEW.owner_id AND review_id=NEW.review_id)
 OR NOT EXISTS(SELECT 1 FROM patch_bundle p WHERE p.owner_id=NEW.owner_id AND p.workspace_id=NEW.workspace_id AND p.patch_id=NEW.patch_id AND p.created_ms<=NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'patch review unavailable'); END;
CREATE TRIGGER patch_apply_birth BEFORE INSERT ON patch_apply_intent
WHEN EXISTS(SELECT 1 FROM patch_apply_intent WHERE owner_id=NEW.owner_id AND (call_id=NEW.call_id OR idempotency_key=NEW.idempotency_key))
 OR NOT EXISTS(SELECT 1 FROM patch_bundle p JOIN patch_review v USING(owner_id,workspace_id,patch_id)
 JOIN workspace_revision w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id AND w.revision_id=p.base_revision
 JOIN tool_call_intent i ON i.owner_id=p.owner_id AND i.call_id=NEW.call_id
 JOIN tool_call_event e ON e.owner_id=i.owner_id AND e.call_id=i.call_id AND e.state='dispatch_intent'
 JOIN tool_call_status z ON z.owner_id=i.owner_id AND z.call_id=i.call_id AND z.state='dispatch_intent'
 JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=3 AND s.id=i.session_id
 WHERE p.owner_id=NEW.owner_id AND p.workspace_id=NEW.workspace_id AND p.patch_id=NEW.patch_id AND v.decision='accepted' AND v.recorded_ms<=NEW.recorded_ms AND s.live=1 AND s.workspace_id=p.workspace_id
 AND p.base_revision=NEW.expected_revision AND i.action='write' AND i.args_hash=p.patch_hash AND i.target_hash=p.precondition_hash AND i.workspace_revision_hash=w.manifest_hash
 AND e.recorded_ms<=NEW.recorded_ms AND NEW.recorded_ms<i.deadline_ms AND NOT EXISTS(SELECT 1 FROM workspace_revision x WHERE x.owner_id=w.owner_id AND x.workspace_id=w.workspace_id AND (x.epoch>w.epoch OR (x.epoch=w.epoch AND x.seq>w.seq))))
BEGIN SELECT RAISE(ABORT,'patch apply intent unavailable'); END;
CREATE TRIGGER patch_apply_receipt_birth BEFORE INSERT ON patch_apply_receipt
WHEN NOT EXISTS(SELECT 1 FROM patch_apply_intent i JOIN tool_call_status s ON s.owner_id=i.owner_id AND s.call_id=i.call_id
 WHERE i.owner_id=NEW.owner_id AND i.workspace_id=NEW.workspace_id AND i.patch_id=NEW.patch_id AND i.recorded_ms<=NEW.recorded_ms
 AND ((NEW.status='applied' AND s.state='succeeded' AND EXISTS(SELECT 1 FROM workspace_revision r WHERE r.owner_id=i.owner_id AND r.workspace_id=i.workspace_id AND r.revision_id=NEW.result_revision AND r.parent_id=i.expected_revision AND r.created_ms>=i.recorded_ms AND r.created_ms<=NEW.recorded_ms))
 OR (NEW.status<>'applied' AND s.state IN ('failed','cancelled'))))
BEGIN SELECT RAISE(ABORT,'patch apply receipt unavailable'); END;
CREATE TRIGGER project_root_revision_duplicate BEFORE INSERT ON project_root_revision WHEN EXISTS(SELECT 1 FROM project_root_revision t WHERE t.owner_id=NEW.owner_id AND t.project_id=NEW.project_id AND t.root_id=NEW.root_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER project_root_revision_no_update BEFORE UPDATE ON project_root_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER project_root_revision_no_delete BEFORE DELETE ON project_root_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER workspace_delta_duplicate BEFORE INSERT ON workspace_delta WHEN EXISTS(SELECT 1 FROM workspace_delta t WHERE t.owner_id=NEW.owner_id AND t.workspace_id=NEW.workspace_id AND t.delta_id=NEW.delta_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER workspace_delta_no_update BEFORE UPDATE ON workspace_delta BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER workspace_delta_no_delete BEFORE DELETE ON workspace_delta BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER workspace_transfer_receipt_duplicate BEFORE INSERT ON workspace_transfer_receipt WHEN EXISTS(SELECT 1 FROM workspace_transfer_receipt t WHERE t.owner_id=NEW.owner_id AND t.snapshot_id=NEW.snapshot_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER workspace_transfer_receipt_no_update BEFORE UPDATE ON workspace_transfer_receipt BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER workspace_transfer_receipt_no_delete BEFORE DELETE ON workspace_transfer_receipt BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER patch_bundle_duplicate BEFORE INSERT ON patch_bundle WHEN EXISTS(SELECT 1 FROM patch_bundle t WHERE t.owner_id=NEW.owner_id AND t.workspace_id=NEW.workspace_id AND t.patch_id=NEW.patch_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER patch_bundle_no_update BEFORE UPDATE ON patch_bundle BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER patch_bundle_no_delete BEFORE DELETE ON patch_bundle BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER patch_review_duplicate BEFORE INSERT ON patch_review WHEN EXISTS(SELECT 1 FROM patch_review t WHERE t.owner_id=NEW.owner_id AND t.workspace_id=NEW.workspace_id AND t.patch_id=NEW.patch_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER patch_review_no_update BEFORE UPDATE ON patch_review BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER patch_review_no_delete BEFORE DELETE ON patch_review BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER patch_apply_intent_duplicate BEFORE INSERT ON patch_apply_intent WHEN EXISTS(SELECT 1 FROM patch_apply_intent t WHERE t.owner_id=NEW.owner_id AND t.workspace_id=NEW.workspace_id AND t.patch_id=NEW.patch_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER patch_apply_intent_no_update BEFORE UPDATE ON patch_apply_intent BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER patch_apply_intent_no_delete BEFORE DELETE ON patch_apply_intent BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER patch_apply_receipt_duplicate BEFORE INSERT ON patch_apply_receipt WHEN EXISTS(SELECT 1 FROM patch_apply_receipt t WHERE t.owner_id=NEW.owner_id AND t.workspace_id=NEW.workspace_id AND t.patch_id=NEW.patch_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER patch_apply_receipt_no_update BEFORE UPDATE ON patch_apply_receipt BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER patch_apply_receipt_no_delete BEFORE DELETE ON patch_apply_receipt BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER node_snapshot_revoke_time BEFORE UPDATE OF revoked_ms ON node_identity_epoch
WHEN NEW.revoked_ms IS NOT NULL AND (EXISTS(SELECT 1 FROM workspace_snapshot_lease l WHERE l.owner_id=OLD.owner_id AND l.node_id=OLD.node_id AND l.epoch=OLD.epoch AND l.acquired_ms>NEW.revoked_ms)
 OR EXISTS(SELECT 1 FROM workspace_snapshot_lease l JOIN workspace_transfer_receipt r USING(owner_id,snapshot_id) WHERE l.owner_id=OLD.owner_id AND l.node_id=OLD.node_id AND l.epoch=OLD.epoch AND r.status='verified' AND r.recorded_ms>NEW.revoked_ms)
 OR EXISTS(SELECT 1 FROM workspace_snapshot_lease l JOIN patch_bundle p USING(owner_id,snapshot_id) WHERE l.owner_id=OLD.owner_id AND l.node_id=OLD.node_id AND l.epoch=OLD.epoch AND p.created_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'revocation predates snapshot evidence'); END;
