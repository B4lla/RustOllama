//! One-shot F15 CPU transport over an operator-pinned SSH channel.
//! No inventory, command execution from the wire, retries, or remote claims
//! without an exact completion receipt. The Linux endpoint owns physical reap.
use crate::stop_signals::StopSignals;
use ai_agent_core::delegation::orchestration::catalog::{ModelPin, NodePreference};
use ai_daemon::{
    agent_catalog::{
        profiles::saved_profile,
        remote_history::{self, Dispatch, State},
    },
    inference_worker::{self, Files, Generation, Outcome},
};
use ai_tool_broker::Scope;
use fs2::FileExt;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};
use std::{
    error::Error,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Read, Write},
    net::IpAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
    time::timeout,
};

mod selection;
pub(super) use selection::ProfileAuto;

const VERSION: u8 = 1;
const SEALED_VERSION: u8 = 2;
const REMOTE_COMMAND: &str = "f15-remote-v1";
const FRAME_LIMIT: usize = 64 * 1024;
const PROMPT_LIMIT: usize = 4096;
const HANDSHAKE: Duration = Duration::from_secs(8);
const TOTAL: Duration = Duration::from_secs(50);
const ACTIVE: &str = "active-f15-worker";
const HISTORY_LIMIT: usize = 128;
type Failure = Box<dyn Error>;

