SELECT
 (SELECT count(*) FROM project_root_revision r WHERE (r.revision_no=1 AND r.retired=1) OR (r.revision_no>1 AND NOT EXISTS(SELECT 1 FROM project_root_revision p WHERE p.owner_id=r.owner_id AND p.project_id=r.project_id AND p.root_id=r.root_id AND p.revision_no=r.revision_no-1 AND p.retired=0 AND p.root_identity_hash=r.root_identity_hash AND p.recorded_ms<=r.recorded_ms)))
 +
 (SELECT count(*) FROM workspace_delta d JOIN workspace_revision b ON b.owner_id=d.owner_id AND b.workspace_id=d.workspace_id AND b.revision_id=d.base_revision JOIN workspace_revision t ON t.owner_id=d.owner_id AND t.workspace_id=d.workspace_id AND t.revision_id=d.target_revision WHERE b.epoch<>t.epoch OR b.seq>=t.seq OR t.created_ms>d.created_ms)
 +
 (SELECT count(*) FROM workspace_snapshot_lease l JOIN workspace_revision w USING(owner_id,workspace_id,revision_id) JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch WHERE l.acquired_ms<w.created_ms OR l.acquired_ms<n.paired_ms OR l.expires_ms>n.expires_ms OR (n.revoked_ms IS NOT NULL AND l.acquired_ms>n.revoked_ms))
 +
 (SELECT count(*) FROM workspace_transfer_receipt r JOIN workspace_snapshot_lease l USING(owner_id,snapshot_id) JOIN workspace_revision w USING(owner_id,workspace_id,revision_id) WHERE r.recorded_ms<l.acquired_ms OR r.bytes_received>l.bytes OR (l.released_ms IS NOT NULL AND r.recorded_ms>l.released_ms) OR (r.status='verified' AND (r.manifest_hash<>w.manifest_hash OR r.recorded_ms>=l.expires_ms)))
 +
 (SELECT count(*) FROM patch_bundle p JOIN workspace_snapshot_lease l USING(owner_id,snapshot_id) LEFT JOIN workspace_transfer_receipt r USING(owner_id,snapshot_id) WHERE r.status IS NOT 'verified' OR r.recorded_ms>p.created_ms OR p.created_ms>=l.expires_ms OR (l.released_ms IS NOT NULL AND p.created_ms>l.released_ms))
 +
 (SELECT count(*) FROM patch_review v JOIN patch_bundle p USING(owner_id,workspace_id,patch_id) WHERE p.created_ms>v.recorded_ms)
 +
 (SELECT count(*) FROM patch_apply_intent i JOIN patch_review v USING(owner_id,workspace_id,patch_id) JOIN patch_bundle p USING(owner_id,workspace_id,patch_id) JOIN tool_call_intent t ON t.owner_id=i.owner_id AND t.call_id=i.call_id WHERE v.decision<>'accepted' OR i.expected_revision<>p.base_revision OR i.recorded_ms<v.recorded_ms OR i.recorded_ms>=t.deadline_ms OR t.action<>'write' OR t.args_hash<>p.patch_hash OR t.target_hash<>p.precondition_hash OR NOT EXISTS(SELECT 1 FROM tool_call_event e WHERE e.owner_id=t.owner_id AND e.call_id=t.call_id AND e.state='dispatch_intent' AND e.recorded_ms<=i.recorded_ms))
 +
 (SELECT count(*) FROM patch_apply_receipt r JOIN patch_apply_intent i USING(owner_id,workspace_id,patch_id) JOIN tool_call_status s ON s.owner_id=i.owner_id AND s.call_id=i.call_id WHERE r.recorded_ms<i.recorded_ms OR (r.status='applied' AND (s.state<>'succeeded' OR NOT EXISTS(SELECT 1 FROM workspace_revision w WHERE w.owner_id=r.owner_id AND w.workspace_id=r.workspace_id AND w.revision_id=r.result_revision AND w.parent_id=i.expected_revision AND w.created_ms>=i.recorded_ms AND w.created_ms<=r.recorded_ms))) OR (r.status<>'applied' AND s.state NOT IN ('failed','cancelled')));
