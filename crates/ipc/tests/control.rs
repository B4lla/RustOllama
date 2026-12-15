use ai_ipc::control::{self, ClientHello, ControlError, Operation, Reply, Request, ResultCode, ServerHello};
use prost::Message;
use tokio::io::AsyncWriteExt;

fn hello(major: u32, minor: u32, caps: Vec<i32>) -> ClientHello {
    ClientHello { major, minor, capabilities: caps }
}

#[test]
fn exact_wire_fixture_and_negotiation() -> Result<(), ControlError> {
    let input = hello(1, 3, vec![1, 2, 99]);
    assert_eq!(input.encode_to_vec(), [8, 1, 16, 3, 26, 3, 1, 2, 99]);
    let agreed = control::negotiate_hello(&input)?;
    assert_eq!(agreed.encode_to_vec(), [8, 1, 26, 2, 1, 2]);
    assert_eq!(control::validate_request(&agreed, &Request { operation: 2, ..Default::default() })?, Operation::Status);
    Ok(())
}

#[test]
fn incompatible_or_no_common_capability_rejected() {
    for input in [hello(2, 0, vec![1]), hello(0, 0, vec![1]), hello(1, 65536, vec![1]),
        hello(1, 0, vec![99]), hello(1, 0, vec![1; 33])] {
        assert!(control::negotiate_hello(&input).is_err());
    }
}

#[test]
fn unnegotiated_unknown_operations_and_invalid_reply_rejected() -> Result<(), ControlError> {
    let agreed = control::negotiate_hello(&hello(1, 0, vec![1]))?;
    for op in [0, 2, 99] {
        assert!(control::validate_request(&agreed, &Request { operation: op, ..Default::default() }).is_err());
    }
    let mut reply = Reply { operation: 2, code: ResultCode::Ok as i32, schema_version: 2, wal_enabled: true, owner_runs: 0, owner_interrupted: 0, replay: None, provider_usage: None };
    assert!(control::validate_reply(Operation::Ping, &reply).is_err());
    assert!(control::validate_reply(Operation::Status, &reply).is_ok());
    reply.code = ResultCode::Unavailable as i32;
    assert!(control::validate_reply(Operation::Status, &reply).is_err());
    reply.schema_version = 0;
    reply.wal_enabled = false;
    assert!(control::validate_reply(Operation::Status, &reply).is_ok());
    Ok(())
}

#[tokio::test]
async fn async_frame_matches_fixture() -> Result<(), ControlError> {
    let mut buffer = Vec::new();
    control::send(&mut buffer, &hello(1, 3, vec![1, 2, 99])).await?;
    assert_eq!(buffer, [0, 0, 0, 9, 8, 1, 16, 3, 26, 3, 1, 2, 99]);
    let decoded: ClientHello = control::receive(&mut buffer.as_slice()).await?;
    assert_eq!(decoded, hello(1, 3, vec![1, 2, 99]));
    Ok(())
}

#[tokio::test]
async fn invalid_frames_rejected() {
    for bytes in [&[0_u8, 0, 0, 0][..], &[0, 0, 16, 1][..], &[0, 0, 0, 2, 8][..], &[0, 0, 0, 1, 0xff][..], &[0, 0][..]] {
        let mut input = bytes;
        assert!(control::receive::<ClientHello>(&mut input).await.is_err());
    }
}

#[tokio::test]
async fn partial_async_reads() -> Result<(), ControlError> {
    let (mut writer, mut reader) = tokio::io::duplex(1);
    let transmit = async {
        for byte in [0, 0, 0, 5, 8, 1, 26, 1, 1] { writer.write_all(&[byte]).await?; }
        Ok::<(), std::io::Error>(())
    };
    let (sent, received) = tokio::join!(transmit, control::receive::<ServerHello>(&mut reader));
    sent?;
    assert_eq!(received?.capabilities, vec![1]);
    Ok(())
}

#[test]
fn owner_summary_is_optional_and_rejects_mixed_payloads() -> Result<(), ControlError> {
    let agreed = control::negotiate_hello(&hello(1, 0, vec![1, 3]))?;
    assert_eq!(agreed.capabilities, vec![1, 3]);
    let old = control::negotiate_hello(&hello(1, 0, vec![1, 2]))?;
    assert!(control::validate_request(&old, &Request { operation: 3, ..Default::default() }).is_err());
    let mut reply = Reply { operation: 3, code: ResultCode::Ok as i32, schema_version: 0,
        wal_enabled: false, owner_runs: 2, owner_interrupted: 1, replay: None, provider_usage: None };
    assert_eq!(reply.encode_to_vec(), [8, 3, 16, 1, 40, 2, 48, 1]);
    assert!(control::validate_reply(Operation::OwnerSummary, &reply).is_ok());
    reply.owner_interrupted = 3;
    assert!(control::validate_reply(Operation::OwnerSummary, &reply).is_err());
    reply.owner_interrupted = 1;
    reply.code = ResultCode::Unavailable as i32;
    assert!(control::validate_reply(Operation::OwnerSummary, &reply).is_err());
    reply.owner_runs = 0;
    reply.owner_interrupted = 0;
    assert!(control::validate_reply(Operation::OwnerSummary, &reply).is_ok());
    reply.schema_version = 3;
    assert!(control::validate_reply(Operation::OwnerSummary, &reply).is_err());
    Ok(())
}

