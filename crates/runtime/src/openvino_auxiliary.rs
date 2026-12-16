//! Opt-in native OpenVINO auxiliary IR adapter, not production admission.
//! A direct-child capture does not prove physical device identity or cleanup.
use crate::accelerator::{Backend, CacheState, CompileCacheKey, Device, Digest, Format, Key};
use crate::accelerator_session::{Fence, Launch, PoolCoordinator};
use crate::artifact_cache::{self, Cache, Expected, Insert, Key as ArtifactKey, Space};
use crate::auxiliary_dispatch::{self, Captured, CompletionReview, Ticket};
use crate::auxiliary_task::{Output, Prepared};
use crate::native_probe::{Control, Helper, err, reviewed_file};
use crate::openvino_probe::{Family, device_family};
use sha2::{Digest as Hash, Sha256};
use std::ffi::OsStr;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::Duration;
use tokio::sync::watch;

const MAX_ELEMENTS: usize = 4096;
const MAX_CAPTURE: usize = 64 * 1024;
const MAX_BLOB: usize = 64 * 1024 * 1024;
const MAX_PACKET: usize = MAX_CAPTURE + MAX_BLOB + 128;
const MAX_XML: u64 = 64 * 1024 * 1024;
const MAX_BIN: u64 = 4 * 1024 * 1024 * 1024;

/// Fixed layout: named i64 inputs, static rank two, already-pooled f32 output.
pub fn adapter_options() -> Digest {
    Sha256::digest(b"rustollama:openvino-aux-ir:static-i64-ids-mask:f32-row-output:v1").into()
}

/// Bind the native helper and exact build, not the SDK libraries or driver.
pub fn runtime_identity(helper: Digest, build: &str) -> Digest {
    let mut hash = Sha256::new();
    hash.update(b"rustollama:openvino-aux-runtime:v1\0");
    hash.update(helper);
    hash.update(build.as_bytes());
    hash.finalize().into()
}

fn hex(digest: Digest) -> String {
    format!("{:x}", sha2::digest::Output::<Sha256>::from(digest))
}

fn path_arg<'a>(path: &'a Path, extension: &str) -> io::Result<&'a str> {
    let raw = path.to_str().ok_or_else(|| err("non-ASCII IR path"))?;
    if raw.len() > 4096
        || !raw.bytes().all(|b| (32..127).contains(&b))
        || path.extension() != Some(OsStr::new(extension))
    {
        return Err(err("invalid reviewed IR path"));
    }
    Ok(raw)
}

pub struct ReviewedModel {
    xml: PathBuf,
    bin: PathBuf,
    xml_digest: Digest,
    bin_digest: Digest,
    digest: Digest,
}

