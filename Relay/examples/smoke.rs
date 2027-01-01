//! Runs the three real CLIs under the conversation manager. Usage: cargo run --example smoke [work folder]
//! The work folder is chosen from the argument, then `AIRIS_RELAY_CWD`, then the current folder, in that order.
use airis_relay::adapter::Event;
use airis_relay::sessions::{Engine, Manager, Options, Update, adapters};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::Receiver;
use airis_relay::sessions::Notice;

async fn done(rx: &mut Receiver<Notice>, id: u64, secs: u64) -> String {
    let t = Instant::now();
    loop {
        let n = match tokio::time::timeout(Duration::from_secs(secs), rx.recv()).await {
            Ok(Ok(n)) => n,
            other => return format!("no result: {other:?}"),
        };
        if n.id != id { continue }
        if let Update::Event(Event::Done(d)) = n.update {
            let tail: String = d.text.chars().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
            return format!("{:.1}s ok={} stopped={} err={:?} model={:?} effort={:?} ctx={:?} | {tail}",
                t.elapsed().as_secs_f32(), d.ok, d.stopped, d.error, d.model, d.effort, d.context);
        }
    }
}

fn sleeping(n: u32) -> bool {
    std::process::Command::new("pgrep").args(["-f", &format!("sleep {n}$")]).output().is_ok_and(|o| o.status.success())
}

#[tokio::main]
async fn main() {
    let dir = std::env::temp_dir().join(format!("airis-smoke-{}", std::process::id()));
    let cwd = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os("AIRIS_RELAY_CWD").filter(|v| !v.is_empty()))
        .map_or_else(|| std::env::current_dir().expect("cwd"), std::path::PathBuf::from);
    let m = Manager::open(Options::new(&dir, cwd), adapters()).expect("open");
    let mut rx = m.subscribe().expect("subscribe");
    let mut ids = Vec::new();
    for (i, engine) in [Engine::Claude, Engine::Codex, Engine::Grok].into_iter().enumerate() {
        let id = m.create(engine, None, None, None).await.expect("create").id;
        ids.push(id);
        m.send(id, "1+1? 숫자만").await.expect("send");
        println!("{i} first  {}", done(&mut rx, id, 180).await);
        m.send(id, "셸에서 `sleep 15`를 앞에서 실행하고 끝나면 \"끝\"이라고만 답해.").await.expect("send");
        tokio::time::sleep(Duration::from_secs(8)).await;
        m.send(id, "추가: 답 끝에 \"바나나\"도 붙여.").await.expect("steer");
        println!("{i} steer  {}", done(&mut rx, id, 120).await);
        let n = 47 + i as u32;
        m.send(id, format!("셸에서 `sleep {n}`을 앞에서 실행해.")).await.expect("send");
        for _ in 0..120 { if sleeping(n) { break } tokio::time::sleep(Duration::from_millis(500)).await }
        let was = sleeping(n);
        m.interrupt(id).await.expect("interrupt");
        println!("{i} stop   {}", done(&mut rx, id, 40).await);
        tokio::time::sleep(Duration::from_secs(3)).await;
        println!("{i} command ran={was} left={}", sleeping(n));
        m.send(id, "내가 맨 처음에 뭘 물었지? 한 줄").await.expect("send");
        println!("{i} after  {}", done(&mut rx, id, 180).await);
    }
    m.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