#[test]
fn replay_requires_negotiated_valid_labels_and_rejects_mixed_reply() -> Result<(), ControlError> {
    use ai_ipc::control::{ReplayEvent, ReplayMetadata};
    let agreed = control::negotiate_hello(&hello(1, 0, vec![1, 4]))?;
    let mut request = Request { operation: 4, run_id: "run".into(), client_id: "ui".into(), after_sequence: 0 };
    assert_eq!(control::validate_request(&agreed, &request)?, Operation::ReplayNext);
    request.client_id.clear();
    assert!(control::validate_request(&agreed, &request).is_err());
    request.operation = 1;
    assert!(control::validate_request(&agreed, &request).is_err());
    let mut reply = Reply { operation: 4, code: 1, replay: Some(ReplayMetadata { acknowledged: 1,
        next: Some(ReplayEvent { sequence: 2, timestamp_ms: 102, state: "preparing".into() }) }), ..Default::default() };
    assert!(control::validate_reply(Operation::ReplayNext, &reply).is_ok());
    reply.replay.as_mut().ok_or(ControlError::Invalid)?.acknowledged = 2;
    assert!(control::validate_reply(Operation::ReplayNext, &reply).is_err());
    reply.code = 2;
    assert!(control::validate_reply(Operation::ReplayNext, &reply).is_err());
    reply.replay = None;
    assert!(control::validate_reply(Operation::ReplayNext, &reply).is_ok());
    Ok(())
}

#[test]
fn provider_usage_is_negotiated_and_validates_observations() -> Result<(), ControlError> {
    use ai_ipc::control::{ProviderRunUsage, ProviderUsageObservation};
    let old = control::negotiate_hello(&hello(1, 0, vec![1, 4]))?;
    let new = control::negotiate_hello(&hello(1, 0, vec![5]))?;
    let mut request = Request { operation: 5, run_id: "run".into(), after_sequence: 2, ..Default::default() };
    assert!(control::validate_request(&old, &request).is_err());
    assert_eq!(control::validate_request(&new, &request)?, Operation::ProviderRunUsage);
    request.client_id = "unexpected".into();
    assert!(control::validate_request(&new, &request).is_err());
    let mut reply = Reply { operation: 5, code: 1, provider_usage: Some(ProviderRunUsage {
        session_id: "s".into(), provider: "claude".into(), session_state: "account_revoked".into(),
        after_sequence: 2, observations: vec![ProviderUsageObservation {
            sequence: 3, metric: "input_tokens".into(), observation: "measured".into(),
            value: Some(0), recorded_ms: 100,
        }], next: None, capability_revision: Some(2),
    }), ..Default::default() };
    assert!(control::validate_reply(Operation::ProviderRunUsage, &reply).is_ok());
    let decoded = Reply::decode(reply.encode_to_vec().as_slice()).map_err(|_| ControlError::Invalid)?;
    assert_eq!(decoded, reply);
    reply.provider_usage.as_mut().ok_or(ControlError::Invalid)?.capability_revision = Some(0);
    assert!(control::validate_reply(Operation::ProviderRunUsage, &reply).is_err());
    reply.provider_usage.as_mut().ok_or(ControlError::Invalid)?.capability_revision = None;
    assert!(control::validate_reply(Operation::ProviderRunUsage, &reply).is_ok());
    reply.provider_usage.as_mut().ok_or(ControlError::Invalid)?.observations[0].value = None;
    assert!(control::validate_reply(Operation::ProviderRunUsage, &reply).is_err());
    reply.provider_usage.as_mut().ok_or(ControlError::Invalid)?.observations[0].observation = "unknown".into();
    assert!(control::validate_reply(Operation::ProviderRunUsage, &reply).is_ok());
    reply.provider_usage.as_mut().ok_or(ControlError::Invalid)?.next = Some(3);
    assert!(control::validate_reply(Operation::ProviderRunUsage, &reply).is_err());
    Ok(())
}
