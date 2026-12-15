-- F09: references and searchable-source metadata, never raw attachment/text.
-- FTS text cache is separate and disposable; plaintext is not put in state.sqlite3.
CREATE TABLE attachment_record (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 1 AND 3), scope_id TEXT NOT NULL,
 attachment_id TEXT NOT NULL CHECK(length(attachment_id) BETWEEN 1 AND 128 AND attachment_id NOT GLOB '*[^a-zA-Z0-9_-]*'), namespace TEXT NOT NULL DEFAULT 'attachment' CHECK(namespace='attachment'),
 object_ref TEXT NOT NULL, content_hash BLOB NOT NULL CHECK(length(content_hash)=32), bytes INTEGER NOT NULL CHECK(bytes>=0),
 media_kind TEXT NOT NULL CHECK(media_kind IN ('text','code','log','pdf','image','binary')),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0), revoked_ms INTEGER CHECK(revoked_ms>=created_ms),
 PRIMARY KEY(owner_id,scope_kind,scope_id,attachment_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,object_ref,content_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE attachment_derivative (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, attachment_id TEXT NOT NULL,
 derivative_id TEXT NOT NULL CHECK(length(derivative_id) BETWEEN 1 AND 128 AND derivative_id NOT GLOB '*[^a-zA-Z0-9_-]*'), kind TEXT NOT NULL CHECK(kind IN ('thumbnail','extracted_text','ocr','caption')),
 namespace TEXT NOT NULL DEFAULT 'attachment' CHECK(namespace='attachment'), object_ref TEXT NOT NULL, content_hash BLOB NOT NULL CHECK(length(content_hash)=32),
 extractor_hash BLOB NOT NULL CHECK(length(extractor_hash)=32), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,attachment_id,derivative_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,attachment_id) REFERENCES attachment_record(owner_id,scope_kind,scope_id,attachment_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,object_ref,content_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE retrieval_source_revision (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 1 AND 3), scope_id TEXT NOT NULL,
 source_id TEXT NOT NULL CHECK(length(source_id) BETWEEN 1 AND 128 AND source_id NOT GLOB '*[^a-zA-Z0-9_-]*'), revision_no INTEGER NOT NULL CHECK(revision_no>0),
 attachment_id TEXT NOT NULL, derivative_id TEXT,
 source_hash BLOB NOT NULL CHECK(length(source_hash)=32), workspace_revision_hash BLOB NOT NULL CHECK(length(workspace_revision_hash)=32), bytes INTEGER NOT NULL CHECK(bytes>=0),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,source_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,scope_id,attachment_id) REFERENCES attachment_record(owner_id,scope_kind,scope_id,attachment_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,attachment_id,derivative_id) REFERENCES attachment_derivative(owner_id,scope_kind,scope_id,attachment_id,derivative_id)
) STRICT;
CREATE TABLE retrieval_chunk (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, source_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 ordinal INTEGER NOT NULL CHECK(ordinal>0), start_byte INTEGER NOT NULL CHECK(start_byte>=0), end_byte INTEGER NOT NULL CHECK(end_byte>start_byte),
 start_line INTEGER NOT NULL CHECK(start_line>0), end_line INTEGER NOT NULL CHECK(end_line>=start_line),
 chunk_hash BLOB NOT NULL CHECK(length(chunk_hash)=32),
 PRIMARY KEY(owner_id,scope_kind,scope_id,source_id,revision_no,ordinal),
 FOREIGN KEY(owner_id,scope_kind,scope_id,source_id,revision_no) REFERENCES retrieval_source_revision(owner_id,scope_kind,scope_id,source_id,revision_no)
) STRICT;
CREATE TABLE retrieval_source_seal (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, source_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 sealed_ms INTEGER NOT NULL CHECK(sealed_ms>=0), chunk_count INTEGER NOT NULL CHECK(chunk_count>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,source_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,scope_id,source_id,revision_no) REFERENCES retrieval_source_revision(owner_id,scope_kind,scope_id,source_id,revision_no)
) STRICT;
CREATE VIEW retrieval_current_source AS
 SELECT r.owner_id,r.scope_kind,r.scope_id,r.source_id,r.revision_no,r.source_hash,r.workspace_revision_hash,r.bytes
 FROM retrieval_source_revision r JOIN retrieval_source_seal z USING(owner_id,scope_kind,scope_id,source_id,revision_no)
 JOIN attachment_record a USING(owner_id,scope_kind,scope_id,attachment_id)
 JOIN owner_preference_scope s ON s.owner_id=r.owner_id AND s.kind=r.scope_kind AND s.id=r.scope_id
 WHERE a.revoked_ms IS NULL AND s.live=1 AND r.revision_no=(SELECT max(p.revision_no) FROM retrieval_source_revision p WHERE p.owner_id=r.owner_id AND p.scope_kind=r.scope_kind AND p.scope_id=r.scope_id AND p.source_id=r.source_id);
