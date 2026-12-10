//! Offline typed preferences. Scope IDs never convey permission.
use crate::{Instance, Result, Setting, SettingKey, StoreError};
use ai_domain::{ProjectId, SessionId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreferenceScope {
    Global,
    Workspace(WorkspaceId),
    Project(ProjectId),
    Session(SessionId),
}
impl PreferenceScope {
    pub(crate) fn parts(&self) -> (i64, &str) {
        match self {
            Self::Global => (0, "global"),
            Self::Workspace(id) => (1, id.as_str()),
            Self::Project(id) => (2, id.as_str()),
            Self::Session(id) => (3, id.as_str()),
        }
    }
    fn parse(kind: i64, id: &str) -> Result<Self> {
        match kind {
            0 if id == "global" => Ok(Self::Global),
            1 => WorkspaceId::parse(id)
                .map(Self::Workspace)
                .map_err(|_| StoreError::Integrity),
            2 => ProjectId::parse(id)
                .map(Self::Project)
                .map_err(|_| StoreError::Integrity),
            3 => SessionId::parse(id)
                .map(Self::Session)
                .map_err(|_| StoreError::Integrity),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPreference {
    pub value: Setting,
    pub source: PreferenceScope,
}
/// A typed mutation of a single preference; omission leaves the key untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferenceChange {
    Set(Setting),
    Inherit(SettingKey),
}

impl PreferenceChange {
    fn key(self) -> SettingKey {
        match self {
            Self::Set(setting) => setting.parts().0,
            Self::Inherit(key) => key,
        }
    }
}

/// Both effective values and their sources, captured from one SQLite snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerPreferenceSnapshot {
    pub theme: Option<ResolvedPreference>,
    pub language: Option<ResolvedPreference>,
}

async fn resolve_on(
    conn: &mut sqlx::SqliteConnection,
    uid: u32,
    scope: &PreferenceScope,
    key: SettingKey,
) -> Result<Option<ResolvedPreference>> {
    let (kind, id) = scope.parts();
    let row: Option<(Option<String>, Option<i64>, Option<String>)> =
        sqlx::query_as(include_str!("../queries/owner_preference_resolve.sql"))
            .bind(i64::from(uid))
            .bind(kind)
            .bind(id)
            .bind(key.name())
            .fetch_optional(conn)
            .await?;
    match row {
        None => Err(StoreError::InvalidScope),
        Some((None, None, None)) => Ok(None),
        Some((Some(value), Some(kind), Some(id))) => Ok(Some(ResolvedPreference {
            value: Setting::parse(key, &value)?,
            source: PreferenceScope::parse(kind, &id)?,
        })),
        _ => Err(StoreError::Integrity),
    }
}

async fn snapshot_on(
    conn: &mut sqlx::SqliteConnection,
    uid: u32,
    scope: &PreferenceScope,
) -> Result<OwnerPreferenceSnapshot> {
    Ok(OwnerPreferenceSnapshot {
        theme: resolve_on(conn, uid, scope, SettingKey::Theme).await?,
        language: resolve_on(conn, uid, scope, SettingKey::Language).await?,
    })
}

impl Instance {
    pub async fn set_owner_preference(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        setting: Setting,
    ) -> Result<()> {
        let (kind, id) = scope.parts();
        let (key, value) = setting.parts();
        let n = sqlx::query(include_str!("../queries/owner_preference_set.sql"))
            .bind(i64::from(uid))
            .bind(kind)
            .bind(id)
            .bind(key.name())
            .bind(value)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if n == 1 {
            Ok(())
        } else {
            Err(StoreError::InvalidScope)
        }
    }
    /// Clear an override; absence at a valid scope is idempotent.
    pub async fn clear_owner_preference(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        key: SettingKey,
    ) -> Result<()> {
        let (kind, id) = scope.parts();
        let mut tx = self.pool.begin().await?;
        let n: i64 = sqlx::query_scalar(include_str!("../queries/owner_preference_require.sql"))
            .bind(i64::from(uid))
            .bind(kind)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if n != 1 {
            return Err(StoreError::InvalidScope);
        }
        sqlx::query(include_str!("../queries/owner_preference_clear.sql"))
            .bind(i64::from(uid))
            .bind(kind)
            .bind(id)
            .bind(key.name())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// A valid but unset chain returns None; unknown/closed/foreign scope returns an error.
    /// One statement resolves both authorization context and source in a consistent read.
    pub async fn resolve_owner_preference(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        key: SettingKey,
    ) -> Result<Option<ResolvedPreference>> {
        let mut conn = self.pool.acquire().await?;
        resolve_on(&mut conn, uid, scope, key).await
    }

    pub async fn owner_preference_snapshot(
        &self,
        uid: u32,
        scope: &PreferenceScope,
    ) -> Result<OwnerPreferenceSnapshot> {
        let mut tx = self.pool.begin().await?;
        let result = snapshot_on(&mut tx, uid, scope).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// Save a nonempty patch for one live scope and return its effective values.
    /// All changes commit together, or none do, including on invalid scopes.
    pub async fn apply_owner_preferences(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        changes: &[PreferenceChange],
    ) -> Result<OwnerPreferenceSnapshot> {
        if changes.is_empty()
            || changes.len() > 2
            || (changes.len() == 2 && changes[0].key() == changes[1].key())
        {
            return Err(StoreError::InvalidPreferencePatch);
        }
        let mut tx = self.pool.begin().await?;
        let (kind, id) = scope.parts();
        let live: i64 = sqlx::query_scalar(include_str!("../queries/owner_preference_require.sql"))
            .bind(i64::from(uid))
            .bind(kind)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if live != 1 {
            return Err(StoreError::InvalidScope);
        }
        for change in changes {
            match *change {
                PreferenceChange::Set(setting) => {
                    let (key, value) = setting.parts();
                    let n = sqlx::query(include_str!("../queries/owner_preference_set.sql"))
                        .bind(i64::from(uid))
                        .bind(kind)
                        .bind(id)
                        .bind(key.name())
                        .bind(value)
                        .execute(&mut *tx)
                        .await?
                        .rows_affected();
                    if n != 1 {
                        return Err(StoreError::InvalidScope);
                    }
                }
                PreferenceChange::Inherit(key) => {
                    sqlx::query(include_str!("../queries/owner_preference_clear.sql"))
                        .bind(i64::from(uid))
                        .bind(kind)
                        .bind(id)
                        .bind(key.name())
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        let result = snapshot_on(&mut tx, uid, scope).await?;
        tx.commit().await?;
        Ok(result)
    }
}
