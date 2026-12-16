//! One reviewed discovery object for F01 and future SDK/HTTPS route.
use super::{Error,ReviewedCatalog,Session};
use crate::{Action,mcp_discovery::{self,Snapshot,Target},mcp_legacy::Completed};
/// Consumed discovery state; no access to the wire session identifier.
pub enum Discovery { Stateless(Snapshot), Streamable2025(Completed) }
impl Discovery {
    pub fn snapshot(&self) -> &Snapshot {
        match self { Self::Stateless(s) => s, Self::Streamable2025(s) => s.snapshot() }
    }
    pub fn reviewed_digest(&self,catalog:&ReviewedCatalog)->[u8;32]{
        catalog.review_digest(self.snapshot().digest())
    }
    pub fn version(&self) -> &str {
        match self { Self::Stateless(_) => mcp_discovery::VERSION,
            Self::Streamable2025(s) => s.version().as_str() }
    }
    /// Construct the reviewed F10 catalog from the exact discovered bytes.
    /// The host reviews the selected names/actions/output projection;
    /// server annotations do not confer execution authority.
    pub fn review(&self,session:Session,target:&Target,
        specs:Vec<super::ReviewedToolSpec>,now:u64)->Result<ReviewedCatalog,Error>{
        if session.binding!=target.binding||session.protocol_revision!=self.version()
            ||specs.is_empty()||matches!(self,Self::Stateless(s) if !s.is_stateless()){
            return Err(Error::Stale);
        }
        let candidates=self.snapshot().candidates(target,now).map_err(|_|Error::Stale)?;
        for spec in &specs{
            if spec.action!=Action::Read{return Err(Error::Invalid);}
            let c=candidates.iter().find(|c|c.name==spec.name).ok_or(Error::Stale)?;
            let description=c.description.filter(|s|!s.trim().is_empty()).unwrap_or(c.name);
            let schema=self.snapshot().schema(target,c.name,c.schema_hash,now,true).map_err(|_|Error::Stale)?;
            if description!=spec.description||schema!=spec.input_schema.as_bytes(){return Err(Error::Stale);}
        }
        ReviewedCatalog::new(session,&target.manifest,specs)
    }
    #[cfg(feature="mcp-authorized-http-lab")]
    pub(super) fn profile(&self)->crate::mcp_call::Profile<'_>{
        match self{Self::Stateless(s)=>crate::mcp_call::Profile::Stateless(s),
            Self::Streamable2025(s)=>crate::mcp_call::Profile::Streamable2025(s)}
    }
}
