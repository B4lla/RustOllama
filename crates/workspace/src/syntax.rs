//! Bounded lexical highlighting, independent of the UI toolkit.
//! Not a parser: raw strings, templates and embedded languages are limited.
use super::{Error, MAX_FILE, Result, as_text, digest};
use serde::Serialize;

const MAX_SPANS: usize = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Sql,
    Shell,
    Plain,
}

pub fn language_for_path(path: &str) -> Language {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("rs") => Language::Rust,
        Some("py" | "pyi") => Language::Python,
        Some("js" | "jsx" | "mjs" | "cjs") => Language::JavaScript,
        Some("ts" | "tsx" | "mts" | "cts") => Language::TypeScript,
        Some("json") => Language::Json,
        Some("sql") => Language::Sql,
        Some("sh" | "bash" | "zsh") => Language::Shell,
        _ => Language::Plain,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenKind {
    Keyword,
    Comment,
    String,
    Number,
    Literal,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Highlight {
    pub language: Language,
    pub sha256: String,
    pub spans: Vec<HighlightSpan>,
    pub truncated: bool,
}

fn word_kind(lang: Language, word: &str) -> Option<TokenKind> {
    let lower;
    let word = if lang == Language::Sql {
        lower = word.to_ascii_lowercase();
        &lower
    } else {
        word
    };
    let (keywords, literals) = match lang {
        Language::Rust => (
            "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type unsafe use where while",
            "true false None Some",
        ),
        Language::Python => (
            "and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case",
            "True False None",
        ),
        Language::JavaScript | Language::TypeScript => (
            "async await break case catch class const continue debugger default delete do else export extends finally for function if import in instanceof let new return static super switch throw try typeof var void while with yield interface type implements enum public private protected readonly keyof declare",
            "true false null undefined",
        ),
        Language::Json => ("", "true false null"),
        Language::Sql => (
            "select from where join inner left right full outer on group by having order limit offset insert into values update set delete create alter drop table index union all distinct as and or not is in exists with case when then else end returning begin commit rollback",
            "true false null",
        ),
        Language::Shell => (
            "if then else elif fi for while until do done case esac function in export local return",
            "true false",
        ),
        Language::Plain => ("", ""),
    };
    if literals.split_ascii_whitespace().any(|w| w == word) {
        Some(TokenKind::Literal)
    } else if keywords.split_ascii_whitespace().any(|w| w == word) {
        Some(TokenKind::Keyword)
    } else {
        None
    }
}

fn next(text: &str, at: usize) -> usize {
    at + text[at..].chars().next().map_or(0, char::len_utf8)
}

fn quoted(text: &str, at: usize, quote: &str, sql: bool) -> usize {
    let mut i = at + quote.len();
    while i < text.len() {
        if text[i..].starts_with(quote) {
            i += quote.len();
            if sql && text[i..].starts_with(quote) {
                i += quote.len();
                continue;
            }
            break;
        }
        if !sql && text.as_bytes()[i] == b'\\' {
            i += 1;
            if i < text.len() {
                i = next(text, i);
            }
        } else {
            i = next(text, i);
        }
    }
    i
}

fn block_comment(text: &str, at: usize, nested: bool) -> usize {
    let mut i = at + 2;
    let mut depth = 1_usize;
    while i < text.len() {
        if nested && text[i..].starts_with("/*") {
            depth += 1;
            i += 2;
        } else if text[i..].starts_with("*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                break;
            }
        } else {
            i = next(text, i);
        }
    }
    i
}

fn is_ident(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

pub fn highlight(language: Language, text: &str, expected: &str) -> Result<Highlight> {
    if text.len() > MAX_FILE {
        return Err(Error::Limit);
    }
    as_text(text.as_bytes())?;
    let hash = digest(text.as_bytes());
    if hash != expected {
        return Err(Error::Conflict);
    }
    let mut out = Highlight {
        language,
        sha256: hash,
        spans: Vec::new(),
        truncated: false,
    };
    if language == Language::Plain {
        return Ok(out);
    }
    let c_style = matches!(
        language,
        Language::Rust | Language::JavaScript | Language::TypeScript
    );
    let mut i = 0;
    while i < text.len() {
        let start = i;
        let rest = &text[i..];
        let c = rest.chars().next().ok_or(Error::Unsupported)?;
        let line_comment = (c_style && rest.starts_with("//"))
            || (matches!(language, Language::Python | Language::Shell) && c == '#')
            || (language == Language::Sql && rest.starts_with("--"));
        let kind = if line_comment {
            i += rest.find('\n').unwrap_or(rest.len());
            Some(TokenKind::Comment)
        } else if (c_style || language == Language::Sql) && rest.starts_with("/*") {
            i = block_comment(text, i, language == Language::Rust);
            Some(TokenKind::Comment)
        } else if c == '"'
            || (c == '\'' && language != Language::Json && language != Language::Rust)
            || (c == char::from(96)
                && matches!(
                    language,
                    Language::JavaScript | Language::TypeScript | Language::Shell
                ))
        {
            let triple = language == Language::Python
                && (rest.starts_with("\"\"\"") || rest.starts_with("'''"));
            let q = &rest[..if triple { 3 } else { c.len_utf8() }];
            i = quoted(text, i, q, language == Language::Sql);
            Some(TokenKind::String)
        } else if language == Language::Rust && c == '\'' {
            // Distinguish a simple character literal from a lifetime.
            let mut end = next(text, i);
            if end < text.len() && text.as_bytes()[end] == b'\\' {
                end += 1;
            }
            if end < text.len() {
                end = next(text, end);
            }
            if text.get(end..).is_some_and(|s| s.starts_with('\'')) {
                i = end + 1;
                Some(TokenKind::String)
            } else {
                i = next(text, i);
                None
            }
        } else if c.is_ascii_digit() {
            i = next(text, i);
            while i < text.len() {
                let x = text[i..].chars().next().ok_or(Error::Unsupported)?;
                if !(x.is_ascii_alphanumeric()
                    || x == '_'
                    || (x == '.' && !text[i..].starts_with("..")))
                {
                    break;
                }
                i = next(text, i);
            }
            Some(TokenKind::Number)
        } else if is_ident(c) {
            i = next(text, i);
            while i < text.len() && text[i..].chars().next().is_some_and(is_ident) {
                i = next(text, i);
            }
            word_kind(language, &text[start..i])
        } else {
            i = next(text, i);
            matches!(
                c,
                '+' | '-' | '*' | '/' | '=' | '!' | '<' | '>' | '&' | '|' | '%' | '^' | '~'
            )
            .then_some(TokenKind::Operator)
        };
        if let Some(kind) = kind {
            if out.spans.len() == MAX_SPANS {
                out.truncated = true;
                break;
            }
            out.spans.push(HighlightSpan {
                start,
                end: i,
                kind,
            });
        }
    }
    Ok(out)
}
