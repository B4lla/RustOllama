SELECT
 (SELECT count(*) FROM credential_broker_grant g JOIN delegated_attempt a USING(owner_id,run_id,task_id)
 JOIN delegation_budget b USING(owner_id,run_id) JOIN delegated_task t USING(owner_id,run_id,task_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
 JOIN node_identity_epoch n ON n.owner_id=g.owner_id AND n.node_id=g.node_id AND n.epoch=g.node_epoch
 WHERE g.attempt_id<>a.attempt_id OR g.session_id<>b.session_id OR g.node_id<>l.node_id OR g.node_epoch<>l.epoch OR g.parent_grants_hash<>t.grants_hash
 OR g.issued_ms<a.reserved_ms OR g.expires_ms>min(b.deadline_ms,t.deadline_ms,l.expires_ms,n.expires_ms)
 OR (l.released_ms IS NOT NULL AND (l.released_ms<g.issued_ms OR EXISTS(SELECT 1 FROM credential_broker_claim c LEFT JOIN credential_broker_end e USING(owner_id,grant_id) WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id AND (e.grant_id IS NULL OR e.recorded_ms>l.released_ms))))
 OR (g.operation='git_pr_read' AND NOT EXISTS(SELECT 1 FROM broker_git_account x WHERE x.owner_id=g.owner_id AND x.account_id=g.account_id AND x.epoch=g.account_epoch AND x.bound_ms<=g.issued_ms))
 OR (g.operation='provider_turn' AND NOT EXISTS(SELECT 1 FROM provider_account_epoch x WHERE x.owner_id=g.owner_id AND x.account_id=g.account_id AND x.epoch=g.account_epoch AND x.billing_kind='subscription'))
 OR (g.operation='connector_read' AND NOT EXISTS(SELECT 1 FROM connector_call_binding x WHERE x.owner_id=g.owner_id AND x.call_id=g.call_id AND x.installation_id=g.installation_id AND x.account_id=g.account_id AND x.epoch=g.account_epoch AND x.catalog_no=g.revision_no)))
 + (SELECT count(*) FROM delegated_task t WHERE t.tokens<(SELECT coalesce(sum(g.token_budget),0) FROM credential_broker_grant g WHERE g.owner_id=t.owner_id AND g.run_id=t.run_id AND g.task_id=t.task_id))
 + (SELECT count(*) FROM credential_broker_claim c JOIN credential_broker_grant g USING(owner_id,grant_id) LEFT JOIN credential_broker_revoke x USING(owner_id,grant_id)
 WHERE c.request_hash<>g.request_hash OR c.recorded_ms<g.issued_ms OR c.recorded_ms>=g.expires_ms OR x.recorded_ms<c.recorded_ms)
 + (SELECT count(*) FROM credential_broker_end e JOIN credential_broker_claim c USING(owner_id,grant_id) JOIN credential_broker_grant g USING(owner_id,grant_id)
 WHERE e.recorded_ms<c.recorded_ms OR e.result_bytes>g.max_result_bytes OR e.reported_tokens>g.token_budget OR (g.operation<>'provider_turn' AND e.reported_tokens IS NOT NULL))
 + (SELECT count(*) FROM credential_broker_grant g JOIN credential_broker_claim c USING(owner_id,grant_id) LEFT JOIN credential_broker_end e USING(owner_id,grant_id)
 WHERE g.operation='connector_read' AND (NOT EXISTS(SELECT 1 FROM tool_call_event t WHERE t.owner_id=g.owner_id AND t.call_id=g.call_id AND t.seq=1 AND t.state='dispatch_intent' AND t.recorded_ms=c.recorded_ms)
 OR (e.grant_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM tool_call_event t WHERE t.owner_id=g.owner_id AND t.call_id=g.call_id AND t.recorded_ms=e.recorded_ms AND t.evidence_hash=e.evidence_hash AND t.state=CASE e.outcome WHEN 'completed' THEN 'succeeded' ELSE 'failed' END))));
