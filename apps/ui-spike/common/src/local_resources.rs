//! Explicit one-shot local host observation using the F18/F19 node contracts.
//! No daemon connection, background polling, process launch, reservation or placement.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_node_contracts::{inventory::{self,Inventory,Limit},resources::{self,ResourceObservation,Sample,Delta,CpuLimit}};
use std::{sync::atomic::AtomicBool,time::{Duration,Instant}};
const INTERFACE_LIMIT:usize=16;
const SAMPLE_STEPS:u8=10;
const STEP_MS:u64=25;
pub(crate) struct Snapshot{inventory:Inventory,resources:ResourceObservation,delta:Option<Delta>}
fn sample(observation:&ResourceObservation,elapsed_ms:u64)->Sample{
    // Private to a single collection. Never combines samples from different workers.
    Sample{epoch:1,elapsed_ms,cpu:observation.cpu,network:observation.network.clone()}
}
pub(crate) fn run(cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    let inventory=inventory::local_inventory();
    let before=resources::observe();
    let start=Instant::now();
    for _ in 0..SAMPLE_STEPS{
        catalog_capture::check(cancel)?;
        std::thread::sleep(Duration::from_millis(STEP_MS));
    }
    catalog_capture::check(cancel)?;
    let after=resources::observe();
    let elapsed=u64::try_from(start.elapsed().as_millis()).map_err(|_|Failure::Limit)?;
    catalog_capture::check(cancel)?;
    if inventory.schema_version!=1||before.schema_version!=1||after.schema_version!=1
        ||inventory.os!=before.os||inventory.os!=after.os{return Err(Failure::Invalid);}
    let delta=resources::delta(&sample(&before,0),&sample(&after,elapsed));
    Ok(Snapshot{inventory,resources:after,delta})
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn unknown(l:Locale)->String{tr(l,"Unknown","Desconocido").into()}
fn number<T:std::fmt::Display>(l:Locale,value:Option<T>)->String{value.map_or_else(||unknown(l),|n|n.to_string())}
fn bytes(l:Locale,value:Option<u64>)->String{
    value.map_or_else(||unknown(l),|n|format!("{n} B ({:.2} MiB)",n as f64/1_048_576.0))
}
fn limit(l:Locale,value:Option<Limit>)->String{match value{
    Some(Limit::Unlimited)=>tr(l,"No finite visible limit","Sin límite visible finito").into(),
    Some(Limit::Bytes(n))=>bytes(l,Some(n)),None=>unknown(l),
}}
fn support(l:Locale,value:Option<bool>)->String{match value{
    Some(true)=>tr(l,"Yes","Sí").into(),Some(false)=>tr(l,"No","No").into(),None=>unknown(l),
}}
impl Snapshot{
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let i=&self.inventory;let r=&self.resources;
        let mut rows=vec![
            format!("{}: {} / {}",tr(l,"Local host","Equipo local"),i.os,i.arch),
            format!("{}: {}",tr(l,"Available logical parallelism","Paralelismo lógico disponible"),number(l,i.logical_parallelism)),
            format!("AVX2: {} · FMA: {}",support(l,i.avx2),support(l,i.fma)),
            format!("{}: {}",tr(l,"Kernel-visible RAM","RAM visible por el kernel"),bytes(l,r.kernel_memory.map(|m|m.visible_bytes))),
            format!("{}: {}",tr(l,"Available RAM","RAM disponible"),bytes(l,r.kernel_memory.map(|m|m.available_bytes))),
            format!("{}: {}",tr(l,"Visible cgroup hard limit","Límite duro visible de cgroup"),limit(l,r.visible_memory_limits.map(|m|m.hard))),
            format!("{}: {}",tr(l,"Visible cgroup high limit","Límite alto visible de cgroup"),limit(l,r.visible_memory_limits.map(|m|m.high))),
            format!("{}: {}",tr(l,"Visible hard headroom","Margen duro visible"),bytes(l,r.visible_memory_limits.and_then(|m|m.hard_headroom))),
            format!("{}: {}",tr(l,"Visible high headroom","Margen alto visible"),bytes(l,r.visible_memory_limits.and_then(|m|m.high_headroom))),
            format!("{}: {}",tr(l,"Effective cpuset count","Número efectivo de CPU en cpuset"),number(l,r.effective_cpuset_count)),
        ];
        let quota=match r.visible_cpu_limit{
            Some(CpuLimit::Unlimited)=>tr(l,"No finite visible quota","Sin cuota visible finita").into(),
            Some(CpuLimit::Quota(q))=>format!("{} / {} µs",q.quota_us,q.period_us),
            None=>unknown(l),
        };
        rows.push(format!("{}: {quota}",tr(l,"Visible CPU quota","Cuota visible de CPU")));
        let delta=self.delta.as_ref();
        rows.push(format!("{}: {} ms",tr(l,"Sample interval","Intervalo de muestra"),number(l,delta.map(|d|d.duration_ms))));
        let cpu=delta.and_then(|d|d.cpu_busy_basis_points).map_or_else(||unknown(l),|n|format!("{:.2}%",f64::from(n)/100.0));
        rows.push(format!("{}: {cpu}",tr(l,"Aggregate host CPU busy","Ocupación agregada de CPU del equipo")));
        match delta.and_then(|d|d.interfaces.as_ref()){
            Some(interfaces)=>{
                for n in interfaces.iter().take(INTERFACE_LIMIT){
                    rows.push(format!("{} · RX {} B/s · TX {} B/s",n.interface,n.rx_bytes_per_second,n.tx_bytes_per_second));
                }
                if interfaces.len()>INTERFACE_LIMIT{
                    rows.push(format!("{}: {}",tr(l,"Additional interfaces omitted","Interfaces adicionales omitidas"),interfaces.len()-INTERFACE_LIMIT));
                }
                if interfaces.is_empty(){rows.push(tr(l,"No observed interface counters","Sin contadores de interfaz observados").into());}
            }
            None=>rows.push(format!("{}: {}",tr(l,"Network counter rates","Tasas de contadores de red"),unknown(l))),
        }
        rows.push(format!("{}: {}",tr(l,"Accelerator inventory / validated backend / reservable capacity","Inventario de aceleradores / backend validado / capacidad reservable"),unknown(l)));
        rows.push(tr(l,"Local counters only; no active network probe, remote node identity, hidden-limit guarantee or execution grant.",
            "Solo contadores locales; sin sondeo activo de red, identidad de nodo remoto, garantía de límites ocultos ni permiso de ejecución.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cancelled_before_observation(){
        assert!(matches!(run(&AtomicBool::new(true)),Err(Failure::Cancelled)));
    }
    #[test]fn unknown_is_not_zero_and_visible_unlimited_is_qualified(){
        assert_eq!(bytes(Locale::En,None),"Unknown");assert!(bytes(Locale::En,Some(0)).starts_with("0 B"));
        assert_eq!(limit(Locale::Es,Some(Limit::Unlimited)),"Sin límite visible finito");
    }
}
