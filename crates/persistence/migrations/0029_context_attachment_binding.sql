-- F07/F09: session-local context items derived from one verified index chunk.
-- Legacy context attachments remain historical metadata, not readable bindings.
CREATE TABLE context_attachment_binding (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, item_id TEXT NOT NULL,
 scope_kind INTEGER NOT NULL DEFAULT 3 CHECK(scope_kind=3),
 source_id TEXT NOT NULL, source_revision INTEGER NOT NULL, ordinal INTEGER NOT NULL,
 PRIMARY KEY(owner_id,session_id,item_id),
 FOREIGN KEY(owner_id,session_id,item_id) REFERENCES context_item(owner_id,session_id,item_id),
 FOREIGN KEY(owner_id,scope_kind,session_id,source_id,source_revision,ordinal)
 REFERENCES retrieval_chunk(owner_id,scope_kind,scope_id,source_id,revision_no,ordinal),
 FOREIGN KEY(owner_id,scope_kind,session_id,source_id,source_revision)
 REFERENCES retrieval_workspace_binding(owner_id,scope_kind,scope_id,source_id,revision_no)
) STRICT;
CREATE VIEW context_attachment_current AS
 SELECT b.owner_id,b.session_id,b.item_id,b.source_id,b.source_revision,b.ordinal,
 r.source_hash,r.workspace_revision_hash,r.bytes AS source_bytes,
 i.content_ref,i.content_hash,i.bytes AS item_bytes
 FROM context_attachment_binding b
 JOIN context_item i ON i.owner_id=b.owner_id AND i.session_id=b.session_id AND i.item_id=b.item_id
 JOIN retrieval_bound_current_source r ON r.owner_id=b.owner_id AND r.scope_kind=b.scope_kind AND r.scope_id=b.session_id
 AND r.source_id=b.source_id AND r.revision_no=b.source_revision
 JOIN retrieval_chunk c ON c.owner_id=b.owner_id AND c.scope_kind=b.scope_kind AND c.scope_id=b.session_id
 AND c.source_id=b.source_id AND c.revision_no=b.source_revision AND c.ordinal=b.ordinal
 WHERE i.category='attachment' AND i.confidentiality='local_only' AND i.origin_ref=b.source_id
 AND i.content_hash=c.chunk_hash AND i.bytes=c.end_byte-c.start_byte;
CREATE TRIGGER context_attachment_binding_birth BEFORE INSERT ON context_attachment_binding
WHEN EXISTS(SELECT 1 FROM context_attachment_binding b WHERE b.owner_id=NEW.owner_id AND b.session_id=NEW.session_id AND b.item_id=NEW.item_id)
 OR EXISTS(SELECT 1 FROM context_revision_item m WHERE m.owner_id=NEW.owner_id AND m.session_id=NEW.session_id AND m.item_id=NEW.item_id)
 OR NOT EXISTS(
 SELECT 1 FROM context_item i
 JOIN retrieval_bound_current_source r ON r.owner_id=i.owner_id AND r.scope_kind=3 AND r.scope_id=i.session_id
 JOIN retrieval_chunk c ON c.owner_id=r.owner_id AND c.scope_kind=r.scope_kind AND c.scope_id=r.scope_id AND c.source_id=r.source_id AND c.revision_no=r.revision_no
 JOIN retrieval_source_seal z ON z.owner_id=r.owner_id AND z.scope_kind=r.scope_kind AND z.scope_id=r.scope_id AND z.source_id=r.source_id AND z.revision_no=r.revision_no
 WHERE i.owner_id=NEW.owner_id AND i.session_id=NEW.session_id AND i.item_id=NEW.item_id
 AND i.category='attachment' AND i.confidentiality='local_only' AND i.origin_ref=NEW.source_id
 AND r.source_id=NEW.source_id AND r.revision_no=NEW.source_revision AND c.ordinal=NEW.ordinal
 AND i.content_hash=c.chunk_hash AND i.bytes=c.end_byte-c.start_byte AND z.sealed_ms<=i.created_ms)
BEGIN SELECT RAISE(ABORT,'context attachment binding unavailable'); END;
CREATE TRIGGER context_attachment_binding_no_update BEFORE UPDATE ON context_attachment_binding
BEGIN SELECT RAISE(ABORT,'context attachment binding immutable'); END;
CREATE TRIGGER context_attachment_binding_no_delete BEFORE DELETE ON context_attachment_binding
BEGIN SELECT RAISE(ABORT,'context attachment binding retained'); END;
-- Historical revisions remain readable as metadata. New revisions, including
-- compact/undo, cannot include an unbound, revoked or stale attachment.
CREATE TRIGGER context_attachment_member_guard BEFORE INSERT ON context_revision_item
WHEN EXISTS(SELECT 1 FROM context_item i WHERE i.owner_id=NEW.owner_id AND i.session_id=NEW.session_id AND i.item_id=NEW.item_id AND i.category='attachment')
 AND NOT EXISTS(SELECT 1 FROM context_attachment_current c WHERE c.owner_id=NEW.owner_id AND c.session_id=NEW.session_id AND c.item_id=NEW.item_id)
BEGIN SELECT RAISE(ABORT,'context attachment no longer current'); END;
-- An attachment artifact identity may not be relabeled as history/summary.
CREATE TRIGGER context_attachment_artifact_exclusive BEFORE INSERT ON context_item
WHEN EXISTS(SELECT 1 FROM context_item i WHERE i.owner_id=NEW.owner_id AND i.session_id=NEW.session_id AND i.content_ref=NEW.content_ref AND (i.category='attachment' OR NEW.category='attachment'))
BEGIN SELECT RAISE(ABORT,'context attachment artifact identity retained'); END;
