//! Explicit review of offline lab-resolve-preference outputs. Scope selectors
//! are declarations, not proof of ancestry, authorization or capture provenance.
use crate::{Locale, Theme, catalog_capture::{self, Failure}};
use std::{ffi::OsString, io, path::PathBuf, sync::atomic::AtomicBool};

const MAX_BYTES: usize = 256;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind { Global, Workspace, Project, Session }
impl Kind {
    fn parse(value: &str) -> Option<Self> {
        match value { "global" => Some(Self::Global), "workspace" => Some(Self::Workspace),
            "project" => Some(Self::Project), "session" => Some(Self::Session), _ => None }
    }
    fn name(self) -> &'static str {
        match self { Self::Global => "global", Self::Workspace => "workspace", Self::Project => "project", Self::Session => "session" }
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Scope { kind: Kind, id: String }
impl Scope {
    fn parse(kind: &str, id: &str) -> Result<Self, Failure> {
        let kind = Kind::parse(kind).ok_or(Failure::Invalid)?;
        if !catalog_capture::valid_id(id) || (kind == Kind::Global && id != "global") { return Err(Failure::Invalid); }
        Ok(Self { kind, id: id.into() })
    }
    fn accepts(&self, source: &Self) -> bool {
        source.kind < self.kind || source == self
    }
}
#[derive(Clone)]
pub(crate) struct Capture { theme: PathBuf, language: PathBuf, scope: Scope }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Value { System, Light, Dark, English, Spanish }
#[derive(Clone, Copy)]
enum Key { Theme, Language }
impl Key {
    fn parse(self, value: &str) -> Result<Value, Failure> {
        match (self, value) {
            (Self::Theme, "system") => Ok(Value::System),
            (Self::Theme, "light") => Ok(Value::Light),
            (Self::Theme, "dark") => Ok(Value::Dark),
            (Self::Language, "en") => Ok(Value::English),
            (Self::Language, "es") => Ok(Value::Spanish),
            _ => Err(Failure::Invalid),
        }
    }
}
struct Resolved { value: Value, source: Scope }
pub(crate) struct Snapshot { scope: Scope, theme: Option<Resolved>, language: Option<Resolved> }

pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<Capture>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i, a)| (a == "--preferences-capture").then_some(i)).collect();
    if positions.is_empty() { return Ok((args, None)); }
    let i = positions[0];
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "--preferences-capture requires theme file, language file, scope kind and scope ID before diagnostics");
    if positions.len() != 1 || i == 0 || i.checked_add(5) != Some(args.len()) { return Err(invalid()); }
    let tail = args.split_off(i);
    let [_, theme, language, kind, id] = tail.as_slice() else { return Err(invalid()); };
    let path = |v: &OsString| -> io::Result<PathBuf> {
        if v.is_empty() || v.to_string_lossy().starts_with("--") { return Err(invalid()); }
        Ok(PathBuf::from(v))
    };
    let scope = Scope::parse(kind.to_str().ok_or_else(invalid)?, id.to_str().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    if theme == language { return Err(invalid()); }
    Ok((args, Some(Capture { theme: path(theme)?, language: path(language)?, scope })))
}

