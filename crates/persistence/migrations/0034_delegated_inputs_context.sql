-- F15/F07: durable exact input receipt and explicit local-only context lineage.
-- Legacy placements are retained; no fabricated receipts or permissions.
CREATE TABLE delegated_input_receipt (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL,
 input_hash BLOB NOT NULL CHECK(length(input_hash)=32),
 source_count INTEGER NOT NULL CHECK(source_count BETWEEN 0 AND 128),
 total_bytes INTEGER NOT NULL CHECK(total_bytes BETWEEN 0 AND 8388608),
 reported_tokens INTEGER NOT NULL CHECK(reported_tokens>=0),
 max_sources INTEGER NOT NULL CHECK(max_sources BETWEEN 1 AND 128 AND source_count<=max_sources),
 max_bytes INTEGER NOT NULL CHECK(max_bytes BETWEEN 1 AND 8388608 AND total_bytes<=max_bytes),
 max_reported_tokens INTEGER NOT NULL CHECK(max_reported_tokens>=reported_tokens),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_placement(owner_id,run_id,task_id),
 CHECK((source_count=0 AND total_bytes=0 AND reported_tokens=0) OR (source_count>0 AND total_bytes>0))
) STRICT;
CREATE TRIGGER delegated_input_receipt_birth BEFORE INSERT ON delegated_input_receipt
WHEN NOT EXISTS(SELECT 1 FROM delegated_attempt a JOIN delegated_placement p USING(owner_id,run_id,task_id)
 WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND a.reserved_ms=NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM delegated_event e WHERE e.owner_id=NEW.owner_id AND e.run_id=NEW.run_id AND e.task_id=NEW.task_id)
 OR NEW.source_count<>(SELECT count(*) FROM delegated_dependency d WHERE d.owner_id=NEW.owner_id AND d.run_id=NEW.run_id AND d.task_id=NEW.task_id)
 OR EXISTS(SELECT 1 FROM delegated_dependency d WHERE d.owner_id=NEW.owner_id AND d.run_id=NEW.run_id AND d.task_id=NEW.task_id
  AND NOT EXISTS(SELECT 1 FROM delegated_result x JOIN delegated_placement p USING(owner_id,run_id,task_id)
   JOIN delegated_event e USING(owner_id,run_id,task_id)
   WHERE x.owner_id=d.owner_id AND x.run_id=d.run_id AND x.task_id=d.depends_on AND x.model_hash=p.model_hash AND x.patch_hash IS NULL
   AND e.state='accepted' AND e.recorded_ms<=NEW.recorded_ms AND e.evidence_hash IS NOT NULL))
 OR NEW.total_bytes<>coalesce((SELECT sum(b.bytes) FROM delegated_dependency d JOIN delegated_result x ON x.owner_id=d.owner_id AND x.run_id=d.run_id AND x.task_id=d.depends_on JOIN cas_blob b ON b.hash=x.result_hash
  WHERE d.owner_id=NEW.owner_id AND d.run_id=NEW.run_id AND d.task_id=NEW.task_id),0)
 OR NEW.reported_tokens<>coalesce((SELECT sum(x.tokens) FROM delegated_dependency d JOIN delegated_result x ON x.owner_id=d.owner_id AND x.run_id=d.run_id AND x.task_id=d.depends_on
  WHERE d.owner_id=NEW.owner_id AND d.run_id=NEW.run_id AND d.task_id=NEW.task_id),0)
BEGIN SELECT RAISE(ABORT,'delegated inputs unavailable'); END;
CREATE TRIGGER delegated_input_receipt_no_update BEFORE UPDATE ON delegated_input_receipt BEGIN SELECT RAISE(ABORT,'input receipt immutable'); END;
CREATE TRIGGER delegated_input_receipt_no_delete BEFORE DELETE ON delegated_input_receipt BEGIN SELECT RAISE(ABORT,'input receipt retained'); END;
CREATE TRIGGER delegated_input_receipt_event_guard BEFORE INSERT ON delegated_event
WHEN NEW.state IN ('reserved','running') AND EXISTS(SELECT 1 FROM delegated_placement p WHERE p.owner_id=NEW.owner_id AND p.run_id=NEW.run_id AND p.task_id=NEW.task_id)
 AND NOT EXISTS(SELECT 1 FROM delegated_input_receipt i WHERE i.owner_id=NEW.owner_id AND i.run_id=NEW.run_id AND i.task_id=NEW.task_id AND i.recorded_ms<=NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'input receipt required'); END;

