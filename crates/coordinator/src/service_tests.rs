//! Services through the hub: stored desired state, what agents hear on
//! hello, and how host status shows in each service.

use protocol::{
    CoordinatorMessage, HostId, ServiceAssignment, ServiceReport, ServiceState, UserLogin,
};
use tokio::sync::mpsc::{Receiver, channel};

use crate::{
    files::Files,
    hub::Hub,
    registry::{
        AGENT_QUEUE, ConnId, Hello,
        tests::{alice, bob, host_id, spec},
    },
    services::{ServiceAction, ServiceChange, ServiceError, tests::request},
    store::Store,
};

struct Coordinator {
    _dir: tempfile::TempDir,
    url: String,
    hub: Hub,
}

impl Coordinator {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("db.sqlite").display());
        let hub = hub(&url, &dir).await;
        Coordinator {
            _dir: dir,
            url,
            hub,
        }
    }

    /// Stops this hub and starts another on the same database.
    async fn restart(&mut self) {
        assert!(self.hub.shutdown().await);
        self.hub = hub(&self.url, &self._dir).await;
    }
}

async fn hub(url: &str, dir: &tempfile::TempDir) -> Hub {
    Hub::start(
        Store::open(url).await.unwrap(),
        Files::new(dir.path().join("data")),
    )
    .await
    .unwrap()
}

/// An agent for a host with Docker and no GPU, after its welcome.
async fn agent(
    hub: &Hub,
    owner: UserLogin,
    id: HostId,
    paused: bool,
) -> (ConnId, Receiver<CoordinatorMessage>) {
    let conn = hub.new_conn();
    let (tx, mut rx) = channel(AGENT_QUEUE);
    let mut spec = spec("laptop");
    spec.capabilities.docker = true;
    let hello = Hello {
        owner,
        host_id: id,
        spec,
        paused,
        peer_ip: std::net::Ipv4Addr::LOCALHOST.into(),
    };
    hub.hello(conn, hello, tx).await.unwrap();
    assert!(matches!(
        rx.recv().await,
        Some(CoordinatorMessage::Welcome { .. })
    ));
    (conn, rx)
}

async fn set_services(rx: &mut Receiver<CoordinatorMessage>) -> Vec<ServiceAssignment> {
    match rx.recv().await {
        Some(CoordinatorMessage::SetServices { services }) => services,
        other => panic!("expected SetServices, got {other:?}"),
    }
}

#[tokio::test]
async fn services_survive_a_coordinator_restart_and_reach_the_agent_unchanged() {
    let mut c = Coordinator::start().await;
    let (_, mut rx) = agent(&c.hub, alice(), host_id(1), false).await;

    let created = c
        .hub
        .change_service(bob(), ServiceChange::Create(request(host_id(1))))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(created.state, ServiceState::Starting);
    let sent = set_services(&mut rx).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].id, sent[0].revision, sent[0].running),
        (created.id, 1, true)
    );

    // The agent reconnects to a restarted coordinator. It hears the same
    // revision, so it keeps the container it already runs.
    drop(rx);
    c.restart().await;
    let services = c.hub.services().await;
    assert_eq!(services.len(), 1);
    assert_eq!(services[0].state, ServiceState::HostOffline);
    let (conn, mut rx) = agent(&c.hub, alice(), host_id(1), false).await;
    assert_eq!(set_services(&mut rx).await, sent);

    c.hub
        .service_reports(
            conn,
            vec![ServiceReport {
                id: created.id,
                revision: 1,
                state: ServiceState::Running,
                restart_count: 2,
                exit_code: Some(137),
                started_at: Some(1_700_000_000_000),
                error: None,
            }],
        )
        .await;
    let service = c.hub.services().await.remove(0);
    assert_eq!(
        (service.state, service.restart_count, service.exit_code),
        (ServiceState::Running, 2, Some(137))
    );
}

