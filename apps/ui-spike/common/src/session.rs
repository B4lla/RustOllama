//! Explicit opt-in local UI checkpoints, not project storage or recovery.
//! No path, source contents, query, clipboard, history or credentials are encoded.
use crate::{ChatMode, Locale, Panel, Preferences, Source, SplitAxis, Theme, LayoutPrefs, WindowSize,
    FILES_PER_FOLDER, FOLDER_COUNT, MAX_SOURCE_LINES, MAX_TABS, MAX_TREE_ROWS, PAGE_SIZE,
    invalid, regular_dir, regular_file};
use serde_json::{Value, json};
use std::{fs, io::{self, Read, Write}, path::{Path, PathBuf}};

const MAX_BYTES: u64 = 8192;
pub(crate) const SLOTS: usize = 32;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Checkpoint { pub slot:u8, pub state:Option<Session> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabState { pub source: Source, pub start: usize }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SplitState { pub axis: SplitAxis, pub source: Source, pub start: usize }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    pub preferences: Preferences,
    pub layout: LayoutPrefs,
    pub window: Option<WindowSize>,
    pub chat_mode: ChatMode,
    pub panel: Panel,
    pub expanded: Vec<usize>,
    pub explorer_start: usize,
    pub tabs: Vec<TabState>,
    pub active: Option<Source>,
    pub split: Option<SplitState>,
}

