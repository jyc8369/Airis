//! Push notifications sent when a conversation turn ends. Handles the device list, FCM and APNs sending, and the config files.
//!
//! Notifications are sent separately after the turn ends and are not awaited. Even if sending is slow or fails, the turn still ends normally.
//! Notification content holds only the engine name and the conversation number (no title or text, since it passes through Google and Apple).
//! The device list is stored as `push.devices` in the state folder, with mode 0600.
//!
//! Config is two files (see `README.md`). If a file is missing, that sending route stays off and the server runs normally.
//! If a file exists but is invalid, a warning is logged and only that sending route is turned off.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, RsaKeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::sessions::Engine;

/// Devices are capped at this count. Beyond it, the longest-registered ones are dropped first.
pub const MAX_DEVICES: usize = 20;
const TITLE: &str = "Airis";
const DEVICES_FILE: &str = "push.devices";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const FCM_TOKEN_LIFE: u64 = 3600;
/// An access token lasts 1 hour, so a new one is fetched after 50 minutes.
const FCM_TOKEN_AGE: Duration = Duration::from_secs(50 * 60);
/// Provider tokens are regenerated every 20 minutes. Apple recommends between 20 and 60 minutes.
const APNS_TOKEN_AGE: Duration = Duration::from_secs(20 * 60);

/// Sending addresses. The real values are `Endpoints::default()`; tests swap in other addresses.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub fcm: String,
    pub apns_production: String,
    pub apns_sandbox: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            fcm: "https://fcm.googleapis.com".into(),
            apns_production: "https://api.push.apple.com".into(),
            apns_sandbox: "https://api.sandbox.push.apple.com".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Fcm,
    Apns,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub platform: Platform,
    pub token: String,
    #[serde(default)]
    pub sandbox: bool,
}

