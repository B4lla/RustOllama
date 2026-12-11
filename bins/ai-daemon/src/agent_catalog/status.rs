//! Bounded, read-only projection of the durable F15 lab journals. This is
//! not live progress and must never carry evidence or execution handles.
use super::{
    Error, HistoryFile, IntentFile, Observation, local_launch, local_observation, read_history,
    read_intents, settled, task_record,
};
use ai_agent_core::delegation::orchestration::{
    Digest,
    history::{ClosedTask, Outcome, RunHistory},
    recovery::DispatchIntent,
};
use ai_ipc::delegation::{display_run_key, valid_task_id};
use ai_tool_broker::Scope;
use serde::Serialize;
use std::{collections::BTreeMap, ffi::OsStr, path::Path};

const PAGE: usize = 32;
const MAX_TASKS: usize = 128;

pub(super) enum Query {
    Index(Option<Digest>),
    Run(Digest),
    Task(Digest, String),
}

pub(super) fn key(raw: &OsStr) -> Result<Digest, Error> {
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

pub(super) fn task_id(raw: &OsStr) -> Result<String, Error> {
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
    fn summary(&self, run_key: Digest) -> Result<RunSummary<'_>, Error> {
        let run = self
            .archive
            .map(RunHistory::run)
            .or_else(|| self.dispatches.values().next().map(|row| row.run()))
            .ok_or(Error::IntentConflict)?;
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
            outcome: Some(row.outcome),
            process: None,
            source,
        }
    }
}

fn task_view<'a>(store: &'a IntentFile, intent: &'a DispatchIntent) -> Result<Task<'a>, Error> {
    if let Some(record) = task_record(store, intent) {
        let [task] = record.tasks() else {
            return Err(Error::IntentConflict);
        };
        return Ok(Task::terminal(task, Source::TaskReceipt));
    }
    Ok(Task {
        task: intent.task(),
        agent: intent.agent(),
        node: Some(intent.node()),
        token_budget: intent.token_budget(),
        reported_tokens: None,
        outcome: None,
        process: local_launch(store, intent).map(|launch| local_observation(store, launch)),
        source: Source::DispatchIntent,
    })
}

#[derive(Serialize)]
struct RunDetail<'a> {
    #[serde(flatten)]
    summary: RunSummary<'a>,
    tasks: Vec<Task<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "view", rename_all = "snake_case")]
enum View<'a> {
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
pub(super) fn print(dir: &Path, uid: u32, scope: &Scope, query: Query) -> Result<(), Error> {
    let history = read_history(dir, uid, scope)?;
    let store = read_intents(dir, uid, scope)?;
    let groups = groups(&store, &history)?;
    let view = match query {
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
    println!(
        "{}",
        serde_json::to_string(&view).map_err(|_| Error::Invalid)?
    );
    Ok(())
}
