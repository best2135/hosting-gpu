//! HTTP and WebSocket access to active session containers.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{
        FromRequestParts, Path, Request, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use futures_util::{SinkExt, StreamExt};
use protocol::{JobId, JobSpec, SessionRuntime, TaskId};
use reqwest::{Client, Url};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message as UpstreamMessage, client::IntoClientRequest},
};
use uuid::Uuid;

use crate::{hub::Hub, registry::SessionUpstream};

#[derive(Clone)]
struct Proxy {
    hub: Hub,
    client: Client,
    load: Arc<Mutex<Load>>,
}

/// Requests and websockets each replica is serving, for picking the least loaded.
#[derive(Default)]
struct Load {
    in_flight: HashMap<TaskId, usize>,
    turn: usize,
}

/// One request or websocket counted against a replica until it drops.
struct InFlight {
    load: Arc<Mutex<Load>>,
    id: TaskId,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut load = self.load.lock().unwrap();
        if let Some(count) = load.in_flight.get_mut(&self.id) {
            *count -= 1;
            if *count == 0 {
                load.in_flight.remove(&self.id);
            }
        }
    }
}

impl Proxy {
    /// Counts a request against the replica with the fewest in flight, rotating among ties.
    fn claim<'a>(
        &self,
        replicas: &'a [(TaskId, SessionUpstream)],
    ) -> Option<(InFlight, &'a SessionUpstream)> {
        let mut load = self.load.lock().unwrap();
        load.turn = load.turn.wrapping_add(1);
        let (id, upstream) = (0..replicas.len())
            .map(|offset| &replicas[(load.turn + offset) % replicas.len()])
            .min_by_key(|(id, _)| load.in_flight.get(id).copied().unwrap_or(0))?;
        *load.in_flight.entry(*id).or_default() += 1;
        let claim = InFlight {
            load: self.load.clone(),
            id: *id,
        };
        Some((claim, upstream))
    }
}

pub fn routes(hub: Hub) -> reqwest::Result<Router> {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    Ok(Router::new()
        .route("/sessions/{task_id}", any(session))
        .route("/sessions/{task_id}/{*rest}", any(session))
        .route("/sessions/{task_id}/", any(session))
        .route("/swarms/{job_id}", any(swarm))
        .route("/swarms/{job_id}/{*rest}", any(swarm))
        .route("/swarms/{job_id}/", any(swarm))
        .with_state(Proxy {
            hub,
            client,
            load: Arc::default(),
        }))
}

fn parse_id(params: &HashMap<String, String>, key: &str) -> Result<Uuid, StatusCode> {
    Uuid::parse_str(&params[key]).map_err(|_| StatusCode::NOT_FOUND)
}

