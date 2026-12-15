//! Fresh, read-only recovery of native history after a verified resume.
//! No historical tool execution, prompt replay, or provider-side mutation.
//! Default is metadata only. Explicit history_text review can stage bounded
//! sanitized text; never private reasoning, commands, paths or tool outputs.
use super::{body, checked_id, Error, Operation};
use crate::lifecycle::Digest;
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use std::collections::{HashSet, HashMap};

const PAGE_LIMIT: usize = 50;
const MAX_PAGES: usize = 128;
const MAX_TURNS: usize = 2048;
const MAX_ITEMS: usize = 4096;
const MAX_OPAQUE: usize = 4096;

pub(super) fn opaque(s: &str) -> Result<(), Error> {
    if s.is_empty() || s.len() > MAX_OPAQUE || s.chars().any(char::is_control) { Err(Error::Decode) }
    else { Ok(()) }
}
fn digest(s: &str) -> Digest { Sha256::digest(s.as_bytes()).into() }
fn id(s: &str) -> Result<Digest, Error> { checked_id(s)?; Ok(digest(s)) }
/// Canonical digest of one exact UTF-8 chat message. Role, length and
/// content are covered. Never log the digest or treat it as a credential.
pub fn message_fingerprint(assistant:bool,text:&str)->Result<Digest,Error>{
    if text.is_empty()||text.len()>65_536||text.contains('\0'){return Err(Error::Unsupported);}
    let mut h=Sha256::new();
    h.update(b"rust-ai/codex-local-transcript-message/v1");
    h.update([u8::from(assistant)]);
    h.update((text.len() as u64).to_le_bytes());
    h.update(text.as_bytes());
    Ok(h.finalize().into())
}
/// Commitment to the entire ordered local transcript, including the
/// exact queued user message and the final captured assistant messages.
/// This is not a provider revision or a proof that effects are resolved.
pub fn transcript_commitment(messages:&[Digest])->Digest{
    let mut h=Sha256::new();
    h.update(b"rust-ai/codex-local-transcript/v1");
    h.update((messages.len() as u64).to_le_bytes());
    for message in messages{h.update(message);}
    h.finalize().into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status { Completed, Interrupted, Failed, InProgress }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    UserMessage, HookPrompt, AgentMessage, FunctionCallOutput, Plan, Reasoning,
    CommandExecution, FileChange, McpToolCall, DynamicToolCall, CollabAgentToolCall,
    SubAgentActivity, WebSearch, ImageView, Sleep, ImageGeneration,
    EnteredReviewMode, ExitedReviewMode, ContextCompaction,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnMeta {
    pub key: Digest, pub status: Status,
    pub started_unix_seconds: Option<u64>, pub completed_unix_seconds: Option<u64>,
    pub duration_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemMeta {
    pub key: Digest, pub turn: Digest, pub kind: Kind,
    pub started_ms: Option<u64>, pub completed_ms: Option<u64>,
}
/// Metadata snapshot only, not a restored executable session or proof that
/// effects occurred. No raw cursor or revision exposed.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    revision: Digest,
    turns: Vec<TurnMeta>,
    items: Vec<ItemMeta>,
    text: Option<super::history_text::Batch>,
    fingerprints:Option<Vec<Digest>>,
}
impl std::fmt::Debug for Snapshot{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("HistorySnapshot(redacted)")}
}
impl Snapshot {
    pub fn revision(&self) -> Digest { self.revision }
    pub fn turns(&self) -> &[TurnMeta] { &self.turns }
    pub fn items(&self) -> &[ItemMeta] { &self.items }
    /// Exact sequence of plain messages, not a proof of ownership/effects.
    /// Unsupported or omitted text never counts as a successful match.
    pub fn matches_transcript(&self,expected:&[Digest])->bool{
        !expected.is_empty()&&self.fingerprints.as_deref()==Some(expected)
    }
    /// Narrow effect-free metadata class for the simple local-chat route.
    /// All other historical item kinds require independent effect review.
    pub fn simple_chat(&self)->bool{
        if self.turns.is_empty()||self.turns.iter().any(|t|t.status!=Status::Completed)
            ||self.items.iter().any(|i|!matches!(i.kind,Kind::UserMessage|Kind::AgentMessage|Kind::Reasoning|Kind::Plan)){
            return false;
        }
        // Exactly one user message followed by one or more assistant
        // messages per turn, in the same chronological order as the
        // turn pager. Do not accept interleaved or unrepresented turns.
        let mut messages=self.items.iter().filter(|i|matches!(i.kind,Kind::UserMessage|Kind::AgentMessage)).peekable();
        for turn in &self.turns{
            if messages.next().is_none_or(|i|i.turn!=turn.key||i.kind!=Kind::UserMessage){return false;}
            let mut assistants=0usize;
            while messages.peek().is_some_and(|i|i.turn==turn.key){
                if messages.next().is_none_or(|i|i.kind!=Kind::AgentMessage){return false;}
                assistants+=1;
            }
            if assistants==0{return false;}
        }
        messages.next().is_none()
    }
    pub(crate) fn text(&self) -> Option<&super::history_text::Batch> { self.text.as_ref() }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum ItemsView { NotLoaded, Summary, Full }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTurn {
    id: String, status: Status, items: Vec<serde::de::IgnoredAny>,
    items_view: ItemsView, started_at: Option<u64>, completed_at: Option<u64>,
    duration_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnsResponse {
    data: Vec<WireTurn>, items_revision: Option<String>,
    next_cursor: Option<String>, backwards_cursor: Option<String>,
}
#[derive(Deserialize)]
struct Header {
    #[serde(rename = "type")] kind: Kind,
    id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireItem {
    turn_id: String, item: Header,
    started_at_ms: Option<u64>, completed_at_ms: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemsResponse {
    data: Vec<WireItem>, next_cursor: Option<String>, backwards_cursor: Option<String>,
}
fn clock(start: Option<u64>, end: Option<u64>) -> Result<(), Error> {
    if matches!((start, end), (Some(a), Some(b)) if b < a) { Err(Error::Decode) } else { Ok(()) }
}
fn cursor(next: Option<String>, backwards: Option<String>, count: usize) -> Result<Option<String>, Error> {
    if count > PAGE_LIMIT || (count == 0 && (next.is_some() || backwards.is_some())) {
        return Err(Error::Limit);
    }
    if let Some(s) = &next { opaque(s)?; }
    if let Some(s) = &backwards { opaque(s)?; }
    Ok(next)
}

/// A typed page is created only by the decoder. Debug does not expose
/// provider identifiers, opaque cursor or revision.
#[derive(Clone, PartialEq, Eq)]
pub struct Page { data: Data, next: Option<String>, text: Option<super::history_text::Batch>, fingerprints:Option<Vec<Digest>> }
#[derive(Clone, PartialEq, Eq)]
enum Data { Turns { revision: String, turns: Vec<TurnMeta> }, Items(Vec<ItemMeta>) }
impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("HistoryPage(redacted)") }
}
pub(crate) fn decode(op: Operation, line: &str) -> Result<Page, Error> {
    match op {
        Operation::HistoryTurns => {
            let v: TurnsResponse = body(line, false)?;
            let revision = v.items_revision.ok_or(Error::Unsupported)?;
            opaque(&revision)?;
            let next = cursor(v.next_cursor, v.backwards_cursor, v.data.len())?;
            let mut turns = Vec::new();
            for t in v.data {
                if t.items_view != ItemsView::NotLoaded || !t.items.is_empty() || t.status == Status::InProgress {
                    return Err(Error::Unsupported);
                }
                clock(t.started_at, t.completed_at)?;
                turns.push(TurnMeta { key: id(&t.id)?, status: t.status,
                    started_unix_seconds: t.started_at, completed_unix_seconds: t.completed_at, duration_ms: t.duration_ms });
            }
            Ok(Page { data: Data::Turns { revision, turns }, next, text: None, fingerprints:None })
        },
        Operation::HistoryItems => {
            let v: ItemsResponse = body(line, false)?;
            let next = cursor(v.next_cursor, v.backwards_cursor, v.data.len())?;
            let mut items = Vec::new();
            for t in v.data {
                clock(t.started_at_ms, t.completed_at_ms)?;
                items.push(ItemMeta { key: id(&t.item.id)?, turn: id(&t.turn_id)?, kind: t.item.kind,
                    started_ms: t.started_at_ms, completed_ms: t.completed_at_ms });
            }
            let fingerprints=super::history_text::fingerprints(line,&items).ok();
            Ok(Page { data: Data::Items(items), next, text: None, fingerprints })
        },
        _ => Err(Error::Unsupported),
    }
}
/// Stage only the exact same correlated page as the metadata decoder.
/// Publication is delayed until the final revision read succeeds.
pub(crate) fn decode_text(op: Operation, line: &str, review: &super::history_text::Review,
    now: u64, host: &mut impl super::Host) -> Result<Page, Error> {
    let mut page = decode(op, line)?;
    if now >= review.expires_ms { return Err(Error::Correlation); }
    if op == Operation::HistoryItems {
        let Data::Items(items) = &page.data else { return Err(Error::Correlation); };
        page.text = Some(super::history_text::decode(line, review, items, host)?);
    }
    Ok(page)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase { Turns, Items, Verify, Complete }
pub(crate) struct Pager {
    raw_thread: String, revision: String, phase: Phase,
    next_cursor: Option<String>, pending: Option<Operation>,
    cursors: HashSet<Digest>, turn_keys: HashSet<Digest>,
    item_keys: HashSet<(Digest, Digest)>, turns: Vec<TurnMeta>, items: Vec<ItemMeta>,
    first_turn_page: Option<(Vec<TurnMeta>, Option<String>)>,
    pages: usize, snapshot: Option<Snapshot>,
    text: Option<super::history_text::Batch>,
    fingerprints:Option<Vec<Digest>>,
}
impl Pager {
    pub(crate) fn new(raw_thread: &str, resume_revision: &str) -> Result<Self, Error> {
        checked_id(raw_thread)?; opaque(resume_revision)?;
        Ok(Self { raw_thread: raw_thread.into(), revision: resume_revision.into(), phase: Phase::Turns,
            next_cursor: None, pending: None, cursors: HashSet::new(), turn_keys: HashSet::new(),
            item_keys: HashSet::new(), turns: vec![], items: vec![], first_turn_page: None,
            pages: 0, snapshot: None, text: None, fingerprints:Some(Vec::new()) })
    }
    pub(crate) fn with_text(mut self) -> Self {
        self.text = Some(super::history_text::Batch::default());
        self
    }
    pub(crate) fn snapshot(&self) -> Option<&Snapshot> { self.snapshot.as_ref() }
    pub(crate) fn next(&mut self) -> Result<Option<(Operation, Map<String, Value>)>, Error> {
        if self.pending.is_some() { return Err(Error::Correlation); }
        let op = match self.phase {
            Phase::Turns | Phase::Verify => Operation::HistoryTurns,
            Phase::Items => Operation::HistoryItems,
            Phase::Complete => return Ok(None),
        };
        if self.pages >= MAX_PAGES { return Err(Error::Limit); }
        let mut p = Map::new();
        p.insert("threadId".into(), Value::String(self.raw_thread.clone()));
        p.insert("limit".into(), Value::from(PAGE_LIMIT as u64));
        p.insert("sortDirection".into(), Value::String("asc".into()));
        if op == Operation::HistoryTurns { p.insert("itemsView".into(), Value::String("notLoaded".into())); }
        if let Some(cursor) = &self.next_cursor { p.insert("cursor".into(), Value::String(cursor.clone())); }
        self.pending = Some(op);
        Ok(Some((op, p)))
    }
    /// Validate the whole page before publishing any history. A failure is
    /// fatal to this transport; never retry the page or merge partial data.
    pub(crate) fn accept(&mut self, op: Operation, page: Page) -> Result<(), Error> {
        if self.pending != Some(op) { return Err(Error::Correlation); }
        if self.phase != Phase::Verify {
            if let Some(c) = &page.next {
                let key = digest(c);
                if self.cursors.contains(&key) { return Err(Error::Correlation); }
            }
        }
        match (self.phase, page.data) {
            (Phase::Turns, Data::Turns { revision, turns }) => {
                if revision != self.revision { return Err(Error::Correlation); }
                if self.turns.len().checked_add(turns.len()).is_none_or(|n| n > MAX_TURNS) { return Err(Error::Limit); }
                let mut keys = HashSet::new();
                for t in &turns {
                    if self.turn_keys.contains(&t.key) || !keys.insert(t.key) { return Err(Error::Correlation); }
                }
                if self.first_turn_page.is_none() { self.first_turn_page = Some((turns.clone(), page.next.clone())); }
                self.turn_keys.extend(keys);
                self.turns.extend(turns);
                if page.next.is_none() { self.phase = Phase::Items; self.cursors.clear(); }
            },
            (Phase::Items, Data::Items(items)) => {
                if self.items.len().checked_add(items.len()).is_none_or(|n| n > MAX_ITEMS) { return Err(Error::Limit); }
                let mut keys = HashSet::new();
                for i in &items {
                    if !self.turn_keys.contains(&i.turn) || self.item_keys.contains(&(i.turn, i.key))
                        || !keys.insert((i.turn, i.key)) { return Err(Error::Correlation); }
                }
                match (&mut self.text, page.text) {
                    (Some(batch), Some(text)) => batch.extend(text)?,
                    (None, None) => {},
                    _ => return Err(Error::Correlation),
                }
                // Once any page cannot produce the exact plain-text
                // projection, the complete transcript is unprovable.
                self.fingerprints=match (self.fingerprints.take(),page.fingerprints){
                    (Some(mut all),Some(next)) if all.len()+next.len()<=1024=>{
                        all.extend(next);Some(all)
                    }
                    _=>None,
                };
                self.item_keys.extend(keys);
                self.items.extend(items);
                if page.next.is_none() { self.phase = Phase::Verify; self.cursors.clear(); }
            },
            (Phase::Verify, Data::Turns { revision, turns }) => {
                if revision != self.revision || self.first_turn_page.as_ref() != Some(&(turns, page.next.clone())) {
                    return Err(Error::Correlation);
                }
                // Provider order is preserved within each list; grouping is
                // by the stable turn key, not timestamps which can be absent.
                let known: HashMap<_, _> = self.turns.iter().map(|t| (t.key, t.status)).collect();
                if self.items.iter().any(|i| !known.contains_key(&i.turn)) { return Err(Error::Correlation); }
                self.snapshot = Some(Snapshot { revision: digest(&revision),
                    turns: std::mem::take(&mut self.turns), items: std::mem::take(&mut self.items), text: self.text.take(),
                    fingerprints:self.fingerprints.take() });
                self.phase = Phase::Complete;
            },
            _ => return Err(Error::Correlation),
        }
        self.pages += 1;
        self.pending = None;
        self.next_cursor = if self.phase == Phase::Complete { None } else { page.next };
        if let Some(c) = &self.next_cursor { self.cursors.insert(digest(c)); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn turn(id: &str) -> Value {
        serde_json::json!({"id":id,"status":"completed","items":[],"itemsView":"notLoaded",
            "startedAt":1,"completedAt":2,"durationMs":1000})
    }
    fn turns(rev: &str, data: Vec<Value>, next: Option<&str>) -> Page {
        let line = serde_json::json!({"id":1,"result":{"data":data,"itemsRevision":rev,
            "nextCursor":next,"backwardsCursor":null}}).to_string();
        decode(Operation::HistoryTurns, &line).unwrap()
    }
    fn items(turn: &str, next: Option<&str>) -> Page {
        let line = serde_json::json!({"id":2,"result":{"data":[{"turnId":turn,
            "item":{"type":"agentMessage","id":"item","text":"not retained"},
            "startedAtMs":1000,"completedAtMs":2000}],"nextCursor":next,"backwardsCursor":null}}).to_string();
        decode(Operation::HistoryItems, &line).unwrap()
    }
    #[test]
    fn complete_history_requires_same_revision_and_final_first_page() {
        let mut p = Pager::new("thread", "rev").unwrap();
        let (op, params) = p.next().unwrap().unwrap();
        assert_eq!(op, Operation::HistoryTurns); assert_eq!(params["itemsView"], "notLoaded");
        assert!(!params.contains_key("cursor"));
        p.accept(op, turns("rev", vec![turn("t1")], Some("next"))).unwrap();
        let (op, params) = p.next().unwrap().unwrap(); assert_eq!(params["cursor"], "next");
        p.accept(op, turns("rev", vec![turn("t2")], None)).unwrap();
        let (op, params) = p.next().unwrap().unwrap();
        assert_eq!(op, Operation::HistoryItems); assert!(!params.contains_key("cursor"));
        p.accept(op, items("t2", None)).unwrap();
        assert!(p.snapshot().is_none());
        let (op, params) = p.next().unwrap().unwrap(); assert!(!params.contains_key("cursor"));
        p.accept(op, turns("rev", vec![turn("t1")], Some("next"))).unwrap();
        let s = p.snapshot().unwrap(); assert_eq!(s.turns().len(), 2); assert_eq!(s.items().len(), 1);
        assert!(p.next().unwrap().is_none());
    }
    #[test]
    fn transcript_comparison_requires_exact_roles_order_and_complete_plain_text(){
        let make=|content:Value,tool:bool|{
            let mut entries=vec![
                serde_json::json!({"turnId":"t","item":{"type":"userMessage","id":"u","content":content}}),
                serde_json::json!({"turnId":"t","item":{"type":"agentMessage","id":"a","text":"answer"}})
            ];
            if tool{entries.push(serde_json::json!({"turnId":"t","item":{"type":"commandExecution","id":"c"}}));}
            let line=serde_json::json!({"id":2,"result":{"data":entries,"nextCursor":null,"backwardsCursor":null}}).to_string();
            let mut p=Pager::new("thread","rev").unwrap();
            let (op,_)=p.next().unwrap().unwrap();p.accept(op,turns("rev",vec![turn("t")],None)).unwrap();
            let (op,_)=p.next().unwrap().unwrap();p.accept(op,decode(op,&line).unwrap()).unwrap();
            assert!(p.snapshot().is_none());
            let (op,_)=p.next().unwrap().unwrap();p.accept(op,turns("rev",vec![turn("t")],None)).unwrap();
            p
        };
        let plain=serde_json::json!([{"type":"text","text":"prompt","text_elements":[]}]);
        let expected=[message_fingerprint(false,"prompt").unwrap(),message_fingerprint(true,"answer").unwrap()];
        let p=make(plain.clone(),false);let s=p.snapshot().unwrap();
        assert!(s.simple_chat());assert!(s.matches_transcript(&expected));
        assert!(!s.matches_transcript(&[expected[1],expected[0]]));
        assert!(!s.matches_transcript(&[message_fingerprint(true,"prompt").unwrap(),expected[1]]));
        assert!(!s.matches_transcript(&[expected[0]]));
        let p=make(plain,true);let s=p.snapshot().unwrap();
        assert!(s.matches_transcript(&expected));assert!(!s.simple_chat());
        let p=make(serde_json::json!([{"type":"text","text":"prompt"},{"type":"image","url":"private"}]),false);
        assert!(!p.snapshot().unwrap().matches_transcript(&expected));
    }
    #[test]
    fn text_capture_is_not_published_before_final_revision() {
        let mut p = Pager::new("thread", "rev").unwrap().with_text();
        let (op, _) = p.next().unwrap().unwrap();
        p.accept(op, turns("rev", vec![turn("t")], None)).unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        let mut page = items("t", None);
        page.text = Some(super::super::history_text::Batch::default());
        p.accept(op, page).unwrap();
        assert!(p.snapshot().is_none());
        let (op, _) = p.next().unwrap().unwrap();
        assert!(p.accept(op, turns("other", vec![turn("t")], None)).is_err());
        assert!(p.snapshot().is_none());
    }
    #[test]
    fn revision_change_never_publishes_partial_history() {
        let mut p = Pager::new("thread", "rev").unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        assert_eq!(p.accept(op, turns("other", vec![turn("t")], None)), Err(Error::Correlation));
        assert!(p.snapshot().is_none());
        assert!(p.next().is_err());
    }
    #[test]
    fn repeated_cursors_and_duplicate_turns_fail_closed() {
        let mut p = Pager::new("thread", "rev").unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        p.accept(op, turns("rev", vec![turn("t1")], Some("next"))).unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        assert!(p.accept(op, turns("rev", vec![turn("t2")], Some("next"))).is_err());
        assert!(p.accept(op, turns("rev", vec![turn("t1")], None)).is_err());
    }
    #[test]
    fn items_must_belong_to_known_turn_and_not_replay() {
        let mut p = Pager::new("thread", "rev").unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        p.accept(op, turns("rev", vec![turn("t")], None)).unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        assert!(p.accept(op, items("other", None)).is_err());
        p.accept(op, items("t", Some("next"))).unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        assert!(p.accept(op, items("t", None)).is_err());
    }
    #[test]
    fn final_metadata_change_is_detected_even_with_equal_revision() {
        let mut p = Pager::new("thread", "rev").unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        p.accept(op, turns("rev", vec![turn("t")], None)).unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        p.accept(op, items("t", None)).unwrap();
        let (op, _) = p.next().unwrap().unwrap();
        assert!(p.accept(op, turns("rev", vec![turn("other")], None)).is_err());
        assert!(p.snapshot().is_none());
    }
    #[test]
    fn active_turn_missing_revision_and_embedded_items_are_rejected() {
        let mut t = turn("t"); t["status"] = Value::from("inProgress");
        let line = serde_json::json!({"id":1,"result":{"data":[t],"itemsRevision":"rev","nextCursor":null,"backwardsCursor":null}}).to_string();
        assert!(decode(Operation::HistoryTurns, &line).is_err());
        assert!(decode(Operation::HistoryTurns, &line.replace("\"inProgress\"", "\"completed\"").replace("\"rev\"", "null")).is_err());
        assert!(decode(Operation::HistoryTurns, &line.replace("\"inProgress\"", "\"completed\"").replace("\"items\":[]", "\"items\":[{}]")).is_err());
    }
}
