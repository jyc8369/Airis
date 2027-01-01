//! 릴레이 HTTP API (Relay/API.md). 인증은 쓰지 않는다. 접근은 Tailscale 주소로 막는다.
use std::time::Duration;

use reqwest::{Client, Method, StatusCode, Url, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// 곁대화에서 앞서 주고받은 한 쌍. 이어 묻기에 함께 보낸다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub question: String,
    pub answer: String,
}

/// 서버의 /v1/health 답.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    pub ok: bool,
    pub version: Option<String>,
    /// 서버가 알리는 API 계약 버전. 없으면 None.
    pub api: Option<String>,
}

/// 정해 둔 서버는 없다. 사용자가 입력한다.
pub const DEFAULT_SERVER: &str = "";

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// 서버가 요청을 거부했다(401).
    Unauthorized,
    /// 서버가 거절했다. 사람에게 보일 말.
    Refused(String),
    /// 서버에 닿지 못했다.
    Offline,
    /// 서버가 이 경로를 모른다(404). 예전 서버라는 뜻이다.
    Missing,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unauthorized => f.write_str("서버가 요청을 거부했습니다. 서버 주소를 확인해 주세요."),
            Error::Refused(m) => f.write_str(m),
            Error::Offline => f.write_str("서버에 연결할 수 없습니다."),
            Error::Missing => f.write_str("이 서버는 사용량 기능을 지원하지 않습니다."),
        }
    }
}

/// 주소를 `scheme://host[:port]` 꼴로 다듬는다.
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

/// 쿼리 값용 퍼센트 인코딩. 글자 그대로 둘 것은 ASCII 영숫자와 `-._~`뿐이다.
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

/// 문서 한 파일의 상한(바이트).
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
            // Tailscale 주소는 시스템 프록시를 거치지 않는다. 요청이 다른 곳으로 따라가지 않게 한다.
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

    /// API 계약 버전 (GET /v1/health). 404나 JSON이 아닌 답은 `api`가 없는 예전 서버로 본다.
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
        // 읽다가 끊기면 연결 문제이고, JSON이 아니면 예전 서버로 본다.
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

    /// 엔진별 모델 목록. 아직 없는 서버는 404로 답한다.
    pub async fn models(&self) -> Result<Value, Error> {
        self.call(Method::GET, "/v1/models", None).await
    }

    /// 구독 사용량 (GET /v1/usage). `refresh`는 서버 캐시를 건너뛴다.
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
            .map_err(|_| Error::Refused("서버의 답을 읽을 수 없습니다.".into()))
    }

    /// 업데이트 목록 (GET /v1/updates). 404는 업데이트 기능이 없는 서버이므로 None.
    pub async fn updates(&self) -> Result<Option<Value>, Error> {
        let response = self
            .http
            .get(format!("{}/v1/updates", self.base))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        check(response)
            .await?
            .json()
            .await
            .map(Some)
            .map_err(|_| Error::Refused("서버의 답을 읽을 수 없습니다.".into()))
    }

    /// 업데이트 파일 내용 (GET /v1/updates/{platform}). 한도보다 크면 거절한다.
    pub async fn update_file(&self, platform: &str) -> Result<Vec<u8>, Error> {
        if !matches!(platform, "android" | "windows" | "macos") {
            return Err(Error::Refused("업데이트 종류가 올바르지 않습니다.".into()));
        }
        let response = self
            .http
            .get(format!("{}/v1/updates/{platform}", self.base))
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        let response = check(response).await?;
        if response.content_length().is_some_and(|n| n > crate::update::MAX_BYTES) {
            return Err(Error::Refused("업데이트 파일이 너무 큽니다.".into()));
        }
        let bytes = response.bytes().await.map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > crate::update::MAX_BYTES {
            return Err(Error::Refused("업데이트 파일이 너무 큽니다.".into()));
        }
        Ok(bytes.to_vec())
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

    /// 글과 첨부(업로드가 준 번호들)를 보낸다. 글이 비면 첨부만 보낸다.
    pub async fn send(&self, id: u64, text: &str, attachments: &[String]) -> Result<Value, Error> {
        let path = format!("/v1/conversations/{id}/messages");
        let mut body = json!({});
        if !text.trim().is_empty() {
            body["text"] = json!(text);
        }
        if !attachments.is_empty() {
            body["attachments"] = json!(attachments);
        }
        self.call(Method::POST, &path, Some(body)).await
    }

    /// 제목과 보관 상태를 고친다. 둘 중 하나 이상이어야 한다. 제목은 빈 글이면 서버가 400을 준다.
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

    /// 대화를 줄인다(Claude만). 작업 중이면 409다.
    pub async fn compact(&self, id: u64) -> Result<Value, Error> {
        self.call(Method::POST, &format!("/v1/conversations/{id}/compact"), None)
            .await
    }

    /// 파일 내용을 그대로 올린다. 응답은 `{id, name, size}`.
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
            .map_err(|_| Error::Refused("서버의 답을 읽을 수 없습니다.".into()))
    }

    /// 문서 목록 (GET /v1/docs). 404는 문서 기능이 없는 서버다.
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
        serde_json::from_str(&text).map_err(|_| Error::Refused("문서 목록을 읽을 수 없습니다.".into()))
    }

    /// 문서 파일 하나 (GET /v1/docs/file). 경로는 쿼리로 퍼센트 인코딩한다.
    pub async fn docs_file(&self, path: &str) -> Result<Vec<u8>, Error> {
        // 서버는 `+`를 글자 그대로 읽으므로 공백은 %20으로 쓴다(폼 인코딩 금지).
        let response = self
            .http
            .get(format!("{}/v1/docs/file?path={}", self.base, percent_encode(path)))
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        let response = check(response).await?;
        if response.content_length().is_some_and(|n| n > MAX_DOC_BYTES) {
            return Err(Error::Refused("문서 파일이 너무 큽니다.".into()));
        }
        let bytes = response.bytes().await.map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > MAX_DOC_BYTES {
            return Err(Error::Refused("문서 파일이 너무 큽니다.".into()));
        }
        Ok(bytes.to_vec())
    }

    /// 올린 파일을 내려받는다. 한도보다 크면 거절한다.
    pub async fn download(&self, id: &str) -> Result<Vec<u8>, Error> {
        if !id.chars().all(|c| c.is_ascii_hexdigit()) || id.is_empty() {
            return Err(Error::Refused("첨부 파일 번호가 올바르지 않습니다.".into()));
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
            return Err(Error::Refused("파일이 너무 커서 받을 수 없습니다.".into()));
        }
        let bytes = response.bytes().await.map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > crate::attachments::MAX_BYTES {
            return Err(Error::Refused("파일이 너무 커서 받을 수 없습니다.".into()));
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

    /// 대화 분기 (POST /v1/conversations/{id}/fork). 새 대화 JSON을 돌려준다.
    /// 404는 예전 서버이므로 기능이 없다는 말로 바꾼다.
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

    /// 곁질문 (POST /v1/conversations/{id}/btw). `history`는 같은 곁대화의 앞선 문답이다.
    /// 답 글만 돌려준다. 최대 5분이 걸릴 수 있다.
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
            .ok_or_else(|| Error::Refused("서버의 답을 읽을 수 없습니다.".into()))
    }

    /// 새 기능 경로 호출. 404이면 서버가 기능을 모르는 것이다.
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
            return Err(Error::Refused("서버가 이 기능을 지원하지 않습니다.".into()));
        }
        check(response)
            .await?
            .json()
            .await
            .map_err(|_| Error::Refused("서버의 답을 읽을 수 없습니다.".into()))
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
