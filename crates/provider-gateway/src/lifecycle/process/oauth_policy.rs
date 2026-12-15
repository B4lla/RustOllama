//! Shared exact OAuth URL and account identity policy, independent of OS.
use crate::{AccountKey,lifecycle::Digest};
use sha2::{Digest as _,Sha256};
use std::collections::BTreeMap;
fn digest(domain:&[u8],values:&[&[u8]])->Digest {
 let mut h=Sha256::new(); h.update(domain);
 for value in values {h.update((value.len() as u64).to_le_bytes());h.update(value);}
 h.finalize().into()
}
fn decode_component(s: &str) -> Option<String> {
    let b = s.as_bytes(); let mut out = Vec::with_capacity(b.len()); let mut i=0;
    while i<b.len() {
        match b[i] {
            b'%' => {
                let digits = std::str::from_utf8(b.get(i+1..i+3)?).ok()?;
                out.push(u8::from_str_radix(digits,16).ok()?); i+=3;
            }
            b'+' => { out.push(b' '); i+=1; }
            x => { out.push(x); i+=1; }
        }
    }
    let s = String::from_utf8(out).ok()?;
    (!s.chars().any(char::is_control)).then_some(s)
}
pub(super) fn opaque(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'|b'~'))
}
pub(super) fn loopback_redirect(s: &str) -> bool {
    // Exact pinned http loopback callback, never a remote URL or wildcard.
    let Some(rest) = s.strip_prefix("http://localhost:").or_else(||s.strip_prefix("http://127.0.0.1:")) else { return false; };
    let Some((port,path)) = rest.split_once('/') else { return false; };
    port.parse::<u16>().is_ok_and(|p|p>=1024) && !path.is_empty() && path.len()<=256
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'/'|b'-'|b'_'))
}
pub(super) fn oauth_url(url: &str, client: &str, redirect: &str) -> bool {
    let Some(query) = url.strip_prefix("https://auth.openai.com/oauth/authorize?") else { return false; };
    if url.len()>8192 || !url.bytes().all(|b| b.is_ascii_graphic() && b!=b'\\' && b!=b'#') { return false; }
    let mut fields = BTreeMap::new();
    for pair in query.split('&') {
        let Some((name,value))=pair.split_once('=') else {return false;};
        let (Some(name),Some(value))=(decode_component(name),decode_component(value)) else {return false;};
        if fields.len()>=32 || !opaque(&name,1,128) || fields.insert(name,value).is_some() { return false; }
    }
    let field = |key| fields.get(key).map(String::as_str);
    field("client_id")==Some(client) && field("redirect_uri")==Some(redirect)
        && field("response_type")==Some("code") && field("code_challenge_method")==Some("S256")
        && field("code_challenge").is_some_and(|s| opaque(s,43,128))
        && field("state").is_some_and(|s| opaque(s,16,512))
        && !fields.keys().any(|k| matches!(k.as_str(),"client_secret"|"access_token"|"id_token"|"request_uri"|"request"|"resource"|"audience"))
}
pub(super) fn identity(account: &AccountKey, user: &str) -> Digest {
    digest(b"rust-ai/codex-personal-identity/v1", &[account.owner.as_str().as_bytes(),
        account.provider.as_str().as_bytes(),user.as_bytes()])
}
