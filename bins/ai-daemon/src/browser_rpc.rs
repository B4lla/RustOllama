//! Trusted host dispatch for the separate same-UID browser endpoint.
//! Importing a receipt is an inert viewing operation, not approval of any
//! network, model use, filesystem access or external export.
use crate::browser_host::{BrowserHost, SessionHandle};
use ai_context_engine::{Binding, Budget};
use ai_domain::SessionId;
use ai_ipc::browser::{self, Code, Operation, Reply, Request};
use ai_persistence::Instance;
use serde_json::{Value, json};
use std::io;

pub struct BrowserRpc {
    host: BrowserHost,
    binding: Binding,
    budget: Budget,
}
impl BrowserRpc {
    /// Configuration is supplied by the trusted host, not the wire client.
    pub fn new(binding: Binding, budget: Budget) -> Self {
        Self { host: BrowserHost::default(), binding, budget }
    }

    /// The same registry must be used by the local inference supervisor.
    pub fn host_mut(&mut self) -> &mut BrowserHost { &mut self.host }

    pub async fn dispatch(&mut self, db: &Instance, uid: u32, request: Request, now: u64) -> Reply {
        let sequence = request.sequence;
        let result = self.apply(db, uid, request, now).await;
        match result {
            Ok((handle, revision, data)) if data.len() <= browser::MAX_FRAME - 128 =>
                Reply { version: browser::VERSION, sequence, code: Code::Ok as i32, handle, revision, data },
            _ => Reply { version: browser::VERSION, sequence, code: Code::Unavailable as i32,
                handle:0, revision:0, data:Vec::new() },
        }
    }

    async fn apply(&mut self, db: &Instance, uid: u32, request: Request, now: u64)
        -> io::Result<(u64,u64,Vec<u8>)> {
        let denied = || io::Error::other("browser request unavailable");
        let op = browser::validate_request(&request).map_err(|_| denied())?;
        if op == Operation::Attach {
            let session = SessionId::parse(&request.session).map_err(|_| denied())?;
            let handle = self.host.open(db, uid, &session, self.binding, self.budget, Vec::new(), now).await?;
            return Ok((handle.wire(),0,serde_json::to_vec(&json!({"type":"browser_attached","network_authorized":false,"approval_authorized":false}))?));
        }
        let handle = SessionHandle::from_wire(request.handle);
        let (revision, data) = self.host.with_rpc(db,uid,handle,now,request.sequence, |workbench,context,scope| {
            let current = workbench.revision();
            // Tabs is a read-only resynchronization operation; mutations
            // and page/context reads require the exact last known revision.
            if op != Operation::Tabs && request.revision != current { return Err(denied()); }
            let rev = current;
            let value: Value = match op {
                Operation::Tabs => workbench.tabs_view(scope, rev)?,
                Operation::Page => workbench.page(scope,rev,request.start as usize,request.count as usize)?,
                Operation::Excerpt => workbench.excerpt(scope,rev,request.start as usize,request.count as usize)?,
                Operation::Find => workbench.find_source(scope,rev,&request.query)?,
                Operation::SelectResult => workbench.select_result(scope,rev,request.tab as usize)?,
                Operation::ContextInventory => {
                    let snapshot = context.snapshot();
                    let items = context.items(scope,snapshot)?.into_iter().map(|item| json!({
                        "id":item.id,"sha256":item.content,"bytes":item.bytes,
                        "confidentiality":"local_only","tokens":"unknown"
                    })).collect::<Vec<_>>();
                    json!({"type":"browser_context_inventory","snapshot":snapshot,"items":items,
                        "provider_export_authorized":false,"model_invoked":false})
                }
                Operation::Close => json!({"type":"browser_detached"}),
                _ => {
                    let next = match op {
                        Operation::OpenTab => workbench.open_tab(scope,rev)?,
                        Operation::SelectTab => workbench.select_tab(scope,rev,request.tab)?,
                        Operation::CloseTab => workbench.close_tab(scope,rev,request.tab)?,
                        Operation::Back => workbench.back(scope,rev)?,
                        Operation::Forward => workbench.forward(scope,rev)?,
                        Operation::ImportPage => workbench.import_page(scope,rev,&request.receipt,&request.sha256)?,
                        Operation::ImportSearch => workbench.import_search(scope,rev,&request.receipt,&request.sha256)?,
                        Operation::ReloadPage => workbench.reload_page(scope,rev,&request.receipt,&request.sha256)?,
                        Operation::ReloadSearch => workbench.reload_search(scope,rev,&request.receipt,&request.sha256)?,
                        Operation::OpenResult => workbench.open_result_page(scope,rev,request.tab as usize,&request.receipt,&request.sha256)?,
                        _ => return Err(denied()),
                    };
                    workbench.tabs_view(scope,next)?
                }
            };
            let data = serde_json::to_vec(&value)?;
            if data.len() > browser::MAX_FRAME - 128 { return Err(denied()); }
            Ok((workbench.revision(),data))
        }).await?;
        if op == Operation::Close { self.host.close(db,uid,handle,now).await?; }
        Ok((handle.wire(),revision,data))
    }
}
