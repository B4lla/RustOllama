-- F12a/F19e: durable reviewed identity and exact workspace authority journal.
-- No private keys, pairing codes, provider secrets, TLS verification or dispatch.
CREATE TABLE node_pairing_challenge (
 owner_id TEXT NOT NULL, challenge_id TEXT NOT NULL CHECK(length(challenge_id) BETWEEN 1 AND 128 AND challenge_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 node_id TEXT NOT NULL CHECK(length(node_id) BETWEEN 1 AND 128 AND node_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 expected_epoch INTEGER NOT NULL CHECK(expected_epoch>=0), spki_hash BLOB NOT NULL CHECK(length(spki_hash)=32),
 challenge_hash BLOB NOT NULL CHECK(length(challenge_hash)=32), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(expires_ms>created_ms AND expires_ms-created_ms<=300000),
 PRIMARY KEY(owner_id,challenge_id), UNIQUE(owner_id,challenge_hash)
) STRICT;
CREATE TABLE node_pairing_decision (
 owner_id TEXT NOT NULL, challenge_id TEXT NOT NULL, node_id TEXT NOT NULL, epoch INTEGER,
 outcome TEXT NOT NULL CHECK(outcome IN ('confirmed','rejected','cancelled','expired')),
 actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,challenge_id), UNIQUE(owner_id,node_id,epoch),
 FOREIGN KEY(owner_id,challenge_id) REFERENCES node_pairing_challenge(owner_id,challenge_id),
 FOREIGN KEY(owner_id,node_id,epoch) REFERENCES node_identity_epoch(owner_id,node_id,epoch),
 CHECK((outcome='confirmed')=(epoch IS NOT NULL))
) STRICT;
CREATE TRIGGER node_pairing_challenge_birth BEFORE INSERT ON node_pairing_challenge
WHEN NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=NEW.owner_id)
 OR NEW.expected_epoch<>coalesce((SELECT max(n.epoch) FROM node_identity_epoch n WHERE n.owner_id=NEW.owner_id AND n.node_id=NEW.node_id),0)
 OR EXISTS(SELECT 1 FROM node_identity_epoch n WHERE n.owner_id=NEW.owner_id AND (n.spki_hash=NEW.spki_hash OR (n.node_id=NEW.node_id AND (n.revoked_ms IS NULL OR n.revoked_ms>NEW.created_ms))))
 OR EXISTS(SELECT 1 FROM node_pairing_challenge c LEFT JOIN node_pairing_decision d USING(owner_id,challenge_id) WHERE c.owner_id=NEW.owner_id AND (c.created_ms>NEW.created_ms OR d.recorded_ms>NEW.created_ms OR (d.challenge_id IS NULL AND c.expires_ms>NEW.created_ms AND (c.node_id=NEW.node_id OR c.spki_hash=NEW.spki_hash))))
 OR (SELECT count(*) FROM node_pairing_challenge c LEFT JOIN node_pairing_decision d USING(owner_id,challenge_id) WHERE c.owner_id=NEW.owner_id AND d.challenge_id IS NULL AND c.expires_ms>NEW.created_ms)>=8
 OR (SELECT count(*) FROM node_pairing_challenge c WHERE c.owner_id=NEW.owner_id AND c.created_ms>NEW.created_ms-3600000)>=32
 OR (SELECT count(*) FROM node_pairing_challenge c WHERE c.owner_id=NEW.owner_id AND c.node_id=NEW.node_id AND c.created_ms>NEW.created_ms-3600000)>=4
