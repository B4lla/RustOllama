//! Owner-bound offline typed catalogs. Cache is rebuildable metadata, never
//! authority for installation, credentials, permissions or runtime admission.
use ai_persistence::{LocalMarketplaceCache,MarketplaceSidecarError,marketplace_cache::{Kind,Snapshot,Hash}};
#[derive(Debug)]
pub enum Error{Cache(MarketplaceSidecarError),Missing,Invalid,
    #[cfg(feature="model-marketplace")] Model(ai_model_store::marketplace::Error),
    #[cfg(feature="credential-marketplace")] Connector(ai_tool_broker::marketplace_catalog::Error)}
impl From<MarketplaceSidecarError> for Error{fn from(e:MarketplaceSidecarError)->Self{Self::Cache(e)}}
type Result<T>=std::result::Result<T,Error>;
pub struct Acquisition<'a>{pub bytes:&'a [u8],pub hash:Hash,pub fetched:u64,pub expires:u64,pub now:u64}
fn check(a:&Acquisition<'_>)->Result<()>{
    if a.hash==[0;32]||a.fetched==0||a.fetched>a.now||a.expires<=a.fetched{return Err(Error::Invalid);}Ok(())
}
pub struct Restored<T>{pub catalog:T,pub generation:u64,pub fetched:u64,pub expires:u64,pub hash:Hash}
fn restored<T>(catalog:T,s:Snapshot)->Restored<T>{
    Restored{catalog,generation:s.generation,fetched:s.fetched_ms,expires:s.expires_ms,hash:s.hash}
}
#[cfg(feature="model-marketplace")]
pub mod models{
    use super::*;
    use ai_model_store::marketplace::Catalog;
    fn err(e:ai_model_store::marketplace::Error)->Error{Error::Model(e)}
    pub async fn import(cache:&mut LocalMarketplaceCache<'_>,expected:u64,a:Acquisition<'_>)->Result<u64>{
        check(&a)?;
        let owner=cache.owner();let mut c=Catalog::new(owner,a.hash).map_err(err)?;
        c.restore_offline(owner,0,a.bytes,a.hash,a.fetched,a.expires,a.now).map_err(err)?;
        Ok(cache.put(Kind::Models,expected,a.bytes,a.hash,a.fetched,a.expires).await?)
    }
    pub async fn load(cache:&mut LocalMarketplaceCache<'_>,now:u64)->Result<Restored<Catalog>>{
        let s=cache.load(Kind::Models).await?.ok_or(Error::Missing)?;
        let owner=cache.owner();let mut c=Catalog::new(owner,s.hash).map_err(err)?;
        c.restore_offline(owner,0,&s.bytes,s.hash,s.fetched_ms,s.expires_ms,now).map_err(err)?;
        // Expired marks are not silently refreshed. They are UI hints only.
        if let Some(m)=cache.load(Kind::ModelMarks).await?{
            if !m.expired(now)&&m.fetched_ms<=now{
                c.restore_marks(owner,c.revision(),&m.bytes,m.hash,now).map_err(err)?;
            }
        }
        Ok(restored(c,s))
    }
}
#[cfg(feature="credential-marketplace")]
pub mod connectors{
    use super::*;
    use ai_tool_broker::{Scope,marketplace_catalog::Catalog};
    fn err(e:ai_tool_broker::marketplace_catalog::Error)->Error{Error::Connector(e)}
    // Scope supplied by trusted host only. Restored metadata carries no
    // installation or connection state and trust is always Unverified.
    pub async fn import(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,a:Acquisition<'_>)->Result<u64>{
        check(&a)?;
        let mut c=Catalog::new(scope.clone(),a.hash).map_err(err)?;
        c.restore_offline(scope,0,a.bytes,a.hash,a.fetched,a.expires,a.now).map_err(err)?;
        Ok(cache.put(Kind::Connectors,expected,a.bytes,a.hash,a.fetched,a.expires).await?)
    }
    pub async fn load(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,now:u64)->Result<Restored<Catalog>>{
        let s=cache.load(Kind::Connectors).await?.ok_or(Error::Missing)?;
        let mut c=Catalog::new(scope.clone(),s.hash).map_err(err)?;
        c.restore_offline(scope,0,&s.bytes,s.hash,s.fetched_ms,s.expires_ms,now).map_err(err)?;
        Ok(restored(c,s))
    }
}
