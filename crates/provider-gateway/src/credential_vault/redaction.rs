//! Bounded, local-only diagnostic redaction for a known borrowed secret.
//! No arbitrary free-form output is approved for remote publication.
//! Unknown secrets and arbitrary transformations cannot be reliably detected.
//! Default policy discards all output. No automatic logging or serialization.
use std::fmt;

const MAX_CAPTURE: usize = 256 * 1024;
const MIN_SECRET: usize = 4;
const MARKER: &[u8] = b"[REDACTED]";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Policy {
    #[default]
    Suppress,
    /// Explicit trusted local host policy only. Not a permission to publish
    /// diagnostics to models, workers, telemetry, history or exports.
    LocalKnownSecret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Suppressed,
    LocalRedacted,
    Overflow,
    Unsupported,
}

/// Sanitized diagnostics are deliberately not Serialize or Clone. The host
/// must keep these in a local private diagnostic surface only.
pub struct LocalDiagnostic {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}
impl LocalDiagnostic {
    pub fn stdout(&self) -> &str {
        // Constructed only from verified UTF-8 bytes.
        std::str::from_utf8(&self.stdout).unwrap_or("")
    }
    pub fn stderr(&self) -> &str {
        std::str::from_utf8(&self.stderr).unwrap_or("")
    }
}
impl Drop for LocalDiagnostic {
    fn drop(&mut self) {
        clear(&mut self.stdout);
        clear(&mut self.stderr);
    }
}
impl fmt::Debug for LocalDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalDiagnostic([PRIVATE])")
    }
}

pub struct Result {
    status: Status,
    local: Option<LocalDiagnostic>,
}
impl Result {
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn local_diagnostic(&self) -> Option<&LocalDiagnostic> {
        self.local.as_ref()
    }
    fn suppressed(status: Status) -> Self {
        Self {
            status,
            local: None,
        }
    }
}
impl fmt::Debug for Result {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedactionResult")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

fn clear(bytes: &mut Vec<u8>) {
    bytes.fill(0);
    std::hint::black_box(&mut *bytes);
    bytes.clear();
}

/// Raw bytes are held only for a bounded diagnostic operation. Separate
/// channel buffers preserve matches across arbitrary chunk boundaries.
/// Overflow discards both streams, never returns a truncated raw prefix.
pub struct Capture {
    policy: Policy,
    limit: usize,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    overflow: bool,
}
impl Capture {
    pub(crate) fn new(policy: Policy, result_limit: u64) -> Self {
        let limit = usize::try_from(result_limit)
            .unwrap_or(MAX_CAPTURE)
            .min(MAX_CAPTURE);
        Self {
            policy,
            limit,
            stdout: Vec::new(),
            stderr: Vec::new(),
            overflow: false,
        }
    }
    pub fn push_stdout(&mut self, bytes: &[u8]) {
        self.push(bytes, true);
    }
    pub fn push_stderr(&mut self, bytes: &[u8]) {
        self.push(bytes, false);
    }
    fn push(&mut self, bytes: &[u8], stdout: bool) {
        if self.policy == Policy::Suppress || self.overflow {
            return;
        }
        if bytes.len()
            > self
                .limit
                .saturating_sub(self.stdout.len())
                .saturating_sub(self.stderr.len())
        {
            self.overflow = true;
            clear(&mut self.stdout);
            clear(&mut self.stderr);
            return;
        }
        if stdout {
            self.stdout.extend_from_slice(bytes);
        } else {
            self.stderr.extend_from_slice(bytes);
        }
    }
    pub(crate) fn finish(self, secret: &[u8]) -> Result {
        if self.policy == Policy::Suppress {
            return Result::suppressed(Status::Suppressed);
        }
        if self.overflow {
            return Result::suppressed(Status::Overflow);
        }
        if secret.len() < MIN_SECRET || secret.len() > super::MAX_SECRET {
            return Result::suppressed(Status::Unsupported);
        }
        let patterns = Patterns::new(secret);
        let mut stdout = match redact(&self.stdout, &patterns, self.limit) {
            Ok(value) => value,
            Err(status) => return Result::suppressed(status),
        };
        let mut stderr = match redact(
            &self.stderr,
            &patterns,
            self.limit.saturating_sub(stdout.len()),
        ) {
            Ok(value) => value,
            Err(status) => {
                clear(&mut stdout);
                return Result::suppressed(status);
            }
        };
        // A secret split across the two streams cannot be safely represented
        // as a pair when their boundary itself completes a known pattern.
        // Check both possible concatenation orders without exporting them.
        if boundary_match(&stdout, &stderr, &patterns)
            || boundary_match(&stderr, &stdout, &patterns)
        {
            clear(&mut stdout);
            clear(&mut stderr);
            return Result::suppressed(Status::Unsupported);
        }
        Result {
            status: Status::LocalRedacted,
            local: Some(LocalDiagnostic { stdout, stderr }),
        }
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        clear(&mut self.stdout);
        clear(&mut self.stderr);
    }
}

struct Patterns(Vec<Vec<u8>>);
impl Patterns {
    fn new(secret: &[u8]) -> Self {
        let mut this = Self(Vec::new());
        this.add(secret.to_vec());
        // Common representations of the exact same bytes, not a generic
        // detector or a guarantee against arbitrary encodings/transforms.
        for alphabet in [b"0123456789abcdef", b"0123456789ABCDEF"] {
            let mut hex = Vec::with_capacity(secret.len() * 2);
            let mut escaped = Vec::with_capacity(secret.len() * 3);
            let mut percent = Vec::with_capacity(secret.len() * 3);
            for &byte in secret {
                let hi = alphabet[(byte >> 4) as usize];
                let lo = alphabet[(byte & 15) as usize];
                hex.extend_from_slice(&[hi, lo]);
                escaped.extend_from_slice(&[b'%', hi, lo]);
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                    percent.push(byte);
                } else {
                    percent.extend_from_slice(&[b'%', hi, lo]);
                }
            }
            this.add(hex);
            this.add(escaped);
            this.add(percent);
        }
        for alphabet in [
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/",
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_",
        ] {
            let mut encoded = base64(secret, alphabet);
            this.add(encoded.clone());
            while encoded.len() % 4 != 0 {
                encoded.push(b'=');
            }
            this.add(encoded);
        }
        if let Ok(text) = std::str::from_utf8(secret) {
            // JSON escaped content with and without the outer quotes.
            if let Ok(mut encoded) = serde_json::to_vec(text) {
                if encoded.len() >= 2 {
                    this.add(encoded[1..encoded.len() - 1].to_vec());
                }
                clear(&mut encoded);
            }
        }
        this
    }
    fn add(&mut self, mut bytes: Vec<u8>) {
        if bytes.is_empty() || self.0.contains(&bytes) {
            clear(&mut bytes);
        } else {
            self.0.push(bytes);
        }
    }
}
impl Drop for Patterns {
    fn drop(&mut self) {
        for bytes in &mut self.0 {
            clear(bytes);
        }
    }
}

