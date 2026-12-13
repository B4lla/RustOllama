//! F01 v22 provider history projection, not vault or provider authority.
//! Omit credential, thread, turn and evidence references and capability hashes.
use crate::{Instance, ProviderSessionState, Result, StoreError};
use ai_domain::{ConversationId, RunId, SessionId};
const PAGE: usize = 15;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AccountKey {
    pub id: String,
    pub epoch: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    Accounts {
        unrevoked_only: bool,
        after: Option<AccountKey>,
    },
    Sessions {
        account: AccountKey,
        after: Option<SessionId>,
    },
    Runs {
        account: AccountKey,
        session: SessionId,
        after: Option<RunId>,
    },
    Usage {
        account: AccountKey,
        session: SessionId,
        run: RunId,
        after: u64,
    },
}
macro_rules! values{
    ($name:ident{$($v:ident=>$s:literal),+$(,)?})=>{
        #[derive(Clone,Copy,Debug,PartialEq,Eq)]
        pub enum $name{$($v),+}
        impl $name{
            fn parse(s:&str)->Result<Self>{match s{$($s=>Ok(Self::$v),)+_=>Err(StoreError::Integrity)}}
            pub fn as_str(self)->&'static str{match self{$(Self::$v=>$s,)+}}
        }
    };
}
values!(Provider{Codex=>"codex",Claude=>"claude",Local=>"local",Other=>"other"});
values!(Billing{Subscription=>"subscription",Local=>"local",Api=>"api"});
values!(Metric{Input=>"input_tokens",Output=>"output_tokens",Cached=>"cached_tokens",Context=>"context_tokens",Billed=>"billed_tokens"});
values!(Observation{Measured=>"measured",Estimated=>"estimated",Unknown=>"unknown"});
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capability {
    pub revision: u64,
    pub adapter: String,
    pub observed_ms: u64,
    pub expires_ms: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub key: AccountKey,
    pub provider: Provider,
    pub billing: Billing,
    pub bound_ms: u64,
    pub revoked_ms: Option<u64>,
    pub latest: Option<Capability>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: SessionId,
    pub chat: ConversationId,
    pub bound_ms: u64,
    pub closed_ms: Option<u64>,
    pub capability_revision: u64,
    pub recovery_state: ProviderSessionState,
    pub observed_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: RunId,
    pub bound_ms: u64,
    pub receipts: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub seq: u64,
    pub metric: Metric,
    pub value: Option<u64>,
    pub observation: Observation,
    pub recorded_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Accounts {
        unrevoked_only: bool,
        rows: Vec<Account>,
        next: Option<AccountKey>,
    },
    Sessions {
        account: Account,
        rows: Vec<Session>,
        next: Option<SessionId>,
    },
    Runs {
        account: Account,
        session: Session,
        rows: Vec<Run>,
        next: Option<RunId>,
    },
    Usage {
        account: Account,
        session: Session,
        run: Run,
        rows: Vec<Receipt>,
        next: Option<u64>,
    },
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn id(s: String) -> Result<String> {
    if valid_id(&s) {
        Ok(s)
    } else {
        Err(StoreError::Integrity)
    }
}
fn n(n: i64) -> Result<u64> {
    u64::try_from(n).map_err(|_| StoreError::Integrity)
}
fn int(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| StoreError::IntegerRange)
}
fn key(k: &AccountKey) -> Result<i64> {
    if !valid_id(&k.id) || k.epoch == 0 {
        return Err(StoreError::InvalidCatalogPage);
    }
    int(k.epoch)
}
fn page<T, K: Ord + Clone>(
    mut rows: Vec<T>,
    key: impl Fn(&T) -> K,
    after: Option<K>,
) -> Result<(Vec<T>, Option<K>)> {
    if rows.len() > PAGE + 1
        || rows.windows(2).any(|p| key(&p[0]) >= key(&p[1]))
        || rows
            .first()
            .is_some_and(|r| after.as_ref().is_some_and(|a| key(r).cmp(a).is_le()))
    {
        return Err(StoreError::Integrity);
    }
    let next = if rows.len() > PAGE {
        rows.truncate(PAGE);
        rows.last().map(key)
    } else {
        None
    };
    Ok((rows, next))
}
type ARow = (
    String,
    i64,
    String,
    String,
    i64,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<i64>,
);
type SRow = (String, String, i64, Option<i64>, i64);
type RRow = (String, i64, i64);
fn account(r: ARow) -> Result<Account> {
    let (a, e, p, b, t, revoked, revision, adapter, observed, expires) = r;
    let bound_ms = n(t)?;
    let revoked_ms = revoked.map(n).transpose()?;
    let latest = match (revision, adapter, observed, expires) {
        (None, None, None, None) => None,
        (Some(r), Some(a), Some(o), e) => {
            let cap = Capability {
                revision: n(r)?,
                adapter: id(a)?,
                observed_ms: n(o)?,
                expires_ms: e.map(n).transpose()?,
            };
            if cap.revision == 0
                || cap.observed_ms < bound_ms
                || revoked_ms.is_some_and(|v| cap.observed_ms > v)
                || cap.expires_ms.is_some_and(|v| v <= cap.observed_ms)
            {
                return Err(StoreError::Integrity);
            }
            Some(cap)
        }
        _ => return Err(StoreError::Integrity),
    };
    let a = Account {
        key: AccountKey {
            id: id(a)?,
            epoch: n(e)?,
        },
        provider: Provider::parse(&p)?,
        billing: Billing::parse(&b)?,
        bound_ms,
        revoked_ms,
        latest,
    };
    if a.key.epoch == 0
        || a.revoked_ms.is_some_and(|v| v < a.bound_ms)
        || (a.provider == Provider::Local) != (a.billing == Billing::Local)
    {
        return Err(StoreError::Integrity);
    }
    Ok(a)
}
async fn session(db: &Instance, uid: u32, r: SRow, a: &Account, now: u64) -> Result<Session> {
    let (s, c, b, closed, rev) = r;
    let id = SessionId::parse(&s).map_err(|_| StoreError::Integrity)?;
    let saved = db
        .inspect_provider_session(uid, &id, now)
        .await?
        .ok_or(StoreError::Integrity)?;
    if saved.session != id
        || saved.binding.account.id != a.key.id
        || saved.binding.account.epoch != a.key.epoch
        || saved.provider.as_str() != a.provider.as_str()
        || saved.binding.capability_revision != n(rev)?
        || saved.binding.created_ms != n(b)?
    {
        return Err(StoreError::Integrity);
    }
    // Project only the state; never expose the opaque provider thread reference.
    let s = Session {
        id,
        chat: ConversationId::parse(&c).map_err(|_| StoreError::Integrity)?,
        bound_ms: n(b)?,
        closed_ms: closed.map(n).transpose()?,
        capability_revision: n(rev)?,
        recovery_state: saved.state,
        observed_ms: now,
    };
    if a.billing == Billing::Api
        || s.bound_ms < a.bound_ms
        || a.revoked_ms.is_some_and(|v| s.bound_ms > v)
        || s.capability_revision == 0
        || a.latest
            .as_ref()
            .is_none_or(|v| s.capability_revision > v.revision)
    {
        return Err(StoreError::Integrity);
    }
    Ok(s)
}
fn run(r: RRow, a: &Account, s: &Session) -> Result<Run> {
    let (r, t, c) = r;
    let r = Run {
        id: RunId::parse(&r).map_err(|_| StoreError::Integrity)?,
        bound_ms: n(t)?,
        receipts: n(c)?,
    };
    if r.bound_ms < s.bound_ms || a.revoked_ms.is_some_and(|v| r.bound_ms > v) {
        return Err(StoreError::Integrity);
    }
    Ok(r)
}
const A:&str="SELECT a.account_id,a.epoch,a.provider,a.billing_kind,a.bound_ms,a.revoked_ms,c.revision_no,c.adapter_version,c.observed_ms,c.expires_ms
 FROM local_owner l JOIN provider_account_epoch a USING(owner_id)
 LEFT JOIN provider_capability_revision c ON c.owner_id=a.owner_id AND c.account_id=a.account_id AND c.epoch=a.epoch
 AND c.revision_no=(SELECT max(x.revision_no) FROM provider_capability_revision x WHERE x.owner_id=a.owner_id AND x.account_id=a.account_id AND x.epoch=a.epoch)
 WHERE l.singleton=1 AND l.linux_uid=?1";
