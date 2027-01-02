//! `airis-board`: lets agents read and draw on the relay's whiteboards. It only talks HTTP to the relay (the Boards section of `API.md`).
//! The URL comes from `--url` or `AIRIS_RELAY_URL`. Exit status: 0 done, 1 failed (message on stderr), 2 used wrongly.
use std::io::{self, Read};
use std::process::ExitCode;
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

/// Writes retry this many times on a 409 (the board changed under us).
const TRIES: usize = 5;

const HELP: &str = "\
airis-board - read and draw on the Airis relay's whiteboards.

Usage:
  airis-board [--url URL] list                     id, rev, updated and title of each board, tab-separated
  airis-board [--url URL] get <board-id>           the board as JSON
  airis-board [--url URL] new <title>             create a board; prints its id
  airis-board [--url URL] add <board-id>           read elements from stdin and draw them
  airis-board [--url URL] remove <board-id> <element-id>...

The relay URL is --url, or else the AIRIS_RELAY_URL environment variable (for example http://100.64.0.1:PORT).

Element format, for `add` (stdin is a JSON array of elements, or one element object):
  Every element has:
    \"id\"     1-64 characters of A-Z a-z 0-9 _ -, unique on the board
    \"type\"   rect | ellipse | line | arrow | path | text | note
    \"color\"  optional: default | red | orange | yellow | green | blue | purple
  rect, ellipse, text, note: \"x\", \"y\", \"w\", \"h\" (numbers, at most 1000000 in size), and optional \"text\" (up to 4000 characters;
    the label of a shape, or the content of a text or note).
  line, arrow: \"points\" with exactly 2 [x, y] pairs.
  path: \"points\" with 2 to 2000 [x, y] pairs.
  Coordinates are absolute board coordinates. Elements are drawn in array order. Unknown fields are refused.
  `add` replaces an element whose id is already on the board, and appends the others.

