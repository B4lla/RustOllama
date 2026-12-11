//! Shared in-process browser adapter. Local imports carry bytes, not filesystem commands.
use ai_context_engine::browser_session::BrowserContext;
use ai_ipc::browser::{self, Operation, Request};
use ai_tool_broker::{Scope,web_policy::browser::{local_view::RenderKind,reviewed::workbench::Workbench}};
use serde_json::{Value,json};
use std::io;
fn hex(hash:[u8;32])->String {
    use std::fmt::Write as _;
    let mut value=String::with_capacity(64);
    for b in hash {let _=write!(value,"{b:02x}");}
    value
}
pub(crate) fn apply(workbench: &mut Workbench, context: &mut BrowserContext, scope: &Scope,
    op: Operation, request: &Request) -> io::Result<(u64,Vec<u8>)> {
    let denied = || io::Error::other("browser request unavailable");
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
        Operation::Fragments => workbench.fragments(scope,rev,&request.query)?,
        Operation::Fragment => workbench.fragment(scope,rev,request.tab as usize)?,
        Operation::PreviewFrame => workbench.preview_frame(scope,rev,request.start as usize)?,
        Operation::StaticFrame => workbench.static_frame(scope,rev)?,
        Operation::SelectResult => workbench.select_result(scope,rev,request.tab as usize)?,
        Operation::ContextInventory => {
            let snapshot = context.snapshot();
            let items = context.items(scope,snapshot)?.into_iter().map(|item| json!({
                "id":item.id,"sha256":hex(item.content),"bytes":item.bytes,
                "confidentiality":"local_only","tokens":"unknown"
            })).collect::<Vec<_>>();
            json!({"schema":1,"type":"browser_context_inventory","snapshot":hex(snapshot),"items":items,
                "provider_export_authorized":false,"model_invoked":false})
        }
        Operation::Close => json!({"type":"browser_detached"}),
        _ => {
            let next = match op {
                Operation::OpenTab => workbench.open_tab(scope,rev)?,
                Operation::SelectTab => workbench.select_tab(scope,rev,request.tab)?,
                Operation::CloseTab => workbench.close_tab(scope,rev,request.tab)?,
                Operation::Back => workbench.back(scope,rev)?,
                Operation::Reset => workbench.close(scope,rev)?,
                Operation::Forward => workbench.forward(scope,rev)?,
                Operation::ImportLocal | Operation::ReloadLocal => {
                    let kind = RenderKind::from_label(&request.render_kind).ok_or_else(denied)?;
                    if op == Operation::ImportLocal {
                        workbench.import_local(scope,rev,&request.relative_path,kind,&request.receipt,&request.sha256)?
                    } else {
                        workbench.reload_local(scope,rev,&request.relative_path,kind,&request.receipt,&request.sha256)?
                    }
                }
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
}
