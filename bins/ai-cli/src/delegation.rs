//! Terminal consumer for the trusted host's inherited, read-only status pipe.
use ai_ipc::delegation::{Correlation, Reader, Update, display_run_key};
use std::io::{self, Read, Write};

pub fn watch_stdin(out: impl Write, correlated: bool) -> io::Result<()> {
    use std::io::IsTerminal as _;
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "requires a progress pipe from the trusted host",
        ));
    }
    watch(stdin.lock(), out, correlated)
}

fn watch(mut input: impl Read, mut out: impl Write, correlated: bool) -> io::Result<()> {
    if correlated {
        let key = Correlation::read(&mut input)?;
        writeln!(out, "Run key: {}", display_run_key(key.run_key()))?;
        writeln!(out, "Task: {}", key.task())?;
        out.flush()?;
    }

    let mut reader = Reader::default();
    while let Some(update) = reader.next(&mut input)? {
        // Never render terminal success if there are extra bytes or another
        // frame after it. Outcome statuses do not imply permission to act.
        if update.terminal() {
            reader.next(&mut input)?;
        }
        match update {
            Update::Started => writeln!(out, "Worker started")?,
            Update::LoadingModel => writeln!(out, "Loading model")?,
            Update::EvaluatingPrompt(prompt) => {
                writeln!(out, "Evaluating prompt: {prompt} tokens")?
            }
            Update::Generating { prompt, sampled } => {
                writeln!(out, "Generating: {sampled} sampled, {prompt} prompt tokens")?
            }
            Update::AwaitingReview { prompt, completion } => writeln!(
                out,
                "Awaiting review: {completion} sampled, {prompt} prompt tokens"
            )?,
            Update::Cancelled => writeln!(out, "Cancelled")?,
            Update::TimedOut => writeln!(out, "Timed out")?,
            Update::Failed => writeln!(out, "Worker failed")?,
            Update::AuthorizationLost => writeln!(out, "Authorization lost")?,
            Update::UnconfirmedExit => writeln!(out, "Worker exit unconfirmed")?,
        }
        out.flush()?;
        if update.terminal() {
            break;
        }
    }
    Ok(())
}
