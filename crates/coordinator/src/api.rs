//! HTTP and WebSocket routes under `/api`.

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{
        ConnectInfo, FromRef, Path, Query, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, Utf8Bytes, WebSocket},
    },
    http::{
        HeaderMap, StatusCode,
        header::{CONTENT_TYPE, HOST, ORIGIN},
    },
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use protocol::{
    AgentMessage, BrowserEvent, CoordinatorInfo, CreateJob, CreateService, Engine, EngineInstall,
    HostId, InputFile, Job, JobDetail, JobId, MAX_MESSAGE_BYTES, Me, Member, OpenSandbox, Sandbox,
    SandboxId, SandboxList, SandboxOp, SandboxReply, Service, ServiceId, TaskId, TelemetryRollup,
};
use serde::Deserialize;
use tokio::sync::{broadcast::error::RecvError, mpsc};
use tracing::{error, info, warn};

use crate::{
    files::{Files, file_response, get_blob, missing_blobs, put_blob},
    hub::{AgentRequestError, CancelResult, Hub, SandboxCallError, now_ms},
    jobs::{JOB_HISTORY_MS, RenderJob, TaskUpdate},
    registry::{AGENT_QUEUE, EngineChange, Hello, HelloError, HostRequestError},
    rollup::{MINUTE_MS, minute_of},
    sandboxes::SandboxError,
    services::{ServiceAction, ServiceChange, ServiceError},
};

const MAX_HISTORY_MINUTES: i64 = 10_080;

/// Browser origins besides the coordinator's own that may open `/api/events`,
/// such as the Vite dev server.
#[derive(Clone, Default)]
pub struct AllowedOrigins(pub Arc<[String]>);

#[derive(Clone, FromRef)]
struct ApiState {
    hub: Hub,
    origins: AllowedOrigins,
    files: Files,
    tailnet: Arc<CoordinatorInfo>,
}

pub fn routes(hub: Hub, origins: AllowedOrigins, files: Files, tailnet: CoordinatorInfo) -> Router {
    Router::new()
        .route("/coordinator", get(coordinator))
        .route("/me", get(me))
        .route("/members", get(members))
        .route("/hosts", get(hosts))
        .route("/hosts/{id}/history", get(history))
        .route("/hosts/{id}/pause", post(pause))
        .route("/hosts/{id}/sandboxes", put(set_sandboxes_enabled))
        .route(
            "/hosts/{id}/engines",
            post(add_engine).delete(remove_engine),
        )
        .route("/blobs/missing", post(missing_blobs))
        .route("/blobs/{hash}", get(get_blob))
        .route("/blobs/{hash}", put(put_blob))
        .route("/jobs", get(jobs).post(create_job))
        .route("/jobs/{id}", get(job_detail))
        .route("/jobs/{id}/cancel", post(cancel_job))
        .route("/jobs/{id}/outputs.zip", get(job_outputs))
        .route("/tasks/{id}/log", get(task_log))
        .route("/services", get(services).post(create_service))
        .route(
            "/services/{id}",
            get(service).put(redeploy_service).delete(delete_service),
        )
        .route("/services/{id}/logs", get(service_logs))
        .route("/services/{id}/{action}", post(service_action))
        .route("/sandboxes", get(sandboxes).post(open_sandbox))
        .route("/sandboxes/{id}", axum::routing::delete(close_sandbox))
        .route("/sandboxes/{id}/op", post(sandbox_op))
        .route("/agent", get(agent_socket))
        .route("/events", get(browser_socket))
        .with_state(ApiState {
            hub,
            origins,
            files,
            tailnet: Arc::new(tailnet),
        })
}

async fn coordinator(State(tailnet): State<Arc<CoordinatorInfo>>) -> Json<CoordinatorInfo> {
    Json(CoordinatorInfo::clone(&tailnet))
}

async fn me(Extension(me): Extension<Me>) -> Json<Me> {
    Json(me)
}

async fn members(State(hub): State<Hub>) -> Result<Json<Vec<Member>>, Response> {
    Ok(Json(hub.store.members().await.map_err(internal)?))
}

