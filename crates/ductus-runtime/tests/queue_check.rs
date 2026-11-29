//! The queue check (0.8.4): a delivery written by another process (stored straight into the
//! database, so nothing in this engine wakes its worker) is read within the check's 30 s, though
//! no worker polls its queue any more. Needs `DUCTUS_TEST_DATABASE_URL`.

use ductus_runtime::EngineOptions;
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delivery_another_process_wrote_is_read_within_the_check() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("queue-check-{nanos}");
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let folder = root.join("interfaces").join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(root.join("environments")).unwrap();
    std::fs::write(root.join("ductus.yaml"), "{}\n").unwrap();
    std::fs::write(root.join("environments/dev.yaml"), "variables: {}\n").unwrap();
    std::fs::write(
        folder.join("interface.yaml"),
        format!("name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations: {{ out: {{ file: {{ dir: out }} }} }}\n"),
    )
    .unwrap();

    let stop = tokio_util::sync::CancellationToken::new();
    let (started, up) = tokio::sync::oneshot::channel();
    let options = EngineOptions {
        pool_threads: 1,
        db_connections: 4,
        api_listen: Some("off".into()),
        stop_request: Some(stop.clone()),
        on_started: Some(Box::new(move || {
            let _ = started.send(());
        })),
        ..Default::default()
    };
    let (engine_root, engine_db) = (root.clone(), db.clone());
    let engine = tokio::spawn(async move { ductus_runtime::run(&engine_root, &engine_db, options).await });
    tokio::time::timeout(Duration::from_secs(60), up).await.expect("the engine starts").unwrap();

    // Its worker has read its (empty) queue and waits. Another process stores a message for it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let ids = store.destination_ids(&[(name.clone(), "out".into())]).await.unwrap();
    let message = "MSH|^~\\&|A|B|C|D|20261128120000||ADT^A08|QC1|P|2.5\rPID|1||123\r";
    let stored = Instant::now();
    store
        .insert(ductus_store::NewMessage {
            interface: &name,
            partition_key: 0,
            ordering_key: None,
            control_id: Some("QC1"),
            payload: message.as_bytes(),
            relaxed: false,
            destinations: &ids,
            tier: 21,
        })
        .await
        .unwrap();

    let out = folder.join("out");
    let files = || std::fs::read_dir(&out).map(|d| d.flatten().count()).unwrap_or(0);
    while files() == 0 && stored.elapsed() < Duration::from_secs(45) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let took = stored.elapsed();
    stop.cancel();
    engine.await.unwrap().unwrap();
    assert_eq!(files(), 1, "delivered within the check's 30 s (waited {took:?})");
    assert!(took <= Duration::from_secs(32), "{took:?}");
}
