//! F01-authorized read-only projection of an existing F16 laboratory.
//! The operator selects a private scheduler root; no canonical root registry,
//! product dispatch authority, migration, IPC or worker is introduced.
use ai_agent_core::scheduler_host::{ProjectScheduleQuery, project_schedule_page};
use ai_domain::ProjectId;
use ai_persistence::{Instance, StoreError};
use std::{ffi::OsString, path::Path};

const HELP: &str = "lab-project-scheduler <data> <scheduler-root> <project> jobs <after|-> <limit>\nlab-project-scheduler <data> <scheduler-root> <project> occurrences <job> <after-ms|-> <limit>\nlab-project-scheduler <data> <scheduler-root> <project> history <after-generation> <limit>";

fn arg(value: &OsString) -> Result<&str, Box<dyn std::error::Error>> {
    value
        .to_str()
        .ok_or_else(|| "invalid UTF-8 argument".into())
}
fn limit(value: &OsString) -> Result<u32, Box<dyn std::error::Error>> {
    let value = arg(value)?.parse::<u32>()?;
    if !(1..=64).contains(&value) {
        return Err("invalid page size".into());
    }
    Ok(value)
}
fn parse_query(args: &[OsString]) -> Result<ProjectScheduleQuery<'_>, Box<dyn std::error::Error>> {
    match args {
        [cmd, after, size] if cmd == "jobs" => {
            let after = arg(after)?;
            Ok(ProjectScheduleQuery::Jobs {
                after: (after != "-").then_some(after),
                limit: limit(size)?,
            })
        }
        [cmd, job, after, size] if cmd == "occurrences" => {
            let after = arg(after)?;
            Ok(ProjectScheduleQuery::Occurrences {
                job: arg(job)?,
                after: if after == "-" {
                    None
                } else {
                    Some(after.parse()?)
                },
                limit: limit(size)?,
            })
        }
        [cmd, after, size] if cmd == "history" => Ok(ProjectScheduleQuery::History {
            after: arg(after)?.parse()?,
            limit: limit(size)?,
        }),
        _ => Err(HELP.into()),
    }
}

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    if !args
        .first()
        .is_some_and(|cmd| cmd == "lab-project-scheduler")
    {
        return Ok(false);
    }
    if args.len() == 2 && args[1] == "--help" {
        println!("{HELP}");
        return Ok(true);
    }
    let [_, data, scheduler, project, query @ ..] = args else {
        return Err(HELP.into());
    };
    let project = ProjectId::parse(arg(project)?).map_err(|_| "invalid project")?;
    let query = parse_query(query)?;
    let uid = ai_ipc::linux::local_uid()?;
    let data = ai_ipc::linux::checked_directory(Path::new(data))?;
    let scheduler = ai_ipc::linux::checked_directory(Path::new(scheduler))?;
    if data.starts_with(&scheduler) || scheduler.starts_with(&data) {
        return Err("product and scheduler roots must be disjoint".into());
    }
    // Hold F01's cooperative instance lease throughout the scheduler read.
    // The F16 reader separately holds its existing editor lease. No waiting
    // on a busy writer and no lock acquired in reverse order here.
    let db = Instance::open(&data).await?;
    let result = async {
        let scope = db
            .live_scheduler_scope(uid, &project)
            .await?
            .ok_or(StoreError::CatalogUnavailable)?;
        let page = project_schedule_page(&scheduler, &scope, query).await?;
        db.verify_live_scheduler_scope(uid, &scope).await?;
        Ok::<_, Box<dyn std::error::Error>>(page)
    }
    .await;
    db.close().await;
    let page = result?;
    println!(
        "{}",
        serde_json::to_string(&serde_json::json!({
            "version": 1,
            "project": project.as_str(),
            "dispatch_authorized": false,
            "result": page,
        }))?
    );
    Ok(true)
}