#[derive(Debug, PartialEq, Eq, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    version: u8,
    endpoint: String,
    attempt: String,
    executable_sha256: String,
    model_sha256: String,
    prompt_sha256: String,
    tokens: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    require_distinct_host: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepare {
    offer: Offer,
    challenge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installation_proof: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    challenge: String,
    prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opening: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultFrame {
    offer: Offer,
    challenge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installation_proof: Option<String>,
    status: Terminal,
    result_sha256: Option<String>,
    result: Option<WireResult>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Terminal {
    Complete,
    Failed,
    TimedOut,
    Cancelled,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireResult {
    text: String,
    prompt_tokens: u64,
    completion_tokens: u64,
}

impl From<Generation> for WireResult {
    fn from(g: Generation) -> Self {
        Self {
            text: g.text,
            prompt_tokens: g.prompt_tokens,
            completion_tokens: g.completion_tokens,
        }
    }
}

pub(super) async fn run(args: &[OsString]) -> Result<bool, Failure> {
    let [cmd, rest @ ..] = args else {
        return Ok(false);
    };
    if cmd == "f15-remote-serve" {
        let [dir, endpoint, bridge, bridge_hash, gguf, gguf_hash] = rest else {
            return Err(bad(
                "usage: f15-remote-serve STATE ENDPOINT BRIDGE BRIDGE_SHA GGUF GGUF_SHA",
            )
            .into());
        };
        let node = Endpoint {
            dir: Path::new(dir),
            id: hash_arg(endpoint)?,
            bridge: Path::new(bridge),
            bridge_hash: hash_arg(bridge_hash)?,
            model: Path::new(gguf),
            model_hash: hash_arg(gguf_hash)?,
        };
        node.serve().await?;
        return Ok(true);
    }
    if cmd == "f15-remote-run" {
        let [
            host,
            port,
            user,
            known_hosts,
            identity,
            node,
            bridge_hash,
            gguf_hash,
            tokens,
            consent,
        ] = rest
        else {
            return Err(bad("usage: f15-remote-run HOST PORT USER KNOWN_HOSTS IDENTITY ENDPOINT BRIDGE_SHA GGUF_SHA TOKENS --confirm-remote").into());
        };
        let peer = Peer::parse(host, port, user, known_hosts, identity)?;
        if consent != "--confirm-remote" {
            return Err(
                bad("explicit consent is required before sending a prompt off-host").into(),
            );
        }
        let reply = run_job(
            &peer,
            hash_arg(node)?,
            hash_arg(bridge_hash)?,
            hash_arg(gguf_hash)?,
            crate::parse_number(tokens)?,
            false,
        )
        .await?;
        // A terminal result can be reviewed locally. There are no tools,
        // automatic exports, conversation mutations, or provider handoffs.
        write_stdout(&reply)?;
        return Ok(true);
    }
    Ok(false)
}

pub(super) struct ProfileRemote {
    revision: u64,
    agent: String,
    peer: Peer,
    endpoint: String,
    executable: String,
    tokens: u64,
    require_distinct_host: bool,
}

impl ProfileRemote {
    pub fn parse(args: &[OsString]) -> Result<Self, Failure> {
        let [
            rev,
            agent,
            host,
            port,
            user,
            known,
            identity,
            node,
            bridge_hash,
            tokens,
            consent,
            verification @ ..,
        ] = args
        else {
            return Err(bad("usage: run-remote REV AGENT HOST PORT USER KNOWN_HOSTS IDENTITY ENDPOINT BRIDGE_SHA TOKENS --confirm-remote").into());
        };
        if consent != "--confirm-remote" {
            return Err(
                bad("explicit consent is required before sending a prompt off-host").into(),
            );
        }
        let require_distinct_host = match verification {
            [] => false,
            [flag] if flag == "--require-distinct-host" => true,
            _ => return Err(bad("expected optional --require-distinct-host").into()),
        };
        let agent = agent
            .to_str()
            .filter(|s| ai_ipc::delegation::valid_task_id(s))
            .ok_or_else(|| bad("invalid subagent identifier"))?;
        Ok(Self {
            revision: crate::parse_number(rev)?,
            agent: agent.to_owned(),
            peer: Peer::parse(host, port, user, known, identity)?,
            endpoint: hash_arg(node)?.into(),
            executable: hash_arg(bridge_hash)?.into(),
            tokens: crate::parse_number(tokens)?,
            require_distinct_host,
        })
    }

    /// The caller obtained the active chat scope under the instance lease.
    pub async fn run(self, catalog: &Path, scope: &Scope) -> Result<String, Failure> {
        let profile = saved_profile(catalog, scope, self.revision, &self.agent)?;
        if profile.node != NodePreference::Automatic {
            return Err(bad("cannot replace a pinned node with a manual SSH target").into());
        }
        let selected = ModelPin::parse(&profile.local_model)
            .ok_or_else(|| bad("select and verify the profile model before remote execution"))?;
        if !(2..=512).contains(&self.tokens) {
            return Err(bad("expected 2–512 tokens").into());
        }
        let prompt = operator_prompt().await?;
        let offer = Offer {
            version: VERSION,
            endpoint: self.endpoint,
            attempt: random_key()?,
            executable_sha256: self.executable,
            model_sha256: selected.blob_sha256.into(),
            prompt_sha256: digest(prompt.as_bytes()),
            tokens: self.tokens,
            require_distinct_host: self.require_distinct_host,
        };
        eprintln!("F15 remote attempt: {}", offer.attempt);
        let completed = timeout(TOTAL, async {
            PreparedPeer::connect(self.peer.command(), offer)
                .await?
                .launch_profile(
                    catalog, scope, self.revision, &self.agent, prompt, None,
                )
                .await
        })
        .await
        .map_err(|_| bad("remote outcome unknown: timed out; inspect remote-status"))??;
        Ok(serde_json::to_string(&serde_json::json!({
            "profile":self.agent,"revision":self.revision,"remote":completed,
        }))?)
    }
}

async fn run_job(
    peer: &Peer,
    endpoint: &str,
    executable: &str,
    weights: &str,
    tokens: u64,
    require_distinct_host: bool,
) -> Result<ResultFrame, Failure> {
    if !(2..=512).contains(&tokens) {
        return Err(bad("expected 2–512 tokens").into());
    }
    let prompt = operator_prompt().await?;
    let offer = Offer {
        version: VERSION,
        endpoint: endpoint.into(),
        attempt: random_key()?,
        executable_sha256: executable.into(),
        model_sha256: weights.into(),
        prompt_sha256: digest(prompt.as_bytes()),
        tokens,
        require_distinct_host,
    };
    eprintln!("F15 remote attempt: {}", offer.attempt);
    timeout(TOTAL, exchange(peer.command(), offer, prompt))
        .await
        .map_err(|_| bad("remote outcome unknown: timed out; no retry or fallback"))?
}

async fn operator_prompt() -> Result<String, Failure> {
    let mut operator = input_lines(1, PROMPT_LIMIT)?;
    let prompt = read_input(&mut operator).await?;
    if !valid_prompt(&prompt) {
        return Err(bad("prompt must be nonempty UTF-8 without NUL").into());
    }
    Ok(prompt)
}

fn sealed_prompt(attempt: &str, opening: &str, prompt: &str) -> String {
    let mut sha = Sha256::new();
    sha.update(b"rustollama/f15/remote-sealed-prompt/v2\0");
    // Attempt and opening are validated fixed-width lowercase hex strings.
    sha.update(attempt.as_bytes());
    sha.update(opening.as_bytes());
    sha.update(prompt.as_bytes());
    format!("{:x}", sha.finalize())
}

struct Endpoint<'a> {
    dir: &'a Path,
    id: &'a str,
    bridge: &'a Path,
    bridge_hash: &'a str,
    model: &'a Path,
    model_hash: &'a str,
}

impl Endpoint<'_> {
    async fn serve(self) -> Result<(), Failure> {
        if std::env::var_os("SSH_ORIGINAL_COMMAND").is_some_and(|s| s != REMOTE_COMMAND) {
            return Err(bad("unexpected SSH operation").into());
        }
        let mut input = input_lines(2, FRAME_LIMIT)?;
        let offer: Offer = serde_json::from_str(&read_input(&mut input).await?)?;
        if !offer.valid()
            || offer.endpoint != self.id
            || offer.executable_sha256 != self.bridge_hash
            || offer.model_sha256 != self.model_hash
        {
            return Err(bad("remote endpoint or pinned assets do not match").into());
        }
        let installation_proof = if offer.require_distinct_host {
            let channel = std::env::var("SSH_CONNECTION").map_err(|_| {
                bad("distinct-host proof requires an authenticated SSH network session")
            })?;
            if !non_loopback_ssh(&channel) {
                return Err(bad("distinct-host proof requires non-loopback SSH addresses").into());
            }
            Some(local_installation_proof(&offer.attempt)?)
        } else {
            None
        };
        let slot = Slot::lock(self.dir)?;
        slot.check_available(&offer.attempt)?;
        crate::local_subagent::check_memory(fs::symlink_metadata(self.model)?.len())?;
        let files = Files::verify(
            self.bridge,
            decode_hash(self.bridge_hash)?,
            self.model,
            decode_hash(self.model_hash)?,
        )
        .map_err(debug)?;
        let challenge = random_key()?;
        let mut stop = StopSignals::register()?;
        write_stdout(&Prepare {
            offer: offer.clone(),
            challenge: challenge.clone(),
            installation_proof: installation_proof.clone(),
        })?;
        let request: Launch = tokio::select! {
            biased;
            _ = stop.wait() => return Err(bad("remote launch cancelled before admission").into()),
            line = read_input(&mut input) => serde_json::from_str(&line?)?,
        };
        if request.challenge != challenge
            || !valid_prompt(&request.prompt)
            || !offer.matches_prompt(&request)
        {
            return Err(bad("remote request does not match the prepared prompt").into());
        }
        slot.begin(&offer.attempt)?;
        let result =
            inference_worker::endpoint_once(&files, &request.prompt, offer.tokens, stop.wait())
                .await
                .map_err(debug)?;
        // No release or result is produced if the engine could not reap.
        slot.close()?;
        let (status, result) = match result {
            Outcome::AwaitingReview(g) => (Terminal::Complete, Some(WireResult::from(g))),
            Outcome::Failed => (Terminal::Failed, None),
            Outcome::TimedOut => (Terminal::TimedOut, None),
            Outcome::Cancelled => (Terminal::Cancelled, None),
        };
        let result_sha256 = result
            .as_ref()
            .map(|g| serde_json::to_vec(g).map(|p| digest(&p)))
            .transpose()?;
        write_stdout(&ResultFrame {
            offer,
            challenge,
            installation_proof,
            status,
            result_sha256,
            result,
        })
    }
}

struct Slot {
    dir: PathBuf,
    _lease: File,
}

impl Slot {
    fn lock(dir: &Path) -> Result<Self, Failure> {
        let dir = ai_ipc::linux::checked_directory(dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(dir.join("remote-f15.lock"))?;
        let meta = lock.metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
        {
            return Err(bad("remote lock must be a private regular file").into());
        }
        FileExt::try_lock_exclusive(&lock)?;
        Ok(Self { dir, _lease: lock })
    }

    fn check_available(&self, attempt: &str) -> io::Result<()> {
        for path in [
            self.dir.join(ACTIVE),
            self.dir.join(format!("receipt-{attempt}")),
        ] {
            match path.symlink_metadata() {
                Ok(_) => return Err(bad("remote slot unresolved or attempt already used")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        if fs::read_dir(&self.dir)?.take(HISTORY_LIMIT + 1).count() >= HISTORY_LIMIT {
            return Err(bad("remote receipt directory limit reached"));
        }
        Ok(())
    }

    fn begin(&self, attempt: &str) -> io::Result<()> {
        // A new attempt is written only once. An active marker survives
        // supervisor loss and keeps capacity blocked across invocations.
        let durable = |name: &str| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.dir.join(name))?;
            file.write_all(attempt.as_bytes())?;
            file.sync_all()?;
            File::open(&self.dir)?.sync_all()
        };
        durable(&format!("receipt-{attempt}"))?;
        durable(ACTIVE)
    }

    fn close(&self) -> io::Result<()> {
        fs::remove_file(self.dir.join(ACTIVE))?;
        File::open(&self.dir)?.sync_all()
    }
}

struct Peer {
    host: String,
    port: u16,
    user: String,
    known: PathBuf,
    identity: PathBuf,
}

impl Peer {
    fn parse(
        host: &OsStr,
        port: &OsStr,
        user: &OsStr,
        known: &OsStr,
        identity: &OsStr,
    ) -> Result<Self, Failure> {
        let host = atom(host, |b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))?;
        let user = atom(user, |b| b.is_ascii_alphanumeric() || b"-_".contains(&b))?;
        let port: u16 = port
            .to_str()
            .ok_or_else(|| bad("invalid SSH port"))?
            .parse()?;
        if port == 0 {
            return Err(bad("invalid SSH port").into());
        }
        let path = |value: &OsStr| -> Result<PathBuf, Failure> {
            let s = atom(value, |b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))?;
            let p = PathBuf::from(s);
            if !p.is_absolute() || !fs::symlink_metadata(&p)?.is_file() {
                return Err(bad(
                    "SSH known-hosts and identity paths must be explicit regular files",
                )
                .into());
            }
            Ok(p)
        };
        Ok(Self {
            host: host.into(),
            port,
            user: user.into(),
            known: path(known)?,
            identity: path(identity)?,
        })
    }

    fn command(&self) -> Command {
        let mut c = Command::new("/usr/bin/ssh");
        c.env_clear()
            .args([
                "-F",
                "/dev/null",
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oGlobalKnownHostsFile=/dev/null",
                "-oUpdateHostKeys=no",
                "-oVerifyHostKeyDNS=no",
                "-oIdentitiesOnly=yes",
                "-oIdentityAgent=none",
                "-oForwardAgent=no",
                "-oForwardX11=no",
                "-oClearAllForwardings=yes",
                "-oPermitLocalCommand=no",
                "-oRequestTTY=no",
                "-oConnectTimeout=5",
                "-oConnectionAttempts=1",
                "-oControlPath=none",
                "-oPasswordAuthentication=no",
                "-oKbdInteractiveAuthentication=no",
                "-oHostbasedAuthentication=no",
            ])
            .arg(format!("-oUserKnownHostsFile={}", self.known.display()))
            .arg("-p")
            .arg(self.port.to_string())
            .arg("-i")
            .arg(&self.identity)
            .arg("-l")
            .arg(&self.user)
            .arg("--")
            .arg(&self.host)
            .arg(REMOTE_COMMAND);
        c
    }
}

async fn exchange(command: Command, offer: Offer, prompt: String) -> Result<ResultFrame, Failure> {
    PreparedPeer::connect(command, offer)
        .await?
        .launch(prompt, None)
        .await
}

/// Kept on the original authenticated SSH session so preparation is a
/// held lease, not a discovery hint that goes stale on reconnect.
struct PreparedPeer {
    child: tokio::process::Child,
    input: tokio::process::ChildStdin,
    output: BufReader<tokio::process::ChildStdout>,
    offer: Offer,
    challenge: String,
    installation_proof: Option<String>,
}

impl PreparedPeer {
    async fn connect(mut command: Command, offer: Offer) -> Result<Self, Failure> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child.stdin.take().ok_or_else(|| bad("missing SSH input"))?;
        let mut output = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| bad("missing SSH output"))?,
        );
        send_line(&mut input, &offer).await?;
        let prepared: Prepare = timeout(HANDSHAKE, read_line(&mut output)).await??;
        if prepared.offer != offer || !valid_hash(&prepared.challenge) {
            return Err(bad("remote preparation does not match; no prompt sent").into());
        }
        let local = offer
            .require_distinct_host
            .then(|| local_installation_proof(&offer.attempt))
            .transpose()?;
        if !valid_peer_installation(local.as_deref(), prepared.installation_proof.as_deref()) {
            return Err(bad(
                "remote installation could not be verified as distinct; no prompt sent",
            )
            .into());
        }
        Ok(Self {
            child,
            input,
            output,
            offer,
            challenge: prepared.challenge,
            installation_proof: prepared.installation_proof,
        })
    }

    async fn launch_profile(
        self,
        catalog: &Path,
        scope: &Scope,
        revision: u64,
        agent: &str,
        prompt: String,
        opening: Option<String>,
    ) -> Result<ResultFrame, Failure> {
        let dispatch = Dispatch {
            attempt: self.offer.attempt.clone(),
            endpoint: self.offer.endpoint.clone(),
            agent: agent.into(),
            revision,
            model_sha256: self.offer.model_sha256.clone(),
            token_budget: self.offer.tokens,
        };
        remote_history::begin(catalog, scope, &dispatch)?;
        let reply = self.launch(prompt, opening).await?;
        let state = match (reply.status, reply.result.as_ref()) {
            (Terminal::Complete, Some(result)) => State::Complete {
                prompt_tokens: result.prompt_tokens,
                completion_tokens: result.completion_tokens,
            },
            (Terminal::Failed, None) => State::Failed,
            (Terminal::TimedOut, None) => State::TimedOut,
            (Terminal::Cancelled, None) => State::Cancelled,
            _ => return Err(bad("unexpected terminal SSH receipt").into()),
        };
        remote_history::finish(catalog, scope, &dispatch, state)?;
        Ok(reply)
    }

    async fn launch(self, prompt: String, opening: Option<String>) -> Result<ResultFrame, Failure> {
        let Self {
            mut child,
            mut input,
            mut output,
            offer,
            challenge,
            installation_proof,
        } = self;
        let launch = Launch {
            challenge: challenge.clone(),
            prompt,
            opening,
        };
        if !offer.matches_prompt(&launch) {
            return Err(bad("local prompt did not match the prepared commitment").into());
        }
        send_line(&mut input, &launch)
            .await
            .map_err(|_| bad("remote outcome unknown: launch frame not confirmed"))?;
        drop(input);
        let reply: ResultFrame = read_line(&mut output)
            .await
            .map_err(|_| bad("remote outcome unknown: no verified completion"))?;
        let mut tail = [0_u8; 1];
        if output.read(&mut tail).await? != 0
            || !child.wait().await?.success()
            || !reply.matches(&offer, &challenge, installation_proof.as_deref())
        {
            return Err(bad("remote outcome unknown: invalid completion or SSH exit").into());
        }
        Ok(reply)
    }
}

