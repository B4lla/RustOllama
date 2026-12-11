//! Bounded lexical HTML source excerpts. Not an HTML5 parser or DOM,
//! not visible-text semantics, never interpreted as markup or instructions.
use super::{Citation, Document, Error, Media};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRun<'a> {
    pub text: &'a str,
    pub citation: Citation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRuns<'a> {
    pub runs: Vec<SourceRun<'a>>,
    pub more: bool,
}

impl Document {
    /// Exact text spans outside markup; entity references remain literal.
    /// No CSS visibility inference, link following, or HTML evaluation.
    pub fn html_source_runs(&self) -> Result<SourceRuns<'_>, Error> {
        if self.media() != Media::Html {
            return Err(Error::Content);
        }
        let source = self.text();
        let lower = source.to_ascii_lowercase();
        let mut i = 0;
        let mut in_head = false;
        let mut runs = Vec::new();
        let mut more = false;
        while i < source.len() {
            if source.as_bytes()[i] != b'<' {
                let end = source[i..].find('<').map_or(source.len(), |n| i + n);
                if !in_head {
                    let raw = &source[i..end];
                    let text = raw.trim();
                    if !text.is_empty() {
                        let start = i + raw.len() - raw.trim_start().len();
                        if runs.len() >= 64 || text.len() > 8192 {
                            more = true;
                        } else {
                            let (text, citation) = self.cite(start, start + text.len())?;
                            runs.push(SourceRun { text, citation });
                        }
                    }
                }
                i = end;
                continue;
            }
            if source[i..].starts_with("<!--") {
                let n = source[i + 4..].find("-->").ok_or(Error::Content)?;
                let comment = &source[i + 4..i + 4 + n];
                if comment.contains("--") || comment.starts_with('>') || comment.starts_with("->") {
                    return Err(Error::Content);
                }
                i += 4 + n + 3;
                continue;
            }
            if lower[i..].starts_with("<!doctype html>") {
                if !source[..i].trim().is_empty() {
                    return Err(Error::Content);
                }
                i += "<!doctype html>".len();
                continue;
            }
            let end = tag_end(source, i)?;
            let raw = &lower[i + 1..end];
            let closing = raw.starts_with('/');
            let tag = if closing { &raw[1..] } else { raw };
            let n = tag
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                .count();
            if n == 0 || !tag.as_bytes()[0].is_ascii_alphabetic() {
                return Err(Error::Content);
            }
            let name = &tag[..n];
            let rest = &tag[n..];
            if !rest.is_empty() && !rest.as_bytes()[0].is_ascii_whitespace() && rest != "/" {
                return Err(Error::Content);
            }
            if closing && !rest.trim().is_empty() {
                return Err(Error::Content);
            }
            if matches!(
                name,
                "svg"
                    | "math"
                    | "template"
                    | "noscript"
                    | "plaintext"
                    | "xmp"
                    | "iframe"
                    | "noembed"
                    | "noframes"
                    | "listing"
            ) {
                return Err(Error::Content);
            }
            if matches!(name, "script" | "style" | "title" | "textarea") {
                if closing || rest.trim_end().ends_with('/') {
                    return Err(Error::Content);
                }
                i = skip_raw(&lower, end + 1, name)?;
                continue;
            }
            if name == "head" {
                if closing != in_head {
                    return Err(Error::Content);
                }
                in_head = !closing;
            }
            i = end + 1;
        }
        if in_head {
            return Err(Error::Content);
        }
        Ok(SourceRuns { runs, more })
    }
}

fn tag_end(source: &str, start: usize) -> Result<usize, Error> {
    let mut quote = None;
    for (offset, b) in source.as_bytes()[start + 1..].iter().copied().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'>' => return Ok(start + 1 + offset),
                b'<' => return Err(Error::Content),
                _ => {}
            }
        }
        if offset >= 8192 {
            return Err(Error::Limit);
        }
    }
    Err(Error::Content)
}

fn skip_raw(lower: &str, start: usize, name: &str) -> Result<usize, Error> {
    let marker = format!("</{name}");
    let relative = lower[start..].find(&marker).ok_or(Error::Content)?;
    let end = start + relative;
    if lower[start..end].contains("<!--") {
        return Err(Error::Content);
    }
    let close = tag_end(lower, end)?;
    if lower[end + marker.len()..close].trim().is_empty() {
        Ok(close + 1)
    } else {
        Err(Error::Content)
    }
}
