//! Operator-supplied evidence projection. Does not benchmark, probe devices,
//! allocate memory, reserve shared capacity or activate a runtime.
use ai_model_store::{Store,compatibility::{self,Profile,Measurement,Capacity,Fit},versioned_tags::Identity};
use serde::Deserialize;
use serde_json::{Value,json};
use std::{collections::BTreeSet,error::Error,fs::File,io::Read,path::Path};
use super::browse::{hash,hex};
type Result<T>=std::result::Result<T,Box<dyn Error>>;
pub const HELP:&str="\
model-store-probe hardware-fit ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS MANIFEST_SHA CONFIG_JSON\n\
CONFIG_JSON: context_tokens, devices (array, max 32). Each device: id, runtime_sha256, capacity (null or {host_bytes,device_bytes,runtime_sha256}), measurement (null or {manifest_sha256,runtime_sha256,context_tokens,evidence_sha256,peak_host_bytes,peak_device_bytes}).\n\
Rehashes selected local artifact; compares supplied exact benchmark and independent capacity pools only. Does not discover hardware or reserve memory.";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config{context_tokens:u64,devices:Vec<Device>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Device{id:String,runtime_sha256:String,capacity:Option<CapacityInput>,measurement:Option<MeasurementInput>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapacityInput{runtime_sha256:String,host_bytes:u64,device_bytes:u64}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MeasurementInput{manifest_sha256:String,runtime_sha256:String,context_tokens:u64,evidence_sha256:String,
    peak_host_bytes:u64,peak_device_bytes:u64}
struct DeviceInput{id:String,profile:Profile,capacity:Option<Capacity>,measurement:Option<Measurement>}
fn nonzero(s:&str)->Result<[u8;32]>{let h=hash(s)?;if h==[0;32]{return Err("zero digest".into());}Ok(h)}
fn inputs(path:&str,manifest:[u8;32])->Result<Vec<DeviceInput>>{
    let mut raw=Vec::new();File::open(path)?.take(64*1024+1).read_to_end(&mut raw)?;
    if raw.len()>64*1024{return Err("hardware evidence exceeds limit".into());}
    let cfg:Config=serde_json::from_slice(&raw).map_err(|_|"invalid hardware evidence")?;
    if cfg.context_tokens==0||cfg.devices.is_empty()||cfg.devices.len()>32{return Err("invalid device count or context".into());}
    let mut seen=BTreeSet::new();let mut result=Vec::new();
    for d in cfg.devices{
        if d.id.is_empty()||d.id.len()>128||!d.id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'))
            ||!seen.insert(d.id.clone()){return Err("invalid or duplicate device ID".into());}
        let profile=Profile{manifest_sha256:manifest,runtime_sha256:nonzero(&d.runtime_sha256)?,context_tokens:cfg.context_tokens};
        let capacity=d.capacity.map(|c|->Result<Capacity>{
            Ok(Capacity{runtime_sha256:nonzero(&c.runtime_sha256)?,host_bytes:c.host_bytes,device_bytes:c.device_bytes})
        }).transpose()?;
        let measurement=d.measurement.map(|m|->Result<Measurement>{
            if m.context_tokens==0||m.peak_host_bytes==0&&m.peak_device_bytes==0{return Err("invalid benchmark".into());}
            Ok(Measurement{profile:Profile{manifest_sha256:nonzero(&m.manifest_sha256)?,runtime_sha256:nonzero(&m.runtime_sha256)?,
                context_tokens:m.context_tokens},evidence_sha256:nonzero(&m.evidence_sha256)?,
                peak_host_bytes:m.peak_host_bytes,peak_device_bytes:m.peak_device_bytes})
        }).transpose()?;
        result.push(DeviceInput{id:d.id,profile,capacity,measurement});
    }Ok(result)
}
fn project(d:DeviceInput,context:Option<u64>)->Value{
    let fit=compatibility::assess(d.profile,context,d.measurement,d.capacity);
    let measured=d.measurement.filter(|m|m.profile==d.profile&&m.evidence_sha256!=[0;32]);
    let capacity=d.capacity.filter(|c|c.runtime_sha256==d.profile.runtime_sha256);
    let status=match fit{Fit::Unknown=>"unknown",Fit::ContextExceedsManifest=>"context_exceeds_manifest",
        Fit::HostMemoryInsufficient=>"host_memory_insufficient",Fit::DeviceMemoryInsufficient=>"device_memory_insufficient",
        Fit::MeasuredFit=>"measured_fit_conditional"};
    json!({"device":d.id,"runtime_sha256":hex(d.profile.runtime_sha256),"requested_context":d.profile.context_tokens,
        "status":status,"requirements":measured.map(|m|json!({"peak_host_bytes":m.peak_host_bytes,
            "peak_device_bytes":m.peak_device_bytes,"evidence_sha256":hex(m.evidence_sha256)})),
        "capacity":capacity.map(|c|json!({"host_bytes":c.host_bytes,"device_bytes":c.device_bytes})),
        "measurement_matches":measured.is_some(),"capacity_matches":capacity.is_some(),
        "host_memory_shortfall":measured.zip(capacity).map(|(m,c)|m.peak_host_bytes.saturating_sub(c.host_bytes)),
        "device_memory_shortfall":measured.zip(capacity).map(|(m,c)|m.peak_device_bytes.saturating_sub(c.device_bytes)),
        "evidence_independently_authenticated":false,"live_reservation":false,"runtime_loaded":null})
}
pub fn run(args:&[String])->Result<Option<Value>>{
    if args.first().map(String::as_str)!=Some("hardware-fit"){return Ok(None);}
    if args.len()!=7{return Err(HELP.into());}
    let identity=Identity{owner:nonzero(&args[2])?,library:nonzero(&args[3])?};
    let max=args[4].parse::<usize>()?;if !(1..=32768).contains(&max){return Err("invalid inventory limit".into());}
    let manifest=nonzero(&args[5])?;let devices=inputs(&args[6],manifest)?;
    let store=Store::open(Path::new(&args[1]))?;
    let inventory=store.installed_models(identity,max,true,||false)?;
    let row=inventory.rows().iter().find(|m|m.manifest==args[5]).ok_or("model not in library")?;
    let verified=store.verify_installed(identity,&inventory,&args[5],true,|_|true)?;
    Ok(Some(json!({"scope":"private_cas_lab","manifest":verified.manifest,"blob":verified.blob,
        "file_bytes":verified.bytes,"manifest_context":row.context,"architecture":row.architecture,
        "file_type":row.file_type,"blob_hash_verified":true,"memory_pools":"operator_supplied_independent_no_shared_double_count",
        "devices":devices.into_iter().map(|d|project(d,row.context)).collect::<Vec<_>>(),
        "hardware_probe_performed":false,"benchmark_performed":false,"runtime_activated":false})))
}