Example (add a box, a note and an arrow to board BOARD):
  echo '[{\"id\":\"box1\",\"type\":\"rect\",\"x\":40,\"y\":40,\"w\":200,\"h\":100,\"text\":\"Start\",\"color\":\"blue\"},
         {\"id\":\"note1\",\"type\":\"note\",\"x\":300,\"y\":40,\"w\":160,\"h\":100,\"text\":\"Check the cache\"},
         {\"id\":\"arr1\",\"type\":\"arrow\",\"points\":[[240,90],[300,90]],\"color\":\"red\"}]' \\
    | airis-board --url \"$AIRIS_RELAY_URL\" add BOARD

Limits: 200 boards, 2000 elements and 1 MiB per board.
";

#[derive(Debug)]
enum Failure {
    /// Wrong arguments. Exit status 2.
    Usage(String),
    /// The command could not be done. Exit status 1.
    Failed(String),
}

type Outcome<T = String> = Result<T, Failure>;

fn failed<T>(message: impl Into<String>) -> Outcome<T> {
    Err(Failure::Failed(message.into()))
}

/// One HTTP client for the relay. The base URL has no trailing slash.
struct Relay {
    base: String,
    http: reqwest::Client,
}

impl Relay {
    /// The status and the body as JSON (`Null` when the body is not JSON).
    async fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Outcome<(StatusCode, Value)> {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(e) => return failed(format!("could not reach the relay at {}: {e}", self.base)),
        };
        let status = response.status();
        let text = match response.text().await {
            Ok(text) => text,
            Err(e) => return failed(format!("could not read the relay's reply: {e}")),
        };
        Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    /// The body when the status is success; otherwise the relay's error code and message.
    async fn get_ok(&self, method: Method, path: &str, body: Option<&Value>) -> Outcome<Value> {
        let (status, value) = self.call(method, path, body).await?;
        ok(status, value)
    }
}

fn ok(status: StatusCode, value: Value) -> Outcome<Value> {
    if status.is_success() {
        return Ok(value);
    }
    let code = value["error"].as_str().unwrap_or("error");
    let message = value["message"].as_str().unwrap_or("the relay gave no message");
    failed(format!("{code} ({status}): {message}"))
}

/// Reads the board, applies `change` to its elements, and writes them back with the rev that was read. On 409 it starts again.
/// Returns the new rev and the number of elements.
async fn edit(relay: &Relay, id: &str, change: impl Fn(&mut Vec<Value>) -> Outcome<()>) -> Outcome<(u64, usize)> {
    let path = format!("/v1/boards/{id}");
    for attempt in 0..TRIES {
        let board = relay.get_ok(Method::GET, &path, None).await?;
        let Some(rev) = board["rev"].as_u64() else { return failed("the relay sent a board without a rev") };
        let mut elements = board["elements"].as_array().cloned().unwrap_or_default();
        change(&mut elements)?;
        let count = elements.len();
        let body = json!({"rev": rev, "elements": elements});
        let (status, value) = relay.call(Method::PUT, &path, Some(&body)).await?;
        if status == StatusCode::CONFLICT && attempt + 1 < TRIES {
            tokio::time::sleep(Duration::from_millis(100 * (attempt as u64 + 1))).await;
            continue;
        }
        let saved = ok(status, value)?;
        return Ok((saved["rev"].as_u64().unwrap_or(rev + 1), count));
    }
    failed(format!("the board kept changing; gave up after {TRIES} tries"))
}

/// The elements given on stdin: a JSON array, or one element object.
fn elements_from(text: &str) -> Outcome<Vec<Value>> {
    let value: Value = serde_json::from_str(text).map_err(|e| Failure::Failed(format!("stdin is not JSON: {e}")))?;
    let elements = match value {
        Value::Array(items) => items,
        object @ Value::Object(_) => vec![object],
        _ => return failed("stdin must be a JSON array of elements, or one element object"),
    };
    if elements.is_empty() {
        return failed("stdin has no elements");
    }
    Ok(elements)
}

/// Replaces elements with the same id in place; appends the others.
fn merge(elements: &mut Vec<Value>, new: &[Value]) {
    for item in new {
        match elements.iter().position(|e| e["id"] == item["id"]) {
            Some(index) => elements[index] = item.clone(),
            None => elements.push(item.clone()),
        }
    }
}

async fn list(relay: &Relay) -> Outcome {
    let boards = relay.get_ok(Method::GET, "/v1/boards", None).await?;
    let lines: Vec<String> = boards
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|b| {
            format!("{}\t{}\t{}\t{}", b["id"].as_str().unwrap_or(""), b["rev"], b["updated"], b["title"].as_str().unwrap_or(""))
        })
        .collect();
    Ok(lines.join("\n"))
}

async fn get(relay: &Relay, id: &str) -> Outcome {
    let board = relay.get_ok(Method::GET, &format!("/v1/boards/{id}"), None).await?;
    serde_json::to_string_pretty(&board).map_err(|e| Failure::Failed(e.to_string()))
}

async fn new(relay: &Relay, title: &str) -> Outcome {
    let board = relay.get_ok(Method::POST, "/v1/boards", Some(&json!({"title": title}))).await?;
    Ok(board["id"].as_str().unwrap_or("").to_string())
}

async fn add(relay: &Relay, id: &str, stdin: &str) -> Outcome {
    let new_elements = elements_from(stdin)?;
    let (rev, count) = edit(relay, id, |elements| {
        merge(elements, &new_elements);
        Ok(())
    })
    .await?;
    Ok(format!("added {} element(s); board rev {rev}, {count} elements", new_elements.len()))
}

async fn remove(relay: &Relay, id: &str, element_ids: &[String]) -> Outcome {
    let (rev, count) = edit(relay, id, |elements| {
        for wanted in element_ids {
            if !elements.iter().any(|e| e["id"].as_str() == Some(wanted.as_str())) {
                return failed(format!("no element with id \"{wanted}\" on the board; nothing was removed"));
            }
        }
        elements.retain(|e| !element_ids.iter().any(|w| e["id"].as_str() == Some(w.as_str())));
        Ok(())
    })
    .await?;
    Ok(format!("removed {} element(s); board rev {rev}, {count} elements", element_ids.len()))
}

/// Parsed command line.
#[derive(Debug, Default, PartialEq)]
struct Args {
    url: Option<String>,
    help: bool,
    words: Vec<String>,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Outcome<Args> {
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => parsed.help = true,
            "--url" => match args.next() {
                Some(url) => parsed.url = Some(url),
                None => return Err(Failure::Usage("--url needs a value".into())),
            },
            _ if arg.starts_with("--url=") => parsed.url = Some(arg["--url=".len()..].to_string()),
            _ if arg.starts_with('-') && arg.len() > 1 => return Err(Failure::Usage(format!("unknown option {arg}"))),
            _ => parsed.words.push(arg),
        }
    }
    Ok(parsed)
}

