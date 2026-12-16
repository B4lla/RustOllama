//! Explicit daemon command, not the default daemon or diagnostic IPC.
//! Calls the same host as scheduler-probe; no subprocess or duplicate state.
use std::ffi::OsString;
fn parse(args: &[OsString]) -> Result<Option<Vec<String>>, Box<dyn std::error::Error>> {
    if !args.first().is_some_and(|a| a == "lab-scheduler") {
        return Ok(None);
    }
    let args = args[1..]
        .iter()
        .map(|a| {
            a.to_str()
                .map(str::to_owned)
                .ok_or("invalid scheduler argument")
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(args))
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let Some(args) = parse(args)? else {
        return Ok(false);
    };
    ai_agent_core::scheduler_host::run(&args).await?;
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_namespace_is_routed() -> Result<(), Box<dyn std::error::Error>> {
        assert!(parse(&["serve".into(), "data".into()])?.is_none());
        assert_eq!(
            parse(&["lab-scheduler".into(), "--help".into()])?,
            Some(vec!["--help".into()])
        );
        assert_eq!(parse(&["lab-scheduler".into()])?, Some(Vec::new()));
        Ok(())
    }
}