CREATE TRIGGER attachment_birth BEFORE INSERT ON attachment_record
WHEN NEW.revoked_ms IS NOT NULL OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR EXISTS(SELECT 1 FROM attachment_record WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND attachment_id=NEW.attachment_id)
 OR NOT EXISTS(SELECT 1 FROM cas_ref c JOIN cas_blob b ON b.hash=c.blob_hash WHERE c.owner_id=NEW.owner_id AND c.scope_kind=NEW.scope_kind AND c.scope_id=NEW.scope_id AND c.namespace=NEW.namespace AND c.object_id=NEW.object_ref AND c.blob_hash=NEW.content_hash AND b.bytes=NEW.bytes AND c.created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'attachment unavailable'); END;
CREATE TRIGGER attachment_revoke_only BEFORE UPDATE ON attachment_record
WHEN OLD.revoked_ms IS NOT NULL OR NEW.revoked_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id OR NEW.attachment_id<>OLD.attachment_id OR NEW.namespace<>OLD.namespace OR NEW.object_ref<>OLD.object_ref OR NEW.content_hash<>OLD.content_hash OR NEW.bytes<>OLD.bytes OR NEW.media_kind<>OLD.media_kind OR NEW.created_ms<>OLD.created_ms
 OR EXISTS(SELECT 1 FROM retrieval_source_revision r LEFT JOIN retrieval_source_seal z USING(owner_id,scope_kind,scope_id,source_id,revision_no) WHERE r.owner_id=OLD.owner_id AND r.scope_kind=OLD.scope_kind AND r.scope_id=OLD.scope_id AND r.attachment_id=OLD.attachment_id AND (r.created_ms>NEW.revoked_ms OR z.sealed_ms>NEW.revoked_ms))
 OR EXISTS(SELECT 1 FROM attachment_derivative d WHERE d.owner_id=OLD.owner_id AND d.scope_kind=OLD.scope_kind AND d.scope_id=OLD.scope_id AND d.attachment_id=OLD.attachment_id AND d.created_ms>NEW.revoked_ms)
BEGIN SELECT RAISE(ABORT,'attachment revocation unavailable'); END;
CREATE TRIGGER attachment_no_delete BEFORE DELETE ON attachment_record BEGIN SELECT RAISE(ABORT,'attachment identity retained'); END;
CREATE TRIGGER attachment_derivative_birth BEFORE INSERT ON attachment_derivative
WHEN NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR NOT EXISTS(SELECT 1 FROM attachment_record a JOIN cas_ref c ON c.owner_id=a.owner_id AND c.scope_kind=a.scope_kind AND c.scope_id=a.scope_id
 WHERE a.owner_id=NEW.owner_id AND a.scope_kind=NEW.scope_kind AND a.scope_id=NEW.scope_id AND a.attachment_id=NEW.attachment_id AND a.revoked_ms IS NULL AND a.created_ms<=NEW.created_ms
 AND c.namespace=NEW.namespace AND c.object_id=NEW.object_ref AND c.blob_hash=NEW.content_hash AND c.created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'derivative unavailable'); END;
CREATE TRIGGER retrieval_source_birth BEFORE INSERT ON retrieval_source_revision
WHEN NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR NEW.revision_no<>coalesce((SELECT max(revision_no) FROM retrieval_source_revision WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND source_id=NEW.source_id),0)+1
 OR (NEW.revision_no>1 AND NOT EXISTS(SELECT 1 FROM retrieval_source_seal z WHERE z.owner_id=NEW.owner_id AND z.scope_kind=NEW.scope_kind AND z.scope_id=NEW.scope_id AND z.source_id=NEW.source_id AND z.revision_no=NEW.revision_no-1 AND z.sealed_ms<=NEW.created_ms))
 OR NOT EXISTS(SELECT 1 FROM attachment_record a JOIN cas_blob b ON b.hash=NEW.source_hash LEFT JOIN attachment_derivative d ON d.owner_id=a.owner_id AND d.scope_kind=a.scope_kind AND d.scope_id=a.scope_id AND d.attachment_id=a.attachment_id AND d.derivative_id=NEW.derivative_id
 WHERE a.owner_id=NEW.owner_id AND a.scope_kind=NEW.scope_kind AND a.scope_id=NEW.scope_id AND a.attachment_id=NEW.attachment_id AND a.revoked_ms IS NULL AND a.created_ms<=NEW.created_ms AND b.bytes=NEW.bytes
 AND ((NEW.derivative_id IS NULL AND a.content_hash=NEW.source_hash AND a.media_kind IN ('text','code','log')) OR (d.kind IN ('extracted_text','ocr','caption') AND d.content_hash=NEW.source_hash AND d.created_ms<=NEW.created_ms)))
