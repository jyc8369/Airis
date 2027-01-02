//! The real sending command with a fake adapter and an ephemeral loopback relay.
use airis_relay::adapter::{Done, Event, Handle};
use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Engine, Manager, Options, Starter, Update};
use std::{net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::sync::{mpsc, watch};

#[tokio::test]
async fn sends_local_file_and_refuses_restricted_paths() {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("send-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bind = listener.local_addr().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let starter: Starter = Arc::new(move |_, config| {
        let tx = tx.clone();
        Box::pin(async move {
            let (commands, mut input) = mpsc::unbounded_channel();
            let (out, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                input.recv().await.unwrap();
                out.send(Event::TurnStarted).unwrap();
                tx.send((config.send.unwrap(), out)).unwrap();
                std::future::pending::<()>().await;
            });
            Ok(Handle { commands, events })
        })
    });
    let mut options = Options::new(dir.join("state"), &dir);
    options.relay_url = Some(format!("http://{bind}"));
    let manager = Manager::open(options, starter).unwrap();
    let id = manager
        .create(Engine::Claude, None, None, None)
        .await
        .unwrap()
        .id;
    let mut notices = manager.subscribe().unwrap();
    manager.send(id, "send").await.unwrap();
    let (context, events) = rx.recv().await.unwrap();
    let (_stop, stop) = watch::channel(false);
    let app = router(Config {
        manager: manager.clone(),
        bind,
        stop,
        apk: dir.join("apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        delegate: dir.join("delegate.sock"),
        models: Sources::new(&dir),
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let file = dir.join("picture + 한글.png");
    std::fs::write(&file, b"image").unwrap();
    let restricted = dir.join("state/private");
    std::fs::write(&restricted, b"fixture").unwrap();
    let run = |path: PathBuf| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_airis-send"));
        context.environment(&mut command);
        command.arg(path);
        command
    };
    assert!(!run(restricted).output().await.unwrap().status.success());
    assert!(!run(dir.clone()).output().await.unwrap().status.success());
    assert!(run(file).output().await.unwrap().status.success());
    events
        .send(Event::Done(Box::new(Done {
            ok: true,
            ..Done::default()
        })))
        .unwrap();
    while !matches!(
        notices.recv().await.unwrap().update,
        Update::Event(Event::Done(_))
    ) {}
    let history = manager.history(id, 0).await.unwrap();
    let files = &history.entries.last().unwrap().attachments;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "picture + 한글.png");
    assert_eq!(
        manager.attachment(files[0].id.clone()).await.unwrap().1,
        b"image"
    );
    server.abort();
}
