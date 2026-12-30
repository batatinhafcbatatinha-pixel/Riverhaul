//! Testes de ponta a ponta contra um servidor HTTP local com suporte a Range.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vz_net::{
    meta_path, part_path, Conns, Control, Downloader, NetError, Options, Outcome, Progress,
    RateLimiter, Task,
};

struct Srv {
    data: Mutex<(bytes::Bytes, String)>,
    /// Próximas N requisições respondem 503.
    fail: AtomicUsize,
    hits: AtomicUsize,
}

fn bytes(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn parse_range(h: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let v = h
        .get(header::RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes=")?;
    let (a, b) = v.split_once('-')?;
    let a: usize = a.parse().ok()?;
    let b: usize = if b.is_empty() {
        total - 1
    } else {
        b.parse().ok()?
    };
    (a <= b && b < total).then_some((a, b))
}

async fn ranged(State(s): State<Arc<Srv>>, h: HeaderMap) -> Response {
    s.hits.fetch_add(1, Ordering::SeqCst);
    if s.fail.load(Ordering::SeqCst) > 0 {
        s.fail.fetch_sub(1, Ordering::SeqCst);
        return Response::builder().status(503).body(Body::empty()).unwrap();
    }
    let (data, etag) = s.data.lock().unwrap().clone();
    let if_range_ok = h
        .get(header::IF_RANGE)
        .is_none_or(|v| v.to_str().unwrap() == etag);
    match parse_range(&h, data.len()).filter(|_| if_range_ok) {
        Some((a, b)) => Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ETAG, &etag)
            .header(
                header::CONTENT_RANGE,
                format!("bytes {a}-{b}/{}", data.len()),
            )
            .header(header::CONTENT_LENGTH, b - a + 1)
            .body(Body::from(data.slice(a..=b)))
            .unwrap(),
        None => Response::builder()
            .header(header::ETAG, &etag)
            .header(header::CONTENT_LENGTH, data.len())
            .body(Body::from(data))
            .unwrap(),
    }
}

/// Ignora Range: sempre 200 com o arquivo inteiro.
async fn plain(State(s): State<Arc<Srv>>) -> Response {
    let data = s.data.lock().unwrap().0.clone();
    Response::builder()
        .header(header::CONTENT_LENGTH, data.len())
        .body(Body::from(data))
        .unwrap()
}

/// Como o GitHub: se o cliente aceita gzip, tamanho e trechos são os do
/// arquivo compactado (aqui, a primeira metade faz esse papel).
async fn negotiated(State(s): State<Arc<Srv>>, h: HeaderMap) -> Response {
    let all = s.data.lock().unwrap().0.clone();
    let gzip = h
        .get(header::ACCEPT_ENCODING)
        .is_none_or(|v| v.to_str().unwrap().contains("gzip"));
    let data = if gzip {
        all.slice(..all.len() / 2)
    } else {
        all
    };
    let (a, b) = parse_range(&h, data.len()).unwrap();
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            header::CONTENT_RANGE,
            format!("bytes {a}-{b}/{}", data.len()),
        )
        .body(Body::from(data.slice(a..=b)))
        .unwrap()
}

async fn server(data: Vec<u8>) -> (String, Arc<Srv>) {
    let s = Arc::new(Srv {
        data: Mutex::new((data.into(), "\"v1\"".into())),
        fail: AtomicUsize::new(0),
        hits: AtomicUsize::new(0),
    });
    let app = Router::new()
        .route("/f", get(ranged))
        .route("/plain", get(plain))
        .route("/negotiated", get(negotiated))
        .route("/missing", get(|| async { StatusCode::NOT_FOUND }))
        .with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), s)
}

fn dl() -> Downloader {
    Downloader::with_options(
        Arc::new(RateLimiter::unlimited()),
        Options {
            min_split: 64 * 1024,
            retry_base: Duration::from_millis(10),
            ..Options::default()
        },
    )
}

fn no_leftovers(dest: &std::path::Path) {
    assert!(!part_path(dest).exists(), ".vzpart sobrou");
    assert!(!meta_path(dest).exists(), ".vzpart.json sobrou");
}

