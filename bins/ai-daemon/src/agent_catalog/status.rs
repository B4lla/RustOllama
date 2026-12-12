//! Bounded, read-only projection of the durable F15 lab journals. This is
//! not live progress and must never carry evidence or execution handles.
use super::{
    Error, HistoryFile, IntentFile, Observation, local_launch, local_observation, read_history,
    read_intents, settled, task_record,
};
use ai_agent_core::delegation::orchestration::{
    Digest,
    history::{ClosedTask, Outcome, ProcessUsage, RunHistory},
    recovery::DispatchIntent,
};
use ai_ipc::delegation::{display_run_key, valid_task_id};
use ai_tool_broker::Scope;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::Path,
};

const PAGE: usize = 32;
const MAX_TASKS: usize = 128;

type Cursor = (Digest, String);

enum Query {
    Index(Option<Digest>),
    Run(Digest),
    Task(Digest, String),
    Agent(String, Option<Cursor>),
}

/// A bounded query with no way to mutate runtime or history.
pub struct StatusQuery(Query);

impl StatusQuery {
    pub fn parse(args: &[OsString]) -> Result<Self, Error> {
        Ok(Self(match args {
            [] => Query::Index(None),
            [flag, run] if flag == "--after" => Query::Index(Some(key(run)?)),
            [flag, run] if flag == "--run" => Query::Run(key(run)?),
            [flag, run, task_flag, task] if flag == "--run" && task_flag == "--task" => {
                Query::Task(key(run)?, task_id(task)?)
            }
            [flag, agent] if flag == "--agent" => Query::Agent(task_id(agent)?, None),
            [flag, agent, after, run, task] if flag == "--agent" && after == "--after" => {
                Query::Agent(task_id(agent)?, Some((key(run)?, task_id(task)?)))
            }
            _ => return Err(Error::Invalid),
        }))
    }

    /// The caller resolves the authenticated live conversation before this
    /// call; a second scope verification binds the private journal to it.
    pub fn read(self, dir: &Path, scope: &Scope) -> Result<String, Error> {
        let uid = super::kernel_uid();
        super::private_directory(dir, uid)?;
        if !super::exists_private(&dir.join(super::DATA), uid)? {
            return Err(Error::Invalid);
        }
        let _lease = super::lock_with_create(dir, uid, false)?;
        super::load(dir, uid, scope)?;
        self.render(dir, uid, scope)
    }
}

fn key(raw: &OsStr) -> Result<Digest, Error> {
    let raw = raw.to_str().ok_or(Error::Invalid)?;
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::Invalid);
    }
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[2 * i..2 * i + 2], 16).map_err(|_| Error::Invalid)?;
    }
    if key == [0; 32] {
        return Err(Error::Invalid);
    }
    Ok(key)
}

fn task_id(raw: &OsStr) -> Result<String, Error> {
    let task = raw.to_str().ok_or(Error::Invalid)?;
    if !valid_task_id(task) {
        return Err(Error::Invalid);
    }
    Ok(task.into())
}

#[derive(Default)]
struct Group<'a> {
    archive: Option<&'a RunHistory>,
    terminal: usize,
    dispatches: BTreeMap<&'a str, &'a DispatchIntent>,
}

impl Group<'_> {
    fn run(&self) -> Result<&str, Error> {
        self.archive
            .map(RunHistory::run)
            .or_else(|| self.dispatches.values().next().map(|row| row.run()))
            .ok_or(Error::IntentConflict)
    }

    fn summary(&self, run_key: Digest) -> Result<RunSummary<'_>, Error> {
        let run = self.run()?;
        let observed = self
            .archive
            .map_or(self.dispatches.len(), |record| record.tasks().len());
        Ok(RunSummary {
            run_key: display_run_key(run_key),
            run,
            fully_archived: self.archive.is_some(),
            recorded_tasks: observed,
            terminal_tasks: self.terminal,
        })
    }

    fn detail<'s>(
        &'s self,
        store: Option<&'s IntentFile>,
        key: Digest,
    ) -> Result<RunDetail<'s>, Error> {
        let mut tasks = Vec::new();
        if let Some(record) = self.archive {
            tasks.extend(
                record
                    .tasks()
                    .iter()
                    .map(|task| Task::terminal(task, Source::Archive)),
            );
        } else {
            for intent in self.dispatches.values() {
                tasks.push(task_view(store.ok_or(Error::IntentConflict)?, intent)?);
            }
        }
        Ok(RunDetail {
            summary: self.summary(key)?,
            tasks,
        })
    }
    fn one_task<'s>(
        &'s self,
        store: Option<&'s IntentFile>,
        id: &str,
    ) -> Result<Option<Task<'s>>, Error> {
        if let Some(record) = self.archive {
            return Ok(record
                .tasks()
                .iter()
                .find(|row| row.task == id)
                .map(|row| Task::terminal(row, Source::Archive)));
        }
        let Some(intent) = self.dispatches.get(id) else {
            return Ok(None);
        };
        task_view(store.ok_or(Error::IntentConflict)?, intent).map(Some)
    }
}

