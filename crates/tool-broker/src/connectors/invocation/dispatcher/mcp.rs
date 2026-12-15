//! Narrow MCP SDK boundary for the authorized dispatcher. The host supplies
//! a negotiated, authenticated rmcp session adapter. No wire codec, network,
//! OAuth, credentials, SDK version claim or automatic connection here.
use super::{Invocation, Report, Transport, TransportError};
pub use output::{FieldKind, FieldRule};
mod output;
pub mod router;
pub mod service;
#[cfg(feature = "mcp-authorized-http-lab")]
pub mod remote;
#[cfg(feature = "mcp-stdio-lab")]
pub mod stdio;
use crate::{connectors::Binding, toolset::ToolKey};
use crate::connectors::invocation::{MAX_OUTPUT_BYTES, Outcome};
use ai_domain::EvidenceId;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_TOOLS: usize = 256;
const MAX_CALLS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Invalid, Limit, Stale, Closed }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub binding: Binding,
    /// Host-generated unique connection incarnation, not the wire session id.
    pub incarnation: [u8;32],
    /// Exact host-reviewed negotiated revision; not selected by this module.
    pub protocol_revision: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub key: ToolKey,
    pub schema_sha256: [u8;32],
    /// Host-reviewed output schema, restricted to the supported subset.
    pub output_schema: Option<String>,
    /// Explicit host-reviewed disclosure allowlist. Empty is default deny.
    pub consumer_fields: Vec<FieldRule>,
}
/// SDK adapter maps this to exactly one tools/call, with the approved name
/// and arguments, no resource callbacks, sampling, elicitation or task replay.
pub struct Call<'a> {
    pub session: &'a Session,
    pub request_id: [u8;32],
    pub name: &'a str,
    pub arguments: &'a str,
    pub deadline_ms: u64,
    pub max_output_bytes: usize,
    checkpoint: &'a mut dyn FnMut() -> bool,
}
impl Call<'_> {
    pub fn checkpoint(&mut self) -> bool { (self.checkpoint)() }
    /// A transport wrapper may only tighten the deadline and add a sticky
    /// stop predicate. The original dispatcher checkpoint is never replaced.
    pub fn with_fence<T>(&mut self, deadline: u64, additional: impl FnMut()->bool,
        execute: impl FnOnce(Call<'_>)->Result<T,Error>)->Result<T,Error>{
        self.with_limits(deadline,self.max_output_bytes,additional,execute)
    }
    /// A more restrictive upstream grant may lower both deadline and output
    /// size before the SDK starts. Neither limit can be widened.
    pub fn with_limits<T>(&mut self,deadline:u64,max_output_bytes:usize,
        mut additional:impl FnMut()->bool,
        execute:impl FnOnce(Call<'_>)->Result<T,Error>)->Result<T,Error>{
        if deadline==0||deadline>self.deadline_ms||max_output_bytes==0
            ||max_output_bytes>self.max_output_bytes{return Err(Error::Stale);}
        let mut denied=false;
        let original=&mut *self.checkpoint;
        let mut check=||{
            if denied||!additional()||!original()||!additional(){denied=true;false}else{true}
        };
        if !check(){return Err(Error::Stale);}
        let result=execute(Call{session:self.session,request_id:self.request_id,name:self.name,
            arguments:self.arguments,deadline_ms:deadline,max_output_bytes,
            checkpoint:&mut check});
        if !check(){return Err(Error::Stale);}
        result
    }
}
pub enum ReplyKind {
    /// isError is application-level failure, not proof of no side effect.
    Result { is_error: bool, output: Vec<u8> },
    /// RPC error, EOF, cancellation, timeout, malformed or unsupported reply.
    Uncertain,
}
pub struct Reply {
    pub incarnation: [u8;32],
    pub request_id: [u8;32],
    pub kind: ReplyKind,
    /// Trusted local evidence, never copied from server-provided identifiers.
    pub evidence: EvidenceId,
    /// Host-observed terminal cleanup/effects resolution, NOT server assertion.
    pub effects_resolved: bool,
}
/// Implement against the selected rmcp release only after F01/F05/F12 gates.
/// Enforce deadline with actual I/O, bounded decoding, cancellation and egress.
/// On errors never retry and never translate a server error into clean failure.
pub trait SdkSession {
    fn live(&self) -> Result<Session, Error>;
    fn call_once(&mut self, call: Call<'_>) -> Result<Reply, Error>;
    /// Best effort cancellation and quarantine/close; no guarantee of cleanup.
    fn quarantine(&mut self, request_id: [u8;32]);
    /// Best-effort closure outside a call. A zero id signals session-wide
    /// quarantine, not a wire request id. Concrete adapters must close I/O.
    fn close(&mut self) { self.quarantine([0;32]); }
}
pub struct McpTransport<S> {
    sdk: S,
    session: Session,
    tools: BTreeMap<ToolKey,VerifiedTool>,
    used: BTreeSet<[u8;32]>,
    closed: bool,
}
struct VerifiedTool {
    input: [u8;32],
    output: Option<crate::schema::Schema>,
    fields: Vec<FieldRule>,
}
fn valid_part(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s != "." && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
impl<S: SdkSession> McpTransport<S> {
    /// Catalog must be verified by the host from the negotiated SDK discovery.
    /// No implicit grant and no auto-exposure by discovery.
    pub fn new(mut sdk: S, expected: Session, tools: Vec<Tool>) -> Result<Self, Error> {
        let validated = (|| {
        if expected.incarnation == [0;32] || !valid_part(&expected.protocol_revision)
            || sdk.live()? != expected { return Err(Error::Stale); }
        if tools.len() > MAX_TOOLS { return Err(Error::Limit); }
        let mut verified = BTreeMap::new();
        let mut names = BTreeSet::new();
        for tool in tools {
            let k = &tool.key;
            if k.connector != expected.binding.key.connector || k.account != expected.binding.key.account
                || ![&k.connector,&k.account,&k.name,&k.version].iter().all(|v| valid_part(v))
                || tool.schema_sha256 == [0;32] { return Err(Error::Invalid); }
            if !names.insert(tool.key.name.clone()) { return Err(Error::Invalid); }
            let output_schema = tool.output_schema.as_deref().map(crate::schema::Schema::parse)
                .transpose().map_err(|_| Error::Invalid)?;
            output::validate_fields(&tool.consumer_fields, output_schema.is_some()).map_err(|_| Error::Invalid)?;
            if verified.insert(tool.key,VerifiedTool { input:tool.schema_sha256, output:output_schema,
                fields:tool.consumer_fields }).is_some() { return Err(Error::Invalid); }
        }
        Ok(verified)
        })();
        match validated {
            Ok(verified) => Ok(Self { sdk, session: expected, tools: verified, used: BTreeSet::new(), closed: false }),
            Err(error) => { sdk.close(); Err(error) }
        }
    }
    pub fn is_closed(&self) -> bool { self.closed }
    /// Called by the host on discovery change, auth expiry or disconnect.
    /// Create a freshly negotiated instance to use a changed catalog.
    pub fn invalidate(&mut self) {
        if !self.closed { self.closed = true; self.sdk.close(); }
    }
    fn fail(&mut self, id: [u8;32]) -> Result<Report, TransportError> {
        if !self.closed { self.closed = true; self.sdk.quarantine(id); }
        Err(TransportError)
    }
}
impl<S: SdkSession> Transport for McpTransport<S> {
    fn invoke(&mut self, mut call: Invocation<'_>) -> Result<Report, TransportError> {
        if self.closed { return Err(TransportError); }
        let id = call.fingerprint();
        if self.used.len() >= MAX_CALLS || id == [0;32] || self.used.contains(&id)
            || call.binding() != &self.session.binding
            || self.sdk.live().ok().as_ref() != Some(&self.session)
            || self.tools.get(call.key()).is_none_or(|tool| tool.input != call.schema_sha256())
            || <[u8;32]>::from(Sha256::digest(call.canonical_arguments().as_bytes())) != call.arguments_sha256()
            || call.deadline_ms() == 0 {
            return self.fail(id);
        }
        if !call.checkpoint() { return self.fail(id); }
        self.used.insert(id);
        let reply = self.sdk.call_once(Call { session: &self.session, request_id: id,
            name: &call.key.name, arguments: call.canonical_arguments,
            deadline_ms: call.deadline_ms, max_output_bytes: MAX_OUTPUT_BYTES,
            checkpoint: &mut *call.checkpoint });
        let Ok(reply) = reply else { return self.fail(id); };
        if !call.checkpoint() || reply.request_id != id || reply.incarnation != self.session.incarnation
            || self.sdk.live().ok().as_ref() != Some(&self.session)
            || !reply.effects_resolved { return self.fail(id); }
        match reply.kind {
            ReplyKind::Result { is_error, output } if output.len() <= MAX_OUTPUT_BYTES => {
                // A failed tool result alone never implies resolved effects.
                // This branch requires the independent host cleanup observation above.
                let Some(tool) = self.tools.get(call.key()) else { return self.fail(id); };
                let Ok((metadata,result)) = output::project_with_fields(&output, is_error, tool.output.as_ref(), &tool.fields)
                    else { return self.fail(id); };
                Ok(Report { result, outcome: if is_error { Outcome::FailedClean } else { Outcome::Completed },
                    output: metadata, evidence: reply.evidence, effects_resolved: true })
            }
            _ => self.fail(id),
        }
    }
    fn quarantine(&mut self, fingerprint: [u8;32]) {
        if !self.closed { let _ = self.fail(fingerprint); }
    }
}


/// Explicit local review input, not a deserialized server authorization.
pub struct ReviewedToolSpec {
    pub name: String,
    pub description: String,
    pub action: crate::Action,
    pub input_schema: String,
    pub output_schema: Option<String>,
    pub consumer_fields: Vec<FieldRule>,
}

/// One reviewed discovery snapshot tied to the exact negotiated session and
/// manifest. Input schema bytes are shared with F10 without normalization.
pub struct ReviewedCatalog {
    session: Session,
    transport_kind: crate::connectors::Transport,
    descriptors: Vec<crate::toolset::ToolDescriptor>,
    inputs: BTreeMap<ToolKey, String>,
    tools: Vec<Tool>,
}
impl ReviewedCatalog {
    pub fn new(session: Session, manifest: &crate::connectors::Manifest,
        specs: Vec<ReviewedToolSpec>) -> Result<Self, Error> {
        if session.incarnation == [0;32] || !valid_part(&session.protocol_revision)
            || !valid_part(&manifest.connector) || !valid_part(&manifest.version)
            || !valid_part(&session.binding.key.account)
            || manifest.connector != session.binding.key.connector
            || manifest.manifest_sha256 == [0;32]
            || manifest.manifest_sha256 != session.binding.manifest_sha256
            || session.binding.target_sha256 == [0;32] || session.binding.policy_revision == 0 {
            return Err(Error::Invalid);
        }
        if specs.len() > MAX_TOOLS { return Err(Error::Limit); }
        let mut descriptors = Vec::new();
        let mut inputs = BTreeMap::new();
        let mut tools = Vec::new();
        let mut bytes = 0usize;
        for spec in specs {
            if !valid_part(&spec.name) || spec.description.trim().is_empty()
                || spec.description.len() > 512 || spec.description.chars().any(char::is_control) {
                return Err(Error::Invalid);
            }
            bytes = bytes.checked_add(spec.input_schema.len()).and_then(|n|
                n.checked_add(spec.output_schema.as_ref().map_or(0, String::len)))
                .ok_or(Error::Limit)?;
            if bytes > 2 * 1024 * 1024 { return Err(Error::Limit); }
            let input = crate::schema::Schema::parse(&spec.input_schema).map_err(|_| Error::Invalid)?;
            let output = spec.output_schema.as_deref().map(crate::schema::Schema::parse)
                .transpose().map_err(|_| Error::Invalid)?;
            output::validate_fields(&spec.consumer_fields, output.is_some()).map_err(|_| Error::Invalid)?;
            let key = ToolKey { connector: manifest.connector.clone(),
                account: session.binding.key.account.clone(), name: spec.name,
                version: manifest.version.clone() };
            if inputs.insert(key.clone(), spec.input_schema).is_some() { return Err(Error::Invalid); }
            let digest = input.sha256();
            descriptors.push(crate::toolset::ToolDescriptor { key: key.clone(),
                description: spec.description, schema_sha256: digest, action: spec.action });
            tools.push(Tool { key, schema_sha256: digest, output_schema: spec.output_schema,
                consumer_fields: spec.consumer_fields });
        }
        Ok(Self { session, transport_kind: manifest.transport, descriptors, inputs, tools })
    }
    /// Binds the exact locally reviewed output policy to the persisted
    /// discovery, without persisting result data or the SDK session ID.
    /// Deterministic across descriptor ordering and remounts.
    pub fn review_digest(&self,discovery:[u8;32])->[u8;32]{
        fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_be_bytes());h.update(b);}
        let mut h=Sha256::new();
        h.update(b"rustollama-mcp-reviewed-catalog-v1");h.update(discovery);
        field(&mut h,self.session.protocol_revision.as_bytes());
        let mut tools:Vec<_>=self.tools.iter().collect();
        tools.sort_by(|a,b|a.key.cmp(&b.key));
        h.update((tools.len() as u64).to_be_bytes());
        for t in tools{
            for s in [&t.key.connector,&t.key.account,&t.key.name,&t.key.version]{
                field(&mut h,s.as_bytes());
            }
            h.update(t.schema_sha256);
            // The descriptor and Tool are constructed in one private
            // constructor; the descriptor's reviewed action is included.
            if let Some(d)=self.descriptors.iter().find(|d|d.key==t.key){
                field(&mut h,d.description.as_bytes());
                h.update([match d.action{
                    crate::Action::Read=>1,crate::Action::Write=>2,crate::Action::Execute=>3,
                    crate::Action::Network=>4,crate::Action::Credential=>5,crate::Action::Delete=>6,
                    crate::Action::GitMutation=>7,crate::Action::Install=>8,
                }]);
            }
            match &t.output_schema{
                Some(s)=>{h.update([1]);field(&mut h,s.as_bytes());}
                None=>h.update([0]),
            }
            let mut fields:Vec<_>=t.consumer_fields.iter().collect();
            fields.sort_by(|a,b|a.name.cmp(&b.name));
            h.update((fields.len() as u64).to_be_bytes());
            for rule in fields{
                field(&mut h,rule.name.as_bytes());
                match rule.kind{
                    FieldKind::Bool=>h.update([1]),
                    FieldKind::Integer{min,max}=>{h.update([2]);h.update(min.to_be_bytes());h.update(max.to_be_bytes());}
                }
            }
        }
        h.finalize().into()
    }
    pub fn session(&self) -> &Session { &self.session }
    pub fn transport_kind(&self) -> crate::connectors::Transport { self.transport_kind }
    pub fn descriptors(&self) -> &[crate::toolset::ToolDescriptor] { &self.descriptors }
    /// Host must still filter grants and use a registry handle to expose bytes.
    pub fn input_schema(&self, key: &ToolKey) -> Option<&str> {
        self.inputs.get(key).map(String::as_str)
    }
    pub fn transport<S: SdkSession>(&self, sdk: S) -> Result<McpTransport<S>, Error> {
        McpTransport::new(sdk, self.session.clone(), self.tools.clone())
    }
}


#[cfg(test)]
mod fence_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::connectors::{AccountKey,Environment};
    use std::cell::Cell;
    #[test]
    fn fence_cannot_extend_deadline_or_reset_denial() {
        let session=Session{binding:Binding{key:AccountKey{connector:"stripe".into(),account:"a".into()},
            manifest_sha256:[1;32],target_sha256:[2;32],environment:Environment::Test,policy_revision:1},
            incarnation:[3;32],protocol_revision:"2025-11-25".into()};
        let allowed=Cell::new(true);let original=Cell::new(0);
        let mut checkpoint=||{original.set(original.get()+1);true};
        let mut call=Call{session:&session,request_id:[4;32],name:"list",arguments:"{}",
            deadline_ms:100,max_output_bytes:1024,checkpoint:&mut checkpoint};
        assert_eq!(call.with_fence(101,||true,|_|Ok(())),Err(Error::Stale));
        assert_eq!(call.with_limits(90,1025,||true,|_|Ok(())),Err(Error::Stale));
        assert_eq!(call.with_limits(90,0,||true,|_|Ok(())),Err(Error::Stale));
        assert_eq!(original.get(),0);
        let r=call.with_limits(90,128,||allowed.get(),|mut inner|{
            assert_eq!(inner.deadline_ms,90);assert_eq!(inner.max_output_bytes,128);
            assert!(inner.checkpoint());
            allowed.set(false);assert!(!inner.checkpoint());
            allowed.set(true);assert!(!inner.checkpoint());Ok(())
        });
        assert_eq!(r,Err(Error::Stale));assert_eq!(original.get(),2);
    }
}
