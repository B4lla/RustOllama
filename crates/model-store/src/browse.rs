//! Standalone operator-facing CAS lab. The directory is private and the
//! operator supplies its established owner/library IDs. These IDs are not
//! OS authentication, a daemon binding, or runtime authority.
use ai_model_store::{Store,installed::Model,marketplace::{self,Availability,Catalog,Filter},versioned_tags::{Identity,Change,Snapshot}};
use serde_json::{Value,json};
use std::{error::Error,io::{self,Read},path::Path,time::{SystemTime,UNIX_EPOCH}};
type Result<T>=std::result::Result<T,Box<dyn Error>>;
const MAX_CATALOG:u64=4*1024*1024;
pub const HELP:&str="\
Additional private-library laboratory commands (no network or runtime activation):\n\
model-store-probe installed ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS\n\
model-store-probe verify-installed ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS MANIFEST\n\
model-store-probe versions ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS\n\
model-store-probe catalog ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS CATALOG_SHA FETCHED_MS EXPIRES_MS [filters] (JSON stdin)\n\
  filters: --query TEXT --architecture ID --quantization ID --license ID --max-bytes N --min-context N --local-only --vision --tools\n\
model-store-probe preview-version ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS TAG EXPECTED_TAG_HASH ACTION TARGET\n\
model-store-probe apply-version ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS TAG EXPECTED_TAG_HASH ACTION TARGET ISSUED_MS REVIEW_HASH\n\
  ACTION=create|update (manifest), rollback (revision), adopt|retire (-); new tag EXPECTED_TAG_HASH is 64 zeros.\n\
Use only on a trusted operator-owned private CAS. Owner/library hashes are asserted bindings, not authentication.";

