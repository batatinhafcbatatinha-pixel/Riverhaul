use axum::body::Body;
use axum::extract::Path as UrlPath;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use std::time::{Duration, Instant};
use vz_engine::vz_core::config::{Config, DuplicateAction};
use vz_engine::vz_core::db::Db;
use vz_engine::vz_core::events::Event;
use vz_engine::vz_core::model::{LinkId, LinkState};
use vz_engine::vz_core::order::{Shift, SortKey};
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

/// `GET /page/{size}/{name}`: página com o botão que leva ao arquivo.
async fn page(UrlPath((size, name)): UrlPath<(usize, String)>) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, "text/html")
        .header(header::SET_COOKIE, "sessao=abc; Path=/")
        .body(Body::from(format!(
            "<html><a id=\"dl\" href=\"/{size}/{name}\">Baixar</a></html>"
        )))
        .unwrap()
}

/// `GET /zip/{senha|aberto}.zip`: zip mínimo com uma entrada, cifrada ou não.
async fn zip(UrlPath(name): UrlPath<String>) -> Response {
    let flags: u16 = if name.starts_with("senha") { 1 } else { 0 };
    let (entry, data) = (b"a.txt", b"oi");
    let mut z = Vec::new();
    z.extend(b"PK\x03\x04");
    z.extend(20u16.to_le_bytes());
    z.extend(flags.to_le_bytes());
    z.extend([0u8; 10]);
    z.extend((data.len() as u32).to_le_bytes());
    z.extend((data.len() as u32).to_le_bytes());
    z.extend((entry.len() as u16).to_le_bytes());
    z.extend(0u16.to_le_bytes());
    z.extend(entry);
    z.extend(data);
    Response::builder()
        .header(header::CONTENT_LENGTH, z.len())
        .body(Body::from(z))
        .unwrap()
}

async fn server() -> String {
    let app = Router::new()
        .route("/:size/:name", get(file))
        .route("/page/:size/:name", get(page))
        .route("/zip/:name", get(zip));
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
async fn start_now_skips_the_queue() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| {
        c.max_parallel = 1;
        c.sort = SortKey::Name;
        c.speed_limit = Some(256 * 1024);
    });
    let urls: Vec<String> = ["a", "b"]
        .iter()
        .map(|n| format!("{base}/2000000/{n}.bin"))
        .collect();
    let r = e.add_links(&urls, Some("pacote"), true).unwrap();
    let ids = &r.packages[0].1;
    wait_until("a começa", || state(&e, ids[0]) == LinkState::Downloading).await;
    assert_eq!(state(&e, ids[1]), LinkState::Queued);

    assert_eq!(e.start_now(&[ids[1]]).unwrap(), 1);
    assert_eq!(state(&e, ids[1]), LinkState::Downloading);
    assert_eq!(state(&e, ids[0]), LinkState::Downloading);
    // Chamar de novo não abre uma segunda transferência do mesmo link.
    assert_eq!(e.start_now(&[ids[1]]).unwrap(), 0);
    e.pause_all().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn shift_switches_to_manual_order() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.sort = SortKey::Name);
    let urls: Vec<String> = ["c", "a", "b"]
        .iter()
        .map(|n| format!("https://exemplo.org/{n}.bin"))
        .collect();
    let r = e.add_links(&urls, Some("pacote"), false).unwrap();
    let b = r.packages[0].1[2];
    let names = || -> Vec<String> {
        let views = e.snapshot().unwrap();
        views.into_iter().map(|v| v.link.name).collect()
    };
    assert_eq!(names(), ["a.bin", "b.bin", "c.bin"]);
    // Parte da ordem que estava na tela, não da ordem de chegada.
    e.shift(&[b], Shift::Up).unwrap();
    assert_eq!(names(), ["b.bin", "a.bin", "c.bin"]);
    assert_eq!(e.config().sort, SortKey::Manual);
    e.shift(&[b], Shift::Bottom).unwrap();
    assert_eq!(names(), ["a.bin", "c.bin", "b.bin"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn link_limit_applies_and_lifts_while_downloading() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |_| {});
    let r = e
        .add_links(
            &[
                format!("{base}/4000000/a.bin"),
                format!("{base}/4000000/b.bin"),
            ],
            Some("p"),
            false,
        )
        .unwrap();
    let (slow, free) = (r.packages[0].1[0], r.packages[0].1[1]);
    e.set_link_limit(&[slow], Some(200 * 1024)).unwrap();
    e.start_all().unwrap();
    // Só o link limitado fica para trás (sozinho levaria uns 20 s).
    wait_until("o livre termina", || state(&e, free) == LinkState::Finished).await;
    assert_eq!(state(&e, slow), LinkState::Downloading);
    let t = Instant::now();
    e.set_link_limit(&[slow], None).unwrap();
    wait_until("o limitado termina", || {
        state(&e, slow) == LinkState::Finished
    })
    .await;
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(e.link(slow).unwrap().speed_limit, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn autostart_only_for_listed_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| {
        c.autostart = false;
        c.autostart_hosts = vec!["rapido.org".into()];
    });
    let urls = [
        "https://cdn.rapido.org/a.bin".to_string(),
        "https://devagar.org/b.bin".to_string(),
    ];
    let r = e.add_links(&urls, None, false).unwrap();
    let ids: Vec<LinkId> = r.packages.iter().flat_map(|(_, l)| l.clone()).collect();
    let by_url = |u: &str| {
        e.snapshot()
            .unwrap()
            .into_iter()
            .find(|v| v.link.url == u)
            .unwrap()
            .link
            .state
    };
    assert_eq!(ids.len(), 2);
    // Subdomínio do site listado sai do Coletor; o outro espera.
    assert_ne!(by_url(&urls[0]), LinkState::Collected);
    assert_eq!(by_url(&urls[1]), LinkState::Collected);
}

