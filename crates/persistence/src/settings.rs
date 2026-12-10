use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, ProjectId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Global,
    Workspace(WorkspaceId),
    Project(ProjectId),
    Session(ConversationId),
}
impl Scope {
    fn key(&self) -> (i64, &str) {
        match self {
            Self::Global => (0, "global"),
            Self::Workspace(id) => (1, id.as_str()),
            Self::Project(id) => (2, id.as_str()),
            Self::Session(id) => (3, id.as_str()),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Spanish,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKey {
    Theme,
    Language,
}
impl SettingKey {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Language => "language",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Theme(Theme),
    Language(Language),
}
impl Setting {
    pub(crate) fn parts(self) -> (SettingKey, &'static str) {
        match self {
            Self::Theme(Theme::System) => (SettingKey::Theme, "system"),
            Self::Theme(Theme::Light) => (SettingKey::Theme, "light"),
            Self::Theme(Theme::Dark) => (SettingKey::Theme, "dark"),
            Self::Language(Language::English) => (SettingKey::Language, "en"),
            Self::Language(Language::Spanish) => (SettingKey::Language, "es"),
        }
    }
    pub(crate) fn parse(key: SettingKey, value: &str) -> Result<Self> {
        match (key, value) {
            (SettingKey::Theme, "system") => Ok(Self::Theme(Theme::System)),
            (SettingKey::Theme, "light") => Ok(Self::Theme(Theme::Light)),
            (SettingKey::Theme, "dark") => Ok(Self::Theme(Theme::Dark)),
            (SettingKey::Language, "en") => Ok(Self::Language(Language::English)),
            (SettingKey::Language, "es") => Ok(Self::Language(Language::Spanish)),
            _ => Err(StoreError::Integrity),
        }
    }
}
impl Instance {
    /// Register a child without silently reparenting an existing scope.
    pub async fn register_scope(&self, child: &Scope, parent: &Scope) -> Result<()> {
        let (kind, id) = child.key();
        let (pk, pi) = parent.key();
        if kind == 0 || kind != pk + 1 {
            return Err(StoreError::InvalidScope);
        }
        let mut tx = self.pool.begin().await?;
        let parent_exists: i64 =
            sqlx::query_scalar("SELECT count(*) FROM scope WHERE kind=? AND id=?")
                .bind(pk)
                .bind(pi)
                .fetch_one(&mut *tx)
                .await?;
        if parent_exists != 1 {
            return Err(StoreError::InvalidScope);
        }
        sqlx::query("INSERT INTO scope(kind,id,parent_kind,parent_id) VALUES(?,?,?,?) ON CONFLICT(kind,id) DO NOTHING")
            .bind(kind).bind(id).bind(pk).bind(pi).execute(&mut *tx).await?;
        let actual: (i64, String) =
            sqlx::query_as("SELECT parent_kind,parent_id FROM scope WHERE kind=? AND id=?")
                .bind(kind)
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        if actual.0 != pk || actual.1 != pi {
            return Err(StoreError::InvalidScope);
        }
        tx.commit().await?;
        Ok(())
    }
    async fn require_scope(&self, scope: &Scope) -> Result<()> {
        let (kind, id) = scope.key();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM scope WHERE kind=? AND id=?")
            .bind(kind)
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        if n == 1 {
            Ok(())
        } else {
            Err(StoreError::InvalidScope)
        }
    }
    pub async fn set_setting(&self, scope: &Scope, value: Setting) -> Result<()> {
        self.require_scope(scope).await?;
        let (kind, id) = scope.key();
        let (key, value) = value.parts();
        sqlx::query("INSERT INTO setting(scope_kind,scope_id,key,value) VALUES(?,?,?,?) ON CONFLICT(scope_kind,scope_id,key) DO UPDATE SET value=excluded.value")
            .bind(kind).bind(id).bind(key.name()).bind(value).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn clear_setting(&self, scope: &Scope, key: SettingKey) -> Result<()> {
        self.require_scope(scope).await?;
        let (kind, id) = scope.key();
        sqlx::query("DELETE FROM setting WHERE scope_kind=? AND scope_id=? AND key=?")
            .bind(kind)
            .bind(id)
            .bind(key.name())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    /// Resolve session > project > workspace > global, with source depth.
    /// None means no explicit preference anywhere in the ancestor chain.
    pub async fn resolve_setting(
        &self,
        scope: &Scope,
        key: SettingKey,
    ) -> Result<Option<(Setting, i64)>> {
        self.require_scope(scope).await?;
        let (kind, id) = scope.key();
        let row: Option<(String, i64)> = sqlx::query_as(
            "WITH RECURSIVE chain(kind,id,parent_kind,parent_id) AS (\
             SELECT kind,id,parent_kind,parent_id FROM scope WHERE kind=? AND id=? \
             UNION ALL SELECT s.kind,s.id,s.parent_kind,s.parent_id FROM scope s JOIN chain c \
             ON s.kind=c.parent_kind AND s.id=c.parent_id) \
             SELECT t.value,c.kind FROM chain c JOIN setting t ON t.scope_kind=c.kind AND t.scope_id=c.id \
             WHERE t.key=? ORDER BY c.kind DESC LIMIT 1")
            .bind(kind).bind(id).bind(key.name()).fetch_optional(&self.pool).await?;
        row.map(|(value, source)| Ok((Setting::parse(key, &value)?, source)))
            .transpose()
    }
}

/// F17 lab: only the two existing non-secret preferences are portable.
/// No scope, credential reference, paths, policy or arbitrary key/value fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortablePreferences {
    pub theme: Theme,
    pub language: Language,
}
impl PortablePreferences {
    pub fn export(self) -> String {
        let (_, theme) = Setting::Theme(self.theme).parts();
        let (_, language) = Setting::Language(self.language).parts();
        format!("preferences-v1\ntheme={theme}\nlanguage={language}\n")
    }
    /// Strict canonical preview only. Does not modify any scope or database.
    pub fn parse_preview(input: &str) -> Result<Self> {
        if input.len() > 128 {
            return Err(StoreError::Integrity);
        }
        let mut lines = input.split('\n');
        if lines.next() != Some("preferences-v1") {
            return Err(StoreError::Integrity);
        }
        let theme = lines
            .next()
            .and_then(|s| s.strip_prefix("theme="))
            .ok_or(StoreError::Integrity)?;
        let language = lines
            .next()
            .and_then(|s| s.strip_prefix("language="))
            .ok_or(StoreError::Integrity)?;
        if lines.next() != Some("") || lines.next().is_some() {
            return Err(StoreError::Integrity);
        }
        let Setting::Theme(theme) = Setting::parse(SettingKey::Theme, theme)? else {
            return Err(StoreError::Integrity);
        };
        let Setting::Language(language) = Setting::parse(SettingKey::Language, language)? else {
            return Err(StoreError::Integrity);
        };
        Ok(Self { theme, language })
    }
}