fn groups<'a>(
    store: &'a Option<IntentFile>,
    history: &'a Option<HistoryFile>,
) -> Result<BTreeMap<Digest, Group<'a>>, Error> {
    let mut result = BTreeMap::<Digest, Group<'a>>::new();
    if let Some(archive) = history {
        for run in &archive.runs {
            let group = result.entry(run.key()).or_default();
            group.archive = Some(run);
            group.terminal = run.tasks().len();
        }
    }
    if let Some(store) = store {
        for intent in &store.entries {
            // Validate every exact join before emitting even a summary.
            let terminal = settled(store, history, intent)?;
            let info = result.entry(intent.run_key()).or_default();
            if info.archive.is_none() && terminal {
                info.terminal += 1;
            }
            if info
                .dispatches
                .values()
                .next()
                .is_some_and(|first| first.run() != intent.run())
                || info.dispatches.len() >= MAX_TASKS
            {
                return Err(Error::IntentConflict);
            }
            if info.dispatches.insert(intent.task(), intent).is_some() {
                return Err(Error::IntentConflict);
            }
        }
    }
    Ok(result)
}

#[derive(Serialize)]
struct RunSummary<'a> {
    run_key: String,
    run: &'a str,
    fully_archived: bool,
    recorded_tasks: usize,
    terminal_tasks: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    DispatchIntent,
    TaskReceipt,
    Archive,
}

#[derive(Serialize)]
struct Task<'a> {
    task: &'a str,
    agent: &'a str,
    node: Option<u64>,
    token_budget: u64,
    reported_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<ProcessUsage>,
    outcome: Option<Outcome>,
    process: Option<Observation>,
    source: Source,
}

impl<'a> Task<'a> {
    fn terminal(row: &'a ClosedTask, source: Source) -> Self {
        Self {
            task: &row.task,
            agent: &row.agent,
            node: row.node,
            token_budget: row.token_budget,
            reported_tokens: row.reported_tokens,
            resources: row.resources,
            outcome: Some(row.outcome),
            process: None,
            source,
        }
    }
}

fn receipt_row<'a>(
    store: &'a IntentFile,
    intent: &DispatchIntent,
) -> Result<Option<&'a ClosedTask>, Error> {
    let Some(record) = task_record(store, intent) else {
        return Ok(None);
    };
    let [task] = record.tasks() else {
        return Err(Error::IntentConflict);
    };
    Ok(Some(task))
}

fn task_view<'a>(store: &'a IntentFile, intent: &'a DispatchIntent) -> Result<Task<'a>, Error> {
    Ok(match receipt_row(store, intent)? {
        Some(task) => Task::terminal(task, Source::TaskReceipt),
        None => pending_view(store, intent),
    })
}

fn pending_view<'a>(store: &'a IntentFile, intent: &'a DispatchIntent) -> Task<'a> {
    Task {
        task: intent.task(),
        agent: intent.agent(),
        node: Some(intent.node()),
        token_budget: intent.token_budget(),
        reported_tokens: None,
        resources: None,
        outcome: None,
        process: local_launch(store, intent).map(|launch| local_observation(store, launch)),
        source: Source::DispatchIntent,
    }
}

#[derive(Serialize)]
struct RunDetail<'a> {
    #[serde(flatten)]
    summary: RunSummary<'a>,
    tasks: Vec<Task<'a>>,
}

#[derive(Serialize)]
struct PageCursor {
    run_key: String,
    task: String,
}

#[derive(Serialize)]
struct AgentTask<'a> {
    run_key: String,
    run: &'a str,
    fully_archived: bool,
    #[serde(flatten)]
    task: Task<'a>,
}

#[derive(Default, Serialize)]
struct Usage {
    /// Null means there are no reviewed reports, not zero consumption.
    reported_tokens: Option<u64>,
    tasks_with_reported_tokens: usize,
    tasks_without_reported_tokens: usize,
}

impl Usage {
    fn record(&mut self, tokens: Option<u64>) -> Result<(), Error> {
        if let Some(tokens) = tokens {
            self.tasks_with_reported_tokens += 1;
            self.reported_tokens = Some(
                self.reported_tokens
                    .unwrap_or(0)
                    .checked_add(tokens)
                    .ok_or(Error::Limit)?,
            );
        } else {
            self.tasks_without_reported_tokens += 1;
        }
        Ok(())
    }
}