#[tokio::test(flavor = "multi_thread")]
async fn multi_connection_exact_bytes() {
    let data = bytes(8 * 1024 * 1024 + 123, 1);
    let (base, srv) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    for conns in [Conns::Fixed(6), Conns::Auto { max: 8 }, Conns::Fixed(1)] {
        let dest = dir
            .path()
            .join(format!("{conns:?}.bin").replace([' ', '{', '}', ':'], ""));
        let mut t = Task::new(format!("{base}/f"), &dest);
        t.conns = conns;
        let p = Arc::new(Progress::default());
        let out = dl().download(&t, &p, &Control::new()).await.unwrap();
        assert_eq!(
            out,
            Outcome::Completed {
                size: data.len() as u64,
                restarted: false,
                resumed_from: 0
            }
        );
        assert_eq!(std::fs::read(&dest).unwrap(), data, "{conns:?}");
        assert_eq!(p.done(), data.len() as u64);
        no_leftovers(&dest);
    }
    assert!(
        srv.hits.load(Ordering::SeqCst) > 6,
        "deveria ter usado várias conexões"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn server_without_range_uses_single_stream() {
    let data = bytes(300_000, 2);
    let (base, _) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("a").join("plain.bin");
    let p = Arc::new(Progress::default());
    let out = dl()
        .download(
            &Task::new(format!("{base}/plain"), &dest),
            &p,
            &Control::new(),
        )
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Completed { size: 300_000, .. }));
    assert!(!p.resumable());
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    no_leftovers(&dest);
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_for_the_uncompressed_file() {
    let data = bytes(3304, 9);
    let (base, _) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("README.md");
    let mut task = Task::new(format!("{base}/negotiated"), &dest);
    // Cabeçalho herdado do navegador não pode religar a compactação.
    task.headers = vec![("Accept-Encoding".into(), "gzip, br".into())];
    dl().download(&task, &Arc::new(Progress::default()), &Control::new())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

async fn pause_midway(base: &str, dest: &std::path::Path, total: u64) -> u64 {
    let mut t = Task::new(format!("{base}/f"), dest);
    t.conns = Conns::Fixed(4);
    t.limit = Some(Arc::new(RateLimiter::new(Some(4 * 1024 * 1024))));
    let p = Arc::new(Progress::default());
    let ctl = Control::new();
    let h = {
        let (p, ctl) = (p.clone(), ctl.clone());
        tokio::spawn(async move { dl().download(&t, &p, &ctl).await })
    };
    let start = Instant::now();
    while p.done() < total / 5 {
        assert!(start.elapsed() < Duration::from_secs(20), "não progrediu");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ctl.pause();
    assert_eq!(h.await.unwrap().unwrap(), Outcome::Paused);
    assert!(meta_path(dest).exists());
    let done = p.done();
    assert!(done < total, "terminou antes de pausar");
    done
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_then_resume_reuses_bytes() {
    let data = bytes(6 * 1024 * 1024, 3);
    let (base, _) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("r.bin");
    let paused_at = pause_midway(&base, &dest, data.len() as u64).await;

    let t = Task::new(format!("{base}/f"), &dest);
    let out = dl()
        .download(&t, &Arc::new(Progress::default()), &Control::new())
        .await
        .unwrap();
    match out {
        Outcome::Completed {
            restarted,
            resumed_from,
            ..
        } => {
            assert!(!restarted);
            assert_eq!(resumed_from, paused_at);
        }
        o => panic!("{o:?}"),
    }
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    no_leftovers(&dest);
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_file_restarts_from_zero() {
    let data = bytes(6 * 1024 * 1024, 4);
    let (base, srv) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("c.bin");
    pause_midway(&base, &dest, data.len() as u64).await;

    let new = bytes(data.len(), 99);
    *srv.data.lock().unwrap() = (new.clone().into(), "\"v2\"".into());
    let out = dl()
        .download(
            &Task::new(format!("{base}/f"), &dest),
            &Arc::new(Progress::default()),
            &Control::new(),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            out,
            Outcome::Completed {
                restarted: true,
                resumed_from: 0,
                ..
            }
        ),
        "{out:?}"
    );
    assert_eq!(std::fs::read(&dest).unwrap(), new);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_removes_partial() {
    let data = bytes(6 * 1024 * 1024, 5);
    let (base, _) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("x.bin");
    pause_midway(&base, &dest, data.len() as u64).await;
    let ctl = Control::new();
    ctl.cancel();
    let out = dl()
        .download(
            &Task::new(format!("{base}/f"), &dest),
            &Arc::new(Progress::default()),
            &ctl,
        )
        .await
        .unwrap();
    assert_eq!(out, Outcome::Cancelled);
    no_leftovers(&dest);
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn not_found_fails_fast() {
    let (base, _) = server(vec![1]).await;
    let dir = tempfile::tempdir().unwrap();
    let t = Instant::now();
    let r = dl()
        .download(
            &Task::new(format!("{base}/missing"), dir.path().join("m")),
            &Arc::new(Progress::default()),
            &Control::new(),
        )
        .await;
    assert!(matches!(r, Err(NetError::Http(404))), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn transient_errors_are_retried() {
    let data = bytes(1024 * 1024, 6);
    let (base, srv) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("t.bin");
    // A sondagem passa; as 3 primeiras conexões de dados levam 503.
    srv.fail.store(0, Ordering::SeqCst);
    let mut t = Task::new(format!("{base}/f"), &dest);
    t.conns = Conns::Fixed(1);
    let d = dl();
    let p = Arc::new(Progress::default());
    let probe_then_fail = async {
        while srv.hits.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        srv.fail.store(3, Ordering::SeqCst);
    };
    let ctl = Control::new();
    let (r, _) = tokio::join!(d.download(&t, &p, &ctl), probe_then_fail);
    assert!(matches!(r.unwrap(), Outcome::Completed { .. }));
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn global_limit_is_respected() {
    let data = bytes(1024 * 1024, 7);
    let (base, _) = server(data).await;
    let dir = tempfile::tempdir().unwrap();
    let d = Downloader::new(Arc::new(RateLimiter::new(Some(2 * 1024 * 1024))));
    let task = Task::new(format!("{base}/f"), dir.path().join("l"));
    let p = Arc::new(Progress::default());
    let t = Instant::now();
    d.download(&task, &p, &Control::new()).await.unwrap();
    let el = t.elapsed();
    assert!(el >= Duration::from_millis(350), "rápido demais: {el:?}");
}

/// Mede a vazão local (rodar com `cargo test --release -p vz-net -- --ignored --nocapture`).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn throughput_local() {
    let mb = 128;
    let data = bytes(mb * 1024 * 1024, 8);
    let (base, _) = server(data).await;
    let dir = tempfile::tempdir().unwrap();
    for (name, path, conns) in [
        ("sem range", "plain", Conns::Fixed(1)),
        ("1 conexão", "f", Conns::Fixed(1)),
        ("4 conexões", "f", Conns::Fixed(4)),
        ("auto", "f", Conns::Auto { max: 16 }),
    ] {
        let mut task = Task::new(format!("{base}/{path}"), dir.path().join(name));
        task.conns = conns;
        let p = Arc::new(Progress::default());
        let t = Instant::now();
        dl().download(&task, &p, &Control::new()).await.unwrap();
        let s = t.elapsed().as_secs_f64();
        println!("{name}: {mb} MiB em {s:.2}s = {:.0} MiB/s", mb as f64 / s);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_part_waits_for_verification_and_resumes_instantly() {
    let data = bytes(2 * 1024 * 1024, 10);
    let (base, _) = server(data.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("k.bin");
    let mut t = Task::new(format!("{base}/f"), &dest);
    t.keep_part = true;
    let out = dl()
        .download(&t, &Arc::new(Progress::default()), &Control::new())
        .await
        .unwrap();
    assert!(matches!(out, Outcome::Completed { .. }));
    assert!(!dest.exists(), "nome final só depois da verificação");
    assert_eq!(std::fs::read(part_path(&dest)).unwrap(), data);
    assert!(meta_path(&dest).exists());
    // Programa fechou antes de verificar: abrir de novo não baixa nada.
    let out = dl()
        .download(&t, &Arc::new(Progress::default()), &Control::new())
        .await
        .unwrap();
    assert_eq!(
        out,
        Outcome::Completed {
            size: data.len() as u64,
            restarted: false,
            resumed_from: data.len() as u64
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_space_fails_before_allocating() {
    let data = bytes(1024 * 1024, 11);
    let (base, _) = server(data).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("s.bin");
    for path in ["f", "plain"] {
        let mut t = Task::new(format!("{base}/{path}"), &dest);
        t.space = Some(vz_net::SpaceCheck {
            extra: 1.0,
            margin: u64::MAX / 4,
        });
        let r = dl()
            .download(&t, &Arc::new(Progress::default()), &Control::new())
            .await;
        match r {
            Err(NetError::NoSpace(s)) => {
                assert!(s.need > s.free);
                assert!(s.to_string().contains("espaço insuficiente"), "{s}");
            }
            other => panic!("{path}: {other:?}"),
        }
        assert!(!part_path(&dest).exists());
    }
}
