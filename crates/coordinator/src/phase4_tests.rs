use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use axum::{
    Router,
    extract::{FromRequestParts, Request, WebSocketUpgrade, ws::Message},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use protocol::{
    AgentMessage, BrowserEvent, CoordinatorInfo, CoordinatorMessage, HostId, Job, JobStatus,
    SessionRuntime, Task, TaskId, TaskOutcome, TaskPayload, TaskStatus,
};
use reqwest::Client;
use serde_json::json;
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{broadcast, watch},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message as UpstreamMessage, client::IntoClientRequest},
};
use uuid::Uuid;

use crate::{
    agent_dist::AgentDist,
    api::AllowedOrigins,
    authenticated_routes,
    files::Files,
    hub::Hub,
    identity::Identity,
    registry::tests::{alice, host_id, spec},
    store::Store,
};

async fn serve(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    addr
}

async fn mock_upstream(request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    let target = parts.uri.to_string();
    if parts.headers.contains_key(header::UPGRADE) {
        return WebSocketUpgrade::from_request_parts(&mut parts, &())
            .await
            .unwrap()
            .protocols(["terminal.v1"])
            .on_upgrade(move |mut ws| async move {
                ws.send(Message::Text(target.into())).await.unwrap();
                while let Some(Ok(message)) = ws.recv().await {
                    if matches!(message, Message::Close(_)) || ws.send(message).await.is_err() {
                        break;
                    }
                }
            });
    }

    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::ACCEPTED;
    let headers = response.headers_mut();
    headers.insert("x-target", HeaderValue::from_str(&target).unwrap());
    headers.insert(
        "x-method",
        HeaderValue::from_str(parts.method.as_str()).unwrap(),
    );
    for name in [
        "host",
        "x-forwarded-prefix",
        "x-forwarded-proto",
        "x-test",
        "x-hop",
    ] {
        if let Some(value) = parts.headers.get(name) {
            headers.insert(name, value.clone());
        }
    }
    headers.insert(
        header::CONNECTION,
        HeaderValue::from_static("x-upstream-hop"),
    );
    headers.insert("x-upstream-hop", HeaderValue::from_static("remove me"));
    response
}

async fn task_event(
    events: &mut broadcast::Receiver<BrowserEvent>,
    id: TaskId,
    matches: impl Fn(&Task) -> bool,
) -> Task {
    loop {
        if let BrowserEvent::TaskUpserted { task } = events.recv().await.unwrap()
            && task.id == id
            && matches(&task)
        {
            return task;
        }
    }
}

type Agent = WebSocketStream<TcpStream>;
const AGENT_IP: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));

async fn connect_agent(addr: SocketAddr, host_id: HostId) -> Agent {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind(SocketAddr::new(AGENT_IP, 0)).unwrap();
    let (mut agent, _) = tokio_tungstenite::client_async(
        format!("ws://{addr}/api/agent"),
        socket.connect(addr).await.unwrap(),
    )
    .await
    .unwrap();
    let mut host = spec("docker host");
    host.capabilities.docker = true;
    send_agent(
        &mut agent,
        AgentMessage::Hello {
            host_id,
            spec: host,
            paused: false,
        },
    )
    .await;
    assert!(matches!(
        next_command(&mut agent).await,
        CoordinatorMessage::Welcome { .. }
    ));
    agent
}