/// `http://` or `https://` URL, without a trailing slash.
fn base_url(given: Option<String>, env: Option<String>) -> Outcome<String> {
    let url = given
        .or(env)
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| Failure::Usage("no relay URL: give --url or set AIRIS_RELAY_URL".into()))?;
    let url = url.trim().trim_end_matches('/').to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(Failure::Usage(format!("the relay URL must start with http:// or https://: {url}")));
    }
    Ok(url)
}

fn usage_error<T>(message: impl Into<String>) -> Outcome<T> {
    Err(Failure::Usage(message.into()))
}

async fn run(args: Vec<String>) -> Outcome {
    let parsed = parse_args(args)?;
    if parsed.help {
        return Ok(HELP.to_string());
    }
    let mut words = parsed.words.into_iter();
    let Some(command) = words.next() else {
        return usage_error("no command given");
    };
    let rest: Vec<String> = words.collect();
    let url = base_url(parsed.url, std::env::var("AIRIS_RELAY_URL").ok())?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| Failure::Failed(format!("could not start the HTTP client: {e}")))?;
    let relay = Relay { base: url, http };
    match (command.as_str(), rest.as_slice()) {
        ("list", []) => list(&relay).await,
        ("get", [id]) => get(&relay, id).await,
        ("new", [_, ..]) => new(&relay, &rest.join(" ")).await,
        ("add", [id]) => {
            let mut stdin = String::new();
            io::stdin().read_to_string(&mut stdin).map_err(|e| Failure::Failed(format!("could not read stdin: {e}")))?;
            add(&relay, id, &stdin).await
        }
        ("remove", [id, element_ids @ ..]) if !element_ids.is_empty() => remove(&relay, id, element_ids).await,
        ("list" | "get" | "new" | "add" | "remove", _) => usage_error(format!("wrong arguments for {command}")),
        _ => usage_error(format!("unknown command {command}")),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()).await {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
            ExitCode::SUCCESS
        }
        Err(Failure::Usage(message)) => {
            eprintln!("airis-board: {message}\nTry `airis-board --help`.");
            ExitCode::from(2)
        }
        Err(Failure::Failed(message)) => {
            eprintln!("airis-board: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_replaces_same_id_and_appends_the_rest() {
        let mut elements = vec![json!({"id": "a", "type": "rect"}), json!({"id": "b", "type": "note"})];
        let new = vec![json!({"id": "b", "type": "text"}), json!({"id": "c", "type": "ellipse"})];
        merge(&mut elements, &new);
        assert_eq!(
            elements,
            vec![json!({"id": "a", "type": "rect"}), json!({"id": "b", "type": "text"}), json!({"id": "c", "type": "ellipse"})]
        );
    }

    #[test]
    fn stdin_accepts_an_array_or_one_object() {
        assert_eq!(elements_from(r#"[{"id":"a"}]"#).unwrap().len(), 1);
        assert_eq!(elements_from(r#"{"id":"a"}"#).unwrap().len(), 1);
        assert!(matches!(elements_from("[]"), Err(Failure::Failed(_))));
        assert!(matches!(elements_from("3"), Err(Failure::Failed(_))));
        assert!(matches!(elements_from("nope"), Err(Failure::Failed(_))));
    }

    #[test]
    fn url_comes_from_flag_or_environment_and_must_be_http() {
        assert_eq!(base_url(Some("http://h:1/".into()), None).unwrap(), "http://h:1");
        assert_eq!(base_url(None, Some("https://h".into())).unwrap(), "https://h");
        assert!(matches!(base_url(None, None), Err(Failure::Usage(_))));
        assert!(matches!(base_url(Some("ftp://h".into()), None), Err(Failure::Usage(_))));
    }

    #[test]
    fn arguments_are_parsed_in_any_order() {
        let parsed = parse_args(["get", "--url=http://h", "abc"].map(String::from)).unwrap();
        assert_eq!(parsed, Args { url: Some("http://h".into()), help: false, words: vec!["get".into(), "abc".into()] });
        assert!(matches!(parse_args(["--bogus".to_string()]), Err(Failure::Usage(_))));
        assert!(matches!(parse_args(["--url".to_string()]), Err(Failure::Usage(_))));
    }
}
