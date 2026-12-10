-- F18/F19/F21: recorded node identities and observations, not pairing,
-- authenticated transport, measured capacity or permission to launch work.
CREATE TABLE node_identity_epoch (
 owner_id TEXT NOT NULL, node_id TEXT NOT NULL CHECK(length(node_id) BETWEEN 1 AND 128 AND node_id NOT GLOB '*[^a-zA-Z0-9_-]*'), epoch INTEGER NOT NULL CHECK(epoch>0),
 spki_hash BLOB NOT NULL CHECK(length(spki_hash)=32), review_ref TEXT NOT NULL CHECK(length(review_ref) BETWEEN 1 AND 128 AND review_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), paired_ms INTEGER NOT NULL CHECK(paired_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(expires_ms>paired_ms), revoked_ms INTEGER CHECK(revoked_ms>=paired_ms),
 PRIMARY KEY(owner_id,node_id,epoch), UNIQUE(owner_id,spki_hash)
) STRICT;
CREATE UNIQUE INDEX node_identity_live ON node_identity_epoch(owner_id,node_id) WHERE revoked_ms IS NULL;
CREATE TABLE node_inventory_revision (
 owner_id TEXT NOT NULL, node_id TEXT NOT NULL, epoch INTEGER NOT NULL, revision_no INTEGER NOT NULL CHECK(revision_no>0),
 boot_id TEXT NOT NULL CHECK(length(boot_id) BETWEEN 1 AND 128 AND boot_id NOT GLOB '*[^a-zA-Z0-9_-]*'), inventory_hash BLOB NOT NULL CHECK(length(inventory_hash)=32), observed_ms INTEGER NOT NULL CHECK(observed_ms>=0),
 PRIMARY KEY(owner_id,node_id,epoch,revision_no),
 FOREIGN KEY(owner_id,node_id,epoch) REFERENCES node_identity_epoch(owner_id,node_id,epoch)
) STRICT;
CREATE TABLE node_memory_domain (
 owner_id TEXT NOT NULL, node_id TEXT NOT NULL, epoch INTEGER NOT NULL, revision_no INTEGER NOT NULL,
 domain_id TEXT NOT NULL CHECK(length(domain_id) BETWEEN 1 AND 128 AND domain_id NOT GLOB '*[^a-zA-Z0-9_-]*'), kind TEXT NOT NULL CHECK(kind IN ('system','dedicated','shared','unknown')),
 installed_bytes INTEGER CHECK(installed_bytes>=0), available_bytes INTEGER CHECK(available_bytes>=0),
 reservable_bytes INTEGER CHECK(reservable_bytes>=0), observation TEXT NOT NULL CHECK(observation IN ('measured','estimated','unknown')),
 PRIMARY KEY(owner_id,node_id,epoch,revision_no,domain_id),
 FOREIGN KEY(owner_id,node_id,epoch,revision_no) REFERENCES node_inventory_revision(owner_id,node_id,epoch,revision_no),
 CHECK(installed_bytes IS NULL OR available_bytes IS NULL OR available_bytes<=installed_bytes),
 CHECK(reservable_bytes IS NULL OR (observation='measured' AND available_bytes IS NOT NULL AND reservable_bytes<=available_bytes)),
 CHECK(observation<>'unknown' OR (available_bytes IS NULL AND reservable_bytes IS NULL))
) STRICT;
CREATE TABLE node_device (
 owner_id TEXT NOT NULL, node_id TEXT NOT NULL, epoch INTEGER NOT NULL, revision_no INTEGER NOT NULL,
 device_id TEXT NOT NULL CHECK(length(device_id) BETWEEN 1 AND 128 AND device_id NOT GLOB '*[^a-zA-Z0-9_-]*'), domain_id TEXT, kind TEXT NOT NULL CHECK(kind IN ('cpu','gpu','npu','other')),
 capability_hash BLOB NOT NULL CHECK(length(capability_hash)=32),
 PRIMARY KEY(owner_id,node_id,epoch,revision_no,device_id),
 FOREIGN KEY(owner_id,node_id,epoch,revision_no) REFERENCES node_inventory_revision(owner_id,node_id,epoch,revision_no),
 FOREIGN KEY(owner_id,node_id,epoch,revision_no,domain_id) REFERENCES node_memory_domain(owner_id,node_id,epoch,revision_no,domain_id)
) STRICT;
CREATE TABLE node_inventory_seal (
 owner_id TEXT NOT NULL, node_id TEXT NOT NULL, epoch INTEGER NOT NULL, revision_no INTEGER NOT NULL,
 sealed_ms INTEGER NOT NULL CHECK(sealed_ms>=0),
 PRIMARY KEY(owner_id,node_id,epoch,revision_no),
 FOREIGN KEY(owner_id,node_id,epoch,revision_no) REFERENCES node_inventory_revision(owner_id,node_id,epoch,revision_no)
) STRICT;
CREATE TABLE resource_lease (
 owner_id TEXT NOT NULL, lease_id TEXT NOT NULL CHECK(length(lease_id) BETWEEN 1 AND 128 AND lease_id NOT GLOB '*[^a-zA-Z0-9_-]*'), node_id TEXT NOT NULL, epoch INTEGER NOT NULL, inventory_no INTEGER NOT NULL,
 domain_id TEXT NOT NULL, work_ref TEXT NOT NULL CHECK(length(work_ref) BETWEEN 1 AND 128 AND work_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), kind TEXT NOT NULL CHECK(kind IN ('inference','agent','test','transfer')),
 bytes INTEGER NOT NULL CHECK(bytes>0), acquired_ms INTEGER NOT NULL CHECK(acquired_ms>=0), expires_ms INTEGER NOT NULL CHECK(expires_ms>acquired_ms),
 released_ms INTEGER CHECK(released_ms>=acquired_ms), release_evidence BLOB CHECK(length(release_evidence)=32),
 PRIMARY KEY(owner_id,lease_id),
 FOREIGN KEY(owner_id,node_id,epoch,inventory_no,domain_id) REFERENCES node_memory_domain(owner_id,node_id,epoch,revision_no,domain_id),
 CHECK((released_ms IS NULL)=(release_evidence IS NULL))
) STRICT;
CREATE INDEX resource_lease_held ON resource_lease(owner_id,node_id,domain_id) WHERE released_ms IS NULL;
CREATE TRIGGER node_identity_birth BEFORE INSERT ON node_identity_epoch
WHEN NEW.revoked_ms IS NOT NULL OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR NEW.epoch<>coalesce((SELECT max(epoch) FROM node_identity_epoch WHERE owner_id=NEW.owner_id AND node_id=NEW.node_id),0)+1
 OR EXISTS(SELECT 1 FROM node_identity_epoch n WHERE n.owner_id=NEW.owner_id AND (n.spki_hash=NEW.spki_hash OR (n.node_id=NEW.node_id AND (n.revoked_ms IS NULL OR n.revoked_ms>NEW.paired_ms))))
BEGIN SELECT RAISE(ABORT,'node epoch unavailable'); END;
CREATE TRIGGER node_identity_revoke BEFORE UPDATE ON node_identity_epoch
WHEN OLD.revoked_ms IS NOT NULL OR NEW.revoked_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.node_id<>OLD.node_id OR NEW.epoch<>OLD.epoch OR NEW.spki_hash<>OLD.spki_hash OR NEW.review_ref<>OLD.review_ref OR NEW.paired_ms<>OLD.paired_ms OR NEW.expires_ms<>OLD.expires_ms
 OR EXISTS(SELECT 1 FROM node_inventory_revision i LEFT JOIN node_inventory_seal s USING(owner_id,node_id,epoch,revision_no) WHERE i.owner_id=OLD.owner_id AND i.node_id=OLD.node_id AND i.epoch=OLD.epoch AND (i.observed_ms>NEW.revoked_ms OR s.sealed_ms>NEW.revoked_ms))
 OR EXISTS(SELECT 1 FROM resource_lease r WHERE r.owner_id=OLD.owner_id AND r.node_id=OLD.node_id AND r.epoch=OLD.epoch AND r.acquired_ms>NEW.revoked_ms)
BEGIN SELECT RAISE(ABORT,'node revocation unavailable'); END;
CREATE TRIGGER node_identity_no_delete BEFORE DELETE ON node_identity_epoch BEGIN SELECT RAISE(ABORT,'node epoch retained'); END;
CREATE TRIGGER node_inventory_birth BEFORE INSERT ON node_inventory_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM node_inventory_revision WHERE owner_id=NEW.owner_id AND node_id=NEW.node_id AND epoch=NEW.epoch),0)+1
 OR NOT EXISTS(SELECT 1 FROM node_identity_epoch n WHERE n.owner_id=NEW.owner_id AND n.node_id=NEW.node_id AND n.epoch=NEW.epoch AND n.revoked_ms IS NULL AND n.paired_ms<=NEW.observed_ms AND NEW.observed_ms<n.expires_ms)
 OR (NEW.revision_no>1 AND NOT EXISTS(SELECT 1 FROM node_inventory_seal s WHERE s.owner_id=NEW.owner_id AND s.node_id=NEW.node_id AND s.epoch=NEW.epoch AND s.revision_no=NEW.revision_no-1 AND s.sealed_ms<=NEW.observed_ms))