impl ReviewedModel {
    pub fn new(xml: &OsStr, x: &OsStr, bin: &OsStr, b: &OsStr) -> io::Result<Self> {
        let (xml, xml_digest) = reviewed_file(xml, x, 1..=MAX_XML)?;
        let (bin, bin_digest) = reviewed_file(bin, b, 0..=MAX_BIN)?;
        path_arg(&xml, "xml")?;
        path_arg(&bin, "bin")?;
        let mut hash = Sha256::new();
        hash.update(b"rustollama:openvino-ir:v1\0");
        hash.update(xml_digest);
        hash.update(bin_digest);
        Ok(Self {
            xml,
            bin,
            xml_digest,
            bin_digest,
            digest: hash.finalize().into(),
        })
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    fn recheck(&self) -> io::Result<()> {
        // Detect ordinary changes, not malicious swaps during SDK reads.
        for (path, digest, range) in [
            (&self.xml, self.xml_digest, 1..=MAX_XML),
            (&self.bin, self.bin_digest, 0..=MAX_BIN),
        ] {
            let expected = hex(digest);
            let (current, _) = reviewed_file(path.as_os_str(), OsStr::new(&expected), range)?;
            if current.as_path() != path.as_path() {
                return Err(err("reviewed IR path changed"));
            }
        }
        Ok(())
    }
}

fn encode(prepared: &Prepared) -> io::Result<Vec<u8>> {
    let (rows, columns) = prepared.shape();
    let width = prepared.output_width();
    if rows * columns > MAX_ELEMENTS || rows * width > MAX_ELEMENTS {
        return Err(err("auxiliary native tensor limit"));
    }
    let mut bytes = Vec::with_capacity(16 + rows * columns * 5);
    bytes.extend_from_slice(b"OVA1");
    for value in [rows, columns, width] {
        let value = u32::try_from(value).map_err(|_| err("auxiliary dimension limit"))?;
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    for token in prepared.tokens() {
        bytes.extend_from_slice(&token.to_be_bytes());
    }
    bytes.extend_from_slice(prepared.attention_mask());
    Ok(bytes)
}

#[derive(Debug)]
pub struct Run {
    pub output: Output,
    pub capture_sha256: Digest,
    pub raw_output_sha256: Digest,
    pub read_ns: u64,
    pub compile_ns: u64,
    /// Present only on the explicit import path; compile_ns is then zero.
    pub import_ns: Option<u64>,
    pub infer_ns: u64,
}

fn positive(s: &str) -> io::Result<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err("invalid auxiliary capture number"));
    }
    s.parse::<u64>()
        .ok()
        .filter(|&value| value != 0)
        .ok_or_else(|| err("invalid auxiliary capture number"))
}

fn lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn decode(raw: &[u8], prepared: &Prepared, key: Key, device: &str, build: &str) -> io::Result<Run> {
    use std::fmt::Write as _;
    if raw.len() > MAX_CAPTURE {
        return Err(err("auxiliary capture limit"));
    }
    let text = std::str::from_utf8(raw).map_err(|_| err("invalid auxiliary capture"))?;
    if !text.ends_with('\n') {
        return Err(err("truncated auxiliary capture"));
    }
    let mut lines = text.lines();
    let fields: Vec<_> = lines.next().unwrap_or("").split('\t').collect();
    let [
        "OVA1",
        version,
        effective,
        rows,
        width,
        read,
        compile,
        infer,
    ] = fields.as_slice()
    else {
        return Err(err("invalid auxiliary capture header"));
    };
    let mut expected_version = String::with_capacity(build.len() * 2);
    for byte in build.bytes() {
        write!(&mut expected_version, "{byte:02x}").map_err(|_| err("invalid build"))?;
    }
    let (expected_rows, _) = prepared.shape();
    let expected_width = prepared.output_width();
    if *effective != device
        || *version != expected_version
        || positive(rows)? != expected_rows as u64
        || positive(width)? != expected_width as u64
        || expected_rows * expected_width > MAX_ELEMENTS
    {
        return Err(err("auxiliary capture identity or shape mismatch"));
    }
    let values = lines
        .next()
        .ok_or_else(|| err("missing auxiliary values"))?;
    if values.len() != expected_rows * expected_width * 8
        || !lower_hex(values)
        || lines.next() != Some("END")
        || lines.next().is_some()
    {
        return Err(err("invalid auxiliary capture body"));
    }
    let mut output = Vec::with_capacity(expected_rows * expected_width);
    for offset in (0..values.len()).step_by(8) {
        let word = u32::from_str_radix(&values[offset..offset + 8], 16)
            .map_err(|_| err("invalid auxiliary value"))?;
        output.push(f32::from_bits(word));
    }
    let output = prepared
        .finish(key, &output)
        .map_err(|_| err("invalid auxiliary output"))?;
    Ok(Run {
        output,
        capture_sha256: Sha256::digest(raw).into(),
        raw_output_sha256: Sha256::digest(values.as_bytes()).into(),
        read_ns: positive(read)?,
        compile_ns: positive(compile)?,
        import_ns: None,
        infer_ns: positive(infer)?,
    })
}