async fn hosts(State(hub): State<Hub>) -> impl IntoResponse {
    Json(hub.hosts().await)
}

#[derive(Deserialize)]
struct HistoryQuery {
    minutes: Option<i64>,
}

async fn history(
    State(hub): State<Hub>,
    Path(id): Path<HostId>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<TelemetryRollup>>, Response> {
    let minutes = q.minutes.unwrap_or(60).clamp(1, MAX_HISTORY_MINUTES);
    let internal =
        |e: anyhow::Error| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response();
    if !hub.store.host_exists(id).await.map_err(internal)? {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    let since = minute_of(now_ms()) - minutes * MINUTE_MS;
    Ok(Json(hub.store.history(id, since).await.map_err(internal)?))
}

#[derive(Deserialize)]
struct PauseBody {
    paused: bool,
}

async fn pause(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(id): Path<HostId>,
    Json(body): Json<PauseBody>,
) -> StatusCode {
    match hub.pause(id, me.login, body.paused).await {
        Ok(()) => StatusCode::ACCEPTED,
        Err(HostRequestError::UnknownHost) => StatusCode::NOT_FOUND,
        Err(HostRequestError::NotOwner) => StatusCode::FORBIDDEN,
        Err(HostRequestError::Offline) => StatusCode::CONFLICT,
        Err(HostRequestError::AgentBusy) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[derive(Deserialize)]
struct AddEngineBody {
    engine: Engine,
    path: String,
    version: Option<String>,
}

#[derive(Deserialize)]
struct EnginePath {
    path: String,
}

/// 200 with the install the agent checked, or an error whose body says why.
async fn add_engine(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(id): Path<HostId>,
    Json(body): Json<AddEngineBody>,
) -> Result<Json<EngineInstall>, Response> {
    let change = EngineChange::Add {
        engine: body.engine,
        path: body.path,
        version: body.version,
    };
    hub.change_engines(id, me.login, change)
        .await
        .map(Json)
        .map_err(engine_error)
}

/// 204 once the agent forgot an engine its owner added, given as `?path=`.
async fn remove_engine(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(id): Path<HostId>,
    Query(query): Query<EnginePath>,
) -> Result<StatusCode, Response> {
    let change = EngineChange::Remove { path: query.path };
    hub.change_engines(id, me.login, change)
        .await
        .map(|_| StatusCode::NO_CONTENT)
        .map_err(engine_error)
}

fn engine_error(error: AgentRequestError) -> Response {
    let (status, message) = match error {
        AgentRequestError::Host(HostRequestError::UnknownHost) => {
            (StatusCode::NOT_FOUND, "This host no longer exists.".into())
        }
        AgentRequestError::Host(HostRequestError::NotOwner) => (
            StatusCode::FORBIDDEN,
            "Only the host's owner can change its engines.".into(),
        ),
        AgentRequestError::Host(HostRequestError::Offline) => {
            (StatusCode::CONFLICT, "The host is offline.".into())
        }
        AgentRequestError::Host(HostRequestError::AgentBusy) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "The host's agent isn't responding. Try again in a few seconds.".into(),
        ),
        AgentRequestError::Refused(reason) => (StatusCode::BAD_REQUEST, reason),
        AgentRequestError::WentOffline => (
            StatusCode::CONFLICT,
            "The host went offline before it answered.".into(),
        ),
        AgentRequestError::NoAnswer => (
            StatusCode::GATEWAY_TIMEOUT,
            "The host's agent didn't answer. Update the agent on that machine to manage engines from the dashboard."
                .into(),
        ),
    };
    (status, message).into_response()
}

fn internal(error: anyhow::Error) -> Response {
    error!("render job request: {error:#}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

async fn create_job(
    State(hub): State<Hub>,
    State(files): State<Files>,
    Extension(me): Extension<Me>,
    Json(request): Json<CreateJob>,
) -> Result<(StatusCode, Json<Job>), Response> {
    let bad_request = |reason| (StatusCode::BAD_REQUEST, reason).into_response();
    let entry = RenderJob::new(request, me.login, now_ms()).map_err(bad_request)?;
    missing_input(&files, &entry.inputs).await?;
    let job = hub.create_job(entry).await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(job)))
}

async fn jobs(State(hub): State<Hub>) -> Result<Json<Vec<Job>>, Response> {
    Ok(Json(
        hub.store
            .jobs(now_ms() - JOB_HISTORY_MS)
            .await
            .map_err(internal)?,
    ))
}

async fn job_detail(
    State(hub): State<Hub>,
    Path(id): Path<JobId>,
) -> Result<Json<JobDetail>, Response> {
    hub.store
        .job_detail(id)
        .await
        .map_err(internal)?
        .map(Json)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())
}

async fn cancel_job(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(id): Path<JobId>,
) -> Result<StatusCode, Response> {
    Ok(
        match hub.cancel_job(id, me.login).await.map_err(internal)? {
            CancelResult::Cancelled => StatusCode::ACCEPTED,
            CancelResult::UnknownJob => StatusCode::NOT_FOUND,
            CancelResult::NotSubmitter => StatusCode::FORBIDDEN,
            CancelResult::Ended => StatusCode::CONFLICT,
        },
    )
}

async fn job_outputs(
    State(hub): State<Hub>,
    State(files): State<Files>,
    Path(id): Path<JobId>,
) -> Result<Response, Response> {
    let outputs = hub
        .store
        .outputs(id)
        .await
        .map_err(internal)?
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    let file = files
        .archive(outputs)
        .await
        .map_err(IntoResponse::into_response)?;
    file_response(file, "application/zip", Some("outputs.zip"))
        .await
        .map_err(IntoResponse::into_response)
}

async fn task_log(
    State(hub): State<Hub>,
    State(files): State<Files>,
    Path(id): Path<TaskId>,
) -> Result<Response, Response> {
    if !hub.store.task_exists(id).await.map_err(internal)? {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    const MIME: &str = "text/plain; charset=utf-8";
    match tokio::fs::File::open(files.log_path(id)).await {
        Ok(file) => file_response(file, MIME, None)
            .await
            .map_err(IntoResponse::into_response),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(([(CONTENT_TYPE, MIME)], "").into_response())
        }
        Err(error) => Err(internal(error.into())),
    }
}

async fn missing_input(files: &Files, inputs: &[InputFile]) -> Result<(), Response> {
    for input in inputs {
        if !files
            .has_blob(&input.hash)
            .await
            .map_err(IntoResponse::into_response)?
        {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("missing input blob {}", input.hash.0),
            )
                .into_response());
        }
    }
    Ok(())
}

