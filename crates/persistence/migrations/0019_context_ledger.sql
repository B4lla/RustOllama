-- F07/D54-D59. No plaintext prompt, provider history or actual tokenization.
CREATE TABLE context_revision (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, revision_no INTEGER NOT NULL CHECK(revision_no>0),
 parent_no INTEGER, snapshot_hash BLOB NOT NULL CHECK(length(snapshot_hash)=32), model_hash BLOB NOT NULL CHECK(length(model_hash)=32), tokenizer_hash BLOB NOT NULL CHECK(length(tokenizer_hash)=32), template_tools_hash BLOB NOT NULL CHECK(length(template_tools_hash)=32),
 window_tokens INTEGER NOT NULL CHECK(window_tokens>0), output_reserve INTEGER NOT NULL CHECK(output_reserve>=0), margin INTEGER NOT NULL CHECK(margin>=0 AND output_reserve<window_tokens AND margin<window_tokens-output_reserve),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id),
 FOREIGN KEY(owner_id,session_id,parent_no) REFERENCES context_revision(owner_id,session_id,revision_no),
 CHECK((revision_no=1 AND parent_no IS NULL) OR (revision_no>1 AND parent_no IS NOT NULL AND parent_no=revision_no-1))
) STRICT;
CREATE TABLE context_item (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, item_id TEXT NOT NULL CHECK(length(item_id) BETWEEN 1 AND 128 AND item_id NOT GLOB '*[^a-zA-Z0-9_-]*'), origin_ref TEXT NOT NULL CHECK(length(origin_ref) BETWEEN 1 AND 128 AND origin_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 category TEXT NOT NULL CHECK(category IN ('system','policy','objective','user','project_instructions','skill','tool_schema','history','file','attachment','tool_call','tool_result','memory','summary','overhead','decision','pending','evidence','approval','revision')),
 scope_kind INTEGER NOT NULL DEFAULT 3 CHECK(scope_kind=3), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 content_ref TEXT NOT NULL, content_hash BLOB NOT NULL CHECK(length(content_hash)=32), bytes INTEGER NOT NULL CHECK(bytes>0), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 confidentiality TEXT NOT NULL CHECK(confidentiality IN ('local_only','export_authorized')),
 critical INTEGER NOT NULL CHECK(critical IN (0,1)),
 PRIMARY KEY(owner_id,session_id,item_id),
 FOREIGN KEY(owner_id,scope_kind,session_id,namespace,content_ref,content_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE context_summary_source (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, summary_id TEXT NOT NULL, ordinal INTEGER NOT NULL CHECK(ordinal>0), source_id TEXT NOT NULL,
 PRIMARY KEY(owner_id,session_id,summary_id,ordinal), UNIQUE(owner_id,session_id,summary_id,source_id),
 FOREIGN KEY(owner_id,session_id,summary_id) REFERENCES context_item(owner_id,session_id,item_id),
 FOREIGN KEY(owner_id,session_id,source_id) REFERENCES context_item(owner_id,session_id,item_id),
 CHECK(summary_id<>source_id)
) STRICT;
CREATE TABLE context_revision_item (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, revision_no INTEGER NOT NULL, ordinal INTEGER NOT NULL CHECK(ordinal>0),
 item_id TEXT NOT NULL, pinned INTEGER NOT NULL CHECK(pinned IN (0,1)), token_count INTEGER CHECK(token_count>=0),
 token_kind TEXT NOT NULL CHECK(token_kind IN ('measured','estimated','unknown')),
 PRIMARY KEY(owner_id,session_id,revision_no,ordinal), UNIQUE(owner_id,session_id,revision_no,item_id),
 FOREIGN KEY(owner_id,session_id,revision_no) REFERENCES context_revision(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id,item_id) REFERENCES context_item(owner_id,session_id,item_id),
 CHECK((token_count IS NULL)=(token_kind='unknown'))
) STRICT;
CREATE TABLE context_receipt (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, revision_no INTEGER NOT NULL, prompt_hash BLOB NOT NULL CHECK(length(prompt_hash)=32),
 total_tokens INTEGER CHECK(total_tokens>=0), observation TEXT NOT NULL CHECK(observation IN ('measured','estimated','unknown')),
 evidence_ref TEXT NOT NULL CHECK(length(evidence_ref) BETWEEN 1 AND 128 AND evidence_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), sealed_ms INTEGER NOT NULL CHECK(sealed_ms>=0),
 PRIMARY KEY(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id,revision_no) REFERENCES context_revision(owner_id,session_id,revision_no),
 CHECK((total_tokens IS NULL)=(observation='unknown'))
) STRICT;
CREATE TABLE context_compaction (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, after_no INTEGER NOT NULL, before_no INTEGER NOT NULL,
 idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'), kind TEXT NOT NULL CHECK(kind IN ('compact','undo')), review_ref TEXT NOT NULL CHECK(length(review_ref) BETWEEN 1 AND 128 AND review_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,session_id,after_no), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,session_id,before_no) REFERENCES context_receipt(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id,after_no) REFERENCES context_receipt(owner_id,session_id,revision_no),
 CHECK(after_no=before_no+1)
) STRICT;
CREATE TRIGGER context_revision_birth BEFORE INSERT ON context_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM context_revision WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=3 AND s.id=NEW.session_id AND s.live=1)
 OR (NEW.parent_no IS NOT NULL AND NOT EXISTS(SELECT 1 FROM context_receipt r WHERE r.owner_id=NEW.owner_id AND r.session_id=NEW.session_id AND r.revision_no=NEW.parent_no AND r.sealed_ms<=NEW.created_ms))
BEGIN SELECT RAISE(ABORT,'context revision unavailable'); END;
CREATE TRIGGER context_item_birth BEFORE INSERT ON context_item
WHEN NOT EXISTS(SELECT 1 FROM cas_ref c JOIN cas_blob b ON b.hash=c.blob_hash JOIN owner_preference_scope s ON s.owner_id=c.owner_id AND s.kind=c.scope_kind AND s.id=c.scope_id
 WHERE c.owner_id=NEW.owner_id AND c.scope_kind=3 AND c.scope_id=NEW.session_id AND c.namespace='artifact' AND c.object_id=NEW.content_ref AND c.blob_hash=NEW.content_hash AND b.bytes=NEW.bytes AND c.created_ms<=NEW.created_ms AND s.live=1)
BEGIN SELECT RAISE(ABORT,'context content unavailable'); END;
CREATE TRIGGER context_summary_source_birth BEFORE INSERT ON context_summary_source
WHEN EXISTS(SELECT 1 FROM context_summary_source WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND summary_id=NEW.summary_id AND source_id=NEW.source_id)
 OR EXISTS(SELECT 1 FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND item_id=NEW.summary_id)
 OR NEW.ordinal<>coalesce((SELECT max(ordinal) FROM context_summary_source WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND summary_id=NEW.summary_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM context_item s JOIN context_item i USING(owner_id,session_id) WHERE s.owner_id=NEW.owner_id AND s.session_id=NEW.session_id AND s.item_id=NEW.summary_id AND i.item_id=NEW.source_id AND s.category='summary' AND i.category='history' AND i.critical=0 AND i.created_ms<=s.created_ms AND (i.confidentiality<>'local_only' OR s.confidentiality='local_only'))
BEGIN SELECT RAISE(ABORT,'summary source unavailable'); END;
CREATE TRIGGER context_revision_item_birth BEFORE INSERT ON context_revision_item
WHEN EXISTS(SELECT 1 FROM context_receipt WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.revision_no)
 OR EXISTS(SELECT 1 FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.revision_no AND item_id=NEW.item_id)
 OR NEW.ordinal<>coalesce((SELECT max(ordinal) FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.revision_no),0)+1
 OR NOT EXISTS(SELECT 1 FROM context_item i JOIN context_revision r USING(owner_id,session_id) WHERE i.owner_id=NEW.owner_id AND i.session_id=NEW.session_id AND i.item_id=NEW.item_id AND r.revision_no=NEW.revision_no AND i.created_ms<=r.created_ms
 AND (i.category<>'summary' OR EXISTS(SELECT 1 FROM context_summary_source s WHERE s.owner_id=i.owner_id AND s.session_id=i.session_id AND s.summary_id=i.item_id)))
BEGIN SELECT RAISE(ABORT,'context member unavailable'); END;
CREATE TRIGGER context_receipt_birth BEFORE INSERT ON context_receipt
WHEN NOT EXISTS(SELECT 1 FROM context_revision r WHERE r.owner_id=NEW.owner_id AND r.session_id=NEW.session_id AND r.revision_no=NEW.revision_no AND r.created_ms<=NEW.sealed_ms)
BEGIN SELECT RAISE(ABORT,'context seal unavailable'); END;
CREATE TRIGGER context_compaction_birth BEFORE INSERT ON context_compaction
WHEN EXISTS(SELECT 1 FROM context_compaction WHERE owner_id=NEW.owner_id AND idempotency_key=NEW.idempotency_key)
 OR NOT EXISTS(SELECT 1 FROM context_receipt b JOIN context_receipt a USING(owner_id,session_id)
 JOIN context_revision r ON r.owner_id=a.owner_id AND r.session_id=a.session_id AND r.revision_no=a.revision_no
 JOIN context_revision p ON p.owner_id=b.owner_id AND p.session_id=b.session_id AND p.revision_no=b.revision_no
 WHERE b.owner_id=NEW.owner_id AND b.session_id=NEW.session_id AND b.revision_no=NEW.before_no AND a.revision_no=NEW.after_no AND b.observation='measured' AND a.observation='measured' AND a.sealed_ms<=NEW.recorded_ms AND a.total_tokens<=r.window_tokens-r.output_reserve-r.margin
 AND r.model_hash=p.model_hash AND r.tokenizer_hash=p.tokenizer_hash AND r.template_tools_hash=p.template_tools_hash
 AND (NEW.kind='undo' OR a.total_tokens<b.total_tokens))
 OR EXISTS(SELECT 1 FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id)
 WHERE m.owner_id=NEW.owner_id AND m.session_id=NEW.session_id AND m.revision_no=NEW.before_no AND (m.pinned=1 OR i.critical=1 OR i.category NOT IN ('history','summary') OR (NEW.kind='compact' AND i.category='summary'))
 AND NOT EXISTS(SELECT 1 FROM context_revision_item n WHERE n.owner_id=m.owner_id AND n.session_id=m.session_id AND n.revision_no=NEW.after_no AND n.item_id=m.item_id AND n.pinned>=m.pinned))
 OR (NEW.kind='undo' AND (NOT EXISTS(SELECT 1 FROM context_compaction c WHERE c.owner_id=NEW.owner_id AND c.session_id=NEW.session_id AND c.after_no=NEW.before_no AND c.kind='compact')
 OR EXISTS(SELECT ordinal,item_id,pinned FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.after_no EXCEPT SELECT ordinal,item_id,pinned FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.before_no-1)
 OR EXISTS(SELECT ordinal,item_id,pinned FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.before_no-1 EXCEPT SELECT ordinal,item_id,pinned FROM context_revision_item WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND revision_no=NEW.after_no)))
BEGIN SELECT RAISE(ABORT,'context compaction evidence unavailable'); END;
CREATE TRIGGER context_revision_duplicate BEFORE INSERT ON context_revision WHEN EXISTS(SELECT 1 FROM context_revision t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER context_revision_no_update BEFORE UPDATE ON context_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER context_revision_no_delete BEFORE DELETE ON context_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER context_item_duplicate BEFORE INSERT ON context_item WHEN EXISTS(SELECT 1 FROM context_item t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id AND t.item_id=NEW.item_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER context_item_no_update BEFORE UPDATE ON context_item BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER context_item_no_delete BEFORE DELETE ON context_item BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER context_summary_source_duplicate BEFORE INSERT ON context_summary_source WHEN EXISTS(SELECT 1 FROM context_summary_source t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id AND t.summary_id=NEW.summary_id AND t.ordinal=NEW.ordinal) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER context_summary_source_no_update BEFORE UPDATE ON context_summary_source BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER context_summary_source_no_delete BEFORE DELETE ON context_summary_source BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER context_revision_item_duplicate BEFORE INSERT ON context_revision_item WHEN EXISTS(SELECT 1 FROM context_revision_item t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id AND t.revision_no=NEW.revision_no AND t.ordinal=NEW.ordinal) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER context_revision_item_no_update BEFORE UPDATE ON context_revision_item BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER context_revision_item_no_delete BEFORE DELETE ON context_revision_item BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER context_receipt_duplicate BEFORE INSERT ON context_receipt WHEN EXISTS(SELECT 1 FROM context_receipt t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER context_receipt_no_update BEFORE UPDATE ON context_receipt BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER context_receipt_no_delete BEFORE DELETE ON context_receipt BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER context_compaction_duplicate BEFORE INSERT ON context_compaction WHEN EXISTS(SELECT 1 FROM context_compaction t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id AND t.after_no=NEW.after_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER context_compaction_no_update BEFORE UPDATE ON context_compaction BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER context_compaction_no_delete BEFORE DELETE ON context_compaction BEGIN SELECT RAISE(ABORT,'record retained'); END;
