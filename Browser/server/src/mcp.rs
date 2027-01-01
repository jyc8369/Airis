//! MCP tools. `status` and `update` are answered here; the rest are forwarded to the host.

use serde_json::{Value, json};

use crate::app::{PROTOCOL, Shared};
use crate::hub::ToolError;
use crate::package;

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "status",
            "description": "Connection state of the browser host and extension. Works without a connected host.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "tabs",
            "description": "List, open, close or activate browser tabs. Any tool accepts any tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "open", "close", "activate"] },
                    "tab_id": { "type": "integer" },
                    "url": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "navigate",
            "description": "Load a URL in a tab, or go back, forward or reload. Give exactly one of url or action.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "url": { "type": "string" },
                    "action": { "type": "string", "enum": ["back", "forward", "reload"] }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "read",
            "description": "Read a tab: URL, title, visible text and interactive elements with refs.",
            "inputSchema": {
                "type": "object",
                "properties": { "tab_id": { "type": "integer" } },
                "additionalProperties": false
            }
        },
        {
            "name": "screenshot",
            "description": "Capture a tab as a PNG image. light=true turns dark mode off just for the capture.",
            "inputSchema": {
                "type": "object",
                "properties": { "tab_id": { "type": "integer" }, "light": { "type": "boolean" } },
                "additionalProperties": false
            }
        },
        {
            "name": "darkmode",
            "description": "Read or switch the built-in dark mode, everywhere (scope all, default) or for the tab's site (scope site).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "action": { "type": "string", "enum": ["on", "off", "status"] },
                    "scope": { "type": "string", "enum": ["site", "all"] }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "update",
            "description": "Push the extension folder from the server to the browser host, which replaces the extension and reloads it.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }
    ])
}

/// Run a tools/call. Unknown tool names are JSON-RPC errors; tool failures are `isError` results.
pub async fn call_tool(state: &Shared, session: &str, name: &str, arguments: Value) -> Result<Value, (i64, String)> {
    match name {
        "status" | "tabs" | "navigate" | "read" | "screenshot" | "darkmode" | "update" => {}
        _ => return Err((-32602, format!("unknown tool: {name}"))),
    }
    let outcome = match name {
        "status" => {
            let status = state.hub.status().await;
            Ok(json!({
                "connected": status.connected,
                "protocol": PROTOCOL,
                "host_version": status.host_version,
                "extension_version": status.extension_version,
            }))
        }
        "update" => update(state, session).await,
        _ => match validate(name, &arguments) {
            Err(e) => Err(e),
            Ok(()) => state.hub.call(session, name, arguments).await,
        },
    };
    Ok(match outcome {
        Ok(result) => success(name, result),
        Err(error) => failure(&error),
    })
}

async fn update(state: &Shared, session: &str) -> Result<Value, ToolError> {
    let Some(dir) = state.extension_dir.clone() else {
        return Err(ToolError::new("UPDATE_FAILED", "AIRIS_BROWSER_EXTENSION_DIR is not set"));
    };
    let package = tokio::task::spawn_blocking(move || package::build(&dir))
        .await
        .map_err(|e| ToolError::new("INTERNAL", e.to_string()))?
        .map_err(|e| ToolError::new("UPDATE_FAILED", e))?;
    state.hub.call(session, "update", json!({ "package": package })).await
}

/// Argument checks the server does before forwarding. Bad arguments are `BAD_REQUEST`.
fn validate(name: &str, args: &Value) -> Result<(), ToolError> {
    let bad = |m: &str| ToolError::new("BAD_REQUEST", m);
    if !args.is_object() {
        return Err(bad("arguments must be an object"));
    }
    if let Some(tab) = args.get("tab_id")
        && !tab.is_i64()
        && !tab.is_u64()
    {
        return Err(bad("tab_id must be an integer"));
    }
    let has = |k: &str| args.get(k).is_some_and(|v| !v.is_null());
    match name {
        "tabs" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
            match action {
                "list" => Ok(()),
                "open" => Ok(()),
                "close" | "activate" => {
                    if has("tab_id") {
                        Ok(())
                    } else {
                        Err(bad("tab_id is required for close and activate"))
                    }
                }
                _ => Err(bad("action must be list, open, close or activate")),
            }
        }
        "navigate" => {
            if has("url") == has("action") {
                return Err(bad("give exactly one of url or action"));
            }
            if has("action") {
                let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
                if !matches!(action, "back" | "forward" | "reload") {
                    return Err(bad("action must be back, forward or reload"));
                }
            }
            Ok(())
        }
        "screenshot" => {
            if args.get("light").is_some_and(|v| !v.is_boolean()) {
                return Err(bad("light must be true or false"));
            }
            Ok(())
        }
        "darkmode" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
            if !matches!(action, "on" | "off" | "status") {
                return Err(bad("action must be on, off or status"));
            }
            if args.get("scope").is_some_and(|v| !matches!(v.as_str(), Some("site" | "all"))) {
                return Err(bad("scope must be site or all"));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn success(name: &str, result: Value) -> Value {
    if name == "screenshot"
        && let (Some(data), Some(mime)) = (result.get("data").and_then(Value::as_str), result.get("mime").and_then(Value::as_str))
    {
        return json!({ "content": [{ "type": "image", "data": data, "mimeType": mime }], "isError": false });
    }
    json!({ "content": [{ "type": "text", "text": result.to_string() }], "isError": false })
}

fn failure(error: &ToolError) -> Value {
    json!({
        "content": [{ "type": "text", "text": format!("{}: {}", error.code, error.message) }],
        "isError": true
    })
}
