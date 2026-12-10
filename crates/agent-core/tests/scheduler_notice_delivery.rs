#![cfg(feature = "scheduler-lab-sqlite")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{*, durable::*, durable::sqlite::*};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};

fn scope() -> Scope {
    Scope { owner: OwnerId::parse("o").unwrap(), workspace: WorkspaceId::parse("w").unwrap(), project: None, conversation: None }
}
fn job() -> Job {
    Job { id:"a".into(), revision:[1;32], policy:[2;32], prompt:[3;32],
        target:Target::Local{model:"fixture".into()}, context:Context::Live, timezone:"UTC".into(), recurring:false,
        occurrences:vec![Occurrence{due_ms:100,latest_start_ms:110}], missed:Missed::Skip, expires_ms:1000,
        max_tokens:10,max_runtime_ms:100,cost:None,max_attempts:2,retry_delay_ms:1,notify_local:true }
}
struct Sink { calls: usize, result: SinkResult }
impl NoticeSink for Sink {
    async fn submit(&mut self, batch:&NoticeBatch)->SinkResult {
        assert!(!batch.records.is_empty()); self.calls+=1; self.result
    }
}
#[tokio::test]
async fn accepted_and_empty_batches_are_not_replayed_after_open() {
    let s=scope();
    let mut source=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let mut journal=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store=SqliteCheckpointStore::install(&mut source).await.unwrap();
    let q=DurableScheduler::initialize(store,s.clone(),0,1).await.unwrap();
    let mut store=q.into_store();
    let mut j=DeliveryJournal::install(&mut journal,&mut store,&s).await.unwrap();
    let mut sink=Sink{calls:0,result:SinkResult::Accepted};
    assert_eq!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Idle{cursor:1});
    let mut q=DurableScheduler::restore(store,s.clone(),1).await.unwrap();
    q.register(&s,job()).await.unwrap();
    let mut store=q.into_store();
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Advanced{status:DeliveryStatus::Empty,..}));
    assert_eq!(sink.calls,0);
    let mut q=DurableScheduler::restore(store,s.clone(),2).await.unwrap();
    q.cancel(&s,"a",100).await.unwrap();
    let mut store=q.into_store();
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Advanced{status:DeliveryStatus::Accepted,..}));
    assert_eq!(sink.calls,1);
    let mut j=DeliveryJournal::open(&mut journal).await.unwrap();
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Idle{..}));
    assert_eq!(sink.calls,1);
}
#[tokio::test]
async fn uncertain_intent_blocks_replay_and_requires_exact_review() {
    let s=scope(); let mut source=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let mut journal=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store=SqliteCheckpointStore::install(&mut source).await.unwrap();
    let mut q=DurableScheduler::initialize(store,s.clone(),0,1).await.unwrap();
    q.register(&s,job()).await.unwrap(); let mut store=q.into_store();
    let mut j=DeliveryJournal::install(&mut journal,&mut store,&s).await.unwrap();
    let mut q=DurableScheduler::restore(store,s.clone(),1).await.unwrap();
    q.cancel(&s,"a",100).await.unwrap(); let mut store=q.into_store();
    let mut sink=Sink{calls:0,result:SinkResult::Unknown};
    let StepResult::NeedsReview(review)=j.step(&mut store,&s,&mut sink).await.unwrap() else { panic!("review expected") };
    let mut j=DeliveryJournal::open(&mut journal).await.unwrap();
    assert_eq!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::NeedsReview(review.clone()));
    assert_eq!(sink.calls,1);
    assert_eq!(j.resolve(&mut store,&s,&review,DeliveryResolution::DiscardUncertain,false).await,Err(StoreFailure::Invalid));
    let mut bad=review.clone();bad.review_digest[0]^=1;
    assert_eq!(j.resolve(&mut store,&s,&bad,DeliveryResolution::DiscardUncertain,true).await,Err(StoreFailure::Conflict));
    assert_eq!(j.resolve(&mut store,&s,&review,DeliveryResolution::DiscardUncertain,true).await.unwrap(),DeliveryStatus::ReviewedDiscarded);
    assert_eq!(j.resolve(&mut store,&s,&review,DeliveryResolution::ConfirmAccepted,true).await,Err(StoreFailure::Conflict));
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Idle{..}));
    assert_eq!(sink.calls,1);
}
#[tokio::test]
async fn source_scope_drift_and_nonempty_journal_are_rejected() {
    let s=scope();let mut source=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let mut journal=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store=SqliteCheckpointStore::install(&mut source).await.unwrap();
    let q=DurableScheduler::initialize(store,s.clone(),0,1).await.unwrap();
    let mut store=q.into_store();
    let mut j=DeliveryJournal::install(&mut journal,&mut store,&s).await.unwrap();
    let mut wrong=s.clone();wrong.workspace=WorkspaceId::parse("wrong").unwrap();
    let mut sink=Sink{calls:0,result:SinkResult::Accepted};
    assert_eq!(j.step(&mut store,&wrong,&mut sink).await,Err(StoreFailure::Invalid));
    let mut other=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let other_store=SqliteCheckpointStore::install(&mut other).await.unwrap();
    let q=DurableScheduler::initialize(other_store,s.clone(),10,1).await.unwrap();
    let mut other_store=q.into_store();
    assert_eq!(j.step(&mut other_store,&s,&mut sink).await,Err(StoreFailure::Invalid));
    assert_eq!(sink.calls,0);
    assert!(matches!(DeliveryJournal::install(&mut journal,&mut store,&s).await,Err(StoreFailure::Invalid)));
}
#[tokio::test]
async fn installation_does_not_send_old_history_and_no_effect_is_terminal() {
    let s=scope();let mut source=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let mut journal=SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let store=SqliteCheckpointStore::install(&mut source).await.unwrap();
    let mut q=DurableScheduler::initialize(store,s.clone(),0,1).await.unwrap();
    q.register(&s,job()).await.unwrap();q.cancel(&s,"a",100).await.unwrap();
    let mut store=q.into_store();
    let mut j=DeliveryJournal::install(&mut journal,&mut store,&s).await.unwrap();
    let mut sink=Sink{calls:0,result:SinkResult::NoEffect};
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Idle{..}));
    let mut q=DurableScheduler::restore(store,s.clone(),1).await.unwrap();
    let mut b=job();b.id="b".into();q.register(&s,b).await.unwrap();q.cancel(&s,"b",100).await.unwrap();
    let mut store=q.into_store();
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Advanced{status:DeliveryStatus::NoEffect,..}));
    assert!(matches!(j.step(&mut store,&s,&mut sink).await.unwrap(),StepResult::Idle{..}));
    assert_eq!(sink.calls,1);
}
