#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_tool_broker::{Scope,Action,Policy,Rule,Decision,connector_oauth as o,marketplace_catalog as m,mcp_discovery as d,connectors as c,installation_journal as j};
use ai_domain::{OwnerId,WorkspaceId,ConversationId};
fn scope()->Scope{Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("ws").unwrap(),project:None,conversation:Some(ConversationId::parse("chat").unwrap())}}
fn entry()->m::Entry{m::Entry{key:m::Key{id:"example".into(),version:"1".into()},publisher:"Example".into(),license:"Apache-2.0".into(),
    source:m::Origin::Imported,homepage:None,endpoint:Some("https://example.com/mcp".into()),channel:m::Channel::RemoteHttp,risk:m::Risk::Unknown,
    protocol:"mcp".into(),artifact_sha256:None,manifest_sha256:[1;32],capabilities:vec![]}}
fn bind(s:&Scope)->o::Binding{o::Binding{scope:s.clone(),connector:"example".into(),account:"account".into(),manifest:[1;32],account_epoch:1,policy_revision:1}}
fn metadata(e:&m::Entry)->o::Metadata{
    o::Metadata::from_documents(e,"https://auth.example.com",br#"{"resource":"https://example.com/mcp","authorization_servers":["https://auth.example.com"]}"#,
        br#"{"issuer":"https://auth.example.com","authorization_endpoint":"https://auth.example.com/authorize","token_endpoint":"https://auth.example.com/token","code_challenge_methods_supported":["S256"],"response_types_supported":["code"],"token_endpoint_auth_methods_supported":["none"],"authorization_response_iss_parameter_supported":true}"#,
        "public-client",vec!["tools:read".into()],[2;32],true).unwrap()
}
fn ask(r:&ai_tool_broker::Request)->Policy{Policy::new(vec![Rule{scope:r.scope.clone(),action:r.action,decision:Decision::Ask,fingerprint:Some(r.fingerprint)}])}
fn browser(s:&Scope)->o::BrowserFlow{
    let e=entry();let p=o::Plan::new(bind(s),&e,metadata(&e),49152,1,1000,true).unwrap();
    let policy=ask(p.request());let approval=policy.approve(p.request(),1,1000).unwrap();
    p.authorize_browser(&policy,approval,&bind(s),2).unwrap()
}
fn state(url:&str)->String{url.split('&').find_map(|s|s.strip_prefix("state=")).unwrap().into()}
#[test]
fn oauth_pkce_resource_and_single_use_exchange(){
    let s=scope();let b=browser(&s);let url=b.authorization_url();
    assert!(url.contains("code_challenge_method=S256"));assert!(url.contains("resource=https%3A%2F%2Fexample.com%2Fmcp"));assert!(!url.contains("code_verifier"));
    let q=format!("state={}&code=abc&iss=https%3A%2F%2Fauth.example.com",state(&url));
    let redirect=b.redirect_uri().to_owned();let x=b.callback(&redirect,&q,&bind(&s),3).unwrap();
    let policy=ask(x.request());let a=policy.approve(x.request(),3,1000).unwrap();
    let t=x.authorize_exchange(&policy,a,&bind(&s),4).unwrap();
    assert_eq!(t.endpoint(),"https://auth.example.com/token");assert!(t.body().contains("code_verifier="));assert!(t.body().contains("resource=https%3A%2F%2Fexample.com%2Fmcp"));
    let token=t.accept(br#"{"access_token":"fixture","token_type":"Bearer","expires_in":60,"scope":"tools:read"}"#,&bind(&s),5,true).unwrap();
    assert_eq!(token.bearer(&bind(&s),"https://example.com/mcp",6).unwrap(),"fixture");
    assert_eq!(token.bearer(&bind(&s),"https://other.example.com/mcp",6),Err(o::Error::Denied));
    assert_eq!(token.bearer(&bind(&s),"https://example.com/mcp",60005),Err(o::Error::Expired));
}
#[test]
fn oauth_rejects_mixed_issuer_duplicate_state_and_expiry(){
    let s=scope();
    for suffix in ["&iss=https%3A%2F%2Fevil.example.com","&iss=https%3A%2F%2Fauth.example.com&state=duplicate",""]{
        let b=browser(&s);let q=format!("state={}&code=abc{suffix}",state(&b.authorization_url()));let uri=b.redirect_uri().to_owned();
        assert!(b.callback(&uri,&q,&bind(&s),3).is_err());
    }
    let b=browser(&s);let uri=b.redirect_uri().to_owned();assert_eq!(b.callback(&uri,"state=x&code=y",&bind(&s),1000).err(),Some(o::Error::Expired));
}
#[test]
fn oauth_never_accepts_scope_escalation_or_refresh_token(){
    let s=scope();
    for raw in [br#"{"access_token":"x","token_type":"Bearer","expires_in":60,"scope":"tools:write"}"#.as_slice(),
        br#"{"access_token":"x","token_type":"Bearer","expires_in":60,"refresh_token":"secret"}"#.as_slice()]{
        let b=browser(&s);let q=format!("state={}&code=abc&iss=https%3A%2F%2Fauth.example.com",state(&b.authorization_url()));
        let uri=b.redirect_uri().to_owned();let x=b.callback(&uri,&q,&bind(&s),3).unwrap();let p=ask(x.request());let a=p.approve(x.request(),3,1000).unwrap();
        assert!(x.authorize_exchange(&p,a,&bind(&s),4).unwrap().accept(raw,&bind(&s),5,true).is_err());
    }
}
fn manager()->(c::ConnectorManager,d::Target){
    let s=scope();let manifest=c::Manifest{connector:"example".into(),version:"1".into(),manifest_sha256:[1;32],transport:c::Transport::RemoteHttp};
    let mut m=c::ConnectorManager::new(s.clone(),[2;32]).unwrap();m.install_reviewed(manifest.clone()).unwrap();
    let binding=c::Binding{key:c::AccountKey{connector:"example".into(),account:"account".into()},manifest_sha256:[1;32],target_sha256:[3;32],
        environment:c::Environment::Test,policy_revision:1};
    (m,d::Target{scope:s,binding,account_epoch:1,endpoint:"https://example.com/mcp".into(),authorization:[4;32],manifest})
}
fn page(id:u64,name:&str,cursor:Option<&str>)->Vec<u8>{
    serde_json::to_vec(&serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"resultType":"complete","tools":[{"name":name,"description":"Fixture","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}],"nextCursor":cursor,"ttlMs":1000,"cacheScope":"private"}})).unwrap()
}
#[test]
fn modern_discovery_pagination_and_off_by_default(){
    let(mut m,t)=manager();let mut s=d::Session::start(&mut m,t.clone(),[5;32],1,1000,true).unwrap();
    let p=s.next(&t,2).unwrap();let body:serde_json::Value=serde_json::from_slice(p.body()).unwrap();
    assert_eq!(body["method"],"tools/list");assert_eq!(body["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],d::VERSION);
    assert!(!s.accept(p,&page(1,"a",Some("next")),&t,3,true).unwrap());
    let p=s.next(&t,4).unwrap();assert!(s.accept(p,&page(2,"b",None),&t,5,true).unwrap());
    let snap=s.finish(&t,6).unwrap();let tools=snap.candidates(&t,7).unwrap();assert_eq!(tools.len(),2);
    let r=d::ReviewedTool{name:"a".into(),schema_hash:tools[0].schema_hash,action:Action::Write};
    snap.publish(&mut m,&t,&[r],snap.digest(),8,true).unwrap();
    assert!(m.exposed(&t.binding,false,9).unwrap().is_empty());
}
#[test]
fn discovery_rejects_duplicate_and_unverified_target(){
    let(mut m,t)=manager();let mut s=d::Session::start(&mut m,t.clone(),[5;32],1,1000,true).unwrap();
    let p=s.next(&t,2).unwrap();assert_eq!(s.accept(p,&page(1,"a",None),&t,3,false),Err(d::Error::Denied));
    let p=s.next(&t,4).unwrap();s.accept(p,&page(1,"a",Some("next")),&t,5,true).unwrap();
    let p=s.next(&t,6).unwrap();assert_eq!(s.accept(p,&page(2,"a",None),&t,7,true),Err(d::Error::Duplicate));
    assert_eq!(s.finish(&t,8).err(),Some(d::Error::Incomplete));
}
#[test]
fn journal_receipt_requires_revocation_and_exact_persisted_head(){
    use sha2::{Digest,Sha256};
    let s=scope();let e=entry();let raw=m::encode(vec![e.clone()]).unwrap();let digest=Sha256::digest(&raw).into();
    let mut cat=m::Catalog::new(s.clone(),[6;32]).unwrap();let ev=m::Evidence{key:e.key.clone(),entry_digest:m::entry_digest(&e).unwrap(),trust:m::Trust::PublisherReviewed,evidence:[7;32]};
    let revision=cat.load(&s,0,&raw,digest,&[ev],1,1000).unwrap();
    let c=cat.prepare(&s,revision,m::Operation::Install,&e.key,[8;32],2).unwrap();
    let plan=j::Plan::prepare(&s,&c,None,None,"manifest",[9;32],"review",false).unwrap();
    let head=j::Head{installation:"example".into(),revision:1,activation:1,active:Some(j::Version{revision:1,installed:c.next().unwrap().clone()}),retired:false};
    let step=plan.step().fingerprint;
    let receipt=plan.confirm(&s,j::Committed{step,head:head.clone(),evidence:[10;32],accounts_revoked:true},true).unwrap();
    assert!(receipt.validates(&s,&c));assert_eq!(receipt.head(),&head);
    let plan=j::Plan::prepare(&s,&c,None,None,"manifest",[9;32],"review",false).unwrap();
    assert_eq!(plan.confirm(&s,j::Committed{step,head,evidence:[10;32],accounts_revoked:false},true).err(),Some(j::Error::Denied));
}

#[cfg(feature="mcp-http-lab")]
mod transport_tests{
    use super::*;
    use ai_tool_broker::{connector_http as h,web_policy::{RemotePolicy,Limits}};
    use std::net::{IpAddr,Ipv4Addr};
    fn request(s:&Scope)->o::TokenRequest{
        let b=browser(s);let q=format!("state={}&code=abc&iss=https%3A%2F%2Fauth.example.com",state(&b.authorization_url()));
        let uri=b.redirect_uri().to_owned();let x=b.callback(&uri,&q,&bind(s),3).unwrap();
        let p=ask(x.request());let a=p.approve(x.request(),3,1000).unwrap();
        x.authorize_exchange(&p,a,&bind(s),4).unwrap()
    }
    fn remote(s:&Scope)->RemotePolicy{
        let mut p=RemotePolicy::new(s.clone(),vec!["auth.example.com".into(),"example.com".into()],Limits{redirects:0,wire_bytes:262144,decoded_bytes:262144}).unwrap();
        p.set_enabled(true);p
    }
    #[test]
    fn exact_post_differs_from_dns_get_and_peer_change(){
        let s=scope();let req=request(&s);let r=remote(&s);
        let ip=Ipv4Addr::new(8,8,8,8);let second=Ipv4Addr::new(1,1,1,1);let answers=[IpAddr::V4(ip),IpAddr::V4(second)];
        let dns=h::token_dns(&r,&req,&bind(&s),5).unwrap();
        let p=h::token_post(&r,&req,&bind(&s),5,&answers,ip).unwrap();
        let q=h::token_post(&r,&req,&bind(&s),5,&answers,second).unwrap();
        assert_ne!(p.request().fingerprint,dns.request().fingerprint);assert_ne!(p.request().fingerprint,q.request().fingerprint);
        let get=r.plan_hop(&s,req.endpoint(),0,&answers,ip).unwrap();assert_ne!(p.request().fingerprint,get.request().fingerprint);
        let mixed=[IpAddr::V4(ip),IpAddr::V4(Ipv4Addr::LOCALHOST)];
        assert!(h::token_post(&r,&req,&bind(&s),5,&mixed,ip).is_err());
    }
    #[test]
    fn token_discovery_exact_authorization_and_target(){
        let s=scope();let t=request(&s);let token=t.accept(br#"{"access_token":"fixture","token_type":"Bearer","expires_in":60}"#,&bind(&s),5,true).unwrap();
        let(mut m,mut target)=manager();target.authorization=token.authorization_id();
        let sess=d::Session::start(&mut m,target.clone(),[9;32],6,1000,true).unwrap();let page=sess.next(&target,7).unwrap();
        let r=remote(&s);let ip=Ipv4Addr::new(8,8,8,8);let answers=[IpAddr::V4(ip)];
        let p=h::tools_post(&r,&page,&target,&token,7,&answers,ip).unwrap();
        assert_ne!(p.request().fingerprint,page.request().fingerprint);
        let mut other=target.clone();other.authorization=[10;32];
        assert!(h::tools_post(&r,&page,&other,&token,7,&answers,ip).is_err());
        assert!(h::tools_post(&r,&page,&target,&token,60005,&answers,ip).is_err());
    }
    #[tokio::test]
    async fn mismatched_approval_fails_before_network(){
        let s=scope();let t=request(&s);let r=remote(&s);
        let ip=Ipv4Addr::new(8,8,8,8);let other=Ipv4Addr::new(1,1,1,1);let answers=[IpAddr::V4(ip),IpAddr::V4(other)];
        let post=h::token_post(&r,&t,&bind(&s),5,&answers,ip).unwrap();
        let policy=ask(post.request());let approval=h::approve(&post,&policy,5,100,true).unwrap();drop(post);
        let result=h::exchange(&r,t,&bind(&s),&answers,other,&policy,approval,||Some(6),std::future::pending()).await;
        assert_eq!(result.err(),Some(h::Error::Denied));
    }
}

fn rotating(s:&Scope)->o::TokenRequest{
    let e=entry();let p=o::Plan::new(bind(s),&e,metadata(&e),49152,1,1000,true).unwrap()
        .rotating_refresh(o::Rotation{evidence:[12;32],until:100000}).unwrap();
    let policy=ask(p.request());let approval=policy.approve(p.request(),1,1000).unwrap();
    let b=p.authorize_browser(&policy,approval,&bind(s),2).unwrap();
    let q=format!("state={}&code=abc&iss=https%3A%2F%2Fauth.example.com",state(&b.authorization_url()));
    let uri=b.redirect_uri().to_owned();let x=b.callback(&uri,&q,&bind(s),3).unwrap();
    let p=ask(x.request());let a=p.approve(x.request(),3,1000).unwrap();x.authorize_exchange(&p,a,&bind(s),4).unwrap()
}
fn refresh_request(s:&Scope)->o::TokenRequest{
    let t=rotating(s).accept(br#"{"access_token":"access1","token_type":"Bearer","expires_in":10,"refresh_token":"refresh1"}"#,&bind(s),5,true).unwrap();
    let old=t.authorization_id();
    let plan=t.prepare_refresh(&bind(s),11000,true).unwrap();
    let p=ask(plan.request());let a=p.approve(plan.request(),11000,12000).unwrap();
    let t=plan.authorize(&p,a,&bind(s),11001).unwrap();
    assert_ne!(t.authorization_id(),old);assert!(t.body().contains("grant_type=refresh_token"));assert!(t.body().contains("refresh_token=refresh1"));t
}
#[test]
fn refresh_rotation_replaces_token_and_authorization_generation(){
    let s=scope();let t=refresh_request(&s);
    let next=t.accept(br#"{"access_token":"access2","token_type":"Bearer","expires_in":20,"refresh_token":"refresh2"}"#,&bind(&s),11002,true).unwrap();
    assert_eq!(next.generation(),1);assert_eq!(next.refresh_until(),Some(100000));
    assert_eq!(next.bearer(&bind(&s),"https://example.com/mcp",11003).unwrap(),"access2");
}
#[test]
fn rejects_missing_reused_refresh_and_scope_escalation(){
    let s=scope();
    for raw in [br#"{"access_token":"a","token_type":"Bearer","expires_in":10}"#.as_slice(),
        br#"{"access_token":"a","token_type":"Bearer","expires_in":10,"refresh_token":"refresh1"}"#,
        br#"{"access_token":"a","token_type":"Bearer","expires_in":10,"refresh_token":"refresh2","scope":"tools:write"}"#]{
        assert!(refresh_request(&s).accept(raw,&bind(&s),11002,true).is_err());
    }
}
#[test]
fn refresh_rejects_revoked_or_expired_binding(){
    let s=scope();let token=rotating(&s).accept(br#"{"access_token":"access1","token_type":"Bearer","expires_in":10,"refresh_token":"refresh1"}"#,&bind(&s),5,true).unwrap();
    let mut changed=bind(&s);changed.account_epoch=2;
    assert_eq!(token.prepare_refresh(&changed,6,true).err(),Some(o::Error::Denied));
    let token=rotating(&s).accept(br#"{"access_token":"access1","token_type":"Bearer","expires_in":10,"refresh_token":"refresh1"}"#,&bind(&s),5,true).unwrap();
    assert_eq!(token.prepare_refresh(&bind(&s),100000,true).err(),Some(o::Error::Expired));
}
#[cfg(feature="oauth-loopback-lab")]
#[tokio::test]
async fn callback_uses_ephemeral_loopback_and_one_approved_flow(){
    use ai_tool_broker::oauth_loopback::Listener;
    use tokio::{net::TcpStream,io::{AsyncReadExt,AsyncWriteExt}};
    let s=scope();let e=entry();let listener=Listener::bind(true).await.unwrap();let port=listener.port();
    let p=o::Plan::new(bind(&s),&e,metadata(&e),port,1,1000,true).unwrap();
    let policy=ask(p.request());let approval=policy.approve(p.request(),1,1000).unwrap();
    let b=p.authorize_browser(&policy,approval,&bind(&s),2).unwrap();let st=state(&b.authorization_url());let binding=bind(&s);
    let client=async{
        let mut sock=TcpStream::connect((std::net::Ipv4Addr::LOCALHOST,port)).await.unwrap();
        let request=format!("GET /oauth/callback?state={st}&code=abc&iss=https%3A%2F%2Fauth.example.com HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        sock.write_all(request.as_bytes()).await.unwrap();let mut raw=Vec::new();sock.read_to_end(&mut raw).await.unwrap();
        let response=String::from_utf8(raw).unwrap();assert!(response.starts_with("HTTP/1.1 200"));assert!(!response.contains(&st));
    };
    let(server,())=tokio::join!(listener.receive(b,&binding,||Some(3),std::future::pending()),client);
    assert!(server.is_ok());
}

fn revocable_token(s:&Scope, public_revocation:bool, with_refresh:bool)->o::Token{
    let e=entry();
    let raw=serde_json::to_vec(&serde_json::json!({
        "issuer":"https://auth.example.com","authorization_endpoint":"https://auth.example.com/authorize",
        "token_endpoint":"https://auth.example.com/token","code_challenge_methods_supported":["S256"],
        "response_types_supported":["code"],"token_endpoint_auth_methods_supported":["none"],
        "authorization_response_iss_parameter_supported":true,"revocation_endpoint":"https://auth.example.com/revoke",
        "revocation_endpoint_auth_methods_supported":[if public_revocation {"none"} else {"client_secret_basic"}]
    })).unwrap();
    let meta=o::Metadata::from_documents(&e,"https://auth.example.com",
        br#"{"resource":"https://example.com/mcp","authorization_servers":["https://auth.example.com"]}"#,
        &raw,"public-client",vec!["tools:read".into()],[2;32],true).unwrap();
    let mut p=o::Plan::new(bind(s),&e,meta,49152,1,1000,true).unwrap();
    if with_refresh {p=p.rotating_refresh(o::Rotation{evidence:[12;32],until:100000}).unwrap();}
    let policy=ask(p.request());let a=policy.approve(p.request(),1,1000).unwrap();
    let b=p.authorize_browser(&policy,a,&bind(s),2).unwrap();
    let q=format!("state={}&code=abc&iss=https%3A%2F%2Fauth.example.com",state(&b.authorization_url()));
    let uri=b.redirect_uri().to_owned();let x=b.callback(&uri,&q,&bind(s),3).unwrap();
    let p=ask(x.request());let a=p.approve(x.request(),3,1000).unwrap();
    let req=x.authorize_exchange(&p,a,&bind(s),4).unwrap();
    req.accept(if with_refresh {br#"{"access_token":"access1","token_type":"Bearer","expires_in":10,"refresh_token":"refresh1"}"#.as_slice()}
        else {br#"{"access_token":"access1","token_type":"Bearer","expires_in":10}"#.as_slice()},&bind(s),5,true).unwrap()
}
#[test]
fn custody_disconnect_retires_epoch_and_invalidates_tools(){
    use o::custody::{Book,State};
    let (mut manager,target)=manager();let s=scope();let b=bind(&s);
    let mut book=Book::new(s.clone()).unwrap();let token=revocable_token(&s,true,true);let auth=token.authorization_id();
    book.admit(&mut manager,&b,token,6,true,false).unwrap();
    assert!(book.token(&manager,&b,&target.endpoint,auth,7).is_ok());
    let mut target=target;target.authorization=auth;
    let mut discovery=d::Session::start(&mut manager,target.clone(),[5;32],7,1000,true).unwrap();
    let p=discovery.next(&target,8).unwrap();
    discovery.accept(p,&page(1,"a",None),&target,9,true).unwrap();
    let snap=discovery.finish(&target,10).unwrap();
    let schema=snap.candidates(&target,11).unwrap()[0].schema_hash;
    snap.publish(&mut manager,&target,&[d::ReviewedTool{name:"a".into(),schema_hash:schema,action:Action::Read}],snap.digest(),12,true).unwrap();
    let batch=book.disconnect(&mut manager,&b,13,true,true).unwrap().unwrap();
    assert_eq!(book.view(&b,14).unwrap().state,State::Revoking);
    assert!(book.revocation_live(&b,batch.id(),14));assert!(book.token(&manager,&b,&target.endpoint,auth,14).is_err());
    assert!(manager.exposed(&target.binding,false,14).is_err());
    assert_eq!(batch.statuses().len(),2);
    assert!(book.admit(&mut manager,&b,revocable_token(&s,true,false),15,true,false).is_err());
}
#[test]
fn unsupported_revocation_never_prevents_local_disconnect(){
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=o::custody::Book::new(s.clone()).unwrap();
    book.admit(&mut manager,&b,revocable_token(&s,false,false),6,true,false).unwrap();
    assert!(book.disconnect(&mut manager,&b,7,true,true).unwrap().is_none());
    assert_eq!(book.view(&b,8).unwrap().state,o::custody::State::Disconnected);
    assert!(book.view(&b,7).is_err()); // monotonic clock
}
#[test]
fn custody_refresh_exact_generation_and_disconnect_fence(){
    use o::custody::{Book,State};
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=Book::new(s.clone()).unwrap();
    let t=revocable_token(&s,true,true);let old=t.authorization_id();
    book.admit(&mut manager,&b,t,6,true,false).unwrap();
    let plan=book.begin_refresh(&mut manager,&b,7,true).unwrap();
    assert_eq!(book.view(&b,7).unwrap().state,State::Refreshing);
    assert!(book.token(&manager,&b,"https://example.com/mcp",old,7).is_err());
    let p=ask(plan.request());let a=p.approve(plan.request(),7,1000).unwrap();
    let req=plan.authorize(&p,a,&b,8).unwrap();
    let next=req.accept(br#"{"access_token":"access2","token_type":"Bearer","expires_in":20,"refresh_token":"refresh2"}"#,&b,9,true).unwrap();
    let auth=next.authorization_id();
    book.finish_refresh(&mut manager,&b,next,9,true).unwrap();
    assert_eq!(book.view(&b,10).unwrap().generation,Some(1));
    assert!(book.token(&manager,&b,"https://example.com/mcp",old,10).is_err());
    assert!(book.token(&manager,&b,"https://example.com/mcp",auth,10).is_ok());
    let plan=book.begin_refresh(&mut manager,&b,11,true).unwrap();
    let p=ask(plan.request());let a=p.approve(plan.request(),11,1000).unwrap();
    let req=plan.authorize(&p,a,&b,12).unwrap();
    let next=req.accept(br#"{"access_token":"access3","token_type":"Bearer","expires_in":20,"refresh_token":"refresh3"}"#,&b,13,true).unwrap();
    assert!(book.disconnect(&mut manager,&b,14,true,true).unwrap().is_none());
    assert!(book.finish_refresh(&mut manager,&b,next,15,true).is_err());
    assert_eq!(book.view(&b,15).unwrap().state,State::Uncertain);
}
#[test]
fn failed_refresh_requires_exact_pending_request(){
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=o::custody::Book::new(s.clone()).unwrap();
    book.admit(&mut manager,&b,revocable_token(&s,true,true),6,true,false).unwrap();
    let plan=book.begin_refresh(&mut manager,&b,7,true).unwrap();
    assert!(book.fail_refresh(&b,[0;32],8).is_err());
    book.fail_refresh(&b,plan.request().fingerprint,8).unwrap();
    assert_eq!(book.view(&b,9).unwrap().state,o::custody::State::Uncertain);
    assert!(book.begin_refresh(&mut manager,&b,9,true).is_err());
}
#[cfg(feature="mcp-http-lab")]
#[tokio::test]
async fn revocation_transport_wrong_peer_approval_is_not_sent(){
    use ai_tool_broker::{connector_http::revocation as h,web_policy::{RemotePolicy,Limits}};
    use std::net::{IpAddr,Ipv4Addr};
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=o::custody::Book::new(s.clone()).unwrap();
    book.admit(&mut manager,&b,revocable_token(&s,true,false),6,true,false).unwrap();
    let mut batch=book.disconnect(&mut manager,&b,7,true,true).unwrap().unwrap();
    let (_,r)=batch.next(&b,8).unwrap().unwrap();let p=ask(&r);let a=p.approve(&r,8,100).unwrap();
    let attempt=batch.authorize_next(&b,&p,a,8,true).unwrap();
    let mut remote=RemotePolicy::new(s,vec!["auth.example.com".into()],Limits{redirects:0,wire_bytes:65536,decoded_bytes:65536}).unwrap();
    remote.set_enabled(true);
    let ip=Ipv4Addr::new(8,8,8,8);let other=Ipv4Addr::new(1,1,1,1);let answers=[IpAddr::V4(ip),IpAddr::V4(other)];
    let post=h::plan_post(&remote,&attempt,&b,9,&answers,ip).unwrap();
    let dns=h::plan_dns(&remote,&attempt,&b,9).unwrap();
    assert_ne!(post.request().fingerprint,dns.request().fingerprint);
    let p=ask(post.request());let a=p.approve(post.request(),9,100).unwrap();drop(post);
    let receipt=h::send(&remote,attempt,&b,&answers,other,&p,a,|id|book.revocation_live(&b,id,10).then_some(10),std::future::pending()).await;
    batch.finish(receipt,10).unwrap();assert_eq!(batch.statuses()[0].outcome,o::revocation::Outcome::NotSent);
}

#[test]
fn outstanding_revocation_fences_reconnect_and_lost_batch(){
    use o::custody::{Book,State};
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=Book::new(s.clone()).unwrap();
    book.admit(&mut manager,&b,revocable_token(&s,true,false),6,true,false).unwrap();
    let mut batch=book.disconnect(&mut manager,&b,7,true,true).unwrap().unwrap();
    let id=batch.id();
    assert!(book.revocation_live(&b,id,8));
    assert!(!book.revocation_live(&b,[0;32],8));
    assert!(book.disconnect(&mut manager,&b,8,true,false).is_err());
    assert!(book.finish_revocation(&b,&batch,8).is_err());
    assert!(book.lose_revocation(&b,id,8,false).is_err());
    batch.abandon(9).unwrap();
    assert_eq!(book.finish_revocation(&b,&batch,9).unwrap(),State::Uncertain);
    assert!(!book.revocation_live(&b,id,10));
    assert!(book.finish_revocation(&b,&batch,10).is_err());
}
#[test]
fn connector_invalidation_cancels_pending_remote_fence_and_local_token(){
    use o::custody::{Book,State};
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=Book::new(s.clone()).unwrap();
    book.admit(&mut manager,&b,revocable_token(&s,true,false),6,true,false).unwrap();
    let batch=book.disconnect(&mut manager,&b,7,true,true).unwrap().unwrap();
    assert_eq!(book.invalidate_connector(&mut manager,"example",8,true).unwrap(),1);
    assert!(!book.revocation_live(&b,batch.id(),9));
    assert_eq!(book.view(&b,9).unwrap().state,State::Uncertain);
    assert_eq!(book.invalidate_connector(&mut manager,"example",10,true).unwrap(),0);
    assert!(book.lose_revocation(&b,batch.id(),11,true).is_err());
}
#[test]
fn lost_batch_transitions_once_to_uncertain(){
    let (mut manager,_)=manager();let s=scope();let b=bind(&s);let mut book=o::custody::Book::new(s.clone()).unwrap();
    book.admit(&mut manager,&b,revocable_token(&s,true,false),6,true,false).unwrap();
    let batch=book.disconnect(&mut manager,&b,7,true,true).unwrap().unwrap();
    let id=batch.id();drop(batch);
    assert!(book.lose_revocation(&b,[0;32],8,true).is_err());
    book.lose_revocation(&b,id,8,true).unwrap();
    assert_eq!(book.view(&b,9).unwrap().state,o::custody::State::Uncertain);
    assert!(book.lose_revocation(&b,id,9,true).is_err());
}

fn close_attempt(manager:&mut c::ConnectorManager,target:&d::Target)->ai_tool_broker::mcp_legacy::close::Attempt{
    use ai_tool_broker::mcp_legacy as l;
    let mut s=l::Session::start(manager,target.clone(),l::Version::November2025,[5;32],7,1000,true).unwrap();
    let p=s.next(target,8).unwrap();
    s.accept(p,200,Some("fixture-session"),br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}}"#,target,9,true).unwrap();
    let p=s.next(target,10).unwrap();s.accept(p,202,None,b"",target,11,true).unwrap();
    let p=s.next(target,12).unwrap();s.accept(p,200,None,br#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#,target,13,true).unwrap();
    let plan=s.finish(target,14).unwrap().prepare_close(target,15,true).unwrap().unwrap();
    let p=ask(plan.request());let a=p.approve(plan.request(),15,1000).unwrap();
    plan.authorize(target,&p,a,16).unwrap()
}
#[test]
fn legacy_close_fences_ordinary_token_and_lost_attempt(){
    use o::custody::{Book,State};
    let(mut m,mut target)=manager();let s=scope();let b=bind(&s);let mut book=Book::new(s.clone()).unwrap();
    let token=revocable_token(&s,true,true);let auth=token.authorization_id();target.authorization=auth;
    book.admit(&mut m,&b,token,6,true,false).unwrap();
    let attempt=close_attempt(&mut m,&target);
    book.begin_session_close(&mut m,&b,&attempt,17,true).unwrap();
    assert_eq!(book.view(&b,17).unwrap().state,State::Closing);
    assert!(book.token(&m,&b,&target.endpoint,auth,17).is_err());
    assert!(book.begin_refresh(&mut m,&b,17,true).is_err());
    assert!(book.closing_token(&m,&b,&attempt,17).is_ok());
    assert!(book.lose_session_close(&b,[0;32],18,true).is_err());
    book.lose_session_close(&b,attempt.id(),18,true).unwrap();
    assert_eq!(book.view(&b,18).unwrap().state,State::Uncertain);
    assert!(book.closing_token(&m,&b,&attempt,18).is_err());
}
#[cfg(feature="mcp-http-lab")]
#[tokio::test]
async fn legacy_delete_mismatched_network_review_is_not_sent_then_oauth_revocation(){
    use ai_tool_broker::{connector_http::session_close as h,web_policy::{RemotePolicy,Limits},
        mcp_legacy::close::Outcome};
    use std::net::{IpAddr,Ipv4Addr};
    let(mut m,mut target)=manager();let s=scope();let b=bind(&s);let mut book=o::custody::Book::new(s.clone()).unwrap();
    let token=revocable_token(&s,true,true);target.authorization=token.authorization_id();
    book.admit(&mut m,&b,token,6,true,false).unwrap();
    let attempt=close_attempt(&mut m,&target);
    book.begin_session_close(&mut m,&b,&attempt,17,true).unwrap();
    let id=attempt.id();
    let token=book.closing_token(&m,&b,&attempt,18).unwrap();
    let mut remote=RemotePolicy::new(s,vec!["example.com".into()],Limits{redirects:0,wire_bytes:65536,decoded_bytes:65536}).unwrap();remote.set_enabled(true);
    let ip=Ipv4Addr::new(8,8,8,8);let other=Ipv4Addr::new(1,1,1,1);let answers=[IpAddr::V4(ip),IpAddr::V4(other)];
    let plan=h::plan_delete(&remote,&attempt,&b,token,18,&answers,ip).unwrap();
    let p=ask(plan.request());let a=p.approve(plan.request(),18,100).unwrap();drop(plan);
    let receipt=h::send(&remote,attempt,&b,token,&answers,other,&p,a,|seen|(seen==id).then_some(19),std::future::pending()).await;
    let(outcome,batch)=book.finish_session_close(&b,receipt,19,true,true).unwrap();
    assert_eq!(outcome,Outcome::NotSent);assert!(batch.is_some());
    assert_eq!(book.view(&b,20).unwrap().state,o::custody::State::Revoking);
}


#[cfg(feature="mcp-http-lab")]
#[test]
fn reviewed_read_plan_enforces_strict_schema_and_live_generation(){
    use ai_tool_broker::{mcp_call::{Plan,Profile,Error},toolset::{ToolKey,ToolExposureMode}};
    let(mut manager,target)=manager();
    let mut discovery=d::Session::start(&mut manager,target.clone(),[5;32],1,1000,true).unwrap();
    let p=discovery.next(&target,2).unwrap();
    let raw=br#"{"jsonrpc":"2.0","id":1,"result":{"resultType":"complete","ttlMs":1000,"tools":[{"name":"a","inputSchema":{"type":"object","properties":{"limit":{"type":"integer","minimum":1,"maximum":10}},"required":["limit"],"additionalProperties":false}}]}}"#;
    assert!(discovery.accept(p,raw,&target,3,true).unwrap());
    let snap=discovery.finish(&target,4).unwrap();
    let digest=snap.candidates(&target,5).unwrap()[0].schema_hash;
    snap.publish(&mut manager,&target,&[d::ReviewedTool{name:"a".into(),schema_hash:digest,action:Action::Read}],snap.digest(),6,true).unwrap();
    let key=ToolKey{connector:"example".into(),account:"account".into(),name:"a".into(),version:"1".into()};
    assert!(manager.exposure(&target.binding,&key,7).is_err());
    let revision=manager.selection_snapshot(8,true).unwrap().revision;
    let changes=[c::selection::Change{key:key.clone(),schema:digest,mode:ToolExposureMode::OnDemand}];
    let review=manager.preview_selection_fresh(&target.binding,revision,&changes,false,9,true).unwrap();
    let policy=ask(review.request());
    let approval=review.approve(&policy,10,true).unwrap();
    manager.apply_selection(review,&target.binding,&policy,approval,10,true,|_,_|true).unwrap();
    let exposure=manager.exposure(&target.binding,&key,11).unwrap();
    for invalid in [r#"{"limit":0}"#,r#"{"limit":11}"#,r#"{"limit":1,"limit":2}"#,r#"{"limit":2,"extra":1}"#]{
        let mut reached=false;
        let result=Plan::prepare_json(&mut manager,&target,Profile::Stateless(&snap),exposure.clone(),invalid,12,100,
            |_,_,_|{reached=true;true});
        assert!(matches!(result,Err(Error::Invalid)));
        assert!(!reached);
    }
    let plan=Plan::prepare_json(&mut manager,&target,Profile::Stateless(&snap),exposure.clone(),r#"{"limit":2}"#,13,100,
        |_,_,args|args["limit"]==2).unwrap();
    assert_eq!(plan.name(),"a");
    assert_eq!(plan.request().action,Action::Read);
    manager.select(&target.binding,&key,ToolExposureMode::Off,14).unwrap();
    assert!(matches!(Plan::prepare_json(&mut manager,&target,Profile::Stateless(&snap),exposure,r#"{"limit":2}"#,15,100,|_,_,_|true),Err(Error::Stale)));
}

#[test]
fn discovery_preserves_duplicate_schema_keys_for_strict_review(){
    let(mut manager,target)=manager();
    let mut discovery=d::Session::start(&mut manager,target.clone(),[5;32],1,1000,true).unwrap();
    let p=discovery.next(&target,2).unwrap();
    let raw=br#"{"jsonrpc":"2.0","id":1,"result":{"resultType":"complete","ttlMs":1000,"tools":[{"name":"a","inputSchema":{"type":"object","type":"object","properties":{},"additionalProperties":false}}]}}"#;
    assert!(discovery.accept(p,raw,&target,3,true).unwrap());
    let snap=discovery.finish(&target,4).unwrap();
    let tool=snap.candidates(&target,5).unwrap()[0].schema_hash;
    let schema=snap.schema(&target,"a",tool,5,true).unwrap();
    let text=std::str::from_utf8(schema).unwrap();
    assert_eq!(text.matches(r#""type""#).count(),2);
    assert!(ai_tool_broker::schema::Schema::parse(text).is_err());
}


#[test]
fn remote_projection_requires_two_exact_reviews_and_authoritative_receipt(){
    use sha2::{Digest,Sha256};
    let scope=scope();let mut draft=entry();draft.manifest_sha256=[0;32];
    let entry=m::remote_manifest::seal(draft).unwrap();
    let raw=m::encode(vec![entry.clone()]).unwrap();let digest=Sha256::digest(&raw).into();
    let mut catalog=m::Catalog::new(scope.clone(),[2;32]).unwrap();
    let mut manager=c::ConnectorManager::new(scope.clone(),[3;32]).unwrap();
    let ev=m::Evidence{key:entry.key.clone(),entry_digest:m::entry_digest(&entry).unwrap(),
        trust:m::Trust::PublisherReviewed,evidence:[4;32]};
    let generation=catalog.load(&scope,0,&raw,digest,&[ev],1,1000).unwrap();
    let change=catalog.prepare_fresh(&scope,generation,m::Operation::Install,&entry.key,2).unwrap();
    let catalog_policy=ask(change.request());
    let approval=catalog_policy.approve(change.request(),2,50).unwrap();
    assert!(matches!(catalog.authorize_remote(&scope,change,&manager,&catalog_policy,approval,3,100),Err(m::Error::Denied)));
    let change=catalog.prepare_fresh(&scope,generation,m::Operation::Install,&entry.key,4).unwrap();
    let plan=j::Plan::prepare(&scope,&change,None,None,"manifest",[9;32],"review",false).unwrap();
    let catalog_policy=ask(change.request());
    let approval=catalog_policy.approve(change.request(),4,100).unwrap();
    let next=change.next().unwrap().clone();
    let authorized=catalog.authorize_remote(&scope,change,&manager,&catalog_policy,approval,5,100).unwrap();
    catalog.check_authorized_remote(&scope,&authorized,&manager,6).unwrap();
    let request=j::journal_request(&scope,&plan).unwrap();
    assert_ne!(request.fingerprint,authorized.change().request().fingerprint);
    let journal_policy=ask(&request);
    let second=journal_policy.approve(&request,6,100).unwrap();
    plan.authorize_commit(&scope,&journal_policy,second,7).unwrap();
    let head=j::Head{installation:entry.key.id.clone(),revision:1,activation:1,
        active:Some(j::Version{revision:1,installed:next}),retired:false};
    let step=plan.step().fingerprint;
    let receipt=plan.confirm(&scope,j::Committed{step,head:head.clone(),evidence:[10;32],accounts_revoked:true},true).unwrap();
    let generation=catalog.project_remote(&scope,authorized,&mut manager,receipt,8).unwrap();
    assert_eq!(catalog.installed(&scope).unwrap().len(),1);
    assert_eq!(manager.health(&c::AccountKey{connector:entry.key.id.clone(),account:"account".into()},9).unwrap(),c::Health::Installed);
    let mut restored=m::Catalog::new(scope.clone(),[11;32]).unwrap();
    let mut fresh=c::ConnectorManager::new(scope.clone(),[12;32]).unwrap();
    restored.restore_remote_installations(&scope,0,&mut fresh,vec![m::RemoteInstallation{head,entry:entry.clone(),history:vec![]}],10,true).unwrap();
    assert_eq!(restored.installed(&scope).unwrap(),catalog.installed(&scope).unwrap());
    assert_eq!(fresh.health(&c::AccountKey{connector:entry.key.id.clone(),account:"account".into()},11).unwrap(),c::Health::Installed);
    let page=restored.page(&scope,restored.revision(),&m::Filter::default(),None,10,12).unwrap();
    assert_eq!(page.cards[0].trust,m::Trust::Unverified);
    assert!(restored.prepare_fresh(&scope,restored.revision(),m::Operation::Update,&entry.key,13).is_err());
    assert_eq!(generation,catalog.revision());
}


#[test]
fn selection_approval_is_inert_until_projection(){
    use ai_tool_broker::toolset::{ToolKey,ToolExposureMode};
    let (mut manager,target)=manager();
    let mut discovery=d::Session::start(&mut manager,target.clone(),[5;32],1,1000,true).unwrap();
    let p=discovery.next(&target,2).unwrap();
    assert!(discovery.accept(p,&page(1,"a",None),&target,3,true).unwrap());
    let snapshot=discovery.finish(&target,4).unwrap();
    let digest=snapshot.candidates(&target,5).unwrap()[0].schema_hash;
    snapshot.publish(&mut manager,&target,&[d::ReviewedTool{name:"a".into(),schema_hash:digest,action:Action::Read}],snapshot.digest(),6,true).unwrap();
    assert_eq!(manager.discovery_digest(&target.binding,7).unwrap(),snapshot.digest());
    let key=ToolKey{connector:"example".into(),account:"account".into(),name:"a".into(),version:"1".into()};
    let rev=manager.selection_snapshot(8,true).unwrap().revision;
    let changes=[c::selection::Change{key:key.clone(),schema:digest,mode:ToolExposureMode::OnDemand}];
    let review=manager.preview_selection_fresh(&target.binding,rev,&changes,false,9,true).unwrap();
    let policy=ask(review.request());
    let approval=policy.approve(review.request(),9,12).unwrap();
    let authorized=manager.authorize_selection(review,&target.binding,&policy,approval,10,true,|_,_|true).unwrap();
    assert!(manager.exposure(&target.binding,&key,11).is_err());
    assert_eq!(authorized.expires_ms(),12);
    assert!(manager.project_selection(authorized,&target.binding,12,true,|_,_|true).is_err());
    assert!(manager.exposure(&target.binding,&key,13).is_err());
    let review=manager.preview_selection_fresh(&target.binding,rev,&changes,false,14,true).unwrap();
    let policy=ask(review.request());
    let approval=review.approve(&policy,15,true).unwrap();
    let authorized=manager.authorize_selection(review,&target.binding,&policy,approval,15,true,|_,_|true).unwrap();
    assert!(manager.exposure(&target.binding,&key,16).is_err());
    manager.project_selection(authorized,&target.binding,17,true,|_,_|true).unwrap();
    assert!(manager.exposure(&target.binding,&key,18).is_ok());
}

#[test]
fn selection_cannot_project_after_account_invalidation(){
    use ai_tool_broker::toolset::{ToolKey,ToolExposureMode};
    let (mut manager,target)=manager();
    let mut discovery=d::Session::start(&mut manager,target.clone(),[5;32],1,1000,true).unwrap();
    let p=discovery.next(&target,2).unwrap();
    discovery.accept(p,&page(1,"a",None),&target,3,true).unwrap();
    let snapshot=discovery.finish(&target,4).unwrap();
    let digest=snapshot.candidates(&target,5).unwrap()[0].schema_hash;
    snapshot.publish(&mut manager,&target,&[d::ReviewedTool{name:"a".into(),schema_hash:digest,action:Action::Read}],snapshot.digest(),6,true).unwrap();
    let key=ToolKey{connector:"example".into(),account:"account".into(),name:"a".into(),version:"1".into()};
    let rev=manager.selection_snapshot(7,true).unwrap().revision;
    let changes=[c::selection::Change{key:key.clone(),schema:digest,mode:ToolExposureMode::OnDemand}];
    let review=manager.preview_selection_fresh(&target.binding,rev,&changes,false,8,true).unwrap();
    let policy=ask(review.request());
    let approval=review.approve(&policy,9,true).unwrap();
    let authorized=manager.authorize_selection(review,&target.binding,&policy,approval,9,true,|_,_|true).unwrap();
    manager.disconnect(&target.binding.key).unwrap();
    assert!(manager.project_selection(authorized,&target.binding,10,true,|_,_|true).is_err());
    assert!(manager.discovery_digest(&target.binding,11).is_err());
    assert!(manager.exposure(&target.binding,&key,12).is_err());
}

#[test]
fn saved_manual_endpoint_requires_exact_fresh_operator_review(){
    use sha2::{Digest,Sha256};
    let s=scope();
    let draft=m::custom::Draft{id:"saved".into(),version:"1".into(),endpoint:"https://example.com/mcp".into()};
    let e=m::custom::draft_entry(&draft).unwrap();
    let raw=m::encode(vec![e.clone()]).unwrap();let digest=Sha256::digest(&raw).into();
    let mut cat=m::Catalog::new(s.clone(),[1;32]).unwrap();
    let r=cat.restore_offline(&s,0,&raw,digest,1,100,2).unwrap();
    assert!(cat.prepare(&s,r,m::Operation::Install,&e.key,[2;32],3).is_err());
    let mut changed=draft.clone();changed.endpoint="https://other.example.com/mcp".into();
    assert!(cat.preview_saved_custom(&s,r,&changed,[3;32],4,true).is_err());
    let review=cat.preview_saved_custom(&s,r,&draft,[4;32],5,true).unwrap();
    let policy=ask(review.request());let approval=review.approve(&policy,5,true).unwrap();
    let r=cat.apply_custom_remote(&s,review,&policy,approval,6,true).unwrap();
    assert_eq!(cat.expires_ms(),100);
    assert_eq!(cat.cache_bytes(&s,r).unwrap(),raw);
    assert!(cat.prepare(&s,r,m::Operation::Install,&e.key,[5;32],7).is_ok());
    assert!(cat.preview_saved_custom(&s,r,&draft,[6;32],100,true).is_err());
}

#[test]
fn restored_history_rolls_back_without_registry_cache_only_after_durable_receipt(){
    let s=scope();
    let mut draft=entry();draft.manifest_sha256=[0;32];
    let old=m::remote_manifest::seal(draft.clone()).unwrap();
    draft.key.version="2".into();
    let active=m::remote_manifest::seal(draft).unwrap();
    let installed=|e:&m::Entry|m::Installed{key:e.key.clone(),digest:m::entry_digest(e).unwrap(),manifest:e.manifest_sha256};
    let prior=j::Version{revision:1,installed:installed(&old)};
    let head=j::Head{installation:active.key.id.clone(),revision:2,activation:2,
        active:Some(j::Version{revision:2,installed:installed(&active)}),retired:false};
    let mut cat=m::Catalog::new(s.clone(),[1;32]).unwrap();
    let mut manager=c::ConnectorManager::new(s.clone(),[2;32]).unwrap();
    let revision=cat.restore_remote_installations(&s,0,&mut manager,vec![m::RemoteInstallation{
        head:head.clone(),entry:active.clone(),history:vec![(prior.installed.clone(),old.clone())]}],10,true).unwrap();
    assert_eq!(cat.rollback_candidates(&s,&old.key.id).unwrap(),vec![prior.installed.clone()]);
    assert_eq!(cat.expires_ms(),0);
    assert!(cat.prepare_fresh(&s,revision,m::Operation::Update,&old.key,11).is_err());
    let change=cat.prepare_journal_rollback_fresh(&s,revision,&old.key,12).unwrap();
    let policy=ask(change.request());
    let approval=change.approve(&policy,12,100,true).unwrap();
    assert_eq!(cat.apply(&s,change,approval,&mut manager,&policy,13,true),Err(m::Error::Denied));
    let change=cat.prepare_journal_rollback_fresh(&s,revision,&old.key,14).unwrap();
    let plan=j::Plan::prepare(&s,&change,Some(head.clone()),Some(prior.clone()),"manifest",[3;32],"review",false).unwrap();
    let policy=ask(change.request());let approval=policy.approve(change.request(),14,100).unwrap();
    let auth=cat.authorize_remote(&s,change,&manager,&policy,approval,15,100).unwrap();
    let request=j::journal_request(&s,&plan).unwrap();
    let policy=ask(&request);let approval=policy.approve(&request,15,100).unwrap();
    plan.authorize_commit(&s,&policy,approval,16).unwrap();
    let step=plan.step().fingerprint;
    let receipt=plan.confirm(&s,j::Committed{step,head:j::Head{installation:head.installation,revision:2,
        activation:3,active:Some(prior),retired:false},evidence:[4;32],accounts_revoked:true},true).unwrap();
    let revision=cat.project_remote(&s,auth,&mut manager,receipt,17).unwrap();
    assert_eq!(cat.installed(&s).unwrap(),vec![installed(&old)]);
    assert_eq!(cat.rollback_candidates(&s,&old.key.id).unwrap(),vec![installed(&active)]);
    assert_eq!(cat.expires_ms(),0);
    let page=cat.page(&s,revision,&m::Filter::default(),None,10,18).unwrap();
    assert!(page.cards.iter().all(|c|c.trust==m::Trust::Unverified));
    assert_eq!(manager.health(&c::AccountKey{connector:old.key.id,account:"account".into()},19).unwrap(),c::Health::Installed);
}

#[test]
fn negative_registry_cache_survives_expiry_and_cannot_grant_historical_rollback(){
    use sha2::{Digest,Sha256};
    let s=scope();let mut draft=entry();draft.manifest_sha256=[0;32];draft.source=m::Origin::Registry;
    let old=m::remote_manifest::seal(draft.clone()).unwrap();
    draft.key.version="2".into();let active=m::remote_manifest::seal(draft).unwrap();
    let installed=|e:&m::Entry|m::Installed{key:e.key.clone(),digest:m::entry_digest(e).unwrap(),manifest:e.manifest_sha256};
    let records=||vec![m::RemoteInstallation{head:j::Head{installation:active.key.id.clone(),revision:2,activation:2,
        active:Some(j::Version{revision:2,installed:installed(&active)}),retired:false},
        entry:active.clone(),history:vec![(installed(&old),old.clone())]}];
    let blocked=std::collections::BTreeSet::from([old.key.clone()]);
    let raw=m::encode_with_registry_blocks(vec![old.clone()],blocked.clone()).unwrap();
    let mut cat=m::Catalog::new(s.clone(),[1;32]).unwrap();
    let rev=cat.restore_offline(&s,0,&raw,Sha256::digest(&raw).into(),1,10,20).unwrap();
    assert_eq!(cat.registry_blocks(&s).unwrap(),blocked);
    let mut mgr=c::ConnectorManager::new(s.clone(),[2;32]).unwrap();
    let rev=cat.restore_remote_installations(&s,rev,&mut mgr,records(),21,true).unwrap();
    assert!(cat.prepare_journal_rollback_fresh(&s,rev,&old.key,22).is_err());
    let saved=cat.cache_bytes(&s,rev).unwrap();
    let mut reopened=m::Catalog::new(s.clone(),[3;32]).unwrap();
    reopened.restore_offline(&s,0,&saved,Sha256::digest(&saved).into(),1,10,23).unwrap();
    assert_eq!(reopened.registry_blocks(&s).unwrap(),blocked);
    // Deleting/rebuilding the cache must not become an authorization.
    let mut empty=m::Catalog::new(s.clone(),[4;32]).unwrap();
    let mut mgr=c::ConnectorManager::new(s.clone(),[5;32]).unwrap();
    let rev=empty.restore_remote_installations(&s,0,&mut mgr,records(),24,true).unwrap();
    assert!(empty.prepare_journal_rollback_fresh(&s,rev,&old.key,25).is_err());
}