async fn next_command(agent: &mut Agent) -> CoordinatorMessage {
    let message = agent.next().await.unwrap().unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

async fn send_agent(agent: &mut Agent, message: AgentMessage) {
    agent
        .send(UpstreamMessage::Text(
            serde_json::to_string(&message).unwrap().into(),
        ))
        .await
        .unwrap();
}

async fn submit(client: &Client, addr: SocketAddr, spec: serde_json::Value) -> Job {
    let response = client
        .post(format!("http://{addr}/api/jobs"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(json!({"name": "test", "spec": spec, "inputs": [], "target_hosts": []}).to_string())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

async fn exercise_session(runtime: SessionRuntime, disconnect: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let files = Files::new(tmp.path().into());
    let store = Store::open("sqlite::memory:").await.unwrap();
    let hub = Hub::start(store.clone(), files.clone()).await.unwrap();
    let client = Client::builder().no_proxy().build().unwrap();
    let upstream = serve(Router::new().fallback(mock_upstream)).await;
    let app = |caller| {
        authenticated_routes(
            hub.clone(),
            crate::api::routes(
                hub.clone(),
                AllowedOrigins::default(),
                files.clone(),
                CoordinatorInfo::default(),
            ),
            CoordinatorInfo::default(),
            Identity::new(caller, store.clone()),
            AgentDist::new(tmp.path().join("agent-dist")),
            0,
        )
        .unwrap()
    };
    let addr = serve(app(Some(alice()))).await;
    let unauthenticated = serve(app(None)).await;
    let (_, mut events) = hub.subscribe().await;
    let job = submit(&client, addr, json!({
        "engine": "session", "runtime": runtime, "image": "notebook", "port": 8888, "use_gpu": false
    })).await;
    let task = store
        .job_detail(job.id)
        .await
        .unwrap()
        .unwrap()
        .tasks
        .remove(0);
    let id = task.id;
    let prefix = format!("/sessions/{}", id.0);
    let session = format!("http://{addr}{prefix}");
    let status = |url| async { client.get(url).send().await.unwrap().status() };
    assert_eq!(
        status(format!("http://{unauthenticated}{prefix}")).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(format!("http://{addr}/sessions/{}", Uuid::new_v4())).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(format!("{session}/")).await,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let mut agent = connect_agent(addr, host_id(1)).await;
    let CoordinatorMessage::AssignTask { assignment } = next_command(&mut agent).await else {
        panic!("expected assignment");
    };
    assert_eq!(assignment.task_id, id);
    let attempt = assignment.attempt;
    let upstream_url = format!("http://{upstream}");
    send_agent(
        &mut agent,
        AgentMessage::TaskEndpoint {
            task_id: id,
            attempt: attempt + 1,
            upstream_url: upstream_url.clone(),
        },
    )
    .await;
    send_agent(
        &mut agent,
        AgentMessage::TaskStarted {
            task_id: id,
            attempt,
        },
    )
    .await;
    let started = task_event(&mut events, id, |task| task.status == TaskStatus::Running).await;
    assert_eq!(started.endpoint_url, None);

    send_agent(
        &mut agent,
        AgentMessage::TaskEndpoint {
            task_id: id,
            attempt,
            upstream_url,
        },
    )
    .await;
    let ready = task_event(&mut events, id, |task| task.endpoint_url.is_some()).await;
    let TaskPayload::Session { auth_token, .. } = assignment.payload else {
        panic!("expected session assignment");
    };
    let expected_link = if runtime == SessionRuntime::Jupyter {
        format!("{prefix}/?token={auth_token}")
    } else {
        format!("{prefix}/")
    };
    assert_eq!(ready.endpoint_url.as_deref(), Some(expected_link.as_str()));
    let swarm_status = if runtime == SessionRuntime::Jupyter {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::ACCEPTED
    };
    assert_eq!(
        status(format!("http://{addr}/swarms/{}/", ready.job_id.0)).await,
        swarm_status
    );

    let streamed =
        futures_util::stream::iter(["first chunk", "second chunk"].map(Ok::<_, std::io::Error>));
    let suffix = "/nested/part%2Fname?keep=a%2Fb&keep=c";
    let response = client
        .patch(format!("{session}{suffix}"))
        .header(header::CONNECTION, "x-hop")
        .header("x-hop", "remove me")
        .header("x-test", "keep me")
        .header("x-forwarded-proto", "https")
        .body(reqwest::Body::wrap_stream(streamed))
        .send()
        .await
        .unwrap();
    let expected_target = if runtime == SessionRuntime::Jupyter {
        format!("{prefix}{suffix}")
    } else {
        suffix.to_owned()
    };
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(response.headers()["x-target"], expected_target);
    assert_eq!(response.headers()["x-method"], "PATCH");
    assert_eq!(response.headers()["host"], upstream.to_string());
    assert_eq!(response.headers()["x-forwarded-prefix"], prefix);
    assert_eq!(response.headers()["x-forwarded-proto"], "https");
    assert_eq!(response.headers()["x-test"], "keep me");
    assert!(!response.headers().contains_key("x-hop"));
    assert!(!response.headers().contains_key("x-upstream-hop"));
    assert_eq!(response.text().await.unwrap(), "first chunksecond chunk");

    for suffix in ["", "/"] {
        let response = client
            .get(format!("{session}{suffix}"))
            .send()
            .await
            .unwrap();
        let expected = if runtime == SessionRuntime::Jupyter {
            format!("{prefix}{suffix}")
        } else {
            "/".into()
        };
        assert_eq!(response.headers()["x-target"], expected);
    }

    let mut request = format!("ws://{addr}{prefix}/socket?channel=1")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static("other, terminal.v1"),
    );
    let (mut socket, response) = tokio_tungstenite::connect_async(request).await.unwrap();
    assert_eq!(
        response.headers()[header::SEC_WEBSOCKET_PROTOCOL],
        "terminal.v1"
    );
    let expected = if runtime == SessionRuntime::Jupyter {
        format!("{prefix}/socket?channel=1")
    } else {
        "/socket?channel=1".into()
    };
    assert_eq!(
        socket.next().await.unwrap().unwrap().to_text().unwrap(),
        expected
    );
    let text = UpstreamMessage::Text("echo".into());
    socket.send(text.clone()).await.unwrap();
    assert_eq!(socket.next().await.unwrap().unwrap(), text);
    let binary = UpstreamMessage::Binary(vec![0, 255].into());
    socket.send(binary.clone()).await.unwrap();
    assert_eq!(socket.next().await.unwrap().unwrap(), binary);
    socket.close(None).await.unwrap();
    assert!(socket.next().await.unwrap().unwrap().is_close());

    // The proxy remains available during the grace period.
    send_agent(&mut agent, AgentMessage::PausedChanged { paused: true }).await;
    let deadline_at = crate::hub::now_ms() + 60_000;
    send_agent(
        &mut agent,
        AgentMessage::TaskReclaiming {
            task_id: id,
            attempt,
            deadline_at,
        },
    )
    .await;
    let reclaiming = task_event(&mut events, id, |task| task.reclaim_deadline_at.is_some()).await;
    assert_eq!(reclaiming.reclaim_deadline_at, Some(deadline_at));
    assert_eq!(reclaiming.endpoint_url, ready.endpoint_url);
    assert_eq!(
        store.job_detail(job.id).await.unwrap().unwrap().tasks,
        [reclaiming]
    );
    assert_eq!(status(session.clone()).await, StatusCode::ACCEPTED);

    if disconnect {
        agent.close(None).await.unwrap();
    } else {
        send_agent(
            &mut agent,
            AgentMessage::TaskFinished {
                task_id: id,
                attempt,
                outcome: TaskOutcome::Cancelled,
            },
        )
        .await;
    }
    let stopped = task_event(&mut events, id, |task| task.status == TaskStatus::Cancelled).await;
    assert_eq!(stopped.attempt, 1);
    assert_eq!(stopped.endpoint_url, None);
    assert_eq!(stopped.reclaim_deadline_at, None);
    assert_eq!(
        store.job_detail(job.id).await.unwrap().unwrap().tasks,
        [stopped]
    );
    assert_eq!(status(session).await, StatusCode::SERVICE_UNAVAILABLE);

    let other = submit(
        &client,
        addr,
        json!({"engine": "command", "script": "true"}),
    )
    .await;
    let task = store
        .job_detail(other.id)
        .await
        .unwrap()
        .unwrap()
        .tasks
        .remove(0);
    assert_eq!(
        status(format!("http://{addr}/sessions/{}", task.id.0)).await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn jupyter_proxy_preserves_base_path_through_reclaim() {
    timeout(
        Duration::from_secs(5),
        exercise_session(SessionRuntime::Jupyter, false),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn custom_proxy_strips_prefix_and_cleans_up_on_disconnect() {
    timeout(
        Duration::from_secs(5),
        exercise_session(SessionRuntime::Custom, true),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn gang_assignments_and_sibling_cancellation_are_persisted_as_one_change() {
    timeout(Duration::from_secs(5), async {
        let tmp = tempfile::tempdir().unwrap();
        let files = Files::new(tmp.path().into());
        let store = Store::open("sqlite::memory:").await.unwrap();
        let hub = Hub::start(store.clone(), files.clone()).await.unwrap();
        let addr = serve(
            authenticated_routes(
                hub.clone(),
                crate::api::routes(
                    hub,
                    AllowedOrigins::default(),
                    files,
                    CoordinatorInfo::default(),
                ),
                CoordinatorInfo::default(),
                Identity::new(Some(alice()), store.clone()),
                AgentDist::new(tmp.path().join("agent-dist")),
                0,
            )
            .unwrap(),
        )
        .await;
        let client = Client::builder().no_proxy().build().unwrap();
        let mut first = connect_agent(addr, host_id(1)).await;
        let job = submit(
            &client,
            addr,
            json!({
                "engine": "distributed", "image": "trainer", "nodes": 2,
                "use_gpu": false, "whole_host": false
            }),
        )
        .await;
        assert!(
            timeout(Duration::from_millis(50), first.next())
                .await
                .is_err()
        );
        let queued = store.job_detail(job.id).await.unwrap().unwrap();
        assert_eq!(queued.job.status, JobStatus::Queued);
        assert!(
            queued
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Queued && task.attempt == 0)
        );

        let mut second = connect_agent(addr, host_id(2)).await;
        let CoordinatorMessage::AssignTask {
            assignment: rank_zero,
        } = next_command(&mut first).await
        else {
            panic!("expected rank zero");
        };
        let running = store.job_detail(job.id).await.unwrap().unwrap();
        assert_eq!(running.job.status, JobStatus::Running);
        assert!(
            running
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Assigned && task.attempt == 1)
        );
        let CoordinatorMessage::AssignTask {
            assignment: rank_one,
        } = next_command(&mut second).await
        else {
            panic!("expected rank one");
        };
        for (rank, assignment) in [&rank_zero, &rank_one].into_iter().enumerate() {
            assert!(matches!(
                &assignment.payload,
                TaskPayload::Distributed { node_rank, master_addr, .. }
                    if *node_rank == rank as u32 && master_addr == &AGENT_IP.to_string()
            ));
        }
        send_agent(
            &mut first,
            AgentMessage::TaskFinished {
                task_id: rank_zero.task_id,
                attempt: rank_zero.attempt,
                outcome: TaskOutcome::Failed {
                    error: "rank zero exited".into(),
                },
            },
        )
        .await;
        assert_eq!(
            next_command(&mut second).await,
            CoordinatorMessage::CancelTask {
                task_id: rank_one.task_id,
                attempt: rank_one.attempt,
            }
        );
        let failed = store.job_detail(job.id).await.unwrap().unwrap();
        assert_eq!(failed.job.status, JobStatus::Failed);
        assert_eq!(
            failed
                .tasks
                .iter()
                .map(|task| task.status)
                .collect::<Vec<_>>(),
            [TaskStatus::Failed, TaskStatus::Cancelled]
        );
    })
    .await
    .unwrap();
}

/// Answers with its name. `/slow` holds its body open until `release` turns true.
fn replica(name: &'static str, release: watch::Receiver<bool>) -> Router {
    Router::new().fallback(move |request: Request| {
        let mut release = release.clone();
        async move {
            let slow = request.uri().path() == "/slow";
            let body = futures_util::stream::once(async move {
                if slow {
                    release.wait_for(|released| *released).await.unwrap();
                }
                Ok::<_, std::io::Error>(name)
            });
            let mut response = Response::new(axum::body::Body::from_stream(body));
            let headers = response.headers_mut();
            headers.insert("x-target", request.uri().to_string().parse().unwrap());
            if let Some(prefix) = request.headers().get("x-forwarded-prefix") {
                headers.insert("x-forwarded-prefix", prefix.clone());
            }
            response
        }
    })
}

#[tokio::test]
async fn swarm_spreads_requests_to_the_least_loaded_ready_replica() {
    timeout(Duration::from_secs(5), async {
        let tmp = tempfile::tempdir().unwrap();
        let files = Files::new(tmp.path().into());
        let store = Store::open("sqlite::memory:").await.unwrap();
        let hub = Hub::start(store.clone(), files.clone()).await.unwrap();
        let addr = serve(
            authenticated_routes(
                hub.clone(),
                crate::api::routes(
                    hub.clone(),
                    AllowedOrigins::default(),
                    files,
                    CoordinatorInfo::default(),
                ),
                CoordinatorInfo::default(),
                Identity::new(Some(alice()), store.clone()),
                AgentDist::new(tmp.path().join("agent-dist")),
                0,
            )
            .unwrap(),
        )
        .await;
        let client = Client::builder().no_proxy().build().unwrap();
        let (_, mut events) = hub.subscribe().await;
        let job = submit(
            &client,
            addr,
            json!({
                "engine": "session", "runtime": "vllm", "image": "vllm", "port": 8000,
                "use_gpu": false, "replicas": 3
            }),
        )
        .await;
        let swarm = format!("http://{addr}/swarms/{}", job.id.0);
        let status = |url: String| {
            let client = client.clone();
            async move { client.get(url).send().await.unwrap().status() }
        };
        assert_eq!(
            status(format!("{swarm}/")).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        for unknown in [Uuid::new_v4().to_string(), "not-a-job".into()] {
            assert_eq!(
                status(format!("http://{addr}/swarms/{unknown}/")).await,
                StatusCode::NOT_FOUND
            );
        }

        let (release, released) = watch::channel(false);
        let mut agents = Vec::new();
        for (host, name) in ["a", "b", "c"].into_iter().enumerate() {
            let mut agent = connect_agent(addr, host_id(host as u128 + 1)).await;
            let CoordinatorMessage::AssignTask { assignment } = next_command(&mut agent).await
            else {
                panic!("expected a replica assignment");
            };
            let upstream = serve(replica(name, released.clone())).await;
            let (task_id, attempt) = (assignment.task_id, assignment.attempt);
            send_agent(&mut agent, AgentMessage::TaskStarted { task_id, attempt }).await;
            send_agent(
                &mut agent,
                AgentMessage::TaskEndpoint {
                    task_id,
                    attempt,
                    upstream_url: format!("http://{upstream}"),
                },
            )
            .await;
            task_event(&mut events, task_id, |task| task.endpoint_url.is_some()).await;
            agents.push(agent);
        }

        // Two held requests load two replicas, so every later request goes to the idle third.
        let first = client.get(format!("{swarm}/slow")).send().await.unwrap();
        let second = client.get(format!("{swarm}/slow")).send().await.unwrap();
        let mut idle = BTreeSet::new();
        for _ in 0..3 {
            let response = client
                .get(format!("{swarm}/v1/models?limit=1"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.headers()["x-target"], "/v1/models?limit=1");
            assert_eq!(
                response.headers()["x-forwarded-prefix"],
                format!("/swarms/{}", job.id.0)
            );
            idle.insert(response.text().await.unwrap());
        }
        assert_eq!(idle.len(), 1);
        release.send(true).unwrap();
        let mut served = vec![
            first.text().await.unwrap(),
            second.text().await.unwrap(),
            idle.pop_first().unwrap(),
        ];
        served.sort();
        assert_eq!(served, ["a", "b", "c"]);
    })
    .await
    .unwrap();
}