BEGIN SELECT RAISE(ABORT,'inventory unavailable'); END;
CREATE TRIGGER node_memory_domain_birth BEFORE INSERT ON node_memory_domain
WHEN EXISTS(SELECT 1 FROM node_inventory_seal s WHERE s.owner_id=NEW.owner_id AND s.node_id=NEW.node_id AND s.epoch=NEW.epoch AND s.revision_no=NEW.revision_no)
BEGIN SELECT RAISE(ABORT,'inventory sealed'); END;
CREATE TRIGGER node_device_birth BEFORE INSERT ON node_device
WHEN EXISTS(SELECT 1 FROM node_inventory_seal s WHERE s.owner_id=NEW.owner_id AND s.node_id=NEW.node_id AND s.epoch=NEW.epoch AND s.revision_no=NEW.revision_no)
BEGIN SELECT RAISE(ABORT,'inventory sealed'); END;
CREATE TRIGGER node_inventory_seal_birth BEFORE INSERT ON node_inventory_seal
WHEN NOT EXISTS(SELECT 1 FROM node_inventory_revision i JOIN node_identity_epoch n USING(owner_id,node_id,epoch) WHERE i.owner_id=NEW.owner_id AND i.node_id=NEW.node_id AND i.epoch=NEW.epoch AND i.revision_no=NEW.revision_no AND n.revoked_ms IS NULL AND i.observed_ms<=NEW.sealed_ms AND NEW.sealed_ms<n.expires_ms)
BEGIN SELECT RAISE(ABORT,'inventory seal unavailable'); END;
-- An expired lease is still held until release evidence is recorded. Any
-- outstanding lease of a different epoch/inventory blocks admission on this node.
CREATE TRIGGER resource_lease_birth BEFORE INSERT ON resource_lease
WHEN NEW.released_ms IS NOT NULL OR EXISTS(SELECT 1 FROM resource_lease WHERE owner_id=NEW.owner_id AND lease_id=NEW.lease_id)
 OR EXISTS(SELECT 1 FROM resource_lease r WHERE r.owner_id=NEW.owner_id AND r.node_id=NEW.node_id AND r.released_ms IS NULL AND (r.epoch<>NEW.epoch OR r.inventory_no<>NEW.inventory_no))
 OR NOT EXISTS(SELECT 1 FROM node_memory_domain d JOIN node_inventory_seal s USING(owner_id,node_id,epoch,revision_no) JOIN node_identity_epoch n USING(owner_id,node_id,epoch)
 WHERE d.owner_id=NEW.owner_id AND d.node_id=NEW.node_id AND d.epoch=NEW.epoch AND d.revision_no=NEW.inventory_no AND d.domain_id=NEW.domain_id AND n.revoked_ms IS NULL
 AND s.sealed_ms<=NEW.acquired_ms AND NEW.expires_ms<=n.expires_ms AND d.reservable_bytes IS NOT NULL
 AND d.revision_no=(SELECT max(i.revision_no) FROM node_inventory_revision i WHERE i.owner_id=d.owner_id AND i.node_id=d.node_id AND i.epoch=d.epoch)
 AND NEW.bytes<=d.reservable_bytes-coalesce((SELECT sum(r.bytes) FROM resource_lease r WHERE r.owner_id=d.owner_id AND r.node_id=d.node_id AND r.domain_id=d.domain_id AND r.released_ms IS NULL),0))