#[tokio::test(flavor = "multi_thread")]
async fn package_folder_follows_template() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.package_dir = "{host}/{pacote}".into());
    let r = e
        .add_links(
            &["https://exemplo.org/f/a.bin".to_string()],
            Some("Meu: pacote"),
            false,
        )
        .unwrap();
    let pkg = r.packages[0].0;
    let dest = e
        .packages()
        .unwrap()
        .into_iter()
        .find(|p| p.id == pkg)
        .unwrap()
        .dest;
    assert_eq!(dest, dir.path().join("exemplo.org").join("Meu_ pacote"));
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

    e.update_config(|c| c.duplicates = DuplicateAction::Delete)
        .unwrap();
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

    // Hardlink: a cópia nova vira o mesmo arquivo da primeira.
    e.update_config(|c| c.duplicates = DuplicateAction::Hardlink)
        .unwrap();
    while rx.try_recv().is_ok() {}
    let d = e
        .add_links(&[format!("{base}/900/igual.bin?d=4")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("quarto", || state(&e, d) == LinkState::Finished).await;
    let (first, linked) = (
        dir.path().join("p").join("igual.bin"),
        dir.path().join("p").join("igual (2).bin"),
    );
    let mut note = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let Event::Notice { text, .. } = ev {
            note = text;
        }
    }
    assert!(note.contains("hardlink"), "{note}");
    std::fs::write(&first, b"alterado").unwrap();
    assert_eq!(std::fs::read(&linked).unwrap(), b"alterado");
}

