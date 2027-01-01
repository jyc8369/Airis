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
            "description": "Capture the visible viewport of a tab as a PNG. The image is in CSS pixels: pixel (px, py) is viewport coordinate (px, py), the same space as click x and y, whatever the display scale. light=true turns dark mode off just for the capture.",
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
            "name": "click",
            "description": "Click an element by ref (from read; it is scrolled into view, and refused if invisible or covered) or at x, y in CSS pixels of the viewport, the same space as screenshot pixels. A click that opens a JavaScript dialog returns with dialog_open true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"] },
                    "count": { "type": "integer", "enum": [1, 2] }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "type",
            "description": "Type text (any Unicode, Korean included) into the focused element, or into ref after focusing it. clear replaces the current value, submit presses Enter afterwards. Newlines become Enter presses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string" },
                    "text": { "type": "string" },
                    "clear": { "type": "boolean" },
                    "submit": { "type": "boolean" }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        },
        {
            "name": "key",
            "description": "Press one key or chord in the tab, e.g. Enter, Tab, Escape, Backspace, ArrowDown, PageDown, Control+a, Shift+Tab.",
            "inputSchema": {
                "type": "object",
                "properties": { "tab_id": { "type": "integer" }, "key": { "type": "string" } },
                "required": ["key"],
                "additionalProperties": false
            }
        },
        {
            "name": "scroll",
            "description": "With ref only: scroll that element into view. With direction: scroll by amount CSS pixels (default 600) at ref or the viewport centre. Returns the resulting scroll position.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string" },
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "amount": { "type": "number" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "select",
            "description": "Choose an option of a native select element by its value, or by its visible label.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "ref": { "type": "string" },
                    "value": { "type": "string" }
                },
                "required": ["ref", "value"],
                "additionalProperties": false
            }
        },
        {
            "name": "wait",
            "description": "Wait until the visible text of the tab contains text, no longer contains gone, or ms milliseconds have passed. Give exactly one of them. timeout_ms (default 10000, max 30000) applies to text and gone.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer" },
                    "text": { "type": "string" },
                    "gone": { "type": "string" },
                    "ms": { "type": "integer" },
                    "timeout_ms": { "type": "integer" }
                },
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
        "status" | "tabs" | "navigate" | "read" | "screenshot" | "darkmode" | "click" | "type" | "key" | "scroll" | "select" | "wait" | "update" => {}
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
        "click" => {
            let has_ref = has("ref");
            let has_xy = has("x") || has("y");
            if has_ref == has_xy {
                return Err(bad("give exactly one of ref or x and y"));
            }
            if has_ref && !args["ref"].is_string() {
                return Err(bad("ref must be a string"));
            }
            if has_xy && !(args.get("x").is_some_and(Value::is_number) && args.get("y").is_some_and(Value::is_number)) {
                return Err(bad("x and y must be numbers"));
            }
            if args.get("button").is_some_and(|v| !matches!(v.as_str(), Some("left" | "right" | "middle"))) {
                return Err(bad("button must be left, right or middle"));
            }
            if args.get("count").is_some_and(|v| !matches!(v.as_u64(), Some(1 | 2))) {
                return Err(bad("count must be 1 or 2"));
            }
            Ok(())
        }
        "type" => {
            if !args["text"].is_string() {
                return Err(bad("text is required and must be a string"));
            }
            if has("ref") && !args["ref"].is_string() {
                return Err(bad("ref must be a string"));
            }
            if args.get("clear").is_some_and(|v| !v.is_boolean()) || args.get("submit").is_some_and(|v| !v.is_boolean()) {
                return Err(bad("clear and submit must be true or false"));
            }
            Ok(())
        }
        "key" => {
            if !args["key"].is_string() {
                return Err(bad("key is required and must be a string"));
            }
            Ok(())
        }
        "scroll" => {
            if has("ref") && !args["ref"].is_string() {
                return Err(bad("ref must be a string"));
            }
            let direction = args.get("direction");
            if direction.is_some_and(|v| !matches!(v.as_str(), Some("up" | "down" | "left" | "right"))) {
                return Err(bad("direction must be up, down, left or right"));
            }
            if direction.is_none() && !has("ref") {
                return Err(bad("scroll needs ref or direction"));
            }
            if args.get("amount").is_some_and(|v| !v.as_f64().is_some_and(|n| n >= 0.0)) {
                return Err(bad("amount must be a number of CSS pixels, 0 or more"));
            }
            Ok(())
        }
        "select" => {
            if !args["ref"].is_string() {
                return Err(bad("ref is required and must be a string"));
            }
            if !args["value"].is_string() {
                return Err(bad("value is required and must be a string"));
            }
            Ok(())
        }
        "wait" => {
            let given = ["text", "gone", "ms"].iter().filter(|k| has(k)).count();
            if given != 1 {
                return Err(bad("give exactly one of text, gone or ms"));
            }
            for key in ["text", "gone"] {
                if has(key) && !args[key].is_string() {
                    return Err(bad(&format!("{key} must be a string")));
                }
            }
            if has("ms") && !args["ms"].as_u64().is_some_and(|n| n <= 30000) {
                return Err(bad("ms must be 0 to 30000"));
            }
            if args.get("timeout_ms").is_some_and(|t| !t.as_u64().is_some_and(|n| (1..=30000).contains(&n))) {
                return Err(bad("timeout_ms must be 1 to 30000"));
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{tool_definitions, validate};

    fn ok(name: &str, args: serde_json::Value) {
        assert!(validate(name, &args).is_ok(), "{name} {args} should pass");
    }

    fn bad(name: &str, args: serde_json::Value) {
        let err = validate(name, &args).expect_err(&format!("{name} {args} should fail"));
        assert_eq!(err.code, "BAD_REQUEST");
    }

    #[test]
    fn click_takes_ref_or_xy_exactly_one() {
        ok("click", json!({ "ref": "12" }));
        ok("click", json!({ "x": 10, "y": 20.5, "button": "right", "count": 2 }));
        bad("click", json!({}));
        bad("click", json!({ "ref": "12", "x": 1, "y": 1 }));
        bad("click", json!({ "x": 1 }));
        bad("click", json!({ "ref": 12 }));
        bad("click", json!({ "x": 1, "y": 1, "button": "wheel" }));
        bad("click", json!({ "x": 1, "y": 1, "count": 3 }));
    }

    #[test]
    fn type_key_select_need_their_strings() {
        ok("type", json!({ "text": "안녕", "clear": true, "submit": false }));
        bad("type", json!({}));
        bad("type", json!({ "text": "x", "clear": "yes" }));
        bad("type", json!({ "text": "x", "ref": 3 }));
        ok("key", json!({ "key": "Control+a" }));
        bad("key", json!({}));
        ok("select", json!({ "ref": "5", "value": "banana" }));
        bad("select", json!({ "ref": "5" }));
    }

    #[test]
    fn scroll_needs_ref_or_direction() {
        ok("scroll", json!({ "ref": "9" }));
        ok("scroll", json!({ "direction": "down", "amount": 300 }));
        bad("scroll", json!({}));
        bad("scroll", json!({ "direction": "diagonal" }));
        bad("scroll", json!({ "direction": "up", "amount": -1 }));
    }

    #[test]
    fn wait_takes_exactly_one_condition() {
        ok("wait", json!({ "text": "도착" }));
        ok("wait", json!({ "gone": "사라짐", "timeout_ms": 30000 }));
        ok("wait", json!({ "ms": 0 }));
        bad("wait", json!({}));
        bad("wait", json!({ "text": "a", "ms": 5 }));
        bad("wait", json!({ "text": "a", "timeout_ms": 30001 }));
        bad("wait", json!({ "ms": 30001 }));
    }

    #[test]
    fn definitions_list_every_stage_2_tool() {
        let defs = tool_definitions();
        let names: Vec<&str> = defs.as_array().expect("array").iter().filter_map(|t| t["name"].as_str()).collect();
        for name in ["click", "type", "key", "scroll", "select", "wait"] {
            assert!(names.contains(&name), "{name} missing");
        }
    }
}
