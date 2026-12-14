#![cfg(feature = "skill-studio-local")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode,
    library::{
        Library,
        context::SkillRequest,
        instruction_io::{Roots, discover},
        local::{History, LocalRuntime, Role, TransportError},
        provider::Budget,
    },
    studio::{Package, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, Support, Version, WorkspaceId};
use ai_provider_gateway as gateway;
use ai_runtime::StreamEvent;
use ai_tool_broker::{Decision, Policy, Rule, Scope};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

fn scope(chat: bool) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: chat.then(|| ProjectId::parse("project").unwrap()),
        conversation: chat.then(|| ConversationId::parse("chat").unwrap()),
    }
}
fn fixture() -> Library {
    let mut lib = Library::new(scope(false)).unwrap();
    let p = Package {
        directory_name: "fixture",
        origin: "local",
        source: "---\nname: fixture\ndescription: Review\n---\nSkill body\n",
        resources: &[],
    };
    let hash = review_package(&p).unwrap().review_sha256;
    lib.import(0, &p, &hash).unwrap();
    lib.assign(1, &scope(true), "fixture", &hash, SkillMode::Manual)
        .unwrap();
    lib
}
fn provider() -> (
    gateway::Binding,
    gateway::AccountSnapshot,
    gateway::Negotiated,
) {
    let s = scope(true);
    let account = gateway::AccountKey {
        owner: s.owner.clone(),
        provider: gateway::ProviderId::parse("local").unwrap(),
        account: gateway::AccountId::parse("profile").unwrap(),
    };
    let pscope = gateway::Scope {
        owner: s.owner,
        workspace: s.workspace,
        project: s.project,
        conversation: s.conversation.unwrap(),
    };
    let profile = gateway::AccountSnapshot {
        key: account.clone(),
        scope: pscope.clone(),
        state: gateway::AccountState::Active,
        billing: gateway::Billing::Local,
        valid_until_ms: 1000,
    };
    let model = gateway::ModelId::parse("model").unwrap();
    let negotiated = gateway::Negotiated {
        account: account.clone(),
        model: model.clone(),
        revision: gateway::NegotiationId::parse("revision").unwrap(),
        contract: Version::V1,
        valid_until_ms: 1000,
        capabilities: gateway::Capabilities {
            chat: Support::Supported,
            context: Support::Supported,
            ..Default::default()
        },
        efforts: vec![],
    };
    let binding = gateway::Binding::admit(
        gateway::Selection {
            scope: pscope,
            account,
            model,
            mode: gateway::Mode::Inference,
            effort: None,
        },
        &profile,
        &negotiated,
        1,
    )
    .unwrap();
    (binding, profile, negotiated)
}
fn budget() -> Budget {
    Budget {
        window: 2048,
        output_reserve: 128,
        margin: 64,
    }
}
fn runtime(binding: gateway::Binding, port: u16, instance: u8) -> LocalRuntime {
    LocalRuntime::new(
        binding,
        port,
        "local-model".into(),
        "a".repeat(64),
        [instance; 32],
        [2; 32],
        Duration::from_secs(3),
    )
    .unwrap()
}
fn policy(turn: &ai_agent_core::skills::library::local::LocalTurn) -> Policy {
    Policy::new(vec![Rule {
        scope: turn.request().scope.clone(),
        action: turn.request().action,
        decision: Decision::Ask,
        fingerprint: Some(turn.request().fingerprint),
    }])
}
// One real HTTP connection to a test server. No model or external network.
fn fixture_server(
    listener: TcpListener,
    response: &'static str,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let start = std::time::Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("fixture accept failed: {e}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut buffer = Vec::new();
        let mut scratch = [0; 4096];
        let (header_end, length) = loop {
            let n = socket.read(&mut scratch).unwrap();
            assert!(n > 0);
            buffer.extend_from_slice(&scratch[..n]);
            assert!(buffer.len() <= 2 * 1024 * 1024);
            if let Some(i) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = std::str::from_utf8(&buffer[..i])
                    .unwrap()
                    .to_ascii_lowercase();
                assert!(headers.starts_with("post /v1/chat/completions http/1.1"));
                assert!(headers.contains(&format!("authorization: bearer {}", "a".repeat(64))));
                let length: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                break (i + 4, length);
            }
        };
        while buffer.len() < header_end + length {
            let n = socket.read(&mut scratch).unwrap();
            assert!(n > 0);
            buffer.extend_from_slice(&scratch[..n]);
        }
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
        socket.flush().unwrap();
        buffer[header_end..header_end + length].to_vec()
    })
}
const SSE: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
#[tokio::test]
async fn approved_agents_and_skills_reach_actual_http_transport() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::write(root.join("AGENTS.md"), "root instructions").unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "src/main.rs", &roots).unwrap();
    let lib = fixture();
    let selected = lib.discover(&chat).unwrap()[0].1.clone();
    let requests = [SkillRequest {
        selection: &selected,
        activation: Activation::Manual,
        resources: &[],
    }];
    let (binding, profile, negotiated) = provider();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let runtime = runtime(binding, listener.local_addr().unwrap().port(), 1);
    let history = [
        History {
            role: Role::User,
            text: "previous",
        },
        History {
            role: Role::Assistant,
            text: "answer",
        },
    ];
    let mut approved_bytes = Vec::new();
    let turn = runtime
        .prepare(
            &lib,
            &chat,
            &discovery,
            &roots,
            &requests,
            &history,
            "task",
            &RunId::parse("run").unwrap(),
            1,
            budget(),
            4096,
            |wire| {
                approved_bytes = wire.to_vec();
                Ok(100)
            },
        )
        .unwrap();
    assert_eq!(turn.fragments().len(), 2);
    let policy = policy(&turn);
    let grant = policy.approve(turn.request(), 1, 100).unwrap();
    let server = fixture_server(listener, SSE);
    let mut events = Vec::new();
    runtime
        .send(
            turn,
            &lib,
            &discovery,
            &roots,
            &requests,
            &history,
            &profile,
            &negotiated,
            &policy,
            grant,
            2,
            || true,
            std::future::pending(),
            |event| {
                events.push(event);
                Ok(())
            },
        )
        .await
        .unwrap();
    let delivered = server.join().unwrap();
    assert_eq!(delivered, approved_bytes);
    let body: serde_json::Value = serde_json::from_slice(&delivered).unwrap();
    assert_eq!(body["model"], "local-model");
    assert_eq!(body["max_tokens"], 128);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][3]["role"], "user");
    let payload: serde_json::Value =
        serde_json::from_str(body["messages"][3]["content"].as_str().unwrap()).unwrap();
    assert_eq!(payload["user_text"], "task");
    assert_eq!(
        payload["repository_context"][0]["text"],
        "root instructions"
    );
    assert_eq!(payload["repository_context"][1]["text"], "Skill body\n");
    assert!(matches!(events.first(), Some(StreamEvent::Text { content }) if content == "ok"));
    assert!(matches!(events.last(), Some(StreamEvent::Done)));
}
#[tokio::test]
async fn changed_instance_history_or_agents_rejects_before_network() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "src/main.rs", &roots).unwrap();
    let lib = fixture();
    let (binding, profile, negotiated) = provider();
    let first = runtime(binding.clone(), 17981, 1);
    let changed = runtime(binding, 17981, 2);
    let make = |attempt| {
        first
            .prepare(
                &lib,
                &chat,
                &discovery,
                &roots,
                &[],
                &[],
                "task",
                &RunId::parse("run").unwrap(),
                attempt,
                budget(),
                4096,
                |_| Ok(100),
            )
            .unwrap()
    };
    let turn = make(1);
    let p = policy(&turn);
    let grant = p.approve(turn.request(), 1, 100).unwrap();
    assert_eq!(
        changed
            .send(
                turn,
                &lib,
                &discovery,
                &roots,
                &[],
                &[],
                &profile,
                &negotiated,
                &p,
                grant,
                2,
                || true,
                std::future::pending(),
                |_| Ok(())
            )
            .await,
        Err(TransportError::Skill(Error::Stale))
    );
    let turn = make(2);
    let p = policy(&turn);
    let grant = p.approve(turn.request(), 1, 100).unwrap();
    let history = [
        History {
            role: Role::User,
            text: "new",
        },
        History {
            role: Role::Assistant,
            text: "reply",
        },
    ];
    assert_eq!(
        first
            .send(
                turn,
                &lib,
                &discovery,
                &roots,
                &[],
                &history,
                &profile,
                &negotiated,
                &p,
                grant,
                2,
                || true,
                std::future::pending(),
                |_| Ok(())
            )
            .await,
        Err(TransportError::Skill(Error::Stale))
    );
    let turn = make(3);
    let p = policy(&turn);
    let grant = p.approve(turn.request(), 1, 100).unwrap();
    std::fs::write(root.join("AGENTS.md"), "new").unwrap();
    assert_eq!(
        first
            .send(
                turn,
                &lib,
                &discovery,
                &roots,
                &[],
                &[],
                &profile,
                &negotiated,
                &p,
                grant,
                2,
                || true,
                std::future::pending(),
                |_| Ok(())
            )
            .await,
        Err(TransportError::Skill(Error::Stale))
    );
}
#[tokio::test]
async fn invalid_budget_history_and_untrusted_runtime_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "main.rs", &roots).unwrap();
    let lib = fixture();
    let (binding, _, _) = provider();
    assert!(
        LocalRuntime::new(
            binding.clone(),
            80,
            "local".into(),
            "a".repeat(64),
            [1; 32],
            [2; 32],
            Duration::from_secs(1)
        )
        .is_err()
    );
    let runtime = runtime(binding, 17981, 1);
    let run = RunId::parse("run").unwrap();
    assert!(matches!(
        runtime.prepare(
            &lib,
            &chat,
            &discovery,
            &roots,
            &[],
            &[],
            "task",
            &run,
            1,
            budget(),
            4096,
            |_| Ok(99999)
        ),
        Err(Error::Limit)
    ));
    let history = [History {
        role: Role::Assistant,
        text: "unpaired",
    }];
    assert!(matches!(
        runtime.prepare(
            &lib,
            &chat,
            &discovery,
            &roots,
            &[],
            &history,
            "task",
            &run,
            1,
            budget(),
            4096,
            |_| Ok(10)
        ),
        Err(Error::Invalid)
    ));
}
#[tokio::test]
async fn cancellation_before_dispatch_never_connects() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "main.rs", &roots).unwrap();
    let lib = fixture();
    let (binding, profile, negotiated) = provider();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let runtime = runtime(binding, listener.local_addr().unwrap().port(), 1);
    let turn = runtime
        .prepare(
            &lib,
            &chat,
            &discovery,
            &roots,
            &[],
            &[],
            "task",
            &RunId::parse("run").unwrap(),
            1,
            budget(),
            4096,
            |_| Ok(100),
        )
        .unwrap();
    let p = policy(&turn);
    let grant = p.approve(turn.request(), 1, 100).unwrap();
    assert_eq!(
        runtime
            .send(
                turn,
                &lib,
                &discovery,
                &roots,
                &[],
                &[],
                &profile,
                &negotiated,
                &p,
                grant,
                2,
                || true,
                std::future::ready(()),
                |_| Ok(())
            )
            .await,
        Err(TransportError::Cancelled)
    );
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}
#[tokio::test]
async fn incomplete_stream_is_not_a_completed_turn() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let roots = Roots {
        global: None,
        workspace: None,
        project: &root,
    };
    let chat = scope(true);
    let discovery = discover(&chat, "main.rs", &roots).unwrap();
    let lib = fixture();
    let (binding, profile, negotiated) = provider();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let runtime = runtime(binding, listener.local_addr().unwrap().port(), 1);
    let turn = runtime
        .prepare(
            &lib,
            &chat,
            &discovery,
            &roots,
            &[],
            &[],
            "task",
            &RunId::parse("run").unwrap(),
            1,
            budget(),
            4096,
            |_| Ok(100),
        )
        .unwrap();
    let p = policy(&turn);
    let grant = p.approve(turn.request(), 1, 100).unwrap();
    let server = fixture_server(
        listener,
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n",
    );
    assert_eq!(
        runtime
            .send(
                turn,
                &lib,
                &discovery,
                &roots,
                &[],
                &[],
                &profile,
                &negotiated,
                &p,
                grant,
                2,
                || true,
                std::future::pending(),
                |_| Ok(())
            )
            .await,
        Err(TransportError::Protocol)
    );
    server.join().unwrap();
}
