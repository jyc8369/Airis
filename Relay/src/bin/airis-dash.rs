//! Script-friendly HTTP client for dashboards.
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    time::Duration,
};

const HELP: &str = "airis-dash [--url URL] list | get ID | new ID TITLE | delete ID
  block ID BLOCK       layout JSON on stdin (create or arrange)
  remove ID BLOCK      remove block
  push ID BLOCK        value JSON on stdin (number, percent, sample, table, text)
  fail ID BLOCK MESSAGE
URL defaults to AIRIS_RELAY_URL. See Relay/API.md.";

fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn input() -> Result<Value, Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    io::stdin().take(262145).read_to_end(&mut bytes)?;
    if bytes.len() > 262144 {
        return Err("input exceeds 256 KiB".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}
#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("airis-dash: {e}");
        std::process::exit(1);
    }
}
async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|s| s == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let url = if args.first().is_some_and(|s| s == "--url") && args.len() >= 2 {
        args.drain(..2).nth(1).unwrap()
    } else {
        std::env::var("AIRIS_RELAY_URL")?
    };
    let base = "/v1/dashboards";
    let (method, path, body) = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => (Method::GET, base.to_owned(), None),
        ["get", d] if id(d) => (Method::GET, format!("{base}/{d}"), None),
        ["new", d, title] if id(d) => (
            Method::PUT,
            format!("{base}/{d}"),
            Some(json!({"title": title})),
        ),
        ["delete", d] if id(d) => (Method::DELETE, format!("{base}/{d}"), None),
        ["block", d, b] if id(d) && id(b) => (
            Method::PUT,
            format!("{base}/{d}/blocks/{b}"),
            Some(input()?),
        ),
        ["remove", d, b] if id(d) && id(b) => {
            (Method::DELETE, format!("{base}/{d}/blocks/{b}"), None)
        }
        ["push", d, b] if id(d) && id(b) => (
            Method::POST,
            format!("{base}/{d}/blocks/{b}/value"),
            Some(json!({"value": input()?})),
        ),
        ["fail", d, b, message] if id(d) && id(b) => (
            Method::POST,
            format!("{base}/{d}/blocks/{b}/value"),
            Some(json!({"error": message})),
        ),
        _ => return Err(HELP.into()),
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut request = client.request(method, format!("{}{path}", url.trim_end_matches('/')));
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(format!("{status}: {body}").into());
    }
    if !body.is_empty() {
        println!("{body}");
    }
    Ok(())
}
