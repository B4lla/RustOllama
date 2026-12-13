//! Canonical saved prompt + explicitly reviewed F09 text derivatives.
//! The principal supplies actual attachment grants and holds their registry
//! and policy. This is not a file picker, decoder or network ACL authority.
use super::*;
use ai_context_engine::{attachment_context::Prepared,attachment_lifecycle::Registry,
    attachment_export::{Destination,codex::{Attachment,CodexPlan,Error as ExportError}}};
use ai_tool_broker::Policy;

/// Single-use plan; never serialize the text, raw paths or grants to IPC.
pub struct SavedAttachments<'a>{
    prompt:SavedPrompt,
    attachments:CodexPlan<'a>,
    digest:[u8;32],
    expires_ms:u64,
}
impl SavedAttachments<'_>{
    pub fn preview(&self)->&str{self.attachments.preview()}
    pub fn destination(&self)->&Destination{self.attachments.destination()}
    pub fn message_id(&self)->&MessageId{self.prompt.message_id()}
    pub fn message_sequence(&self)->u64{self.prompt.sequence()}
    pub fn digest(&self)->[u8;32]{self.digest}
    pub fn expires_ms(&self)->u64{self.expires_ms}
}
/// Freeze the complete ordered outgoing payload, not just filenames or
/// content labels. The saved message is read from the canonical chat.
#[allow(clippy::too_many_arguments)]
pub async fn prepare<'a,A:Authority,S:AnchorStore>(
    db:&mut Instance,uid:u32,expected:&ExpectedBinding,run:&mut ActiveRun<'_,A,S>,
    decoder:&Decoder,id:&MessageId,sequence:u64,attachments:&[Attachment<'a,'_>],
    registry:&Registry,resolve_destination:impl FnOnce(&TextRoute)->Result<Destination,ExportError>,
    check_read:impl FnMut(&TextRoute,&Prepared<'_>)->Result<bool,ExportError>,
    nonce:[u8;32],intent_expires:u64,mut clock:impl FnMut()->u64,
)->Result<SavedAttachments<'a>,Error>{
    let prompt=prepare_saved_prompt_until(db,uid,expected,run,decoder,id,sequence,nonce,
        intent_expires,&mut clock).await?;
    let now=clock();
    if now>=prompt.expires_ms{return Err(Error::Binding);}
    let plan=CodexPlan::prepare(run,decoder,prompt.preview(),attachments,registry,
        resolve_destination,check_read,nonce,now).map_err(|_|Error::Binding)?;
    if plan.route()!=&prompt.route||clock()>=prompt.expires_ms{return Err(Error::Binding);}
    let mut h=Sha256::new();
    h.update(b"rustollama/f01/f09/saved-attachments/v1");
    h.update(prompt.digest());
    h.update(plan.destination().endpoint);h.update(plan.destination().transport);
    h.update((plan.preview().len() as u64).to_le_bytes());h.update(plan.preview().as_bytes());
    // Bind ordering and provenance even if two distinct sources produce
    // identical reviewed plaintext. No opaque IPC path becomes authority.
    h.update((attachments.len() as u64).to_le_bytes());
    for a in attachments{
        for source in [a.fragment.original(),a.fragment.derivative()]{
            let label=source.label.as_str().as_bytes();
            h.update((label.len() as u64).to_le_bytes());h.update(label);h.update(source.hash);
        }
        h.update(a.fragment.provenance());h.update(a.fragment.revision().to_le_bytes());
    }
    let expires_ms=prompt.expires_ms;
    Ok(SavedAttachments{prompt,attachments:plan,digest:h.finalize().into(),expires_ms})
}
/// Consume both the canonical text review and all F09 approvals. Re-read
/// the exact saved message and all attachments immediately before the
/// pinned send. Failure on one derivative cannot fall back to text-only.
#[allow(clippy::too_many_arguments)]
pub async fn send<A:Authority,S:AnchorStore>(
    db:&mut Instance,uid:u32,plan:SavedAttachments<'_>,confirmation:PromptConfirmation,
    run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,registry:&Registry,current:&[Attachment<'_,'_>],
    policy:&Policy,resolve_destination:impl FnOnce(&TextRoute)->Result<Destination,ExportError>,
    check_acl:impl FnMut(&TextRoute,&Prepared<'_>)->Result<(bool,bool),ExportError>,
    timeout_ms:u64,mut clock:impl FnMut()->u64,
)->Result<Ticket,Error>{
    let now=clock();
    if !prompt_confirmation_valid(plan.digest,plan.prompt.created_ms,plan.expires_ms,now,&confirmation){
        return Err(Error::Binding);
    }
    let usage=resolve(db,uid,&plan.prompt.expected,run,decoder,&mut clock,true).await?;
    if usage.route()!=&plan.prompt.route||!prompt_allowed(&usage){return Err(Error::Binding);}
    let chat=&plan.prompt.route.binding().selection().scope.conversation;
    let saved=db.read_selected_message(uid,chat,plan.prompt.sequence,
        pg::codex::wire_v2::requests::MAX_TEXT_BYTES).await?;
    if saved.id!=plan.prompt.id||saved.role!=MessageRole::User||saved.body!=plan.prompt.body{
        return Err(Error::Binding);
    }
    let fresh=resolve(db,uid,&plan.prompt.expected,run,decoder,&mut clock,true).await?;
    let at=clock();
    if at<now||at>=plan.expires_ms||fresh.route()!=&plan.prompt.route||!prompt_allowed(&fresh){
        return Err(Error::Binding);
    }
    let review=plan.attachments.approve(policy,at,plan.expires_ms,true).map_err(|_|Error::Binding)?;
    let expiry=review.expires_ms().ok_or(Error::Binding)?.min(plan.expires_ms);
    let at=clock();
    if at>=expiry{return Err(Error::Binding);}
    let budget=timeout_ms.min(expiry-at);
    if budget==0{return Err(Error::Binding);}
    plan.attachments.send(review,run,decoder,registry,current,policy,resolve_destination,
        check_acl,budget,clock).await.map_err(|_|Error::ReconciliationRequired)
}
