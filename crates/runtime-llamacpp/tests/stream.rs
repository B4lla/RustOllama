use ai_runtime::{ReportedUsage, StreamEvent};
use ai_runtime_llamacpp::sse::Decoder;
use std::io;

const VALID: &str = concat!(
    ": ping\r\n\r\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\r\n\r\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"á\"},\"finish_reason\":null}]}\n\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"choices\":[],\n",
    "data: \"usage\":{\"prompt_tokens\":4,\"completion_tokens\":1,\"total_tokens\":5}}\n\n",
    "data: [DONE]\n\n"
);

#[test]
fn split_every_byte_including_utf8_and_crlf() -> io::Result<()> {
    let mut decoder = Decoder::default();
    let mut events = Vec::new();
    for byte in VALID.as_bytes() {
        decoder.push(std::slice::from_ref(byte), |event| {
            events.push(event);
            Ok(())
        })?;
    }
    decoder.finish()?;
    assert_eq!(
        events,
        vec![
            StreamEvent::Text {
                content: "á".into()
            },
            StreamEvent::Finish {
                reason: "stop".into()
            },
            StreamEvent::Usage {
                usage: ReportedUsage {
                    prompt_tokens: Some(4),
                    completion_tokens: Some(1),
                    total_tokens: Some(5)
                }
            },
            StreamEvent::Done,
        ]
    );
    Ok(())
}

#[test]
fn truncated_stream_is_not_success() -> io::Result<()> {
    let mut decoder = Decoder::default();
    decoder.push(
        VALID.trim_end_matches("data: [DONE]\n\n").as_bytes(),
        |_| Ok(()),
    )?;
    assert!(decoder.finish().is_err());
    Ok(())
}

#[test]
fn rejects_early_done_and_error_frames() {
    for frame in [
        "data: [DONE]\n\n",
        "data: {\"error\":{}}\n\n",
        "data: not json\n\n",
    ] {
        assert!(
            Decoder::default()
                .push(frame.as_bytes(), |_| Ok(()))
                .is_err()
        );
    }
}

#[test]
fn rejects_tool_calls_in_chat_only_probe() {
    let frame = "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[]}}]}\n\n";
    assert!(
        Decoder::default()
            .push(frame.as_bytes(), |_| Ok(()))
            .is_err()
    );
}

#[test]
fn rejects_oversized_frame() {
    assert!(
        Decoder::default()
            .push(&vec![b'a'; 256 * 1024 + 1], |_| Ok(()))
            .is_err()
    );
}

#[test]
fn rejects_data_after_done() -> io::Result<()> {
    let mut decoder = Decoder::default();
    decoder.push(VALID.as_bytes(), |_| Ok(()))?;
    assert!(decoder.push(b"data: [DONE]\n\n", |_| Ok(())).is_err());
    Ok(())
}

#[test]
fn consumer_failure_propagates() {
    let error = Decoder::default().push(VALID.as_bytes(), |_| {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    });
    assert!(matches!(error, Err(e) if e.kind() == io::ErrorKind::BrokenPipe));
}

fn terminal_measurement(generated: u64) -> serde_json::Value {
    serde_json::json!({
        "choices": [],
        "usage": {"prompt_tokens": 8, "completion_tokens": generated, "total_tokens": 8 + generated},
        "timings": {"cache_n": 0, "prompt_n": 8, "prompt_ms": 20.25,
                    "predicted_n": generated, "predicted_ms": 4.0}
    })
}

fn measured_frame(usage: serde_json::Value) -> String {
    format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: {usage}\n\ndata: [DONE]\n\n"
    )
}

#[test]
fn pinned_phase_rates_exclude_first_token_from_decode_iterations() -> io::Result<()> {
    for generated in [1, 3] {
        let mut decoder = Decoder::with_pinned_timings();
        let data = measured_frame(terminal_measurement(generated));
        for part in data.as_bytes().chunks(3) {
            decoder.push(part, |_| Ok(()))?;
        }
        let timing = decoder.finish_measured()?;
        assert_eq!(timing.prefill_ms, 20.25);
        assert_eq!(timing.decode_ms, 4.0);
        assert_eq!(
            timing.decode_tokens_per_second(),
            (generated == 3).then_some(500.0)
        );
    }
    Ok(())
}

#[test]
fn pinned_phase_samples_reject_cache_usage_mismatch_and_unbounded_timings() {
    for (field, bad) in [
        ("cache_n", serde_json::json!(1)),
        ("prompt_n", serde_json::json!(9)),
        ("predicted_ms", serde_json::json!(0.0)),
        ("predicted_ms", serde_json::json!(1e-310)),
        ("prompt_ms", serde_json::json!(1800001)),
        ("draft_n", serde_json::json!(1)),
    ] {
        let mut data = terminal_measurement(3);
        data["timings"][field] = bad;
        let mut d = Decoder::with_pinned_timings();
        assert!(d.push(measured_frame(data).as_bytes(), |_| Ok(())).is_err());
    }
}

#[test]
fn ordinary_sse_does_not_require_private_vendor_timings() -> io::Result<()> {
    let mut data = terminal_measurement(3);
    data["timings"] = serde_json::Value::Null;
    let data = measured_frame(data);
    let mut general = Decoder::default();
    general.push(data.as_bytes(), |_| Ok(()))?;
    general.finish()?;
    assert!(
        Decoder::with_pinned_timings()
            .push(data.as_bytes(), |_| Ok(()))
            .is_err()
    );
    Ok(())
}
