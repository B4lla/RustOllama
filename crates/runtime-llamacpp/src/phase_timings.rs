//! Strict measurements reported by the pinned llama.cpp final usage chunk.
use ai_runtime::ReportedUsage;
use serde_json::Value;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhaseTimings {
    pub prompt_tokens: u64,
    pub generated_tokens: u64,
    pub prefill_ms: f64,
    pub decode_ms: f64,
}

fn invalid() -> io::Error {
    io::Error::other("invalid or incomparable native prefill/decode timings")
}

impl PhaseTimings {
    pub(crate) fn parse(value: &Value, usage: ReportedUsage) -> io::Result<Self> {
        let n = |k| value.get(k).and_then(Value::as_u64).ok_or_else(invalid);
        let ms = |k| {
            value
                .get(k)
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && (0.001..=1_800_000.0).contains(v))
                .ok_or_else(invalid)
        };
        let prompt_tokens = n("prompt_n")?;
        let generated_tokens = n("predicted_n")?;
        if n("cache_n")? != 0
            || !(1..=131_072).contains(&prompt_tokens)
            || !(1..=8192).contains(&generated_tokens)
            || usage.prompt_tokens != Some(prompt_tokens)
            || usage.completion_tokens != Some(generated_tokens)
            || usage.total_tokens != Some(prompt_tokens + generated_tokens)
            || value.get("draft_n").is_some()
            || value.get("draft_n_accepted").is_some()
        {
            return Err(invalid());
        }
        Ok(Self {
            prompt_tokens,
            generated_tokens,
            prefill_ms: ms("prompt_ms")?,
            decode_ms: ms("predicted_ms")?,
        })
    }

    pub fn prefill_tokens_per_second(self) -> f64 {
        self.prompt_tokens as f64 * 1000.0 / self.prefill_ms
    }

    pub fn decode_tokens_per_second(self) -> Option<f64> {
        // The first generated token comes from the final prompt batch.
        self.generated_tokens
            .checked_sub(1)
            .filter(|n| *n != 0)
            .map(|n| n as f64 * 1000.0 / self.decode_ms)
    }

    pub fn same_work(self, other: Self) -> bool {
        self.prompt_tokens == other.prompt_tokens && self.generated_tokens == other.generated_tokens
    }
}