impl Offer {
    fn valid(&self) -> bool {
        matches!(self.version, VERSION | SEALED_VERSION)
            && (2..=512).contains(&self.tokens)
            && [
                &self.endpoint,
                &self.attempt,
                &self.executable_sha256,
                &self.model_sha256,
                &self.prompt_sha256,
            ]
            .iter()
            .all(|value| valid_hash(value))
    }
    fn matches_prompt(&self, request: &Launch) -> bool {
        match (self.version, request.opening.as_deref()) {
            (VERSION, None) => self.prompt_sha256 == digest(request.prompt.as_bytes()),
            (SEALED_VERSION, Some(opening)) if valid_hash(opening) => {
                self.prompt_sha256 == sealed_prompt(&self.attempt, opening, &request.prompt)
            }
            _ => false,
        }
    }
}

impl ResultFrame {
    fn matches(&self, offer: &Offer, challenge: &str, proof: Option<&str>) -> bool {
        if &self.offer != offer
            || self.challenge != challenge
            || self.installation_proof.as_deref() != proof
            || offer.require_distinct_host != proof.is_some()
        {
            return false;
        }
        match (&self.status, &self.result_sha256, &self.result) {
            (Terminal::Complete, Some(hash), Some(g)) => {
                !g.text.is_empty()
                    && g.text.len() <= 8192
                    && g.prompt_tokens > 0
                    && g.completion_tokens > 0
                    && g.prompt_tokens
                        .checked_add(g.completion_tokens)
                        .is_some_and(|n| n <= offer.tokens)
                    && serde_json::to_vec(g).is_ok_and(|bytes| *hash == digest(&bytes))
            }
            (Terminal::Complete, _, _) => false,
            (_, None, None) => true,
            _ => false,
        }
    }
}