fn missing(found: anyhow::Result<bool>) -> StatusCode {
    match found {
        Ok(true) => StatusCode::SERVICE_UNAVAILABLE,
        Ok(false) => StatusCode::NOT_FOUND,
        Err(error) => {
            tracing::error!("looking up session: {error:#}");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

async fn session(
    State(proxy): State<Proxy>,
    Path(params): Path<HashMap<String, String>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let id = TaskId(parse_id(&params, "task_id")?);
    let Some(upstream) = proxy.hub.session_upstream(id).await else {
        return Err(missing(proxy.hub.store.session_task_exists(id).await));
    };
    let replicas = [(id, upstream)];
    let (claim, upstream) = proxy.claim(&replicas).expect("one replica");
    forward(
        &proxy,
        upstream,
        &format!("/sessions/{}", id.0),
        claim,
        request,
    )
    .await
}

async fn swarm(
    State(proxy): State<Proxy>,
    Path(params): Path<HashMap<String, String>>,
    request: Request,
) -> Result<Response, StatusCode> {
    let job = JobId(parse_id(&params, "job_id")?);
    let replicas = proxy.hub.swarm_upstreams(job).await;
    let Some((claim, upstream)) = proxy.claim(&replicas) else {
        let found = proxy.hub.store.job(job).await;
        return Err(missing(found.map(|job| {
            job.is_some_and(|job| {
                matches!(job.spec, JobSpec::Session { runtime, .. } if runtime != SessionRuntime::Jupyter)
            })
        })));
    };
    forward(
        &proxy,
        upstream,
        &format!("/swarms/{}", job.0),
        claim,
        request,
    )
    .await
}

async fn forward(
    proxy: &Proxy,
    upstream: &SessionUpstream,
    prefix: &str,
    claim: InFlight,
    request: Request,
) -> Result<Response, StatusCode> {
    let (mut request, body) = request.into_parts();
    let mut url = upstream.url.clone();
    let path = request.uri.path();
    let forwarded = match upstream.runtime {
        SessionRuntime::Jupyter => path,
        // Drops the `/{sessions|swarms}/{id}` prefix.
        _ => path
            .match_indices('/')
            .nth(2)
            .map_or("/", |(at, _)| &path[at..]),
    };
    url.set_path(forwarded);
    url.set_query(request.uri.query());

    let is_websocket = request
        .headers
        .get(header::UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
        || (request.method == Method::CONNECT
            && request.headers.contains_key(header::SEC_WEBSOCKET_VERSION));
    let mut headers = request.headers.clone();
    remove_hop_headers(&mut headers);
    headers.remove(header::HOST);
    headers.insert("x-forwarded-prefix", HeaderValue::from_str(prefix).unwrap());
    headers.entry("x-forwarded-proto").or_insert_with(|| {
        if request.uri.scheme_str() == Some("https") {
            HeaderValue::from_static("https")
        } else {
            HeaderValue::from_static("http")
        }
    });

    if is_websocket {
        let upgrade = match WebSocketUpgrade::from_request_parts(&mut request, &()).await {
            Ok(upgrade) => upgrade,
            Err(error) => return Ok(error.into_response()),
        };
        return forward_websocket(upgrade, url, headers, claim).await;
    }

    let response = proxy
        .client
        .request(request.method, url)
        .headers(headers)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let status = response.status();
    let mut headers = response.headers().clone();
    remove_hop_headers(&mut headers);
    // The body holds the claim, so the replica stays loaded until it finishes streaming.
    let body = response.bytes_stream().map(move |chunk| {
        let _ = &claim;
        chunk
    });
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

fn remove_hop_headers(headers: &mut HeaderMap) {
    let connection_headers: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b','))
        .filter_map(|name| HeaderName::from_bytes(name.trim_ascii()).ok())
        .collect();
    for name in connection_headers {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

async fn forward_websocket(
    mut upgrade: WebSocketUpgrade,
    mut url: Url,
    mut headers: HeaderMap,
    claim: InFlight,
) -> Result<Response, StatusCode> {
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    // Each hop negotiates its own handshake. The browser and upstream share the subprotocol.
    for name in [
        header::SEC_WEBSOCKET_KEY,
        header::SEC_WEBSOCKET_ACCEPT,
        header::SEC_WEBSOCKET_VERSION,
        header::SEC_WEBSOCKET_EXTENSIONS,
    ] {
        headers.remove(name);
    }
    if headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .count()
        > 1
    {
        let protocols = upgrade
            .requested_protocols()
            .map(HeaderValue::as_bytes)
            .collect::<Vec<_>>()
            .join(&b',');
        headers.insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_bytes(&protocols).map_err(|_| StatusCode::BAD_REQUEST)?,
        );
    }
    request.headers_mut().extend(headers);
    let (upstream, response) = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::connect_async(request),
    )
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
    if let Some(protocol) = response.headers().get(header::SEC_WEBSOCKET_PROTOCOL) {
        upgrade.set_selected_protocol(protocol.clone());
    }
    Ok(upgrade.on_upgrade(move |client| async move {
        bridge(client, upstream).await;
        drop(claim);
    }))
}

async fn bridge(client: WebSocket, upstream: WebSocketStream<MaybeTlsStream<TcpStream>>) {
    let (mut to_client, mut from_client) = client.split();
    let (mut to_upstream, mut from_upstream) = upstream.split();
    let send_upstream = async {
        while let Some(Ok(message)) = from_client.next().await {
            let message = match message {
                Message::Text(text) => UpstreamMessage::Text(text.as_str().into()),
                Message::Binary(bytes) => UpstreamMessage::Binary(bytes),
                Message::Close(frame) => UpstreamMessage::Close(frame.map(|frame| {
                    tokio_tungstenite::tungstenite::protocol::CloseFrame {
                        code: frame.code.into(),
                        reason: frame.reason.as_str().into(),
                    }
                })),
                // Each WebSocket automatically answers its own pings.
                Message::Ping(_) | Message::Pong(_) => continue,
            };
            let closing = message.is_close();
            if to_upstream.send(message).await.is_err() || closing {
                break;
            }
        }
    };
    let send_client = async {
        while let Some(Ok(message)) = from_upstream.next().await {
            let message = match message {
                UpstreamMessage::Text(text) => Message::Text(text.as_str().into()),
                UpstreamMessage::Binary(bytes) => Message::Binary(bytes),
                UpstreamMessage::Close(frame) => Message::Close(frame.map(|frame| CloseFrame {
                    code: frame.code.into(),
                    reason: frame.reason.as_str().into(),
                })),
                UpstreamMessage::Ping(_) | UpstreamMessage::Pong(_) | UpstreamMessage::Frame(_) => {
                    continue;
                }
            };
            let closing = matches!(message, Message::Close(_));
            if to_client.send(message).await.is_err() || closing {
                break;
            }
        }
    };
    let browser_closed_first = tokio::select! {
        () = send_upstream => true,
        () = send_client => false,
    };
    // Flush the close reply automatically queued by the WebSocket that read the close.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        if browser_closed_first {
            to_client.flush().await
        } else {
            to_upstream.flush().await.map_err(axum::Error::new)
        }
    })
    .await;
}