BEGIN SELECT RAISE(ABORT,'pairing challenge unavailable'); END;
CREATE TRIGGER node_pairing_decision_birth BEFORE INSERT ON node_pairing_decision
WHEN NOT EXISTS(SELECT 1 FROM node_pairing_challenge c WHERE c.owner_id=NEW.owner_id AND c.challenge_id=NEW.challenge_id AND c.node_id=NEW.node_id
 AND c.created_ms<=NEW.recorded_ms
 AND ((NEW.outcome='expired' AND NEW.recorded_ms>=c.expires_ms) OR (NEW.outcome IN ('confirmed','rejected') AND NEW.recorded_ms<c.expires_ms) OR NEW.outcome='cancelled')
 AND (NEW.outcome<>'confirmed' OR EXISTS(SELECT 1 FROM node_identity_epoch n WHERE n.owner_id=c.owner_id AND n.node_id=c.node_id AND n.epoch=NEW.epoch AND n.epoch=c.expected_epoch+1 AND n.spki_hash=c.spki_hash AND n.review_ref=NEW.actor_ref AND n.paired_ms=NEW.recorded_ms AND n.revoked_ms IS NULL)))
 OR EXISTS(SELECT 1 FROM node_pairing_challenge c WHERE c.owner_id=NEW.owner_id AND c.created_ms>NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM node_pairing_decision d WHERE d.owner_id=NEW.owner_id AND d.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'pairing decision unavailable'); END;

CREATE TABLE remote_workspace_grant (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL CHECK(length(grant_id) BETWEEN 1 AND 128 AND grant_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 project_id TEXT NOT NULL, snapshot_id TEXT NOT NULL, node_id TEXT NOT NULL, epoch INTEGER NOT NULL,
 direction TEXT NOT NULL CHECK(direction IN ('export','stage')),
 channel_hash BLOB NOT NULL CHECK(length(channel_hash)=32), plan_hash BLOB NOT NULL CHECK(length(plan_hash)=32),
 manifest_bytes INTEGER NOT NULL CHECK(manifest_bytes BETWEEN 1 AND 4194304),
 approval_hash BLOB NOT NULL CHECK(length(approval_hash)=32), actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 grant_hash BLOB NOT NULL CHECK(length(grant_hash)=32), max_calls INTEGER NOT NULL CHECK(max_calls BETWEEN 1 AND 65536), max_bytes INTEGER NOT NULL CHECK(max_bytes>0),
 issued_ms INTEGER NOT NULL CHECK(issued_ms>=0), expires_ms INTEGER NOT NULL CHECK(expires_ms>issued_ms AND expires_ms-issued_ms<=300000),
 PRIMARY KEY(owner_id,grant_id), UNIQUE(owner_id,channel_hash), UNIQUE(owner_id,grant_hash),
 FOREIGN KEY(owner_id,snapshot_id) REFERENCES workspace_receive_plan(owner_id,snapshot_id),
 FOREIGN KEY(owner_id,node_id,epoch) REFERENCES node_pairing_decision(owner_id,node_id,epoch),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;
CREATE TABLE remote_workspace_grant_revoke (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL, evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,grant_id), FOREIGN KEY(owner_id,grant_id) REFERENCES remote_workspace_grant(owner_id,grant_id)
) STRICT;
CREATE TABLE remote_workspace_claim (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL, sequence INTEGER NOT NULL CHECK(sequence>0),
 ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 0 AND 4096), chunk_no INTEGER NOT NULL CHECK(chunk_no BETWEEN 0 AND 65535),
 chunk_hash BLOB NOT NULL CHECK(length(chunk_hash)=32), bytes INTEGER NOT NULL CHECK(bytes>0), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,grant_id,sequence), UNIQUE(owner_id,grant_id,ordinal,chunk_no),
 FOREIGN KEY(owner_id,grant_id) REFERENCES remote_workspace_grant(owner_id,grant_id)
) STRICT;
CREATE TABLE remote_workspace_claim_end (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL, sequence INTEGER NOT NULL,
 outcome TEXT NOT NULL CHECK(outcome IN ('completed','failed')), evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,grant_id,sequence), FOREIGN KEY(owner_id,grant_id,sequence) REFERENCES remote_workspace_claim(owner_id,grant_id,sequence)
) STRICT;
-- Structural liveness only; callers still supply local time and identity.
CREATE VIEW remote_workspace_grant_live AS
SELECT g.* FROM remote_workspace_grant g JOIN workspace_receive_plan p USING(owner_id,snapshot_id,project_id)
 JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id,workspace_id,revision_id)
 JOIN node_identity_epoch n ON n.owner_id=g.owner_id AND n.node_id=g.node_id AND n.epoch=g.epoch
 JOIN owner_project op ON op.owner_id=p.owner_id AND op.project_id=p.project_id AND op.workspace_id=p.workspace_id
 JOIN owner_workspace ow ON ow.owner_id=op.owner_id AND ow.workspace_id=op.workspace_id
 JOIN project_root_revision r ON r.owner_id=p.owner_id AND r.project_id=p.project_id AND r.root_id=p.root_id AND r.revision_no=p.root_revision
 WHERE g.node_id=s.node_id AND g.epoch=s.epoch AND g.plan_hash=p.plan_hash AND s.released_ms IS NULL AND n.revoked_ms IS NULL
 AND op.retired=0 AND ow.retired=0 AND r.retired=0 AND r.revision_no=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=r.owner_id AND x.project_id=r.project_id AND x.root_id=r.root_id)
 AND NOT EXISTS(SELECT 1 FROM workspace_receive_end e WHERE e.owner_id=g.owner_id AND e.snapshot_id=g.snapshot_id)
 AND NOT EXISTS(SELECT 1 FROM remote_workspace_grant_revoke x WHERE x.owner_id=g.owner_id AND x.grant_id=g.grant_id);