fn source_value(source: Source) -> Value {
    match source {
        Source::Large => json!("large"),
        Source::File { folder, file } => json!([folder, file]),
    }
}
fn number(value: &Value, limit: usize) -> io::Result<usize> {
    value.as_u64().and_then(|n| usize::try_from(n).ok()).filter(|&n| n < limit)
        .ok_or_else(|| invalid("invalid session integer"))
}
fn page(value: &Value, limit: usize) -> io::Result<usize> {
    let n = number(value, limit)?;
    if n % PAGE_SIZE != 0 { return Err(invalid("unaligned session page")); }
    Ok(n)
}
fn tuple(value: &Value, len: usize) -> io::Result<&[Value]> {
    value.as_array().filter(|a| a.len() == len).map(Vec::as_slice)
        .ok_or_else(|| invalid("invalid session tuple"))
}
fn source(value: &Value) -> io::Result<Source> {
    if value.as_str() == Some("large") { return Ok(Source::Large); }
    let parts = tuple(value, 2)?;
    Ok(Source::File { folder: number(&parts[0], FOLDER_COUNT)?, file: number(&parts[1], FILES_PER_FOLDER)? })
}
impl Session {
    fn encode(&self) -> io::Result<Vec<u8>> {
        let value = json!({
            "version": 2,
            "layout": [self.layout.nav_width, self.layout.context_width, self.layout.primary_share, self.layout.context_visible, self.layout.top_navigation],
            "window": self.window.map(|w| [w.width,w.height]),
            "theme": if self.preferences.theme == Theme::Dark { "dark" } else { "light" },
            "locale": if self.preferences.locale == Locale::Es { "es" } else { "en" },
            "chat": if self.chat_mode == ChatMode::Source { "source" } else { "rendered" },
            "panel": self.panel.label(),
            "expanded": self.expanded,
            "explorer_start": self.explorer_start,
            "tabs": self.tabs.iter().map(|t| json!([source_value(t.source), t.start])).collect::<Vec<_>>(),
            "active": self.active.map(source_value),
            "split": self.split.as_ref().map(|s| json!([
                if s.axis == SplitAxis::Stacked { "stacked" } else { "side-by-side" },
                source_value(s.source), s.start
            ])),
        });
        let data = serde_json::to_vec_pretty(&value).map_err(|_| invalid("session encode failed"))?;
        if data.len() as u64 > MAX_BYTES { return Err(invalid("session exceeds byte budget")); }
        // Validate internally generated checkpoints with the same reader.
        if Self::decode(&data)? != *self { return Err(invalid("session roundtrip mismatch")); }
        Ok(data)
    }
    fn decode(data: &[u8]) -> io::Result<Self> {
        if data.len() as u64 > MAX_BYTES { return Err(invalid("session exceeds byte budget")); }
        let v: Value = serde_json::from_slice(data).map_err(|_| invalid("invalid session JSON"))?;
        const KEYS: [&str; 10] = ["version","theme","locale","chat","panel","expanded",
            "explorer_start","tabs","active","split"];
        let obj = v.as_object().ok_or_else(|| invalid("invalid session object"))?;
        let version = v["version"].as_u64().ok_or_else(|| invalid("unsupported session schema"))?;
        let (layout, window) = match version {
            1 if obj.len() == KEYS.len() && KEYS.iter().all(|k| obj.contains_key(*k)) => (LayoutPrefs::default(), None),
            2 if obj.len() == KEYS.len()+2 && KEYS.iter().all(|k| obj.contains_key(*k))
                && obj.contains_key("layout") && obj.contains_key("window") => {
                let p = tuple(&v["layout"], 5)?;
                let nav = number(&p[0], usize::from(u16::MAX)+1)? as u16;
                let context = number(&p[1], usize::from(u16::MAX)+1)? as u16;
                let share = number(&p[2], usize::from(u8::MAX)+1)? as u8;
                let visible = p[3].as_bool().ok_or_else(|| invalid("invalid context visibility"))?;
                let top = p[4].as_bool().ok_or_else(|| invalid("invalid navigation visibility"))?;
                let layout = LayoutPrefs::new(nav, context, share, visible, top)
                    .ok_or_else(|| invalid("invalid session layout"))?;
                let window = if v["window"].is_null() { None } else {
                    let p = tuple(&v["window"], 2)?;
                    let width = number(&p[0], usize::from(u16::MAX)+1)? as u16;
                    let height = number(&p[1], usize::from(u16::MAX)+1)? as u16;
                    Some(WindowSize::new(width, height).ok_or_else(|| invalid("invalid session window size"))?)
                };
                (layout, window)
            }
            _ => return Err(invalid("unsupported session schema")),
        };
        let theme = match v["theme"].as_str() {
            Some("dark") => Theme::Dark, Some("light") => Theme::Light,
            _ => return Err(invalid("invalid session theme")),
        };
        let locale = match v["locale"].as_str() {
            Some("en") => Locale::En, Some("es") => Locale::Es,
            _ => return Err(invalid("invalid session locale")),
        };
        let chat_mode = match v["chat"].as_str() {
            Some("source") => ChatMode::Source, Some("rendered") => ChatMode::Rendered,
            _ => return Err(invalid("invalid session chat mode")),
        };
        let panel = [Panel::Overview,Panel::Chat,Panel::Explorer,Panel::Source,Panel::Changes,Panel::Terminal]
            .into_iter().find(|p| Some(p.label()) == v["panel"].as_str())
            .ok_or_else(|| invalid("invalid session panel"))?;
        let folders = v["expanded"].as_array().filter(|a| a.len() <= FOLDER_COUNT)
            .ok_or_else(|| invalid("invalid session folders"))?;
        let mut expanded = Vec::new();
        for folder in folders {
            let n = number(folder, FOLDER_COUNT)?;
            if expanded.last().is_some_and(|&last| n <= last) { return Err(invalid("unordered session folders")); }
            expanded.push(n);
        }
        let explorer_start = page(&v["explorer_start"], MAX_TREE_ROWS)?;
        let entries = v["tabs"].as_array().filter(|a| a.len() <= MAX_TABS)
            .ok_or_else(|| invalid("invalid session tabs"))?;
        let mut tabs: Vec<TabState> = Vec::new();
        for item in entries {
            let pair = tuple(item, 2)?;
            let source = source(&pair[0])?;
            if tabs.iter().any(|t| t.source == source) { return Err(invalid("duplicate session tab")); }
            let start = page(&pair[1], MAX_SOURCE_LINES)?;
            tabs.push(TabState { source, start });
        }
        let active = if v["active"].is_null() { None } else { Some(source(&v["active"])?) };
        if active.is_some_and(|s| !tabs.iter().any(|t| t.source == s))
            || (panel == Panel::Source && active.is_none()) {
            return Err(invalid("missing session active tab"));
        }
        let split = if v["split"].is_null() { None } else {
            let parts = tuple(&v["split"], 3)?;
            let axis = match parts[0].as_str() {
                Some("stacked") => SplitAxis::Stacked, Some("side-by-side") => SplitAxis::SideBySide,
                _ => return Err(invalid("invalid session split axis")),
            };
            let source = source(&parts[1])?;
            if !tabs.iter().any(|t| t.source == source) { return Err(invalid("missing session split tab")); }
            Some(SplitState { axis, source, start: page(&parts[2], MAX_SOURCE_LINES)? })
        };
        Ok(Self { preferences: Preferences { locale, theme }, layout, window, chat_mode, panel,
            expanded, explorer_start, tabs, active, split })
    }
}