fn field<'a>(token: &'a str, prefix: &str) -> Result<&'a str, Failure> {
    token.strip_prefix(prefix).filter(|s| !s.is_empty()).ok_or(Failure::Invalid)
}
fn parse(raw: &[u8], key: Key, scope: &Scope) -> Result<Option<Resolved>, Failure> {
    if raw.len() > MAX_BYTES { return Err(Failure::Limit); }
    let input = std::str::from_utf8(raw).map_err(|_| Failure::Invalid)?;
    let line = input.strip_suffix("\r\n").or_else(|| input.strip_suffix('\n')).ok_or(Failure::Invalid)?;
    if line == "value=unset" { return Ok(None); }
    let mut fields = line.split(' ');
    let value = key.parse(field(fields.next().ok_or(Failure::Invalid)?, "value=")?)?;
    let kind = field(fields.next().ok_or(Failure::Invalid)?, "source_kind=")?;
    let id = field(fields.next().ok_or(Failure::Invalid)?, "source_id=")?;
    let source = Scope::parse(kind, id)?;
    if fields.next().is_some() || !scope.accepts(&source) { return Err(Failure::Invalid); }
    Ok(Some(Resolved { value, source }))
}
impl Capture {
    pub(crate) fn run(self, cancel: &AtomicBool) -> Result<Snapshot, Failure> {
        let theme = parse(&catalog_capture::read_bytes(&self.theme, MAX_BYTES, cancel)?, Key::Theme, &self.scope)?;
        let language = parse(&catalog_capture::read_bytes(&self.language, MAX_BYTES, cancel)?, Key::Language, &self.scope)?;
        if let (Some(a), Some(b)) = (&theme, &language) {
            // A single declared scope cannot have two distinct ancestors at the same depth.
            if a.source.kind == b.source.kind && a.source != b.source { return Err(Failure::Invalid); }
        }
        catalog_capture::check(cancel)?;
        Ok(Snapshot { scope: self.scope, theme, language })
    }
}
fn tr(locale: Locale, en: &'static str, es: &'static str) -> &'static str {
    match locale { Locale::En => en, Locale::Es => es }
}
pub(crate) fn header(locale: Locale) -> &'static str {
    tr(locale, "Offline preference capture · unverified origin", "Captura offline de preferencias · origen no verificado")
}
impl Snapshot {
    /// System theme and unset fields deliberately have no local action.
    pub(crate) fn appearance(&self) -> Option<(Option<Theme>, Option<Locale>)> {
        let theme = match self.theme.as_ref().map(|r| r.value) {
            Some(Value::Light) => Some(Theme::Light), Some(Value::Dark) => Some(Theme::Dark), _ => None,
        };
        let language = match self.language.as_ref().map(|r| r.value) {
            Some(Value::English) => Some(Locale::En), Some(Value::Spanish) => Some(Locale::Es), _ => None,
        };
        (theme.is_some() || language.is_some()).then_some((theme, language))
    }
    pub(crate) fn lines(&self, locale: Locale) -> Vec<String> {
        let describe = |label: &str, entry: &Option<Resolved>| {
            let Some(entry) = entry else {
                return format!("{label}: {}", tr(locale, "unset in captured resolution; no default inferred",
                    "sin valor en resolución capturada; no se infiere un valor por defecto"));
            };
            let value = match entry.value {
                Value::System => tr(locale, "System (not mapped)", "Sistema (sin equivalencia)"),
                Value::Light => tr(locale, "Light", "Claro"), Value::Dark => tr(locale, "Dark", "Oscuro"),
                Value::English => tr(locale, "English", "Inglés"), Value::Spanish => tr(locale, "Spanish", "Español"),
            };
            let mode = if entry.source == self.scope { tr(locale, "declared scope", "ámbito declarado") }
                else { tr(locale, "declared inherited source", "origen heredado declarado") };
            format!("{label}: {value} · {mode}: {}/{}", entry.source.kind.name(), entry.source.id)
        };
        let mut lines = vec![header(locale).into(),
            format!("{}: {}/{}", tr(locale, "Requested scope", "Ámbito solicitado"), self.scope.kind.name(), self.scope.id),
            describe(tr(locale, "Theme", "Tema"), &self.theme),
            describe(tr(locale, "Language", "Idioma"), &self.language),
            tr(locale, "Independent captures; no verified ancestry, live settings or write permission.",
                "Capturas independientes; sin ascendencia verificada, ajustes en vivo ni permiso de escritura.").into()];
        lines.push(if self.appearance().is_some() {
            tr(locale, "Explicit apply changes only supported appearance fields in this window; no database write.",
                "Aplicar explícitamente cambia solo campos de apariencia compatibles en esta ventana; sin escribir en la base de datos.")
        } else {
            tr(locale, "Nothing supported to apply; current appearance is preserved.",
                "Nada compatible que aplicar; se conserva la apariencia actual.")
        }.into());
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope(kind: &str, id: &str) -> io::Result<Scope> {
        Scope::parse(kind, id).map_err(|_| io::Error::other("invalid scope"))
    }
    #[test]
    fn exact_values_and_declared_inheritance() -> io::Result<()> {
        let s = scope("project", "p")?;
        let theme = parse(b"value=dark source_kind=workspace source_id=w\r\n", Key::Theme, &s)
            .map_err(|_| io::Error::other("parse failed"))?;
        let language = parse(b"value=es source_kind=project source_id=p\n", Key::Language, &s)
            .map_err(|_| io::Error::other("parse failed"))?;
        let snapshot = Snapshot { scope: s, theme, language };
        assert_eq!(snapshot.appearance(), Some((Some(Theme::Dark), Some(Locale::Es))));
        let rows = snapshot.lines(Locale::En).join(" ");
        assert!(rows.contains("declared inherited source: workspace/w"));
        assert!(rows.contains("declared scope: project/p"));
        Ok(())
    }
    #[test]
    fn system_and_unset_never_infer_defaults() -> io::Result<()> {
        let s = scope("global", "global")?;
        let theme = parse(b"value=system source_kind=global source_id=global\n", Key::Theme, &s)
            .map_err(|_| io::Error::other("parse failed"))?;
        let language = parse(b"value=unset\n", Key::Language, &s)
            .map_err(|_| io::Error::other("parse failed"))?;
        let snapshot = Snapshot { scope: s, theme, language };
        assert!(snapshot.appearance().is_none());
        assert!(snapshot.lines(Locale::Es).join(" ").contains("sin equivalencia"));
        Ok(())
    }
    #[test]
    fn malformed_fields_wrong_scope_and_cross_key_values_fail_closed() -> io::Result<()> {
        let s = scope("project", "p")?;
        for input in [
            "value=dark source_kind=project source_id=other\n",
            "value=dark source_kind=session source_id=s\n",
            "value=dark source_kind=global source_id=other\n",
            "value=es source_kind=global source_id=global\n",
            "value=dark source_kind=global source_id=global",
            "value=dark source_kind=workspace source_id=w extra=x\n",
            "value=unset\nvalue=unset\n", "value=dark source_kind=workspace source_id=w\u{1b}\n",
            "",
        ] { assert!(matches!(parse(input.as_bytes(), Key::Theme, &s), Err(Failure::Invalid))); }
        assert!(matches!(parse(&vec![0; MAX_BYTES+1], Key::Theme, &s), Err(Failure::Limit)));
        Ok(())
    }
    #[test]
    fn one_supported_field_does_not_replace_other() -> io::Result<()> {
        let s = scope("global", "global")?;
        let language = parse(b"value=en source_kind=global source_id=global\n", Key::Language, &s)
            .map_err(|_| io::Error::other("parse failed"))?;
        let snapshot = Snapshot { scope: s, theme: None, language };
        assert_eq!(snapshot.appearance(), Some((None, Some(Locale::En))));
        Ok(())
    }
    #[test]
    fn startup_is_passive_and_requires_separate_files_and_valid_scope() -> io::Result<()> {
        let args = |values: &[&str]| values.iter().map(OsString::from).collect();
        let (rest, capture) = split_startup_args(args(&["fixtures", "--preferences-capture", "t", "l", "session", "s"]))?;
        assert_eq!(rest, vec![OsString::from("fixtures")]);
        let Some(capture) = capture else { panic!("missing capture"); };
        assert!(matches!(capture.run(&AtomicBool::new(true)), Err(Failure::Cancelled)));
        assert!(split_startup_args(args(&["fixtures", "--preferences-capture", "t", "t", "global", "global"])).is_err());
        assert!(split_startup_args(args(&["fixtures", "--preferences-capture", "t", "l", "global", "x"])).is_err());
        Ok(())
    }
    #[test]
    fn inconsistent_ancestor_pair_or_missing_file_rejects_entire_capture() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let t = dir.path().join("theme"); let l = dir.path().join("language");
        std::fs::write(&t, "value=dark source_kind=workspace source_id=w\n")?;
        let capture = Capture { theme: t, language: l.clone(), scope: scope("session", "s")? };
        let flag = AtomicBool::new(false);
        assert!(matches!(capture.clone().run(&flag), Err(Failure::Io)));
        std::fs::write(&l, "value=es source_kind=workspace source_id=other\n")?;
        assert!(matches!(capture.clone().run(&flag), Err(Failure::Invalid)));
        std::fs::write(&l, "value=es source_kind=workspace source_id=w\n")?;
        assert!(capture.run(&flag).is_ok());
        Ok(())
    }
}
