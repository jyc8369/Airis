//! Dashboards (/v1/dashboards). The replies are passed on as data; the screen validates them and draws them as plain text.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::Error;

/// Block layout as the relay takes it (PUT .../blocks/{block}). Values are never part of it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Layout {
    pub title: String,
    pub kind: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub stale_after_ms: u64,
}

/// Result the screen draws. status: ready | missing | offline | error
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct View {
    pub status: &'static str,
    pub message: Option<String>,
    pub data: Value,
}

/// Converts one server result into a screen result. "missing" means an older server (the list) or a deleted dashboard.
pub fn view(result: Result<Value, Error>) -> View {
    let (status, message, data) = match result {
        Ok(data) => ("ready", None, data),
        Err(Error::Missing) => ("missing", None, Value::Null),
        Err(Error::Offline) => ("offline", Some(Error::Offline.to_string()), Value::Null),
        Err(other) => ("error", Some(other.to_string()), Value::Null),
    };
    View { status, message, data }
}