CREATE TRIGGER remote_workspace_grant_birth BEFORE INSERT ON remote_workspace_grant
WHEN NOT EXISTS(SELECT 1 FROM workspace_receive_plan p JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id,workspace_id,revision_id)
 JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch
 JOIN node_pairing_decision d ON d.owner_id=n.owner_id AND d.node_id=n.node_id AND d.epoch=n.epoch AND d.outcome='confirmed'
 JOIN owner_project op ON op.owner_id=p.owner_id AND op.project_id=p.project_id AND op.workspace_id=p.workspace_id AND op.retired=0
 JOIN owner_workspace ow ON ow.owner_id=op.owner_id AND ow.workspace_id=op.workspace_id AND ow.retired=0
 JOIN project_root_revision r ON r.owner_id=p.owner_id AND r.project_id=p.project_id AND r.root_id=p.root_id AND r.revision_no=p.root_revision
 WHERE p.owner_id=NEW.owner_id AND p.snapshot_id=NEW.snapshot_id AND p.project_id=NEW.project_id AND p.plan_hash=NEW.plan_hash AND s.node_id=NEW.node_id AND s.epoch=NEW.epoch
 AND s.released_ms IS NULL AND n.revoked_ms IS NULL AND p.created_ms<=NEW.issued_ms AND d.recorded_ms<=NEW.issued_ms AND NEW.expires_ms<=min(s.expires_ms,n.expires_ms)
 AND r.retired=0 AND r.revision_no=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=r.owner_id AND x.project_id=r.project_id AND x.root_id=r.root_id)
 AND NEW.max_bytes<=p.receive_bytes+CASE WHEN NEW.direction='export' THEN NEW.manifest_bytes ELSE 0 END
 AND NEW.max_calls<=p.chunk_count+CASE WHEN NEW.direction='export' THEN 1+(NEW.manifest_bytes-1)/p.chunk_bytes ELSE 0 END
 AND NOT EXISTS(SELECT 1 FROM workspace_receive_end e WHERE e.owner_id=p.owner_id AND e.snapshot_id=p.snapshot_id))
 OR EXISTS(SELECT 1 FROM remote_workspace_grant g WHERE g.owner_id=NEW.owner_id AND g.snapshot_id=NEW.snapshot_id AND g.direction=NEW.direction
 AND (g.issued_ms>NEW.issued_ms OR (g.expires_ms>NEW.issued_ms AND NOT EXISTS(SELECT 1 FROM remote_workspace_grant_revoke x WHERE x.owner_id=g.owner_id AND x.grant_id=g.grant_id AND x.recorded_ms<=NEW.issued_ms))
 OR EXISTS(SELECT 1 FROM remote_workspace_claim c LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence) WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id AND (e.sequence IS NULL OR e.recorded_ms>NEW.issued_ms))))
