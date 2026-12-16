SELECT
 (SELECT count(*) FROM node_pairing_decision d JOIN node_pairing_challenge c USING(owner_id,challenge_id)
 LEFT JOIN node_identity_epoch n ON n.owner_id=d.owner_id AND n.node_id=d.node_id AND n.epoch=d.epoch
 WHERE d.node_id<>c.node_id OR d.recorded_ms<c.created_ms OR (d.outcome='expired' AND d.recorded_ms<c.expires_ms)
 OR (d.outcome IN ('confirmed','rejected') AND d.recorded_ms>=c.expires_ms)
 OR (d.outcome='confirmed' AND (n.epoch IS NULL OR n.epoch<>c.expected_epoch+1 OR n.spki_hash<>c.spki_hash OR n.paired_ms<>d.recorded_ms OR n.review_ref<>d.actor_ref)))
 + (SELECT count(*) FROM remote_workspace_grant g JOIN workspace_receive_plan p USING(owner_id,snapshot_id)
 JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id,workspace_id,revision_id) JOIN node_identity_epoch n ON n.owner_id=g.owner_id AND n.node_id=g.node_id AND n.epoch=g.epoch
 WHERE g.project_id<>p.project_id OR g.plan_hash<>p.plan_hash OR g.node_id<>s.node_id OR g.epoch<>s.epoch OR g.issued_ms<p.created_ms OR g.expires_ms>min(n.expires_ms,s.expires_ms)
 OR (n.revoked_ms IS NOT NULL AND n.revoked_ms<g.issued_ms)
 OR (s.released_ms IS NOT NULL AND (s.released_ms<g.issued_ms OR EXISTS(SELECT 1 FROM remote_workspace_claim c LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence) WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id AND (e.sequence IS NULL OR e.recorded_ms>s.released_ms))))
 OR g.max_calls<(SELECT count(*) FROM remote_workspace_claim c WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id)
 OR g.max_bytes<coalesce((SELECT sum(c.bytes) FROM remote_workspace_claim c WHERE c.owner_id=g.owner_id AND c.grant_id=g.grant_id),0))
 + (SELECT count(*) FROM remote_workspace_claim c JOIN remote_workspace_grant g USING(owner_id,grant_id) JOIN workspace_receive_plan p USING(owner_id,snapshot_id)
 LEFT JOIN remote_workspace_grant_revoke x USING(owner_id,grant_id)
 LEFT JOIN node_identity_epoch n ON n.owner_id=g.owner_id AND n.node_id=g.node_id AND n.epoch=g.epoch
 WHERE c.recorded_ms<g.issued_ms OR c.recorded_ms>=g.expires_ms OR x.recorded_ms<c.recorded_ms OR n.revoked_ms<c.recorded_ms
 OR (c.sequence>1 AND NOT EXISTS(SELECT 1 FROM remote_workspace_claim_end e WHERE e.owner_id=c.owner_id AND e.grant_id=c.grant_id AND e.sequence=c.sequence-1 AND e.recorded_ms<=c.recorded_ms))
 OR NOT ((c.ordinal=0 AND g.direction='export' AND c.chunk_no<1+(g.manifest_bytes-1)/p.chunk_bytes AND c.bytes=min(p.chunk_bytes,g.manifest_bytes-c.chunk_no*p.chunk_bytes))
 OR EXISTS(SELECT 1 FROM workspace_receive_blob b WHERE b.owner_id=p.owner_id AND b.snapshot_id=p.snapshot_id AND b.file_ordinal=c.ordinal AND b.reuse=0 AND c.chunk_no<b.chunk_count AND c.bytes=min(p.chunk_bytes,b.bytes-c.chunk_no*p.chunk_bytes))))
 + (SELECT count(*) FROM remote_workspace_claim_end e JOIN remote_workspace_claim c USING(owner_id,grant_id,sequence) JOIN remote_workspace_grant g USING(owner_id,grant_id)
 WHERE e.recorded_ms<c.recorded_ms OR (e.outcome='completed' AND g.direction='stage' AND NOT EXISTS(SELECT 1 FROM workspace_receive_chunk x WHERE x.owner_id=g.owner_id AND x.snapshot_id=g.snapshot_id AND x.file_ordinal=c.ordinal AND x.chunk_no=c.chunk_no AND x.chunk_hash=c.chunk_hash AND x.bytes=c.bytes AND x.recorded_ms<=e.recorded_ms)));
