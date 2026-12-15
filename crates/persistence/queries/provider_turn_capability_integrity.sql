SELECT count(*) FROM provider_turn_binding t
JOIN provider_session_binding p USING(owner_id,session_id)
WHERE t.capability_revision IS NOT NULL AND NOT EXISTS(
 SELECT 1 FROM provider_capability_revision c
 WHERE c.owner_id=p.owner_id AND c.account_id=p.account_id AND c.epoch=p.epoch
 AND c.revision_no=t.capability_revision AND c.observed_ms<=t.created_ms
 AND (c.expires_ms IS NULL OR t.created_ms<c.expires_ms)
);
