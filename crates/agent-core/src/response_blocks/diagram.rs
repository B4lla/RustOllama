//! Bounded deterministic preview layout, not a general graph engine.
//! DAGs use longest-path ranks; cyclic graphs use an explicit grid fallback.
//! No executable Mermaid/D2, SVG import, external resources or subprocess.
use super::{Error,id,text};
use serde::{Deserialize,Serialize};
use std::collections::{BTreeMap,BTreeSet};
const MAX_NODES:usize=200;
const MAX_EDGES:usize=500;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Deserialize,Serialize)]
#[serde(rename_all="snake_case")]
pub enum Kind{Flow,Architecture,Dependency,Sequence,EntityRelationship}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Deserialize,Serialize)]
#[serde(rename_all="snake_case")]
pub enum Direction{TopBottom,LeftRight}
#[derive(Debug,Clone,PartialEq,Eq,Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group{pub id:String,pub label:String}
#[derive(Debug,Clone,PartialEq,Eq,Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
pub struct Node{pub id:String,pub label:String,pub group:Option<String>}
#[derive(Debug,Clone,PartialEq,Eq,Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edge{pub from:String,pub to:String,pub label:Option<String>}
#[derive(Debug,Clone,PartialEq,Eq,Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spec{pub kind:Kind,pub direction:Direction,pub nodes:Vec<Node>,pub edges:Vec<Edge>,pub groups:Vec<Group>}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Algorithm{RankedDag,CyclicGrid}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Rect{pub x:u32,pub y:u32,pub width:u32,pub height:u32}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Positioned{pub node:String,pub rect:Rect}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Layout{pub algorithm:Algorithm,pub nodes:Vec<Positioned>,pub width:u32,pub height:u32}
impl Spec{
    pub fn validate(&self)->Result<(),Error>{
        if self.nodes.is_empty()||self.nodes.len()>MAX_NODES||self.edges.len()>MAX_EDGES||self.groups.len()>32{return Err(Error::Bounds);}
        let mut groups=BTreeSet::new();
        for g in &self.groups{if !id(&g.id)||!text(&g.label,160)||!groups.insert(g.id.as_str()){return Err(Error::Schema);}}
        let mut nodes=BTreeSet::new();
        for n in &self.nodes{
            if !id(&n.id)||!text(&n.label,160)||!nodes.insert(n.id.as_str()){return Err(Error::Schema);}
            if n.group.as_ref().is_some_and(|g|!groups.contains(g.as_str())){return Err(Error::Reference);}
        }
        let mut edges=BTreeSet::new();
        for e in &self.edges{
            if !nodes.contains(e.from.as_str())||!nodes.contains(e.to.as_str()){return Err(Error::Reference);}
            if e.label.as_ref().is_some_and(|s|!text(s,160))||!edges.insert((&e.from,&e.to,&e.label)){return Err(Error::Schema);}
        }
        Ok(())
    }
    pub fn layout(&self)->Result<Layout,Error>{
        self.validate()?;
        let mut incoming:BTreeMap<&str,usize>=self.nodes.iter().map(|n|(n.id.as_str(),0)).collect();
        let mut ranks:BTreeMap<&str,u32>=self.nodes.iter().map(|n|(n.id.as_str(),0)).collect();
        let mut outgoing:BTreeMap<&str,Vec<&str>>=BTreeMap::new();
        for e in &self.edges{
            *incoming.get_mut(e.to.as_str()).ok_or(Error::Reference)?+=1;
            outgoing.entry(e.from.as_str()).or_default().push(e.to.as_str());
        }
        let mut ready:BTreeSet<_>=incoming.iter().filter_map(|(id,n)|(*n==0).then_some(*id)).collect();
        let mut visited=0;
        while let Some(n)=ready.pop_first(){
            visited+=1;let rank=*ranks.get(n).ok_or(Error::Reference)?;
            for target in outgoing.get(n).into_iter().flatten(){
                let next=ranks.get_mut(*target).ok_or(Error::Reference)?;*next=(*next).max(rank+1);
                let count=incoming.get_mut(*target).ok_or(Error::Reference)?;*count-=1;if *count==0{ready.insert(*target);}
            }
        }
        let algorithm=if visited==self.nodes.len(){Algorithm::RankedDag}else{Algorithm::CyclicGrid};
        let mut slots:BTreeMap<u32,u32>=BTreeMap::new();let mut result=Vec::new();let(mut width,mut height)=(0,0);
        for (i,(node,rank)) in ranks.into_iter().enumerate(){
            let (rank,lane)=if algorithm==Algorithm::RankedDag{
                let slot=slots.entry(rank).or_default();let lane=*slot;*slot+=1;(rank,lane)
            }else{((i/8) as u32,(i%8) as u32)};
            let (x,y)=match self.direction{Direction::TopBottom=>(lane*224+16,rank*112+16),Direction::LeftRight=>(rank*224+16,lane*112+16)};
            let rect=Rect{x,y,width:192,height:80};width=width.max(x+rect.width+16);height=height.max(y+rect.height+16);
            result.push(Positioned{node:node.into(),rect});
        }
        Ok(Layout{algorithm,nodes:result,width,height})
    }
    /// A deterministic text export with all declared relationships.
    /// This does not claim that inferred graph edges exist in source.
    pub fn plain(&self)->String{
        let mut lines=Vec::new();
        for g in &self.groups{lines.push(format!("Group {}: {}",g.id,g.label));}
        for n in &self.nodes{lines.push(format!("{}: {}{}",n.id,n.label,n.group.as_ref().map_or(String::new(),|g|format!(" [group {}]",g))));}
        for e in &self.edges{lines.push(format!("{} -> {}{}",e.from,e.to,e.label.as_ref().map_or(String::new(),|l|format!(": {}",l))));}
        lines.join("\n")
    }
}
