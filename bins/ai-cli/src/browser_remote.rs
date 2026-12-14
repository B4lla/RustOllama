//! Human-operated HTTPS text laboratory, not agent egress or a daemon service.
//! The reviewed helper is part of the trusted host. No authority comes from
//! remote content, and there is no connection reuse or automatic redirect.
#[cfg(any(windows, test))]
mod framing {
    use crate::browser_local::failure;
    use ai_tool_broker::web_policy::fetch::Media;
    use std::io;

    pub const MAX_BODY: usize = 256 * 1024;
    pub const MAX_HEADER: usize = 8192;
    pub const MAX_HTTP: usize = MAX_BODY + MAX_HEADER;

    // Accept one complete, uncompressed HTTP/1.x 200 text/plain response.
    // The TLS helper supplies the raw decrypted HTTP bytes after EOF.
    pub fn source_body(wire: &[u8], media: Media) -> io::Result<&[u8]> {
        if wire.len() > MAX_HTTP {
            return Err(failure("remote HTTP response exceeds limit"));
        }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut response = httparse::Response::new(&mut headers);
        let offset = match response.parse(wire) {
            Ok(httparse::Status::Complete(n)) if n <= MAX_HEADER => n,
            _ => return Err(failure("invalid or oversized remote HTTP headers")),
        };
        if response.code != Some(200) || !matches!(response.version, Some(0 | 1)) {
            return Err(failure("remote text requires HTTP 200 without redirects"));
        }
        let mut length = None;
        let mut kind = false;
        let mut connection = false;
        for h in response.headers {
            if h.value.iter().any(|&b| b < 32 && b != b'\t' || b >= 127) {
                return Err(failure("invalid remote HTTP header value"));
            }
            if h.name.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return Err(failure("duplicate remote content length"));
                }
                let s = std::str::from_utf8(h.value)
                    .map_err(|_| failure("invalid length"))?
                    .trim();
                if s.is_empty()
                    || !s.bytes().all(|b| b.is_ascii_digit())
                    || (s.len() > 1 && s.starts_with('0'))
                {
                    return Err(failure("invalid remote content length"));
                }
                length = Some(s.parse::<usize>().map_err(|_| failure("invalid length"))?);
            } else if h.name.eq_ignore_ascii_case("content-type") {
                let s = std::str::from_utf8(h.value)
                    .map_err(|_| failure("invalid media type"))?
                    .trim();
                let mut parts = s.split(';');
                if kind
                    || !parts
                        .next()
                        .is_some_and(|p| p.trim().eq_ignore_ascii_case(media.mime()))
                    || parts
                        .next()
                        .is_some_and(|p| !p.trim().eq_ignore_ascii_case("charset=utf-8"))
                    || parts.next().is_some()
                {
                    return Err(failure("remote source requires the reviewed UTF-8 media"));
                }
                kind = true;
            } else if h.name.eq_ignore_ascii_case("connection") {
                if connection || !h.value.eq_ignore_ascii_case(b"close") {
                    return Err(failure("remote connection must close"));
                }
                connection = true;
            } else if [
                "transfer-encoding",
                "content-encoding",
                "content-disposition",
                "set-cookie",
                "set-cookie2",
                "upgrade",
                "location",
                "www-authenticate",
                "proxy-authenticate",
                "trailer",
            ]
            .iter()
            .any(|n| h.name.eq_ignore_ascii_case(n))
            {
                return Err(failure(
                    "unsupported stateful or ambiguous remote HTTP framing",
                ));
            }
        }
        let body = &wire[offset..];
        if !kind || length != Some(body.len()) || body.len() > MAX_BODY {
            return Err(failure("incomplete or unsupported remote text body"));
        }
        Ok(body)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn accepts_only_exact_plain_body() -> io::Result<()> {
            let body = "café\n".as_bytes();
            let mut wire = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
            wire.extend_from_slice(body);
            assert_eq!(source_body(&wire, Media::Plain)?, body);
            wire.push(b'x');
            assert!(source_body(&wire, Media::Plain).is_err());
            Ok(())
        }

        #[test]
        fn html_requires_explicit_media_review() -> io::Result<()> {
            let wire = b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 8\r\n\r\n<p>x</p>";
            assert_eq!(source_body(wire, Media::Html)?, b"<p>x</p>");
            assert!(source_body(wire, Media::Plain).is_err());
            assert!(
                source_body(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\n\r\nx",
                    Media::Html
                )
                .is_err()
            );
            Ok(())
        }

        #[test]
        fn rejects_ambiguous_or_active_responses() {
            for wire in [
                "HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\nContent-Length: 0\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 1\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nSet-Cookie: x=y\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nConnection: keep-alive\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=latin1\r\nContent-Length: 1\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nx",
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1\r\nContent-Encoding: gzip\r\n\r\nx",
            ] {
                assert!(source_body(wire.as_bytes(), Media::Plain).is_err());
            }
        }
    }
}