BEGIN SELECT RAISE(ABORT,'retrieval source unavailable'); END;
CREATE TRIGGER retrieval_chunk_birth BEFORE INSERT ON retrieval_chunk
WHEN EXISTS(SELECT 1 FROM retrieval_source_seal WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND source_id=NEW.source_id AND revision_no=NEW.revision_no)
 OR NEW.ordinal<>coalesce((SELECT max(ordinal) FROM retrieval_chunk WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND source_id=NEW.source_id AND revision_no=NEW.revision_no),0)+1
 OR NOT EXISTS(SELECT 1 FROM retrieval_source_revision r JOIN attachment_record a USING(owner_id,scope_kind,scope_id,attachment_id)
 WHERE r.owner_id=NEW.owner_id AND r.scope_kind=NEW.scope_kind AND r.scope_id=NEW.scope_id AND r.source_id=NEW.source_id AND r.revision_no=NEW.revision_no AND NEW.end_byte<=r.bytes AND a.revoked_ms IS NULL)
 OR EXISTS(SELECT 1 FROM retrieval_chunk c WHERE c.owner_id=NEW.owner_id AND c.scope_kind=NEW.scope_kind AND c.scope_id=NEW.scope_id AND c.source_id=NEW.source_id AND c.revision_no=NEW.revision_no AND c.ordinal=NEW.ordinal-1 AND (c.end_byte>NEW.start_byte OR c.end_line>NEW.start_line))
BEGIN SELECT RAISE(ABORT,'chunk unavailable'); END;
CREATE TRIGGER retrieval_seal_birth BEFORE INSERT ON retrieval_source_seal
WHEN NEW.chunk_count<>(SELECT count(*) FROM retrieval_chunk WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND source_id=NEW.source_id AND revision_no=NEW.revision_no)
 OR NOT EXISTS(SELECT 1 FROM retrieval_source_revision r JOIN attachment_record a USING(owner_id,scope_kind,scope_id,attachment_id)
 WHERE r.owner_id=NEW.owner_id AND r.scope_kind=NEW.scope_kind AND r.scope_id=NEW.scope_id AND r.source_id=NEW.source_id AND r.revision_no=NEW.revision_no AND r.created_ms<=NEW.sealed_ms AND a.revoked_ms IS NULL AND (r.bytes=0 OR NEW.chunk_count>0))
BEGIN SELECT RAISE(ABORT,'retrieval seal unavailable'); END;
CREATE TRIGGER attachment_derivative_duplicate BEFORE INSERT ON attachment_derivative WHEN EXISTS(SELECT 1 FROM attachment_derivative t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.attachment_id=NEW.attachment_id AND t.derivative_id=NEW.derivative_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER attachment_derivative_no_update BEFORE UPDATE ON attachment_derivative BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER attachment_derivative_no_delete BEFORE DELETE ON attachment_derivative BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER retrieval_source_revision_duplicate BEFORE INSERT ON retrieval_source_revision WHEN EXISTS(SELECT 1 FROM retrieval_source_revision t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.source_id=NEW.source_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER retrieval_source_revision_no_update BEFORE UPDATE ON retrieval_source_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER retrieval_source_revision_no_delete BEFORE DELETE ON retrieval_source_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER retrieval_chunk_duplicate BEFORE INSERT ON retrieval_chunk WHEN EXISTS(SELECT 1 FROM retrieval_chunk t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.source_id=NEW.source_id AND t.revision_no=NEW.revision_no AND t.ordinal=NEW.ordinal) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER retrieval_chunk_no_update BEFORE UPDATE ON retrieval_chunk BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER retrieval_chunk_no_delete BEFORE DELETE ON retrieval_chunk BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER retrieval_source_seal_duplicate BEFORE INSERT ON retrieval_source_seal WHEN EXISTS(SELECT 1 FROM retrieval_source_seal t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.source_id=NEW.source_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER retrieval_source_seal_no_update BEFORE UPDATE ON retrieval_source_seal BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER retrieval_source_seal_no_delete BEFORE DELETE ON retrieval_source_seal BEGIN SELECT RAISE(ABORT,'record retained'); END;
