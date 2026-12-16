SELECT m.model_id,m.revision_no,m.manifest_ref,m.manifest_hash,
       w.weights_ref,w.weights_hash,w.weights_bytes,w.bound_ms
FROM model_revision m JOIN model_weight_binding w USING(owner_id,model_id,revision_no)
JOIN cas_ref manifest ON manifest.owner_id=m.owner_id AND manifest.scope_kind=0
 AND manifest.scope_id='global' AND manifest.namespace='model'
 AND manifest.object_id=m.manifest_ref AND manifest.blob_hash=m.manifest_hash
 AND manifest.deleted_ms IS NULL
JOIN cas_ref weight ON weight.owner_id=w.owner_id AND weight.scope_kind=w.scope_kind
 AND weight.scope_id=w.scope_id AND weight.namespace=w.namespace
 AND weight.object_id=w.weights_ref AND weight.blob_hash=w.weights_hash
 AND weight.deleted_ms IS NULL
JOIN cas_blob bytes ON bytes.hash=weight.blob_hash AND bytes.bytes=w.weights_bytes
WHERE m.owner_id=?1 AND (m.model_id,m.revision_no)>(?2,?3)
ORDER BY m.model_id,m.revision_no LIMIT ?4;
