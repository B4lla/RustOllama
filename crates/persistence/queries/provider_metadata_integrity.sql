SELECT
 (SELECT count(*) FROM provider_account_epoch a WHERE NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=a.owner_id)
 OR (a.epoch>1 AND NOT EXISTS(SELECT 1 FROM provider_account_epoch p WHERE p.owner_id=a.owner_id AND p.account_id=a.account_id AND p.epoch=a.epoch-1 AND p.revoked_ms<=a.bound_ms)))
 +
 (SELECT count(*) FROM provider_capability_revision c JOIN provider_account_epoch a USING(owner_id,account_id,epoch) WHERE c.observed_ms<a.bound_ms OR (a.revoked_ms IS NOT NULL AND c.observed_ms>a.revoked_ms)
 OR (c.revision_no>1 AND NOT EXISTS(SELECT 1 FROM provider_capability_revision p WHERE p.owner_id=c.owner_id AND p.account_id=c.account_id AND p.epoch=c.epoch AND p.revision_no=c.revision_no-1 AND p.observed_ms<=c.observed_ms)))
 +
 (SELECT count(*) FROM provider_session_binding p JOIN provider_account_epoch a USING(owner_id,account_id,epoch) JOIN conversation_session s USING(owner_id,session_id)
 JOIN provider_capability_revision c ON c.owner_id=p.owner_id AND c.account_id=p.account_id AND c.epoch=p.epoch AND c.revision_no=p.capability_revision
 WHERE a.billing_kind='api' OR p.created_ms<s.created_ms OR p.created_ms<c.observed_ms OR (c.expires_ms IS NOT NULL AND p.created_ms>=c.expires_ms) OR (a.revoked_ms IS NOT NULL AND p.created_ms>a.revoked_ms))
 +
 (SELECT count(*) FROM provider_turn_binding t JOIN run_session b USING(owner_id,run_id) JOIN run r USING(owner_id,run_id) JOIN provider_session_binding p ON p.owner_id=t.owner_id AND p.session_id=t.session_id
 JOIN provider_account_epoch a ON a.owner_id=p.owner_id AND a.account_id=p.account_id AND a.epoch=p.epoch
 WHERE t.session_id<>b.session_id OR t.created_ms<r.created_ms OR t.created_ms<p.created_ms OR (a.revoked_ms IS NOT NULL AND t.created_ms>a.revoked_ms))
 +
 (SELECT count(*) FROM provider_usage_receipt u JOIN provider_turn_binding t USING(owner_id,run_id) WHERE u.recorded_ms<t.created_ms OR (u.seq>1 AND NOT EXISTS(SELECT 1 FROM provider_usage_receipt p WHERE p.owner_id=u.owner_id AND p.run_id=u.run_id AND p.seq=u.seq-1 AND p.recorded_ms<=u.recorded_ms)));
