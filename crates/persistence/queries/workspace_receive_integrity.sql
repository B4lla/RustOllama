SELECT
 (SELECT count(*) FROM workspace_receive_plan p JOIN workspace_manifest_binding b USING(owner_id,workspace_id,revision_id)
 JOIN workspace_revision w USING(owner_id,workspace_id,revision_id) JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id,workspace_id,revision_id)
 WHERE p.project_id<>b.project_id OR p.root_id<>b.root_id OR p.root_revision<>b.root_revision OR p.manifest_hash<>w.manifest_hash OR s.bytes<>b.total_bytes
 OR (s.released_ms IS NOT NULL AND (p.created_ms>s.released_ms OR EXISTS(SELECT 1 FROM workspace_receive_chunk c WHERE c.owner_id=p.owner_id AND c.snapshot_id=p.snapshot_id AND c.recorded_ms>s.released_ms) OR EXISTS(SELECT 1 FROM workspace_receive_end e WHERE e.owner_id=p.owner_id AND e.snapshot_id=p.snapshot_id AND e.outcome='verified_local' AND e.recorded_ms>s.released_ms)))
 OR p.blob_count<>(SELECT count(DISTINCT f.file_hash) FROM workspace_manifest_file f WHERE f.owner_id=p.owner_id AND f.workspace_id=p.workspace_id AND f.revision_id=p.revision_id)
 OR p.blob_count<>(SELECT count(*) FROM workspace_receive_blob x WHERE x.owner_id=p.owner_id AND x.snapshot_id=p.snapshot_id)
 OR p.chunk_count<>coalesce((SELECT sum(x.chunk_count) FROM workspace_receive_blob x WHERE x.owner_id=p.owner_id AND x.snapshot_id=p.snapshot_id),0)
 OR p.receive_bytes<>coalesce((SELECT sum(x.bytes) FROM workspace_receive_blob x WHERE x.owner_id=p.owner_id AND x.snapshot_id=p.snapshot_id AND x.reuse=0),0))
 + (SELECT count(*) FROM workspace_receive_blob b JOIN workspace_receive_plan p USING(owner_id,snapshot_id,workspace_id,revision_id)
 JOIN workspace_manifest_file f ON f.owner_id=b.owner_id AND f.workspace_id=b.workspace_id AND f.revision_id=b.revision_id AND f.ordinal=b.file_ordinal
 WHERE b.file_hash<>f.file_hash OR b.bytes<>f.bytes OR b.chunk_count<>CASE WHEN b.reuse=1 OR b.bytes=0 THEN 0 ELSE 1+(b.bytes-1)/p.chunk_bytes END)
 + (SELECT count(*) FROM workspace_receive_chunk c JOIN workspace_receive_blob b USING(owner_id,snapshot_id,file_ordinal,workspace_id)
 JOIN workspace_receive_plan p USING(owner_id,snapshot_id,workspace_id,revision_id) JOIN cas_blob z ON z.hash=c.chunk_hash
 WHERE b.reuse<>0 OR c.chunk_no>=b.chunk_count OR c.bytes<>min(p.chunk_bytes,b.bytes-c.chunk_no*p.chunk_bytes) OR c.bytes<>z.bytes OR c.recorded_ms<p.created_ms)
 + (SELECT count(*) FROM workspace_receive_end e JOIN workspace_receive_plan p USING(owner_id,snapshot_id)
 WHERE e.plan_hash<>p.plan_hash OR e.recorded_ms<p.created_ms OR (e.outcome='verified_local' AND (p.chunk_count<>(SELECT count(*) FROM workspace_receive_chunk c WHERE c.owner_id=p.owner_id AND c.snapshot_id=p.snapshot_id) OR p.receive_bytes<>coalesce((SELECT sum(c.bytes) FROM workspace_receive_chunk c WHERE c.owner_id=p.owner_id AND c.snapshot_id=p.snapshot_id),0)))
 OR EXISTS(SELECT 1 FROM workspace_receive_chunk c WHERE c.owner_id=e.owner_id AND c.snapshot_id=e.snapshot_id AND c.recorded_ms>e.recorded_ms));
