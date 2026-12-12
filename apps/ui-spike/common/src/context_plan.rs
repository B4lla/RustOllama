//! Draft-only context plan. No tokenizer, prompt, history mutation, summarizer,
//! provider configuration or execution is available to this projection.
use crate::{ContextRef, Text};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompactPolicy { #[default] NativeDefault, Manual, Percent75, Percent85, Absolute400k }
impl CompactPolicy {
    pub const ALL:[Self;5]=[Self::NativeDefault,Self::Manual,Self::Percent75,Self::Percent85,Self::Absolute400k];
    pub fn label(self)->Text {
        match self {Self::NativeDefault=>Text::ContextNative,Self::Manual=>Text::ContextManual,Self::Percent75=>Text::Context75,Self::Percent85=>Text::Context85,Self::Absolute400k=>Text::Context400k}
    }
    pub fn id(self)->&'static str {
        match self {Self::NativeDefault=>"context-native",Self::Manual=>"context-manual",Self::Percent75=>"context-75",Self::Percent85=>"context-85",Self::Absolute400k=>"context-400k"}
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ContextCommand { TogglePin(ContextRef), ToggleReference(ContextRef), Policy(CompactPolicy), Preview, Apply, Cancel, Undo }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContextToken {pub generation:u64,pub revision:u64}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ContextPlan {
    pub policy:CompactPolicy,
    pub pins:u8,
    pub preview:Option<u8>,
    pub undo:Option<u8>,
}
impl ContextPlan {
    pub fn has_options(self)->bool {self.policy!=CompactPolicy::NativeDefault || self.pins!=0}
    pub fn invalidate(&mut self,refs:u8) {self.pins&=refs;self.preview=None;self.undo=None;}
    pub fn eligible(self,refs:u8)->u8 {refs & !self.pins}
    pub fn allowed(self,refs:u8,has_route:bool,command:ContextCommand)->bool {
        if self.preview.is_some() {return matches!(command,ContextCommand::Apply|ContextCommand::Cancel);}
        match command {
            ContextCommand::TogglePin(item)=>refs & item.bit()!=0,
            ContextCommand::ToggleReference(item)=>self.pins & item.bit()==0,
            ContextCommand::Policy(policy)=>has_route && policy!=self.policy,
            ContextCommand::Preview=>self.eligible(refs)!=0,
            ContextCommand::Undo=>self.undo.is_some(),
            ContextCommand::Apply|ContextCommand::Cancel=>false,
        }
    }
    pub fn apply(&mut self,refs:&mut u8,has_route:bool,command:ContextCommand)->bool {
        if !self.allowed(*refs,has_route,command) {return false;}
        match command {
            ContextCommand::TogglePin(item)=>{self.pins^=item.bit();self.undo=None;}
            ContextCommand::ToggleReference(item)=>{*refs^=item.bit();self.invalidate(*refs);}
            ContextCommand::Policy(policy)=>{self.policy=policy;self.undo=None;}
            ContextCommand::Preview=>self.preview=Some(self.eligible(*refs)),
            ContextCommand::Apply=>{
                let Some(remove)=self.preview.take() else{return false;};
                if remove==0 || remove!=self.eligible(*refs) {return false;}
                self.undo=Some(*refs);
                *refs&=!remove;
            }
            ContextCommand::Cancel=>self.preview=None,
            ContextCommand::Undo=>{
                let Some(previous)=self.undo.take() else{return false;};
                *refs=previous;
                self.pins&=*refs;
            }
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_removes_only_unpinned_and_undo_restores_exact_set() {
        let mut p=ContextPlan::default();let mut refs=7;
        assert!(p.apply(&mut refs,true,ContextCommand::TogglePin(ContextRef::Source)));
        assert!(!p.apply(&mut refs,true,ContextCommand::ToggleReference(ContextRef::Source)));
        assert!(p.apply(&mut refs,true,ContextCommand::Preview));
        assert_eq!(p.preview,Some(6));assert_eq!(refs,7);
        assert!(!p.apply(&mut refs,true,ContextCommand::ToggleReference(ContextRef::Terminal)));
        assert!(p.apply(&mut refs,true,ContextCommand::Apply));
        assert_eq!(refs,1);assert_eq!(p.pins,1);
        assert!(p.apply(&mut refs,true,ContextCommand::Undo));assert_eq!(refs,7);
        assert!(!p.apply(&mut refs,true,ContextCommand::Undo));
    }
    #[test]
    fn preview_cancel_and_edit_invalidation_do_not_remove_items() {
        let mut p=ContextPlan::default();let mut refs=2;
        assert!(p.apply(&mut refs,false,ContextCommand::Preview));
        assert!(p.apply(&mut refs,false,ContextCommand::Cancel));assert_eq!(refs,2);
        assert!(p.apply(&mut refs,false,ContextCommand::Preview));
        p.invalidate(refs);
        assert!(!p.apply(&mut refs,false,ContextCommand::Apply));
        assert_eq!(refs,2);
    }
    #[test]
    fn policy_is_request_only_and_requires_route() {
        let mut p=ContextPlan::default();let mut refs=0;
        assert!(!p.apply(&mut refs,false,ContextCommand::Policy(CompactPolicy::Absolute400k)));
        assert!(p.apply(&mut refs,true,ContextCommand::Policy(CompactPolicy::Absolute400k)));
        assert!(p.has_options());
        assert!(!p.apply(&mut refs,true,ContextCommand::Preview));
    }
}
