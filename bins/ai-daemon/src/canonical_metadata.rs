//! Read-only canonical F01 metadata, not physical CAS or scheduler authority.
use ai_domain::{JobId, RunId, SessionId};
use ai_persistence::{
    BillingKind, CasNamespace, CompactionMode, ConnectorAccountKey, InstalledModelCursor, Instance,
    NodeKey, PairingOutcome, PreferenceScope, ProviderAccountKey, StoreError, TokenObservation,
    UsageMetric,
};
use serde_json::{Value, json};
use std::{ffi::OsString, path::Path};

const HELP: &str = "lab-canonical-metadata <data> <global|workspace|project|session> <scope-id> cas <model|attachment|revision|artifact> <after|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> schedules <after-job|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> occurrences <job> <after-ms|-> <limit>\nlab-canonical-metadata <data> workspace <id> workspace-head\nlab-canonical-metadata <data> global global model-revisions <model> <after-revision> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> attachments <after|-> <limit>\nlab-canonical-metadata <data> session <id> context <revision|->\nlab-canonical-metadata <data> global global provider-accounts <after-id|-> <epoch|-> <limit>\nlab-canonical-metadata <data> global global provider-sessions <after|-> <limit> <observed-ms>\nlab-canonical-metadata <data> session <id> provider-usage <run> <after-sequence> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> extensions <after|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> connector-installation <owner> <installation>\nlab-canonical-metadata <data> <scope-kind> <scope-id> connector-manifest <installation> <revision> <activation>\nlab-canonical-metadata <data> <scope-kind> <scope-id> connector-accounts <installation> <after|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> connector-catalog <installation> <account> <epoch> <observed-ms>\nlab-canonical-metadata <data> session <id> questions <after|-> <limit>\nlab-canonical-metadata <data> session <id> question-answers <question> <after-version> <limit>\nlab-canonical-metadata <data> session <id> tool-intents <after|-> <limit>\nlab-canonical-metadata <data> session <id> tool-audit <call>\nlab-canonical-metadata <data> <scope-kind> <scope-id> tool-policies <after-revision> <limit>\nlab-canonical-metadata <data> global global node-inventory <node> <epoch> <observed-ms>\nlab-canonical-metadata <data> global global resource-reservations <node> <after|-> <limit>\nlab-canonical-metadata <data> session <id> delegated-tasks <run> <after-ordinal> <limit>\nlab-canonical-metadata <data> project <id> memory-consent\nlab-canonical-metadata <data> project <id> memory-records <consent> <observed-ms> <after|-> <limit>\nlab-canonical-metadata <data> project <id> project-roots <after|-> <limit>\nlab-canonical-metadata <data> workspace <id> snapshot-leases <after|-> <limit>\nlab-canonical-metadata <data> workspace <id> patch-bundles <after|-> <limit>\nlab-canonical-metadata <data> project <id> test-jobs <after|-> <limit>\nlab-canonical-metadata <data> project <id> test-result <job>\nlab-canonical-metadata <data> global global installed-models <after-id|-> <after-revision|-> <limit>\nlab-canonical-metadata <data> <scope-kind> <scope-id> saved-attachments <after|-> <limit>\nlab-canonical-metadata <data> session <id> compaction-policy\nlab-canonical-metadata <data> session <id> compaction-assessment <revision> <observed-ms> <manual|automatic>\nlab-canonical-metadata <data> session <id> compaction-attempt <attempt>\nlab-canonical-metadata <data> global global pairing-status <challenge>\nlab-canonical-metadata <data> global global remote-grant-status <grant> <observed-ms>\nlab-canonical-metadata <data> global global broker-grant-status <grant> <observed-ms> (credential-marketplace feature)";
fn arg(raw: &OsString) -> Result<&str, StoreError> {
    raw.to_str().ok_or(StoreError::InvalidScope)
}
fn limit(raw: &OsString) -> Result<u32, StoreError> {
    let n = crate::parse_number::<u32>(raw)?;
    if !(1..=64).contains(&n) {
        return Err(StoreError::InvalidScope);
    }
    Ok(n)
}
fn namespace(raw: &OsString) -> Result<CasNamespace, StoreError> {
    match arg(raw)? {
        "model" => Ok(CasNamespace::Model),
        "attachment" => Ok(CasNamespace::Attachment),
        "revision" => Ok(CasNamespace::Revision),
        "artifact" => Ok(CasNamespace::Artifact),
        _ => Err(StoreError::InvalidScope),
    }
}
fn optional(raw: &OsString) -> Result<Option<&str>, StoreError> {
    let s = arg(raw)?;
    Ok((s != "-").then_some(s))
}
fn hex(hash: [u8; 32]) -> String {
    hash.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

fn observation(value: TokenObservation) -> Value {
    match value {
        TokenObservation::Unknown => json!({"kind":"unknown","tokens":null}),
        TokenObservation::Estimated(n) => json!({"kind":"estimated","tokens":n}),
        TokenObservation::Measured(n) => json!({"kind":"measured","tokens":n}),
    }
}
fn billing(value: BillingKind) -> &'static str {
    match value {
        BillingKind::Subscription => "subscription",
        BillingKind::Local => "local",
        BillingKind::Api => "api",
    }
}
fn metric(value: UsageMetric) -> &'static str {
    match value {
        UsageMetric::Input => "input_tokens",
        UsageMetric::Output => "output_tokens",
        UsageMetric::Cached => "cached_tokens",
        UsageMetric::Context => "context_tokens",
        UsageMetric::Billed => "billed_tokens",
    }
}

