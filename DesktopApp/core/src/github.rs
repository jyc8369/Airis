//! HTTP calls to GitHub for auto-update: the release list and file downloads. No token is used.
//! The decision logic is in `update`. Download addresses are checked on every redirect hop.
use std::time::Duration;

use reqwest::{Client, StatusCode, redirect};
use serde_json::Value;

use crate::update::{self, Release};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Could not connect or the transfer broke off.
    Offline,
    /// GitHub answered with an error (rate limit, no such release, ...) or the reply is not usable.
    Refused(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Offline => f.write_str("Can't reach GitHub."),
            Error::Refused(m) => f.write_str(m),
        }
    }
}

/// Client for the release list and downloads. `base` is `update::GITHUB_API` in release builds.
/// `local` is the debug-only test address; it is allowed as a download origin too. Release builds pass None.
pub struct GitHub {
    base: String,
    local: Option<String>,
    http: Client,
}

impl GitHub {
    pub fn new(base: &str, local: Option<String>) -> Result<Self, Error> {
        let base = base.trim().trim_end_matches('/').to_string();
        let policy_local = local.clone();
        let http = Client::builder()
            .user_agent("Airis-app")
            .connect_timeout(Duration::from_secs(10))
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > 5 {
                    attempt.error("too many redirects")
                } else if update::download_allowed(attempt.url().as_str(), policy_local.as_deref()) {
                    attempt.follow()
                } else {
                    attempt.error("redirect to an address that is not allowed")
                }
            }))
            .build()
            .map_err(|_| Error::Offline)?;
        Ok(GitHub { base, local, http })
    }

    /// Release list (GET /repos/jyc8369/Airis/releases). Errors are returned as-is; the caller decides they are quiet.
    pub async fn releases(&self) -> Result<Vec<Release>, Error> {
        let response = self
            .http
            .get(format!("{}{}", self.base, update::RELEASES_PATH))
            .header("Accept", "application/vnd.github+json")
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        let response = check(response)?;
        let value: Value = response
            .json()
            .await
            .map_err(|_| Error::Refused("Can't read GitHub's reply.".into()))?;
        Ok(update::parse_releases(&value))
    }

    /// Downloads a file of at most `max` bytes. Only https from GitHub (or the debug test address) is accepted.
    pub async fn download(&self, url: &str, max: u64) -> Result<Vec<u8>, Error> {
        if !update::download_allowed(url, self.local.as_deref()) {
            return Err(Error::Refused("The update address is not allowed.".into()));
        }
        let response = self
            .http
            .get(url)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(|_| Error::Offline)?;
        let response = check(response)?;
        if response.content_length().is_some_and(|n| n > max) {
            return Err(Error::Refused("The update file is too large.".into()));
        }
        let bytes = response.bytes().await.map_err(|_| Error::Offline)?;
        if bytes.len() as u64 > max {
            return Err(Error::Refused("The update file is too large.".into()));
        }
        Ok(bytes.to_vec())
    }
}

fn check(response: reqwest::Response) -> Result<reqwest::Response, Error> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::Refused("GitHub is limiting requests for now.".into()));
    }
    if status == StatusCode::NOT_FOUND {
        return Err(Error::Refused("GitHub has no releases to read.".into()));
    }
    Err(Error::Refused(format!("GitHub answered with status {}.", status.as_u16())))
}
