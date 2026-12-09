-- F12a/F17b/F19e: one-shot broker authority receipts, not an external
-- dispatcher. No raw target URLs, arguments, auth tokens or response bodies.
CREATE TABLE broker_git_account (
 owner_id TEXT NOT NULL, account_id TEXT NOT NULL CHECK(length(account_id) BETWEEN 1 AND 128 AND account_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 epoch INTEGER NOT NULL CHECK(epoch>0), host TEXT NOT NULL CHECK(host IN ('github','gitlab')),
 vault_ref TEXT NOT NULL CHECK(length(vault_ref) BETWEEN 1 AND 128 AND vault_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 review_hash BLOB NOT NULL CHECK(length(review_hash)=32), bound_ms INTEGER NOT NULL CHECK(bound_ms>=0),
 revoked_ms INTEGER CHECK(revoked_ms>=bound_ms), PRIMARY KEY(owner_id,account_id,epoch)
) STRICT;
CREATE UNIQUE INDEX broker_git_account_live ON broker_git_account(owner_id,account_id) WHERE revoked_ms IS NULL;
CREATE TRIGGER broker_git_account_birth BEFORE INSERT ON broker_git_account
WHEN NEW.revoked_ms IS NOT NULL OR NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=NEW.owner_id)
 OR NEW.epoch<>coalesce((SELECT max(a.epoch) FROM broker_git_account a WHERE a.owner_id=NEW.owner_id AND a.account_id=NEW.account_id),0)+1
 OR EXISTS(SELECT 1 FROM broker_git_account a WHERE a.owner_id=NEW.owner_id AND a.account_id=NEW.account_id AND (a.revoked_ms IS NULL OR a.revoked_ms>NEW.bound_ms))
BEGIN SELECT RAISE(ABORT,'git account unavailable'); END;
CREATE TABLE credential_broker_grant (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL CHECK(length(grant_id) BETWEEN 1 AND 128 AND grant_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 run_id TEXT NOT NULL, task_id TEXT NOT NULL, attempt_id TEXT NOT NULL, session_id TEXT NOT NULL, project_id TEXT NOT NULL,
 node_id TEXT NOT NULL, node_epoch INTEGER NOT NULL, channel_hash BLOB NOT NULL CHECK(length(channel_hash)=32), nonce_hash BLOB NOT NULL CHECK(length(nonce_hash)=32),
 operation TEXT NOT NULL CHECK(operation IN ('git_pr_read','provider_turn','connector_read')),
 account_id TEXT NOT NULL CHECK(length(account_id) BETWEEN 1 AND 128 AND account_id NOT GLOB '*[^a-zA-Z0-9_-]*'), account_epoch INTEGER NOT NULL CHECK(account_epoch>0),
 installation_id TEXT, revision_no INTEGER, call_id TEXT,
 target_hash BLOB NOT NULL CHECK(length(target_hash)=32), request_hash BLOB NOT NULL CHECK(length(request_hash)=32),
 policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32), parent_grants_hash BLOB NOT NULL CHECK(length(parent_grants_hash)=32),
 approval_hash BLOB NOT NULL CHECK(length(approval_hash)=32), actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 grant_hash BLOB NOT NULL CHECK(length(grant_hash)=32),
 request_bytes INTEGER NOT NULL CHECK(request_bytes BETWEEN 1 AND 1048576), max_result_bytes INTEGER NOT NULL CHECK(max_result_bytes BETWEEN 1 AND 1048576),
 token_budget INTEGER NOT NULL CHECK(token_budget>=0),
 issued_ms INTEGER NOT NULL CHECK(issued_ms>=0), expires_ms INTEGER NOT NULL CHECK(expires_ms>issued_ms AND expires_ms-issued_ms<=300000),
 PRIMARY KEY(owner_id,grant_id), UNIQUE(owner_id,nonce_hash), UNIQUE(owner_id,approval_hash), UNIQUE(owner_id,grant_hash), UNIQUE(owner_id,call_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_input_receipt(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,attempt_id) REFERENCES delegated_attempt(owner_id,attempt_id),
 FOREIGN KEY(owner_id,node_id,node_epoch) REFERENCES node_pairing_decision(owner_id,node_id,epoch),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id),
 FOREIGN KEY(owner_id,call_id) REFERENCES connector_call_binding(owner_id,call_id),
 CHECK((operation='git_pr_read' AND installation_id IS NULL AND revision_no IS NULL AND call_id IS NULL AND token_budget=0)
 OR (operation='provider_turn' AND installation_id IS NULL AND revision_no IS NOT NULL AND revision_no>0 AND call_id IS NULL AND token_budget>0)
 OR (operation='connector_read' AND installation_id IS NOT NULL AND revision_no IS NOT NULL AND revision_no>0 AND call_id IS NOT NULL AND token_budget=0))
) STRICT;
CREATE TABLE credential_broker_revoke (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL, evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,grant_id), FOREIGN KEY(owner_id,grant_id) REFERENCES credential_broker_grant(owner_id,grant_id)
) STRICT;
CREATE TABLE credential_broker_claim (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL, request_hash BLOB NOT NULL CHECK(length(request_hash)=32),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,grant_id), FOREIGN KEY(owner_id,grant_id) REFERENCES credential_broker_grant(owner_id,grant_id)
) STRICT;
CREATE TABLE credential_broker_end (
 owner_id TEXT NOT NULL, grant_id TEXT NOT NULL, outcome TEXT NOT NULL CHECK(outcome IN ('completed','failed')),
 result_hash BLOB CHECK(length(result_hash)=32), result_bytes INTEGER CHECK(result_bytes>=0), reported_tokens INTEGER CHECK(reported_tokens>=0),
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,grant_id), FOREIGN KEY(owner_id,grant_id) REFERENCES credential_broker_claim(owner_id,grant_id),
 CHECK((outcome='completed' AND result_hash IS NOT NULL AND result_bytes IS NOT NULL) OR (outcome='failed' AND result_hash IS NULL AND result_bytes IS NULL AND reported_tokens IS NULL))
) STRICT;
-- Structural job fence. Time and effective policy evaluated at consuming API.
CREATE VIEW broker_running_job AS
 SELECT a.owner_id,a.run_id,a.task_id,a.attempt_id,b.session_id,s.project_id,b.workspace_id,b.revision_id,
 l.node_id,l.epoch AS node_epoch,n.spki_hash,t.grants_hash,t.tokens,
 min(b.deadline_ms,t.deadline_ms,l.expires_ms,n.expires_ms) AS expires_ms,
 max(a.reserved_ms,n.paired_ms,r.last_ms,(SELECT max(e.recorded_ms) FROM delegated_event e WHERE e.owner_id=a.owner_id AND e.run_id=a.run_id AND e.task_id=a.task_id)) AS active_ms
 FROM delegated_attempt a JOIN delegated_input_receipt i USING(owner_id,run_id,task_id)
 JOIN delegated_placement p USING(owner_id,run_id,task_id)
 JOIN delegated_task t USING(owner_id,run_id,task_id)
 JOIN delegation_budget b USING(owner_id,run_id)
 JOIN delegated_task_status z USING(owner_id,run_id,task_id)
 JOIN run r USING(owner_id,run_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
 JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
 JOIN node_pairing_decision d ON d.owner_id=n.owner_id AND d.node_id=n.node_id AND d.epoch=n.epoch AND d.outcome='confirmed'
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id AND s.live=1 AND s.workspace_id=b.workspace_id
 WHERE p.remote=1 AND p.node_id=l.node_id AND p.epoch=l.epoch AND t.access='read_only'
 AND z.state='running' AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND l.released_ms IS NULL AND n.revoked_ms IS NULL
 AND s.project_id IS NOT NULL AND b.revision_id=(SELECT w.revision_id FROM workspace_revision w WHERE w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id ORDER BY w.epoch DESC,w.seq DESC LIMIT 1);
CREATE VIEW credential_broker_live AS
 SELECT g.*,j.spki_hash,j.active_ms FROM credential_broker_grant g JOIN broker_running_job j USING(owner_id,run_id,task_id,attempt_id,session_id,project_id,node_id,node_epoch)
 WHERE g.parent_grants_hash=j.grants_hash AND g.expires_ms<=j.expires_ms
 AND NOT EXISTS(SELECT 1 FROM credential_broker_revoke x WHERE x.owner_id=g.owner_id AND x.grant_id=g.grant_id)
 AND NOT EXISTS(SELECT 1 FROM credential_broker_end e WHERE e.owner_id=g.owner_id AND e.grant_id=g.grant_id)
 AND (
 (g.operation='git_pr_read' AND EXISTS(SELECT 1 FROM broker_git_account a WHERE a.owner_id=g.owner_id AND a.account_id=g.account_id AND a.epoch=g.account_epoch AND a.revoked_ms IS NULL AND a.bound_ms<=g.issued_ms))
 OR (g.operation='provider_turn' AND EXISTS(SELECT 1 FROM provider_account_epoch a JOIN provider_capability_revision c USING(owner_id,account_id,epoch) JOIN provider_session_binding b USING(owner_id,account_id,epoch)
 WHERE a.owner_id=g.owner_id AND a.account_id=g.account_id AND a.epoch=g.account_epoch AND a.revoked_ms IS NULL AND a.provider IN ('codex','claude') AND a.billing_kind='subscription'
 AND b.session_id=g.session_id AND b.capability_revision=g.revision_no AND c.revision_no=g.revision_no AND c.revision_no=(SELECT max(x.revision_no) FROM provider_capability_revision x WHERE x.owner_id=a.owner_id AND x.account_id=a.account_id AND x.epoch=a.epoch)
 AND a.bound_ms<=g.issued_ms AND c.observed_ms<=g.issued_ms AND b.created_ms<=g.issued_ms AND c.expires_ms IS NOT NULL AND c.expires_ms>=g.expires_ms))
 OR (g.operation='connector_read' AND EXISTS(SELECT 1 FROM connector_call_current c JOIN tool_call_intent i USING(owner_id,call_id) JOIN tool_approval a USING(owner_id,call_id) JOIN tool_call_status z USING(owner_id,call_id)
 WHERE c.owner_id=g.owner_id AND c.call_id=g.call_id AND c.session_id=g.session_id AND i.run_id=g.run_id AND c.installation_id=g.installation_id AND c.account_id=g.account_id AND c.epoch=g.account_epoch AND c.catalog_no=g.revision_no
 AND i.action='read' AND i.args_hash=g.request_hash AND i.target_hash=g.target_hash AND a.decision='approved'
 AND ((z.state='pending' AND NOT EXISTS(SELECT 1 FROM credential_broker_claim k WHERE k.owner_id=g.owner_id AND k.grant_id=g.grant_id)) OR (z.state='dispatch_intent' AND EXISTS(SELECT 1 FROM credential_broker_claim k JOIN tool_call_event e ON e.owner_id=k.owner_id AND e.call_id=g.call_id AND e.seq=1 AND e.state='dispatch_intent' AND e.recorded_ms=k.recorded_ms WHERE k.owner_id=g.owner_id AND k.grant_id=g.grant_id))) AND a.issued_ms<=g.issued_ms AND g.expires_ms<=min(a.expires_ms,i.deadline_ms,c.expires_ms)
 AND max(c.bound_ms,c.sealed_ms,c.activation_ms,c.exposure_ms,c.schema_ms)<=g.issued_ms))
 );
CREATE TRIGGER credential_broker_grant_birth AFTER INSERT ON credential_broker_grant
WHEN NOT EXISTS(SELECT 1 FROM credential_broker_live g WHERE g.owner_id=NEW.owner_id AND g.grant_id=NEW.grant_id AND g.active_ms<=NEW.issued_ms)
 OR EXISTS(SELECT 1 FROM credential_broker_grant g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id) LEFT JOIN credential_broker_end e USING(owner_id,grant_id)
 WHERE g.owner_id=NEW.owner_id AND g.run_id=NEW.run_id AND g.task_id=NEW.task_id AND g.grant_id<>NEW.grant_id
 AND (g.issued_ms>NEW.issued_ms OR (c.grant_id IS NOT NULL AND (e.grant_id IS NULL OR e.recorded_ms>NEW.issued_ms))
 OR (c.grant_id IS NULL AND g.expires_ms>NEW.issued_ms AND NOT EXISTS(SELECT 1 FROM credential_broker_revoke x WHERE x.owner_id=g.owner_id AND x.grant_id=g.grant_id AND x.recorded_ms<=NEW.issued_ms))))
 OR (SELECT coalesce(sum(g.token_budget),0) FROM credential_broker_grant g WHERE g.owner_id=NEW.owner_id AND g.run_id=NEW.run_id AND g.task_id=NEW.task_id)>(SELECT t.tokens FROM delegated_task t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id)