async fn inspect(
    db: &Instance,
    uid: u32,
    scope: &PreferenceScope,
    query: &[OsString],
) -> Result<Value, StoreError> {
    match query {
        [cmd, ns, after, size] if cmd == "cas" => {
            let page = db
                .list_cas_references(uid, scope, namespace(ns)?, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.object.id,"hash":r.hash.map(hex),"bytes":r.bytes,"created_ms":r.created_ms,
                "deleted_ms":r.deleted_ms,"pinned":r.pinned,"unreleased_leases":r.unreleased_leases
            })).collect();
            Ok(json!({"kind":"cas","namespace":arg(ns)?,"records":records,"next":page.next}))
        }
        [cmd, after, size] if cmd == "schedules" => {
            let after = optional(after)?
                .map(JobId::parse)
                .transpose()
                .map_err(|_| StoreError::InvalidScope)?;
            let page = db
                .list_scheduled_jobs(uid, scope, after.as_ref(), limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id.as_str(),"paused":r.paused,"deleted_ms":r.deleted_ms,"revision":r.revision,"created_ms":r.created_ms
            })).collect();
            Ok(
                json!({"kind":"schedules","records":records,"next":page.next.as_ref().map(JobId::as_str)}),
            )
        }
        [cmd, job, after, size] if cmd == "occurrences" => {
            let job = JobId::parse(arg(job)?).map_err(|_| StoreError::InvalidScope)?;
            let after = optional(after)?
                .map(str::parse::<u64>)
                .transpose()
                .map_err(|_| StoreError::InvalidScope)?;
            let page = db
                .list_schedule_occurrences(uid, scope, &job, after, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "due_ms":r.due_ms,"revision":r.revision,"latest_start_ms":r.latest_start_ms,"expires_ms":r.expires_ms,
                "state":format!("{:?}",r.state),"attempts":r.attempts
            })).collect();
            Ok(json!({"kind":"occurrences","job":job.as_str(),"records":records,"next":page.next}))
        }
        [cmd] if cmd == "workspace-head" => {
            let PreferenceScope::Workspace(w) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let head = db
                .workspace_revision_head(uid, w)
                .await?
                .map(|h| json!({"id":h.id,"epoch":h.epoch,"sequence":h.sequence}));
            Ok(json!({"kind":"workspace-head","workspace":w.as_str(),"head":head}))
        }
        [cmd, model, after, size]
            if cmd == "model-revisions" && matches!(scope, PreferenceScope::Global) =>
        {
            let page = db
                .list_model_revisions(
                    uid,
                    arg(model)?,
                    crate::parse_number::<u64>(after)?,
                    limit(size)?,
                )
                .await?;
            let records: Vec<_> = page
                .records
                .into_iter()
                .map(|r| {
                    json!({
                        "model_id":r.model_id,"revision":r.revision,"created_ms":r.created_ms,
                        "manifest_ref":r.manifest.id,"manifest_hash":hex(r.manifest.hash)
                    })
                })
                .collect();
            Ok(json!({"kind":"model-revisions","records":records,"next":page.next}))
        }
        [cmd, after, size] if cmd == "attachments" => {
            let page = db
                .list_attachments(uid, scope, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"media":r.media.as_str(),"bytes":r.bytes,"created_ms":r.created_ms,"revoked_ms":r.revoked_ms
            })).collect();
            Ok(json!({"kind":"attachments","records":records,"next":page.next}))
        }
        [cmd, rev] if cmd == "context" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let revision = optional(rev)?
                .map(str::parse::<u64>)
                .transpose()
                .map_err(|_| StoreError::InvalidScope)?;
            let record=db.read_context_revision(uid,session,revision).await?.map(|r|json!({
                "revision":r.revision,"parent":r.parent,"available_tokens":r.available_tokens,
                "total":observation(r.total_tokens),"created_ms":r.created_ms,"sealed_ms":r.sealed_ms,
                "change":r.change.map(|c|format!("{c:?}")),
                "members":r.members.into_iter().map(|m|json!({"id":m.id,"pinned":m.pinned,"observation":observation(m.tokens)})).collect::<Vec<_>>()
            }));
            Ok(json!({"kind":"context","record":record}))
        }
        [cmd, after, epoch, size]
            if cmd == "provider-accounts" && matches!(scope, PreferenceScope::Global) =>
        {
            let cursor = match (optional(after)?, optional(epoch)?) {
                (None, None) => None,
                (Some(id), Some(epoch)) => Some(ProviderAccountKey {
                    id: id.into(),
                    epoch: epoch.parse().map_err(|_| StoreError::InvalidScope)?,
                }),
                _ => return Err(StoreError::InvalidScope),
            };
            let page = db
                .list_provider_accounts(uid, cursor.as_ref(), limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.key.id,"epoch":r.key.epoch,"provider":r.provider.as_str(),"billing":billing(r.billing),
                "bound_ms":r.bound_ms,"revoked_ms":r.revoked_ms
            })).collect();
            let next = page.next.map(|k| json!({"id":k.id,"epoch":k.epoch}));
            Ok(json!({"kind":"provider-accounts","records":records,"next":next}))
        }
        [cmd, after, size, now]
            if cmd == "provider-sessions" && matches!(scope, PreferenceScope::Global) =>
        {
            let cursor = optional(after)?
                .map(SessionId::parse)
                .transpose()
                .map_err(|_| StoreError::InvalidScope)?;
            let now = crate::parse_number::<u64>(now)?;
            let page = db
                .list_saved_provider_sessions(uid, cursor.as_ref(), limit(size)?, now)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "session":r.session.as_str(),"provider":r.provider.as_str(),"state":r.state.as_str(),
                "account_id":r.binding.account.id,"epoch":r.binding.account.epoch,
                "capability_revision":r.binding.capability_revision,"created_ms":r.binding.created_ms
            })).collect();
            Ok(
                json!({"kind":"provider-sessions","records":records,"next":page.next.as_ref().map(SessionId::as_str),"observed_ms":now,"reconnect_authorized":false}),
            )
        }
        [cmd, run, after, size] if cmd == "provider-usage" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let run = RunId::parse(arg(run)?).map_err(|_| StoreError::InvalidScope)?;
            let page = db
                .list_provider_usage(
                    uid,
                    session,
                    &run,
                    crate::parse_number::<u64>(after)?,
                    limit(size)?,
                )
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "sequence":r.sequence,"metric":metric(r.metric),"observation":observation(r.observation),"recorded_ms":r.recorded_ms
            })).collect();
            Ok(json!({"kind":"provider-usage","records":records,"next":page.next}))
        }
        [cmd, after, size] if cmd == "extensions" => {
            let page = db
                .list_extensions(uid, scope, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"extension_kind":format!("{:?}",r.kind),"revision":r.revision,
                "activation_version":r.activation_version,"active_revision":r.active_revision,"retired_ms":r.retired_ms
            })).collect();
            Ok(
                json!({"kind":"extensions","records":records,"next":page.next,"execution_authorized":false}),
            )
        }
        [cmd, principal, installation] if cmd == "connector-installation" => {
            let now=crate::now_ms()?;
            let record=db.remote_installation_record(uid,arg(principal)?,scope,arg(installation)?,now)
                .await.map_err(|_|StoreError::ExtensionTransition)?;
            let record=record.map(|r|json!({"installation":r.installation,"revision":r.head.revision,
                "activation":r.head.activation,"active_version":r.active.revision.version,
                "active_hash":hex(r.active.revision.manifest_hash),
                "history":r.history.into_iter().map(|v|json!({"revision":v.revision.number,
                    "version":v.revision.version,"hash":hex(v.revision.manifest_hash)})).collect::<Vec<_>>()}));
            Ok(json!({"kind":"connector-installation","record":record,"observed_ms":now,
                "physical_verified":false,"execution_authorized":false}))
        }
        [cmd, installation, revision, activation] if cmd == "connector-manifest" => {
            let now = crate::now_ms()?;
            let (binding, raw) = db.read_active_connector_manifest(uid, scope, arg(installation)?,
                crate::parse_number(revision)?, crate::parse_number(activation)?, now).await?;
            let entry = ai_tool_broker::marketplace_catalog::remote_manifest::decode(&raw, binding.hash)
                .map_err(|_| StoreError::ExtensionTransition)?;
            if entry.key.id != binding.installation || entry.key.version != binding.version_label {
                return Err(StoreError::ExtensionTransition);
            }
            Ok(json!({"kind":"connector-manifest","installation":binding.installation,
                "revision":binding.revision,"activation":binding.activation,"version":binding.version_label,
                "hash":hex(binding.hash),"bytes":binding.bytes,"manifest_verified":true,
                "execution_authorized":false,"remote_authenticated":false,"observed_ms":now}))
        }
        [cmd, installation, after, size] if cmd == "connector-accounts" => {
            let now = crate::now_ms()?;
            let page = db.list_connector_accounts(uid, scope, arg(installation)?, optional(after)?, limit(size)?, now).await?;
            let records: Vec<_> = page.records.into_iter().map(|r| json!({
                "installation":r.key.installation,"account":r.key.account,"epoch":r.key.epoch,
                "environment":format!("{:?}",r.environment),"bound_ms":r.bound_ms,
                "revoked_ms":r.revoked_ms,"catalog_revision":r.catalog_revision,
                "catalog_expires_ms":r.catalog_expires_ms,"catalog_state":format!("{:?}",r.catalog_state)
            })).collect();
            Ok(json!({"kind":"connector-accounts","records":records,"next":page.next,
                "observed_ms":now,"execution_authorized":false,"remote_authenticated":false}))
        }
        [cmd, installation, account, epoch, now] if cmd == "connector-catalog" => {
            let key = ConnectorAccountKey {
                installation: arg(installation)?.into(),
                account: arg(account)?.into(),
                epoch: crate::parse_number(epoch)?,
            };
            let now = crate::parse_number::<u64>(now)?;
            let record=db.read_connector_catalog(uid,scope,&key,now).await?.map(|r|json!({
                "revision":r.key.revision,"installation_revision":r.installation_revision,"hash":hex(r.hash),"expires_ms":r.expires_ms,
                "tools":r.tools.into_iter().map(|t|json!({"id":t.id,"schema_hash":hex(t.schema_hash),"action":format!("{:?}",t.action)})).collect::<Vec<_>>()
            }));
            Ok(
                json!({"kind":"connector-catalog","record":record,"observed_ms":now,"execution_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "questions" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_questions(uid, session, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"run":r.run.as_str(),"state":format!("{:?}",r.state),"created_ms":r.created_ms,
                "updated_ms":r.updated_ms,"expires_ms":r.expires_ms,"answer_version":r.answer_version,"blockers":r.blockers
            })).collect();
            Ok(
                json!({"kind":"questions","records":records,"next":page.next,"resume_authorized":false}),
            )
        }
        [cmd, question, after, size] if cmd == "question-answers" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_question_answers(
                    uid,
                    session,
                    arg(question)?,
                    crate::parse_number::<u64>(after)?,
                    limit(size)?,
                )
                .await?;
            let records: Vec<_> = page
                .records
                .into_iter()
                .map(|r| {
                    json!({
                        "version":r.version,"answered_ms":r.answered_ms,"complete":r.complete
                    })
                })
                .collect();
            Ok(
                json!({"kind":"question-answers","records":records,"next":page.next,"resume_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "tool-intents" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_tool_intents(uid, session, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "call_id":r.call_id,"run":r.run.as_str(),"action":format!("{:?}",r.action),"state":format!("{:?}",r.state),
                "created_ms":r.created_ms,"deadline_ms":r.deadline_ms,"decision":r.decision.map(|d|format!("{d:?}")),
                "decision_expires_ms":r.decision_expires_ms
            })).collect();
            Ok(
                json!({"kind":"tool-intents","records":records,"next":page.next,"execution_authorized":false}),
            )
        }
        [cmd, call] if cmd == "tool-audit" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let records:Vec<_>=db.list_tool_audit(uid,session,arg(call)?).await?.into_iter().map(|r|json!({
                "sequence":r.sequence,"state":format!("{:?}",r.state),"recorded_ms":r.recorded_ms,
                "has_approval":r.has_approval,"has_evidence":r.has_evidence
            })).collect();
            Ok(json!({"kind":"tool-audit","records":records,"execution_authorized":false}))
        }
        [cmd, after, size] if cmd == "tool-policies" => {
            let page = db
                .list_tool_policy_revisions(
                    uid,
                    scope,
                    crate::parse_number::<u64>(after)?,
                    limit(size)?,
                )
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "revision":r.revision,"policy_hash":hex(r.policy_hash),"created_ms":r.created_ms,"sealed_ms":r.sealed_ms
            })).collect();
            Ok(
                json!({"kind":"tool-policies","records":records,"next":page.next,"execution_authorized":false}),
            )
        }
        [cmd, node, epoch, now]
            if cmd == "node-inventory" && matches!(scope, PreferenceScope::Global) =>
        {
            let key = NodeKey {
                id: arg(node)?.into(),
                epoch: crate::parse_number(epoch)?,
            };
            let now = crate::parse_number::<u64>(now)?;
            let record=db.current_node_inventory(uid,&key,now).await?.map(|r|json!({
                "revision":r.revision,"observed_ms":r.observed_ms,
                "domains":r.inventory.domains.into_iter().map(|d|json!({
                    "id":d.id,"kind":format!("{:?}",d.kind),"installed":d.installed,"available":d.available,
                    "reservable":d.reservable,"observation":format!("{:?}",d.observation)
                })).collect::<Vec<_>>(),
                "devices":r.inventory.devices.into_iter().map(|d|json!({
                    "id":d.id,"domain":d.domain,"kind":format!("{:?}",d.kind)
                })).collect::<Vec<_>>()
            }));
            Ok(
                json!({"kind":"node-inventory","node":key.id,"epoch":key.epoch,"record":record,
                "requested_observation_ms":now,"live_probe":false,"admission_authorized":false}),
            )
        }
        [cmd, node, after, size]
            if cmd == "resource-reservations" && matches!(scope, PreferenceScope::Global) =>
        {
            let page = db
                .list_resource_reservations(uid, arg(node)?, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.reservation.id,"epoch":r.reservation.node.epoch,"inventory":r.reservation.inventory,
                "domain":r.reservation.domain,"resource_kind":format!("{:?}",r.reservation.kind),
                "bytes":r.reservation.bytes,"acquired_ms":r.reservation.acquired_ms,
                "expires_ms":r.reservation.expires_ms,"released_ms":r.released_ms,
                "unreleased":r.released_ms.is_none()
            })).collect();
            Ok(
                json!({"kind":"resource-reservations","records":records,"next":page.next,"admission_authorized":false}),
            )
        }
        [cmd, run, after, size] if cmd == "delegated-tasks" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let run = RunId::parse(arg(run)?).map_err(|_| StoreError::InvalidScope)?;
            let page = db
                .list_delegated_tasks(
                    uid,
                    session,
                    &run,
                    crate::parse_number::<u64>(after)?,
                    limit(size)?,
                )
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"ordinal":r.ordinal,"state":format!("{:?}",r.state),"tokens":r.tokens,
                "deadline_ms":r.deadline_ms,"sealed":r.sealed,"dependencies":r.dependencies
            })).collect();
            Ok(
                json!({"kind":"delegated-tasks","records":records,"next":page.next,"dispatch_authorized":false}),
            )
        }
        [cmd] if cmd == "memory-consent" => {
            let PreferenceScope::Project(project) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let record = db
                .current_project_memory_consent(uid, project)
                .await?
                .map(|r| {
                    json!({
                        "revision":r.revision,"enabled":r.enabled,"recorded_ms":r.recorded_ms
                    })
                });
            Ok(json!({"kind":"memory-consent","record":record,"export_authorized":false}))
        }
        [cmd, consent, now, after, size] if cmd == "memory-records" => {
            let PreferenceScope::Project(project) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_project_memory(
                    uid,
                    project,
                    crate::parse_number(consent)?,
                    crate::parse_number(now)?,
                    optional(after)?,
                    limit(size)?,
                )
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"revision":r.revision,"consent":r.consent,"memory_kind":format!("{:?}",r.kind),
                "pinned":r.pinned,"recorded_ms":r.recorded_ms,"expires_ms":r.expires_ms
            })).collect();
            Ok(
                json!({"kind":"memory-records","records":records,"next":page.next,"export_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "project-roots" => {
            let PreferenceScope::Project(project) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_project_roots(uid, project, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"revision":r.revision,"retired":r.retired,"recorded_ms":r.recorded_ms
            })).collect();
            Ok(
                json!({"kind":"project-roots","records":records,"next":page.next,"filesystem_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "snapshot-leases" => {
            let PreferenceScope::Workspace(workspace) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_snapshot_leases(uid, workspace, optional(after)?, limit(size)?)
                .await?;
            let records: Vec<_> = page
                .records
                .into_iter()
                .map(|r| {
                    json!({
                        "id":r.id,"revision":r.revision,"node":r.node.id,"epoch":r.node.epoch,
                        "bytes":r.bytes,"acquired_ms":r.acquired_ms,"expires_ms":r.expires_ms,
                        "released_ms":r.released_ms,"transfer":r.transfer.map(|t|format!("{t:?}"))
                    })
                })
                .collect();
            Ok(
                json!({"kind":"snapshot-leases","records":records,"next":page.next,"transfer_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "patch-bundles" => {
            let PreferenceScope::Workspace(workspace) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_patch_bundles(uid, workspace, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"base_revision":r.base_revision,"state":format!("{:?}",r.state),"result_revision":r.result_revision
            })).collect();
            Ok(
                json!({"kind":"patch-bundles","records":records,"next":page.next,"apply_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "test-jobs" => {
            let PreferenceScope::Project(project) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let page = db
                .list_test_jobs(uid, project, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"profile_id":r.profile_id,"profile_revision":r.profile_revision,
                "revision_id":r.revision_id,"state":format!("{:?}",r.state),"created_ms":r.created_ms,
                "deadline_ms":r.deadline_ms,"has_attempt":r.has_attempt,"has_result":r.has_result
            })).collect();
            Ok(
                json!({"kind":"test-jobs","records":records,"next":page.next,"execution_authorized":false}),
            )
        }
        [cmd, job] if cmd == "test-result" => {
            let PreferenceScope::Project(project) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let record=db.read_test_result(uid,project,arg(job)?).await?.map(|r|json!({
                "exit_code":r.exit_code,"duration_ms":r.duration_ms,"recorded_ms":r.recorded_ms
            }));
            Ok(json!({"kind":"test-result","record":record,"execution_authorized":false}))
        }
        [cmd, after, revision, size]
            if cmd == "installed-models" && matches!(scope, PreferenceScope::Global) =>
        {
            let cursor = match (optional(after)?, optional(revision)?) {
                (None, None) => None,
                (Some(id), Some(rev)) => Some(InstalledModelCursor {
                    id: id.into(),
                    revision: rev.parse().map_err(|_| StoreError::InvalidScope)?,
                }),
                _ => return Err(StoreError::InvalidScope),
            };
            let page = db
                .list_installed_model_references(uid, cursor.as_ref(), limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.key.id,"revision":r.key.revision,"weights_bytes":r.weights_bytes,"bound_ms":r.bound_ms
            })).collect();
            let next = page.next.map(|c| json!({"id":c.id,"revision":c.revision}));
            Ok(
                json!({"kind":"installed-models","records":records,"next":next,"inference_authorized":false}),
            )
        }
        [cmd, after, size] if cmd == "saved-attachments" => {
            let page = db
                .list_saved_attachment_references(uid, scope, optional(after)?, limit(size)?)
                .await?;
            let records:Vec<_>=page.records.into_iter().map(|r|json!({
                "id":r.id,"media":r.media.as_str(),"bytes":r.bytes,"created_ms":r.created_ms,"revoked_ms":r.revoked_ms
            })).collect();
            Ok(
                json!({"kind":"saved-attachments","records":records,"next":page.next,"payload_access_authorized":false}),
            )
        }
        [cmd] if cmd == "compaction-policy" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let record=db.read_compaction_policy(uid,session).await?.map(|r|{
                let (mode,value)=match r.draft.mode{
                    CompactionMode::Native=>("native",None),CompactionMode::Manual=>("manual",None),
                    CompactionMode::Absolute(n)=>("absolute",Some(n)),CompactionMode::Percent(n)=>("percent",Some(u64::from(n)))
                };
                json!({"revision":r.revision,"created_ms":r.created_ms,"mode":mode,"threshold":value,
                    "cooldown_ms":r.draft.cooldown_ms,"min_reduction_percent":r.draft.min_reduction_percent,
                    "max_attempts":r.draft.max_attempts,"provider_bound":r.draft.account.is_some()})
            });
            Ok(json!({"kind":"compaction-policy","record":record,"execution_authorized":false}))
        }
        [cmd, revision, now, mode] if cmd == "compaction-assessment" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let manual = match arg(mode)? {
                "manual" => true,
                "automatic" => false,
                _ => return Err(StoreError::InvalidScope),
            };
            let now = crate::parse_number::<u64>(now)?;
            // This offline reader cannot attest runtime idleness. Fail closed.
            let r = db
                .assess_compaction(
                    uid,
                    session,
                    crate::parse_number(revision)?,
                    now,
                    manual,
                    false,
                )
                .await?;
            Ok(
                json!({"kind":"compaction-assessment","readiness":format!("{:?}",r.readiness),
                "policy_revision":r.policy_revision,"context_revision":r.context_revision,"input_limit":r.input_limit,
                "count":observation(r.count),"threshold":r.requested_threshold,"provider_native_requested":r.provider_native,
                "observed_ms":now,"runtime_idle_verified":false,"execution_authorized":false}),
            )
        }
        [cmd, attempt] if cmd == "compaction-attempt" => {
            let PreferenceScope::Session(session) = scope else {
                return Err(StoreError::InvalidScope);
            };
            let record=db.read_compaction_attempt(uid,session,arg(attempt)?).await?.map(|r|json!({
                "id":r.id,"policy_revision":r.policy_revision,"before":r.before,"after":r.after,
                "manual":r.manual,"state":format!("{:?}",r.state),"created_ms":r.created_ms,
                "deadline_ms":r.deadline_ms,"updated_ms":r.updated_ms,"has_evidence":r.evidence_ref.is_some()
            }));
            Ok(json!({"kind":"compaction-attempt","record":record,"execution_authorized":false}))
        }
        [cmd, id] if cmd == "pairing-status" && matches!(scope, PreferenceScope::Global) => {
            let r = db.read_node_pairing(uid, arg(id)?).await?;
            let (outcome, epoch) = match r.outcome {
                PairingOutcome::Pending => ("pending", None),
                PairingOutcome::Confirmed(k) => ("confirmed", Some(k.epoch)),
                PairingOutcome::Rejected => ("rejected", None),
                PairingOutcome::Cancelled => ("cancelled", None),
                PairingOutcome::Expired => ("expired", None),
            };
            Ok(
                json!({"kind":"pairing-status","id":r.challenge.id,"node":r.challenge.node_id,
                "outcome":outcome,"epoch":epoch,"created_ms":r.challenge.created_ms,
                "expires_ms":r.challenge.expires_ms,"recorded_ms":r.recorded_ms,"transport_authenticated":false}),
            )
        }
        [cmd, id, now]
            if cmd == "remote-grant-status" && matches!(scope, PreferenceScope::Global) =>
        {
            let now = crate::parse_number::<u64>(now)?;
            let r = db.remote_workspace_grant_status(uid, arg(id)?, now).await?;
            Ok(
                json!({"kind":"remote-grant-status","id":r.grant.draft.id,"node":r.grant.node.id,
                "epoch":r.grant.node.epoch,"snapshot":r.grant.snapshot_id,"direction":format!("{:?}",r.grant.draft.direction),
                "expires_ms":r.grant.draft.expires_ms,"revoked_ms":r.revoked_ms,
                "max_calls":r.grant.draft.max_calls,"used_calls":r.used_calls,
                "max_bytes":r.grant.draft.max_bytes,"used_bytes":r.used_bytes,
                "unresolved":r.unresolved.is_some(),"journal_usable":r.usable,
                "observed_ms":now,"transport_authenticated":false,"transfer_authorized":false}),
            )
        }
        #[cfg(feature = "credential-marketplace")]
        [cmd, id, now]
            if cmd == "broker-grant-status" && matches!(scope, PreferenceScope::Global) =>
        {
            let now = crate::parse_number::<u64>(now)?;
            let r = db.broker_grant_status(uid, arg(id)?, now).await?;
            Ok(
                json!({"kind":"broker-grant-status","id":r.key.id,"state":format!("{:?}",r.state),
                "run":r.job.run.as_str(),"task":r.job.task,"attempt":r.job.attempt,
                "node":r.node.id,"epoch":r.node.epoch,"issued_ms":r.issued_ms,"expires_ms":r.expires_ms,
                "claimed_ms":r.claimed_ms,"revoked_ms":r.revoked_ms,
                "max_result_bytes":r.max_result_bytes,"token_budget":r.token_budget,
                "reported_tokens":r.reported_tokens,"observed_ms":now,
                "transport_authenticated":false,"execution_authorized":false,"secret_export_authorized":false}),
            )
        }
        _ => Err(StoreError::InvalidScope),
    }
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    if !args.first().is_some_and(|c| c == "lab-canonical-metadata") {
        return Ok(false);
    }
    if args.len() == 2 && args[1] == "--help" {
        println!("{HELP}");
        return Ok(true);
    }
    let [_, dir, kind, id, query @ ..] = args else {
        return Err(HELP.into());
    };
    let scope = crate::preferences::scope(kind, id)?;
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let db = Instance::open(&dir).await?;
    let result = inspect(&db, uid, &scope, query).await;
    db.close().await;
    println!(
        "{}",
        serde_json::to_string(&json!({
            "version":1,"source":"canonical-f01-metadata","physical_verified":false,
            "dispatch_authorized":false,"result":result?
        }))?
    );
    Ok(true)
}
