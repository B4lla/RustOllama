//! Principal-local intent builder. Derive request correlation and obtain
//! the actual credential reference from the runtime, not from IPC.
use ai_domain::{EvidenceId,JobId};
use ai_provider_gateway::{Billing,Mode,credential_broker::{self as broker,Access,CredentialRef,Job,Limits,Live,NativeOperation,Node,Operation,
    native_adapter::{HostObservation,Surface},host::{Clock,codex_runner::{Intent,Error as RunnerError}}},
    lifecycle::process::turn_driver::{self,Request}};
use sha2::{Digest,Sha256};

#[derive(Debug)]
pub enum Error { Review,Entropy,Clock(broker::host::Error),Runner(RunnerError) }

/// Request/limits come from trusted local policy, not arbitrary model text.
pub struct Input{
    pub request:Request,
    pub text:String,
    pub job:JobId,
    pub node:Node,
    pub job_revision:broker::Hash,
    pub fence:u64,
    pub deadline_ms:u64,
    pub limits:Limits,
    pub max_tokens:u64,
}
impl Input{
    /// Replace the prompt only with the exact reviewed attachment preview.
    /// The broker and F01 transaction subsequently hash/persist these same
    /// bytes; no hidden append after grant issuance.
    pub fn with_confirmed_attachments(mut self,preview:crate::codex_attachments::Preview,
        digest:broker::Hash,confirmed:bool)->Result<Self,crate::codex_attachments::Error>{
        self.text=preview.confirm(digest,confirmed)?;
        Ok(self)
    }
}
pub struct Review{
    pub live:Live,
    pub host:HostObservation,
    pub grant_evidence:EvidenceId,
    pub completion_evidence:EvidenceId,
}
pub trait Authority{
    /// Must verify authenticated local peer, active job, profile/official
    /// surface, permissions, distribution and no-extra-cost policy.
    /// A reserved incarnation is not a running child.
    fn review(&mut self,request:&Request,access:&Access,session:broker::Hash,now:u64)
        ->impl std::future::Future<Output=Result<Review,Error>>+'_ ;
}
pub(crate) async fn build(input:Input,credential:CredentialRef,authority:&mut impl Authority,
    clock:&impl Clock)->Result<Intent,Error>{
    let now=clock.now_ms().map_err(Error::Clock)?;
    let selection=&input.request.selection;
    let binding=input.request.segment.thread.binding();
    let deadline=input.deadline_ms.min(selection.expires_ms)
        .min(selection.snapshot.valid_until_ms).min(input.request.negotiated.valid_until_ms)
        .min(input.request.access.expires_at_ms);
    if input.text.trim().is_empty()||input.text.contains('\0')||input.text.len()>65_536
        ||deadline<=now||deadline.saturating_sub(now)>60_000
        ||input.fence==0||input.job_revision==[0;32]||input.node.id==[0;32]
        ||input.node.epoch==0||input.node.certificate_spki==[0;32]
        ||!(1..=1_000_000).contains(&input.max_tokens)
        ||!(1..=8*1024*1024).contains(&input.limits.max_result_bytes)
        ||input.limits.effect_ms==0||input.limits.effect_ms>deadline-now
        ||credential.account!=selection.snapshot.key||credential.generation!=selection.generation
        ||credential.service!=broker::Service::NativeProvider||credential.id==[0;32]
        ||selection.snapshot.billing!=Billing::Subscription||binding.selection().mode!=Mode::NativeAgent
        ||!selection.confirmed||!input.request.capture_response
        ||binding.revalidate(&selection.snapshot,&input.request.negotiated,now).is_err(){
        return Err(Error::Review);
    }
    let digest:broker::Hash=Sha256::digest(input.text.as_bytes()).into();
    let session=turn_driver::session_digest(&input.request.connection,selection);
    let access=Access{node:input.node,job:Job{id:input.job,run:selection.run.clone(),
        scope:selection.scope.clone(),revision:input.job_revision,fence:input.fence,deadline_ms:deadline},
        credential,operation:Operation::Native(Box::new(NativeOperation{thread:input.request.segment.thread.clone(),
            request_sha256:digest,max_tokens:input.max_tokens})),policy_revision:selection.policy,limits:input.limits};
    let reviewed=authority.review(&input.request,&access,session,now).await?;
    let after=clock.now_ms().map_err(Error::Clock)?;
    if after<now||after>=deadline||reviewed.live.observed_ms<now||reviewed.host.observed_ms<now
        ||reviewed.live.observed_ms>after||reviewed.host.observed_ms>after
        ||reviewed.live.valid_until_ms<deadline||reviewed.host.valid_until_ms<deadline
        ||reviewed.live.access!=access||reviewed.host.surface!=Surface::CodexAppServer
        ||reviewed.host.session!=session||reviewed.host.request_sha256!=digest{
        return Err(Error::Review);
    }
    let mut nonce=[0u8;32];
    getrandom::fill(&mut nonce).map_err(|_|Error::Entropy)?;
    if nonce==[0;32]{return Err(Error::Entropy);}
    let intent=Intent{request:input.request,access,live:reviewed.live,host:reviewed.host,text:input.text,
        grant_evidence:reviewed.grant_evidence,completion_evidence:reviewed.completion_evidence,nonce,confirmed:true};
    intent.validate().map_err(Error::Runner)?;
    Ok(intent)
}
