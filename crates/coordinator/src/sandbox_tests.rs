//! Sandboxes through the hub: who may open, use and close them, and what
//! the host's agent hears.

use protocol::{
    CoordinatorMessage, HostId, OpenSandbox, Sandbox, SandboxId, SandboxOp, SandboxReply, UserLogin,
};
use tokio::sync::mpsc::{Receiver, channel};
use uuid::Uuid;

use crate::{
    files::Files,
    hub::{Hub, SandboxCallError},
    registry::{
        AGENT_QUEUE, ConnId, Hello,
        tests::{alice, bob, host_id},
    },
    sandboxes::{
        SandboxError,
        tests::{docker_host, telemetry},
    },
    store::Store,
};

fn carol() -> UserLogin {
    UserLogin("carol@github".into())
}

async fn hub(url: &str) -> Hub {
    Hub::start(
        Store::open(url).await.unwrap(),
        Files::new(std::env::temp_dir()),
    )
    .await
    .unwrap()
}

/// An agent for bob's 32 GiB Docker host, after its welcome and first sample.
async fn agent(hub: &Hub, id: HostId) -> (ConnId, Receiver<CoordinatorMessage>) {
    let conn = hub.new_conn();
    let (tx, mut rx) = channel(AGENT_QUEUE);
    let hello = Hello {
        owner: bob(),
        host_id: id,
        spec: docker_host("box"),
        paused: false,
        peer_ip: std::net::Ipv4Addr::LOCALHOST.into(),
    };
    hub.hello(conn, hello, tx).await.unwrap();
    assert!(matches!(
        rx.recv().await,
        Some(CoordinatorMessage::Welcome { .. })
    ));
    hub.telemetry(conn, telemetry(1 << 30, 0)).await;
    (conn, rx)
}

/// Answers the next sandbox request the agent gets, returning its op.
async fn answer(
    hub: &Hub,
    conn: ConnId,
    rx: &mut Receiver<CoordinatorMessage>,
    reply: SandboxReply,
) -> (SandboxId, SandboxOp) {
    match rx.recv().await {
        Some(CoordinatorMessage::SandboxRequest {
            request_id,
            sandbox_id,
            op,
        }) => {
            hub.sandbox_result(conn, request_id, Ok(reply)).await;
            (sandbox_id, op)
        }
        other => panic!("expected a sandbox request, got {other:?}"),
    }
}

/// `caller` opens a sandbox on `host`, with a body that also claims an owner.
async fn open(
    hub: &Hub,
    conn: ConnId,
    rx: &mut Receiver<CoordinatorMessage>,
    caller: UserLogin,
    host: HostId,
) -> Sandbox {
    let request: OpenSandbox = serde_json::from_value(serde_json::json!({
        "host": host,
        "name": "work",
        "owner": "bob@github",
    }))
    .unwrap();
    let opening = tokio::spawn({
        let hub = hub.clone();
        async move { hub.open_sandbox(caller, request).await }
    });
    let (_, op) = answer(hub, conn, rx, SandboxReply::Created).await;
    assert!(matches!(op, SandboxOp::Create { .. }));
    opening.await.unwrap().unwrap()
}

fn exec() -> SandboxOp {
    SandboxOp::Exec {
        command: "id".into(),
        workdir: None,
        timeout_secs: None,
        background: false,
    }
}

#[tokio::test]
async fn the_creator_is_the_caller_and_only_they_and_the_host_owner_can_use_it() {
    let hub = hub("sqlite::memory:").await;
    let (conn, mut rx) = agent(&hub, host_id(1)).await;
    let sandbox = open(&hub, conn, &mut rx, alice(), host_id(1)).await;
    assert_eq!(sandbox.owner, alice(), "the body cannot name the creator");

    let refused = hub.sandbox_op(carol(), sandbox.id, exec()).await;
    assert!(matches!(
        refused,
        Err(SandboxCallError::Rejected(SandboxError::Forbidden))
    ));
    let refused = hub.close_sandbox(Some(carol()), sandbox.id).await;
    assert!(matches!(
        refused,
        Err(SandboxCallError::Rejected(SandboxError::Forbidden))
    ));
    assert!(rx.try_recv().is_err(), "nothing reached the agent");
    assert!(hub.sandboxes(carol()).await.sandboxes.is_empty());

    for caller in [alice(), bob()] {
        let working = tokio::spawn({
            let hub = hub.clone();
            async move { hub.sandbox_op(caller, sandbox.id, exec()).await }
        });
        let (id, op) = answer(
            &hub,
            conn,
            &mut rx,
            SandboxReply::Started { job_id: "j".into() },
        )
        .await;
        assert_eq!((id, op), (sandbox.id, exec()));
        assert!(working.await.unwrap().is_ok());
    }

    let listed = hub.sandboxes(bob()).await.sandboxes;
    assert_eq!(
        listed.len(),
        1,
        "the host's owner sees sandboxes on their host"
    );
    let closing = tokio::spawn({
        let hub = hub.clone();
        async move { hub.close_sandbox(Some(bob()), sandbox.id).await }
    });
    let (_, op) = answer(&hub, conn, &mut rx, SandboxReply::Removed).await;
    assert_eq!(op, SandboxOp::Remove);
    assert!(closing.await.unwrap().unwrap(), "removed now");
    assert!(hub.sandboxes(alice()).await.sandboxes.is_empty());
}