CREATE TABLE context_delegated_binding (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, item_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL,
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,session_id,item_id), UNIQUE(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,session_id,item_id) REFERENCES context_item(owner_id,session_id,item_id) DEFERRABLE INITIALLY DEFERRED,
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_result(owner_id,run_id,task_id)
) STRICT;
CREATE TRIGGER context_delegated_binding_birth BEFORE INSERT ON context_delegated_binding
WHEN EXISTS(SELECT 1 FROM context_item i WHERE i.owner_id=NEW.owner_id AND i.session_id=NEW.session_id AND i.item_id=NEW.item_id)
 OR NOT EXISTS(SELECT 1 FROM delegated_result x JOIN delegated_placement p USING(owner_id,run_id,task_id)
 JOIN delegation_budget b USING(owner_id,run_id) JOIN delegated_event e USING(owner_id,run_id,task_id) JOIN run r USING(owner_id,run_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id AND s.live=1 AND s.workspace_id=b.workspace_id
 WHERE x.owner_id=NEW.owner_id AND x.run_id=NEW.run_id AND x.task_id=NEW.task_id AND x.session_id=NEW.session_id AND b.session_id=NEW.session_id
 AND x.model_hash=p.model_hash AND x.patch_hash IS NULL AND e.state='accepted' AND e.evidence_hash IS NOT NULL AND e.recorded_ms<=NEW.recorded_ms
 AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND r.last_ms<=NEW.recorded_ms AND b.deadline_ms>NEW.recorded_ms
 AND b.revision_id=(SELECT w.revision_id FROM workspace_revision w WHERE w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id ORDER BY w.epoch DESC,w.seq DESC LIMIT 1))
BEGIN SELECT RAISE(ABORT,'delegated context unavailable'); END;
CREATE TRIGGER context_delegated_binding_no_update BEFORE UPDATE ON context_delegated_binding BEGIN SELECT RAISE(ABORT,'delegated context immutable'); END;
CREATE TRIGGER context_delegated_binding_no_delete BEFORE DELETE ON context_delegated_binding BEGIN SELECT RAISE(ABORT,'delegated context retained'); END;
CREATE TRIGGER context_delegated_item_guard BEFORE INSERT ON context_item
WHEN (EXISTS(SELECT 1 FROM delegated_result x WHERE x.owner_id=NEW.owner_id AND x.session_id=NEW.session_id AND x.result_ref=NEW.content_ref)
 OR EXISTS(SELECT 1 FROM context_delegated_binding l WHERE l.owner_id=NEW.owner_id AND l.session_id=NEW.session_id AND l.item_id=NEW.item_id))
 AND NOT EXISTS(SELECT 1 FROM context_delegated_binding l JOIN delegated_result x USING(owner_id,run_id,task_id)
 WHERE l.owner_id=NEW.owner_id AND l.session_id=NEW.session_id AND l.item_id=NEW.item_id AND x.session_id=NEW.session_id
 AND x.result_ref=NEW.content_ref AND x.result_hash=NEW.content_hash AND l.task_id=NEW.origin_ref AND NEW.category='tool_result'
 AND NEW.confidentiality='local_only' AND NEW.critical=0 AND NEW.created_ms=l.recorded_ms)
BEGIN SELECT RAISE(ABORT,'delegated context lineage required'); END;
CREATE VIEW context_delegated_current AS
 SELECT l.owner_id,l.session_id,l.item_id FROM context_delegated_binding l JOIN delegated_result x USING(owner_id,run_id,task_id)
 JOIN delegated_task_status t USING(owner_id,run_id,task_id) JOIN delegated_placement p USING(owner_id,run_id,task_id)
 JOIN delegation_budget b USING(owner_id,run_id)
 JOIN context_item i ON i.owner_id=l.owner_id AND i.session_id=l.session_id AND i.item_id=l.item_id
 JOIN owner_preference_scope s ON s.owner_id=l.owner_id AND s.kind=3 AND s.id=l.session_id AND s.live=1 AND s.workspace_id=b.workspace_id
 WHERE t.state='accepted' AND x.model_hash=p.model_hash AND x.patch_hash IS NULL AND x.session_id=l.session_id AND b.session_id=l.session_id
 AND i.content_ref=x.result_ref AND i.content_hash=x.result_hash AND i.origin_ref=l.task_id AND i.category='tool_result' AND i.confidentiality='local_only' AND i.critical=0
 AND b.revision_id=(SELECT w.revision_id FROM workspace_revision w WHERE w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id ORDER BY w.epoch DESC,w.seq DESC LIMIT 1);
CREATE TRIGGER context_delegated_member_guard BEFORE INSERT ON context_revision_item
WHEN EXISTS(SELECT 1 FROM context_item i JOIN delegated_result x ON x.owner_id=i.owner_id AND x.session_id=i.session_id AND x.result_ref=i.content_ref
 WHERE i.owner_id=NEW.owner_id AND i.session_id=NEW.session_id AND i.item_id=NEW.item_id)
 AND NOT EXISTS(SELECT 1 FROM context_delegated_current c WHERE c.owner_id=NEW.owner_id AND c.session_id=NEW.session_id AND c.item_id=NEW.item_id)
BEGIN SELECT RAISE(ABORT,'delegated context stale or unbound'); END;