#[cfg(windows)]
mod operator {
    use super::framing::{MAX_BODY, MAX_HTTP, source_body};
    use crate::browser_local::failure;
    use crate::browser_owner::reviewed_exe;
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use ai_tool_broker::web_policy::browser::local_view::digest;
    use ai_tool_broker::web_policy::{Limits, RemotePolicy, fetch as f};
    use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
    use serde_json::json;
    use std::ffi::OsStr;
    use std::io::{self, BufRead, IsTerminal, Read, Write};
    use std::net::{IpAddr, Ipv4Addr};
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    fn lab_error<T: std::fmt::Debug>(_: T) -> io::Error {
        failure("remote request denied or invalid")
    }

    fn hex(hash: f::Hash) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut encoded = String::with_capacity(hash.len() * 2);
        for byte in hash {
            encoded.push(char::from(DIGITS[usize::from(byte >> 4)]));
            encoded.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
        }
        encoded
    }

    fn elapsed(start: Instant) -> u64 {
        start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
    }

    fn evidence(intent: &f::Intent, label: &[u8], data: &[u8]) -> f::Hash {
        let mut material = intent.request.fingerprint.to_vec();
        material.extend_from_slice(label);
        material.extend_from_slice(&digest(data));
        digest(&material)
    }

    fn approve(
        fetch: &mut f::Fetch,
        remote: &RemotePolicy,
        revision: f::Hash,
        start: Instant,
        dialog: Option<(&OsStr, &OsStr, f::Media)>,
    ) -> io::Result<(f::Intent, Policy)> {
        let intent = fetch
            .preview(remote, revision, elapsed(start))
            .map_err(lab_error)?;
        let policy = Policy::new(vec![Rule {
            scope: intent.request.scope.clone(),
            action: Action::Network,
            decision: Decision::Ask,
            fingerprint: Some(intent.request.fingerprint),
        }]);
        if let Some((exe, sha, media)) = dialog {
            let effect = match intent.effect {
                f::Effect::Dns => "DNS",
                f::Effect::Get => "GET",
            };
            let peer = intent.peer.map(|p| p.to_string()).unwrap_or_default();
            let fingerprint = hex(intent.request.fingerprint);
            let remaining = intent.deadline_ms.saturating_sub(elapsed(start));
            let timeout = Duration::from_millis(remaining.min(45_000));
            let reply = helper_with_timeout(
                exe,
                sha,
                &[
                    "--remote-confirm",
                    effect,
                    &intent.url,
                    &peer,
                    media.mime(),
                    &fingerprint,
                ],
                128,
                timeout,
            )?;
            if reply != format!("APPROVED {fingerprint}\n").as_bytes() {
                return Err(failure("remote dialog not approved"));
            }
        } else {
            eprintln!(
                "Reviewed {:?}: {} peer {:?}",
                intent.effect, intent.url, intent.peer
            );
            eprint!("Type YES to authorize this single network effect: ");
            io::stderr().flush()?;
            let mut answer = String::new();
            io::stdin().lock().take(16).read_line(&mut answer)?;
            if answer.trim_end_matches(['\r', '\n']) != "YES" {
                return Err(failure("remote effect not approved"));
            }
        }
        let now = elapsed(start);
        let expiry = intent.deadline_ms.min(now.saturating_add(12_000));
        let grant = policy
            .approve(&intent.request, now, expiry)
            .map_err(lab_error)?;
        let authorized = fetch
            .authorize(remote, revision, &policy, &intent, Some(grant), now)
            .map_err(lab_error)?;
        Ok((authorized, policy))
    }

    fn helper(exe: &OsStr, sha: &OsStr, args: &[&str], limit: usize) -> io::Result<Vec<u8>> {
        helper_with_timeout(exe, sha, args, limit, Duration::from_secs(10))
    }

    fn helper_with_timeout(
        exe: &OsStr,
        sha: &OsStr,
        args: &[&str],
        limit: usize,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        helper_with_input(exe, sha, args, limit, timeout, None)
    }

    fn helper_with_input(
        exe: &OsStr,
        sha: &OsStr,
        args: &[&str],
        limit: usize,
        timeout: Duration,
        input: Option<&[u8]>,
    ) -> io::Result<Vec<u8>> {
        if timeout.is_zero() {
            return Err(failure("remote helper deadline expired"));
        }
        let reviewed = reviewed_exe(exe, sha)?;
        let mut command = Command::new(&reviewed);
        command
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear();
        if let Some(parent) = reviewed.parent() {
            command.current_dir(parent);
        }
        for name in [
            "SystemRoot",
            "WINDIR",
            "DOTNET_ROOT",
            "DOTNET_ROOT_X64",
            "DOTNET_ROOT_ARM64",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|_| failure("reviewed remote helper did not start"))?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure("remote helper output unavailable"));
        };
        let writer = if let Some(payload) = input {
            let Some(mut pipe) = child.stdin.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failure("review helper input unavailable"));
            };
            let bytes = payload.to_vec();
            Some(thread::spawn(move || pipe.write_all(&bytes)))
        } else {
            None
        };
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.take((limit + 1) as u64).read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        });
        let until = Instant::now() + timeout;
        let success = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        // This reviewed helper owns its pipe and does not launch child processes.
        // Do not wait on a pipe that did not close in the bounded interval.
        while !reader.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        if !reader.is_finished() {
            return Err(failure("remote helper pipe closure not confirmed"));
        }
        if let Some(writer) = writer {
            if !writer.is_finished() {
                return Err(failure("review helper input did not close"));
            }
            writer
                .join()
                .map_err(|_| failure("review helper writer failed"))??;
        }
        let bytes = reader
            .join()
            .map_err(|_| failure("remote helper reader failed"))??;
        if !success || bytes.is_empty() || bytes.len() > limit || Instant::now() >= until {
            return Err(failure("remote helper failed or exceeded its bounds"));
        }
        Ok(bytes)
    }

    pub fn discover_workspace(
        exe: &OsStr,
        sha: &OsStr,
        root: &std::path::Path,
    ) -> io::Result<serde_json::Value> {
        let root = root
            .to_str()
            .ok_or_else(|| failure("invalid workspace root"))?;
        // Rust canonicalize uses a verbatim drive prefix; the reviewed
        // Windows host only accepts ordinary absolute fixed-drive paths.
        let root = root.strip_prefix(r"\\?\").unwrap_or(root);
        let bytes = helper_with_timeout(
            exe,
            sha,
            &["--workspace-listeners", root],
            32 * 1024,
            Duration::from_secs(10),
        )?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        let rows = value["candidates"]
            .as_array()
            .ok_or_else(|| failure("missing candidate list"))?;
        if value["schema"] != 1
            || value["type"] != "workspace_listener_candidates"
            || value["attribution"] != "executable_within_root"
            || value["network_authorized"] != false
            || value["more"].as_bool().is_none()
            || rows.len() > 32
        {
            return Err(failure("invalid workspace listener catalog"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for row in rows {
            let port = row["port"].as_u64().filter(|n| (1024..=65535).contains(n));
            let pid = row["pid"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= i32::MAX as u64);
            let started = row["started_utc_ticks"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= i64::MAX as u64);
            let executable = row["executable"]
                .as_str()
                .filter(|p| ai_tool_broker::web_policy::browser::local_view::safe_path(p));
            if port.is_none()
                || pid.is_none()
                || started.is_none()
                || executable.is_none()
                || !seen.insert(port)
            {
                return Err(failure("invalid workspace listener identity"));
            }
        }
        Ok(value)
    }

    pub fn confirm_context(
        exe: &OsStr,
        sha: &OsStr,
        review: ai_context_engine::browser_session::HumanReview<'_>,
    ) -> io::Result<bool> {
        ai_context_engine::native_browser_confirmation::NativeConfirmation::new(exe, sha)?
            .confirm(review)
    }

    fn fetch_source(
        url: &OsStr,
        exe: &OsStr,
        sha: &OsStr,
        media: f::Media,
        graphical: bool,
    ) -> io::Result<(f::Document, usize, f::Hash)> {
        if io::stdout().is_terminal()
            || !graphical && (!io::stdin().is_terminal() || !io::stderr().is_terminal())
        {
            return Err(failure(
                "remote-text requires interactive stdin/stderr and redirected stdout",
            ));
        }
        let url = url.to_str().ok_or_else(|| failure("invalid URL"))?;
        let (host, tail) = url
            .strip_prefix("https://")
            .and_then(|u| u.split_once('/'))
            .ok_or_else(|| failure("explicit HTTPS path required"))?;
        let scope = Scope {
            owner: OwnerId::parse("local-operator").map_err(lab_error)?,
            workspace: WorkspaceId::parse("f11-lab").map_err(lab_error)?,
            project: None,
            conversation: Some(ConversationId::parse("remote-text").map_err(lab_error)?),
        };
        let mut remote = RemotePolicy::new(
            scope.clone(),
            vec![host.to_owned()],
            Limits {
                redirects: 0,
                wire_bytes: MAX_HTTP as u64,
                decoded_bytes: MAX_BODY as u64,
            },
        )
        .map_err(lab_error)?;
        remote.set_enabled(true);
        // No network before URL policy and executable review.
        remote.check_target(&scope, url, 0).map_err(lab_error)?;
        reviewed_exe(exe, sha)?;
        let revision = if graphical {
            digest(b"f11-gui-remote-source-v1")
        } else {
            digest(b"f11-human-remote-source-v2")
        };
        let start = Instant::now();
        let mut fetch =
            f::Fetch::new_for(&remote, scope, url.to_owned(), revision, 0, 120_000, media)
                .map_err(lab_error)?;
        eprintln!("Reviewed media: {}", media.mime());
        let (dns, policy) = approve(
            &mut fetch,
            &remote,
            revision,
            start,
            graphical.then_some((exe, sha, media)),
        )?;
        fetch
            .revalidate(&remote, revision, &policy, elapsed(start))
            .map_err(lab_error)?;
        let result = helper(exe, sha, &["--remote-dns", host], 2048);
        let dns_bytes = match result {
            Ok(b) => b,
            Err(e) => {
                fetch.cancel();
                return Err(e);
            }
        };
        fetch
            .revalidate(&remote, revision, &policy, elapsed(start))
            .map_err(lab_error)?;
        let answers: Vec<IpAddr> = serde_json::from_slice::<Vec<String>>(&dns_bytes)
            .map_err(lab_error)?
            .into_iter()
            .map(|s| s.parse().map_err(lab_error))
            .collect::<io::Result<_>>()?;
        let selected = answers
            .iter()
            .find_map(|ip| match ip {
                IpAddr::V4(v) => Some(*v),
                _ => None,
            })
            .ok_or_else(|| failure("no reviewed IPv4 answer"))?;
        fetch
            .resolved(
                &remote,
                revision,
                elapsed(start),
                f::DnsReceipt {
                    evidence: evidence(&dns, b"dns", &dns_bytes),
                    intent: dns,
                    answers,
                    selected,
                    trusted_resolution: true,
                },
            )
            .map_err(lab_error)?;
        let (get, policy) = approve(
            &mut fetch,
            &remote,
            revision,
            start,
            graphical.then_some((exe, sha, media)),
        )?;
        let peer = get.peer.ok_or_else(|| failure("missing reviewed peer"))?;
        if peer.ip() != IpAddr::V4(selected) || peer.port() != 443 {
            return Err(failure("reviewed peer mismatch"));
        }
        let address: Ipv4Addr = selected;
        let target = format!("/{tail}");
        fetch
            .revalidate(&remote, revision, &policy, elapsed(start))
            .map_err(lab_error)?;
        let result = helper(
            exe,
            sha,
            &[
                match media {
                    f::Media::Html => "--remote-html-get",
                    f::Media::Plain => "--remote-get",
                    f::Media::Json => "--remote-json-get",
                },
                host,
                &address.to_string(),
                &target,
            ],
            MAX_HTTP,
        );
        let wire = match result {
            Ok(b) => b,
            Err(e) => {
                fetch.cancel();
                return Err(e);
            }
        };
        fetch
            .revalidate(&remote, revision, &policy, elapsed(start))
            .map_err(lab_error)?;
        let body = source_body(&wire, media)?;
        let response = f::ResponseStart {
            intent: get.clone(),
            evidence: evidence(&get, b"headers", &wire),
            peer,
            status: 200,
            kind: match media {
                f::Media::Html => f::ResponseKind::HtmlUtf8,
                f::Media::Plain => f::ResponseKind::PlainUtf8,
                f::Media::Json => f::ResponseKind::JsonUtf8,
            },
            transport_verified: true,
        };
        fetch
            .response(&remote, revision, elapsed(start), response)
            .map_err(lab_error)?;
        fetch
            .chunk(
                &remote,
                revision,
                elapsed(start),
                &get,
                wire.len() as u64,
                body,
            )
            .map_err(lab_error)?;
        let f::Progress::Document(doc) = fetch
            .finish(
                &remote,
                revision,
                elapsed(start),
                &get,
                evidence(&get, b"eof", &wire),
                true,
            )
            .map_err(lab_error)?
        else {
            return Err(failure("unexpected remote redirect"));
        };
        Ok((doc, wire.len(), evidence(&get, b"eof", &wire)))
    }

    pub fn run(
        url: &OsStr,
        exe: &OsStr,
        sha: &OsStr,
        html: bool,
        graphical: bool,
        mut out: impl Write,
    ) -> io::Result<()> {
        let media = if html {
            f::Media::Html
        } else {
            f::Media::Plain
        };
        let (doc, http_bytes, transport_evidence) = fetch_source(url, exe, sha, media, graphical)?;
        let hash = hex(doc.sha256());
        let excerpts = if html {
            match doc.html_source_runs() {
                Ok(found) => json!({
                    "status":"lexical_source_only","more":found.more,
                    "runs":found.runs.into_iter().map(|run| json!({
                        "text":run.text,"start_byte":run.citation.start,"end_byte":run.citation.end,
                        "sha256":hex(run.citation.excerpt_sha256)
                    })).collect::<Vec<_>>()
                }),
                Err(_) => json!({"status":"unsupported_markup","more":false,"runs":[]}),
            }
        } else {
            serde_json::Value::Null
        };
        serde_json::to_writer(
            &mut out,
            &json!({
                "schema":1,"type":if html {"reviewed_remote_html_source"} else {"reviewed_remote_plain_text"},
                "trust":"untrusted_data","media":media.mime(),"url":doc.final_url(),
                "sha256":hash,"text":doc.text(),"http_bytes":http_bytes,
                "body_bytes":doc.text().len(),"transport_evidence":hex(transport_evidence),
                "extraction":excerpts
            }),
        )?;
        writeln!(out)
    }

    pub fn search(
        endpoint: &OsStr,
        query: &OsStr,
        exe: &OsStr,
        sha: &OsStr,
        graphical: bool,
        mut out: impl Write,
    ) -> io::Result<()> {
        let endpoint = endpoint
            .to_str()
            .ok_or_else(|| failure("invalid search endpoint"))?;
        let query = query
            .to_str()
            .ok_or_else(|| failure("invalid search query"))?;
        let url = crate::browser_search::search_url(endpoint, query)?;
        let (doc, http_bytes, evidence) =
            fetch_source(OsStr::new(&url), exe, sha, f::Media::Json, graphical)?;
        let result =
            crate::browser_search::result_receipt(endpoint, query, &doc, http_bytes, evidence)?;
        serde_json::to_writer(&mut out, &result)?;
        writeln!(out)
    }
}

#[cfg(windows)]
pub(crate) use operator::{confirm_context, discover_workspace, run, search};
