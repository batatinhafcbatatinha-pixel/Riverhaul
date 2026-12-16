use axum::body::Body;
use axum::extract::Path as UrlPath;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use std::time::{Duration, Instant};
use vz_engine::vz_core::config::Config;
use vz_engine::vz_core::db::Db;
use vz_engine::vz_core::events::Event;
use vz_engine::vz_core::model::{LinkId, LinkState};
use vz_engine::vz_core::order::SortKey;
use vz_engine::Engine;

fn data(size: usize, seed: &str) -> Vec<u8> {
    let mut x: u64 = seed.bytes().fold(1469598103934665603, |h, b| {
        (h ^ b as u64).wrapping_mul(1099511628211)
    });
    (0..size)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// `GET /{size}/{name}`: arquivo determinístico com suporte a Range.
async fn file(UrlPath((size, name)): UrlPath<(usize, String)>, h: HeaderMap) -> Response {
    let d = bytes::Bytes::from(data(size, &name));
    let range = h
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .and_then(|(a, b)| {
            let a: usize = a.parse().ok()?;
            let b: usize = if b.is_empty() {
                size - 1
            } else {
                b.parse().ok()?
            };
            (a <= b && b < size).then_some((a, b))
        });
    match range {
        Some((a, b)) => Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{size}"))
            .header(header::CONTENT_LENGTH, b - a + 1)
            .body(Body::from(d.slice(a..=b)))
            .unwrap(),
        None => Response::builder()
            .header(header::CONTENT_LENGTH, size)
            .body(Body::from(d))
            .unwrap(),
    }
}

async fn server() -> String {
    let app = Router::new().route("/:size/:name", get(file));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

fn engine(dir: &std::path::Path, f: impl FnOnce(&mut Config)) -> Engine {
    let mut cfg = Config {
        download_dir: dir.to_path_buf(),
        // O Defender de verdade é testado à parte (vz-guard); aqui é lento.
        defender_scan: false,
        ..Config::default()
    };
    f(&mut cfg);
    Engine::with(cfg, Db::open_in_memory().unwrap())
}

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "tempo esgotado esperando: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn state(e: &Engine, id: LinkId) -> LinkState {
    e.snapshot()
        .unwrap()
        .into_iter()
        .find(|v| v.link.id == id)
        .unwrap()
        .link
        .state
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_groups_and_dedupes() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |_| {});
    let mut rx = e.subscribe();
    let urls: Vec<String> = [
        "1000/jogo.part1.rar",
        "2000/jogo.part2.rar",
        "3000/outro.zip",
    ]
    .iter()
    .map(|p| format!("{base}/{p}"))
    .collect();
    let r = e.add_links(&urls, None, true).unwrap();
    assert_eq!(r.packages.len(), 2, "partes juntas, outro separado");
    assert!(r.duplicates.is_empty());

    wait_until("todos concluídos", || {
        e.snapshot()
            .unwrap()
            .iter()
            .all(|v| v.link.state == LinkState::Finished)
    })
    .await;
    assert_eq!(
        std::fs::read(dir.path().join("jogo").join("jogo.part2.rar")).unwrap(),
        data(2000, "jogo.part2.rar")
    );
    assert_eq!(
        std::fs::read(dir.path().join("outro").join("outro.zip")).unwrap(),
        data(3000, "outro.zip")
    );

    let mut finished_pkgs = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, Event::PackageFinished { .. }) {
            finished_pkgs += 1;
        }
    }
    assert_eq!(finished_pkgs, 2);

    let again = e.add_links(&urls[..1], None, true).unwrap();
    assert_eq!(again.duplicates, vec![urls[0].clone()]);
    assert!(again.packages.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn collected_waits_for_start() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |_| {});
    let r = e
        .add_links(&[format!("{base}/10/a.bin")], None, false)
        .unwrap();
    let id = r.packages[0].1[0];
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(state(&e, id), LinkState::Collected);
    e.start_all().unwrap();
    wait_until("concluir", || state(&e, id) == LinkState::Finished).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn respects_parallel_limit_and_order() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| {
        c.max_parallel = 1;
        c.sort = SortKey::Name;
        c.speed_limit = Some(2 * 1024 * 1024);
    });
    let mut rx = e.subscribe();
    let urls: Vec<String> = ["c", "a", "b"]
        .iter()
        .map(|n| format!("{base}/200000/{n}.bin"))
        .collect();
    e.add_links(&urls, Some("pacote"), true).unwrap();

    let mut max_active = 0;
    wait_until("todos concluídos", || {
        let s = e.snapshot().unwrap();
        max_active = max_active.max(
            s.iter()
                .filter(|v| v.link.state == LinkState::Downloading)
                .count(),
        );
        s.iter().all(|v| v.link.state == LinkState::Finished)
    })
    .await;
    assert_eq!(max_active, 1);

    let names: std::collections::HashMap<LinkId, String> = e
        .snapshot()
        .unwrap()
        .into_iter()
        .map(|v| (v.link.id, v.link.name))
        .collect();
    let mut order = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let Event::StateChanged {
            link,
            state: LinkState::Finished,
        } = ev
        {
            order.push(names[&link].clone());
        }
    }
    assert_eq!(order, ["a.bin", "b.bin", "c.bin"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_resume_and_remove() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.speed_limit = Some(1024 * 1024));
    let r = e
        .add_links(
            &[
                format!("{base}/3000000/grande.bin"),
                format!("{base}/3000000/outro.bin"),
            ],
            Some("p"),
            true,
        )
        .unwrap();
    let (a, b) = (r.packages[0].1[0], r.packages[0].1[1]);

    wait_until("baixando", || {
        e.snapshot()
            .unwrap()
            .iter()
            .any(|v| v.link.id == a && v.link.done > 200_000 && v.speed > 0.0)
    })
    .await;
    let v = e
        .snapshot()
        .unwrap()
        .into_iter()
        .find(|v| v.link.id == a)
        .unwrap();
    assert!(v.speed > 0.0 && v.link.size == Some(3_000_000));

    e.pause(&[a]).unwrap();
    wait_until("pausado", || state(&e, a) == LinkState::Paused).await;

    e.remove(&[b], true).unwrap();
    wait_until("removido", || {
        e.snapshot().unwrap().iter().all(|v| v.link.id != b)
    })
    .await;
    let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("p"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("outro"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    e.set_speed_limit(None).unwrap();
    e.start(&[a]).unwrap();
    wait_until("concluir", || state(&e, a) == LinkState::Finished).await;
    assert_eq!(
        std::fs::read(dir.path().join("p").join("grande.bin")).unwrap(),
        data(3_000_000, "grande.bin")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_reported_and_shutdown_requeues() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.speed_limit = Some(512 * 1024));
    let bad = e
        .add_links(&["http://127.0.0.1:1/nada.bin".to_string()], None, true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("falha", || {
        matches!(state(&e, bad), LinkState::Failed { .. })
    })
    .await;

    let big = e
        .add_links(&[format!("{base}/5000000/x.bin")], None, true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("baixando", || state(&e, big) == LinkState::Downloading).await;
    e.shutdown().await;
    assert_eq!(
        state(&e, big),
        LinkState::Queued,
        "volta para a fila ao reabrir"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn forecast_uses_queue_simulation() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| {
        c.speed_limit = Some(1024 * 1024);
        c.max_parallel = 1;
    });
    e.add_links(
        &[
            format!("{base}/2000000/a.bin"),
            format!("{base}/2000000/b.bin"),
        ],
        Some("p"),
        true,
    )
    .unwrap();
    wait_until("tamanho conhecido", || {
        e.snapshot()
            .unwrap()
            .iter()
            .any(|v| v.link.state == LinkState::Downloading && v.link.size.is_some())
    })
    .await;
    // b ainda não tem tamanho: a previsão existe, mas é um mínimo.
    let f = e.forecast().unwrap();
    assert!(f.partial);
    assert!(f.finish_in.is_some());
    e.shutdown().await;
}

struct FakeAv(vz_engine::vz_guard::AvResult);
impl vz_engine::vz_guard::Scanner for FakeAv {
    fn scan(&self, _: &std::path::Path) -> vz_engine::vz_guard::AvResult {
        self.0.clone()
    }
}

fn reason(e: &Engine, id: LinkId) -> String {
    match state(e, id) {
        LinkState::Failed { reason } | LinkState::Skipped { reason } => reason,
        s => panic!("esperava falha/ignorado, veio {s:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn threat_goes_to_quarantine() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.defender_scan = true);
    e.set_scanner(std::sync::Arc::new(FakeAv(
        vz_engine::vz_guard::AvResult::Threat("EICAR".into()),
    )));
    let id = e
        .add_links(&[format!("{base}/500/virus.exe")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("falha", || {
        matches!(state(&e, id), LinkState::Failed { .. })
    })
    .await;
    assert!(reason(&e, id).contains("EICAR") && reason(&e, id).contains("quarentena"));
    assert!(!dir.path().join("p").join("virus.exe").exists());
    assert!(!dir.path().join("p").join("virus.exe.vzpart").exists());
    assert_eq!(
        std::fs::read(dir.path().join("_quarentena").join("virus.exe")).unwrap(),
        data(500, "virus.exe")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn checksum_file_in_folder_is_enforced() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let pdir = dir.path().join("p");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(
        pdir.join("lista.md5"),
        "00000000000000000000000000000000  ruim.bin\n",
    )
    .unwrap();
    let e = engine(dir.path(), |_| {});
    let r = e
        .add_links(
            &[
                format!("{base}/700/ruim.bin"),
                format!("{base}/700/bom.bin"),
            ],
            Some("p"),
            true,
        )
        .unwrap();
    let (ruim, bom) = (r.packages[0].1[0], r.packages[0].1[1]);
    wait_until("ambos terminarem", || {
        matches!(state(&e, ruim), LinkState::Failed { .. }) && state(&e, bom) == LinkState::Finished
    })
    .await;
    assert!(reason(&e, ruim).contains("hash"));
    assert!(pdir.join("bom.bin").exists() && !pdir.join("ruim.bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn identical_download_is_detected() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.max_parallel = 1);
    let mut rx = e.subscribe();
    let a = e
        .add_links(&[format!("{base}/900/igual.bin?a=1")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("primeiro", || state(&e, a) == LinkState::Finished).await;
    let b = e
        .add_links(&[format!("{base}/900/igual.bin?b=2")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("segundo", || state(&e, b) == LinkState::Finished).await;
    // Não sobrescreve: a cópia ganha outro nome, e o usuário é avisado.
    assert!(dir.path().join("p").join("igual (1).bin").exists());
    let mut warned = false;
    while let Ok(ev) = rx.try_recv() {
        if let Event::Notice { text, .. } = ev {
            warned |= text.contains("idêntico");
        }
    }
    assert!(warned);

    e.update_config(|c| c.delete_duplicates = true).unwrap();
    let c = e
        .add_links(&[format!("{base}/900/igual.bin?c=3")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("terceiro", || {
        matches!(state(&e, c), LinkState::Skipped { .. })
    })
    .await;
    assert!(reason(&e, c).contains("idêntico"));
    assert!(!dir.path().join("p").join("igual (2).bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn not_enough_space_fails_with_clear_message() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| {
        c.disk_margin_mb = u64::MAX / (4 * 1024 * 1024)
    });
    let id = e
        .add_links(&[format!("{base}/1000/grande.iso")], None, true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("falha", || {
        matches!(state(&e, id), LinkState::Failed { .. })
    })
    .await;
    assert!(
        reason(&e, id).starts_with("espaço insuficiente"),
        "{}",
        reason(&e, id)
    );
}
