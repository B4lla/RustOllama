SELECT
 (SELECT count(*) FROM node_identity_epoch n WHERE NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=n.owner_id)
 OR (n.epoch>1 AND NOT EXISTS(SELECT 1 FROM node_identity_epoch p WHERE p.owner_id=n.owner_id AND p.node_id=n.node_id AND p.epoch=n.epoch-1 AND p.revoked_ms<=n.paired_ms)))
 +
 (SELECT count(*) FROM node_inventory_revision i JOIN node_identity_epoch n USING(owner_id,node_id,epoch)
 WHERE i.observed_ms<n.paired_ms OR i.observed_ms>=n.expires_ms OR (n.revoked_ms IS NOT NULL AND i.observed_ms>n.revoked_ms)
 OR (i.revision_no>1 AND NOT EXISTS(SELECT 1 FROM node_inventory_seal p WHERE p.owner_id=i.owner_id AND p.node_id=i.node_id AND p.epoch=i.epoch AND p.revision_no=i.revision_no-1 AND p.sealed_ms<=i.observed_ms)))
 +
 (SELECT count(*) FROM node_inventory_seal s JOIN node_inventory_revision i USING(owner_id,node_id,epoch,revision_no) JOIN node_identity_epoch n USING(owner_id,node_id,epoch)
 WHERE s.sealed_ms<i.observed_ms OR s.sealed_ms>=n.expires_ms OR (n.revoked_ms IS NOT NULL AND s.sealed_ms>n.revoked_ms))
 +
 (SELECT count(*) FROM resource_lease r JOIN node_memory_domain d ON d.owner_id=r.owner_id AND d.node_id=r.node_id AND d.epoch=r.epoch AND d.revision_no=r.inventory_no AND d.domain_id=r.domain_id
 JOIN node_identity_epoch n ON n.owner_id=r.owner_id AND n.node_id=r.node_id AND n.epoch=r.epoch
 LEFT JOIN node_inventory_seal s ON s.owner_id=r.owner_id AND s.node_id=r.node_id AND s.epoch=r.epoch AND s.revision_no=r.inventory_no
 WHERE s.sealed_ms IS NULL OR s.sealed_ms>r.acquired_ms OR r.expires_ms>n.expires_ms OR (n.revoked_ms IS NOT NULL AND r.acquired_ms>n.revoked_ms) OR d.reservable_bytes IS NULL OR r.bytes>d.reservable_bytes)
 +
 (SELECT count(*) FROM (SELECT r.owner_id,r.node_id,r.domain_id FROM resource_lease r JOIN node_memory_domain d ON d.owner_id=r.owner_id AND d.node_id=r.node_id AND d.epoch=r.epoch AND d.revision_no=r.inventory_no AND d.domain_id=r.domain_id WHERE r.released_ms IS NULL GROUP BY r.owner_id,r.node_id,r.domain_id HAVING sum(r.bytes)>min(d.reservable_bytes)))
 +
 (SELECT count(*) FROM (SELECT owner_id,node_id FROM resource_lease WHERE released_ms IS NULL GROUP BY owner_id,node_id HAVING min(epoch)<>max(epoch) OR min(inventory_no)<>max(inventory_no)));