const S:&str="SELECT p.session_id,s.conversation_id,p.created_ms,s.closed_ms,p.capability_revision
 FROM local_owner l JOIN provider_session_binding p USING(owner_id)
 JOIN conversation_session s ON s.owner_id=p.owner_id AND s.session_id=p.session_id
 JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
 WHERE l.singleton=1 AND l.linux_uid=?1 AND p.account_id=?2 AND p.epoch=?3 AND c.deleted_ms IS NULL";
const R: &str = "SELECT t.run_id,t.created_ms,
 (SELECT count(*) FROM provider_usage_receipt u WHERE u.owner_id=t.owner_id AND u.run_id=t.run_id)
 FROM local_owner l JOIN provider_turn_binding t USING(owner_id)
 JOIN provider_session_binding p ON p.owner_id=t.owner_id AND p.session_id=t.session_id
 JOIN run_session b ON b.owner_id=t.owner_id AND b.run_id=t.run_id AND b.session_id=t.session_id
 WHERE l.singleton=1 AND l.linux_uid=?1 AND p.account_id=?2 AND p.epoch=?3 AND t.session_id=?4";
async fn get_account(db: &Instance, uid: i64, k: &AccountKey) -> Result<Account> {
    let sql = format!("{A} AND a.account_id=?2 AND a.epoch=?3");
    let r: ARow = sqlx::query_as(&sql)
        .bind(uid)
        .bind(&k.id)
        .bind(key(k)?)
        .fetch_optional(&db.pool)
        .await?
        .ok_or(StoreError::CatalogUnavailable)?;
    account(r)
}
async fn get_session(
    db: &Instance,
    uid: i64,
    a: &Account,
    s: &SessionId,
    now: u64,
) -> Result<Session> {
    let sql = format!("{S} AND p.session_id=?4");
    let r: SRow = sqlx::query_as(&sql)
        .bind(uid)
        .bind(&a.key.id)
        .bind(key(&a.key)?)
        .bind(s.as_str())
        .fetch_optional(&db.pool)
        .await?
        .ok_or(StoreError::HistoryUnavailable)?;
    session(
        db,
        u32::try_from(uid).map_err(|_| StoreError::Integrity)?,
        r,
        a,
        now,
    )
    .await
}
async fn get_run(db: &Instance, uid: i64, a: &Account, s: &Session, r: &RunId) -> Result<Run> {
    let sql = format!("{R} AND t.run_id=?5");
    let raw: RRow = sqlx::query_as(&sql)
        .bind(uid)
        .bind(&a.key.id)
        .bind(key(&a.key)?)
        .bind(s.id.as_str())
        .bind(r.as_str())
        .fetch_optional(&db.pool)
        .await?
        .ok_or(StoreError::HistoryUnavailable)?;
    run(raw, a, s)
}
pub(super) async fn read(db: &Instance, uid: u32, query: Query) -> Result<View> {
    // One wall-clock observation for the entire page, not a provider heartbeat.
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| StoreError::Integrity)?
            .as_millis(),
    )
    .map_err(|_| StoreError::IntegerRange)?;
    let uid = i64::from(uid);
    let bad: i64 = sqlx::query_scalar(include_str!(
        "../../../queries/provider_metadata_integrity.sql"
    ))
    .fetch_one(&db.pool)
    .await?;
    if bad != 0 {
        return Err(StoreError::Integrity);
    }
    match query {
        Query::Accounts {
            unrevoked_only,
            after,
        } => {
            let (id, epoch) = match &after {
                Some(k) => (k.id.as_str(), key(k)?),
                None => ("", 0),
            };
            let sql = format!(
                "{A} AND (a.account_id>?2 OR (a.account_id=?2 AND a.epoch>?3)) AND (?4=0 OR a.revoked_ms IS NULL) ORDER BY a.account_id,a.epoch LIMIT 16"
            );
            let raw: Vec<ARow> = sqlx::query_as(&sql)
                .bind(uid)
                .bind(id)
                .bind(epoch)
                .bind(if unrevoked_only { 1_i64 } else { 0_i64 })
                .fetch_all(&db.pool)
                .await?;
            let (rows, next) = page(
                raw.into_iter().map(account).collect::<Result<Vec<_>>>()?,
                |r| r.key.clone(),
                after,
            )?;
            Ok(View::Accounts {
                unrevoked_only,
                rows,
                next,
            })
        }
        Query::Sessions { account: k, after } => {
            let account = get_account(db, uid, &k).await?;
            let sql = format!("{S} AND p.session_id>?4 ORDER BY p.session_id LIMIT 16");
            let raw: Vec<SRow> = sqlx::query_as(&sql)
                .bind(uid)
                .bind(&k.id)
                .bind(key(&k)?)
                .bind(after.as_ref().map_or("", SessionId::as_str))
                .fetch_all(&db.pool)
                .await?;
            let mut decoded = Vec::with_capacity(raw.len());
            for r in raw {
                decoded.push(
                    session(
                        db,
                        u32::try_from(uid).map_err(|_| StoreError::Integrity)?,
                        r,
                        &account,
                        now,
                    )
                    .await?,
                );
            }
            let (rows, next) = page(
                decoded,
                |r| r.id.as_str().to_owned(),
                after.as_ref().map(|a| a.as_str().to_owned()),
            )?;
            let next = next
                .map(|s| SessionId::parse(&s).map_err(|_| StoreError::Integrity))
                .transpose()?;
            Ok(View::Sessions {
                account,
                rows,
                next,
            })
        }
        Query::Runs {
            account: k,
            session: s,
            after,
        } => {
            let account = get_account(db, uid, &k).await?;
            let session = get_session(db, uid, &account, &s, now).await?;
            let sql = format!("{R} AND t.run_id>?5 ORDER BY t.run_id LIMIT 16");
            let raw: Vec<RRow> = sqlx::query_as(&sql)
                .bind(uid)
                .bind(&k.id)
                .bind(key(&k)?)
                .bind(s.as_str())
                .bind(after.as_ref().map_or("", RunId::as_str))
                .fetch_all(&db.pool)
                .await?;
            let (rows, next) = page(
                raw.into_iter()
                    .map(|r| run(r, &account, &session))
                    .collect::<Result<Vec<_>>>()?,
                |r| r.id.as_str().to_owned(),
                after.as_ref().map(|a| a.as_str().to_owned()),
            )?;
            let next = next
                .map(|s| RunId::parse(&s).map_err(|_| StoreError::Integrity))
                .transpose()?;
            Ok(View::Runs {
                account,
                session,
                rows,
                next,
            })
        }
        Query::Usage {
            account: k,
            session: s,
            run: r,
            after,
        } => {
            let account = get_account(db, uid, &k).await?;
            let session = get_session(db, uid, &account, &s, now).await?;
            let run = get_run(db, uid, &account, &session, &r).await?;
            if after > run.receipts {
                return Err(StoreError::InvalidCatalogPage);
            }
            let raw:Vec<(i64,String,Option<i64>,String,i64)>=sqlx::query_as("SELECT u.seq,u.metric,u.value,u.observation,u.recorded_ms FROM provider_usage_receipt u JOIN local_owner l USING(owner_id) WHERE l.singleton=1 AND l.linux_uid=? AND u.run_id=? AND u.seq>? ORDER BY u.seq LIMIT 16")
                .bind(uid).bind(r.as_str()).bind(int(after)?).fetch_all(&db.pool).await?;
            let rows = raw
                .into_iter()
                .map(|(seq, m, v, o, t)| {
                    Ok(Receipt {
                        seq: n(seq)?,
                        metric: Metric::parse(&m)?,
                        value: v.map(n).transpose()?,
                        observation: Observation::parse(&o)?,
                        recorded_ms: n(t)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            if rows.iter().enumerate().any(|(i, r)| {
                after.checked_add(i as u64 + 1) != Some(r.seq)
                    || r.seq > run.receipts
                    || r.recorded_ms < run.bound_ms
                    || (r.value.is_none()) != (r.observation == Observation::Unknown)
            }) {
                return Err(StoreError::Integrity);
            }
            let (rows, next) = page(rows, |r| r.seq, Some(after))?;
            Ok(View::Usage {
                account,
                session,
                run,
                rows,
                next,
            })
        }
    }
}
