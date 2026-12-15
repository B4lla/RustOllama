//! Concrete F01/F18 terminal handshake. Called by the authenticated
//! Authority implementation with the original linear F18 settlement.
//! No receipt or raw output is emitted here. Requires the canonical Instance.
use ai_persistence::Instance;
use ai_provider_gateway::{credential_broker::{Grant,host::{Clock,Error,Service,McpSettlement},
    mcp_adapter::McpOperation},credential_vault::OsStore};
use ai_tool_broker::connectors::invocation::{Output,dispatcher::f01::Reservation};

pub async fn close<B:OsStore>(service:&mut Service<B>,clock:&impl Clock,
    settlement:McpSettlement,instance:&Instance,uid:u32,r:&Reservation,
    operation:&McpOperation,grant:&Grant,expected:&Output)->Result<(),Error>{
    if ai_ipc::linux::local_uid().ok()!=Some(uid)||!operation.matches_reservation(r)||!settlement.matches(grant,operation.digest())
        ||settlement.audit()!=expected{return Err(Error::Recovery);}
    service.close_mcp_after_f01(clock,settlement,|observed|async move{
        if &observed!=expected{return Err(Error::Recovery);}
        let now=clock.now_ms()?;
        instance.verify_live_tool_scope(uid,&r.intent.scope).await.map_err(|_|Error::Recovery)?;
        instance.authoritative_connector_dispatch_terminal_check(uid,r,&observed,now)
            .await.map_err(|_|Error::Recovery)
    }).await
}
