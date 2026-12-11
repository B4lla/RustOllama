//! Latest-only read jobs. No toolkit, resident worker, writes or polling.
use std::{io::{self, Read}, path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use crate::{chat_index::{ChatIndex, check_cancel}, diff::Diff, Display, Panel, Row,
    FOLDER_COUNT, MAX_FILE_BYTES, MESSAGE_COUNT, explorer_page, invalid,
    message_row, regular_file, Source, SourceToken, Loaded,
    terminal_index::{TerminalIndex, TerminalRecording},
    read_source_fixture, source_error, source_index::{SourceIndex, indexed_page},
    ChatToken, ChatScope, TerminalToken, EditError, chat_review::ChatReview, search::Search, explorer::ExplorerPlan};

// A search holds an immutable reference to the accepted index and never moves
// it out of the visible model. All file reads still share the single queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryKey {
    Chat(ChatToken, u64),
    Terminal(TerminalToken, u64),
}
pub(crate) enum HistoryWork {
    Chat { token: ChatToken, revision: u64, index: Arc<ChatIndex>, query: String, scope: ChatScope },
    Terminal { token: TerminalToken, revision: u64, index: Arc<TerminalIndex>, query: String },
}
pub(crate) enum HistoryResult {
    Chat(io::Result<ChatReview>),
    Terminal(Result<Search, EditError>),
}
impl HistoryWork {
    fn run(&self, cancel: &AtomicBool) -> (HistoryKey, HistoryResult) {
        match self {
            Self::Chat { token, revision, index, query, scope } => (
                HistoryKey::Chat(*token, *revision),
                HistoryResult::Chat(ChatReview::scan_cancel(index, query, *scope, *revision, Some(cancel)))),
            Self::Terminal { token, revision, index, query } => (
                HistoryKey::Terminal(*token, *revision),
                HistoryResult::Terminal(Search::new_cancel(index.plain(), query, *revision, Some(cancel)))),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SourceWork {
    Load { source: Source, expected: Option<SourceToken> },
    Page { source: Source, token: SourceToken, split: Option<u64> },
}
impl SourceWork {
    pub(crate) fn source(self) -> Source {
        match self { Self::Load { source, .. } | Self::Page { source, .. } => source }
    }
}

pub(crate) enum ReadStore {
    Chat(Option<Arc<ChatIndex>>),
    Changes(Option<Diff>),
    Terminal(TerminalRecording, Option<Arc<TerminalIndex>>),
    History(HistoryWork),
    Explorer([bool; FOLDER_COUNT]),
    ExplorerSearch(Arc<ExplorerPlan>),
    Source(SourceWork, Option<Arc<SourceIndex>>),
}
impl ReadStore {
    pub(crate) fn panel(&self) -> Panel {
        match self { Self::Chat(_) => Panel::Chat, Self::Changes(_) => Panel::Changes,
            Self::Terminal(..) => Panel::Terminal, Self::Explorer(_) | Self::ExplorerSearch(_) => Panel::Explorer,
            Self::Source(..) => Panel::Source,
            Self::History(HistoryWork::Chat { .. }) => Panel::Chat,
            Self::History(HistoryWork::Terminal { .. }) => Panel::Terminal }
    }
}

pub struct ReadRequest {
    generation: u64,
    root: PathBuf,
    start: usize,
    store: ReadStore,
    cancel: Arc<AtomicBool>,
}
pub struct ReadCompletion {
    generation: u64,
    pub(crate) store: ReadStore,
    pub(crate) display: Display,
    pub(crate) loaded: Option<io::Result<Loaded>>,
    pub(crate) history: Option<(HistoryKey, HistoryResult)>,
}

impl ReadRequest {
    pub fn generation(&self) -> u64 { self.generation }
    pub fn run(mut self) -> ReadCompletion {
        if let ReadStore::History(work) = &self.store {
            let history = work.run(self.cancel.as_ref());
            let display = Display::empty(self.store.panel(), self.start);
            return ReadCompletion { generation: self.generation, store: self.store, display,
                loaded: None, history: Some(history) };
        }
        if let ReadStore::Source(task, index) = &mut self.store {
            let task = *task;
            let source = task.source();
            let cancel = Some(self.cancel.as_ref());
            let (loaded, display) = match task {
                SourceWork::Load { .. } => {
                    let observed = check_cancel(cancel).and_then(|()| read_source_fixture(&self.root, source));
                    let page = if matches!(&observed, Ok(Loaded::Paged)) {
                        indexed_page(&self.root, source, 0, cancel, index)
                            .unwrap_or_else(|e| source_error(source, 0, e))
                    } else {
                        let mut page = Display::empty(Panel::Source, 0);
                        page.source_name = Some(source.name());
                        page
                    };
                    (Some(observed), page)
                }
                SourceWork::Page { .. } => {
                    let page = indexed_page(&self.root, source, self.start, cancel, index)
                        .unwrap_or_else(|e| source_error(source, self.start, e));
                    (None, page)
                }
            };
            return ReadCompletion { generation: self.generation, store: self.store, display, loaded, history: None };
        }
        let panel = self.store.panel();
        let start = self.start;
        // A cancelled or failed result contains no page. The queue checks
        // generation again on delivery, independently of cancellation.
        let result = self.read();
        let display = match result {
            Ok((rows, more)) => Display { panel, start, rows: Arc::new(rows),
                has_more: more, error: None, source_name: None, loading: false },
            Err(e) => {
                let mut page = Display::empty(panel, start);
                page.error = Some(e.kind().to_string());
                page
            }
        };
        ReadCompletion { generation: self.generation, store: self.store, display, loaded: None, history: None }
    }
    fn read(&mut self) -> io::Result<(Vec<Row>, bool)> {
        let cancel = Some(self.cancel.as_ref());
        check_cancel(cancel)?;
        let result = match &mut self.store {
            ReadStore::Chat(index) => {
                if index.is_none() {
                    *index = Some(Arc::new(ChatIndex::build_for(regular_file(&self.root.join("messages.jsonl"), MAX_FILE_BYTES)?, MESSAGE_COUNT, cancel)?));
                }
                index.as_ref().ok_or_else(|| invalid("chat index unavailable"))?.page_for(self.start, message_row, cancel)
            }
            ReadStore::Terminal(recording,index) => {
                if index.is_none() {
                    *index = Some(Arc::new(TerminalIndex::load(&self.root,*recording,cancel)?));
                }
                index.as_ref().ok_or_else(|| invalid("terminal index unavailable"))?.page(self.start,cancel)
            }
            ReadStore::Changes(diff) => {
                if diff.is_none() {
                    let file = regular_file(&self.root.join("changes.diff"), MAX_FILE_BYTES)?;
                    let mut text = String::new();
                    file.take(MAX_FILE_BYTES+1).read_to_string(&mut text)?;
                    check_cancel(cancel)?;
                    *diff = Some(Diff::parse_cancel(text, cancel)?);
                }
                diff.as_ref().ok_or_else(|| invalid("diff unavailable"))?.page(self.start)
            }
            ReadStore::Explorer(expanded) => explorer_page(&self.root, expanded, self.start),
            ReadStore::ExplorerSearch(plan) => {
                if plan.filter==crate::ExplorerFilter::Content && plan.content.is_none(){
                    Arc::make_mut(plan).resolve(&self.root,cancel)?;
                }
                plan.page(&self.root,self.start,cancel)
            },
            ReadStore::Source(..) | ReadStore::History(..) => Err(invalid("request must use dedicated worker")),
        }?;
        check_cancel(cancel)?;
        Ok(result)
    }
}

#[derive(Default)]
pub(crate) struct ReadQueue {
    generation: u64,
    pending: Option<ReadRequest>,
    running: Option<(u64, Arc<AtomicBool>)>,
}
impl ReadQueue {
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
        if let Some((_, flag)) = &self.running { flag.store(true, Ordering::Release); }
    }
    pub(crate) fn enqueue(&mut self, root: PathBuf, start: usize, store: ReadStore) -> io::Result<()> {
        self.cancel();
        self.generation = self.generation.checked_add(1).ok_or_else(|| invalid("read generation exhausted"))?;
        self.pending = Some(ReadRequest { generation: self.generation, root, start, store,
            cancel: Arc::new(AtomicBool::new(false)) });
        Ok(())
    }
    pub(crate) fn ready(&self) -> bool { self.running.is_none() && self.pending.is_some() }
    pub(crate) fn take(&mut self) -> Option<ReadRequest> {
        if self.running.is_some() { return None; }
        let request = self.pending.take()?;
        self.running = Some((request.generation, Arc::clone(&request.cancel)));
        Some(request)
    }
    /// Return true only if this is the running, latest, uncancelled request.
    /// A duplicate completion cannot clear a newer running job.
    pub(crate) fn finish(&mut self, generation: u64) -> bool {
        if self.running.as_ref().map(|(id,_)| *id) != Some(generation) { return false; }
        let Some((_, flag)) = self.running.take() else { return false; };
        generation == self.generation && !flag.load(Ordering::Acquire)
    }
    pub(crate) fn complete(&mut self, completion: &ReadCompletion) -> bool { self.finish(completion.generation) }
}
impl Drop for ReadQueue { fn drop(&mut self) { self.cancel(); } }

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn explorer() -> ReadStore { ReadStore::Explorer([false; FOLDER_COUNT]) }
    #[test]
    fn one_running_one_latest_pending_and_cancelled_completion() -> io::Result<()> {
        let root = PathBuf::from("unused-fixture");
        let mut q = ReadQueue::default();
        q.enqueue(root.clone(), 0, explorer())?;
        let first = q.take().ok_or_else(|| invalid("missing first"))?;
        q.enqueue(root.clone(), 100, explorer())?;
        q.enqueue(root, 200, explorer())?;
        assert!(q.take().is_none());
        let stale = first.run();
        assert!(!q.complete(&stale));
        let newest = q.take().ok_or_else(|| invalid("missing latest"))?;
        assert_eq!(newest.start, 200);
        assert!(!q.complete(&stale));
        assert!(q.take().is_none());
        let id = newest.generation();
        assert!(q.finish(id));
        assert!(!q.finish(id));
        Ok(())
    }
    #[test]
    fn switching_away_cancels_without_queued_work() -> io::Result<()> {
        let mut q = ReadQueue::default();
        q.enqueue(PathBuf::from("unused"), 0, explorer())?;
        let first = q.take().ok_or_else(|| invalid("missing job"))?;
        q.cancel();
        assert!(!q.complete(&first.run()));
        assert!(q.take().is_none());
        Ok(())
    }
    #[test]
    fn read_completion_preserves_snapshot_and_reports_errors() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("terminal.ansi"), "\x1b[32mINFO\x1b[0m\n")?;
        let mut q = ReadQueue::default();
        q.enqueue(root.to_path_buf(), 0, ReadStore::Terminal(TerminalRecording::Main,None))?;
        let result = q.take().ok_or_else(|| invalid("missing job"))?.run();
        assert!(q.complete(&result));
        assert_eq!(result.display.rows.len(), 1);
        assert!(!result.display.loading);
        assert!(result.display.error.is_none());
        q.enqueue(root.to_path_buf(), 0, ReadStore::Chat(None))?;
        let result = q.take().ok_or_else(|| invalid("missing job"))?.run();
        assert!(q.complete(&result));
        assert!(result.display.error.is_some());
        assert!(result.display.rows.is_empty());
        Ok(())
    }
}