#[tokio::test]
async fn pausing_the_host_shows_its_services_paused_and_resuming_restores_them() {
    let c = Coordinator::start().await;
    let (conn, _rx) = agent(&c.hub, alice(), host_id(1), false).await;
    let created = c
        .hub
        .change_service(alice(), ServiceChange::Create(request(host_id(1))))
        .await
        .unwrap()
        .unwrap();
    let report = ServiceReport {
        id: created.id,
        revision: 1,
        state: ServiceState::Running,
        restart_count: 0,
        exit_code: None,
        started_at: Some(1),
        error: None,
    };
    c.hub.service_reports(conn, vec![report.clone()]).await;

    c.hub.paused_changed(conn, true).await;
    assert_eq!(c.hub.services().await[0].state, ServiceState::HostPaused);
    // The agent stops the container on pause and reports it stopped; that
    // does not change the desired state.
    c.hub
        .service_reports(
            conn,
            vec![ServiceReport {
                state: ServiceState::Stopped,
                ..report.clone()
            }],
        )
        .await;
    c.hub.paused_changed(conn, false).await;
    c.hub.service_reports(conn, vec![report]).await;
    let service = c.hub.services().await.remove(0);
    assert!(service.running);
    assert_eq!(service.state, ServiceState::Running);
}

#[tokio::test]
async fn actions_reach_the_agent_and_only_the_creator_or_host_owner_may_act() {
    let c = Coordinator::start().await;
    let (_, mut rx) = agent(&c.hub, alice(), host_id(1), false).await;
    let id = c
        .hub
        .change_service(bob(), ServiceChange::Create(request(host_id(1))))
        .await
        .unwrap()
        .unwrap()
        .id;
    set_services(&mut rx).await;

    let carol = UserLogin("carol@github".into());
    assert!(matches!(
        c.hub
            .change_service(carol, ServiceChange::Act(id, ServiceAction::Stop))
            .await,
        Err(ServiceError::Forbidden)
    ));

    c.hub
        .change_service(alice(), ServiceChange::Act(id, ServiceAction::Stop))
        .await
        .unwrap();
    let sent = set_services(&mut rx).await;
    assert_eq!((sent[0].running, sent[0].revision), (false, 1));
    assert_eq!(c.hub.services().await[0].state, ServiceState::Stopped);

    c.hub
        .change_service(bob(), ServiceChange::Act(id, ServiceAction::Restart))
        .await
        .unwrap();
    let sent = set_services(&mut rx).await;
    assert_eq!((sent[0].running, sent[0].revision), (true, 2));

    let mut edit = request(host_id(1));
    edit.spec.image = "node:24-alpine".into();
    c.hub
        .change_service(bob(), ServiceChange::Redeploy(id, edit))
        .await
        .unwrap();
    let sent = set_services(&mut rx).await;
    assert_eq!(
        (sent[0].spec.image.as_str(), sent[0].revision),
        ("node:24-alpine", 3)
    );

    c.hub
        .change_service(bob(), ServiceChange::Delete(id))
        .await
        .unwrap();
    assert_eq!(set_services(&mut rx).await, vec![]);
    assert!(c.hub.services().await.is_empty());
}

#[tokio::test]
async fn an_agent_reporting_a_service_deleted_while_it_was_away_hears_the_empty_set() {
    let c = Coordinator::start().await;
    let (conn, mut rx) = agent(&c.hub, alice(), host_id(1), false).await;
    let orphan = protocol::ServiceId(uuid::Uuid::from_u128(77));
    c.hub
        .service_reports(
            conn,
            vec![ServiceReport {
                id: orphan,
                revision: 4,
                state: ServiceState::Running,
                restart_count: 0,
                exit_code: None,
                started_at: None,
                error: None,
            }],
        )
        .await;
    assert_eq!(set_services(&mut rx).await, vec![]);
    assert!(c.hub.services().await.is_empty());
}

#[tokio::test]
async fn a_host_without_docker_or_unknown_to_the_coordinator_is_refused() {
    let c = Coordinator::start().await;
    assert!(matches!(
        c.hub
            .change_service(alice(), ServiceChange::Create(request(host_id(9))))
            .await,
        Err(ServiceError::Invalid(_))
    ));
    let conn = c.hub.new_conn();
    let (tx, _rx) = channel(AGENT_QUEUE);
    let hello = Hello {
        owner: alice(),
        host_id: host_id(2),
        spec: spec("no-docker"),
        paused: false,
        peer_ip: std::net::Ipv4Addr::LOCALHOST.into(),
    };
    c.hub.hello(conn, hello, tx).await.unwrap();
    assert!(matches!(
        c.hub
            .change_service(alice(), ServiceChange::Create(request(host_id(2))))
            .await,
        Err(ServiceError::Invalid(_))
    ));
}