BEGIN SELECT RAISE(ABORT,'credential grant unavailable'); END;
CREATE TRIGGER credential_broker_claim_birth BEFORE INSERT ON credential_broker_claim
WHEN NOT EXISTS(SELECT 1 FROM credential_broker_live g WHERE g.owner_id=NEW.owner_id AND g.grant_id=NEW.grant_id AND g.request_hash=NEW.request_hash AND max(g.issued_ms,g.active_ms)<=NEW.recorded_ms AND NEW.recorded_ms<g.expires_ms)
 OR EXISTS(SELECT 1 FROM credential_broker_grant g JOIN credential_broker_grant p ON p.owner_id=g.owner_id AND p.run_id=g.run_id AND p.task_id=g.task_id AND p.grant_id<>g.grant_id
 JOIN credential_broker_claim c ON c.owner_id=p.owner_id AND c.grant_id=p.grant_id LEFT JOIN credential_broker_end e ON e.owner_id=c.owner_id AND e.grant_id=c.grant_id
 WHERE g.owner_id=NEW.owner_id AND g.grant_id=NEW.grant_id AND (e.grant_id IS NULL OR e.recorded_ms>NEW.recorded_ms))
BEGIN SELECT RAISE(ABORT,'credential claim unavailable'); END;
CREATE TRIGGER credential_broker_revoke_birth BEFORE INSERT ON credential_broker_revoke
WHEN NOT EXISTS(SELECT 1 FROM credential_broker_grant g WHERE g.owner_id=NEW.owner_id AND g.grant_id=NEW.grant_id AND g.issued_ms<=NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM credential_broker_claim c WHERE c.owner_id=NEW.owner_id AND c.grant_id=NEW.grant_id AND c.recorded_ms>NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM credential_broker_end e WHERE e.owner_id=NEW.owner_id AND e.grant_id=NEW.grant_id AND e.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'credential revoke unavailable'); END;
CREATE TRIGGER credential_broker_end_birth BEFORE INSERT ON credential_broker_end
WHEN NOT EXISTS(SELECT 1 FROM credential_broker_claim c JOIN credential_broker_grant g USING(owner_id,grant_id) LEFT JOIN credential_broker_revoke x USING(owner_id,grant_id)
 WHERE c.owner_id=NEW.owner_id AND c.grant_id=NEW.grant_id AND c.recorded_ms<=NEW.recorded_ms AND (x.recorded_ms IS NULL OR x.recorded_ms<=NEW.recorded_ms)
 AND (NEW.outcome='failed' OR (NEW.result_bytes<=g.max_result_bytes AND ((g.operation='provider_turn' AND (NEW.reported_tokens IS NULL OR NEW.reported_tokens<=g.token_budget)) OR (g.operation<>'provider_turn' AND NEW.reported_tokens IS NULL)))))
