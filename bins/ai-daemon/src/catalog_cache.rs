//! Owner-bound offline typed catalogs. Cache is rebuildable metadata, never
//! authority for installation, credentials, permissions or runtime admission.
use ai_persistence::{LocalMarketplaceCache,MarketplaceSidecarError,marketplace_cache::{Kind,Snapshot,Hash}};
#[derive(Debug)]
pub enum Error{Cache(MarketplaceSidecarError),Missing,Invalid,Stale,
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
    /// Merge live reviewed candidates without extending the previous
    /// entries' expiry. The saved fetched time is assembly time.
    pub async fn merge_reviewed(cache:&mut LocalMarketplaceCache<'_>,expected:u64,
        candidates:&[ai_model_store::upstream::Candidate],now:u64,confirmed:bool)->Result<u64>{
        if !confirmed||now==0{return Err(Error::Invalid);}
        let owner=cache.owner();
        let prior=cache.load(Kind::Models).await?;
        if prior.as_ref().map_or(0,|p|p.generation)!=expected{return Err(Error::Stale);}
        let mut c=Catalog::new(owner,prior.as_ref().map_or(owner,|p|p.hash)).map_err(err)?;
        let mut expiry=u64::MAX;
        if let Some(p)=prior{
            if p.expired(now)||p.fetched_ms>=now{return Err(Error::Stale);}
            expiry=p.expires_ms;
            c.restore_offline(owner,0,&p.bytes,p.hash,p.fetched_ms,p.expires_ms,now).map_err(err)?;
        }
        let rev=c.merge_upstream(owner,c.revision(),candidates,now,true).map_err(err)?;
        let bytes=c.cache_bytes(owner,rev).map_err(err)?;
        let digest=ai_persistence::marketplace_cache::payload_digest(&bytes);
        Ok(cache.put(Kind::Models,expected,&bytes,digest,now,expiry.min(c.expires_ms())).await?)
    }
    /// Marks are inert owner-local UI metadata. Match both saved
    /// generations and the exact entry digest before replacing the blob.
    /// No renewal of catalog freshness or proof of installation.
    pub struct MarkEdit{
        pub catalog_generation:u64,pub catalog_hash:Hash,pub marks_generation:u64,
        pub key:ai_model_store::marketplace::Key,pub digest:Hash,pub favorite:bool,
        pub tags:Vec<String>,pub expires:u64,
    }
    pub async fn mark(cache:&mut LocalMarketplaceCache<'_>,edit:MarkEdit,now:u64,confirmed:bool)->Result<u64>{
        if !confirmed||now==0||edit.expires.checked_sub(now).is_none_or(|d|d==0||d>30*24*60*60*1000){return Err(Error::Invalid);}
        let mut r=load(cache,now).await?;
        if r.generation!=edit.catalog_generation||r.hash!=edit.catalog_hash{return Err(Error::Invalid);}
        if cache.load(Kind::ModelMarks).await?.map_or(0,|m|m.generation)!=edit.marks_generation{return Err(Error::Invalid);}
        let owner=cache.owner();
        let rev=r.catalog.mark(owner,r.catalog.revision(),&edit.key,edit.digest,edit.favorite,edit.tags,now).map_err(err)?;
        let bytes=r.catalog.marks_bytes(owner,rev).map_err(err)?;
        let hash=ai_persistence::marketplace_cache::payload_digest(&bytes);
        Ok(cache.put(Kind::ModelMarks,edit.marks_generation,&bytes,hash,now,edit.expires).await?)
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
        if !cache.matches_owner(scope.owner.as_str()){return Err(Error::Invalid);}
        let mut c=Catalog::new(scope.clone(),a.hash).map_err(err)?;
        c.restore_offline(scope,0,a.bytes,a.hash,a.fetched,a.expires,a.now).map_err(err)?;
        Ok(cache.put(Kind::Connectors,expected,a.bytes,a.hash,a.fetched,a.expires).await?)
    }
    /// Reconcile inert metadata only. Preserve unobserved and curated
    /// records, not global withdrawal from absence in a bounded search.
    pub async fn merge_registry(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool)->Result<u64>{
        merge_registry_inner(cache,scope,expected,snapshot,reviewed,now,confirmed,false).await
    }
    /// A single explicit selection is not a reconciliation of the whole
    /// search. Preserve every unrelated record, even another observed one.
    pub async fn merge_registry_selected(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool)->Result<u64>{
        if reviewed.len()!=1{return Err(Error::Invalid);}
        merge_registry_inner(cache,scope,expected,snapshot,reviewed,now,confirmed,true).await
    }
    async fn merge_registry_inner(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool,selected_only:bool)->Result<u64>{
        use ai_tool_broker::marketplace_catalog::{self as m,Filter,Key,Origin};
        if !confirmed||!cache.matches_owner(scope.owner.as_str())||now==0{return Err(Error::Invalid);}
        let entries=snapshot.cache_entries(scope,reviewed,now).map_err(|_|Error::Stale)?;
        let observed:std::collections::BTreeSet<Key>=if selected_only{
            entries.iter().map(|e|e.key.clone()).collect()
        }else{
            snapshot.records(scope).map_err(|_|Error::Invalid)?
                .map(|r|Key{id:r.connector_id(),version:r.key.version.clone()}).collect()
        };
        let prior=cache.load(Kind::Connectors).await?;
        if prior.as_ref().map_or(0,|p|p.generation)!=expected{return Err(Error::Stale);}
        let mut merged=std::collections::BTreeMap::new();
        let mut expires=snapshot.expires();
        if let Some(p)=prior{
            if p.expired(now)||p.fetched_ms>=now{return Err(Error::Stale);}
            expires=expires.min(p.expires_ms);
            let mut c=Catalog::new(scope.clone(),p.hash).map_err(err)?;
            let rev=c.restore_offline(scope,0,&p.bytes,p.hash,p.fetched_ms,p.expires_ms,now).map_err(err)?;
            let mut cursor=None;
            loop{
                let page=c.page(scope,rev,&Filter::default(),cursor.as_ref(),100,now).map_err(err)?;
                for card in page.cards{
                    let e=card.entry;
                    if e.source!=Origin::Registry||!observed.contains(&e.key){merged.insert(e.key.clone(),e);}
                }
                cursor=page.next;if cursor.is_none(){break;}
            }
        }
        for e in entries{
            if merged.contains_key(&e.key){return Err(Error::Stale);}
            merged.insert(e.key.clone(),e);
        }
        let bytes=m::encode(merged.into_values().collect()).map_err(err)?;
        let hash=ai_persistence::marketplace_cache::payload_digest(&bytes);
        Ok(cache.put(Kind::Connectors,expected,&bytes,hash,now,expires).await?)
    }
    pub async fn load(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,now:u64)->Result<Restored<Catalog>>{
        if !cache.matches_owner(scope.owner.as_str()){return Err(Error::Invalid);}
        let s=cache.load(Kind::Connectors).await?.ok_or(Error::Missing)?;
        let mut c=Catalog::new(scope.clone(),s.hash).map_err(err)?;
        c.restore_offline(scope,0,&s.bytes,s.hash,s.fetched_ms,s.expires_ms,now).map_err(err)?;
        Ok(restored(c,s))
    }
}
