//! Relay HTTP API (Relay/API.md). No authentication is used. Access is limited by the Tailscale address.
use std::time::Duration;

use reqwest::{Client, Method, StatusCode, Url, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dashboard::Layout;

/// A pair of earlier messages from the side conversation. Sent along with follow-up questions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub question: String,
    pub answer: String,
}

/// Reply from the server's /v1/health.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    pub ok: bool,
    pub version: Option<String>,
    /// API contract version the server reports. None if absent.
    pub api: Option<String>,
}

/// No server is set by default. The user enters one.
pub const DEFAULT_SERVER: &str = "";

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The server rejected the request (401).
    Unauthorized,
    /// The server refused. A message to show the user.
    Refused(String),
    /// Could not reach the server.
    Offline,
    /// The server does not know this path (404). It means an older server.
    Missing,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unauthorized => f.write_str("The server refused the request. Check the server address."),
            Error::Refused(m) => f.write_str(m),
            Error::Offline => f.write_str("Can't reach the server."),
            Error::Missing => f.write_str("This server does not support usage."),
        }
    }
}

/// Trims the address into the form `scheme://host[:port]`.
pub fn normalize_server(input: &str) -> Result<String, Error> {
    let bad = || Error::Refused("The server address must be in the form http://host:port.".into());
    let url = Url::parse(input.trim()).map_err(|_| bad())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad());
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// A dashboard or block id as the relay accepts it. Checked before it becomes part of a path.
fn dashboard_id(id: &str) -> Result<&str, Error> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok { Ok(id) } else { Err(Error::Refused("Invalid dashboard or block id.".into())) }
}

fn block_path(id: &str, block: &str) -> Result<String, Error> {
    Ok(format!("/v1/dashboards/{}/blocks/{}", dashboard_id(id)?, dashboard_id(block)?))
}

/// Percent-encoding for query values. Only ASCII letters, digits and `-._~` are left as they are.
fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Upper limit for one document file (bytes).
const MAX_DOC_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct Api {
    base: String,
    http: Client,
}