/// Explicit, already-reviewed lab invocation. The host authenticates the
/// physical identity, acquires a reservation and keeps files immutable.
pub struct Invocation<'a> {
    pub helper: &'a Helper,
    pub model: &'a ReviewedModel,
    pub prepared: &'a Prepared,
    pub key: Key,
    pub device: &'a str,
    pub build: &'a str,
}

/// Explicit cache choice: a warm attempt never recompiles automatically.
pub enum DispatchMode<'a> {
    Fresh,
    ReviewedCache {
        cache: &'a mut Cache,
        compiler: Digest,
        review: CacheReview,
        max_age: u64,
    },
}

#[derive(Debug)]
pub enum DispatchError {
    Deadline,
    Cancelled,
    Gate(auxiliary_dispatch::Error),
    Io(io::Error),
}

#[derive(Debug)]
pub struct DispatchCapture {
    captured: Captured,
    permit: DeliveryPermit,
    pub read_ns: u64,
    pub compile_ns: u64,
    pub import_ns: Option<u64>,
    pub infer_ns: u64,
}

// The gate is independent of the watch receiver, which is dropped when the
// native child returns. A stop and publication race has one linearization
// point: OPEN -> STOPPED or OPEN -> SEALED. Dropping the owner seals the gate.
const OPEN: u8 = 0;
const STOPPED: u8 = 1;
const SEALED: u8 = 2;

#[derive(Debug)]
struct DeliveryPermit(Arc<AtomicU8>);