BEGIN SELECT RAISE(ABORT,'remote workspace grant unavailable'); END;
CREATE TRIGGER remote_workspace_claim_birth BEFORE INSERT ON remote_workspace_claim
WHEN NOT EXISTS(SELECT 1 FROM remote_workspace_grant_live g JOIN workspace_receive_plan p USING(owner_id,snapshot_id,project_id)
 WHERE g.owner_id=NEW.owner_id AND g.grant_id=NEW.grant_id AND g.issued_ms<=NEW.recorded_ms AND NEW.recorded_ms<g.expires_ms
 AND NEW.sequence<=g.max_calls AND NEW.sequence=coalesce((SELECT max(c.sequence) FROM remote_workspace_claim c WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id),0)+1
 AND NEW.bytes<=g.max_bytes-coalesce((SELECT sum(c.bytes) FROM remote_workspace_claim c WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id),0)
 AND NOT EXISTS(SELECT 1 FROM remote_workspace_claim c LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence) WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id AND (e.sequence IS NULL OR e.recorded_ms>NEW.recorded_ms))
 AND ((NEW.ordinal=0 AND g.direction='export' AND NEW.chunk_no<1+(g.manifest_bytes-1)/p.chunk_bytes AND NEW.bytes=min(p.chunk_bytes,g.manifest_bytes-NEW.chunk_no*p.chunk_bytes))
 OR EXISTS(SELECT 1 FROM workspace_receive_blob b WHERE b.owner_id=p.owner_id AND b.snapshot_id=p.snapshot_id AND b.file_ordinal=NEW.ordinal AND b.reuse=0 AND NEW.chunk_no<b.chunk_count AND NEW.bytes=min(p.chunk_bytes,b.bytes-NEW.chunk_no*p.chunk_bytes))))
BEGIN SELECT RAISE(ABORT,'remote workspace claim unavailable'); END;
CREATE TRIGGER remote_workspace_grant_revoke_birth BEFORE INSERT ON remote_workspace_grant_revoke
WHEN NOT EXISTS(SELECT 1 FROM remote_workspace_grant g WHERE g.owner_id=NEW.owner_id AND g.grant_id=NEW.grant_id AND g.issued_ms<=NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM remote_workspace_claim c WHERE c.owner_id=NEW.owner_id AND c.grant_id=NEW.grant_id AND c.recorded_ms>NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM remote_workspace_claim_end e WHERE e.owner_id=NEW.owner_id AND e.grant_id=NEW.grant_id AND e.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'remote grant revoke unavailable'); END;
CREATE TRIGGER remote_workspace_claim_end_birth BEFORE INSERT ON remote_workspace_claim_end
WHEN NOT EXISTS(SELECT 1 FROM remote_workspace_claim c JOIN remote_workspace_grant g USING(owner_id,grant_id)
 WHERE c.owner_id=NEW.owner_id AND c.grant_id=NEW.grant_id AND c.sequence=NEW.sequence AND c.recorded_ms<=NEW.recorded_ms
 AND (NEW.outcome<>'completed' OR g.direction<>'stage' OR EXISTS(SELECT 1 FROM workspace_receive_chunk x WHERE x.owner_id=g.owner_id AND x.snapshot_id=g.snapshot_id AND x.file_ordinal=c.ordinal AND x.chunk_no=c.chunk_no AND x.chunk_hash=c.chunk_hash AND x.bytes=c.bytes AND x.recorded_ms<=NEW.recorded_ms)))
 OR EXISTS(SELECT 1 FROM remote_workspace_grant_revoke x WHERE x.owner_id=NEW.owner_id AND x.grant_id=NEW.grant_id AND x.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'remote claim end unavailable'); END;
