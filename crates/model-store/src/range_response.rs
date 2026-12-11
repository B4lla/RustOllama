//! Shared strict HTTP response contract; fixtures do not authorize a peer.
use reqwest::header::HeaderMap;
use crate::download_retry::{Failure,retry_after_ms,transient_status};
#[derive(Debug,PartialEq,Eq)]
pub(crate) enum Head{Redirect(String),Range{content_range:String,etag:String}}
#[derive(Debug,PartialEq,Eq)]
pub(crate) enum Error{Invalid,Transient(Failure)}
fn one(headers:&HeaderMap,name:&str)->Result<String,Error>{
    let mut values=headers.get_all(name).iter();
    let value=values.next().ok_or(Error::Invalid)?.to_str().map_err(|_|Error::Invalid)?;
    if values.next().is_some(){return Err(Error::Invalid);}
    Ok(value.to_owned())
}
pub(crate) fn inspect(status:u16,headers:&HeaderMap,start:u64,end:u64,total:u64,
    prior:Option<&str>,redirects:bool)->Result<Head,Error>{
    if matches!(status,301|302|303|307|308)&&redirects{return Ok(Head::Redirect(one(headers,"location")?));}
    if transient_status(status)&&redirects{
        let mut v=headers.get_all("retry-after").iter();
        let wait=v.next().map(|x|x.to_str().map_err(|_|Error::Invalid)
            .and_then(|x|retry_after_ms(x).map_err(|_|Error::Invalid))).transpose()?;
        if v.next().is_some(){return Err(Error::Invalid);}
        return Err(Error::Transient(Failure::TransientStatus{status,retry_after_ms:wait}));
    }
    if status!=206||start>end||end>=total{return Err(Error::Invalid);}
    let mut encoding=headers.get_all("content-encoding").iter();
    if encoding.next().is_some_and(|v|v.as_bytes()!=b"identity")||encoding.next().is_some(){return Err(Error::Invalid);}
    let cr=one(headers,"content-range")?;let etag=one(headers,"etag")?;
    if cr!=format!("bytes {start}-{end}/{total}")||!crate::download::etag_valid(&etag)
        ||prior.is_some_and(|v|v!=etag){return Err(Error::Invalid);}
    let mut length=headers.get_all("content-length").iter();
    if let Some(value)=length.next(){
        let raw=value.to_str().map_err(|_|Error::Invalid)?;
        if raw.is_empty()||!raw.bytes().all(|b|b.is_ascii_digit())
            ||raw.parse::<u64>().ok()!=Some(end-start+1){return Err(Error::Invalid);}
    }
    if length.next().is_some(){return Err(Error::Invalid);}
    Ok(Head::Range{content_range:cr,etag})
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    use reqwest::header::HeaderValue;
    fn headers()->HeaderMap{
        let mut h=HeaderMap::new();h.insert("content-range",HeaderValue::from_static("bytes 0-63/100"));
        h.insert("etag",HeaderValue::from_static("\"v1\""));h.insert("content-length",HeaderValue::from_static("64"));h
    }
    #[test]
    fn exact_range_only_and_no_changed_representation(){
        let h=headers();assert!(inspect(206,&h,0,63,100,None,true).is_ok());
        for status in [200,416,404]{assert_eq!(inspect(status,&h,0,63,100,None,true),Err(Error::Invalid));}
        assert!(inspect(206,&h,0,63,100,Some("\"v2\""),true).is_err());
        assert!(inspect(206,&h,1,64,100,None,true).is_err());
        let mut h=headers();h.insert("etag",HeaderValue::from_static("W/\"v1\""));
        assert!(inspect(206,&h,0,63,100,None,true).is_err());
    }
    #[test]
    fn duplicate_or_ambiguous_headers_rejected(){
        for name in ["etag","content-range","content-length","content-encoding"]{
            let mut h=headers();h.append(name,HeaderValue::from_static("identity"));h.append(name,HeaderValue::from_static("identity"));
            assert!(inspect(206,&h,0,63,100,None,true).is_err());
        }
        let mut h=headers();h.insert("content-length",HeaderValue::from_static("63"));
        assert!(inspect(206,&h,0,63,100,None,true).is_err());
    }
    #[test]
    fn redirects_and_retry_after_are_explicit_and_bounded(){
        let mut h=HeaderMap::new();h.insert("location",HeaderValue::from_static("https://cdn.example.com/model"));
        assert!(matches!(inspect(307,&h,0,63,100,None,true),Ok(Head::Redirect(_))));
        assert!(inspect(307,&h,0,63,100,None,false).is_err());
        h.insert("retry-after",HeaderValue::from_static("2"));
        assert_eq!(inspect(429,&h,0,63,100,None,true),Err(Error::Transient(Failure::TransientStatus{status:429,retry_after_ms:Some(2000)})));
        h.append("retry-after",HeaderValue::from_static("3"));assert_eq!(inspect(429,&h,0,63,100,None,true),Err(Error::Invalid));
    }
}
