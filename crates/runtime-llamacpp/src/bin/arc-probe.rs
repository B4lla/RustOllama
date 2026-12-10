//! Explicit laboratory launcher of a reviewed native AGP1 helper.
//! No product dispatch, downloads, model input, remote sockets or OS tree proof.
use ai_runtime_llamacpp::arc_probe::{self,Backend,Capture,Revision};
use sha2::{Digest,Sha256};
use std::{
    env,ffi::OsString,fs::{self,File},io::{self,Read},
    path::{Path,PathBuf},process::{ExitCode,Stdio},time::Duration,
};
use tokio::{io::{AsyncRead,AsyncReadExt},process::{Child,Command},time::timeout};

const HELP:&str="arc-probe <helper> <sha256> <private-dir> <revision> <CPU|VULKAN|SYCL> <seconds> inventory\n\
arc-probe <helper> <sha256> <private-dir> <revision> <CPU|VULKAN|SYCL> <seconds> graph <CPU|VULKAN|SYCL> <device-name> <runtime-id-or-dash>\n\
Laboratory only; trusted reviewed files/SDK/loader, one exclusive host allocation. No model or physical proof.\n";
const MAX_BINARY:u64=1024*1024*1024;
const MAX_STDERR:usize=1024*1024;
fn err(s:&'static str)->io::Error{io::Error::other(s)}
fn arg(s:&OsString)->io::Result<&str>{s.to_str().ok_or_else(||err("invalid text argument"))}
fn trusted(path:&Path,dir:bool)->io::Result<PathBuf>{
    if !path.is_absolute(){return Err(err("absolute reviewed path required"));}
    let m=fs::symlink_metadata(path)?;
    if m.file_type().is_symlink()||if dir{!m.is_dir()}else{!m.is_file()}{return Err(err("invalid path"));}
    #[cfg(windows)]
    {use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err(err("reparse path rejected"));}}
    #[cfg(unix)]
    if dir{use std::os::unix::fs::PermissionsExt;if m.permissions().mode()&0o077!=0{return Err(err("private directory permissions required"));}}
    path.canonicalize()
}
fn verify_binary(path:&Path,expected:&str)->io::Result<()>{
    if expected.len()!=64||!expected.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')){return Err(err("invalid SHA-256"));}
    let mut f=File::open(path)?;let size=f.metadata()?.len();
    if size==0||size>MAX_BINARY{return Err(err("binary size limit"));}
    let mut hash=Sha256::new();let mut buf=[0;64*1024];let mut bytes=0u64;
    loop{
        let n=f.read(&mut buf)?;if n==0{break;}
        bytes=bytes.checked_add(n as u64).ok_or_else(||err("binary size limit"))?;
        if bytes>size{return Err(err("binary changed"));}
        hash.update(&buf[..n]);
    }
    if bytes!=size||format!("{:x}",hash.finalize())!=expected{return Err(err("binary checksum mismatch"));}
    Ok(())
}
#[derive(Debug)]
enum Mode{Inventory,Graph{backend:Backend,name:String,id:Option<String>}}
struct Config{helper:PathBuf,dir:PathBuf,revision:Revision,variant:Backend,deadline:Duration,mode:Mode}
impl Config{
    fn parse(args:&[OsString])->io::Result<Self>{
        let [helper,hash,dir,revision,variant,seconds,rest @ ..]=args else{return Err(err("invalid arguments"));};
        let revision=Revision::parse(arg(revision)?).map_err(|_|err("invalid revision"))?;
        let variant=Backend::parse(arg(variant)?).map_err(|_|err("invalid variant"))?;
        let seconds=arg(seconds)?.parse::<u64>().map_err(|_|err("invalid timeout"))?;
        if !(1..=600).contains(&seconds){return Err(err("timeout outside lab range"));}
        let mode=match rest{
            [command] if command=="inventory"=>Mode::Inventory,
            [command,backend,name,id] if command=="graph"=>{
                let backend=Backend::parse(arg(backend)?).map_err(|_|err("invalid backend"))?;
                let name=arg(name)?;let id=arg(id)?;
                if backend!=Backend::Cpu&&backend!=variant||!arc_probe::token(name)||
                    id!="-"&&!arc_probe::token(id)||backend!=Backend::Cpu&&id=="-"{return Err(err("invalid exact device"));}
                Mode::Graph{backend,name:name.to_owned(),id:(id!="-").then(||id.to_owned())}
            }
            _=>return Err(err("invalid mode")),
        };
        let helper=trusted(Path::new(helper),false)?;let dir=trusted(Path::new(dir),true)?;
        verify_binary(&helper,arg(hash)?)?;
        Ok(Self{helper,dir,revision,variant,deadline:Duration::from_secs(seconds),mode})
    }
    fn command(&self)->Command{
        let mut c=Command::new(&self.helper);
        match &self.mode{
            Mode::Inventory=>{c.arg("inventory");}
            Mode::Graph{backend,name,id}=>{c.args(["graph",backend.label(),name,id.as_deref().unwrap_or("-")]);}
        }
        c.current_dir(&self.dir).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        // Trusted native loader environment only; no inherited GGML/SYCL
        // device selector, proxy, tokens, arbitrary flags or remote input.
        for key in ["PATH","SystemRoot","WINDIR","TEMP","TMP","TMPDIR","LD_LIBRARY_PATH"]{
            if let Some(value)=env::var_os(key){c.env(key,value);}
        }
        c
    }
    fn check(&self,capture:&Capture)->io::Result<()>{
        match (&self.mode,capture){
            (Mode::Inventory,Capture::Inventory(i)) if i.revision()==&self.revision&&i.variant()==self.variant=>Ok(()),
            (Mode::Graph{backend,name,id},Capture::Graph(g)) if g.revision()==&self.revision&&g.variant()==self.variant&&
                g.device().backend==*backend&&g.device().name==*name&&g.device().runtime_id==*id=>{
                arc_probe::verify(g,0.0).map_err(|_|err("numeric fixture mismatch"))
            }
            _=>Err(err("capture does not match request")),
        }
    }
}
async fn output(mut r:impl AsyncRead+Unpin,cap:usize,keep:bool)->io::Result<Vec<u8>>{
    let mut out=Vec::new();let mut total=0usize;let mut buf=[0;8192];
    loop{
        let n=r.read(&mut buf).await?;if n==0{break;}
        total=total.checked_add(n).ok_or_else(||err("output limit"))?;
        if total>cap{return Err(err("output limit"));}
        if keep{out.extend_from_slice(&buf[..n]);}
    }
    Ok(out)
}
async fn stop(child:&mut Child)->io::Result<()>{
    if child.try_wait()?.is_none(){child.start_kill()?;}
    timeout(Duration::from_secs(5),child.wait()).await.map_err(|_|err("direct child cleanup uncertain"))??;
    Ok(())
}
async fn run(config:Config)->io::Result<()>{
    let mut child=config.command().spawn()?;
    let stdout=child.stdout.take();let stderr=child.stderr.take();
    let result=async{
        let stdout=stdout.ok_or_else(||err("stdout unavailable"))?;
        let stderr=stderr.ok_or_else(||err("stderr unavailable"))?;
        tokio::select!{
            biased;
            signal=tokio::signal::ctrl_c()=>{signal?;Err(err("cancelled"))}
            r=timeout(config.deadline,async{
                let (data,_,status)=tokio::try_join!(output(stdout,arc_probe::MAX_CAPTURE,true),output(stderr,MAX_STDERR,false),child.wait())?;
                if !status.success(){return Err(err("native probe failed"));}
                Ok(data)
            })=>r.map_err(|_|err("deadline exceeded"))?,
        }
    }.await;
    stop(&mut child).await?;
    let data=result?;
    let capture=arc_probe::parse(&data).map_err(|_|err("invalid capture"))?;
    config.check(&capture)?;
    // Publish only after direct child reaped and complete protocol verified.
    // OS descendants, driver allocations and physical release are unknown.
    use std::io::Write as _;
    io::stdout().lock().write_all(&data)?;
    Ok(())
}
#[tokio::main(flavor="current_thread")]
async fn main()->ExitCode{
    let args:Vec<_>=env::args_os().skip(1).collect();
    if args.is_empty()||args.len()==1&&args[0]=="--help"{print!("{HELP}");return ExitCode::SUCCESS;}
    let result=match Config::parse(&args){Ok(c)=>run(c).await,Err(e)=>Err(e)};
    match result{
        Ok(())=>ExitCode::SUCCESS,
        Err(e)=>{eprintln!("arc-probe: {e}");ExitCode::FAILURE}
    }
}