async fn send_line(
    output: &mut tokio::process::ChildStdin,
    value: &impl Serialize,
) -> Result<(), Failure> {
    let data = frame(value)?;
    output.write_all(&data).await?;
    output.flush().await?;
    Ok(())
}

async fn read_line<T: DeserializeOwned>(
    input: &mut BufReader<tokio::process::ChildStdout>,
) -> Result<T, Failure> {
    let mut line = Vec::new();
    input
        .take((FRAME_LIMIT + 1) as u64)
        .read_until(b'\n', &mut line)
        .await?;
    if line.len() > FRAME_LIMIT || line.last() != Some(&b'\n') {
        return Err(bad("invalid bounded SSH frame").into());
    }
    Ok(serde_json::from_slice(&line)?)
}

fn frame(value: &impl Serialize) -> Result<Vec<u8>, Failure> {
    let mut data = serde_json::to_vec(value)?;
    data.push(b'\n');
    if data.len() > FRAME_LIMIT {
        return Err(bad("oversized SSH frame").into());
    }
    Ok(data)
}

fn write_stdout(value: &impl Serialize) -> Result<(), Failure> {
    let data = frame(value)?;
    let mut out = io::stdout().lock();
    out.write_all(&data)?;
    out.flush()?;
    Ok(())
}

