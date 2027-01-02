use airis_core::api::{Api, Error};
use airis_core::dashboard::{Layout, view};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Answers one request with the given status and body, and returns the request as received.
async fn one(status: &'static str, body: &'static str) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let n = socket.read(&mut buffer).await.unwrap();
            got.extend_from_slice(&buffer[..n]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some((head, sent)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                    .unwrap_or(0);
                if sent.len() >= length || n == 0 {
                    break;
                }
            }
        }
        let reply = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        socket.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&got).to_string()
    });
    (server, task)
}

fn layout() -> Layout {
    Layout { title: "Done".into(), kind: "progress".into(), x: 1, y: 2, w: 3, h: 4, stale_after_ms: 5000 }
}

#[tokio::test]
async fn reads_the_list_and_tells_an_older_server_apart() {
    let (server, task) = one("200 OK", r#"[{"id":"a","title":"A","rev":1}]"#).await;
    let got = view(Api::new(&server).unwrap().dashboards().await);
    assert_eq!((got.status, got.data[0]["id"].clone()), ("ready", json!("a")));
    assert!(task.await.unwrap().starts_with("GET /v1/dashboards HTTP/1.1"));

    let (server, _task) = one("404 Not Found", "{}").await;
    assert_eq!(view(Api::new(&server).unwrap().dashboards().await).status, "missing");
    assert_eq!(view(Err(Error::Offline)).status, "offline");
}

#[tokio::test]
async fn arranging_sends_the_whole_layout_and_accepts_no_content() {
    let (server, task) = one("204 No Content", "").await;
    Api::new(&server).unwrap().dashboard_layout("d1", "b_2", &layout()).await.unwrap();
    let request = task.await.unwrap();
    assert!(request.starts_with("PUT /v1/dashboards/d1/blocks/b_2 HTTP/1.1"), "{request}");
    let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body, json!({"title":"Done","kind":"progress","x":1,"y":2,"w":3,"h":4,"stale_after_ms":5000}));

    let (server, task) = one("204 No Content", "").await;
    Api::new(&server).unwrap().dashboard_delete_block("d1", "b_2").await.unwrap();
    assert!(task.await.unwrap().starts_with("DELETE /v1/dashboards/d1/blocks/b_2 HTTP/1.1"));
}

#[tokio::test]
async fn ids_that_would_change_the_path_are_refused() {
    let api = Api::new("http://127.0.0.1:1").unwrap();
    for bad in ["", "..", "a/b", "a?b", "a%2f"] {
        assert!(matches!(api.dashboard(bad).await, Err(Error::Refused(_))), "{bad}");
        assert!(matches!(api.dashboard_delete_block("d", bad).await, Err(Error::Refused(_))), "{bad}");
    }
}
