//! SearXNG JSON adapter for a human-selected HTTPS endpoint.
//! Results are inert claims by the provider, not fetched pages or verified facts.
use crate::browser_local::{failure, read_file, root, sha};
use crate::browser_receipt::validate_url;
use ai_tool_broker::web_policy::browser::local_view::digest;
#[cfg(any(windows, test))]
use ai_tool_broker::web_policy::fetch::{Document, Hash, Media};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io;
use std::path::Path;

const MAX_QUERY: usize = 512;
const MAX_RESULTS: usize = 20;
const MAX_PROVIDER_RESULTS: usize = 256;

pub(crate) fn search_url(endpoint: &str, query: &str) -> io::Result<String> {
    validate_url(endpoint)?;
    if !endpoint.ends_with("/search") || endpoint.contains('?') || endpoint.len() > 2048 {
        return Err(failure(
            "SearXNG endpoint must end in /search without query",
        ));
    }
    if query.is_empty() || query.len() > MAX_QUERY || query.trim() != query
        || query.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err(failure("invalid search query"));
    }
    let mut url = format!("{endpoint}?format=json&q=");
    for b in query.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            url.push(char::from(b));
        } else {
            let _ = write!(url, "%{b:02X}");
        }
    }
    validate_url(&url)?;
    Ok(url)
}

#[derive(Deserialize)]
struct SearchResponse {
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    url: String,
    title: String,
    #[serde(default)]
    content: Option<String>,
}

