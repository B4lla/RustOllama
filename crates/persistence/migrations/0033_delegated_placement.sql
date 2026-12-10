-- F15/F19: immutable placement declaration for a reserved attempt.
CREATE TABLE delegated_placement (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL,
 node_id TEXT NOT NULL, epoch INTEGER NOT NULL, inventory_no INTEGER NOT NULL,
 device_id TEXT NOT NULL, domain_id TEXT NOT NULL,
 capability_hash BLOB NOT NULL CHECK(length(capability_hash)=32),
 model_hash BLOB NOT NULL CHECK(length(model_hash)=32),
 remote INTEGER NOT NULL CHECK(remote IN (0,1)), max_age_ms INTEGER NOT NULL CHECK(max_age_ms>0),
 PRIMARY KEY(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_attempt(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,node_id,epoch,inventory_no,device_id) REFERENCES node_device(owner_id,node_id,epoch,revision_no,device_id)
) STRICT;
CREATE TRIGGER delegated_placement_birth BEFORE INSERT ON delegated_placement
WHEN NOT EXISTS(SELECT 1 FROM delegated_attempt a JOIN delegated_task t USING(owner_id,run_id,task_id)
 JOIN delegation_budget b USING(owner_id,run_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
 JOIN node_device d ON d.owner_id=l.owner_id AND d.node_id=l.node_id AND d.epoch=l.epoch AND d.revision_no=l.inventory_no AND d.device_id=NEW.device_id
 JOIN node_inventory_revision i ON i.owner_id=l.owner_id AND i.node_id=l.node_id AND i.epoch=l.epoch AND i.revision_no=l.inventory_no
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id AND s.live=1 AND s.workspace_id=b.workspace_id
 WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND t.access='read_only'
 AND l.node_id=NEW.node_id AND l.epoch=NEW.epoch AND l.inventory_no=NEW.inventory_no AND l.domain_id=NEW.domain_id
 AND d.domain_id=NEW.domain_id AND d.capability_hash=NEW.capability_hash AND i.observed_ms<=a.reserved_ms
 AND a.reserved_ms-i.observed_ms<=NEW.max_age_ms AND l.released_ms IS NULL
 AND b.revision_id=(SELECT w.revision_id FROM workspace_revision w WHERE w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id ORDER BY w.epoch DESC,w.seq DESC LIMIT 1)
 AND NOT EXISTS(SELECT 1 FROM resource_lease k WHERE k.owner_id=l.owner_id AND k.node_id=l.node_id AND k.lease_id<>l.lease_id AND k.released_ms IS NULL))
 OR EXISTS(SELECT 1 FROM delegated_event e WHERE e.owner_id=NEW.owner_id AND e.run_id=NEW.run_id AND e.task_id=NEW.task_id)
BEGIN SELECT RAISE(ABORT,'placement unavailable'); END;
CREATE TRIGGER delegated_placement_no_update BEFORE UPDATE ON delegated_placement BEGIN SELECT RAISE(ABORT,'placement immutable'); END;
CREATE TRIGGER delegated_placement_no_delete BEFORE DELETE ON delegated_placement BEGIN SELECT RAISE(ABORT,'placement retained'); END;
CREATE TRIGGER delegated_placement_result_guard BEFORE INSERT ON delegated_result
WHEN EXISTS(SELECT 1 FROM delegated_placement p WHERE p.owner_id=NEW.owner_id AND p.run_id=NEW.run_id AND p.task_id=NEW.task_id AND (p.model_hash<>NEW.model_hash OR NEW.patch_hash IS NOT NULL))
BEGIN SELECT RAISE(ABORT,'result placement mismatch'); END;

-- A new workload must not enter a node with a managed active/unknown
-- placement, even if an earlier generic API declared its lease released.
CREATE TRIGGER delegated_placement_node_guard BEFORE INSERT ON resource_lease
WHEN EXISTS(SELECT 1 FROM delegated_placement p JOIN delegated_task_status s USING(owner_id,run_id,task_id)
 WHERE p.owner_id=NEW.owner_id AND p.node_id=NEW.node_id AND s.state IN ('reserved','running','cancel_requested','unknown'))
BEGIN SELECT RAISE(ABORT,'node reserved by delegated placement'); END;
