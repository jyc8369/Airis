//! Delegate jobs (GET /v1/agents). Converts the response into the shape the Agents tab uses directly.
//! The server never sends prompts, commands, logs or messages, so none are read here either.
use serde::Serialize;
use serde_json::Value;

use crate::api::Error;

/// One delegate job as the board shows it. `state` is the server's word, as sent.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub task_id: String,
    pub agent: String,
    pub model: Option<String>,
    pub state: String,
    /// The job's folder (the last two parts, as the server sends it). None when the server does not send one.
    pub workdir: Option<String>,
    pub depends_on: Vec<String>,
    pub depth: u64,
    /// Epoch milliseconds.
    pub created: i64,
    /// Epoch milliseconds.
    pub updated: i64,
}

/// Result the screen draws. status: ready | unavailable | old | offline | error
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct View {
    pub status: &'static str,
    pub message: Option<String>,
    pub jobs: Vec<Job>,
}

fn text(row: &Value, key: &str) -> Option<String> {
    row.get(key)?.as_str().map(str::to_string)
}

/// Converts one job. None if its id, agent or state is missing or not text; such a job is left out.
pub fn job(row: &Value) -> Option<Job> {
    let depends_on = row
        .get("depends_on")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(Job {
        id: text(row, "id")?,
        task_id: text(row, "task_id").unwrap_or_default(),
        agent: text(row, "agent")?,
        model: text(row, "model").filter(|m| !m.is_empty()),
        state: text(row, "state")?,
        workdir: text(row, "workdir").filter(|w| !w.is_empty()),
        depends_on,
        depth: row.get("depth").and_then(Value::as_u64).unwrap_or(0),
        created: row.get("created").and_then(Value::as_i64).unwrap_or(0),
        updated: row.get("updated").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// Reads the reply: whether the daemon answered (`available`) and the jobs. None if there is no `jobs` list.
pub fn parse(value: &Value) -> Option<(bool, Vec<Job>)> {
    let list = value.get("jobs")?.as_array()?;
    let available = value.get("available").and_then(Value::as_bool).unwrap_or(false);
    Some((available, list.iter().filter_map(job).collect()))
}

/// Converts one server result into a screen result.
pub fn view(result: Result<Value, Error>) -> View {
    match result {
        Ok(value) => match parse(&value) {
            Some((true, jobs)) => View {
                status: "ready",
                message: None,
                jobs,
            },
            Some((false, _)) => View {
                status: "unavailable",
                message: Some("The delegate daemon is not answering.".into()),
                jobs: vec![],
            },
            None => View {
                status: "error",
                message: Some("Can't read the agents reply.".into()),
                jobs: vec![],
            },
        },
        Err(Error::Missing) => View {
            status: "old",
            message: Some("This server does not list delegate jobs. Update the server.".into()),
            jobs: vec![],
        },
        Err(Error::Offline) => View {
            status: "offline",
            message: Some(Error::Offline.to_string()),
            jobs: vec![],
        },
        Err(other) => View {
            status: "error",
            message: Some(other.to_string()),
            jobs: vec![],
        },
    }
}