fn service_error(error: ServiceError) -> Response {
    match error {
        ServiceError::NotFound => StatusCode::NOT_FOUND.into_response(),
        ServiceError::Forbidden => (
            StatusCode::FORBIDDEN,
            "Only the service's creator or its host's owner can change it.",
        )
            .into_response(),
        ServiceError::Invalid(reason) => (StatusCode::BAD_REQUEST, reason).into_response(),
        ServiceError::Internal(error) => internal(error),
    }
}

async fn change_service(
    hub: &Hub,
    me: Me,
    change: ServiceChange,
) -> Result<Option<Service>, Response> {
    hub.change_service(me.login, change)
        .await
        .map_err(service_error)
}

async fn services(State(hub): State<Hub>) -> Json<Vec<Service>> {
    Json(hub.services().await)
}

async fn service(
    State(hub): State<Hub>,
    Path(id): Path<ServiceId>,
) -> Result<Json<Service>, Response> {
    hub.services()
        .await
        .into_iter()
        .find(|s| s.id == id)
        .map(Json)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())
}

async fn create_service(
    State(hub): State<Hub>,
    State(files): State<Files>,
    Extension(me): Extension<Me>,
    Json(request): Json<CreateService>,
) -> Result<(StatusCode, Json<Service>), Response> {
    missing_input(&files, &request.spec.inputs).await?;
    let service = change_service(&hub, me, ServiceChange::Create(request)).await?;
    Ok((StatusCode::CREATED, Json(service.expect("created"))))
}

