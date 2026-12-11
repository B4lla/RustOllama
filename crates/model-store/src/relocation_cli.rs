//! Local operator copy preparation. No authority to switch active storage.
use ai_model_store::{Store,relocation::Limits,versioned_tags::Identity};
use serde_json::{Value,json};
use std::{error::Error,io::{self,BufRead,IsTerminal,Read,Write},path::Path};
use super::browse::{hash,hex,now};
type Result<T>=std::result::Result<T,Box<dyn Error>>;
pub const HELP:&str="model-store-probe copy-library SOURCE DEST OWNER_HASH LIBRARY_HASH MAX_ITEMS MAX_BYTES MIN_FREE_BYTES NONCE_SHA (interactive, non-destructive; existing private directories; no active binding switch)";
pub fn run(args:&[String])->Result<Option<Value>>{
    if args.first().map(String::as_str)!=Some("copy-library"){return Ok(None);}
    if args.len()!=9{return Err(HELP.into());}
    if !io::stdin().is_terminal()||!io::stderr().is_terminal(){return Err("interactive terminal required".into());}
    let identity=Identity{owner:hash(&args[3])?,library:hash(&args[4])?};
    let limits=Limits{max_items:args[5].parse()?,max_bytes:args[6].parse()?,min_free_bytes:args[7].parse()?};
    let nonce=hash(&args[8])?;
    if identity.owner==[0;32]||identity.library==[0;32]||nonce==[0;32]
        ||!(1..=32768).contains(&limits.max_items)||limits.max_bytes==0||limits.min_free_bytes==0{return Err("invalid copy limits".into());}
    let source_path=Path::new(&args[1]);let dest_path=Path::new(&args[2]);
    let a=source_path.canonicalize()?;let b=dest_path.canonicalize()?;
    if a.starts_with(&b)||b.starts_with(&a){return Err("overlapping source/destination".into());}
    let source=Store::open(source_path)?;let mut dest=Store::open(dest_path)?;
    let at=now()?;let review=source.preview_relocation(&dest,identity,limits,at,nonce,true,||false)?;
    let fp=review.fingerprint();
    eprintln!("Source {:?} -> destination {:?}. {} items, {} total bytes, {} bytes to copy. Source retained; no binding switch. Confirm only if external consumers are quiescent.\nReview SHA-256: {}",a,b,review.item_count(),review.total_bytes(),review.bytes_to_copy(),hex(fp));
    io::stderr().flush()?;
    let mut line=String::new();io::stdin().lock().take(128).read_line(&mut line)?;
    if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=hex(fp){return Err("copy not approved".into());}
    let receipt=review.apply(&source,&mut dest,fp,now()?,true,||now().ok(),|_,_|true)?;
    Ok(Some(json!({"inventory":hex(receipt.inventory),"items":receipt.items,"bytes_verified":receipt.bytes,
        "source_retained":true,"binding_switched":false,"runtime_activated":false})))
}