impl Api {
    pub fn new(server: &str) -> Result<Self, Error> {
        let base = normalize_server(server)?;
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            // Tailscale addresses do not go through the system proxy. This keeps requests from going anywhere else.
            .no_proxy()
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|_| Error::Offline)?;
        Ok(Api { base, http })
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, Error> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .timeout(Duration::from_secs(30));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|_| Error::Offline)?;
        let response = check(response).await?;
        response
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    /// API contract version (GET /v1/health). A 404 or a non-JSON reply is treated as an older server without `api`.
    pub async fn health(&self) -> Result<Health, Error> {
        let response = self
            .http
            .get(format!("{}/v1/health", self.base))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(Health::default());
        }
        // A read that breaks off is a connection problem; a non-JSON reply means an older server.
        let text = check(response).await?.text().await.map_err(|_| Error::Offline)?;
        let body: Value = serde_json::from_str(&text).unwrap_or_default();
        Ok(Health {
            ok: body["ok"] == true,
            version: body["version"].as_str().map(str::to_string),
            api: body["api"].as_str().map(str::to_string),
        })
    }

    pub async fn list(&self) -> Result<Value, Error> {
        self.call(Method::GET, "/v1/conversations", None).await
    }

    /// Model list per engine. Servers that do not have it yet answer 404.
    pub async fn models(&self) -> Result<Value, Error> {
        self.call(Method::GET, "/v1/models", None).await
    }

    /// Subscription usage (GET /v1/usage). `refresh` skips the server cache.
    pub async fn usage(&self, refresh: bool) -> Result<Value, Error> {
        let path = if refresh { "/v1/usage?refresh=1" } else { "/v1/usage" };
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Missing);
        }
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    /// Delegate jobs (GET /v1/agents). A 404 means an older server without the route.
    pub async fn agents(&self) -> Result<Value, Error> {
        let response = self
            .http
            .get(format!("{}/v1/agents", self.base))
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Missing);
        }
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    /// Dashboard summaries (GET /v1/dashboards). A 404 means an older server without dashboards.
    pub async fn dashboards(&self) -> Result<Value, Error> {
        self.get_or_missing("/v1/dashboards").await
    }

    /// One dashboard with its blocks. A 404 means it was deleted.
    pub async fn dashboard(&self, id: &str) -> Result<Value, Error> {
        let path = format!("/v1/dashboards/{}", dashboard_id(id)?);
        self.get_or_missing(&path).await
    }

    /// Moves or resizes a block. The relay wants the whole layout, and keeps the block's value.
    pub async fn dashboard_layout(&self, id: &str, block: &str, layout: &Layout) -> Result<(), Error> {
        let path = block_path(id, block)?;
        self.no_content(Method::PUT, &path, Some(json!(layout))).await
    }

    pub async fn dashboard_delete_block(&self, id: &str, block: &str) -> Result<(), Error> {
        let path = block_path(id, block)?;
        self.no_content(Method::DELETE, &path, None).await
    }

    async fn get_or_missing(&self, path: &str) -> Result<Value, Error> {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Missing);
        }
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    /// A request whose successful reply has no body (204).
    async fn no_content(&self, method: Method, path: &str, body: Option<Value>) -> Result<(), Error> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .timeout(Duration::from_secs(15));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Refused("That block no longer exists.".into()));
        }
        check(response).await.map(|_| ())
    }

    pub async fn create(
        &self,
        engine: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<Value, Error> {
        self.call(
            Method::POST,
            "/v1/conversations",
            Some(settings(engine, model, effort)),
        )
        .await
    }

    pub async fn history(&self, id: u64) -> Result<Value, Error> {
        self.call(Method::GET, &format!("/v1/conversations/{id}"), None)
            .await
    }

    /// The detail of one work item (GET /v1/conversations/{id}/work/{item}). A 404 means it was hidden or dropped.
    pub async fn work(&self, id: u64, item: &str) -> Result<Value, Error> {
        if item.len() != 32 || !item.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Refused("Invalid work item id.".into()));
        }
        let response = self
            .http
            .get(format!("{}/v1/conversations/{id}/work/{item}", self.base))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Refused("Details are no longer available.".into()));
        }
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    /// Sends the message text and attachments (the numbers the uploads returned). If the text is empty, only attachments are sent.
    pub async fn send(&self, id: u64, text: &str, attachments: &[String]) -> Result<Value, Error> {
        self.send_queued(id, text, attachments, false).await
    }

    /// Like `send`. With `queue`, the message waits for the running reply (the server holds it) instead of joining it.
    /// The flag is sent only when it is set, so the body is the same as before for everything else.
    pub async fn send_queued(&self, id: u64, text: &str, attachments: &[String], queue: bool) -> Result<Value, Error> {
        let path = format!("/v1/conversations/{id}/messages");
        let mut body = json!({});
        if !text.trim().is_empty() {
            body["text"] = json!(text);
        }
        if !attachments.is_empty() {
            body["attachments"] = json!(attachments);
        }
        if queue {
            body["queue"] = json!(true);
        }
        self.call(Method::POST, &path, Some(body)).await
    }

    /// Removes one held message. `qid` is the `id` from the conversation's `queued`.
    pub async fn queue_delete(&self, id: u64, qid: &str) -> Result<Value, Error> {
        let path = queue_path(id, qid)?;
        self.call(Method::DELETE, &path, None).await
    }

    /// Sends one held message now (into the running reply if one runs) and resumes a paused queue.
    pub async fn queue_send(&self, id: u64, qid: &str) -> Result<Value, Error> {
        let path = format!("{}/send", queue_path(id, qid)?);
        self.call(Method::POST, &path, None).await
    }

    /// Changes the title and archive state. At least one of them must be given. An empty title makes the server return 400.
    pub async fn update(&self, id: u64, title: Option<&str>, archived: Option<bool>) -> Result<Value, Error> {
        let mut body = json!({});
        if let Some(title) = title {
            body["title"] = json!(title);
        }
        if let Some(archived) = archived {
            body["archived"] = json!(archived);
        }
        self.call(Method::PATCH, &format!("/v1/conversations/{id}"), Some(body))
            .await
    }

    /// Compacts the conversation (Claude only). Returns 409 if a task is running.
    pub async fn compact(&self, id: u64) -> Result<Value, Error> {
        self.call(Method::POST, &format!("/v1/conversations/{id}/compact"), None)
            .await
    }

    /// Uploads the file content as it is. The response is `{id, name, size}`.
    pub async fn upload(&self, name: &str, bytes: Vec<u8>) -> Result<Value, Error> {
        let url = format!(
            "{}/v1/attachments?name={}",
            self.base,
            crate::attachments::query_name(name)
        );
        let response = self
            .http
            .post(url)
            .timeout(Duration::from_secs(300))
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    /// Document list (GET /v1/docs). A 404 means the server has no document feature.
    pub async fn docs_manifest(&self) -> Result<crate::docs::Manifest, Error> {
        let response = self
            .http
            .get(format!("{}/v1/docs", self.base))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Missing);
        }
        let text = check(response).await?.text().await.map_err(|_| Error::Offline)?;
        serde_json::from_str(&text).map_err(|_| Error::Refused("Can't read the doc list.".into()))
    }

    /// One document file (GET /v1/docs/file). The path is percent-encoded in the query.
    pub async fn docs_file(&self, path: &str) -> Result<Vec<u8>, Error> {
        // The server reads `+` literally, so spaces are written as %20 (no form encoding).
        let response = self
            .http
            .get(format!("{}/v1/docs/file?path={}", self.base, percent_encode(path)))
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        let response = check(response).await?;
        if response.content_length().is_some_and(|n| n > MAX_DOC_BYTES) {
            return Err(Error::Refused("The doc file is too large.".into()));
        }
        let bytes = response.bytes().await.map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > MAX_DOC_BYTES {
            return Err(Error::Refused("The doc file is too large.".into()));
        }
        Ok(bytes.to_vec())
    }

    /// Downloads an uploaded file. Rejected if larger than the limit.
    pub async fn download(&self, id: &str) -> Result<Vec<u8>, Error> {
        if !id.chars().all(|c| c.is_ascii_hexdigit()) || id.is_empty() {
            return Err(Error::Refused("The attachment number is not valid.".into()));
        }
        let response = self
            .http
            .get(format!("{}/v1/attachments/{id}", self.base))
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        let response = check(response).await?;
        if response.content_length().is_some_and(|n| n > crate::attachments::MAX_BYTES) {
            return Err(Error::Refused("The file is too large to download.".into()));
        }
        let bytes = response.bytes().await.map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > crate::attachments::MAX_BYTES {
            return Err(Error::Refused("The file is too large to download.".into()));
        }
        Ok(bytes.to_vec())
    }

    pub async fn interrupt(&self, id: u64) -> Result<Value, Error> {
        self.call(Method::POST, &format!("/v1/conversations/{id}/interrupt"), None)
            .await
    }

    pub async fn switch(
        &self,
        id: u64,
        engine: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<Value, Error> {
        let path = format!("/v1/conversations/{id}/engine");
        self.call(Method::POST, &path, Some(settings(engine, model, effort)))
            .await
    }

    /// Conversation fork (POST /v1/conversations/{id}/fork). Returns the new conversation JSON.
    /// A 404 means an older server, so it is turned into a message that the feature is missing.
    pub async fn fork(&self, id: u64, title: Option<&str>) -> Result<Value, Error> {
        let mut body = json!({});
        if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
            body["title"] = json!(title);
        }
        self.feature(
            Method::POST,
            &format!("/v1/conversations/{id}/fork"),
            body,
            Duration::from_secs(60),
        )
        .await
    }

    /// Side question (POST /v1/conversations/{id}/btw). `history` is the earlier Q&A of the same side conversation.
    /// Returns only the answer text. It can take up to 5 minutes.
    pub async fn btw(&self, id: u64, text: &str, history: &[Turn]) -> Result<String, Error> {
        let body = self
            .feature(
                Method::POST,
                &format!("/v1/conversations/{id}/btw"),
                json!({ "text": text, "history": history }),
                Duration::from_secs(300),
            )
            .await?;
        body["answer"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Refused("Can't read the server's reply.".into()))
    }

    /// Calls a new feature path. A 404 means the server does not know the feature.
    async fn feature(&self, method: Method, path: &str, body: Value, timeout: Duration) -> Result<Value, Error> {
        let response = self
            .http
            .request(method, format!("{}{path}", self.base))
            .timeout(timeout)
            .json(&body)
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::Refused("The server does not support this feature.".into()));
        }
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read the server's reply.".into()))
    }

    pub async fn delete(&self, id: u64) -> Result<Value, Error> {
        self.call(Method::DELETE, &format!("/v1/conversations/{id}"), None)
            .await
    }

    /// Opens the event stream. No overall time limit; the reader measures silence instead.
    pub(crate) async fn events(&self, ping: u64) -> Result<reqwest::Response, Error> {
        let url = format!("{}/v1/events?ping={ping}", self.base);
        let response = tokio::time::timeout(Duration::from_secs(20), self.http.get(url).send())
            .await
            .map_err(|_| Error::Offline)?
            .map_err(|_| Error::Offline)?;
        check(response).await
    }
}

/// The path of one held message. The id is 32 hex digits from the server; anything else is refused before a request is made.
fn queue_path(id: u64, qid: &str) -> Result<String, Error> {
    if qid.is_empty() || !qid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Refused("The queued message can't be found.".into()));
    }
    Ok(format!("/v1/conversations/{id}/queue/{qid}"))
}

fn settings(engine: &str, model: Option<&str>, effort: Option<&str>) -> Value {
    let mut body = json!({ "engine": engine });
    for (name, value) in [("model", model), ("effort", effort)] {
        if let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) {
            body[name] = json!(value);
        }
    }
    body
}

async fn check(response: reqwest::Response) -> Result<reqwest::Response, Error> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status == StatusCode::UNAUTHORIZED {
        return Err(Error::Unauthorized);
    }
    let body: Value = response.json().await.unwrap_or_default();
    let message = body["message"]
        .as_str()
        .map(|m| m.chars().take(300).collect())
        .unwrap_or_else(|| format!("Server error ({})", status.as_u16()));
    Err(Error::Refused(message))
}