/// Replaces the spec, which recreates the container.
async fn redeploy_service(
    State(hub): State<Hub>,
    State(files): State<Files>,
    Extension(me): Extension<Me>,
    Path(id): Path<ServiceId>,
    Json(request): Json<CreateService>,
) -> Result<Json<Service>, Response> {
    missing_input(&files, &request.spec.inputs).await?;
    let service = change_service(&hub, me, ServiceChange::Redeploy(id, request)).await?;
    Ok(Json(service.expect("redeployed")))
}

async fn service_action(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path((id, action)): Path<(ServiceId, String)>,
) -> Result<Json<Service>, Response> {
    let action = match action.as_str() {
        "start" => ServiceAction::Start,
        "stop" => ServiceAction::Stop,
        "restart" => ServiceAction::Restart,
        _ => return Err(StatusCode::NOT_FOUND.into_response()),
    };
    let service = change_service(&hub, me, ServiceChange::Act(id, action)).await?;
    Ok(Json(service.expect("changed")))
}

async fn delete_service(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(id): Path<ServiceId>,
) -> Result<StatusCode, Response> {
    change_service(&hub, me, ServiceChange::Delete(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LogsQuery {
    tail: Option<u32>,
}

/// The newest lines of the container's output, read from its host on demand.
async fn service_logs(
    State(hub): State<Hub>,
    Path(id): Path<ServiceId>,
    Query(query): Query<LogsQuery>,
) -> Result<Response, Response> {
    let tail = query.tail.unwrap_or(500).clamp(1, 5000);
    match hub.service_logs(id, tail).await {
        Ok(lines) => {
            let mut text = lines.join("\n");
            if !text.is_empty() {
                text.push('\n');
            }
            Ok(([(CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response())
        }
        Err(AgentRequestError::Host(HostRequestError::UnknownHost)) => {
            Err(StatusCode::NOT_FOUND.into_response())
        }
        Err(
            AgentRequestError::Host(HostRequestError::Offline) | AgentRequestError::WentOffline,
        ) => Err((StatusCode::CONFLICT, "The service's host is offline.").into_response()),
        Err(AgentRequestError::Host(_)) => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "The host's agent isn't responding. Try again in a few seconds.",
        )
            .into_response()),
        Err(AgentRequestError::Refused(reason)) => {
            Err((StatusCode::BAD_GATEWAY, reason).into_response())
        }
        Err(AgentRequestError::NoAnswer) => Err((
            StatusCode::GATEWAY_TIMEOUT,
            "The host's agent didn't answer. Update the agent on that machine to run services.",
        )
            .into_response()),
    }
}

fn sandbox_error(error: SandboxCallError) -> Response {
    match error {
        SandboxCallError::Rejected(SandboxError::NotFound) => {
            (StatusCode::NOT_FOUND, "No such sandbox or host.").into_response()
        }
        SandboxCallError::Rejected(SandboxError::Forbidden) => (
            StatusCode::FORBIDDEN,
            "Only the sandbox's creator or its host's owner can use or close it.",
        )
            .into_response(),
        SandboxCallError::Rejected(SandboxError::Invalid(reason)) => {
            (StatusCode::BAD_REQUEST, reason).into_response()
        }
        SandboxCallError::Rejected(SandboxError::Unavailable(reason)) => {
            (StatusCode::CONFLICT, reason).into_response()
        }
        SandboxCallError::Rejected(SandboxError::Internal(error)) => internal(error),
        SandboxCallError::Agent(AgentRequestError::Refused(reason)) => {
            (StatusCode::BAD_GATEWAY, reason).into_response()
        }
        SandboxCallError::Agent(AgentRequestError::WentOffline) => {
            (StatusCode::CONFLICT, "The host went offline.").into_response()
        }
        SandboxCallError::Agent(AgentRequestError::NoAnswer) => (
            StatusCode::GATEWAY_TIMEOUT,
            "The host's agent didn't answer in time. Its agent may predate sandboxes, or the work outlived its timeout.",
        )
            .into_response(),
        SandboxCallError::Agent(AgentRequestError::Host(_)) => {
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

async fn sandboxes(State(hub): State<Hub>, Extension(me): Extension<Me>) -> Json<SandboxList> {
    Json(hub.sandboxes(me.login).await)
}

/// The creator is the authenticated caller; nothing in the body can name another.
async fn open_sandbox(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Json(request): Json<OpenSandbox>,
) -> Result<(StatusCode, Json<Sandbox>), Response> {
    let sandbox = hub
        .open_sandbox(me.login, request)
        .await
        .map_err(sandbox_error)?;
    Ok((StatusCode::CREATED, Json(sandbox)))
}

async fn sandbox_op(
    State(hub): State<Hub>,
    State(files): State<Files>,
    Extension(me): Extension<Me>,
    Path(id): Path<SandboxId>,
    Json(op): Json<SandboxOp>,
) -> Result<Json<SandboxReply>, Response> {
    if let SandboxOp::Upload { blob, .. } = &op
        && !files
            .has_blob(blob)
            .await
            .map_err(IntoResponse::into_response)?
    {
        return Err((StatusCode::BAD_REQUEST, "upload the blob first").into_response());
    }
    hub.sandbox_op(me.login, id, op)
        .await
        .map(Json)
        .map_err(sandbox_error)
}

async fn close_sandbox(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(id): Path<SandboxId>,
) -> Result<Json<serde_json::Value>, Response> {
    let removed = hub
        .close_sandbox(Some(me.login), id)
        .await
        .map_err(sandbox_error)?;
    Ok(Json(
        serde_json::json!({ "closed": true, "removed_now": removed }),
    ))
}

#[derive(Deserialize)]
struct SandboxesEnabledBody {
    enabled: bool,
}

async fn set_sandboxes_enabled(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    Path(host): Path<HostId>,
    Json(body): Json<SandboxesEnabledBody>,
) -> Result<StatusCode, Response> {
    hub.set_sandboxes_enabled(me.login, host, body.enabled)
        .await
        .map_err(|e| sandbox_error(SandboxCallError::Rejected(e)))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Agents are not browsers, so any `Origin` means a page is trying to pose as one.
async fn agent_socket(
    State(hub): State<Hub>,
    Extension(me): Extension<Me>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.contains_key(ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    capped(ws).on_upgrade(move |socket| agent_session(hub, me, peer.ip(), socket))
}

async fn agent_session(hub: Hub, me: Me, peer_ip: IpAddr, mut socket: WebSocket) {
    let hello = match tokio::time::timeout(Duration::from_secs(10), next_agent_message(&mut socket))
        .await
    {
        Ok(Some(AgentMessage::Hello {
            host_id,
            spec,
            paused,
        })) => Hello {
            owner: me.login.clone(),
            host_id,
            spec,
            paused,
            peer_ip,
        },
        _ => return close(socket, "expected hello").await,
    };
    let (host_id, hostname) = (hello.host_id, hello.spec.hostname.clone());
    let conn = hub.new_conn();
    let (tx, mut outbox) = mpsc::channel(AGENT_QUEUE);
    match hub.hello(conn, hello, tx).await {
        Ok(()) => {}
        Err(HelloError::OwnedBy(owner)) => {
            warn!(
                %hostname,
                caller = me.login.0,
                owner = owner.0,
                "rejected hello for a host owned by someone else"
            );
            return close(socket, &format!("host is owned by {}", owner.0)).await;
        }
        Err(HelloError::AlreadyConnected) => {
            warn!(
                %hostname,
                host = %host_id.0,
                caller = me.login.0,
                "rejected hello because host is already connected"
            );
            return close(socket, "host is already connected").await;
        }
        Err(HelloError::NotStored) => {
            return close(socket, "coordinator could not store this host").await;
        }
    }
    info!(%hostname, host = %host_id.0, owner = me.login.0, "agent connected");
    loop {
        tokio::select! {
            out = outbox.recv() => match out {
                Some(msg) => {
                    let text = serde_json::to_string(&msg).expect("serializable");
                    if socket.send(Message::Text(text.into())).await.is_err() { break }
                }
                // The registry dropped this connection: telemetry timed out,
                // or the coordinator is stopping.
                None => { close(socket, "coordinator ended the session").await; break }
            },
            msg = next_agent_message(&mut socket) => match msg {
                Some(AgentMessage::Telemetry { sample }) => hub.telemetry(conn, sample).await,
                Some(AgentMessage::PausedChanged { paused }) => hub.paused_changed(conn, paused).await,
                Some(AgentMessage::EnginesChanged { engines }) => hub.engines_changed(conn, engines).await,
                Some(AgentMessage::EngineChangeResult { request_id, result }) =>
                    hub.engine_result(conn, request_id, result).await,
                Some(AgentMessage::Hello { .. }) => warn!(%hostname, "ignoring a second hello"),
                Some(AgentMessage::TaskStarted { task_id, attempt }) =>
                    hub.task(conn, task_id, attempt, TaskUpdate::Started).await,
                Some(AgentMessage::TaskProgress { task_id, attempt, frames_done, frame_progress }) =>
                    hub.task(conn, task_id, attempt, TaskUpdate::Progress { frames_done, frame_progress }).await,
                Some(AgentMessage::TaskLog { task_id, attempt, lines }) =>
                    hub.task(conn, task_id, attempt, TaskUpdate::Log(lines)).await,
                Some(AgentMessage::TaskEndpoint { task_id, attempt, upstream_url }) =>
                    hub.task(conn, task_id, attempt, TaskUpdate::Endpoint(upstream_url)).await,
                Some(AgentMessage::TaskReclaiming { task_id, attempt, deadline_at }) =>
                    hub.task(conn, task_id, attempt, TaskUpdate::Reclaiming(deadline_at)).await,
                Some(AgentMessage::TaskFinished { task_id, attempt, outcome }) =>
                    hub.task(conn, task_id, attempt, TaskUpdate::Finished(outcome)).await,
                Some(AgentMessage::Updating { sha256 }) => {
                    info!(%hostname, sha256, "agent restarting into a new build");
                    hub.agent_updating(conn, sha256).await
                }
                Some(AgentMessage::ServiceReports { reports }) => hub.service_reports(conn, reports).await,
                Some(AgentMessage::ServiceLogs { request_id, result }) =>
                    hub.service_logs_result(conn, request_id, result).await,
                Some(AgentMessage::SandboxResult { request_id, result }) =>
                    hub.sandbox_result(conn, request_id, result).await,
                Some(AgentMessage::InboxDelivered { request_id, result }) =>
                    hub.inbox_result(conn, request_id, result).await,
                None => break,
            },
        }
    }
    hub.disconnected(conn).await;
    info!(%hostname, "agent disconnected");
}

/// The next parsed message, skipping control and malformed frames. `None` when
/// the socket ends. After a Close frame the next read flushes our Close reply.
async fn next_agent_message(socket: &mut WebSocket) -> Option<AgentMessage> {
    loop {
        if let Message::Text(text) = socket.recv().await?.ok()? {
            match serde_json::from_str(&text) {
                Ok(msg) => return Some(msg),
                Err(e) => warn!("malformed agent message: {e}"),
            }
        }
    }
}

async fn close(mut socket: WebSocket, reason: &str) {
    let bounded = truncate_utf8(reason, 123);
    let frame = CloseFrame {
        code: 1008,
        reason: Utf8Bytes::from(bounded),
    };
    let _ = socket.send(Message::Close(Some(frame))).await;
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

async fn browser_socket(
    State(hub): State<Hub>,
    State(origins): State<AllowedOrigins>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers, &origins.0) {
        return StatusCode::FORBIDDEN.into_response();
    }
    capped(ws).on_upgrade(move |socket| browser_session(hub, socket))
}

/// A larger message closes the socket.
fn capped(ws: WebSocketUpgrade) -> WebSocketUpgrade {
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
}

/// No `Origin` (not a browser), the page this coordinator serves, or an
/// origin passed with `--allow-origin`.
fn origin_allowed(headers: &HeaderMap, allowed: &[String]) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let host = headers.get(HOST).and_then(|h| h.to_str().ok());
    let same_origin = origin
        .split_once("://")
        .zip(host)
        .is_some_and(|((_, authority), host)| authority.eq_ignore_ascii_case(host));
    same_origin || allowed.iter().any(|a| a.eq_ignore_ascii_case(origin))
}

async fn browser_session(hub: Hub, mut socket: WebSocket) {
    let (snapshot, mut events) = hub.subscribe().await;
    if send_event(&mut socket, &snapshot).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            event = events.recv() => {
                let event = match event {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_)) => {
                        let (snapshot, fresh) = hub.subscribe().await;
                        events = fresh;
                        snapshot
                    }
                    Err(RecvError::Closed) => break,
                };
                if send_event(&mut socket, &event).await.is_err() { break }
            }
            msg = socket.recv() => match msg {
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
        }
    }
}

async fn send_event(socket: &mut WebSocket, event: &BrowserEvent) -> Result<(), axum::Error> {
    socket
        .send(Message::Text(
            serde_json::to_string(event).expect("serializable").into(),
        ))
        .await
}

#[cfg(test)]
mod tests {
    use futures_util::{SinkExt, StreamExt};
    use protocol::UserLogin;
    use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest, http};

    use super::*;
    use crate::store::Store;

    /// A coordinator on an ephemeral loopback port where every caller is alice.
    async fn serve(origins: &[&str]) -> String {
        let files = Files::new(std::env::temp_dir());
        let hub = Hub::start(Store::open("sqlite::memory:").await.unwrap(), files.clone())
            .await
            .unwrap();
        let origins = AllowedOrigins(origins.iter().map(|o| o.to_string()).collect());
        let me = Me {
            login: UserLogin("alice@github".into()),
            display_name: "Alice".into(),
            profile_pic_url: None,
        };
        let tailnet = CoordinatorInfo::default();
        let app = Router::new().nest(
            "/api",
            routes(hub, origins, files, tailnet).layer(Extension(me)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap()
        });
        format!("127.0.0.1:{}", addr.port())
    }

    /// The HTTP status of a WebSocket upgrade to `path`, 101 when it succeeds.
    async fn upgrade(addr: &str, path: &str, origin: Option<&str>) -> u16 {
        let mut request = format!("ws://{addr}{path}").into_client_request().unwrap();
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("Origin", http::HeaderValue::from_str(origin).unwrap());
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok((_, response)) => response.status().as_u16(),
            Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
            Err(e) => panic!("upgrade failed: {e}"),
        }
    }

    #[tokio::test]
    async fn a_command_job_without_inputs_can_download_an_empty_archive() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let files = Files::new(root.clone());
        let hub = Hub::start(Store::open("sqlite::memory:").await.unwrap(), files.clone())
            .await
            .unwrap();
        let request = serde_json::from_value(serde_json::json!({
            "name": "command",
            "inputs": [],
            "target_hosts": [],
            "spec": {"engine": "command", "script": "echo hello"},
        }))
        .unwrap();
        let (status, Json(job)) = create_job(
            State(hub.clone()),
            State(files.clone()),
            Extension(Me {
                login: UserLogin("alice".into()),
                display_name: "Alice".into(),
                profile_pic_url: None,
            }),
            Json(request),
        )
        .await
        .unwrap();
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!((job.tasks_total, job.frames_total), (1, 0));
        assert!(!root.exists());

        let response = job_outputs(State(hub.clone()), State(files), Path(job.id))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert!(root.is_dir());
        assert!(
            zip::ZipArchive::new(std::io::Cursor::new(bytes))
                .unwrap()
                .is_empty()
        );
        assert!(hub.shutdown().await);
    }

    #[tokio::test]
    async fn only_the_owner_of_an_online_host_can_change_its_engines() {
        let hub = Hub::start(
            Store::open("sqlite::memory:").await.unwrap(),
            Files::new(std::env::temp_dir()),
        )
        .await
        .unwrap();
        let caller = |login: &str| {
            Extension(Me {
                login: UserLogin(login.into()),
                display_name: login.into(),
                profile_pic_url: None,
            })
        };
        let add = |hub: &Hub, login: &str| {
            add_engine(
                State(hub.clone()),
                caller(login),
                Path(HostId(uuid::Uuid::from_u128(1))),
                Json(AddEngineBody {
                    engine: Engine::Blender,
                    path: "/opt/blender".into(),
                    version: None,
                }),
            )
        };
        let status = |result: Result<Json<EngineInstall>, Response>| match result {
            Ok(_) => StatusCode::OK,
            Err(response) => response.status(),
        };
        assert_eq!(status(add(&hub, "alice").await), StatusCode::NOT_FOUND);

        let conn = hub.new_conn();
        let (agent, _rx) = mpsc::channel(AGENT_QUEUE);
        let hello = Hello {
            owner: UserLogin("alice".into()),
            host_id: HostId(uuid::Uuid::from_u128(1)),
            spec: crate::registry::tests::spec("box"),
            paused: false,
            peer_ip: std::net::Ipv4Addr::LOCALHOST.into(),
        };
        hub.hello(conn, hello, agent).await.unwrap();
        assert_eq!(status(add(&hub, "bob").await), StatusCode::FORBIDDEN);

        hub.disconnected(conn).await;
        assert_eq!(status(add(&hub, "alice").await), StatusCode::CONFLICT);
        let removed = remove_engine(
            State(hub.clone()),
            caller("bob"),
            Path(HostId(uuid::Uuid::from_u128(1))),
            Query(EnginePath {
                path: "/opt/blender".into(),
            }),
        )
        .await;
        assert_eq!(removed.unwrap_err().status(), StatusCode::FORBIDDEN);
        assert!(hub.shutdown().await);
    }

    #[tokio::test]
    async fn browser_socket_accepts_only_its_own_or_allowed_origins() {
        let addr = serve(&["http://localhost:5173"]).await;

        assert_eq!(upgrade(&addr, "/api/events", None).await, 101);
        assert_eq!(
            upgrade(&addr, "/api/events", Some(&format!("http://{addr}"))).await,
            101
        );
        assert_eq!(
            upgrade(&addr, "/api/events", Some("http://localhost:5173")).await,
            101
        );
        assert_eq!(
            upgrade(&addr, "/api/events", Some("http://evil.example")).await,
            403
        );
        assert_eq!(upgrade(&addr, "/api/events", Some("null")).await, 403);
    }

    #[tokio::test]
    async fn agent_socket_refuses_any_browser_origin() {
        let addr = serve(&["http://localhost:5173"]).await;

        assert_eq!(upgrade(&addr, "/api/agent", None).await, 101);
        assert_eq!(
            upgrade(&addr, "/api/agent", Some(&format!("http://{addr}"))).await,
            403
        );
        assert_eq!(
            upgrade(&addr, "/api/agent", Some("http://localhost:5173")).await,
            403
        );
    }

    #[tokio::test]
    async fn a_message_over_the_cap_closes_either_socket() {
        let addr = serve(&[]).await;
        for path in ["/api/agent", "/api/events"] {
            let url = format!("ws://{addr}{path}");
            let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            let oversized = "x".repeat(MAX_MESSAGE_BYTES + 1);
            ws.send(tungstenite::Message::Text(oversized.into()))
                .await
                .unwrap();

            let closed = tokio::time::timeout(Duration::from_secs(2), async {
                while let Some(Ok(msg)) = ws.next().await {
                    if msg.is_close() {
                        break;
                    }
                }
            })
            .await;
            assert!(
                closed.is_ok(),
                "{path} still open after an oversized message"
            );
        }
    }
}