BEGIN SELECT RAISE(ABORT,'resource admission unavailable'); END;
CREATE TRIGGER resource_lease_release BEFORE UPDATE ON resource_lease
WHEN OLD.released_ms IS NOT NULL OR NEW.released_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.lease_id<>OLD.lease_id OR NEW.node_id<>OLD.node_id OR NEW.epoch<>OLD.epoch OR NEW.inventory_no<>OLD.inventory_no OR NEW.domain_id<>OLD.domain_id OR NEW.work_ref<>OLD.work_ref OR NEW.kind<>OLD.kind OR NEW.bytes<>OLD.bytes OR NEW.acquired_ms<>OLD.acquired_ms OR NEW.expires_ms<>OLD.expires_ms
BEGIN SELECT RAISE(ABORT,'resource release only'); END;
CREATE TRIGGER resource_lease_no_delete BEFORE DELETE ON resource_lease BEGIN SELECT RAISE(ABORT,'resource lease retained'); END;
CREATE TRIGGER node_inventory_revision_duplicate BEFORE INSERT ON node_inventory_revision WHEN EXISTS(SELECT 1 FROM node_inventory_revision t WHERE t.owner_id=NEW.owner_id AND t.node_id=NEW.node_id AND t.epoch=NEW.epoch AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER node_inventory_revision_no_update BEFORE UPDATE ON node_inventory_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER node_inventory_revision_no_delete BEFORE DELETE ON node_inventory_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER node_memory_domain_duplicate BEFORE INSERT ON node_memory_domain WHEN EXISTS(SELECT 1 FROM node_memory_domain t WHERE t.owner_id=NEW.owner_id AND t.node_id=NEW.node_id AND t.epoch=NEW.epoch AND t.revision_no=NEW.revision_no AND t.domain_id=NEW.domain_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER node_memory_domain_no_update BEFORE UPDATE ON node_memory_domain BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER node_memory_domain_no_delete BEFORE DELETE ON node_memory_domain BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER node_device_duplicate BEFORE INSERT ON node_device WHEN EXISTS(SELECT 1 FROM node_device t WHERE t.owner_id=NEW.owner_id AND t.node_id=NEW.node_id AND t.epoch=NEW.epoch AND t.revision_no=NEW.revision_no AND t.device_id=NEW.device_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER node_device_no_update BEFORE UPDATE ON node_device BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER node_device_no_delete BEFORE DELETE ON node_device BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER node_inventory_seal_duplicate BEFORE INSERT ON node_inventory_seal WHEN EXISTS(SELECT 1 FROM node_inventory_seal t WHERE t.owner_id=NEW.owner_id AND t.node_id=NEW.node_id AND t.epoch=NEW.epoch AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER node_inventory_seal_no_update BEFORE UPDATE ON node_inventory_seal BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER node_inventory_seal_no_delete BEFORE DELETE ON node_inventory_seal BEGIN SELECT RAISE(ABORT,'record retained'); END;