fn base64(bytes: &[u8], alphabet: &[u8; 64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(alphabet[(a >> 2) as usize]);
        out.push(alphabet[(((a & 3) << 4) | (b >> 4)) as usize]);
        if chunk.len() > 1 {
            out.push(alphabet[(((b & 15) << 2) | (c >> 6)) as usize]);
        }
        if chunk.len() > 2 {
            out.push(alphabet[(c & 63) as usize]);
        }
    }
    out
}

/// Linear-time overlapping matches. Failure table contains lengths, not
/// secret bytes. Bounds are guaranteed by nonempty patterns.
fn matches(input: &[u8], pattern: &[u8], mut found: impl FnMut(usize, usize)) {
    if pattern.is_empty() || pattern.len() > input.len() {
        return;
    }
    let mut failure = vec![0; pattern.len()];
    let mut matched = 0;
    for i in 1..pattern.len() {
        while matched > 0 && pattern[i] != pattern[matched] {
            matched = failure[matched - 1];
        }
        if pattern[i] == pattern[matched] {
            matched += 1;
        }
        failure[i] = matched;
    }
    matched = 0;
    for (i, &byte) in input.iter().enumerate() {
        while matched > 0 && byte != pattern[matched] {
            matched = failure[matched - 1];
        }
        if byte == pattern[matched] {
            matched += 1;
        }
        if matched == pattern.len() {
            found(i + 1 - pattern.len(), i + 1);
            matched = failure[matched - 1];
        }
    }
}

fn contains(input: &[u8], patterns: &Patterns) -> bool {
    patterns.0.iter().any(|pattern| {
        let mut hit = false;
        matches(input, pattern, |_, _| hit = true);
        hit
    })
}
fn boundary_match(first: &[u8], second: &[u8], patterns: &Patterns) -> bool {
    if first.is_empty() || second.is_empty() {
        return false;
    }
    let max = patterns.0.iter().map(Vec::len).max().unwrap_or(1);
    let tail = first.len().saturating_sub(max.saturating_sub(1));
    let mut joined = first[tail..].to_vec();
    joined.extend_from_slice(&second[..second.len().min(max.saturating_sub(1))]);
    let found = contains(&joined, patterns);
    clear(&mut joined);
    found
}

