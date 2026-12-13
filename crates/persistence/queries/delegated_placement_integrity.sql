SELECT count(*) FROM delegated_placement p
 JOIN delegated_attempt a USING(owner_id,run_id,task_id)
 JOIN delegated_task t USING(owner_id,run_id,task_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
 JOIN node_device d ON d.owner_id=p.owner_id AND d.node_id=p.node_id AND d.epoch=p.epoch AND d.revision_no=p.inventory_no AND d.device_id=p.device_id
 JOIN node_inventory_revision i ON i.owner_id=p.owner_id AND i.node_id=p.node_id AND i.epoch=p.epoch AND i.revision_no=p.inventory_no
 LEFT JOIN delegated_result r USING(owner_id,run_id,task_id)
 WHERE l.node_id<>p.node_id OR l.epoch<>p.epoch OR l.inventory_no<>p.inventory_no OR l.domain_id<>p.domain_id OR d.domain_id IS NOT p.domain_id OR d.capability_hash<>p.capability_hash
 OR i.observed_ms>a.reserved_ms OR a.reserved_ms-i.observed_ms>p.max_age_ms OR t.access<>'read_only' OR (r.result_ref IS NOT NULL AND (r.model_hash<>p.model_hash OR r.patch_hash IS NOT NULL));
