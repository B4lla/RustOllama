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
fn check_replacement(prior:Option<&Snapshot>,now:u64,replace_expired:bool)->Result<()>{
    match prior{
        Some(p) if p.fetched_ms<now&&p.expired(now)==replace_expired=>Ok(()),
        None if !replace_expired=>Ok(()),
        _=>Err(Error::Stale),
    }
}
/// Re-read committed inert metadata. On mismatch, do not report a saved
/// catalog or automatically repeat the potentially committed write.
async fn put_checked(cache:&mut LocalMarketplaceCache<'_>,kind:Kind,expected:u64,bytes:&[u8],
    hash:Hash,fetched:u64,expires:u64)->Result<u64>{
    let next=cache.put(kind,expected,bytes,hash,fetched,expires).await?;
    let actual=cache.load(kind).await?.ok_or(Error::Stale)?;
    if next!=expected.checked_add(1).ok_or(Error::Invalid)?||actual.generation!=next
        ||actual.hash!=hash||actual.fetched_ms!=fetched||actual.expires_ms!=expires||actual.bytes!=bytes{
        return Err(Error::Stale);
    }
    Ok(next)
}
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
        merge_reviewed_inner(cache,expected,candidates,now,confirmed,false).await
    }
    pub async fn replace_expired_reviewed(cache:&mut LocalMarketplaceCache<'_>,expected:u64,
        candidates:&[ai_model_store::upstream::Candidate],now:u64,confirmed:bool)->Result<u64>{
        merge_reviewed_inner(cache,expected,candidates,now,confirmed,true).await
    }
    async fn merge_reviewed_inner(cache:&mut LocalMarketplaceCache<'_>,expected:u64,
        candidates:&[ai_model_store::upstream::Candidate],now:u64,confirmed:bool,replace_expired:bool)->Result<u64>{
        if !confirmed||now==0{return Err(Error::Invalid);}
        let owner=cache.owner();
        let prior=cache.load(Kind::Models).await?;
        if prior.as_ref().map_or(0,|p|p.generation)!=expected{return Err(Error::Stale);}
        check_replacement(prior.as_ref(),now,replace_expired)?;
        let mut c=Catalog::new(owner,prior.as_ref().map_or(owner,|p|p.hash)).map_err(err)?;
        let mut expiry=u64::MAX;
        if let Some(p)=prior{
            if p.fetched_ms>=now{return Err(Error::Stale);}
            // Validate even an expired snapshot before replacing it.
            c.restore_offline(owner,0,&p.bytes,p.hash,p.fetched_ms,p.expires_ms,now).map_err(err)?;
            if replace_expired{c=Catalog::new(owner,p.hash).map_err(err)?;}
            else{expiry=p.expires_ms;}
        }
        let rev=c.merge_upstream(owner,c.revision(),candidates,now,true).map_err(err)?;
        let bytes=c.cache_bytes(owner,rev).map_err(err)?;
        let digest=ai_persistence::marketplace_cache::payload_digest(&bytes);
        put_checked(cache,Kind::Models,expected,&bytes,digest,now,expiry.min(c.expires_ms())).await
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
        let prior=cache.load(Kind::Connectors).await?;
        if prior.as_ref().map_or(0,|p|p.generation)!=expected{return Err(Error::Stale);}
        if let Some(p)=prior{
            let rev=c.revision();
            // The import must preserve prior negative observations even
            // when replacing the catalog with unrelated content.
            let mut old=Catalog::new(scope.clone(),p.hash).map_err(err)?;
            old.restore_offline(scope,0,&p.bytes,p.hash,p.fetched_ms,p.expires_ms,a.now).map_err(err)?;
            let mut blocks=old.registry_blocks(scope).map_err(err)?;
            blocks.extend(c.registry_blocks(scope).map_err(err)?);
            let mut cursor=None;let mut cards=Vec::new();
            loop{
                let page=c.page(scope,rev,&ai_tool_broker::marketplace_catalog::Filter::default(),cursor.as_ref(),100,a.now).map_err(err)?;
                cards.extend(page.cards.into_iter().map(|card|card.entry));
                cursor=page.next;if cursor.is_none(){break;}
            }
            let bytes=ai_tool_broker::marketplace_catalog::encode_with_registry_blocks(cards,blocks).map_err(err)?;
            let hash=ai_persistence::marketplace_cache::payload_digest(&bytes);
            return put_checked(cache,Kind::Connectors,expected,&bytes,hash,a.fetched,a.expires).await;
        }
        put_checked(cache,Kind::Connectors,expected,a.bytes,a.hash,a.fetched,a.expires).await
    }
    /// Reconcile inert metadata only. Preserve unobserved and curated
    /// records, not global withdrawal from absence in a bounded search.
    pub async fn merge_registry(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool)->Result<u64>{
        merge_registry_inner(cache,scope,expected,snapshot,reviewed,now,confirmed,false,false).await
    }
    /// A single explicit selection is not a reconciliation of the whole
    /// search. Preserve every unrelated record, even another observed one.
    pub async fn merge_registry_selected(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool)->Result<u64>{
        if reviewed.len()!=1{return Err(Error::Invalid);}
        merge_registry_inner(cache,scope,expected,snapshot,reviewed,now,confirmed,true,false).await
    }
    /// Explicit replacement of an expired cache with a newly reviewed
    /// selection; unrelated expired cards are omitted, not re-dated.
    pub async fn replace_expired_registry(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool)->Result<u64>{
        if reviewed.len()!=1{return Err(Error::Invalid);}
        merge_registry_inner(cache,scope,expected,snapshot,reviewed,now,confirmed,true,true).await
    }
    async fn merge_registry_inner(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        snapshot:&ai_tool_broker::registry_sync::Snapshot,reviewed:Vec<ai_tool_broker::registry_sync::ReviewedRemote>,
        now:u64,confirmed:bool,selected_only:bool,replace_expired:bool)->Result<u64>{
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
        check_replacement(prior.as_ref(),now,replace_expired)?;
        let mut merged=std::collections::BTreeMap::new();
        let mut blocks=std::collections::BTreeSet::new();
        // Keep negative observations even for versions not currently in
        // the cached catalog. Selection-only writes preserve other cards.
        let reviewed_keys:std::collections::BTreeSet<_>=entries.iter().map(|e|e.key.clone()).collect();
        for record in snapshot.records(scope).map_err(|_|Error::Invalid)?{
            let key=Key{id:record.connector_id(),version:record.key.version.clone()};
            if record.status!=ai_tool_broker::registry_sync::Status::Active
                ||(!selected_only&&!reviewed_keys.contains(&key)){blocks.insert(key);}
        }
        let mut expires=snapshot.expires();
        if let Some(p)=prior{
            if !replace_expired{expires=expires.min(p.expires_ms);}
            let mut c=Catalog::new(scope.clone(),p.hash).map_err(err)?;
            let rev=c.restore_offline(scope,0,&p.bytes,p.hash,p.fetched_ms,p.expires_ms,now).map_err(err)?;
            blocks.extend(c.registry_blocks(scope).map_err(err)?);
            let mut cursor=None;
            loop{
                let page=c.page(scope,rev,&Filter::default(),cursor.as_ref(),100,now).map_err(err)?;
                for card in page.cards{
                    let e=card.entry;
                    if !replace_expired&&(e.source!=Origin::Registry||!observed.contains(&e.key)){merged.insert(e.key.clone(),e);}
                }
                cursor=page.next;if cursor.is_none(){break;}
            }
        }
        for e in entries{
            if merged.contains_key(&e.key){return Err(Error::Stale);}
            merged.insert(e.key.clone(),e);
        }
        // A saved reviewed card is still inert; only live exact review
        // may clear a negative observation in the authoritative consumer.
        let bytes=m::encode_with_registry_blocks(merged.into_values().collect(),blocks).map_err(err)?;
        let hash=ai_persistence::marketplace_cache::payload_digest(&bytes);
        put_checked(cache,Kind::Connectors,expected,&bytes,hash,now,expires).await
    }
    /// Persist restrictive observations from a live reconciled catalog
    /// without overwriting cards, promoting trust or extending their TTL.
    /// Caller holds the owner cache lease and has verified the live source.
    /// An expired cache requires explicit replacement that retains its blocks.
    pub async fn persist_registry_blocks(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,
        expected:u64,catalog:&Catalog,now:u64,confirmed:bool)->Result<u64>{
        use ai_tool_broker::marketplace_catalog::{self as m,Filter};
        if !confirmed||!cache.matches_owner(scope.owner.as_str())||now==0{return Err(Error::Invalid);}
        let prior=cache.load(Kind::Connectors).await?.ok_or(Error::Missing)?;
        if prior.generation!=expected||prior.fetched_ms>now{return Err(Error::Stale);}
        let mut old=Catalog::new(scope.clone(),prior.hash).map_err(err)?;
        let rev=old.restore_offline(scope,0,&prior.bytes,prior.hash,prior.fetched_ms,prior.expires_ms,now).map_err(err)?;
        let mut blocks=old.registry_blocks(scope).map_err(err)?;
        let before=blocks.len();
        blocks.extend(catalog.registry_blocks(scope).map_err(err)?);
        if blocks.len()==before{return Ok(expected);}
        let mut entries=Vec::new();let mut cursor=None;
        loop{
            let page=old.page(scope,rev,&Filter::default(),cursor.as_ref(),100,now).map_err(err)?;
            entries.extend(page.cards.into_iter().map(|c|c.entry));
            cursor=page.next;if cursor.is_none(){break;}
        }
        let bytes=m::encode_with_registry_blocks(entries,blocks).map_err(err)?;
        let hash=ai_persistence::marketplace_cache::payload_digest(&bytes);
        // Existing cache generation enforces distinct acquisition time for
        // new bytes. Keep the original expiry; no TTL renewal or resurrection.
        // Expired snapshots cannot change bytes with an acquisition timestamp
        // later than expiry, so the caller must use an explicit replacement.
        if now>=prior.expires_ms||now<=prior.fetched_ms{return Err(Error::Stale);}
        put_checked(cache,Kind::Connectors,expected,&bytes,hash,now,prior.expires_ms).await
    }
    /// Custom endpoint review uses the existing catalog implementation.
    /// The saved projection intentionally discards process-local trust.
    pub struct CustomPending{
        catalog:Catalog,review:ai_tool_broker::marketplace_catalog::custom::Review,
        generation:u64,prior_hash:Option<Hash>,owner:Hash,
    }
    impl CustomPending{
        pub fn request(&self)->&ai_tool_broker::Request{self.review.request()}
        pub fn expires_ms(&self)->u64{self.review.expires_ms()}
        pub fn entry(&self)->&ai_tool_broker::marketplace_catalog::Entry{self.review.entry()}
    }
    pub async fn preview_custom(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,expected:u64,
        draft:&ai_tool_broker::marketplace_catalog::custom::Draft,nonce:Hash,now:u64,expires:u64,
        confirmed:bool)->Result<CustomPending>{
        if !confirmed||!cache.matches_owner(scope.owner.as_str()){return Err(Error::Invalid);}
        let prior=cache.load(Kind::Connectors).await?;
        if prior.as_ref().map_or(0,|p|p.generation)!=expected{return Err(Error::Stale);}
        check_replacement(prior.as_ref(),now,false)?;
        let owner=cache.owner();
        let mut catalog=Catalog::new(scope.clone(),prior.as_ref().map_or(owner,|p|p.hash)).map_err(err)?;
        if let Some(p)=&prior{
            catalog.restore_offline(scope,0,&p.bytes,p.hash,p.fetched_ms,p.expires_ms,now).map_err(err)?;
        }
        let rev=catalog.revision();
        let review=catalog.preview_custom_remote(scope,rev,draft,nonce,now,expires,true).map_err(err)?;
        Ok(CustomPending{catalog,review,generation:expected,prior_hash:prior.map(|p|p.hash),owner})
    }
    pub async fn apply_custom(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,mut pending:CustomPending,
        policy:&ai_tool_broker::Policy,approval:ai_tool_broker::Approval,now:u64,confirmed:bool)->Result<u64>{
        if !confirmed||cache.owner()!=pending.owner||!cache.matches_owner(scope.owner.as_str()){
            return Err(Error::Invalid);
        }
        let prior=cache.load(Kind::Connectors).await?;
        if prior.as_ref().map_or(0,|p|p.generation)!=pending.generation
            ||prior.as_ref().map(|p|p.hash)!=pending.prior_hash{return Err(Error::Stale);}
        check_replacement(prior.as_ref(),now,false)?;
        let rev=pending.catalog.apply_custom_remote(scope,pending.review,policy,approval,now,true).map_err(err)?;
        let bytes=pending.catalog.cache_bytes(scope,rev).map_err(err)?;
        let hash=ai_persistence::marketplace_cache::payload_digest(&bytes);
        put_checked(cache,Kind::Connectors,pending.generation,&bytes,hash,now,pending.catalog.expires_ms()).await
    }
    pub async fn load(cache:&mut LocalMarketplaceCache<'_>,scope:&Scope,now:u64)->Result<Restored<Catalog>>{
        if !cache.matches_owner(scope.owner.as_str()){return Err(Error::Invalid);}
        let s=cache.load(Kind::Connectors).await?.ok_or(Error::Missing)?;
        let mut c=Catalog::new(scope.clone(),s.hash).map_err(err)?;
        c.restore_offline(scope,0,&s.bytes,s.hash,s.fetched_ms,s.expires_ms,now).map_err(err)?;
        Ok(restored(c,s))
    }
}

#[cfg(test)]
mod expiry_tests{
    use super::*;
    #[test]
    fn only_explicit_expired_replacement_and_no_clock_regression(){
        let prior=Snapshot{generation:1,fetched_ms:10,expires_ms:20,hash:[1;32],bytes:vec![1]};
        assert!(check_replacement(None,19,false).is_ok());
        assert!(check_replacement(None,20,true).is_err());
        assert!(check_replacement(Some(&prior),19,false).is_ok());
        assert!(check_replacement(Some(&prior),19,true).is_err());
        assert!(check_replacement(Some(&prior),20,false).is_err());
        assert!(check_replacement(Some(&prior),20,true).is_ok());
        assert!(check_replacement(Some(&prior),10,false).is_err());
    }
}
