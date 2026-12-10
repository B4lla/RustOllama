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