pub(super) fn hash(s:&str)->Result<[u8;32]>{
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err("invalid SHA-256".into());}
    let mut out=[0;32];
    for (i,pair) in s.as_bytes().chunks_exact(2).enumerate(){
        *out.get_mut(i).ok_or("invalid SHA-256")?=u8::from_str_radix(std::str::from_utf8(pair)?,16)?;
    }
    Ok(out)
}
pub(super) fn hex(h:[u8;32])->String{h.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}
pub(super) fn now()->Result<u64>{Ok(u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?)}
fn model(m:&Model)->Value{
    json!({"manifest":m.manifest,"blob":m.blob,"bytes":m.bytes,"architecture":m.architecture,
        "context":m.context,"file_type":m.file_type,"license":m.license,
        "active_aliases":m.active_aliases,"historical_aliases":m.historical_aliases,
        "legacy_aliases":m.legacy_aliases,"shared_manifests":m.shared_manifests,
        "hash_verified":false,"runtime_loaded":null})
}
fn version(s:&Snapshot)->Value{
    json!({"tag":s.tag,"revision":s.revision,"current":s.current,"legacy":s.legacy,
        "retired":s.revision>0&&s.current.is_none(),"versions":s.versions,"fingerprint":hex(s.fingerprint)})
}
fn filter(args:&[String])->Result<Filter>{
    if args.len()>15{return Err("too many catalog filters".into());}
    let mut f=Filter::default();let mut iter=args.iter();let mut seen=std::collections::BTreeSet::new();
    while let Some(arg)=iter.next(){
        if !seen.insert(arg.as_str()){return Err("duplicate catalog filter".into());}
        match arg.as_str(){
            "--query"=>f.query=Some(iter.next().ok_or("missing query")?.clone()),
            "--architecture"=>f.architecture=Some(iter.next().ok_or("missing architecture")?.clone()),
            "--quantization"=>f.quantization=Some(iter.next().ok_or("missing quantization")?.clone()),
            "--license"=>f.license=Some(iter.next().ok_or("missing license")?.clone()),
            "--max-bytes"=>f.max_bytes=Some(iter.next().ok_or("missing size")?.parse()?),
            "--min-context"=>f.min_context=Some(iter.next().ok_or("missing context")?.parse()?),
            "--local-only"=>f.local_only=true,
            "--vision"=>f.claimed_vision=true,
            "--tools"=>f.claimed_tools=true,
            _=>return Err("unknown catalog filter".into()),
        }
    }
    Ok(f)
}
fn catalog_error(e:marketplace::Error)->Box<dyn Error>{io::Error::other(format!("catalog rejected: {e:?}")).into()}
fn catalog_input(owner:[u8;32],digest:[u8;32],fetched:u64,expires:u64,observed:u64)->Result<Catalog>{
    if fetched==0||observed==0||digest==[0;32]{return Err("invalid catalog observation".into());}
    let mut raw=Vec::new();io::stdin().lock().take(MAX_CATALOG+1).read_to_end(&mut raw)?;
    if raw.len() as u64>MAX_CATALOG{return Err("catalog exceeds input limit".into());}
    // One-process catalog; no cursor is exported or carried across runs.
    let mut c=Catalog::new(owner,digest).map_err(catalog_error)?;
    c.restore_offline(owner,0,&raw,digest,fetched,expires,observed).map_err(catalog_error)?;
    Ok(c)
}
fn change(action:&str,target:&str)->Result<Change>{
    Ok(match (action,target){
        ("create",id)|("update",id)=>{hash(id)?;if action=="create"{Change::Create(id.into())}else{Change::Update(id.into())}},
        ("rollback",rev)=>{let n=rev.parse::<u64>()?;if n==0||rev!=n.to_string(){return Err("invalid revision".into());}Change::Rollback(n)},
        ("adopt","-")=>Change::Adopt,
        ("retire","-")=>Change::Retire,
        _=>return Err("invalid version change".into()),
    })
}
pub fn run(args:&[String])->Result<Option<Value>>{
    let Some(command)=args.first().map(String::as_str)else{return Ok(None);};
    if !matches!(command,"installed"|"verify-installed"|"versions"|"catalog"|"preview-version"|"apply-version"){return Ok(None);}
    if !matches!((command,args.len()),("installed"|"versions",5)|("verify-installed",6)|("catalog",8..=23)|("preview-version",9)|("apply-version",11)){
        return Err(HELP.into());
    }
    let identity=Identity{owner:hash(&args[2])?,library:hash(&args[3])?};
    let max=args[4].parse::<usize>()?;
    if identity.owner==[0;32]||identity.library==[0;32]||!(1..=32768).contains(&max){return Err("invalid library or inventory limit".into());}
    let selected=if command=="verify-installed"{hash(&args[5])?;Some(args[5].as_str())}else{None};
    let observed=now()?;
    let catalog=if command=="catalog"{
        let f=filter(&args[8..])?;
        let c=catalog_input(identity.owner,hash(&args[5])?,args[6].parse()?,args[7].parse()?,observed)?;
        Some((c,f))
    }else{None};
    let version_action=if matches!(command,"preview-version"|"apply-version"){
        let tag=&args[5];
        if tag.is_empty()||tag.len()>64||!tag.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'_')){return Err("invalid tag".into());}
        let expected=hash(&args[6])?;
        let change=change(&args[7],&args[8])?;
        let approval=if command=="apply-version"{
            let issued=args[9].parse::<u64>()?;if issued==0||issued>observed{return Err("invalid review time".into());}
            Some((issued,hash(&args[10])?))
        }else{None};
        Some((tag,expected,change,approval))
    }else{None};
    let mut store=Store::open(Path::new(&args[1]))?;
    // Check whole bounded private library before projecting or applying
    // any tag review. A caller-supplied identity does not authorize an IPC.
    let inventory=store.installed_models(identity,max,true,||false)?;
    let result=match command{
        "installed"=>json!({"scope":"private_cas_lab","inventory":hex(inventory.fingerprint()),
            "unique_model_bytes":inventory.unique_model_bytes(),"models":inventory.rows().iter().map(model).collect::<Vec<_>>()}),
        "verify-installed"=>{
            let r=store.verify_installed(identity,&inventory,selected.ok_or("missing manifest")?,true,|_|true)?;
            json!({"scope":"private_cas_lab","manifest":r.manifest,"blob":r.blob,"bytes":r.bytes,
                "inventory":hex(r.inventory),"hash_verified":true,"runtime_loaded":null})
        },
        "versions"=>json!({"scope":"private_cas_lab","inventory":hex(inventory.fingerprint()),
            "tags":store.named_models(identity,max,true,||false)?.iter().map(version).collect::<Vec<_>>()}),
        "catalog"=>{
            let (mut c,f)=catalog.ok_or("missing catalog")?;
            let at=now()?;if at<observed{return Err("clock regressed".into());}
            let rev=c.refresh_local(identity.owner,c.revision(),&store,at,||false).map_err(catalog_error)?;
            let mut cursor=None;let mut cards=Vec::new();
            loop{
                let p=c.page(identity.owner,rev,&f,cursor.as_ref(),100,at).map_err(catalog_error)?;
                for card in p.cards{
                    let availability=match card.availability{
                        Availability::NotObserved=>json!({"state":"not_observed"}),
                        Availability::Available=>json!({"state":"catalog_only"}),
                        Availability::MetadataMismatch=>json!({"state":"metadata_mismatch"}),
                        Availability::LocalManifest{ids}=>json!({"state":"local_manifest","ids":ids}),
                    };
                    cards.push(json!({"entry":card.entry,"digest":hex(card.digest),"availability":availability,
                        "expired":card.expired,"runtime_compatibility":"unknown","hash_verified":false}));
                }
                if cards.len()>2048{return Err("catalog exceeds result limit".into());}
                cursor=p.next;if cursor.is_none(){break;}
            }
            json!({"scope":"private_cas_lab","network_used":false,"observed_ms":at,
                "catalog_trust":"operator_supplied_hash_not_publisher_signature","models":cards})
        },
        "preview-version"|"apply-version"=>{
            let(tag,expected,change,approval)=version_action.ok_or("missing version change")?;
            let issued=approval.map_or(observed,|(t,_)|t);
            let plan=store.preview_tag_change(identity,tag,expected,change,issued,true)?;
            if let Some((_,confirmed))=approval{
                let at=now()?;
                let s=store.apply_tag_change(identity,plan,confirmed,at,true,||now().ok(),|_|true)?;
                json!({"scope":"private_cas_lab","applied":true,"runtime_activated":false,"tag":version(&s)})
            }else{
                json!({"scope":"private_cas_lab","applied":false,"issued_ms":issued,
                    "review_fingerprint":hex(plan.fingerprint()),"proposed":version(&plan.proposed()?)})
            }
        },
        _=>return Err(HELP.into()),
    };
    Ok(Some(result))
}
