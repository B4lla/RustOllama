//! Opt-in text-only codec for an authenticated, host-owned llama-server.
//! Must run on a blocking worker, never on a Tokio executor thread.
//! No process launch, provider calls, redirects, proxy or cloud fallback.
//! Host must verify executable/model/template identity and lease, special
//! token handling, endpoint compatibility and dispatch parity.
use super::assembly::{Fragment, PromptCodec};
use crate::{Binding, Category, Error, Hash};
use ai_domain::EvidenceId;
use reqwest::{blocking::Client, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Read, time::Duration};

const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role { System, User, Assistant }
impl Role {
    fn as_str(self) -> &'static str {
        match self { Self::System => "system", Self::User => "user", Self::Assistant => "assistant" }
    }
}

/// History roles and trusted instruction classification must come from the
/// host's original message metadata, never from the text itself.
pub trait Roles {
    fn role(&mut self, fragment: &Fragment) -> Result<Role, Error>;
}
/// Evidence must identify the actual count operation in the host journal.
pub trait CountEvidence {
    fn record(&mut self, binding: Binding, prompt_hash: Hash, count: u64) -> Result<EvidenceId, Error>;
}
#[derive(Clone, Copy)]
pub struct TokenOptions {
    /// Match the exact raw dispatch behavior of the verified runtime.
    pub add_special: bool,
    pub parse_special: bool,
    pub max_tokens: usize,
    pub max_prompt_bytes: usize,
    pub max_response_bytes: usize,
    pub timeout: Duration,
}
pub struct LlamaCodec<R, E> {
    client: Client,
    port: u16,
    key: String,
    binding: Binding,
    options: TokenOptions,
    roles: R,
    evidence: E,
}
#[derive(Deserialize)]
struct TemplateResponse { prompt: String }
#[derive(Deserialize)]
struct TokenResponse { tokens: Vec<u32> }

fn role_allowed(category: Category, role: Role) -> bool {
    use Category::*;
    match category {
        System | Policy | ProjectInstructions | Skill => role == Role::System,
        History => matches!(role, Role::User | Role::Assistant),
        User | Objective | File | Memory | Summary | Decision | Pending | Evidence | Approval | Revision =>
            role == Role::User,
        // Structured tools, overhead and multimodal content need a separate
        // exact template contract. Do not silently drop them or fake roles.
        Attachment | ToolSchema | ToolCall | ToolResult | Overhead => false,
    }
}
fn messages(fragments: &[Fragment], roles: &mut impl Roles, max: usize) -> Result<Vec<Value>, Error> {
    let mut total = 0usize;
    let mut result = Vec::with_capacity(fragments.len());
    for part in fragments {
        let role = roles.role(part)?;
        if !role_allowed(part.category, role) { return Err(Error::Protected); }
        total = total.checked_add(part.bytes.len()).ok_or(Error::Overflow)?;
        if total > max { return Err(Error::Capacity); }
        let text = std::str::from_utf8(&part.bytes).map_err(|_| Error::Invalid)?;
        result.push(json!({"role": role.as_str(), "content": text}));
    }
    if result.is_empty() { return Err(Error::Invalid); }
    Ok(result)
}
impl<R: Roles,E: CountEvidence> LlamaCodec<R,E> {
    /// The caller attests the live local process and its binding; a loopback
    /// address or successful HTTP response alone is not model identity.
    pub fn new(port: u16, key: String, binding: Binding, options: TokenOptions,
        roles: R, evidence: E, verified_runtime: bool) -> Result<Self,Error> {
        if !verified_runtime { return Err(Error::Protected); }
        if port < 1024 || key.is_empty() || key.len() > 1024 || key.chars().any(|c| c.is_control() || c.is_whitespace())
            || [binding.model,binding.tokenizer,binding.template_and_tools].contains(&[0;32])
            || options.max_tokens == 0 || options.max_prompt_bytes == 0
            || options.max_prompt_bytes > MAX_JSON_BYTES || options.max_response_bytes == 0
            || options.max_response_bytes > MAX_JSON_BYTES || options.timeout.is_zero() {
            return Err(Error::Invalid);
        }
        let client = Client::builder().no_proxy().redirect(Policy::none())
            .timeout(options.timeout).build().map_err(|_| Error::Invalid)?;
        Ok(Self { client,port,key,binding,options,roles,evidence })
    }