fn redact(input: &[u8], patterns: &Patterns, limit: usize) -> std::result::Result<Vec<u8>, Status> {
    if std::str::from_utf8(input).is_err() {
        return Err(Status::Unsupported);
    }
    // Merge overlaps, including the case where a padded base64 match
    // starts at the same offset as its unpadded representation.
    let mut ends = vec![0usize; input.len()];
    for pattern in &patterns.0 {
        matches(input, pattern, |start, end| {
            ends[start] = ends[start].max(end)
        });
    }
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < input.len() {
        if ends[pos] > pos {
            let mut end = ends[pos];
            let mut cursor = pos + 1;
            while cursor < end {
                end = end.max(ends[cursor]);
                cursor += 1;
            }
            if MARKER.len() > limit.saturating_sub(out.len()) {
                clear(&mut out);
                return Err(Status::Overflow);
            }
            out.extend_from_slice(MARKER);
            pos = end;
        } else {
            if out.len() == limit {
                clear(&mut out);
                return Err(Status::Overflow);
            }
            out.push(input[pos]);
            pos += 1;
        }
    }
    // Check replacement-induced patterns and invalid character boundaries.
    if std::str::from_utf8(&out).is_err() || contains(&out, patterns) {
        clear(&mut out);
        return Err(Status::Unsupported);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suppression_is_default_and_never_captures() {
        let mut c = Capture::new(Policy::default(), 100);
        c.push_stdout(b"unknown-secret");
        c.push_stderr(b"other");
        assert!(c.stdout.is_empty() && c.stderr.is_empty());
        assert_eq!(c.finish(b"abcd").status(), Status::Suppressed);
    }
    #[test]
    fn fragmented_output_and_common_encodings_are_redacted() {
        let mut c = Capture::new(Policy::LocalKnownSecret, 4096);
        c.push_stdout(b"prefix se");
        c.push_stdout(b"cret suffix 736563726574 c2VjcmV0");
        c.push_stderr(b"%73%65%63%72%65%74");
        let r = c.finish(b"secret");
        assert_eq!(r.status(), Status::LocalRedacted);
        let local = r
            .local_diagnostic()
            .unwrap_or_else(|| panic!("expected local result"));
        assert_eq!(
            local.stdout(),
            "prefix [REDACTED] suffix [REDACTED] [REDACTED]"
        );
        assert_eq!(local.stderr(), "[REDACTED]");
        assert!(!format!("{local:?}").contains("prefix"));
    }
    #[test]
    fn overlapping_matches_and_padded_encoding_are_fully_removed() {
        let mut c = Capture::new(Policy::LocalKnownSecret, 100);
        c.push_stdout(b"aaaaaa YWFhYQ==");
        let r = c.finish(b"aaaa");
        assert_eq!(
            r.local_diagnostic().map(LocalDiagnostic::stdout),
            Some("[REDACTED] [REDACTED]")
        );
    }
    #[test]
    fn overflow_and_replacement_expansion_suppress_everything() {
        let mut c = Capture::new(Policy::LocalKnownSecret, 8);
        c.push_stdout(b"1234");
        c.push_stderr(b"56789");
        assert_eq!(c.finish(b"secret").status(), Status::Overflow);
        let mut c = Capture::new(Policy::LocalKnownSecret, 8);
        c.push_stdout(b"secret");
        assert_eq!(c.finish(b"secret").status(), Status::Overflow);
    }
    #[test]
    fn short_secret_invalid_utf8_and_marker_collision_are_unsupported() {
        for (secret, output) in [
            (&b"abc"[..], &b"abc"[..]),
            (&b"abcd"[..], &b"\xff"[..]),
            (&b"REDACTED"[..], &b"REDACTED"[..]),
        ] {
            let mut c = Capture::new(Policy::LocalKnownSecret, 100);
            c.push_stdout(output);
            assert_eq!(c.finish(secret).status(), Status::Unsupported);
        }
    }
    #[test]
    fn cross_channel_boundary_is_suppressed() {
        let mut c = Capture::new(Policy::LocalKnownSecret, 100);
        c.push_stdout(b"prefix sec");
        c.push_stderr(b"ret suffix");
        assert_eq!(c.finish(b"secret").status(), Status::Unsupported);
    }
    #[test]
    fn json_and_percent_escaped_values_are_removed() {
        let mut c = Capture::new(Policy::LocalKnownSecret, 256);
        c.push_stdout(br#"ab\"cd ab%22cd"#);
        let r = c.finish(b"ab\"cd");
        assert_eq!(
            r.local_diagnostic().map(LocalDiagnostic::stdout),
            Some("[REDACTED] [REDACTED]")
        );
    }
}