fn input_lines(count: usize, limit: usize) -> io::Result<mpsc::Receiver<io::Result<String>>> {
    let (tx, rx) = mpsc::channel(1);
    std::thread::Builder::new()
        .name("f15-remote-input".into())
        .spawn(move || {
            let mut stream = io::stdin().lock();
            for _ in 0..count {
                let mut data = Vec::new();
                let line = (&mut stream)
                    .take((limit + 1) as u64)
                    .read_until(b'\n', &mut data)
                    .and_then(|_| {
                        if data.pop() != Some(b'\n') || data.len() > limit {
                            return Err(bad("expected bounded newline-terminated input"));
                        }
                        String::from_utf8(data).map_err(|_| bad("input must be UTF-8"))
                    });
                let failed = line.is_err();
                if tx.blocking_send(line).is_err() || failed {
                    break;
                }
            }
        })?;
    Ok(rx)
}

async fn read_input(input: &mut mpsc::Receiver<io::Result<String>>) -> Result<String, Failure> {
    Ok(timeout(HANDSHAKE, input.recv())
        .await?
        .ok_or_else(|| bad("no bounded input"))??)
}

fn atom(value: &OsStr, character: impl Fn(u8) -> bool) -> Result<&str, Failure> {
    Ok(value
        .to_str()
        .filter(|s| {
            !s.is_empty() && s.len() <= 512 && !s.starts_with('-') && s.bytes().all(character)
        })
        .ok_or_else(|| bad("invalid SSH argument"))?)
}