    fn post<T: serde::de::DeserializeOwned>(&self, route: &'static str, request: &Value) -> Result<T,Error> {
        // Only private fixed routes supplied by the two codec operations.
        let body = serde_json::to_vec(request).map_err(|_| Error::Invalid)?;
        if body.len() > MAX_JSON_BYTES { return Err(Error::Capacity); }
        let response = self.client.post(format!("http://127.0.0.1:{}{}",self.port,route))
            .bearer_auth(&self.key).header(reqwest::header::CONTENT_TYPE,"application/json")
            .body(body).send().map_err(|_| Error::UnknownCount)?;
        if matches!(response.status().as_u16(),401|403) { return Err(Error::Protected); }
        if !response.status().is_success() { return Err(Error::UnknownCount); }
        if response.content_length().is_some_and(|n| n > self.options.max_response_bytes as u64) {
            return Err(Error::Capacity);
        }
        let mut bytes = Vec::new();
        response.take(self.options.max_response_bytes as u64 + 1).read_to_end(&mut bytes)
            .map_err(|_| Error::UnknownCount)?;
        if bytes.len() > self.options.max_response_bytes { return Err(Error::Capacity); }
        serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
    }
}
impl<R: Roles,E: CountEvidence> PromptCodec for LlamaCodec<R,E> {
    fn binding(&self) -> Binding { self.binding }
    fn render(&mut self, fragments: &[Fragment], max_bytes: usize) -> Result<Vec<u8>,Error> {
        let max = max_bytes.min(self.options.max_prompt_bytes);
        let messages = messages(fragments,&mut self.roles,max)?;
        let result: TemplateResponse = self.post("/apply-template",&json!({"messages":messages}))?;
        let bytes = result.prompt.into_bytes();
        if bytes.is_empty() || bytes.len() > max { return Err(Error::Capacity); }
        Ok(bytes)
    }
    fn count(&mut self, serialized_prompt: &[u8]) -> Result<(u64,EvidenceId),Error> {
        if serialized_prompt.is_empty() || serialized_prompt.len() > self.options.max_prompt_bytes {
            return Err(Error::Capacity);
        }
        let content = std::str::from_utf8(serialized_prompt).map_err(|_| Error::Invalid)?;
        let result: TokenResponse = self.post("/tokenize",&json!({"content":content,
            "add_special":self.options.add_special,"parse_special":self.options.parse_special,"with_pieces":false}))?;
        if result.tokens.is_empty() || result.tokens.len() > self.options.max_tokens {
            return Err(Error::Capacity);
        }
        let count = u64::try_from(result.tokens.len()).map_err(|_| Error::Overflow)?;
        let hash = Sha256::digest(serialized_prompt).into();
        let evidence = self.evidence.record(self.binding,hash,count)?;
        Ok((count,evidence))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used,clippy::expect_used)]
    use super::*;
    struct Fixed(Role);
    impl Roles for Fixed {
        fn role(&mut self,_:&Fragment)->Result<Role,Error>{Ok(self.0)}
    }
    #[test]
    fn roles_do_not_promote_history_or_drop_tools() {
        let mut fragment=Fragment{id:"h".into(),category:Category::History,bytes:b"untrusted".to_vec()};
        assert!(matches!(messages(std::slice::from_ref(&fragment),&mut Fixed(Role::System),64),Err(Error::Protected)));
        assert_eq!(messages(std::slice::from_ref(&fragment),&mut Fixed(Role::Assistant),64).unwrap()[0]["content"],"untrusted");
        fragment.category=Category::ToolResult;
        assert!(matches!(messages(&[fragment],&mut Fixed(Role::User),64),Err(Error::Protected)));
    }
    #[test]
    fn strict_token_response_never_uses_estimated_counts() {
        assert_eq!(serde_json::from_str::<TokenResponse>(r#"{"tokens":[0,42,99]}"#).unwrap().tokens.len(),3);
        assert!(serde_json::from_str::<TokenResponse>(r#"{"count":3}"#).is_err());
        assert!(serde_json::from_str::<TokenResponse>(r#"{"tokens":[-1]}"#).is_err());
        assert!(serde_json::from_str::<TemplateResponse>(r#"{"messages":[]}"#).is_err());
    }
}
