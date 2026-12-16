//! Deterministic, synthetic inputs shared by native UI candidates. Not benchmarks.
pub mod experiments;
pub mod planning;
pub mod series;
pub mod transport;

use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
};

pub const MESSAGE_COUNT: usize = 10_000;
pub const FILE_COUNT: usize = 10_000;
pub const DIFF_LINES: usize = 5_000;
pub const TERMINAL_LINES: usize = 10_000;
pub const SOURCE_BYTES: usize = 2 * 1024 * 1024;

fn messages(mut out: impl Write, count: usize) -> io::Result<()> {
    for i in 0..count {
        let role = if i % 2 == 0 { "user" } else { "assistant" };
        let body = match i % 10 {
            0 => r#"**Markdown** — código 日本語.\nSecond line."#,
            1 => r#"## Summary\n- First item\n- *Second item*"#,
            2 => r#"> Quoted fixture\n\n1. First\n2. Second"#,
            3 => r#"```rust\n  let value = 42;\n```\nDone."#,
            4 => r#"Inline `code` and **strong** text."#,
            5 => r#"Literal [link](https://example.invalid) and <tag>."#,
            6 => r#"```text\nUnclosed fence: source fallback."#,
            7 => r#"Plain text — español, 日本語, Ελληνικά."#,
            8 => r#"| Item | Status |\n| --- | --- |\n| Código | Ready |\n| 日本語 | |"#,
            _ => r#"- [ ] Pending fixture\n- [x] Completed fixture"#,
        };
        writeln!(
            out,
            r#"{{"id":{i},"role":"{role}","text":"Synthetic message {i}\n{body}"}}"#
        )?;
    }
    out.flush()
}

fn diff(mut out: impl Write, pairs: usize) -> io::Result<()> {
    writeln!(out, "--- a/sample.rs\n+++ b/sample.rs")?;
    writeln!(out, "@@ -1,{pairs} +1,{pairs} @@")?;
    for i in 0..pairs {
        writeln!(out, "-let value_{i} = 0;")?;
    }
    for i in 0..pairs {
        writeln!(out, "+let value_{i} = 1;")?;
    }
    out.flush()
}

fn terminal(mut out: impl Write, count: usize) -> io::Result<()> {
    for i in 0..count {
        writeln!(out, "\x1b[32mINFO\x1b[0m fixture line {i:05}")?;
    }
    out.flush()
}

fn terminal_recording(mut out: impl Write, name: &str, count: usize) -> io::Result<()> {
    for i in 0..count {
        let level = match i % 4 {
            0 => "\x1b[1;32mINFO\x1b[0m",
            1 => "\x1b[33mWARN\x1b[0m",
            2 => "\x1b[38;5;196mERROR\x1b[0m",
            _ => "\x1b[38;2;64;160;210mDEBUG\x1b[0m",
        };
        writeln!(out, "{level} {name} fixture {i:05} · código 日本語")?;
    }
    out.flush()
}
fn source(mut out: impl Write, bytes: usize) -> io::Result<()> {
    let line = b"const _: &str = \"synthetic source file\"; // fixture\n";
    let full = bytes / line.len();
    for _ in 0..full {
        out.write_all(line)?;
    }
    let remainder = bytes % line.len();
    if remainder > 0 {
        // Preserve the exact size without leaving invalid partial syntax.
        out.write_all(&[b' '; 128][..remainder])?;
    }
    out.flush()
}

fn output(path: &Path) -> io::Result<BufWriter<File>> {
    Ok(BufWriter::new(
        File::options().write(true).create_new(true).open(path)?,
    ))
}