impl Device {
    /// Validates the values in the request and builds a device. FCM tokens are 32–4096 characters of alphanumerics and `:_-`,
    /// APNs tokens are 64 hex digits (converted to lowercase). Otherwise `None`.
    pub fn parse(platform: &str, token: &str, sandbox: bool) -> Option<Device> {
        let (platform, token) = match platform {
            "fcm" => (
                Platform::Fcm,
                ((32..=4096).contains(&token.len())
                    && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-')))
                .then(|| token.to_string())?,
            ),
            "apns" => (
                Platform::Apns,
                (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
                    .then(|| token.to_ascii_lowercase())?,
            ),
            _ => return None,
        };
        // FCM has no sandbox, so that value is discarded.
        let sandbox = platform == Platform::Apns && sandbox;
        Some(Device { platform, token, sandbox })
    }
}

/// Device list. The front is the longest-registered.
struct Store {
    path: PathBuf,
    devices: Vec<Device>,
}

impl Store {
    fn open(path: PathBuf) -> Store {
        let devices = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Vec<Device>>(&bytes).unwrap_or_else(|_| {
                eprintln!("읽지 못한 푸시 기기 목록: {}. 빈 목록으로 시작합니다.", path.display());
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Store { path, devices }
    }

    /// Writes to a temporary file and renames it. Permissions are 0600.
    fn save(&self, devices: &[Device]) -> io::Result<()> {
        let tmp = self.path.with_extension("tmp");
        let bytes = serde_json::to_vec(devices)?;
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        out.set_permissions(fs::Permissions::from_mode(0o600))?;
        out.write_all(&bytes)?;
        out.sync_all()?;
        fs::rename(&tmp, &self.path)
    }
}

/// Holds the three sending parts together (FCM, APNs config, and device list). Cloning is cheap.
#[derive(Clone)]
pub struct Push {
    inner: Arc<Inner>,
}

struct Inner {
    store: Mutex<Store>,
    fcm: Option<Fcm>,
    apns: Option<Apns>,
    client: reqwest::Client,
    endpoints: Endpoints,
}

/// Result of one send. Only whether the token should be deleted matters.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Sent,
    /// The provider said this token can no longer be used.
    Invalid,
    Failed,
}

struct Message {
    conversation: u64,
    body: String,
}

impl Message {
    fn new(conversation: u64, engine: Engine, ok: bool) -> Message {
        let name = match engine {
            Engine::Claude => "Claude",
            Engine::Codex => "Codex",
            Engine::Grok => "Grok",
        };
        let body = if ok { format!("{name} finished its work") } else { format!("{name} work failed") };
        Message { conversation, body }
    }
}

impl Push {
    /// Reads the device list from `dir` and the two config files. A route without a config is turned off.
    pub fn open(dir: &Path, fcm: Option<&Path>, apns: Option<&Path>, endpoints: Endpoints) -> io::Result<Push> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent("airis-relay")
            .build()
            .map_err(io::Error::other)?;
        let fcm = fcm.and_then(|path| read_config(path, "FCM", Fcm::load));
        let apns = apns.and_then(|path| read_config(path, "APNs", Apns::load));
        Ok(Push {
            inner: Arc::new(Inner {
                store: Mutex::new(Store::open(dir.join(DEVICES_FILE))),
                fcm,
                apns,
                client,
                endpoints,
            }),
        })
    }

    /// Which sending routes are on (`GET /v1/push`).
    pub fn configured(&self) -> (bool, bool) {
        (self.inner.fcm.is_some(), self.inner.apns.is_some())
    }

    /// Registers a device. Registering the same device again still counts as one. If full, the oldest is dropped.
    pub fn register(&self, device: Device) -> io::Result<()> {
        let mut store = lock(&self.inner.store);
        let mut next: Vec<Device> = store.devices.iter().filter(|d| !same(d, &device)).cloned().collect();
        next.push(device);
        if next.len() > MAX_DEVICES {
            next.drain(..next.len() - MAX_DEVICES);
        }
        store.save(&next)?;
        store.devices = next;
        Ok(())
    }

    /// Deletes a device. Does nothing if it is absent.
    pub fn unregister(&self, platform: Platform, token: &str) -> io::Result<()> {
        let mut store = lock(&self.inner.store);
        let next: Vec<Device> =
            store.devices.iter().filter(|d| !(d.platform == platform && d.token == token)).cloned().collect();
        if next.len() == store.devices.len() {
            return Ok(());
        }
        store.save(&next)?;
        store.devices = next;
        Ok(())
    }

    /// Tells all devices that a turn ended. Sends to each device separately without waiting.
    /// Does not call this for a stopped turn (the caller filters it out).
    pub fn finished(&self, conversation: u64, engine: Engine, ok: bool) {
        let devices = lock(&self.inner.store).devices.clone();
        if devices.is_empty() {
            return;
        }
        let message = Arc::new(Message::new(conversation, engine, ok));
        for device in devices {
            let push = self.clone();
            let message = message.clone();
            tokio::spawn(async move {
                let outcome = push.send(&device, &message).await;
                if outcome == Outcome::Invalid {
                    // Tokens the provider rejected are not used again. Tokens are not logged.
                    if let Err(e) = push.unregister(device.platform, &device.token) {
                        eprintln!("푸시 기기 목록 저장 실패: {}", e.kind());
                    }
                }
            });
        }
    }

    async fn send(&self, device: &Device, message: &Message) -> Outcome {
        match device.platform {
            Platform::Fcm => match &self.inner.fcm {
                Some(fcm) => fcm.send(&self.inner, device, message).await,
                None => Outcome::Failed,
            },
            Platform::Apns => match &self.inner.apns {
                Some(apns) => apns.send(&self.inner, device, message).await,
                None => Outcome::Failed,
            },
        }
    }
}

fn same(a: &Device, b: &Device) -> bool {
    a.platform == b.platform && a.token == b.token
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads one config file. If it is absent, quietly returns `None`; if it is present but invalid, logs a warning and returns `None`.
fn read_config<T>(path: &Path, name: &str, load: impl FnOnce(&Path) -> Result<T, String>) -> Option<T> {
    match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            eprintln!("{name} 설정 파일을 읽을 수 없습니다: {}: {}. {name} 알림은 꺼집니다.", path.display(), e.kind());
            None
        }
        Ok(_) => match load(path) {
            Ok(config) => Some(config),
            Err(message) => {
                eprintln!("{name} 설정이 잘못됐습니다: {message}. {name} 알림은 꺼집니다.");
                None
            }
        },
    }
}

fn read_limited(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {}", path.display(), e.kind()))?;
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(format!("{}: 너무 큽니다", path.display()));
    }
    fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e.kind()))
}

fn unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Converts one PEM block to DER. Drops the header and footer lines.
fn pem_to_der(pem: &str) -> Result<Vec<u8>, String> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----") && !l.trim().is_empty()).collect();
    STANDARD.decode(body.trim()).map_err(|_| "PEM을 해석할 수 없습니다".to_string())
}

