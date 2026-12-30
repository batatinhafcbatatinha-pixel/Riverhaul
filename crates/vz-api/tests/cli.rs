use std::{path::Path, time::Duration};
use vz_engine::Engine;
async fn cli(dir: &Path, args: &[&str]) -> serde_json::Value {
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_vz"))
        .env("RIVERHAUL_DATA_DIR", dir)
        .args(args)
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let e = Engine::open(dir.path()).unwrap();
    let app = axum::Router::new().route("/demo.txt", axum::routing::get(|| async { "Riverhaul" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/demo.txt", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    e.update_config(|c| {
        c.api_enabled = true;
        c.api_port = port;
        c.click_n_load = false;
        c.download_dir = dir.path().join("downloads");
        c.defender_scan = false;
    })
    .unwrap();
    vz_api::start(e.clone(), dir.path(), |_, _| false);
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await
    .unwrap();
    let plugins = cli(dir.path(), &["plugins"]).await;
    assert!(plugins.as_array().unwrap().len() >= 50);
    cli(dir.path(), &["add", &url]).await;
    let list = cli(dir.path(), &["search", "demo"]).await;
    assert_eq!(list[0]["name"], "demo.txt");
    let id = list[0]["id"].as_i64().unwrap();
    cli(dir.path(), &["bottom", &id.to_string()]).await;
    cli(dir.path(), &["limit", &id.to_string(), "1,5"]).await;
    let limited = cli(dir.path(), &["downloads"]).await;
    assert_eq!(limited[0]["speed_limit"], 1_572_864);
    cli(dir.path(), &["limit", &id.to_string(), "0"]).await;
    cli(dir.path(), &["start", &id.to_string()]).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while cli(dir.path(), &["downloads"]).await[0]["state"]["state"] != "finished" {
            tokio::time::sleep(Duration::from_millis(100)).await
        }
    })
    .await
    .unwrap();
    let path = e
        .file_path(vz_engine::vz_core::model::LinkId(id))
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "Riverhaul");
    assert_eq!(
        cli(dir.path(), &["stats"]).await["hosts"][0]["completed"],
        1
    );
    server.abort();
    e.shutdown().await;
}
