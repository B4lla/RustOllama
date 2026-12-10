SELECT b.session_id,b.account_id,b.epoch,b.capability_revision,b.thread_ref,b.created_ms,a.provider,
 CASE
  WHEN s.closed_ms IS NOT NULL OR c.deleted_ms IS NOT NULL THEN 'session_closed'
  WHEN a.revoked_ms IS NOT NULL THEN 'account_revoked'
  WHEN a.billing_kind='api' OR z.live IS NOT 1 THEN 'unavailable'
  WHEN b.created_ms>?2 OR a.bound_ms>?2 OR v.observed_ms>?2 THEN 'not_yet_observed'
  WHEN v.expires_ms IS NOT NULL AND v.expires_ms<=?2 THEN 'capability_expired'
  WHEN EXISTS (
   SELECT 1 FROM provider_capability_revision n
   WHERE n.owner_id=b.owner_id AND n.account_id=b.account_id AND n.epoch=b.epoch
   AND n.revision_no>b.capability_revision
  ) THEN 'capability_changed'
  ELSE 'saved'
 END AS local_state
FROM local_owner l JOIN provider_session_binding b USING(owner_id)
JOIN conversation_session s USING(owner_id,session_id)
JOIN conversation c USING(owner_id,conversation_id)
JOIN provider_account_epoch a USING(owner_id,account_id,epoch)
JOIN provider_capability_revision v ON v.owner_id=b.owner_id AND v.account_id=b.account_id
 AND v.epoch=b.epoch AND v.revision_no=b.capability_revision
LEFT JOIN owner_preference_scope z ON z.owner_id=b.owner_id AND z.kind=3 AND z.id=b.session_id
WHERE l.singleton=1 AND l.linux_uid=?1
