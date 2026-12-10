#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_persistence::portable_settings::{Profile,Field,Impact,Compaction,execution::*};
use ai_runtime::{BackendRequest,Profile as R};
use std::time::Duration;
fn base()->R{R{backend:BackendRequest::Cpu,context:4096,max_output:128,threads:4,gpu_layers:0,startup_deadline:Duration::from_secs(30),generation_deadline:Duration::from_secs(60)}}
fn budget()->RunBudget{RunBudget{model_steps:16,tool_calls:32,total_tokens:32768,deadline_ms:600000,repeats:2,parallel_children:2,parallel_jobs:1}}
fn caps()->Ceilings{Ceilings{context:8192,max_output:512,threads:8,gpu_layers:0,startup_deadline:Duration::from_secs(60),generation_deadline:Duration::from_secs(120),budget:budget()}}
#[test]
fn explicit_profile_preserves_fixed_point_sampling_and_rejects_bad_fields(){
    let p=Profile::parse(br#"{"version":2,"settings":{"temperature_milli":700,"top_p_milli":950,"top_k":40,"seed":42}}"#).unwrap();
    assert_eq!(sampling(&p).temperature_milli,Some(700));assert_eq!(Profile::parse(&p.encode().unwrap()).unwrap(),p);
    assert!(matches!(prepare_local(&p,base(),64,budget(),caps()),Err(Error::UnsupportedSampling)));
    assert_eq!(unsupported_for_current_runtime(&p),vec![Field::Temperature,Field::TopP,Field::TopK,Field::Seed]);
    for raw in [br#"{"version":2,"settings":{"temperature_milli":2001}}"#.as_slice(),br#"{"version":2,"settings":{"top_p_milli":0}}"#,br#"{"version":2,"settings":{"api_budget_cents":1}}"#,br#"{"version":2,"settings":{"network":"allow"}}"#]{assert!(Profile::parse(raw).is_err());}
}
#[test]
fn runtime_mapping_and_remaining_context(){
    let p=Profile{context_tokens:Some(8192),max_output_tokens:Some(256),context_margin_tokens:Some(128),threads:Some(6),agent_model_steps:Some(8),..Default::default()};
    let a=prepare_local(&p,base(),64,budget(),caps()).unwrap();
    assert_eq!(a.runtime().context,8192);assert_eq!(a.runtime().threads,6);assert_eq!(a.input_limit(),7808);assert_eq!(a.budget().model_steps,8);
    assert_eq!(a.runtime().backend,BackendRequest::Cpu);assert_eq!(a.budget().tool_calls,32);
}
#[test]
fn no_silent_clamping_or_fallback(){
    let p=Profile{context_tokens:Some(16384),..Default::default()};
    assert!(matches!(prepare_local(&p,base(),64,budget(),caps()),Err(Error::HostLimit)));
    let p=Profile{gpu_layers:Some(10),..Default::default()};
    assert!(matches!(prepare_local(&p,base(),64,budget(),caps()),Err(Error::Runtime(ai_runtime::ConfigError::Layers))));
    let p=Profile{agent_tool_calls:Some(33),..Default::default()};
    assert!(matches!(prepare_local(&p,base(),64,budget(),caps()),Err(Error::HostLimit)));
    let p=Profile{context_tokens:Some(128),context_margin_tokens:Some(128),..Default::default()};
    assert!(p.validate_values().is_err());
    let p=Profile{compaction:Some(Compaction::Absolute400k),..Default::default()};
    assert!(matches!(prepare_local(&p,base(),64,budget(),caps()),Err(Error::UnsupportedCompaction)));
}
#[test]
fn impact_is_explicit_and_unset_is_not_a_default(){
    assert_eq!(Field::Theme.impact(),Impact::LiveUi);assert_eq!(Field::ContextTokens.impact(),Impact::RuntimeReload);
    assert_eq!(Field::Temperature.impact(),Impact::NextRun);assert_eq!(Field::ParallelJobs.impact(),Impact::NextDispatch);
    let p=Profile::default();let a=prepare_local(&p,base(),64,budget(),caps()).unwrap();
    assert_eq!(a.runtime().context,base().context);assert_eq!(a.budget(),budget());
}
