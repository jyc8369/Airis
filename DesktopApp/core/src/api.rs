//! 릴레이 HTTP API (Relay/API.md). 토큰은 여기 안에만 있고 밖으로 내지 않는다.
use std::time::Duration;

use reqwest::{Client, Method, StatusCode, Url, header, redirect};
use serde_json::{Value, json};

/// 정해 둔 서버는 없다. 사용자가 입력한다.
pub const DEFAULT_SERVER: &str = "";

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// 토큰이 틀렸다.
    Unauthorized,
    /// 서버가 거절했다. 사람에게 보일 말.
    Refused(String),
    /// 서버에 닿지 못했다.
    Offline,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unauthorized => f.write_str("토큰이 맞지 않습니다. 설정에서 다시 입력해 주세요."),
            Error::Refused(m) => f.write_str(m),
            Error::Offline => f.write_str("서버에 연결할 수 없습니다."),
        }
    }
}

/// 주소를 `scheme://host[:port]` 꼴로 다듬는다. 토큰은 이 값에 묶어 저장한다.
pub fn normalize_server(input: &str) -> Result<String, Error> {
    let bad = || Error::Refused("서버 주소는 http://호스트:포트 형식이어야 합니다.".into());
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

#[derive(Clone)]
pub struct Api {
    base: String,
    http: Client,
}

impl Api {
    pub fn new(server: &str, token: &str) -> Result<Self, Error> {
        let base = normalize_server(server)?;
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {}", token.trim()))
            .map_err(|_| Error::Refused("토큰에 쓸 수 없는 글자가 있습니다.".into()))?;
        auth.set_sensitive(true);
        let http = Client::builder()
            .default_headers(header::HeaderMap::from_iter([(header::AUTHORIZATION, auth)]))
            .connect_timeout(Duration::from_secs(10))
            // Tailscale 주소는 시스템 프록시를 거치지 않는다. 토큰이 다른 곳으로 따라가지 않게 한다.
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
            .map_err(|_| Error::Refused("서버의 답을 읽을 수 없습니다.".into()))
    }

    pub async fn list(&self) -> Result<Value, Error> {
        self.call(Method::GET, "/v1/conversations", None).await
    }

    /// 엔진별 모델 목록. 아직 없는 서버는 404로 답한다.
    pub async fn models(&self) -> Result<Value, Error> {
        self.call(Method::GET, "/v1/models", None).await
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

    pub async fn send(&self, id: u64, text: &str) -> Result<Value, Error> {
        let path = format!("/v1/conversations/{id}/messages");
        self.call(Method::POST, &path, Some(json!({ "text": text })))
            .await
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

    pub async fn delete(&self, id: u64) -> Result<Value, Error> {
        self.call(Method::DELETE, &format!("/v1/conversations/{id}"), None)
            .await
    }

    /// 이벤트 스트림을 연다. 전체 시간 제한은 두지 않고, 읽는 쪽이 무응답을 잰다.
    pub(crate) async fn events(&self, ping: u64) -> Result<reqwest::Response, Error> {
        let url = format!("{}/v1/events?ping={ping}", self.base);
        let response = tokio::time::timeout(Duration::from_secs(20), self.http.get(url).send())
            .await
            .map_err(|_| Error::Offline)?
            .map_err(|_| Error::Offline)?;
        check(response).await
    }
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
        .unwrap_or_else(|| format!("서버 오류 ({})", status.as_u16()));
    Err(Error::Refused(message))
}
