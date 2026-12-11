//! Windows process-owned offline browser session over inherited pipes.
//! No public endpoint, persistent owner mapping, or authentication claim.
use ai_context_engine::{Binding,Budget,browser_session::BrowserContext};
use ai_domain::{ConversationId,OwnerId,WorkspaceId};
use ai_ipc::browser::{self,Code,Operation,Reply};
use ai_tool_broker::{Scope,web_policy::browser::{local_view::digest,reviewed::workbench::Workbench}};
use std::io::{self,Read,Write};

pub fn run(mut input: impl Read, mut output: impl Write) -> Result<(),Box<dyn std::error::Error>> {
    let scope=Scope { owner:OwnerId::parse("owned-windows-lab")?,
        workspace:WorkspaceId::parse("owned-browser")?,project:None,
        conversation:Some(ConversationId::parse("owned-session")?) };
    let mut workbench=Workbench::new(scope.clone());
    let mut context=BrowserContext::new(scope.clone(),Binding {
        model:digest(b"owned-browser-no-model"),tokenizer:digest(b"owned-browser-no-tokenizer"),
        template_and_tools:digest(b"owned-browser-no-template")
    },Budget {window:4096,output_reserve:512,margin:128},Vec::new())?;
    let mut attached=false;
    let mut last_sequence=0;
    // Attach + up to 512 commands + a reserved final detach frame.
    for slot in 0..514 {
        let Some(request)=browser::read_owned_request(&mut input)? else {return Ok(());};
        let op=browser::validate_request(&request)?;
        if slot == 513 && op != Operation::Close {
            return Err(io::Error::other("owned request limit reached").into());
        }
        let mut close=false;
        let result=if !attached {
            if op!=Operation::Attach || request.session!="owned-session" {
                Err(io::Error::other("invalid owned attach"))
            } else {
                attached=true;
                last_sequence=request.sequence;
                Ok((0,br#"{"type":"browser_attached","mode":"owned_offline","network_authorized":false,"approval_authorized":false}"#.to_vec()))
            }
        } else if op==Operation::Attach || request.handle!=1 || request.sequence<=last_sequence {
            Err(io::Error::other("invalid owned request"))
        } else {
            last_sequence=request.sequence;
            let result=crate::browser_operations::apply(&mut workbench,&mut context,&scope,op,&request);
            close=result.is_ok() && op==Operation::Close;
            result
        };
        let reply=match result {
            Ok((revision,data))=>Reply{version:browser::VERSION,sequence:request.sequence,code:Code::Ok as i32,handle:1,revision,data},
            Err(_)=>Reply{version:browser::VERSION,sequence:request.sequence,code:Code::Unavailable as i32,handle:0,revision:0,data:Vec::new()}
        };
        browser::write_owned_reply(&mut output,&reply)?;
        if close {return Ok(());}
    }
    Ok(())
}
