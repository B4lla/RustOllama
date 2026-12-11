//! Bounded, exact context slice for the owner-operated local CPU route.
//! No transcript scans, implicit attachments or cross-conversation reads.
use ai_daemon::agent_catalog::{permissions::require_context_read, profiles::saved_profile};
use ai_persistence::Instance;
use ai_tool_broker::Scope;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::{error::Error, ffi::OsString, io, path::Path};

const MAX_MESSAGES: usize = 4;
const MAX_MESSAGE_BYTES: usize = 1024;
const MAX_PROMPT: usize = 4096;
type Failure = Box<dyn Error>;

#[derive(Serialize)]
struct Message {
    sequence: u64,
    id: String,
    role: &'static str,
    text: String,
}

pub(crate) struct Selected {
    fingerprint: String,
    messages: Vec<Message>,
}

impl Selected {
    async fn load(
        db: &Instance,
        uid: u32,
        scope: &Scope,
        revision: u64,
        agent: &str,
        seqs: &[u64],
    ) -> Result<Self, Failure> {
        let chat = scope.conversation.as_ref().ok_or_else(invalid)?;
        let mut messages = Vec::with_capacity(seqs.len());
        for seq in seqs {
            let item = db
                .read_selected_message(uid, chat, *seq, MAX_MESSAGE_BYTES)
                .await?;
            messages.push(Message {
                sequence: item.sequence,
                id: item.id.as_str().into(),
                role: item.role.as_str(),
                text: item.body,
            });
        }
        let binding = (
            "rustollama/f15/selected-context/v1",
            scope.owner.as_str(),
            scope.workspace.as_str(),
            scope.project.as_ref().ok_or_else(invalid)?.as_str(),
            chat.as_str(),
            revision,
            agent,
            &messages,
        );
        let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&binding)?));
        Ok(Self {
            fingerprint,
            messages,
        })
    }

    fn summary(&self) -> Result<String, Failure> {
        let selected: Vec<_> = self
            .messages
            .iter()
            .map(|m| {
                serde_json::json!({
                    "sequence": m.sequence, "role": m.role, "bytes": m.text.len(),
                })
            })
            .collect();
        Ok(serde_json::to_string(&serde_json::json!({
            "version":1,"context_sha256":self.fingerprint,"selected":selected,
        }))?)
    }

    pub(crate) fn prompt(&self, task: &str) -> Result<String, Failure> {
        #[derive(Serialize)]
        struct Fragment<'a> {
            sequence: u64,
            role: &'static str,
            text: &'a str,
        }
        #[derive(Serialize)]
        struct Frame<'a> {
            version: u8,
            task: &'a str,
            selected_context: Vec<Fragment<'a>>,
        }
        let text = serde_json::to_string(&Frame {
            version: 1,
            task,
            selected_context: self
                .messages
                .iter()
                .map(|message| Fragment {
                    sequence: message.sequence,
                    role: message.role,
                    text: &message.text,
                })
                .collect(),
        })?;
        if text.len() > MAX_PROMPT {
            return Err(
                io::Error::other("selected context and prompt exceed 4096 encoded bytes").into(),
            );
        }
        Ok(text)
    }
}

pub(crate) struct Plan {
    revision: u64,
    agent: String,
    seqs: Vec<u64>,
}

impl Plan {
    pub(crate) fn parse(args: &[OsString]) -> Result<Self, Failure> {
        let [rev, agent, seqs @ ..] = args else {
            return Err(invalid().into());
        };
        let revision = crate::parse_number(rev)?;
        let agent = agent
            .to_str()
            .filter(|s| ai_ipc::delegation::valid_task_id(s))
            .ok_or_else(invalid)?;
        Ok(Self {
            revision,
            agent: agent.to_owned(),
            seqs: sequences(seqs)?,
        })
    }

    pub(crate) async fn preview(
        self,
        db: &Instance,
        uid: u32,
        catalog: &Path,
        scope: &Scope,
    ) -> Result<String, Failure> {
        let profile = saved_profile(catalog, scope, self.revision, &self.agent)?;
        require_context_read(&profile)?;
        Selected::load(db, uid, scope, self.revision, &self.agent, &self.seqs)
            .await?
            .summary()
    }
}

pub(crate) struct Approved {
    fingerprint: String,
    seqs: Vec<u64>,
}

impl Approved {
    pub(crate) fn parse(args: &[OsString]) -> Result<Option<Self>, Failure> {
        if args.is_empty() {
            return Ok(None);
        }
        let [flag, digest, entries @ ..] = args else {
            return Err(invalid().into());
        };
        let fingerprint = digest
            .to_str()
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or_else(invalid)?;
        if flag != "--with-context" {
            return Err(invalid().into());
        }
        Ok(Some(Self {
            fingerprint: fingerprint.to_owned(),
            seqs: sequences(entries)?,
        }))
    }

    pub(crate) async fn materialize(
        self,
        db: &Instance,
        uid: u32,
        scope: &Scope,
        revision: u64,
        agent: &str,
    ) -> Result<Selected, Failure> {
        let selected = Selected::load(db, uid, scope, revision, agent, &self.seqs).await?;
        if selected.fingerprint != self.fingerprint {
            return Err(io::Error::other(
                "context selection changed or belongs to another profile or chat",
            )
            .into());
        }
        Ok(selected)
    }
}

fn sequences(raw: &[OsString]) -> Result<Vec<u64>, Failure> {
    if !(1..=MAX_MESSAGES).contains(&raw.len()) {
        return Err(invalid().into());
    }
    let entries: Vec<u64> = raw
        .iter()
        .map(crate::parse_number)
        .collect::<Result<_, _>>()?;
    if entries.first().is_none_or(|first| *first == 0) || entries.windows(2).any(|p| p[0] >= p[1]) {
        return Err(invalid().into());
    }
    Ok(entries)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected canonical context fingerprint and 1–4 distinct increasing message sequences",
    )
}
