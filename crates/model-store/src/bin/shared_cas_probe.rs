//! Explicit trusted-local CAS operations. No product auth, automatic deletion,
//! network, provider calls, runtime activation or silent overwrite.
use ai_model_store::shared::{SharedCas, Scope, RefKey, Namespace, Payload, Limits};
use std::{error::Error, path::Path, process::ExitCode};

const HELP:&str="Shared CAS laboratory (existing private roots, explicit commands)
shared-cas-probe init ROOT --confirm-private
shared-cas-probe inventory ROOT
shared-cas-probe quota ROOT CANDIDATE_BYTES MAX_BLOB MAX_LIBRARY FREE_MARGIN
shared-cas-probe preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID FILE MAX_BLOB
shared-cas-probe import ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID FILE MAX_BLOB MAX_LIBRARY FREE_MARGIN REVIEW_SHA CREATED_MS --confirm
shared-cas-probe export ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE ID FILE SHA256 BYTES MAX_BYTES FREE_MARGIN --confirm
shared-cas-probe list ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NAMESPACE LIMIT AFTER|- live|all
Namespaces: model, attachment, revision, artifact. Generic model bytes are not a validated model catalogue entry.
No existing output is overwritten; source files are retained. Quota is logical, not physical reservation.
";
type Result<T> = std::result::Result<T,Box<dyn Error>>;
fn opt(s:&str)->Option<String>{if s=="-"{None}else{Some(s.into())}}
fn namespace(s:&str)->Result<Namespace>{
    match s{
        "model"=>Ok(Namespace::Model),"attachment"=>Ok(Namespace::Attachment),
        "revision"=>Ok(Namespace::Revision),"artifact"=>Ok(Namespace::Artifact),
        _=>Err("invalid namespace".into())
    }
}
fn scope(a:&[String])->Result<Scope>{
    let [o,w,p,c]=a else{return Err("invalid scope".into());};
    Ok(Scope{owner:o.clone(),workspace:w.clone(),project:opt(p),conversation:opt(c)})
}
fn key(ns:&str,id:&str)->Result<RefKey>{Ok(RefKey{namespace:namespace(ns)?,id:id.into()})}
fn caps(a:&[String])->Result<Limits>{
    let [b,l,m]=a else{return Err("invalid limits".into());};
    Ok(Limits{max_blob_bytes:b.parse()?,max_library_bytes:l.parse()?,free_margin_bytes:m.parse()?})
}
fn output<T:serde::Serialize>(v:&T)->Result<()>{println!("{}",serde_json::to_string_pretty(v)?);Ok(())}
async fn run(a:&[String])->Result<()>{
    if a.is_empty() || (a.len()==1&&a[0]=="--help"){print!("{HELP}");return Ok(());}
    if a.len()<2{return Err(HELP.into());}
    let root=Path::new(&a[1]);
    let command=a[0].as_str();
    if command=="init"&&a.len()==3&&a[2]=="--confirm-private"{
        SharedCas::initialize(root).await?.close().await?;
        println!("initialized isolated CAS");return Ok(());
    }
    match (command,a.len()){
        ("inventory",2)=>{let mut s=SharedCas::open(root).await?;output(&s.maintenance_inventory().await?)?;s.close().await?;},
        ("quota",6)=>{
            let candidate=a[2].parse()?;let limits=caps(&a[3..6])?;
            let mut s=SharedCas::open(root).await?;output(&s.quota_review(candidate,limits).await?)?;s.close().await?;
        },
        ("preview",10)=>{
            let scope=scope(&a[2..6])?;let key=key(&a[6],&a[7])?;let max=a[9].parse()?;
            let s=SharedCas::open(root).await?;output(&s.preview_file(&scope,&key,Path::new(&a[8]),max,|_|true)?)?;s.close().await?;
        },
        ("import",15) if a[14]=="--confirm"=>{
            let scope=scope(&a[2..6])?;let key=key(&a[6],&a[7])?;let limits=caps(&a[9..12])?;
            let created=a[13].parse()?;let file=Path::new(&a[8]);
            let mut s=SharedCas::open(root).await?;
            let review=s.preview_file(&scope,&key,file,limits.max_blob_bytes,|_|true)?;
            if review.review_sha256!=a[12]{return Err("review changed; preview again".into());}
            output(&s.import_file(&scope,&key,file,&review,created,limits,true,|_|true).await?)?;
            s.close().await?;
        },
        ("export",14) if a[13]=="--confirm"=>{
            let scope=scope(&a[2..6])?;let key=key(&a[6],&a[7])?;
            let payload=Payload{sha256:a[9].clone(),bytes:a[10].parse()?};
            let max=a[11].parse()?;let margin=a[12].parse()?;
            let mut s=SharedCas::open(root).await?;
            output(&s.export_file(&scope,&key,Path::new(&a[8]),&payload,max,margin,true,|_|true).await?)?;
            s.close().await?;
        },
        ("list",10)=>{
            let scope=scope(&a[2..6])?;let ns=namespace(&a[6])?;
            let limit=a[7].parse()?;let after=opt(&a[8]);
            let all=match a[9].as_str(){"live"=>false,"all"=>true,_=>return Err("invalid filter".into())};
            let mut s=SharedCas::open(root).await?;
            output(&s.list(&scope,ns,after.as_deref(),limit,all).await?)?;s.close().await?;
        },
        _=>return Err(HELP.into()),
    }
    Ok(())
}
#[tokio::main(flavor="current_thread")]
async fn main()->ExitCode{
    let args:Result<Vec<String>>=std::env::args_os().skip(1).map(|a|
        a.into_string().map_err(|_|Box::<dyn Error>::from("non-UTF-8 argument"))).collect();
    let result=match args{Ok(a)=>run(&a).await,Err(e)=>Err(e)};
    match result{Ok(())=>ExitCode::SUCCESS,Err(e)=>{eprintln!("{e}");ExitCode::FAILURE}}
}