BEGIN SELECT RAISE(ABORT,'credential reconciliation unavailable'); END;
CREATE TRIGGER broker_git_account_revoke BEFORE UPDATE ON broker_git_account
WHEN OLD.revoked_ms IS NOT NULL OR NEW.revoked_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.account_id<>OLD.account_id OR NEW.epoch<>OLD.epoch OR NEW.host<>OLD.host OR NEW.vault_ref<>OLD.vault_ref OR NEW.review_hash<>OLD.review_hash OR NEW.bound_ms<>OLD.bound_ms
 OR EXISTS(SELECT 1 FROM credential_broker_grant g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id) WHERE g.owner_id=OLD.owner_id AND g.operation='git_pr_read' AND g.account_id=OLD.account_id AND g.account_epoch=OLD.epoch AND (g.issued_ms>NEW.revoked_ms OR c.recorded_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'git account revoke unavailable'); END;
CREATE TRIGGER broker_git_account_no_delete BEFORE DELETE ON broker_git_account BEGIN SELECT RAISE(ABORT,'git account retained'); END;
CREATE TRIGGER broker_resource_release_guard BEFORE UPDATE OF released_ms ON resource_lease
WHEN NEW.released_ms IS NOT NULL AND EXISTS(SELECT 1 FROM delegated_attempt a JOIN credential_broker_grant g USING(owner_id,run_id,task_id)
 LEFT JOIN credential_broker_claim c USING(owner_id,grant_id) LEFT JOIN credential_broker_end e USING(owner_id,grant_id)
 WHERE a.owner_id=OLD.owner_id AND a.lease_id=OLD.lease_id AND (g.issued_ms>NEW.released_ms OR (c.grant_id IS NOT NULL AND (e.grant_id IS NULL OR e.recorded_ms>NEW.released_ms))))