impl DeliveryPermit {
    fn seal(&self) -> bool {
        self.0
            .compare_exchange(OPEN, SEALED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

impl Drop for DeliveryPermit {
    fn drop(&mut self) {
        self.0.store(SEALED, Ordering::Release);
    }
}

impl DispatchCapture {
    pub fn fence(&self) -> Fence {
        self.captured.fence()
    }

    pub fn capture_sha256(&self) -> Digest {
        self.captured.capture_sha256()
    }

    /// Candidate output for the authorized reviewer, not a finished task.
    pub fn review_output(&self) -> &Output {
        self.captured.review_output()
    }

    /// This is the only delivery path for a coordinated native capture.
    /// The stop handle remains effective after native exit until publication.
    /// A stop that wins the race is recorded before processing the review.
    pub fn publish(
        self,
        pool: &mut PoolCoordinator,
        review: CompletionReview,
        now: u64,
    ) -> Result<Output, auxiliary_dispatch::Error> {
        if !self.permit.seal() {
            // Validate the full active attempt before mutating cancellation.
            pool.cancel_attempt(self.captured.fence(), now)?;
        }
        self.captured.publish(pool, review, now)
    }
}

/// A stop handle cannot affect a different attempt. All clones can request
/// stop, but none can reset the flag. The receiver is consumed by dispatch.
#[derive(Clone)]
pub struct StopHandle {
    fence: Fence,
    sender: watch::Sender<bool>,
    gate: Arc<AtomicU8>,
}

impl StopHandle {
    pub fn fence(&self) -> Fence {
        self.fence
    }

    pub fn request_stop(&self, fence: Fence) -> bool {
        if fence != self.fence {
            return false;
        }
        match self
            .gate
            .compare_exchange(OPEN, STOPPED, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => {
                self.sender.send_replace(true);
                true
            }
            Err(STOPPED) => true,
            Err(_) => false,
        }
    }
}

pub struct AttemptControl {
    launch: Launch,
    receiver: watch::Receiver<bool>,
    permit: DeliveryPermit,
}

pub fn stop_channel(launch: Launch) -> (StopHandle, AttemptControl) {
    let (sender, receiver) = watch::channel(false);
    let gate = Arc::new(AtomicU8::new(OPEN));
    (
        StopHandle {
            fence: launch.fence,
            sender,
            gate: Arc::clone(&gate),
        },
        AttemptControl {
            launch,
            receiver,
            permit: DeliveryPermit(gate),
        },
    )
}

fn dispatch_error(error: io::Error) -> DispatchError {
    match error.kind() {
        io::ErrorKind::Interrupted => DispatchError::Cancelled,
        io::ErrorKind::TimedOut => DispatchError::Deadline,
        _ => DispatchError::Io(error),
    }
}

impl Invocation<'_> {
    /// Backwards-compatible invocation without an external stop handle.
    pub async fn dispatch(
        &self,
        pool: &mut PoolCoordinator,
        launch: Launch,
        now: u64,
        mode: DispatchMode<'_>,
    ) -> Result<DispatchCapture, DispatchError> {
        let (handle, control) = stop_channel(launch);
        let result = self
            .dispatch_controlled(pool, launch, now, mode, control)
            .await;
        drop(handle);
        result
    }

    /// The stop handle is usable from another task while this future owns the
    /// local pool. Stop/deadline is handled inside the helper to reap its
    /// direct child before returning. Physical cleanup still requires review.
    /// Dropping the future is not the supported cancellation path.
    pub async fn dispatch_controlled(
        &self,
        pool: &mut PoolCoordinator,
        launch: Launch,
        now: u64,
        mode: DispatchMode<'_>,
        attempt: AttemptControl,
    ) -> Result<DispatchCapture, DispatchError> {
        self.check().map_err(DispatchError::Io)?;
        if self.key != launch.key || attempt.launch != launch {
            return Err(DispatchError::Gate(auxiliary_dispatch::Error::Binding));
        }
        let seconds = launch
            .deadline
            .checked_sub(now)
            .ok_or(DispatchError::Deadline)?;
        let limit = Duration::from_secs(seconds.min(600));
        let mut control = Control::new(attempt.receiver, limit).map_err(dispatch_error)?;
        let permit = attempt.permit;
        control.check().map_err(dispatch_error)?;
        let ticket =
            Ticket::claim(pool, launch, self.prepared, now).map_err(DispatchError::Gate)?;
        let cache_state = match &mode {
            DispatchMode::Fresh => CacheState::Cold,
            DispatchMode::ReviewedCache { .. } => CacheState::Warm,
        };
        let result = match mode {
            DispatchMode::Fresh => self
                .fresh_packet_controlled(false, Some(&mut control))
                .await
                .and_then(|raw| self.decode(&raw)),
            DispatchMode::ReviewedCache {
                cache,
                compiler,
                review,
                max_age,
            } => {
                self.load_inner(cache, compiler, review, now, max_age, Some(&mut control))
                    .await
            }
        };
        let run = match result.and_then(|run| control.check().map(|_| run)) {
            Ok(run) => run,
            Err(error) => {
                if error.kind() == io::ErrorKind::Interrupted {
                    ticket.cancelled().map_err(DispatchError::Gate)?;
                } else {
                    ticket.fail().map_err(DispatchError::Gate)?;
                }
                return Err(dispatch_error(error));
            }
        };
        if (cache_state == CacheState::Warm) != run.import_ns.is_some() {
            ticket.fail().map_err(DispatchError::Gate)?;
            return Err(DispatchError::Gate(auxiliary_dispatch::Error::Binding));
        }
        let captured = ticket
            .record(run.output, run.capture_sha256, cache_state)
            .map_err(DispatchError::Gate)?;
        Ok(DispatchCapture {
            captured,
            permit,
            read_ns: run.read_ns,
            compile_ns: run.compile_ns,
            import_ns: run.import_ns,
            infer_ns: run.infer_ns,
        })
    }

    fn check(&self) -> io::Result<()> {
        self.prepared
            .check_key(self.key)
            .map_err(|_| err("auxiliary key mismatch"))?;
        let spec = self.prepared.model_spec();
        let family = device_family(self.device).map_err(|_| err("invalid exact device"))?;
        if self.key.backend != Backend::OpenVinoGenAi
            || self.key.format != Format::OpenVinoIr
            || self.key.model != self.model.digest()
            || spec.adapter_options != adapter_options()
            || self.build.is_empty()
            || self.build.len() > 512
            || self.build.chars().any(char::is_control)
            || self.key.runtime != runtime_identity(self.helper.digest(), self.build)
            || !matches!(
                (self.key.device, family),
                (Device::Cpu, Family::Cpu)
                    | (Device::IntelArc, Family::Gpu)
                    | (Device::IntelNpu, Family::Npu)
            )
        {
            return Err(err("auxiliary adapter review mismatch"));
        }
        Ok(())
    }

    fn recheck(&self) -> io::Result<()> {
        self.model.recheck()?;
        let helper_sha = hex(self.helper.digest());
        reviewed_file(
            self.helper.executable().as_os_str(),
            OsStr::new(&helper_sha),
            1..=1024 * 1024 * 1024,
        )?;
        Ok(())
    }

    async fn fresh_packet(&self, export: bool) -> io::Result<Vec<u8>> {
        self.fresh_packet_controlled(export, None).await
    }

    async fn fresh_packet_controlled(
        &self,
        export: bool,
        control: Option<&mut Control>,
    ) -> io::Result<Vec<u8>> {
        self.check()?;
        let input = encode(self.prepared)?;
        self.recheck()?;
        let args = [
            if export { "aux-ir-export" } else { "aux-ir" },
            self.device,
            path_arg(&self.model.xml, "xml")?,
            path_arg(&self.model.bin, "bin")?,
        ];
        let cap = if export { MAX_PACKET } else { MAX_CAPTURE };
        let raw = match control {
            Some(control) => {
                self.helper
                    .capture_controlled(&args, cap, Some(&input), control)
                    .await?
            }
            None => {
                self.helper
                    .capture_with_input(&args, cap, Some(&input))
                    .await?
            }
        };
        self.recheck()?;
        Ok(raw)
    }

    fn decode(&self, raw: &[u8]) -> io::Result<Run> {
        decode(raw, self.prepared, self.key, self.device, self.build)
    }

    pub async fn infer(&self) -> io::Result<Run> {
        self.decode(&self.fresh_packet(false).await?)
    }

    async fn import(&self, blob: &[u8]) -> io::Result<Run> {
        self.import_controlled(blob, None).await
    }

    async fn import_controlled(
        &self,
        blob: &[u8],
        control: Option<&mut Control>,
    ) -> io::Result<Run> {
        self.check()?;
        if blob.is_empty() || blob.len() > MAX_BLOB {
            return Err(err("auxiliary compiled blob limit"));
        }
        let mut input = encode(self.prepared)?;
        input.extend_from_slice(blob);
        self.recheck()?;
        let args = ["aux-ir-import", self.device];
        let raw = match control {
            Some(control) => {
                self.helper
                    .capture_controlled(&args, MAX_CAPTURE, Some(&input), control)
                    .await?
            }
            None => {
                self.helper
                    .capture_with_input(&args, MAX_CAPTURE, Some(&input))
                    .await?
            }
        };
        self.recheck()?;
        let mut run = self.decode(&raw)?;
        run.import_ns = Some(run.compile_ns);
        run.compile_ns = 0;
        Ok(run)
    }

    fn cache_identity(&self, space: Space, compiler: Digest) -> io::Result<(ArtifactKey, Digest)> {
        self.check()?;
        let options = cache_options(self.prepared, self.device);
        let key = self
            .prepared
            .model_spec()
            .cache_key(CompileCacheKey {
                target: self.key,
                compiler,
                options,
            })
            .map_err(|_| err("invalid auxiliary compilation identity"))?;
        let key = ArtifactKey::OpenVino(key);
        let id = artifact_cache::identity(space, key).map_err(io::Error::other)?;
        Ok((key, id))
    }

    /// Export and verify in a separate process before publishing bytes. The
    /// receipt is a local review candidate, not an authenticated attestation.
    /// The caller must enforce memory/cleanup gates for each native invocation.
    pub async fn store(&self, cache: &mut Cache, compiler: Digest, now: u64) -> io::Result<Stored> {
        if now == 0 {
            return Err(err("invalid auxiliary cache clock"));
        }
        let (key, id) = self.cache_identity(cache.space(), compiler)?;
        let packet = self.fresh_packet(true).await?;
        let (capture, blob) = export_packet(&packet)?;
        let fresh = self.decode(capture)?;
        let imported = self.import(blob).await?;
        if fresh.raw_output_sha256 != imported.raw_output_sha256 {
            return Err(err("auxiliary import differs from fresh output"));
        }
        let review = CacheReview {
            id,
            bytes: blob.len() as u64,
            blob_sha256: Sha256::digest(blob).into(),
            workload: self.prepared.workload(),
            output_sha256: fresh.raw_output_sha256,
        };
        let state = cache
            .insert(key, review.expected()?, now, blob, |_| true)
            .map_err(io::Error::other)?;
        Ok(Stored {
            review,
            state,
            fresh,
            imported,
        })
    }

    /// Only the independently reviewed workload/output may reuse this receipt.
    /// Missing, stale, corrupt or incompatible entries never trigger a compile.
    /// The cooperating cache lock remains held through native import.
    pub async fn load(
        &self,
        cache: &mut Cache,
        compiler: Digest,
        review: CacheReview,
        now: u64,
        max_age: u64,
    ) -> io::Result<Run> {
        self.load_inner(cache, compiler, review, now, max_age, None)
            .await
    }

    async fn load_inner(
        &self,
        cache: &mut Cache,
        compiler: Digest,
        review: CacheReview,
        now: u64,
        max_age: u64,
        control: Option<&mut Control>,
    ) -> io::Result<Run> {
        let (key, id) = self.cache_identity(cache.space(), compiler)?;
        if id != review.id || self.prepared.workload() != review.workload {
            return Err(err("auxiliary cache review identity mismatch"));
        }
        let expected = review.expected()?;
        let Some(mut item) = cache
            .lookup(key, expected, now, max_age)
            .map_err(io::Error::other)?
        else {
            return Err(err("reviewed auxiliary cache entry missing"));
        };
        let mut blob = Vec::with_capacity(review.bytes as usize);
        item.read_to_end(&mut blob)?;
        if blob.len() as u64 != review.bytes
            || <Digest>::from(Sha256::digest(&blob)) != review.blob_sha256
        {
            return Err(err("auxiliary cache bytes changed"));
        }
        let imported = self.import_controlled(&blob, control).await;
        drop(item);
        let imported = imported?;
        if imported.raw_output_sha256 != review.output_sha256 {
            return Err(err("auxiliary cached output differs from review"));
        }
        Ok(imported)
    }
}

/// Backwards-compatible fresh-only entry point.
pub async fn infer(
    helper: &Helper,
    model: &ReviewedModel,
    prepared: &Prepared,
    key: Key,
    device: &str,
    build: &str,
) -> io::Result<Run> {
    Invocation {
        helper,
        model,
        prepared,
        key,
        device,
        build,
    }
    .infer()
    .await
}

fn cache_options(prepared: &Prepared, device: &str) -> Digest {
    let (rows, columns) = prepared.shape();
    let mut hash = Sha256::new();
    hash.update(b"rustollama:aux-compiled-options:v1\0");
    hash.update(adapter_options());
    for dimension in [rows, columns, prepared.output_width()] {
        hash.update((dimension as u64).to_be_bytes());
    }
    hash.update(device.as_bytes());
    hash.finalize().into()
}

/// Persist only after the operator has reviewed the exact artifact and result.
/// The receipt is bound to the fixture workload; another workload needs a
/// separate reviewed proof rather than blindly trusting the compiled blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheReview {
    pub id: Digest,
    pub bytes: u64,
    pub blob_sha256: Digest,
    pub workload: Digest,
    pub output_sha256: Digest,
}

impl CacheReview {
    fn expected(self) -> io::Result<Expected> {
        if self.bytes == 0
            || self.bytes > MAX_BLOB as u64
            || [self.id, self.blob_sha256, self.workload, self.output_sha256].contains(&[0; 32])
        {
            return Err(err("invalid auxiliary cache review"));
        }
        let mut hash = Sha256::new();
        hash.update(b"rustollama:aux-cache-review:v1\0");
        hash.update(self.id);
        hash.update(self.workload);
        hash.update(self.output_sha256);
        Ok(Expected {
            bytes: self.bytes,
            sha256: self.blob_sha256,
            provenance: hash.finalize().into(),
        })
    }
}

#[derive(Debug)]
pub struct Stored {
    pub review: CacheReview,
    pub state: Insert,
    pub fresh: Run,
    pub imported: Run,
}

fn export_packet(data: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let end = data
        .iter()
        .take(128)
        .position(|&b| b == b'\n')
        .ok_or_else(|| err("invalid auxiliary export header"))?;
    let header =
        std::str::from_utf8(&data[..end]).map_err(|_| err("invalid auxiliary export header"))?;
    let fields: Vec<_> = header.split('\t').collect();
    let ["OAX1", capture, blob] = fields.as_slice() else {
        return Err(err("invalid auxiliary export header"));
    };
    let capture = positive(capture)?;
    let blob = positive(blob)?;
    let body = &data[end + 1..];
    if capture > MAX_CAPTURE as u64 || blob > MAX_BLOB as u64 || capture + blob != body.len() as u64
    {
        return Err(err("invalid auxiliary export length"));
    }
    Ok(body.split_at(capture as usize))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::accelerator::Task;
    use crate::auxiliary_task::{Decision, ModelSpec, OutputSpec};

    fn fixture() -> (Prepared, Key) {
        let spec = ModelSpec {
            model: [1; 32],
            source: [2; 32],
            conversion: [3; 32],
            precision: [4; 32],
            tokenizer: [5; 32],
            provenance: [6; 32],
            adapter_options: adapter_options(),
            format: Format::OpenVinoIr,
            vocabulary: 100,
            max_tokens: 8,
            pad_token: 0,
            output: OutputSpec::Classification { classes: 2 },
        };
        let key = Key {
            node: 1,
            device_id: [7; 32],
            device: Device::IntelNpu,
            backend: Backend::OpenVinoGenAi,
            format: Format::OpenVinoIr,
            model: spec.model,
            runtime: runtime_identity([8; 32], "v1"),
            driver: [9; 32],
            configuration: spec.configuration().unwrap(),
            task: Task::Classification,
        };
        (Prepared::new(spec, key, &[&[1, 2], &[3]]).unwrap(), key)
    }

    #[test]
    fn stop_handle_is_bound_to_attempt_and_cannot_reset() {
        let (_, key) = fixture();
        let launch = Launch {
            fence: Fence {
                incarnation: 1,
                job: 1,
                attempt: 1,
            },
            key,
            deadline: 100,
            pool: [11; 32],
            peak: 100,
        };
        let (handle, attempt) = stop_channel(launch);
        let wrong = Fence {
            attempt: 2,
            ..launch.fence
        };
        assert!(!handle.request_stop(wrong));
        assert!(!*attempt.receiver.borrow());
        assert!(handle.clone().request_stop(launch.fence));
        assert!(*attempt.receiver.borrow());
        assert!(!handle.request_stop(wrong));
        assert!(*attempt.receiver.borrow());
        drop(attempt);
        assert!(!handle.request_stop(launch.fence));
    }

    #[test]
    fn stop_remains_live_after_receiver_drop_until_delivery_is_sealed() {
        let (_, key) = fixture();
        let launch = Launch {
            fence: Fence {
                incarnation: 2,
                job: 1,
                attempt: 1,
            },
            key,
            deadline: 100,
            pool: [11; 32],
            peak: 100,
        };
        let (handle, attempt) = stop_channel(launch);
        let permit = attempt.permit;
        drop(attempt.receiver);
        assert!(handle.request_stop(launch.fence));
        assert!(!permit.seal());
        drop(permit);
        assert!(!handle.request_stop(launch.fence));

        let (handle, attempt) = stop_channel(launch);
        assert!(attempt.permit.seal());
        assert!(!handle.request_stop(launch.fence));
    }

    #[test]
    fn wire_preserves_tokens_masks_and_dimensions() {
        let (prepared, _) = fixture();
        let data = encode(&prepared).unwrap();
        assert_eq!(&data[..16], b"OVA1\0\0\0\x02\0\0\0\x02\0\0\0\x02");
        assert_eq!(
            &data[16..32],
            &[0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0]
        );
        assert_eq!(&data[32..], &[1, 1, 1, 0]);
    }

    #[test]
    fn exact_output_decodes_and_classifies() {
        let (prepared, key) = fixture();
        let raw = b"OVA1\t7631\tNPU\t2\t2\t1\t2\t3\n3f800000000000000000000040000000\nEND\n";
        let result = decode(raw, &prepared, key, "NPU", "v1").unwrap();
        assert_eq!(result.infer_ns, 3);
        assert_eq!(result.output.decision(), &Decision::Classes(vec![0, 1]));
    }

    #[test]
    fn compiled_packet_requires_exact_lengths_and_nonempty_blob() {
        let (capture, blob) = export_packet(b"OAX1\t3\t2\nabc\0\xff").unwrap();
        assert_eq!(capture, b"abc");
        assert_eq!(blob, b"\0\xff");
        for bad in [
            b"OAX1\t3\t0\nabc".as_slice(),
            b"OAX1\t3\t2\nabc\0".as_slice(),
            b"OAX1\t3\t2\nabc\0\xffz".as_slice(),
            b"OVX1\t3\t2\nabc\0\xff".as_slice(),
        ] {
            assert!(export_packet(bad).is_err());
        }
    }

    #[test]
    fn cache_options_bind_shape_and_exact_alias() {
        let (prepared, key) = fixture();
        let other = Prepared::new(prepared.model_spec(), key, &[&[1], &[2]]).unwrap();
        assert_ne!(
            cache_options(&prepared, "NPU"),
            cache_options(&other, "NPU")
        );
        assert_ne!(
            cache_options(&prepared, "NPU"),
            cache_options(&prepared, "NPU.0")
        );
    }

    #[test]
    fn cache_receipt_binds_workload_and_output() {
        let review = CacheReview {
            id: [1; 32],
            bytes: 42,
            blob_sha256: [2; 32],
            workload: [3; 32],
            output_sha256: [4; 32],
        };
        let expected = review.expected().unwrap();
        let other = CacheReview {
            workload: [5; 32],
            ..review
        };
        assert_ne!(other.expected().unwrap().provenance, expected.provenance);
        let other = CacheReview {
            output_sha256: [5; 32],
            ..review
        };
        assert_ne!(other.expected().unwrap().provenance, expected.provenance);
        let invalid = CacheReview { bytes: 0, ..review };
        assert!(invalid.expected().is_err());
    }

    #[test]
    fn malformed_wrong_device_and_nonfinite_outputs_rejected() {
        let (prepared, key) = fixture();
        let raw = "OVA1\t7631\tNPU\t2\t2\t1\t2\t3\n3f800000000000000000000040000000\nEND\n";
        for bad in [
            raw.replace("NPU", "CPU"),
            raw.replace("7631", "7632"),
            raw.replace("3f800000", "7fc00000"),
            raw.replace("END\n", ""),
            format!("{raw}extra\n"),
        ] {
            assert!(decode(bad.as_bytes(), &prepared, key, "NPU", "v1").is_err());
        }
    }
}