/// The destination must not exist, and its parent must exist. Never overwrite
/// user files. An I/O error leaves the partial fixture directory for inspection;
/// the completion marker is written only after all inputs have been flushed.
/// Run only in a trusted, user-selected local directory.
pub fn generate(destination: &Path) -> io::Result<()> {
    fs::create_dir(destination)?;
    messages(output(&destination.join("messages.jsonl"))?, MESSAGE_COUNT)?;
    diff(output(&destination.join("changes.diff"))?, DIFF_LINES / 2)?;
    terminal(output(&destination.join("terminal.ansi"))?, TERMINAL_LINES)?;
    terminal_recording(
        output(&destination.join("terminal-build.ansi"))?,
        "build",
        1000,
    )?;
    terminal_recording(
        output(&destination.join("terminal-test.ansi"))?,
        "test",
        1000,
    )?;
    source(output(&destination.join("large.rs"))?, SOURCE_BYTES)?;
    let tree = destination.join("tree");
    fs::create_dir(&tree)?;
    for directory in 0..100 {
        let folder = tree.join(format!("dir-{directory:03}"));
        fs::create_dir(&folder)?;
        for file in 0..100 {
            let mut writer = output(&folder.join(format!("file-{file:03}.rs")))?;
            writeln!(writer, "// Synthetic file {directory}/{file}")?;
            writer.flush()?;
        }
    }
    let pending = destination.join("COMPLETE.tmp");
    let mut marker = output(&pending)?;
    writeln!(marker, "synthetic-fixtures-v1")?;
    marker.flush()?;
    drop(marker);
    fs::rename(pending, destination.join("COMPLETE.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_message_count_and_roles() -> io::Result<()> {
        let mut first = Vec::new();
        let mut second = Vec::new();
        messages(&mut first, 3)?;
        messages(&mut second, 3)?;
        assert_eq!(first, second);
        assert_eq!(first.iter().filter(|&&b| b == b'\n').count(), 3);
        assert!(first.windows(6).any(|s| s == b"\"user\""));
        assert!(first.windows(11).any(|s| s == b"\"assistant\""));
        Ok(())
    }

    #[test]
    fn varied_chat_fixture_keeps_one_physical_line_per_message() -> io::Result<()> {
        let mut data = Vec::new();
        messages(&mut data, 10)?;
        let text = std::str::from_utf8(&data).map_err(io::Error::other)?;
        assert_eq!(text.lines().count(), 10);
        for (marker, line) in [
            ("## Summary", 1),
            ("```rust", 3),
            ("[link]", 5),
            ("Unclosed fence", 6),
            ("| Item | Status |", 8),
            ("- [x] Completed", 9),
        ] {
            assert!(text.lines().nth(line).is_some_and(|s| s.contains(marker)));
        }
        Ok(())
    }

    #[test]
    fn diff_and_ansi_counts() -> io::Result<()> {
        let mut patch = Vec::new();
        diff(&mut patch, 5)?;
        assert_eq!(patch.iter().filter(|&&b| b == b'\n').count(), 13);
        let mut ansi = Vec::new();
        terminal(&mut ansi, 7)?;
        assert_eq!(ansi.iter().filter(|&&b| b == b'\n').count(), 7);
        assert!(ansi.windows(5).any(|s| s == b"\x1b[32m"));
        Ok(())
    }

    #[test]
    fn secondary_recordings_are_deterministic_and_include_extended_sgr() -> io::Result<()> {
        let mut a = Vec::new();
        let mut b = Vec::new();
        terminal_recording(&mut a, "build", 8)?;
        terminal_recording(&mut b, "build", 8)?;
        assert_eq!(a, b);
        let text = std::str::from_utf8(&a).map_err(io::Error::other)?;
        assert_eq!(text.lines().count(), 8);
        assert!(text.contains("\x1b[38;5;196mERROR"));
        assert!(text.contains("\x1b[38;2;64;160;210mDEBUG"));
        Ok(())
    }
    #[test]
    fn source_size_exact() -> io::Result<()> {
        for bytes in [0, 1, 2, 55, 1024, SOURCE_BYTES] {
            let mut content = Vec::new();
            source(&mut content, bytes)?;
            assert_eq!(content.len(), bytes);
        }
        Ok(())
    }
}
