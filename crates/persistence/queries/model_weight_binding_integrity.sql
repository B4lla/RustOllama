SELECT count(*) FROM model_weight_binding w
LEFT JOIN model_revision m ON m.owner_id=w.owner_id AND m.model_id=w.model_id AND m.revision_no=w.revision_no
LEFT JOIN cas_ref r ON r.owner_id=w.owner_id AND r.scope_kind=w.scope_kind AND r.scope_id=w.scope_id
 AND r.namespace=w.namespace AND r.object_id=w.weights_ref AND r.blob_hash=w.weights_hash
LEFT JOIN cas_blob b ON b.hash=w.weights_hash
WHERE m.owner_id IS NULL OR r.owner_id IS NULL OR b.hash IS NULL
 OR w.scope_kind<>0 OR w.scope_id<>'global' OR w.namespace<>'model'
 OR w.weights_ref=m.manifest_ref OR r.deleted_ms IS NOT NULL
 OR w.bound_ms<m.created_ms OR w.bound_ms<r.created_ms
 OR w.weights_bytes<>b.bytes OR w.weights_bytes<25
 OR length(w.weights_hash)<>32 OR w.weights_hash=zeroblob(32);