BEGIN SELECT RAISE(ABORT,'credential effect unresolved'); END;
CREATE TRIGGER broker_node_revoke_clock BEFORE UPDATE OF revoked_ms ON node_identity_epoch
WHEN NEW.revoked_ms IS NOT NULL AND EXISTS(SELECT 1 FROM credential_broker_grant g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id)
 WHERE g.owner_id=OLD.owner_id AND g.node_id=OLD.node_id AND g.node_epoch=OLD.epoch AND (g.issued_ms>NEW.revoked_ms OR c.recorded_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'node revoke predates broker activity'); END;
CREATE TRIGGER broker_provider_revoke_clock BEFORE UPDATE OF revoked_ms ON provider_account_epoch
WHEN NEW.revoked_ms IS NOT NULL AND EXISTS(SELECT 1 FROM credential_broker_grant g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id)
 WHERE g.owner_id=OLD.owner_id AND g.operation='provider_turn' AND g.account_id=OLD.account_id AND g.account_epoch=OLD.epoch AND (g.issued_ms>NEW.revoked_ms OR c.recorded_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'provider revoke predates broker activity'); END;
CREATE TRIGGER broker_connector_revoke_clock BEFORE UPDATE OF revoked_ms ON connector_account
WHEN NEW.revoked_ms IS NOT NULL AND EXISTS(SELECT 1 FROM credential_broker_grant g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id)
 WHERE g.owner_id=OLD.owner_id AND g.operation='connector_read' AND g.installation_id=OLD.installation_id AND g.account_id=OLD.account_id AND g.account_epoch=OLD.epoch AND (g.issued_ms>NEW.revoked_ms OR c.recorded_ms>NEW.revoked_ms))
