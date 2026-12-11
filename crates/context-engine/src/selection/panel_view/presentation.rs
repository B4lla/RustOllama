//! Shared native presentation strings and neutral semantic palette.
use crate::selection::dashboard::{Entry, Provenance};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Spanish,
}
impl Language {
    pub fn text(self, en: &'static str, es: &'static str) -> &'static str {
        match self {
            Self::English => en,
            Self::Spanish => es,
        }
    }
}
#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: u32,
    pub surface: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub warning: u32,
}
impl Palette {
    pub const LIGHT: Self = Self {
        canvas: 0xf7f7f8,
        surface: 0xffffff,
        border: 0xd9dce1,
        text: 0x20242a,
        muted: 0x535b66,
        accent: 0x335d88,
        warning: 0x9b432f,
    };
    pub const DARK: Self = Self {
        canvas: 0x1b1d21,
        surface: 0x23262b,
        border: 0x42464d,
        text: 0xe9ebee,
        muted: 0xb1b7c1,
        accent: 0x8db7e5,
        warning: 0xf0a28e,
    };
}
pub fn number(n: Option<u64>, language: Language) -> String {
    n.map_or_else(
        || language.text("Unknown", "Desconocido").to_owned(),
        |v| v.to_string(),
    )
}
pub fn category(value: &str, l: Language) -> String {
    let text = match value {
        "system" => l.text("System", "Sistema"),
        "policy" => l.text("Policies", "Políticas"),
        "objective" => l.text("Objective", "Objetivo"),
        "user" => l.text("User", "Usuario"),
        "project_instructions" => l.text("Project instructions", "Instrucciones del proyecto"),
        "skill" => l.text("Skills", "Skills"),
        "tool_schema" => l.text("Tool schemas", "Esquemas de herramientas"),
        "history" => l.text("History", "Historial"),
        "file" => l.text("Files", "Archivos"),
        "attachment" => l.text("Attachments", "Adjuntos"),
        "tool_call" => l.text("Tool calls", "Llamadas"),
        "tool_result" => l.text("Tool results", "Resultados"),
        "memory" => l.text("Memory", "Memoria"),
        "summary" => l.text("Summaries", "Resúmenes"),
        "overhead" => l.text("Overhead", "Sobrecarga"),
        "decision" => l.text("Decisions", "Decisiones"),
        "pending" => l.text("Pending", "Pendientes"),
        "evidence" => l.text("Evidence", "Evidencias"),
        "approval" => l.text("Approvals", "Aprobaciones"),
        "revision" => l.text("Revisions", "Revisiones"),
        _ => return value.to_owned(),
    };
    text.to_owned()
}
pub fn title(entry: &Entry, l: Language) -> String {
    match &entry.provenance {
        Provenance::Unknown => format!(
            "{} · {}",
            entry.id,
            l.text("Unknown origin", "Origen desconocido")
        ),
        Provenance::File {
            relative_label,
            first_line,
            last_line,
            ..
        } => match (first_line, last_line) {
            (Some(a), Some(b)) => format!("{relative_label}:{a}–{b}"),
            _ => relative_label.clone(),
        },
        Provenance::Attachment { label } | Provenance::Instruction { label } => label.clone(),
        Provenance::Skill { name, version } => format!(
            "{name} · {}",
            version
                .as_deref()
                .unwrap_or(l.text("Unknown version", "Versión desconocida"))
        ),
        Provenance::SkillResource {
            name,
            relative_label,
            version,
        } => format!(
            "{name} / {relative_label} · {}",
            version
                .as_deref()
                .unwrap_or(l.text("Unknown version", "Versión desconocida"))
        ),
    }
}