/// Turns the `ring` signature result into the JWT part. Joins the header and content with base64url.
fn jwt(header: Value, claims: Value, sign: impl FnOnce(&[u8]) -> Option<Vec<u8>>) -> Option<String> {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = sign(input.as_bytes())?;
    Some(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// FCM HTTP v1. Builds a JWT from the service account key to get an access token, and remembers it for one hour.
struct Fcm {
    project: String,
    client_email: String,
    key: RsaKeyPair,
    token_uri: String,
    /// The access token and when it was received.
    cache: AsyncMutex<Option<(String, Instant)>>,
}

impl Fcm {
    fn load(path: &Path) -> Result<Fcm, String> {
        let value: Value = serde_json::from_str(&read_limited(path)?).map_err(|_| "JSON을 해석할 수 없습니다".to_string())?;
        let text = |name: &str| {
            value[name].as_str().filter(|s| !s.is_empty()).map(str::to_string).ok_or(format!("{name}이 없습니다"))
        };
        let key_der = pem_to_der(&text("private_key")?)?;
        let key = RsaKeyPair::from_pkcs8(&key_der).map_err(|_| "private_key를 읽을 수 없습니다".to_string())?;
        Ok(Fcm {
            project: text("project_id")?,
            client_email: text("client_email")?,
            key,
            token_uri: value["token_uri"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("https://oauth2.googleapis.com/token")
                .to_string(),
            cache: AsyncMutex::new(None),
        })
    }

    async fn access_token(&self, inner: &Inner) -> Option<String> {
        // Holds the lock while waiting, so that simultaneous sends do not each fetch a token.
        let mut cache = self.cache.lock().await;
        if let Some((token, _)) = cache.as_ref().filter(|(_, at)| at.elapsed() < FCM_TOKEN_AGE) {
            return Some(token.clone());
        }
        let now = unix_secs();
        let assertion = jwt(
            json!({"alg": "RS256", "typ": "JWT"}),
            json!({
                "iss": self.client_email, "scope": FCM_SCOPE, "aud": self.token_uri,
                "iat": now, "exp": now + FCM_TOKEN_LIFE,
            }),
            |input| {
                let mut signature = vec![0; self.key.public().modulus_len()];
                self.key.sign(&signature::RSA_PKCS1_SHA256, &SystemRandom::new(), input, &mut signature).ok()?;
                Some(signature)
            },
        )?;
        // The values are only base64url and `.`, so they are not escaped separately.
        let body = format!("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}");
        let response = inner
            .client
            .post(&self.token_uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .ok()?;
        let status = response.status();
        let value: Value = response.json().await.ok()?;
        let token = value["access_token"].as_str().filter(|t| status.is_success() && !t.is_empty());
        let Some(token) = token else {
            eprintln!("FCM 접근 토큰을 받지 못했습니다: HTTP {status}");
            return None;
        };
        *cache = Some((token.to_string(), Instant::now()));
        Some(token.to_string())
    }

    async fn send(&self, inner: &Inner, device: &Device, message: &Message) -> Outcome {
        let Some(access) = self.access_token(inner).await else {
            return Outcome::Failed;
        };
        let url = format!("{}/v1/projects/{}/messages:send", inner.endpoints.fcm, self.project);
        let payload = json!({
            "message": {
                "token": device.token,
                // Sent as a data message. A notification message would be shown directly by Android when the app is in the background and would overlap the app's own notifications.
                "data": {"title": TITLE, "body": message.body, "conversation": message.conversation.to_string()},
                "android": {"priority": "high", "collapse_key": format!("conversation-{}", message.conversation)},
            }
        });
        let response = inner.client.post(url).bearer_auth(access).json(&payload).send().await;
        let response = match response {
            Ok(response) => response,
            Err(e) => {
                eprintln!("FCM 발송 실패: 연결 오류({})", if e.is_timeout() { "시간 초과" } else { "네트워크" });
                return Outcome::Failed;
            }
        };
        let status = response.status();
        if status.is_success() {
            return Outcome::Sent;
        }
        let text = response.text().await.unwrap_or_default();
        if text.contains("\"UNREGISTERED\"") {
            return Outcome::Invalid;
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            *self.cache.lock().await = None;
        }
        eprintln!("FCM 발송 실패: HTTP {status}");
        Outcome::Failed
    }
}

#[derive(Deserialize)]
struct ApnsFile {
    key_file: PathBuf,
    key_id: String,
    team_id: String,
    topic: String,
}

/// APNs HTTP/2. Regenerates the ES256 provider token every 20 minutes.
struct Apns {
    key: EcdsaKeyPair,
    key_id: String,
    team_id: String,
    topic: String,
    cache: AsyncMutex<Option<(String, Instant)>>,
}

impl Apns {
    fn load(path: &Path) -> Result<Apns, String> {
        let file: ApnsFile = serde_json::from_str(&read_limited(path)?)
            .map_err(|_| "JSON을 해석할 수 없습니다(key_file, key_id, team_id, topic)".to_string())?;
        for (name, value) in [("key_id", &file.key_id), ("team_id", &file.team_id), ("topic", &file.topic)] {
            if value.is_empty() {
                return Err(format!("{name}이 비어 있습니다"));
            }
        }
        let pem = read_limited(&file.key_file)?;
        let der = pem_to_der(&pem)?;
        let key = EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &der, &SystemRandom::new())
            .map_err(|_| "key_file을 ES256 키로 읽을 수 없습니다".to_string())?;
        Ok(Apns { key, key_id: file.key_id, team_id: file.team_id, topic: file.topic, cache: AsyncMutex::new(None) })
    }

    async fn provider_token(&self) -> Option<String> {
        let mut cache = self.cache.lock().await;
        if let Some((token, _)) = cache.as_ref().filter(|(_, at)| at.elapsed() < APNS_TOKEN_AGE) {
            return Some(token.clone());
        }
        let token = jwt(
            json!({"alg": "ES256", "kid": self.key_id}),
            json!({"iss": self.team_id, "iat": unix_secs()}),
            |input| {
                let signature = self.key.sign(&SystemRandom::new(), input).ok()?;
                Some(signature.as_ref().to_vec())
            },
        )?;
        *cache = Some((token.clone(), Instant::now()));
        Some(token)
    }

    async fn send(&self, inner: &Inner, device: &Device, message: &Message) -> Outcome {
        let Some(token) = self.provider_token().await else {
            return Outcome::Failed;
        };
        let base = if device.sandbox { &inner.endpoints.apns_sandbox } else { &inner.endpoints.apns_production };
        let url = format!("{base}/3/device/{}", device.token);
        let payload = json!({
            "aps": {"alert": {"title": TITLE, "body": message.body}, "sound": "default"},
            "conversation": message.conversation.to_string(),
        });
        let response = inner
            .client
            .post(url)
            .header("authorization", format!("bearer {token}"))
            .header("apns-topic", &self.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-collapse-id", format!("conversation-{}", message.conversation))
            .json(&payload)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(e) => {
                eprintln!("APNs 발송 실패: 연결 오류({})", if e.is_timeout() { "시간 초과" } else { "네트워크" });
                return Outcome::Failed;
            }
        };
        let status = response.status();
        if status.is_success() {
            return Outcome::Sent;
        }
        let reason = response.json::<Value>().await.ok().and_then(|v| v["reason"].as_str().map(str::to_string));
        if status == reqwest::StatusCode::GONE || reason.as_deref() == Some("BadDeviceToken") {
            return Outcome::Invalid;
        }
        if matches!(reason.as_deref(), Some("ExpiredProviderToken" | "InvalidProviderToken")) {
            *self.cache.lock().await = None;
        }
        eprintln!("APNs 발송 실패: HTTP {status} {}", reason.unwrap_or_default());
        Outcome::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_checked_by_shape() {
        let fcm = "a".repeat(40);
        assert!(Device::parse("fcm", &fcm, false).is_some());
        assert!(Device::parse("fcm", "short", false).is_none());
        assert!(Device::parse("fcm", &format!("{fcm} "), false).is_none());
        assert!(Device::parse("fcm", &format!("{fcm}/"), false).is_none());
        let apns = "AB".repeat(32);
        let device = Device::parse("apns", &apns, true).unwrap();
        assert_eq!(device.token, apns.to_ascii_lowercase());
        assert!(device.sandbox);
        assert!(!Device::parse("fcm", &fcm, true).unwrap().sandbox);
        assert!(Device::parse("apns", &"g".repeat(64), false).is_none());
        assert!(Device::parse("web", &apns, false).is_none());
    }

    #[test]
    fn message_names_engine_and_outcome_only() {
        let m = Message::new(7, Engine::Grok, false);
        assert_eq!(m.conversation, 7);
        assert_eq!(m.body, "Grok work failed");
        assert_eq!(Message::new(1, Engine::Claude, true).body, "Claude finished its work");
    }
}