BEGIN SELECT RAISE(ABORT,'connector revoke predates broker activity'); END;
CREATE TRIGGER credential_broker_grant_no_update BEFORE UPDATE ON credential_broker_grant BEGIN SELECT RAISE(ABORT,'broker record immutable'); END;
CREATE TRIGGER credential_broker_grant_no_delete BEFORE DELETE ON credential_broker_grant BEGIN SELECT RAISE(ABORT,'broker record retained'); END;
CREATE TRIGGER credential_broker_revoke_no_update BEFORE UPDATE ON credential_broker_revoke BEGIN SELECT RAISE(ABORT,'broker record immutable'); END;
CREATE TRIGGER credential_broker_revoke_no_delete BEFORE DELETE ON credential_broker_revoke BEGIN SELECT RAISE(ABORT,'broker record retained'); END;
CREATE TRIGGER credential_broker_claim_no_update BEFORE UPDATE ON credential_broker_claim BEGIN SELECT RAISE(ABORT,'broker record immutable'); END;
CREATE TRIGGER credential_broker_claim_no_delete BEFORE DELETE ON credential_broker_claim BEGIN SELECT RAISE(ABORT,'broker record retained'); END;
CREATE TRIGGER credential_broker_end_no_update BEFORE UPDATE ON credential_broker_end BEGIN SELECT RAISE(ABORT,'broker record immutable'); END;
CREATE TRIGGER credential_broker_end_no_delete BEFORE DELETE ON credential_broker_end BEGIN SELECT RAISE(ABORT,'broker record retained'); END;
CREATE TRIGGER broker_connector_dispatch_guard BEFORE INSERT ON tool_call_event
WHEN NEW.state='dispatch_intent' AND EXISTS(SELECT 1 FROM credential_broker_grant g WHERE g.owner_id=NEW.owner_id AND g.call_id=NEW.call_id)
 AND NOT EXISTS(SELECT 1 FROM credential_broker_grant g JOIN credential_broker_claim c USING(owner_id,grant_id) JOIN tool_approval a ON a.owner_id=g.owner_id AND a.call_id=g.call_id
 WHERE g.owner_id=NEW.owner_id AND g.call_id=NEW.call_id AND c.recorded_ms=NEW.recorded_ms AND a.approval_id=NEW.approval_id
 AND NOT EXISTS(SELECT 1 FROM credential_broker_end e WHERE e.owner_id=g.owner_id AND e.grant_id=g.grant_id))
BEGIN SELECT RAISE(ABORT,'broker claim required'); END;
CREATE TRIGGER broker_connector_terminal_guard BEFORE INSERT ON tool_call_event
WHEN NEW.state IN ('succeeded','failed','cancelled') AND EXISTS(SELECT 1 FROM credential_broker_grant g JOIN credential_broker_claim c USING(owner_id,grant_id) WHERE g.owner_id=NEW.owner_id AND g.call_id=NEW.call_id)
 AND NOT EXISTS(SELECT 1 FROM credential_broker_grant g JOIN credential_broker_end e USING(owner_id,grant_id)
 WHERE g.owner_id=NEW.owner_id AND g.call_id=NEW.call_id AND e.recorded_ms=NEW.recorded_ms AND e.evidence_hash=NEW.evidence_hash
 AND ((e.outcome='completed' AND NEW.state='succeeded') OR (e.outcome='failed' AND NEW.state='failed')))
BEGIN SELECT RAISE(ABORT,'broker reconciliation required'); END;