#[tokio::test]
async fn a_sandbox_that_fails_to_start_is_forgotten() {
    let hub = hub("sqlite::memory:").await;
    let (conn, mut rx) = agent(&hub, host_id(1)).await;
    let request = OpenSandbox {
        host: host_id(1),
        name: None,
        image: Some("no-such-image".into()),
        use_gpu: false,
        memory_gb: None,
        cpus: None,
    };
    let opening = tokio::spawn({
        let hub = hub.clone();
        async move { hub.open_sandbox(alice(), request).await }
    });
    let Some(CoordinatorMessage::SandboxRequest { request_id, .. }) = rx.recv().await else {
        panic!("expected create");
    };
    hub.sandbox_result(conn, request_id, Err("pull access denied".into()))
        .await;
    // The failed sandbox is closed again; its agent hears the remove.
    answer(&hub, conn, &mut rx, SandboxReply::Removed).await;
    assert!(opening.await.unwrap().is_err());
    assert!(hub.sandboxes(alice()).await.sandboxes.is_empty());
}

#[tokio::test]
async fn a_sandbox_closed_while_its_host_is_offline_is_removed_on_return() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("db.sqlite").display());
    let hub = hub(&url).await;
    let (conn, mut rx) = agent(&hub, host_id(1)).await;
    let kept = open(&hub, conn, &mut rx, alice(), host_id(1)).await;
    let closed = open(&hub, conn, &mut rx, alice(), host_id(1)).await;
    hub.disconnected(conn).await;
    assert!(!hub.close_sandbox(Some(alice()), closed.id).await.unwrap());

    assert!(hub.shutdown().await);
    let hub = self::hub(&url).await;
    let (_, mut rx) = agent(&hub, host_id(1)).await;
    match rx.recv().await {
        Some(CoordinatorMessage::SetSandboxes { ids }) => assert_eq!(ids, vec![kept.id]),
        other => panic!("expected SetSandboxes, got {other:?}"),
    }
}

#[tokio::test]
async fn only_the_host_owner_turns_sandboxes_off_and_that_refuses_new_work() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("db.sqlite").display());
    let hub = hub(&url).await;
    let (conn, mut rx) = agent(&hub, host_id(1)).await;
    let sandbox = open(&hub, conn, &mut rx, alice(), host_id(1)).await;

    assert!(matches!(
        hub.set_sandboxes_enabled(alice(), host_id(1), false).await,
        Err(SandboxError::Forbidden)
    ));
    hub.set_sandboxes_enabled(bob(), host_id(1), false)
        .await
        .unwrap();
    assert!(matches!(
        hub.sandbox_op(alice(), sandbox.id, exec()).await,
        Err(SandboxCallError::Rejected(SandboxError::Unavailable(_)))
    ));
    let request = OpenSandbox {
        host: host_id(1),
        name: None,
        image: None,
        use_gpu: false,
        memory_gb: None,
        cpus: None,
    };
    assert!(matches!(
        hub.open_sandbox(alice(), request).await,
        Err(SandboxCallError::Rejected(SandboxError::Unavailable(_)))
    ));

    assert!(hub.shutdown().await);
    let hub = self::hub(&url).await;
    let list = hub.sandboxes(bob()).await;
    assert_eq!(list.disabled_hosts, vec![host_id(1)]);
    assert_eq!(list.sandboxes.len(), 1);
    assert!(matches!(
        hub.sandbox_op(alice(), SandboxId(Uuid::nil()), exec())
            .await,
        Err(SandboxCallError::Rejected(SandboxError::NotFound))
    ));
}
