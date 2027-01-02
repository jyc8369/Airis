//! Schedule one-shot prompts in the current conversation.
use reqwest::Method;
use serde_json::json;

const HELP: &str = "airis-schedule add --in SECONDS PROMPT
airis-schedule add --at UNIX_SECONDS PROMPT
airis-schedule list
airis-schedule cancel ID
Requires AIRIS_RELAY_URL and AIRIS_CONVERSATION_ID (set by Relay).";

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("airis-schedule: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] {
        println!("{HELP}");
        return Ok(());
    }
    let url = std::env::var("AIRIS_RELAY_URL")?;
    let id: u64 = std::env::var("AIRIS_CONVERSATION_ID")?.parse()?;
    let base = format!(
        "{}/v1/conversations/{id}/schedules",
        url.trim_end_matches('/')
    );
    let (method, path, body) = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => (Method::GET, base, None),
        ["add", "--in", seconds, prompt] => (
            Method::POST,
            base,
            Some(json!({"delay_seconds": seconds.parse::<u64>()?, "text": prompt})),
        ),
        ["add", "--at", seconds, prompt] => (
            Method::POST,
            base,
            Some(
                json!({"at": seconds.parse::<u64>()?.checked_mul(1000).ok_or("time overflow")?, "text": prompt}),
            ),
        ),
        ["cancel", sid]
            if sid.starts_with("schedule:")
                && sid[9..].bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            (Method::DELETE, format!("{base}/{sid}"), None)
        }
        _ => return Err(HELP.into()),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let mut request = client.request(method, path);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(format!("{status}: {body}").into());
    }
    println!("{body}");
    Ok(())
}