#[tokio::test(flavor = "multi_thread")]
async fn blocked_domains_are_refused() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| c.blocked_domains = vec!["127.0.0.1".into()]);
    let r = e
        .add_links(&[format!("{base}/100/a.bin")], None, true)
        .unwrap();
    assert!(r.packages.is_empty());
    assert_eq!(r.blocked.len(), 1);
    assert_eq!(r.blocked[0].1, "127.0.0.1");

    // Bloqueado depois de adicionar: falha ao tentar baixar.
    e.update_config(|c| c.blocked_domains.clear()).unwrap();
    let id = e
        .add_links(&[format!("{base}/100/b.bin")], None, false)
        .unwrap()
        .packages[0]
        .1[0];
    e.update_config(|c| c.blocked_domains = vec!["127.0.0.1".into()])
        .unwrap();
    e.start(&[id]).unwrap();
    wait_until("falha", || {
        matches!(state(&e, id), LinkState::Failed { .. })
    })
    .await;
    assert!(reason(&e, id).contains("bloqueado"), "{}", reason(&e, id));
}

#[tokio::test(flavor = "multi_thread")]
async fn executables_are_flagged_on_add() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |_| {});
    let r = e
        .add_links(
            &[
                "http://127.0.0.1:9/setup.exe".to_string(),
                "http://127.0.0.1:9/filme.mkv".to_string(),
            ],
            None,
            false,
        )
        .unwrap();
    assert_eq!(r.executables, vec!["setup.exe"]);

    e.update_config(|c| c.warn_executables = false).unwrap();
    let r = e
        .add_links(&["http://127.0.0.1:9/outro.msi".to_string()], None, false)
        .unwrap();
    assert!(r.executables.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn package_can_move_to_another_folder() {
    let base = server().await;
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let e = engine(a.path(), |_| {});
    let r = e
        .add_links(&[format!("{base}/700/mover.bin")], Some("pac"), false)
        .unwrap();
    let (pkg, id) = (r.packages[0].0, r.packages[0].1[0]);
    // Um parcial antigo vai junto para a pasta nova.
    let old_part = vz_engine::vz_net::part_path(&a.path().join("pac").join("mover.bin"));
    std::fs::create_dir_all(old_part.parent().unwrap()).unwrap();
    std::fs::write(&old_part, b"parcial").unwrap();
    let dest = e.move_package(pkg, b.path()).unwrap();
    assert_eq!(dest, b.path().join("pac"));
    assert!(!old_part.exists());
    assert!(vz_engine::vz_net::part_path(&dest.join("mover.bin")).exists());
    e.start(&[id]).unwrap();
    wait_until("concluir", || state(&e, id) == LinkState::Finished).await;
    assert!(b.path().join("pac").join("mover.bin").exists());
    assert!(!a.path().join("pac").join("mover.bin").exists());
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

#[tokio::test(flavor = "multi_thread")]
async fn no_space_offers_download_anyway() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |c| {
        c.disk_margin_mb = u64::MAX / (4 * 1024 * 1024)
    });
    let mut rx = e.subscribe();
    let id = e
        .add_links(&[format!("{base}/1000/grande.iso")], None, true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("falha", || {
        matches!(state(&e, id), LinkState::Failed { .. })
    })
    .await;
    // O evento vem antes da falha, para a interface abrir o diálogo.
    let mut order = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        match ev {
            Event::NoSpace { link, need, free } => {
                assert_eq!(link, id);
                assert!(need > free);
                order.push("sem espaço");
            }
            Event::StateChanged {
                state: LinkState::Failed { .. },
                ..
            } => order.push("falhou"),
            _ => {}
        }
    }
    assert_eq!(order, ["sem espaço", "falhou"]);

    e.start_ignoring_space(&[id]).unwrap();
    wait_until("concluir", || state(&e, id) == LinkState::Finished).await;
}

// ----------------------------------------------------------------------
// Plugins
// ----------------------------------------------------------------------

const TEST_PLUGIN: &str = r#"
export const manifest = {
  id: "teste", version: "VERSAO", domains: ["127.0.0.1"],
  patterns: ["http://127\\.0\\.0\\.1:\\d+/page/.+"],
  listPatterns: ["http://127\\.0\\.0\\.1:\\d+/lista/.+"],
  maxConnections: { free: 2 }, maxDownloads: 1,
};
export async function resolve(link, ctx) {
  const page = ctx.http.get(link.url);
  const href = ctx.html.attr(page.text, "a#dl", "href");
  return { url: ctx.url.join(page.url, href), name: "VERSAO-" + href.split("/").pop() };
}
export async function expand(link, ctx) {
  const base = link.url.split("/lista/")[0];
  return { package: "Álbum", items: [base + "/page/300/a.bin", { url: base + "/400/b.bin", name: "bê.bin" }] };
}
"#;

