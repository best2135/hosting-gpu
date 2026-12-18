//! MCP streamable HTTP transport, stateless with JSON responses, for clients such as OpenBot that
//! only reach MCP servers over HTTP. Tool dispatch is the stdio server's own (`mcp::handle`).

use std::net::SocketAddr;

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{client::CoordinatorClient, mcp};

const SESSION_HEADER: &str = "mcp-session-id";

pub async fn run_mcp_http_server(
    client: CoordinatorClient,
    addr: SocketAddr,
) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!(
        "hosting-gpu MCP over HTTP at http://{}/mcp",
        listener.local_addr()?
    );
    axum::serve(listener, router(client)).await?;
    Ok(())
}

pub(crate) fn router(client: CoordinatorClient) -> Router {
    Router::new()
        .route(
            "/mcp",
            post(post_mcp).get(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .with_state(client)
}

/// The server keeps no session state: it hands out an `Mcp-Session-Id` on `initialize` and
/// accepts whatever id later requests carry.
async fn post_mcp(State(client): State<CoordinatorClient>, body: Bytes) -> Response {
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                json_response(&mcp::parse_error(&err), false),
            )
                .into_response();
        }
    };
    match msg {
        Value::Array(batch) if batch.is_empty() => {
            let error = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid Request: empty batch" }
            });
            (StatusCode::BAD_REQUEST, json_response(&error, false)).into_response()
        }
        Value::Array(batch) => {
            let initialize = batch.iter().any(is_initialize);
            let mut replies = Vec::new();
            for msg in batch {
                replies.extend(mcp::handle(&client, msg).await);
            }
            if replies.is_empty() {
                StatusCode::ACCEPTED.into_response()
            } else {
                json_response(&Value::Array(replies), initialize)
            }
        }
        msg => {
            let initialize = is_initialize(&msg);
            match mcp::handle(&client, msg).await {
                Some(reply) => json_response(&reply, initialize),
                None => StatusCode::ACCEPTED.into_response(),
            }
        }
    }
}

fn is_initialize(msg: &Value) -> bool {
    msg.get("method").and_then(Value::as_str) == Some("initialize")
}

fn json_response(body: &Value, new_session: bool) -> Response {
    let mut response = (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body.to_string(),
    )
        .into_response();
    if new_session {
        let id =
            HeaderValue::from_str(&Uuid::new_v4().to_string()).expect("a UUID is a valid header");
        response.headers_mut().insert(SESSION_HEADER, id);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Server {
        base: String,
        http: reqwest::Client,
    }

    impl Server {
        async fn start() -> Self {
            // Port 9 discards: none of these requests reach the coordinator.
            let client = CoordinatorClient::new("http://127.0.0.1:9").unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, router(client)).await.unwrap() });
            Self {
                base: format!("http://{addr}/mcp"),
                http: reqwest::Client::new(),
            }
        }

        async fn post(&self, body: Value, session: Option<&str>) -> reqwest::Response {
            let mut req = self
                .http
                .post(&self.base)
                .header("accept", "application/json, text/event-stream")
                .json(&body);
            if let Some(id) = session {
                req = req.header(SESSION_HEADER, id);
            }
            req.send().await.unwrap()
        }
    }

    #[tokio::test]
    async fn http_initialize_returns_a_session_and_the_tools_follow() {
        let server = Server::start().await;
        let init = server
            .post(
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "openbot" } }
                }),
                None,
            )
            .await;
        assert_eq!(init.status(), StatusCode::OK);
        assert_eq!(init.headers()[header::CONTENT_TYPE], "application/json");
        let session = init.headers()[SESSION_HEADER].to_str().unwrap().to_owned();
        assert!(Uuid::parse_str(&session).is_ok());
        let body: Value = init.json().await.unwrap();
        assert_eq!(body["id"], 1);
        assert_eq!(body["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(body["result"]["serverInfo"]["name"], "hosting-gpu");

        let initialized = server
            .post(
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                Some(&session),
            )
            .await;
        assert_eq!(initialized.status(), StatusCode::ACCEPTED);
        assert!(initialized.bytes().await.unwrap().is_empty());

        let list = server
            .post(
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
                Some(&session),
            )
            .await;
        assert_eq!(list.status(), StatusCode::OK);
        assert!(list.headers().get(SESSION_HEADER).is_none());
        let body: Value = list.json().await.unwrap();
        let tools = body["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "list_hosts"));
    }

    #[tokio::test]
    async fn http_unknown_method_is_a_jsonrpc_error() {
        let server = Server::start().await;
        let reply = server
            .post(
                json!({ "jsonrpc": "2.0", "id": "x", "method": "unknown/method" }),
                None,
            )
            .await;
        assert_eq!(reply.status(), StatusCode::OK);
        let body: Value = reply.json().await.unwrap();
        assert_eq!(body["id"], "x");
        assert_eq!(body["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn http_batches_reply_only_to_requests() {
        let server = Server::start().await;
        let reply = server
            .post(
                json!([
                    { "jsonrpc": "2.0", "method": "notifications/initialized" },
                    { "jsonrpc": "2.0", "id": 7, "method": "ping" }
                ]),
                None,
            )
            .await;
        let body: Value = reply.json().await.unwrap();
        assert_eq!(body, json!([{ "jsonrpc": "2.0", "id": 7, "result": {} }]));

        let only_notes = server
            .post(
                json!([{ "jsonrpc": "2.0", "method": "notifications/initialized" }]),
                None,
            )
            .await;
        assert_eq!(only_notes.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn http_get_is_not_allowed_and_bad_json_is_a_parse_error() {
        let server = Server::start().await;
        let get = server.http.get(&server.base).send().await.unwrap();
        assert_eq!(get.status(), StatusCode::METHOD_NOT_ALLOWED);

        let bad = server
            .http
            .post(&server.base)
            .body("{not json")
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let body: Value = bad.json().await.unwrap();
        assert_eq!(body["error"]["code"], -32700);
    }
}
