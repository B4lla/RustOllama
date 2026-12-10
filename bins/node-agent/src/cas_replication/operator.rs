//! One-shot, trusted-operator CLI for pre-provisioned LAN peers. No pairing,
//! CA issuance, remote grant approval, credential export or product service.
use super::{
    Error, Grant, GrantLedger, GrantSpec, Result, Role, TlsIdentity, deadline,
    destination_preflight, hash_id, now_ms, receive_once, serve_once, source_reader,
};
use ai_model_store::shared::{Limits, ReplicaDestination, SharedCas};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const HELP:&str="Explicit CAS model/manifest replication laboratory. Existing private roots, provisioned DER certificates and PKCS#8 private key.
cas-replication-probe identity CAS CA.der CERT.der KEY.der
cas-replication-probe issue SPEC.json NEW_GRANT.json --confirm
cas-replication-probe issue-file SPEC.json NEW_GRANT.json --confirm-file
cas-replication-probe inspect GRANT.json
cas-replication-probe state LEDGER GRANT_ID
cas-replication-probe uncertain LEDGER AFTER|- LIMIT
cas-replication-probe approve CAS LEDGER CA.der CERT.der KEY.der GRANT.json source|destination --confirm
cas-replication-probe approve-file CAS LEDGER CA.der CERT.der KEY.der GRANT.json source|destination GRANT_ID --confirm-file
cas-replication-probe revoke LEDGER GRANT.json source|destination --confirm
cas-replication-probe preflight CAS LEDGER CA.der CERT.der KEY.der GRANT.json
cas-replication-probe send CAS LEDGER CA.der CERT.der KEY.der GRANT.json --confirm-send
cas-replication-probe receive CAS LEDGER CA.der CERT.der KEY.der GRANT.json MAX_BLOB MAX_LIBRARY FREE_MARGIN --confirm-receive
cas-replication-probe review CAS LEDGER CA.der CERT.der KEY.der GRANT.json
cas-replication-probe reconcile CAS LEDGER CA.der CERT.der KEY.der GRANT.json REVIEW_SHA --confirm
Each machine independently approves the identical grant. Start send, then receive. Only private LAN IPs. Legacy model/manifest grants or explicit project-bound file grants.
Private key is read locally, never printed, copied, or passed as bytes on the command line.
Manual approval does not attest a coordinator lease. No background service or automatic retry.
";
fn no_link(m: &fs::Metadata) -> Result<()> {
    if m.file_type().is_symlink() {
        return Err(Error::Denied);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::Denied);
        }
    }
    Ok(())
}
fn directory(p: &Path, private: bool) -> Result<PathBuf> {
    let p = std::path::absolute(p)?;
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(Error::Denied);
    }
    for a in p.ancestors() {
        let m = fs::symlink_metadata(a)?;
        no_link(&m)?;
        if !m.is_dir() {
            return Err(Error::Denied);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if private && fs::symlink_metadata(&p)?.mode() & 0o077 != 0 {
            return Err(Error::Denied);
        }
    }
    #[cfg(not(unix))]
    let _ = private; // Operator must independently verify Windows ACL.
    Ok(p.canonicalize()?)
}
fn bounded(p: &Path, max: u64, private: bool) -> Result<Vec<u8>> {
    directory(
        p.parent()
            .filter(|x| !x.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        private,
    )?;
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_file() || m.len() == 0 || m.len() > max {
        return Err(Error::Limit);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 || (private && m.mode() & 0o077 != 0) {
            return Err(Error::Denied);
        }
    }
    let mut bytes = Vec::new();
    File::open(p)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != m.len() || bytes.len() as u64 > max {
        return Err(Error::Integrity);
    }
    Ok(bytes)
}
fn grant(path: &str) -> Result<Grant> {
    let g: Grant = serde_json::from_slice(&bounded(Path::new(path), 8192, true)?)
        .map_err(|_| Error::Integrity)?;
    g.validate()?;
    Ok(g)
}
fn issue(spec: &str, out: &str, general: bool) -> Result<Grant> {
    let s: GrantSpec = serde_json::from_slice(&bounded(Path::new(spec), 8192, true)?)
        .map_err(|_| Error::Integrity)?;
    let g = if general {
        Grant::issue_general(s, true)?
    } else {
        Grant::issue(s, true)?
    };
    g.check_time(now_ms()?)?;
    let out = Path::new(out);
    let parent = directory(
        out.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        true,
    )?;
    let path = parent.join(out.file_name().ok_or(Error::Denied)?);
    let mut t = NamedTempFile::new_in(&parent)?;
    t.write_all(&serde_json::to_vec(&g).map_err(|_| Error::Integrity)?)?;
    t.as_file().sync_all()?;
    t.persist_noclobber(path).map_err(|e| Error::Io(e.error))?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(g)
}
fn identity(a: &[String]) -> Result<TlsIdentity> {
    let [ca, cert, key] = a else {
        return Err(Error::Denied);
    };
    let ca = CertificateDer::from(bounded(Path::new(ca), 65536, false)?);
    let cert = CertificateDer::from(bounded(Path::new(cert), 65536, false)?);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(bounded(
        Path::new(key),
        65536,
        true,
    )?));
    TlsIdentity::new(ca, vec![cert], key)
}
fn role(s: &str) -> Result<Role> {
    match s {
        "source" => Ok(Role::Source),
        "destination" => Ok(Role::Destination),
        _ => Err(Error::Denied),
    }
}
fn number<T: std::str::FromStr>(s: &str) -> Result<T> {
    s.parse().map_err(|_| Error::Limit)
}
fn print<T: Serialize>(v: &T) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(v).map_err(|_| Error::Integrity)?
    );
    Ok(())
}
fn remaining(end: Instant) -> Result<Duration> {
    let t = end.saturating_duration_since(Instant::now());
    if t.is_zero() {
        Err(Error::Stale)
    } else {
        Ok(t)
    }
}
/// Only after local grant/identity/root approval. Exact source IP and port,
/// one connection attempt, never bind wildcard or retry foreign peers.
fn accept(g: &Grant) -> Result<TcpStream> {
    let end = deadline(g)?;
    let s = g.spec();
    let listener = TcpListener::bind(SocketAddr::new(s.source_ip, s.source_port))?;
    listener.set_nonblocking(true)?;
    loop {
        let left = remaining(end)?;
        match listener.accept() {
            Ok((socket, peer)) => {
                if peer.ip() != s.destination_ip {
                    return Err(Error::Denied);
                }
                return Ok(socket);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(left.min(Duration::from_millis(100)))
            }
            Err(e) => return Err(e.into()),
        }
    }
}
fn connect(g: &Grant) -> Result<TcpStream> {
    let end = deadline(g)?;
    let s = g.spec();
    let socket = TcpStream::connect_timeout(
        &SocketAddr::new(s.source_ip, s.source_port),
        remaining(end)?.min(Duration::from_secs(10)),
    )?;
    if socket.local_addr()?.ip() != s.destination_ip {
        return Err(Error::Denied);
    }
    Ok(socket)
}
async fn context(a: &[String]) -> Result<(SharedCas, GrantLedger, TlsIdentity, Grant)> {
    let [cas, ledger, ca, cert, key, g] = a else {
        return Err(Error::Denied);
    };
    let c = directory(Path::new(cas), true)?;
    let l = directory(Path::new(ledger), true)?;
    if c.starts_with(&l) || l.starts_with(&c) {
        return Err(Error::Denied);
    }
    let g = grant(g)?;
    let identity = identity(&[ca.clone(), cert.clone(), key.clone()])?;
    let cas = SharedCas::open(&c).await?;
    let ledger = GrantLedger::open(&l)?;
    Ok((cas, ledger, identity, g))
}
fn review_digest(r: &super::DestinationReview) -> Result<String> {
    Ok(super::sha(
        &serde_json::to_vec(&("rust-ai-cas-destination-review-v1", r))
            .map_err(|_| Error::Integrity)?,
    ))
}
async fn run(a: &[String]) -> Result<()> {
    let Some(cmd) = a.first().map(String::as_str) else {
        println!("{HELP}");
        return Ok(());
    };
    match (cmd, &a[1..]) {
        ("--help", []) => println!("{HELP}"),
        ("identity", [cas, ca, cert, key]) => {
            let identity = identity(&[ca.clone(), cert.clone(), key.clone()])?;
            let cas = SharedCas::open(&directory(Path::new(cas), true)?).await?;
            print(
                &serde_json::json!({"root_sha256":cas.replica_root_sha256(),"spki_sha256":identity.spki_sha256()}),
            )?;
            cas.close().await?;
        }
        ("issue", [spec, out, c]) if c == "--confirm" => {
            let g = issue(spec, out, false)?;
            print(&serde_json::json!({"grant_id":g.id(),"approved":false}))?;
        }
        ("issue-file", [spec, out, c]) if c == "--confirm-file" => {
            let g = issue(spec, out, true)?;
            print(&serde_json::json!({"grant_id":g.id(),"class":"project-file","approved":false}))?;
        }
        ("inspect", [path]) => print(&grant(path)?)?,
        ("state", [root, id]) => {
            print(&GrantLedger::open(&directory(Path::new(root), true)?)?.state(id)?)?
        }
        ("uncertain", [root, after, limit]) => {
            let l = GrantLedger::open(&directory(Path::new(root), true)?)?;
            print(&l.uncertain_page(
                if after == "-" {
                    None
                } else {
                    Some(after.as_str())
                },
                number(limit)?,
            )?)?;
        }
        ("revoke", [root, path, r, c]) if c == "--confirm" => {
            let l = GrantLedger::open(&directory(Path::new(root), true)?)?;
            l.revoke(&grant(path)?, role(r)?, true)?;
            println!("revoked");
        }
        ("approve", args) if args.len() == 8 && args[7] == "--confirm" => {
            let r = role(&args[6])?;
            let (cas, l, i, g) = context(&args[..6]).await?;
            l.approve(&cas, &i, &g, r, true)?;
            println!("approved");
            cas.close().await?;
        }
        ("approve-file", args) if args.len() == 9 && args[8] == "--confirm-file" => {
            let r = role(&args[6])?;
            if !hash_id(&args[7]) {
                return Err(Error::Denied);
            }
            let (cas, l, i, g) = context(&args[..6]).await?;
            l.approve_general(&cas, &i, &g, r, &args[7], true)?;
            println!("file-approved");
            cas.close().await?;
        }
        ("preflight", args) if args.len() == 6 => {
            let (mut cas, l, i, g) = context(args).await?;
            l.check(&cas, &i, &g, Role::Destination, now_ms()?)?;
            let state = destination_preflight(&mut cas, &g).await?;
            println!("destination={state:?}");
            cas.close().await?;
        }
        ("send", args) if args.len() == 7 && args[6] == "--confirm-send" => {
            let (mut cas, l, i, g) = context(&args[..6]).await?;
            l.check(&cas, &i, &g, Role::Source, now_ms()?)?;
            // Refuse to listen before local content is verified.
            drop(source_reader(&mut cas, &g).await?);
            let socket = accept(&g)?;
            let receipt = serve_once(&mut cas, &l, &i, &g, socket, |_| true).await?;
            print(
                &serde_json::json!({"grant_id":receipt.grant_id,"bytes":receipt.bytes,"peer_acknowledged":receipt.peer_acknowledged}),
            )?;
            cas.close().await?;
        }
        ("receive", args) if args.len() == 10 && args[9] == "--confirm-receive" => {
            let limits = Limits {
                max_blob_bytes: number(&args[6])?,
                max_library_bytes: number(&args[7])?,
                free_margin_bytes: number(&args[8])?,
            };
            let (mut cas, l, i, g) = context(&args[..6]).await?;
            l.check(&cas, &i, &g, Role::Destination, now_ms()?)?;
            if destination_preflight(&mut cas, &g).await? != ReplicaDestination::Missing {
                return Err(Error::Stale);
            }
            if !cas
                .quota_review(g.spec().payload.bytes, limits)
                .await?
                .within_limits
            {
                return Err(Error::Limit);
            }
            let socket = connect(&g)?;
            print(&receive_once(&mut cas, &l, &i, &g, socket, limits, |_| true).await?)?;
            cas.close().await?;
        }
        ("review", args) if args.len() == 6 => {
            let (mut cas, l, i, g) = context(args).await?;
            let r = l.review_destination(&mut cas, &i, &g).await?;
            print(&serde_json::json!({"review":r,"review_sha256":review_digest(&r)?}))?;
            cas.close().await?;
        }
        ("reconcile", args) if args.len() == 8 && args[7] == "--confirm" => {
            if !hash_id(&args[6]) {
                return Err(Error::Denied);
            }
            let (mut cas, l, i, g) = context(&args[..6]).await?;
            let r = l.review_destination(&mut cas, &i, &g).await?;
            if review_digest(&r)? != args[6] {
                return Err(Error::Stale);
            }
            print(&l.reconcile_destination(&mut cas, &i, &g, &r, true).await?)?;
            cas.close().await?;
        }
        _ => return Err(Error::Denied),
    }
    Ok(())
}
pub async fn main() -> ExitCode {
    let args: Result<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().map_err(|_| Error::Denied))
        .collect();
    let result = match args {
        Ok(a) => run(&a).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn malformed_and_unconfirmed_commands_fail_before_io() {
        for a in [
            vec!["send", "cas", "ledger", "ca", "cert", "key", "grant"],
            vec![
                "receive", "cas", "ledger", "ca", "cert", "key", "grant", "1", "2", "0",
            ],
            vec!["issue", "spec", "out"],
            vec!["issue-file", "spec", "out", "--confirm"],
            vec![
                "approve-file",
                "cas",
                "ledger",
                "ca",
                "cert",
                "key",
                "grant",
                "source",
                "bad",
                "--confirm-file",
            ],
            vec![
                "approve",
                "cas",
                "ledger",
                "ca",
                "cert",
                "key",
                "grant",
                "wrong",
                "--confirm",
            ],
        ] {
            let a = a.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(matches!(run(&a).await, Err(Error::Denied)));
        }
    }
    #[test]
    fn bounded_secret_rejects_empty_and_over_limit() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("key");
        fs::write(&p, [])?;
        assert!(bounded(&p, 4, false).is_err());
        fs::write(&p, [0; 5])?;
        assert!(bounded(&p, 4, false).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn symlink_secret_and_public_key_permissions_rejected() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let d = tempfile::tempdir()?;
        fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        let p = d.path().join("key");
        fs::write(&p, [0; 4])?;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644))?;
        assert!(bounded(&p, 4, true).is_err());
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600))?;
        assert_eq!(bounded(&p, 4, true)?, vec![0; 4]);
        let l = d.path().join("link");
        symlink(&p, &l)?;
        assert!(bounded(&l, 4, true).is_err());
        Ok(())
    }
}