fn plugin_env() -> std::sync::Arc<vz_engine::vz_plugins::js::Env> {
    use vz_engine::vz_plugins::{http::Web, js::Env, storage::Storage};
    std::sync::Arc::new(Env::new(
        std::sync::Arc::new(Web::new(tokio::runtime::Handle::current()).allow_local()),
        std::sync::Arc::new(Storage::in_memory()),
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_resolves_page_end_to_end() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let pdir = dir.path().join("plugins");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join("teste.js"), TEST_PLUGIN.replace("VERSAO", "1")).unwrap();
    let e = engine(dir.path(), |_| {});
    let reg = e.enable_plugins_with(&pdir, plugin_env()).unwrap();
    assert!(reg.list().iter().any(|p| p.id == "teste"));
    assert!(e.wants_url(&format!("{base}/page/10/x")));

    let id = e
        .add_links(&[format!("{base}/page/500/arquivo.bin")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("concluir", || state(&e, id) == LinkState::Finished).await;
    let f = dir.path().join("p").join("1-arquivo.bin");
    assert_eq!(std::fs::read(&f).unwrap(), data(500, "arquivo.bin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn list_expands_into_package_and_downloads() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let pdir = dir.path().join("plugins");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join("teste.js"), TEST_PLUGIN.replace("VERSAO", "1")).unwrap();
    let e = engine(dir.path(), |_| {});
    e.enable_plugins_with(&pdir, plugin_env()).unwrap();

    let r = e
        .add_links(&[format!("{base}/lista/7")], None, true)
        .unwrap();
    let list = r.packages[0].1[0];
    wait_until("lista some", || {
        !e.snapshot().unwrap().iter().any(|v| v.link.id == list)
    })
    .await;
    let views = e.snapshot().unwrap();
    assert_eq!(views.len(), 2, "{views:?}");
    let pkgs = e.packages().unwrap();
    assert_eq!(pkgs.len(), 1, "pacote da lista vazio é removido: {pkgs:?}");
    assert_eq!(pkgs[0].name, "Álbum");
    let ids: Vec<LinkId> = views.iter().map(|v| v.link.id).collect();
    wait_until("itens concluídos", || {
        ids.iter().all(|&i| state(&e, i) == LinkState::Finished)
    })
    .await;
    let album = dir.path().join("Álbum");
    assert!(album.join("1-a.bin").exists());
    assert_eq!(
        std::fs::read(album.join("bê.bin")).unwrap(),
        data(400, "b.bin")
    );
}

/// Uma lista paginada vai além do limite de listas aninhadas, e todas as
/// páginas caem no mesmo pacote.
#[tokio::test(flavor = "multi_thread")]
async fn paged_list_is_read_to_the_end_into_one_package() {
    const PAGED: &str = r#"
export const manifest = {
  id: "paginas", version: "1", domains: ["127.0.0.1"],
  listPatterns: ["http://127\\.0\\.0\\.1:\\d+/pagina/\\d+"],
};
export async function expand(link, ctx) {
  const [base, n] = link.url.split("/pagina/");
  const page = Number(n);
  const items = [{ url: `${base}/10/${page}.bin`, name: `${page}.bin`, package: "Fotos" }];
  if (page < 6) items.push({ url: `${base}/pagina/${page + 1}`, package: "Fotos", next: true });
  return { items };
}
"#;
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let pdir = dir.path().join("plugins");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join("paginas.js"), PAGED).unwrap();
    let e = engine(dir.path(), |_| {});
    e.enable_plugins_with(&pdir, plugin_env()).unwrap();

    e.add_links(&[format!("{base}/pagina/1")], None, false)
        .unwrap();
    wait_until("seis arquivos", || {
        let views = e.snapshot().unwrap();
        views.len() == 6 && views.iter().all(|v| v.link.state == LinkState::Collected)
    })
    .await;
    let pkgs = e.packages().unwrap();
    assert_eq!(pkgs.len(), 1, "{pkgs:?}");
    assert_eq!(pkgs[0].name, "Fotos");
}

#[tokio::test(flavor = "multi_thread")]
async fn captcha_keys_are_saved_in_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |_| {});
    assert!(e.save_captcha_key("2captcha", "abc").is_err());
    e.unlock(dir.path(), Some("senha de teste")).unwrap();
    e.save_captcha_key("2captcha", " segredo ").unwrap();
    assert_eq!(e.captcha_keys(), vec!["2captcha".to_string()]);
    assert!(e.save_captcha_key("desconhecido", "x").is_err());

    let reopened = engine(dir.path(), |_| {});
    reopened.unlock(dir.path(), Some("senha de teste")).unwrap();
    assert_eq!(reopened.captcha_keys(), vec!["2captcha".to_string()]);

    e.save_captcha_key("2captcha", "").unwrap();
    assert!(e.captcha_keys().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn edited_plugin_is_used_without_restart() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let pdir = dir.path().join("plugins");
    std::fs::create_dir_all(&pdir).unwrap();
    let file = pdir.join("teste.js");
    std::fs::write(&file, TEST_PLUGIN.replace("VERSAO", "1")).unwrap();
    let e = engine(dir.path(), |_| {});
    let mut rx = e.subscribe();
    e.enable_plugins_with(&pdir, plugin_env()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Versão com erro: avisa com a linha e a 1 continua.
    std::fs::write(&file, "export const manifest = {\n  id: 'teste',\n  oops\n").unwrap();
    let errors = loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await {
            Ok(Ok(Event::PluginsChanged { errors, .. })) if !errors.is_empty() => break errors,
            Ok(_) => continue,
            Err(_) => panic!("sem evento de erro"),
        }
    };
    assert!(errors[0].starts_with("teste.js: linha"), "{errors:?}");

    std::fs::write(&file, TEST_PLUGIN.replace("VERSAO", "2")).unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await {
            Ok(Ok(Event::PluginsChanged { loaded, .. }))
                if loaded.iter().any(|l| l.ends_with(" 2")) =>
            {
                break
            }
            Ok(_) => continue,
            Err(_) => panic!("sem evento de recarga"),
        }
    }
    let id = e
        .add_links(&[format!("{base}/page/50/novo.bin")], Some("p"), true)
        .unwrap()
        .packages[0]
        .1[0];
    wait_until("concluir", || state(&e, id) == LinkState::Finished).await;
    assert!(dir.path().join("p").join("2-novo.bin").exists());
}

// ----------------------------------------------------------------------
// Senhas
// ----------------------------------------------------------------------

const PASSWORD_PLUGIN: &str = r#"
export const manifest = {
  id: "cofre", version: "1", domains: ["127.0.0.1"],
  patterns: ["http://127\\.0\\.0\\.1:\\d+/cofre/.+"],
};
export async function resolve(link, ctx) {
  if (link.password !== "abc") ctx.needPassword(link.password ? "senha errada" : "o link pede senha");
  return link.url.replace("/cofre/", "/300/");
}
"#;

#[tokio::test(flavor = "multi_thread")]
async fn link_password_is_asked_and_retried() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let pdir = dir.path().join("plugins");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::write(pdir.join("cofre.js"), PASSWORD_PLUGIN).unwrap();
    let e = engine(dir.path(), |_| {});
    e.enable_plugins_with(&pdir, plugin_env()).unwrap();
    let mut rx = e.subscribe();
    let r = e
        .add_links(&[format!("{base}/cofre/c.bin")], Some("p"), true)
        .unwrap();
    let (pkg, id) = (r.packages[0].0, r.packages[0].1[0]);
    wait_until("falha", || {
        matches!(state(&e, id), LinkState::Failed { .. })
    })
    .await;
    assert!(
        reason(&e, id).starts_with(vz_engine::PASSWORD_REASON),
        "{}",
        reason(&e, id)
    );
    let mut asked = None;
    while let Ok(ev) = rx.try_recv() {
        if let Event::PasswordNeeded {
            package,
            archive,
            message,
            ..
        } = ev
        {
            asked = Some((package, archive, message));
        }
    }
    assert_eq!(asked, Some((pkg, false, "o link pede senha".to_string())));

    // Senha errada: continua pedindo.
    e.set_package_password(pkg, Some("xyz")).unwrap();
    wait_until(
        "falha de novo",
        || matches!(state(&e, id), LinkState::Failed { reason } if reason.contains("senha errada")),
    )
    .await;
    // Certa: baixa.
    e.set_package_password(pkg, Some("abc")).unwrap();
    wait_until("concluir", || state(&e, id) == LinkState::Finished).await;
    assert_eq!(
        std::fs::read(dir.path().join("p").join("c.bin")).unwrap(),
        data(300, "c.bin")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_archive_asks_for_password() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path(), |_| {});
    let mut rx = e.subscribe();
    let r = e
        .add_links(
            &[
                format!("{base}/zip/senha.zip"),
                format!("{base}/zip/aberto.zip"),
            ],
            Some("p"),
            true,
        )
        .unwrap();
    let (pkg, ids) = (r.packages[0].0, r.packages[0].1.clone());
    wait_until("concluir", || {
        ids.iter().all(|&i| state(&e, i) == LinkState::Finished)
    })
    .await;
    let mut asked = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let Event::PasswordNeeded {
            package,
            file,
            archive,
            ..
        } = ev
        {
            asked.push((package, file, archive));
        }
    }
    assert_eq!(asked, [(pkg, "senha.zip".to_string(), true)]);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn rar_multipart_end_to_end() {
    use std::process::Command;
    let rar = std::path::Path::new(r"C:\Program Files\WinRAR\Rar.exe");
    if !rar.exists() || Command::new("7z").output().is_err() {
        return;
    }
    let source = tempfile::tempdir().unwrap();
    let original = data(190000, "multipart");
    std::fs::write(source.path().join("data.bin"), &original).unwrap();
    let r = Command::new(rar)
        .current_dir(source.path())
        .args(["a", "-m0", "-v64k", "-ptest", "demo.rar", "data.bin"])
        .output()
        .unwrap();
    assert!(r.status.success());
    let mut app = Router::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut urls = Vec::new();
    for item in std::fs::read_dir(source.path()).unwrap() {
        let path = item.unwrap().path();
        if path.extension().unwrap() != "rar" {
            continue;
        }
        let route = format!("/{}", path.file_name().unwrap().to_string_lossy());
        let bytes = std::fs::read(path).unwrap();
        urls.push(format!("http://{}{route}", listener.local_addr().unwrap()));
        app = app.route(&route, get(move || async move { bytes }));
    }
    assert_eq!(urls.len(), 3);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let out = tempfile::tempdir().unwrap();
    let e = engine(out.path(), |cfg| {
        cfg.extract = false;
        cfg.extract_workers = vz_engine::vz_core::config::ExtractWorkers::Fixed(1);
    });
    let r = e
        .add_configured(&urls, None, true, Some(true), Some("test"), None)
        .unwrap();
    assert_eq!(r.packages.len(), 1);
    let path = out
        .path()
        .join("demo")
        .join("demo.part1 - extraído")
        .join("data.bin");
    wait_until("extrair as três partes", || path.is_file()).await;
    assert_eq!(std::fs::read(path).unwrap(), original);
    server.abort();
    e.shutdown().await;
}
