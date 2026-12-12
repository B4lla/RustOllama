SELECT
 (SELECT count(*) FROM tool_policy_revision p LEFT JOIN owner_preference_scope s ON s.owner_id=p.owner_id AND s.kind=p.scope_kind AND s.id=p.scope_id WHERE s.id IS NULL OR NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=p.owner_id)
 OR (p.revision_no>1 AND NOT EXISTS(SELECT 1 FROM tool_policy_seal a WHERE a.owner_id=p.owner_id AND a.scope_kind=p.scope_kind AND a.scope_id=p.scope_id AND a.revision_no=p.revision_no-1 AND a.sealed_ms<=p.created_ms)))
 +
 (SELECT count(*) FROM tool_policy_seal s JOIN tool_policy_revision p USING(owner_id,scope_kind,scope_id,revision_no) WHERE s.sealed_ms<p.created_ms)
 +
 (SELECT count(*) FROM tool_call_intent i JOIN run_session b USING(owner_id,run_id) JOIN run r USING(owner_id,run_id) WHERE b.session_id<>i.session_id OR i.created_ms<r.created_ms)
 +
 (SELECT count(*) FROM tool_approval a JOIN tool_call_intent i USING(owner_id,call_id) WHERE a.issued_ms<i.created_ms OR a.expires_ms>i.deadline_ms)
 +
 (SELECT count(*) FROM tool_call_event e JOIN tool_call_intent i USING(owner_id,call_id)
 WHERE e.recorded_ms<i.created_ms OR (e.seq=1 AND e.state NOT IN ('denied','cancelled','dispatch_intent'))
 OR (e.state='dispatch_intent' AND (e.seq<>1 OR e.recorded_ms>=i.deadline_ms OR NOT EXISTS(SELECT 1 FROM tool_approval a WHERE a.owner_id=e.owner_id AND a.call_id=e.call_id AND a.approval_id=e.approval_id AND a.decision='approved' AND a.issued_ms<=e.recorded_ms AND e.recorded_ms<a.expires_ms)))
 OR (e.seq>1 AND NOT EXISTS(SELECT 1 FROM tool_call_event p WHERE p.owner_id=e.owner_id AND p.call_id=e.call_id AND p.seq=e.seq-1 AND p.recorded_ms<=e.recorded_ms
 AND ((p.state='dispatch_intent' AND e.state IN ('unknown','succeeded','failed','cancelled')) OR (p.state='unknown' AND e.state IN ('succeeded','failed','cancelled')))))
 OR (e.state IN ('succeeded','failed','cancelled') AND e.seq>1 AND e.evidence_hash IS NULL));
