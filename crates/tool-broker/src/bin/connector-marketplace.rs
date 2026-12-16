//! Operator-facing catalogue browser. No token, account, installation or
//! tool execution. Registry network effects are feature-gated, interactive
//! and explicitly reviewed per DNS and HTTPS request.
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::{
    Scope,
    marketplace_catalog::{self as m, Catalog, Channel, Filter, Freshness, Origin, Risk},
};
use serde_json::{Value, json};
use std::{
    error::Error,
    io::{self, Read},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const HELP: &str = "\
connector-marketplace initial\n\
connector-marketplace initial-draft ID\n\
connector-marketplace catalog OWNER WORKSPACE PROJECT|- CONVERSATION SHA256 FETCHED_MS EXPIRES_MS [filters] (JSON stdin)\n\
  --query TEXT --origin curated|registry|imported --channel remote-http|local-stdio --risk read-only|may-write|destructive|unknown\n\
connector-marketplace registry OWNER WORKSPACE PROJECT|- CONVERSATION SEARCH (feature registry-http-lab; interactive)\n\
Scope IDs are local operator assertions, not authentication. No installation, OAuth or invocation.";
fn now() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
fn hex(h: [u8; 32]) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn hash(s: &str) -> Result<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid SHA-256".into());
    }
    let mut out = [0; 32];
    for (i, pair) in s.as_bytes().chunks_exact(2).enumerate() {
        *out.get_mut(i).ok_or("invalid SHA-256")? =
            u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
    }
    if out == [0; 32] {
        return Err("zero digest".into());
    }
    Ok(out)
}
fn scope(args: &[String]) -> Result<Scope> {
    let [owner, workspace, project, conversation] = args else {
        return Err("scope required".into());
    };
    Ok(Scope {
        owner: OwnerId::parse(owner).map_err(|_| "invalid owner")?,
        workspace: WorkspaceId::parse(workspace).map_err(|_| "invalid workspace")?,
        project: if project == "-" {
            None
        } else {
            Some(ProjectId::parse(project).map_err(|_| "invalid project")?)
        },
        conversation: Some(
            ConversationId::parse(conversation).map_err(|_| "invalid conversation")?,
        ),
    })
}
fn filters(args: &[String]) -> Result<Filter> {
    if args.len() > 8 {
        return Err("too many filters".into());
    }
    let mut iter = args.iter();
    let mut seen = std::collections::BTreeSet::new();
    let mut f = Filter::default();
    while let Some(k) = iter.next() {
        if !seen.insert(k.as_str()) {
            return Err("duplicate filter".into());
        }
        let v = iter.next().ok_or("missing filter value")?;
        match k.as_str() {
            "--query" => f.query = Some(v.clone()),
            "--origin" => {
                f.origin = Some(match v.as_str() {
                    "curated" => Origin::Curated,
                    "registry" => Origin::Registry,
                    "imported" => Origin::Imported,
                    _ => return Err("invalid origin".into()),
                })
            }
            "--channel" => {
                f.channel = Some(match v.as_str() {
                    "remote-http" => Channel::RemoteHttp,
                    "local-stdio" => Channel::LocalStdio,
                    _ => return Err("invalid channel".into()),
                })
            }
            "--risk" => {
                f.risk = Some(match v.as_str() {
                    "read-only" => Risk::ReadOnly,
                    "may-write" => Risk::MayWrite,
                    "destructive" => Risk::Destructive,
                    "unknown" => Risk::Unknown,
                    _ => return Err("invalid risk".into()),
                })
            }
            _ => return Err("unknown filter".into()),
        }
    }
    Ok(f)
}
fn catalog_error(e: m::Error) -> Box<dyn Error> {
    io::Error::other(format!("catalog rejected: {e:?}")).into()
}
fn catalog(args: &[String]) -> Result<Value> {
    if !(7..=15).contains(&args.len()) {
        return Err(HELP.into());
    }
    let scope = scope(&args[..4])?;
    let digest = hash(&args[4])?;
    let fetched = args[5].parse::<u64>()?;
    let expires = args[6].parse::<u64>()?;
    let filter = filters(&args[7..])?;
    if fetched == 0 {
        return Err("invalid acquisition time".into());
    }
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("catalog exceeds limit".into());
    }
    let at = now()?;
    let mut c = Catalog::new(scope.clone(), digest).map_err(catalog_error)?;
    let rev = c
        .restore_offline(&scope, 0, &bytes, digest, fetched, expires, at)
        .map_err(catalog_error)?;
    let mut cursor = None;
    let mut entries = Vec::new();
    loop {
        let page = c
            .page(&scope, rev, &filter, cursor.as_ref(), 100, at)
            .map_err(catalog_error)?;
        for card in page.cards {
            entries.push(json!({"entry":card.entry,"digest":hex(card.digest),"expired":card.freshness==Freshness::Expired,
                "trust":"unverified","installation":"unknown","connection":"unknown"}));
        }
        if entries.len() > 1024 {
            return Err("catalog result exceeds limit".into());
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    Ok(
        json!({"source":"offline_snapshot","observed_ms":at,"fetched_ms":fetched,"expires_ms":expires,
        "catalog_sha256":hex(digest),"network_used":false,"entries":entries}),
    )
}
#[cfg(feature = "registry-http-lab")]
mod remote {
    use super::*;
    use ai_tool_broker::{
        Authorized, Decision, Policy, Request, Rule, registry_http,
        registry_sync::{self as registry, Session, Status, Versions},
        web_policy::{Limits, RemotePolicy},
    };
    use std::{
        io::{IsTerminal, Write},
        net::IpAddr,
    };
    fn err(e: registry::Error) -> Box<dyn Error> {
        io::Error::other(format!("registry rejected: {e:?}")).into()
    }
    fn confirm(request: &Request, description: &str, deadline: u64) -> Result<(Authorized, u64)> {
        // Noninteractive callers cannot synthesize approval by piping text.
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err("interactive terminal approval required".into());
        }
        eprintln!(
            "{description}\nExact request SHA-256: {}\nType the request SHA-256 to approve, or anything else to cancel.",
            hex(request.fingerprint)
        );
        io::stderr().flush()?;
        let mut line = String::new();
        // Bound input even on a terminal. No token or password requested.
        let mut reader = io::stdin().lock().take(128);
        use std::io::BufRead;
        reader.read_line(&mut line)?;
        if !line.ends_with('\n') || line.trim_end_matches(['\r', '\n']) != hex(request.fingerprint)
        {
            return Err("request not approved".into());
        }
        let at = now()?;
        let expires = at
            .checked_add(30_000)
            .ok_or("clock overflow")?
            .min(deadline);
        if at >= expires {
            return Err("review expired".into());
        }
        let policy = Policy::new(vec![Rule {
            scope: request.scope.clone(),
            action: request.action,
            decision: Decision::Ask,
            fingerprint: Some(request.fingerprint),
        }]);
        let approval = policy
            .approve(request, at, expires)
            .map_err(|_| "approval rejected")?;
        let authorized = policy
            .authorize(request, Some(approval), at)
            .map_err(|_| "authorization rejected")?;
        Ok((authorized, at))
    }
    pub(super) async fn search(args: &[String]) -> Result<Value> {
        let [owner, workspace, project, conversation, query] = args else {
            return Err(HELP.into());
        };
        let scope = super::scope(&[
            owner.clone(),
            workspace.clone(),
            project.clone(),
            conversation.clone(),
        ])?;
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err("interactive terminal required".into());
        }
        let at = now()?;
        let deadline = at.checked_add(300_000).ok_or("clock overflow")?;
        let mut epoch = [0; 32];
        getrandom::fill(&mut epoch).map_err(|_| "randomness unavailable")?;
        let mut session = Session::start(
            scope.clone(),
            epoch,
            query,
            Versions::Latest,
            25,
            at,
            deadline,
        )
        .map_err(err)?;
        let mut net = RemotePolicy::new(
            scope.clone(),
            vec![registry::DOMAIN.into()],
            Limits {
                redirects: 0,
                wire_bytes: 512 * 1024,
                decoded_bytes: 512 * 1024,
            },
        )
        .map_err(|_| "network policy rejected")?;
        net.set_enabled(true);
        loop {
            let page = session.next_request(&scope, now()?).map_err(err)?;
            let request = registry_http::dns_request(&net, &page).map_err(err)?;
            let (approval, t) = confirm(
                &request,
                &format!("Resolve official MCP Registry for {}", page.url()),
                deadline,
            )?;
            let answers =
                registry_http::resolve(&net, &page, approval, t, std::future::pending::<()>())
                    .await
                    .map_err(err)?;
            let selected = answers
                .iter()
                .find_map(|ip| match ip {
                    IpAddr::V4(v) => Some(*v),
                    _ => None,
                })
                .ok_or("no admissible IPv4 address")?;
            let hop = registry_http::plan(&net, &page, &answers, selected).map_err(err)?;
            let (approval, t) = confirm(
                hop.request(),
                &format!("GET {} via {}", page.url(), hop.peer()),
                deadline,
            )?;
            let response = registry_http::fetch(
                &net,
                page,
                &answers,
                selected,
                approval,
                t,
                std::future::pending::<()>(),
            )
            .await
            .map_err(err)?;
            if response.accept(&mut session, now()?).map_err(err)? {
                break;
            }
        }
        let at = now()?;
        let expires = at.checked_add(300_000).ok_or("clock overflow")?;
        let snapshot = session.finish(&scope, at, expires).map_err(err)?;
        let records=snapshot.records(&scope).map_err(err)?.map(|r|json!({
            "name":r.key.name,"version":r.key.version,"id":r.connector_id(),"digest":hex(r.digest),
            "status":match r.status{Status::Active=>"active",Status::Deprecated=>"deprecated",Status::Deleted=>"deleted",Status::Unknown=>"unknown"},
            "title":r.title,"description":r.description,"remote_endpoint":r.remote,"package_count":r.packages,
            "complex_remote":r.complex_remote,"latest":r.latest,"trust":"unverified","installation":"unknown"
        })).collect::<Vec<_>>();
        Ok(
            json!({"source":"official_mcp_registry_search","snapshot_sha256":hex(snapshot.digest()),"observed_ms":at,
            "expires_ms":snapshot.expires(),"network_used":true,"complete_search":true,"entries":records}),
        )
    }
}
fn run() -> Result<Option<Value>> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().map_err(|_| "invalid UTF-8 argument"))
        .collect::<std::result::Result<_, _>>()?;
    match args.as_slice() {
        [] => {
            println!("{HELP}");
            Ok(None)
        }
        [cmd] if cmd == "--help" => {
            println!("{HELP}");
            Ok(None)
        }
        [cmd] if cmd == "initial" => Ok(Some(
            json!({"source":"documented_initial_profiles","entries":m::initial::PROFILES.iter().map(|p|
            json!({"profile":p,"setup_required":true,"trust":"unverified","installation":"unknown","connection":"unknown"})).collect::<Vec<_>>()}),
        )),
        [cmd, id] if cmd == "initial-draft" => {
            let entry = m::initial::draft(id).map_err(catalog_error)?;
            Ok(Some(
                json!({"entry":entry,"digest":hex(m::entry_digest(&entry).map_err(catalog_error)?),
                "trust":"unverified","installation":"unknown","connection":"unknown","review_required":true}),
            ))
        }
        [cmd, rest @ ..] if cmd == "catalog" => Ok(Some(catalog(rest)?)),
        [cmd, rest @ ..] if cmd == "registry" => {
            #[cfg(feature = "registry-http-lab")]
            {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                Ok(Some(rt.block_on(remote::search(rest))?))
            }
            #[cfg(not(feature = "registry-http-lab"))]
            {
                let _ = rest;
                Err("registry requires explicit registry-http-lab feature".into())
            }
        }
        _ => Err(HELP.into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(Some(v)) => match serde_json::to_string_pretty(&v) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(_) => ExitCode::FAILURE,
        },
        Ok(None) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("connector-marketplace: {e}");
            ExitCode::FAILURE
        }
    }
}