fn is_false(value: &bool) -> bool {
    !value
}

fn valid_peer_installation(local: Option<&str>, remote: Option<&str>) -> bool {
    match (local, remote) {
        (None, None) => true,
        (Some(local), Some(remote)) => valid_hash(remote) && local != remote,
        _ => false,
    }
}

fn local_installation_proof(attempt: &str) -> io::Result<String> {
    let mut machine = String::new();
    File::open("/etc/machine-id")?
        .take(64)
        .read_to_string(&mut machine)?;
    installation_proof(attempt, machine.trim_end())
        .ok_or_else(|| bad("stable Linux installation identity unavailable"))
}

fn installation_proof(attempt: &str, machine: &str) -> Option<String> {
    if !valid_hash(attempt)
        || machine.len() != 32
        || machine.bytes().all(|b| b == b'0')
        || !machine
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut sha = Sha256::new();
    sha.update(b"rustollama/f15/distinct-linux-installation/v1\0");
    sha.update(attempt.as_bytes());
    sha.update(machine.as_bytes());
    Some(format!("{:x}", sha.finalize()))
}

fn non_loopback_ssh(connection: &str) -> bool {
    let mut fields = connection.split_whitespace();
    let (Some(client), Some(client_port), Some(server), Some(server_port), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return false;
    };
    let (Ok(client), Ok(server)) = (client.parse::<IpAddr>(), server.parse::<IpAddr>()) else {
        return false;
    };
    let usable = |ip: IpAddr| !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast();
    let client = client.to_canonical();
    let server = server.to_canonical();
    usable(client)
        && usable(server)
        && client != server
        && [client_port, server_port]
            .iter()
            .all(|s| s.parse::<u16>().is_ok_and(|p| p > 0))
}

fn valid_prompt(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= PROMPT_LIMIT && !text.contains('\0')
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hash_arg(value: &OsStr) -> Result<&str, Failure> {
    Ok(value
        .to_str()
        .filter(|v| valid_hash(v))
        .ok_or_else(|| bad("expected lower-case SHA-256"))?)
}

fn decode_hash(value: &str) -> Result<[u8; 32], Failure> {
    if !valid_hash(value) {
        return Err(bad("invalid SHA-256").into());
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16)?;
    }
    Ok(digest)
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn random_key() -> io::Result<String> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(debug)?;
    Ok(digest(&key))
}