fn clean(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.len() <= limit && !s.chars().any(|c| c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn results(body: &str) -> io::Result<(Vec<Value>, bool)> {
    let response: SearchResponse =
        serde_json::from_str(body).map_err(|_| failure("invalid SearXNG JSON response"))?;
    if response.results.len() > MAX_PROVIDER_RESULTS {
        return Err(failure("too many provider results"));
    }
    let mut seen = BTreeSet::new();
    let mut accepted = Vec::new();
    let mut more = false;
    for (index, hit) in response.results.into_iter().enumerate() {
        let snippet = hit.content.unwrap_or_default();
        if validate_url(&hit.url).is_err()
            || !clean(&hit.title, 1024)
            || !snippet.is_empty() && !clean(&snippet, 4096)
            || !seen.insert(hit.url.clone())
        {
            continue;
        }
        if accepted.len() == MAX_RESULTS {
            more = true;
            break;
        }
        accepted.push(json!({
            "provider_index":index,"url":hit.url,"title":hit.title,"snippet":snippet,
            "trust":"untrusted_data","page_fetched":false
        }));
    }
    Ok((accepted, more))
}

#[cfg(any(windows, test))]
fn hex(hash: Hash) -> String {
    let mut out = String::with_capacity(64);
    for b in hash {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(any(windows, test))]
pub(crate) fn result_receipt(
    endpoint: &str,
    query: &str,
    doc: &Document,
    http_bytes: usize,
    evidence: Hash,
) -> io::Result<Value> {
    let url = search_url(endpoint, query)?;
    if doc.media() != Media::Json || doc.final_url() != url {
        return Err(failure("search result does not match reviewed request"));
    }
    let (hits, more) = results(doc.text())?;
    Ok(json!({
        "schema":1,"type":"reviewed_search_results","provider":"searxng",
        "trust":"untrusted_data","endpoint":endpoint,"query":query,"url":url,
        "sha256":hex(doc.sha256()),"transport_evidence":hex(evidence),
        "http_bytes":http_bytes,"body_bytes":doc.text().len(),
        "provider_json":doc.text(),"results":hits,"more":more
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSearch {
    schema: u32,
    #[serde(rename = "type")]
    kind: String,
    provider: String,
    trust: String,
    endpoint: String,
    query: String,
    url: String,
    sha256: String,
    transport_evidence: String,
    http_bytes: usize,
    body_bytes: usize,
    provider_json: String,
    results: Vec<Value>,
    more: bool,
}

pub(crate) struct ReviewedSearch {
    origin: Value,
    hits: Vec<Value>,
    more: bool,
}

impl ReviewedSearch {
    pub(crate) fn view(&self) -> Value {
        json!({
            "schema":1,"type":"imported_search_results","trust":"untrusted_data",
            "origin":self.origin,"results":self.hits,"more":self.more
        })
    }

    pub(crate) fn select(&self, index: usize) -> io::Result<Value> {
        let hit = self
            .hits
            .get(index)
            .ok_or_else(|| failure("search result index out of range"))?;
        Ok(json!({
            "schema":1,"type":"reviewed_search_selection","trust":"untrusted_data",
            "origin":self.origin,"index":index,"result":hit,
            "network_authorized":false
        }))
    }
}

pub(crate) fn load(
    root_arg: &OsStr,
    receipt: &OsStr,
    expected: &OsStr,
) -> io::Result<ReviewedSearch> {
    let root = root(Path::new(root_arg))?;
    let receipt = receipt
        .to_str()
        .ok_or_else(|| failure("invalid search receipt path"))?;
    let expected = expected
        .to_str()
        .ok_or_else(|| failure("invalid search receipt digest"))?;
    let bytes = read_file(&root, receipt, 4 * 1024 * 1024)?;
    if digest(&bytes) != sha(expected)? {
        return Err(failure("search receipt digest mismatch"));
    }
    let saved: SavedSearch =
        serde_json::from_slice(&bytes).map_err(|_| failure("invalid search receipt schema"))?;
    if saved.schema != 1
        || saved.kind != "reviewed_search_results"
        || saved.provider != "searxng"
        || saved.trust != "untrusted_data"
        || search_url(&saved.endpoint, &saved.query)? != saved.url
        || saved.body_bytes != saved.provider_json.len()
        || saved.body_bytes > 256 * 1024
        || saved.http_bytes <= saved.body_bytes
        || saved.http_bytes - saved.body_bytes > 8192
        || digest(saved.provider_json.as_bytes()) != sha(&saved.sha256)?
        || sha(&saved.transport_evidence)? == [0; 32]
    {
        return Err(failure("search receipt metadata or digest mismatch"));
    }
    let (hits, more) = results(&saved.provider_json)?;
    if hits != saved.results || more != saved.more {
        return Err(failure("reported search results differ from original JSON"));
    }
    Ok(ReviewedSearch {
        origin: json!({
            "provider":"searxng","authenticity":"not_authenticated","endpoint":saved.endpoint,
            "query":saved.query,"url":saved.url,"receipt_sha256":expected,
            "provider_sha256":saved.sha256,"reported_transport_evidence":saved.transport_evidence
        }),
        hits,
        more,
    })
}

pub(crate) fn index(value: &OsStr) -> io::Result<usize> {
    let value = value
        .to_str()
        .ok_or_else(|| failure("invalid result index"))?;
    if value.is_empty()
        || value.len() > 2
        || !value.bytes().all(|b| b.is_ascii_digit())
        || value.len() > 1 && value.starts_with('0')
    {
        return Err(failure("invalid result index"));
    }
    value.parse().map_err(|_| failure("invalid result index"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use ai_tool_broker::web_policy::{Limits, RemotePolicy, fetch as f};
    use ai_tool_broker::{Action, Decision, Policy, Rule, Scope};
    use std::net::Ipv4Addr;

    #[test]
    fn search_url_encodes_query_without_new_parameters() -> io::Result<()> {
        assert_eq!(
            search_url("https://search.example.com/search", "café &format=html")?,
            "https://search.example.com/search?format=json&q=caf%C3%A9%20%26format%3Dhtml"
        );
        for endpoint in [
            "https://example.com/search?x=1",
            "http://example.com/search",
            "https://127.0.0.1/search",
            "https://example.com/other",
        ] {
            assert!(search_url(endpoint, "query").is_err());
        }
        assert!(search_url("https://example.com/search", "bad\nquery").is_err());
        Ok(())
    }

    #[test]
    fn result_filter_dedup_and_bounds() -> io::Result<()> {
        let body = json!({"results":[
            {"url":"https://example.com/a","title":"A","content":"<script>literal</script>"},
            {"url":"https://example.com/a","title":"duplicate"},
            {"url":"http://127.0.0.1/","title":"private"},
            {"url":"https://example.com/b","title":"bad\u{202e}"}
        ]});
        let (hits, more) = results(&body.to_string())?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["snippet"], "<script>literal</script>");
        assert_eq!(hits[0]["page_fetched"], false);
        assert!(!more);
        let rows: Vec<_> = (0..30)
            .map(|i| json!({"url":format!("https://example.com/{i}"),"title":"x"}))
            .collect();
        let (hits, more) = results(&json!({"results":rows}).to_string())?;
        assert_eq!(hits.len(), 20);
        assert!(more);
        assert!(results(r#"{"results":"bad"}"#).is_err());
        Ok(())
    }

    #[test]
    fn real_fetch_contract_binds_json_receipt_and_source() -> Result<(), Box<dyn std::error::Error>>
    {
        // Synthetic transport evidence only; exercise the real state machine.
        fn err<T: std::fmt::Debug>(e: T) -> io::Error {
            io::Error::other(format!("{e:?}"))
        }
        let endpoint = "https://search.example.com/search";
        let url = search_url(endpoint, "rust")?;
        let scope = Scope {
            owner: OwnerId::parse("owner").map_err(err)?,
            workspace: WorkspaceId::parse("ws").map_err(err)?,
            project: None,
            conversation: Some(ConversationId::parse("chat").map_err(err)?),
        };
        let mut p = RemotePolicy::new(
            scope.clone(),
            vec!["search.example.com".into()],
            Limits {
                redirects: 0,
                wire_bytes: 2048,
                decoded_bytes: 2048,
            },
        )
        .map_err(err)?;
        p.set_enabled(true);
        let broker = Policy::new(vec![Rule {
            scope: scope.clone(),
            action: Action::Network,
            decision: Decision::Allow,
            fingerprint: None,
        }]);
        let rev = [1; 32];
        let mut x =
            f::Fetch::new_for(&p, scope, url.clone(), rev, 0, 100, Media::Json).map_err(err)?;
        let dns = x.preview(&p, rev, 1).map_err(err)?;
        let dns = x.authorize(&p, rev, &broker, &dns, None, 1).map_err(err)?;
        let ip = Ipv4Addr::new(93, 184, 216, 34);
        x.resolved(
            &p,
            rev,
            2,
            f::DnsReceipt {
                intent: dns,
                evidence: [2; 32],
                answers: vec![ip.into()],
                selected: ip,
                trusted_resolution: true,
            },
        )
        .map_err(err)?;
        let get = x.preview(&p, rev, 3).map_err(err)?;
        let get = x.authorize(&p, rev, &broker, &get, None, 3).map_err(err)?;
        x.response(
            &p,
            rev,
            4,
            f::ResponseStart {
                intent: get.clone(),
                evidence: [3; 32],
                peer: get.peer.ok_or_else(|| failure("peer"))?,
                status: 200,
                kind: f::ResponseKind::JsonUtf8,
                transport_verified: true,
            },
        )
        .map_err(err)?;
        let body = br#"{"results":[{"url":"https://example.com/","title":"Rust"}]}"#;
        x.chunk(&p, rev, 5, &get, body.len() as u64, body)
            .map_err(err)?;
        let f::Progress::Document(doc) = x.finish(&p, rev, 6, &get, [4; 32], true).map_err(err)?
        else {
            return Err(failure("missing document").into());
        };
        let receipt = result_receipt(endpoint, "rust", &doc, body.len() + 100, [4; 32])?;
        assert_eq!(receipt["results"][0]["title"], "Rust");
        assert_eq!(receipt["url"], url);
        assert_eq!(receipt["provider_json"], doc.text());
        assert!(result_receipt(endpoint, "different", &doc, body.len() + 100, [4; 32]).is_err());
        Ok(())
    }
}
