//! Linux operator-only launch preview for the external official CLI.
//! This is not a process API: RustOllama never executes the rendered text,
//! forwards prompts or reads the official CLI's credentials/transcripts.
use super::{Error,binary_sha256,status::ExternalPaths};
use std::path::Path;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Mode{Open,ResumePicker}
pub struct Preview{command:String,sha256:[u8;32]}
fn quote(path:&Path)->Result<String,Error>{
    let s=path.to_str().ok_or(Error::Path)?;
    if s.is_empty()||s.chars().any(char::is_control){return Err(Error::Path);}
    // POSIX single-quote concatenation; no substitution, shell metacharacter
    // interpretation or user-provided flags. Non-UTF8 paths fail closed.
    Ok(format!("'{}'",s.replace('\'',"'\\''")))
}
impl Preview{
    pub(super) fn new(paths:ExternalPaths,exe:&Path,workspace:&Path,mode:Mode)->Result<Self,Error>{
        let sha256=binary_sha256(exe)?;
        let cmd=format!(
            r#"(cd -- {} && /usr/bin/env -i PATH=/usr/local/bin:/usr/bin:/bin TERM="${{TERM:-xterm}}" HOME={} CLAUDE_CONFIG_DIR={} TMPDIR={} {}{})"#,
            quote(workspace)?,quote(&paths.home)?,quote(&paths.config)?,quote(&paths.temp)?,quote(exe)?,
            match mode{Mode::Open=>"",Mode::ResumePicker=>" --resume"});
        Ok(Self{command:cmd,sha256})
    }
    /// Private operator output, not a model-facing tool or automatic command.
    pub fn command(&self)->&str{&self.command}
    pub fn sha256_hex(&self)->String{
        self.sha256.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn shell_quote_does_not_interpret_path_characters(){
        assert_eq!(quote(Path::new("/a b/o'neil/$HOME")).unwrap(),r"'/a b/o'\''neil/$HOME'");
        assert!(quote(Path::new("/a\nb")).is_err());
    }
}