fn bad(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn debug(err: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("{err:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fixture(name: &str) -> io::Result<PathBuf> {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| bad("missing F15 fixture"))
    }

    fn private() -> io::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        Ok(dir)
    }

    #[tokio::test]
    #[ignore = "requires Linux bridge, daemon and synthetic GGUF; see F15 ADR"]
    async fn framed_remote_endpoint_runs_real_bridge_and_refuses_replay_or_unresolved_slot()
    -> Result<(), Failure> {
        let dir = private()?;
        let binary = fixture("RUSTOLLAMA_F15_DAEMON")?;
        let bridge = fixture("RUSTOLLAMA_F15_LLAMA_BRIDGE")?;
        let gguf = fixture("RUSTOLLAMA_F15_GGUF")?;
        let bridge_hash = digest(&fs::read(&bridge)?);
        let gguf_hash = digest(&fs::read(&gguf)?);
        let endpoint = random_key()?;
        let command = || {
            let mut c = Command::new(&binary);
            c.env_clear()
                .arg("f15-remote-serve")
                .arg(dir.path())
                .arg(&endpoint)
                .arg(&bridge)
                .arg(&bridge_hash)
                .arg(&gguf)
                .arg(&gguf_hash);
            c
        };
        let prompt = "hello";
        let offer = Offer {
            version: VERSION,
            endpoint: endpoint.clone(),
            attempt: random_key()?,
            executable_sha256: bridge_hash.clone(),
            model_sha256: gguf_hash.clone(),
            prompt_sha256: digest(prompt.as_bytes()),
            tokens: 8,
            require_distinct_host: false,
        };
        let mut wrong_peer = offer.clone();
        wrong_peer.endpoint = random_key()?;
        assert!(
            timeout(TOTAL, exchange(command(), wrong_peer, prompt.into()))
                .await?
                .is_err()
        );
        assert!(!dir.path().join(ACTIVE).exists());
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);

        let rejected = timeout(TOTAL, exchange(command(), offer.clone(), "other".into())).await?;
        assert!(rejected.is_err());
        assert!(!dir.path().join(ACTIVE).exists());
        assert!(
            !dir.path()
                .join(format!("receipt-{}", offer.attempt))
                .exists()
        );

        let reply = timeout(TOTAL, exchange(command(), offer.clone(), prompt.into())).await??;
        assert!(reply.status == Terminal::Complete);
        let g = reply
            .result
            .as_ref()
            .ok_or_else(|| bad("missing verified result"))?;
        assert_eq!(
            (g.prompt_tokens, g.completion_tokens, g.text.as_str()),
            (5, 3, "aaa")
        );
        assert!(!dir.path().join(ACTIVE).exists());
        let used = dir.path().join(format!("receipt-{}", offer.attempt));
        assert_eq!(fs::read_to_string(&used)?, offer.attempt);
        assert!(
            timeout(TOTAL, exchange(command(), offer.clone(), prompt.into()))
                .await?
                .is_err()
        );
        let mut fresh = offer;
        fresh.attempt = random_key()?;
        fs::write(dir.path().join(ACTIVE), b"unresolved-previous-attempt")?;
        assert!(
            timeout(TOTAL, exchange(command(), fresh.clone(), prompt.into()))
                .await?
                .is_err()
        );
        assert!(
            !dir.path()
                .join(format!("receipt-{}", fresh.attempt))
                .exists()
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(ACTIVE))?,
            "unresolved-previous-attempt"
        );
        Ok(())
    }

    #[test]
    fn ssh_command_never_uses_user_config_or_allows_forwarding() -> Result<(), Failure> {
        let dir = private()?;
        let known = dir.path().join("hosts");
        let key = dir.path().join("identity");
        fs::write(&known, [])?;
        fs::write(&key, [])?;
        let peer = Peer::parse(
            "127.0.0.1".as_ref(),
            "22482".as_ref(),
            "worker".as_ref(),
            known.as_os_str(),
            key.as_os_str(),
        )?;
        let command = peer.command();
        let args = command.as_std().get_args().collect::<Vec<_>>();
        assert_eq!(command.as_std().get_program(), OsStr::new("/usr/bin/ssh"));
        assert_eq!(&args[..2], ["-F", "/dev/null"]);
        for flag in [
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            "-oBatchMode=yes",
            "-oRequestTTY=no",
        ] {
            assert!(args.contains(&OsStr::new(flag)));
        }
        assert_eq!(&args[args.len() - 3..], ["--", "127.0.0.1", REMOTE_COMMAND]);
        assert!(
            Peer::parse(
                "-oProxyCommand=anything".as_ref(),
                "22".as_ref(),
                "worker".as_ref(),
                known.as_os_str(),
                key.as_os_str()
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn terminal_payload_must_bind_offer_nonce_and_budget() -> Result<(), Failure> {
        let offer = Offer {
            version: VERSION,
            endpoint: random_key()?,
            attempt: random_key()?,
            executable_sha256: random_key()?,
            model_sha256: random_key()?,
            prompt_sha256: random_key()?,
            tokens: 8,
            require_distinct_host: false,
        };
        let nonce = random_key()?;
        let good = WireResult {
            text: "ok".into(),
            prompt_tokens: 5,
            completion_tokens: 3,
        };
        let mut terminal = ResultFrame {
            offer: offer.clone(),
            challenge: nonce.clone(),
            installation_proof: None,
            status: Terminal::Complete,
            result_sha256: Some(digest(&serde_json::to_vec(&good)?)),
            result: Some(good),
        };
        assert!(terminal.matches(&offer, &nonce, None));
        assert!(!terminal.matches(&offer, &random_key()?, None));
        let proof = random_key()?;
        assert!(!terminal.matches(&offer, &nonce, Some(&proof)));
        terminal.installation_proof = Some(proof.clone());
        let mut guarded = offer.clone();
        guarded.require_distinct_host = true;
        terminal.offer = guarded.clone();
        assert!(!terminal.matches(&guarded, &nonce, Some(&random_key()?)));
        assert!(terminal.matches(&guarded, &nonce, Some(&proof)));
        terminal.installation_proof = None;
        terminal.offer = offer.clone();
        terminal.status = Terminal::Failed;
        assert!(!terminal.matches(&offer, &nonce, None));
        terminal.status = Terminal::Complete;
        let over = WireResult {
            text: "ok".into(),
            prompt_tokens: 5,
            completion_tokens: 4,
        };
        terminal.result_sha256 = Some(digest(&serde_json::to_vec(&over)?));
        terminal.result = Some(over);
        assert!(!terminal.matches(&offer, &nonce, None));
        Ok(())
    }
    #[test]
    fn sealed_offer_requires_exact_opening_and_does_not_send_plain_prompt_hash()
    -> Result<(), Failure> {
        let prompt = "hello";
        let attempt = random_key()?;
        let opening = random_key()?;
        let offer = Offer {
            version: SEALED_VERSION,
            endpoint: random_key()?,
            prompt_sha256: sealed_prompt(&attempt, &opening, prompt),
            attempt,
            executable_sha256: random_key()?,
            model_sha256: random_key()?,
            tokens: 8,
            require_distinct_host: false,
        };
        assert_ne!(offer.prompt_sha256, digest(prompt.as_bytes()));
        let mut launch = Launch {
            challenge: random_key()?,
            prompt: prompt.into(),
            opening: Some(opening.clone()),
        };
        assert!(offer.matches_prompt(&launch));
        launch.prompt = "other".into();
        assert!(!offer.matches_prompt(&launch));
        launch.prompt = prompt.into();
        launch.opening = None;
        assert!(!offer.matches_prompt(&launch));
        launch.opening = Some(random_key()?);
        assert!(!offer.matches_prompt(&launch));
        launch.opening = Some(opening);
        let mut other = offer;
        other.attempt = random_key()?;
        assert!(!other.matches_prompt(&launch));
        Ok(())
    }
    #[test]
    fn host_proof_is_attempt_scoped_and_rejects_same_installation_or_loopback()
    -> Result<(), Failure> {
        let attempt = "a".repeat(64);
        let local = installation_proof(&attempt, &"1".repeat(32))
            .ok_or_else(|| bad("missing fixture proof"))?;
        let remote = installation_proof(&attempt, &"2".repeat(32))
            .ok_or_else(|| bad("missing fixture proof"))?;
        assert_ne!(local, remote);
        assert_ne!(
            Some(local.clone()),
            installation_proof(&"b".repeat(64), &"1".repeat(32))
        );
        assert!(installation_proof(&attempt, &"0".repeat(32)).is_none());
        assert!(!valid_peer_installation(Some(&local), Some(&local)));
        assert!(!valid_peer_installation(Some(&local), None));
        assert!(!valid_peer_installation(None, Some(&remote)));
        assert!(valid_peer_installation(Some(&local), Some(&remote)));
        assert!(non_loopback_ssh("192.0.2.8 42800 192.0.2.9 22"));
        assert!(!non_loopback_ssh("192.0.2.8 42800 192.0.2.8 22"));
        assert!(!non_loopback_ssh("::ffff:127.0.0.1 42800 192.0.2.9 22"));
        assert!(!non_loopback_ssh("::1 42800 2001:db8::1 22"));
        assert!(!non_loopback_ssh("192.0.2.8 broken 192.0.2.9 22"));
        Ok(())
    }
}