/// Caller chooses an existing trusted directory, disjoint from fixture storage.
/// Fixed names, exclusive creation and no overwrite/deletion. At most 32
/// checkpoints are produced; manual rotation is required. No cross-process lock.
pub(crate) struct SessionStore { dir: PathBuf }
impl SessionStore {
    pub fn new(dir: &Path, root: &Path) -> io::Result<Self> {
        regular_dir(dir)?;
        let dir = dir.canonicalize()?;
        let root = root.canonicalize()?;
        if dir.starts_with(&root) || root.starts_with(&dir) {
            return Err(invalid("session directory overlaps fixtures"));
        }
        Ok(Self { dir })
    }
    fn path(&self, slot: usize) -> PathBuf { self.dir.join(format!("rust-ai-ui-session-{slot:02}.json")) }
    fn latest(&self) -> io::Result<Option<usize>> {
        regular_dir(&self.dir)?;
        let mut latest = None;
        for slot in 0..SLOTS {
            match fs::symlink_metadata(self.path(slot)) {
                Ok(m) if m.file_type().is_file() && m.len() <= MAX_BYTES => latest = Some(slot),
                Ok(_) => return Err(invalid("invalid session checkpoint entry")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {},
                Err(e) => return Err(e),
            }
        }
        Ok(latest)
    }
    pub fn load_slot(&self,slot:u8)->io::Result<Session>{
        regular_dir(&self.dir)?;
        if usize::from(slot)>=SLOTS{return Err(invalid("session slot outside bounds"));}
        let mut bytes=Vec::new();
        regular_file(&self.path(usize::from(slot)),MAX_BYTES)?.take(MAX_BYTES+1).read_to_end(&mut bytes)?;
        Session::decode(&bytes)
    }
    pub fn load(&self) -> io::Result<Option<Session>> {
        let Some(slot) = self.latest()? else { return Ok(None); };
        self.load_slot(slot as u8).map(Some)
    }
    /// Explicit read-only inspection. Broken slots are reported, not silently
    /// substituted, and never read through a nonregular file or symlink.
    pub fn catalog(&self)->io::Result<Vec<Checkpoint>>{
        regular_dir(&self.dir)?;
        let mut entries=Vec::new();
        for slot in (0..SLOTS).rev(){
            let state=match fs::symlink_metadata(self.path(slot)){
                Ok(m) if m.file_type().is_file()&&m.len()<=MAX_BYTES=>self.load_slot(slot as u8).ok(),
                Ok(_)=>None,
                Err(e) if e.kind()==io::ErrorKind::NotFound=>continue,
                Err(_)=>None,
            };
            entries.push(Checkpoint{slot:slot as u8,state});
        }
        Ok(entries)
    }
    pub fn save(&self, state: &Session) -> io::Result<bool> {
        let bytes = state.encode()?;
        let latest = self.latest()?;
        if latest.is_some() { let _ = self.load()?; }
        let slot = latest.map_or(0, |i| i+1);
        if slot >= SLOTS { return Ok(false); }
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(self.path(slot))?;
        // Never overwrite an earlier checkpoint. An interrupted or failed write
        // is not silently treated as valid on the next launch.
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> Session {
        let src = Source::File { folder: 0, file: 1 };
        Session { preferences: Preferences { locale: Locale::Es, theme: Theme::Dark },
            layout: LayoutPrefs::default().adjusted(crate::LayoutCommand::NavWider), window: WindowSize::new(1200,800),
            chat_mode: ChatMode::Source, panel: Panel::Source, expanded: vec![0, 3], explorer_start: 100,
            tabs: vec![TabState { source: src, start: 100 }, TabState { source: Source::Large, start: 0 }],
            active: Some(src), split: Some(SplitState { axis: SplitAxis::Stacked, source: Source::Large, start: 0 }) }
    }
    #[test]
    fn schema_roundtrips_and_contains_only_navigation_metadata() -> io::Result<()> {
        let s = state();
        let data = s.encode()?;
        assert_eq!(Session::decode(&data)?, s);
        let text = std::str::from_utf8(&data).map_err(|_| invalid("utf8"))?;
        for forbidden in ["clipboard","query","buffer","history","token","revision","password","path"] {
            assert!(!text.contains(forbidden));
        }
        Ok(())
    }
    #[test]
    fn schema_rejects_bad_version_duplicate_tabs_dangling_refs_and_extra_keys() -> io::Result<()> {
        let data = state().encode()?;
        let base: Value = serde_json::from_slice(&data)?;
        for (key, value) in [
            ("version", json!(3)), ("theme", json!("bad")), ("expanded", json!([1,1])),
            ("tabs", json!([["large",0],["large",0]])), ("active", json!([0,2])),
            ("split", json!(["stacked",[0,3],0])), ("explorer_start", json!(1)),
            ("tabs", json!([[[FOLDER_COUNT,0],0]])), ("extra", json!(true)),
        ] {
            let mut bad = base.clone();
            bad[key] = value;
            assert!(Session::decode(&serde_json::to_vec(&bad)?).is_err(), "{key}");
        }
        assert!(Session::decode(&vec![b' '; MAX_BYTES as usize+1]).is_err());
        Ok(())
    }
    #[test]
    fn v1_checkpoint_migrates_to_defaults_and_v2_rejects_bad_dimensions() -> io::Result<()> {
        let current = state();
        let mut legacy: Value = serde_json::from_slice(&current.encode()?)?;
        let obj = legacy.as_object_mut().ok_or_else(|| invalid("object"))?;
        obj.insert("version".into(), json!(1));
        obj.remove("layout");
        obj.remove("window");
        let migrated = Session::decode(&serde_json::to_vec(&legacy)?)?;
        assert_eq!(migrated.layout, LayoutPrefs::default());
        assert_eq!(migrated.window, None);
        assert_eq!(migrated.tabs, current.tabs);
        assert_eq!(migrated.split, current.split);
        let roundtrip = Session::decode(&migrated.encode()?)?;
        assert_eq!(roundtrip, migrated);
        let base: Value = serde_json::from_slice(&current.encode()?)?;
        for (key, value) in [
            ("layout", json!([0,205,50,true,false])),
            ("layout", json!([150,205,99,true,false])),
            ("layout", json!([150,205,50,1,false])),
            ("window", json!([0,800])), ("window", json!([9000,800])),
            ("window", json!([1200,-1])), ("window", json!([1200,800,0])),
        ] {
            let mut bad = base.clone();
            bad[key] = value;
            assert!(Session::decode(&serde_json::to_vec(&bad)?).is_err(), "{key}");
        }
        Ok(())
    }
    #[test]
    fn checkpoints_are_exclusive_bounded_and_newest_is_restored() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("fixtures"); fs::create_dir(&root)?;
        let dir = temp.path().join("state"); fs::create_dir(&dir)?;
        let store = SessionStore::new(&dir, &root)?;
        assert!(store.load()?.is_none());
        let mut s = state();
        assert!(store.save(&s)?);
        let original = fs::read(store.path(0))?;
        s.preferences.theme = Theme::Light;
        for _ in 1..SLOTS { assert!(store.save(&s)?); }
        assert!(!store.save(&s)?);
        assert_eq!(store.load()?, Some(s));
        assert_eq!(fs::read(store.path(0))?, original);
        Ok(())
    }
    #[test]
    fn catalog_reports_invalid_slots_and_explicit_restore_does_not_replace_latest()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixtures");fs::create_dir(&root)?;
        let dir=temp.path().join("state");fs::create_dir(&dir)?;
        let store=SessionStore::new(&dir,&root)?;
        assert!(store.catalog()?.is_empty());
        let first=state();
        assert!(store.save(&first)?);
        let mut second=first.clone();second.preferences.theme=Theme::Light;
        assert!(store.save(&second)?);
        fs::write(store.path(2),b"{")?;
        fs::create_dir(store.path(3))?;
        fs::write(store.path(4),vec![b'x';MAX_BYTES as usize+1])?;
        fs::write(dir.join("unrelated.json"),b"ignored")?;
        let catalog=store.catalog()?;
        assert_eq!(catalog.iter().map(|e|e.slot).collect::<Vec<_>>(),vec![4,3,2,1,0]);
        assert!(catalog[..3].iter().all(|e|e.state.is_none()));
        assert_eq!(catalog[3].state.as_ref(),Some(&second));
        assert_eq!(catalog[4].state.as_ref(),Some(&first));
        assert_eq!(store.load_slot(0)?,first);
        assert!(store.load_slot(2).is_err());
        assert!(store.load_slot(5).is_err());
        assert!(store.load_slot(32).is_err());
        assert!(store.load().is_err());
        assert!(store.save(&second).is_err());
        assert_eq!(fs::read(store.path(2))?,b"{");
        Ok(())
    }
    #[test]
    fn malformed_latest_is_not_silently_overwritten_or_ignored() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("fixtures"); fs::create_dir(&root)?;
        let dir = temp.path().join("state"); fs::create_dir(&dir)?;
        let store = SessionStore::new(&dir, &root)?;
        assert!(store.save(&state())?);
        fs::write(store.path(1), b"{")?;
        assert!(store.load().is_err());
        assert!(store.save(&state()).is_err());
        assert_eq!(fs::read(store.path(1))?, b"{");
        Ok(())
    }
    #[test]
    fn store_refuses_overlap_and_nonregular_slots() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("fixtures"); fs::create_dir(&root)?;
        let nested = root.join("state"); fs::create_dir(&nested)?;
        assert!(SessionStore::new(&nested, &root).is_err());
        assert!(SessionStore::new(temp.path(), &root).is_err());
        let dir = temp.path().join("state"); fs::create_dir(&dir)?;
        let store = SessionStore::new(&dir, &root)?;
        fs::create_dir(store.path(0))?;
        assert!(store.load().is_err());
        assert!(store.save(&state()).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn store_refuses_checkpoint_symlink_without_touching_target() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("fixtures"); fs::create_dir(&root)?;
        let dir = temp.path().join("state"); fs::create_dir(&dir)?;
        let target = root.join("target"); fs::write(&target, b"untouched")?;
        let store = SessionStore::new(&dir, &root)?;
        std::os::unix::fs::symlink(&target, store.path(0))?;
        assert!(store.load().is_err());
        assert!(store.load_slot(0).is_err());
        assert_eq!(store.catalog()?,vec![Checkpoint{slot:0,state:None}]);
        assert!(store.save(&state()).is_err());
        assert_eq!(fs::read(target)?, b"untouched");
        Ok(())
    }
}