#[derive(Default, Serialize)]
struct AgentPage<'a> {
    tasks: Vec<AgentTask<'a>>,
    next_after: Option<PageCursor>,
    usage: Usage,
}

fn agent_page<'a>(
    groups: &'a BTreeMap<Digest, Group<'a>>,
    store: Option<&'a IntentFile>,
    agent: &str,
    after: Option<&Cursor>,
) -> Result<AgentPage<'a>, Error> {
    let mut page = AgentPage::default();
    for (&key, group) in groups {
        // An archive covers the whole run and takes precedence over any
        // earlier intent or receipt. Do not join with mutable profiles.
        let archive = group.archive.into_iter().flat_map(|run| run.tasks());
        let intents = group
            .dispatches
            .values()
            .filter(|_| group.archive.is_none());
        let matches = archive
            .filter(|row| row.agent == agent)
            .map(|row| (row.task.as_str(), Some(row), None))
            .chain(
                intents
                    .filter(|row| row.agent() == agent)
                    .map(|row| (row.task(), None, Some(*row))),
            );
        for (id, closed, intent) in matches {
            let receipt = match intent {
                Some(intent) => receipt_row(store.ok_or(Error::IntentConflict)?, intent)?,
                None => None,
            };
            page.usage
                .record(closed.or(receipt).and_then(|row| row.reported_tokens))?;
            if after.is_some_and(|(run, task)| key < *run || (key == *run && id <= task.as_str())) {
                continue;
            }
            if page.tasks.len() == PAGE {
                if page.next_after.is_none() {
                    page.next_after = page.tasks.last().map(|row| PageCursor {
                        run_key: row.run_key.clone(),
                        task: row.task.task.into(),
                    });
                }
                continue;
            }
            let task = if let Some(row) = closed {
                Task::terminal(row, Source::Archive)
            } else if let Some(row) = receipt {
                Task::terminal(row, Source::TaskReceipt)
            } else {
                pending_view(
                    store.ok_or(Error::IntentConflict)?,
                    intent.ok_or(Error::IntentConflict)?,
                )
            };
            page.tasks.push(AgentTask {
                run_key: display_run_key(key),
                run: group.run()?,
                fully_archived: group.archive.is_some(),
                task,
            });
        }
    }
    Ok(page)
}

#[derive(Serialize)]
#[serde(tag = "view", rename_all = "snake_case")]
enum View<'a> {
    Agent {
        version: u16,
        agent: String,
        #[serde(flatten)]
        page: AgentPage<'a>,
    },
    Index {
        version: u16,
        runs: Vec<RunSummary<'a>>,
        next_after: Option<String>,
    },
    Run {
        version: u16,
        run: Option<RunDetail<'a>>,
    },
    Task {
        version: u16,
        run_key: String,
        fully_archived: Option<bool>,
        task: Option<Task<'a>>,
    },
}

/// Called under the authenticated private catalog's existing lease.
impl StatusQuery {
    pub(super) fn render(self, dir: &Path, uid: u32, scope: &Scope) -> Result<String, Error> {
        let history = read_history(dir, uid, scope)?;
        let store = read_intents(dir, uid, scope)?;
        let groups = groups(&store, &history)?;
        let view = match self.0 {
            Query::Agent(agent, after) => View::Agent {
                version: 1,
                page: agent_page(&groups, store.as_ref(), &agent, after.as_ref())?,
                agent,
            },
            Query::Index(after) => {
                let mut rows = groups
                    .iter()
                    .filter(|(key, _)| after.is_none_or(|a| a < **key));
                let runs = rows
                    .by_ref()
                    .take(PAGE)
                    .map(|(key, group)| group.summary(*key))
                    .collect::<Result<Vec<_>, _>>()?;
                let next_after = if rows.next().is_some() {
                    runs.last().map(|row| row.run_key.clone())
                } else {
                    None
                };
                View::Index {
                    version: 1,
                    runs,
                    next_after,
                }
            }
            Query::Run(key) => View::Run {
                version: 1,
                run: groups
                    .get(&key)
                    .map(|group| group.detail(store.as_ref(), key))
                    .transpose()?,
            },
            Query::Task(key, task) => {
                let group = groups.get(&key);
                View::Task {
                    version: 1,
                    run_key: display_run_key(key),
                    fully_archived: group.map(|group| group.archive.is_some()),
                    task: group
                        .map(|group| group.one_task(store.as_ref(), &task))
                        .transpose()?
                        .flatten(),
                }
            }
        };
        serde_json::to_string(&view).map_err(|_| Error::Invalid)
    }
}