CREATE TRIGGER node_grant_revoke_clock BEFORE UPDATE OF revoked_ms ON node_identity_epoch
WHEN NEW.revoked_ms IS NOT NULL AND EXISTS(SELECT 1 FROM remote_workspace_grant g LEFT JOIN remote_workspace_claim c USING(owner_id,grant_id) WHERE g.owner_id=OLD.owner_id AND g.node_id=OLD.node_id AND g.epoch=OLD.epoch AND (g.issued_ms>NEW.revoked_ms OR c.recorded_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'node revoke predates grant activity'); END;
CREATE TRIGGER node_pairing_challenge_no_update BEFORE UPDATE ON node_pairing_challenge BEGIN SELECT RAISE(ABORT,'authority record immutable'); END;
CREATE TRIGGER node_pairing_challenge_no_delete BEFORE DELETE ON node_pairing_challenge BEGIN SELECT RAISE(ABORT,'authority record retained'); END;
CREATE TRIGGER node_pairing_decision_no_update BEFORE UPDATE ON node_pairing_decision BEGIN SELECT RAISE(ABORT,'authority record immutable'); END;
CREATE TRIGGER node_pairing_decision_no_delete BEFORE DELETE ON node_pairing_decision BEGIN SELECT RAISE(ABORT,'authority record retained'); END;
CREATE TRIGGER remote_workspace_grant_no_update BEFORE UPDATE ON remote_workspace_grant BEGIN SELECT RAISE(ABORT,'authority record immutable'); END;
CREATE TRIGGER remote_workspace_grant_no_delete BEFORE DELETE ON remote_workspace_grant BEGIN SELECT RAISE(ABORT,'authority record retained'); END;
CREATE TRIGGER remote_workspace_grant_revoke_no_update BEFORE UPDATE ON remote_workspace_grant_revoke BEGIN SELECT RAISE(ABORT,'authority record immutable'); END;
CREATE TRIGGER remote_workspace_grant_revoke_no_delete BEFORE DELETE ON remote_workspace_grant_revoke BEGIN SELECT RAISE(ABORT,'authority record retained'); END;
CREATE TRIGGER remote_workspace_claim_no_update BEFORE UPDATE ON remote_workspace_claim BEGIN SELECT RAISE(ABORT,'authority record immutable'); END;
CREATE TRIGGER remote_workspace_claim_no_delete BEFORE DELETE ON remote_workspace_claim BEGIN SELECT RAISE(ABORT,'authority record retained'); END;
CREATE TRIGGER remote_workspace_claim_end_no_update BEFORE UPDATE ON remote_workspace_claim_end BEGIN SELECT RAISE(ABORT,'authority record immutable'); END;
CREATE TRIGGER remote_workspace_claim_end_no_delete BEFORE DELETE ON remote_workspace_claim_end BEGIN SELECT RAISE(ABORT,'authority record retained'); END;
-- Pending claim is unresolved even if its grant expired or was revoked.
CREATE TRIGGER remote_claim_snapshot_release_guard BEFORE UPDATE OF released_ms ON workspace_snapshot_lease
WHEN NEW.released_ms IS NOT NULL AND EXISTS(SELECT 1 FROM remote_workspace_grant g LEFT JOIN remote_workspace_claim c USING(owner_id,grant_id)
 LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence)
 WHERE g.owner_id=OLD.owner_id AND g.snapshot_id=OLD.snapshot_id AND (g.issued_ms>NEW.released_ms
 OR (c.sequence IS NOT NULL AND (e.sequence IS NULL OR e.recorded_ms>NEW.released_ms))))
BEGIN SELECT RAISE(ABORT,'remote claim unresolved or release clock stale'); END;
CREATE TRIGGER remote_claim_receive_end_guard BEFORE INSERT ON workspace_receive_end
WHEN NEW.outcome='verified_local' AND EXISTS(SELECT 1 FROM remote_workspace_grant g JOIN remote_workspace_claim c USING(owner_id,grant_id)
 LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence)
 WHERE g.owner_id=NEW.owner_id AND g.snapshot_id=NEW.snapshot_id AND (e.sequence IS NULL OR e.recorded_ms>NEW.recorded_ms))
BEGIN SELECT RAISE(ABORT,'remote claim unresolved'); END;
