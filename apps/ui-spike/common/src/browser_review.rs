//! Explicit F11 receipt projection for both native candidates.
//! Uses the existing bounded file worker and canonical parser. Does not
//! authenticate origin, open URLs, run HTML, or grant access to model context.
use crate::{Locale, catalog_capture::{self,Failure}};
use ai_tool_broker::web_policy::browser::reviewed::{MAX_RECEIPT_BYTES,receipt};
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config { path:PathBuf, sha256:String }
pub(crate) struct Snapshot { media:String, document:String, fragments:u64, total:usize, lines:Vec<String> }

pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--browser-review").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--browser-review requires absolute receipt path and lowercase SHA-256");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(3)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,path,hash]=tail.as_slice()else{return Err(invalid());};
    let path=PathBuf::from(path);
    let sha256=hash.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).ok_or_else(invalid)?.to_owned();
    if !path.is_absolute(){return Err(invalid());}
    Ok((args,Some(Config{path,sha256})))
}
impl Config {
    pub(crate) fn path(&self)->&PathBuf{&self.path}
    pub(crate) fn run(self,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        let bytes=catalog_capture::read_bytes(&self.path,MAX_RECEIPT_BYTES,cancel)?;
        let (mut panel,origin)=receipt::parse(&bytes,&self.sha256).map_err(|_|Failure::Invalid)?;
        let metadata=origin.metadata();
        let media=metadata["media"].as_str().ok_or(Failure::Invalid)?.to_owned();
        let document=metadata["document_sha256"].as_str().ok_or(Failure::Invalid)?.to_owned();
        let fragments=metadata["fragment_count"].as_u64().ok_or(Failure::Invalid)?;
        let path=panel.documents().next().ok_or(Failure::Invalid)?.path().to_owned();
        let tab=panel.open(&path).map_err(|_|Failure::Invalid)?;
        let page=panel.page(tab,1,16).map_err(|_|Failure::Invalid)?;
        let lines=page.lines.iter().map(|line|format!("{}: {}{}",line.number,line.text,if line.clipped{"…"}else{""})).collect();
        catalog_capture::check(cancel)?;
        Ok(Snapshot{media,document,fragments,total:page.total_lines,lines})
    }
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl Snapshot{
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let mut rows=vec![
            format!("{} · SHA-256 {}",self.media,self.document),
            format!("{}: {} · {}: {}",tr(l,"Source lines","Líneas de fuente"),self.total,tr(l,"Fragments","Fragmentos"),self.fragments),
            tr(l,"Digest matched; origin not authenticated. First 16 inert source lines only.","Hash coincidente; origen sin autenticar. Solo las primeras 16 líneas de fuente inerte.").into(),
        ];
        rows.extend(self.lines.iter().cloned());rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use sha2::{Digest,Sha256};
    #[test]
    fn exact_digest_and_bounded_source_only()->io::Result<()>{
        let dir=tempfile::tempdir()?;let path=dir.path().join("receipt.json");
        let text="first\nsecond";let sha=format!("{:x}",Sha256::digest(text.as_bytes()));
        let raw=serde_json::to_vec(&serde_json::json!({"schema":1,"type":"reviewed_remote_plain_text","trust":"untrusted_data","media":"text/plain",
            "url":"https://example.com/","sha256":sha,"text":text,"http_bytes":text.len()+20,"body_bytes":text.len(),"transport_evidence":"a".repeat(64),"extraction":null}))?;
        std::fs::write(&path,&raw)?;
        let mut config=Config{path,sha256:format!("{:x}",Sha256::digest(&raw))};
        let cancel=AtomicBool::new(false);
        let snap=config.clone().run(&cancel).map_err(|_|io::Error::other("receipt rejected"))?;
        assert_eq!(snap.total,2);assert_eq!(snap.lines,vec!["1: first","2: second"]);
        config.sha256="0".repeat(64);assert!(config.run(&cancel).is_err());
        Ok(())
    }
}
