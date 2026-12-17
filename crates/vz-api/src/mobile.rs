use super::*;
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_rustls::{
    rustls::{
        pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
        ServerConfig,
    },
    TlsAcceptor,
};

#[derive(Clone)]
pub struct Pairing {
    origin: String,
    pending: Arc<Mutex<Option<(String, Instant)>>>,
}
impl Pairing {
    pub fn qr(&self) -> Option<(u32, Vec<u8>)> {
        let code = format!("{:032x}", rand::random::<u128>());
        let qr = qrcode::QrCode::new(format!("{}/#{}", self.origin, code)).ok()?;
        let n = qr.width() + 8;
        let mut pixels = vec![255; n * n * 3];
        for y in 0..qr.width() {
            for x in 0..qr.width() {
                if qr[(x, y)] == qrcode::Color::Dark {
                    let pos = ((y + 4) * n + x + 4) * 3;
                    pixels[pos..pos + 3].fill(0);
                }
            }
        }
        *self.pending.lock().unwrap() = Some((code, Instant::now()));
        Some((n as u32, pixels))
    }
    fn consume(&self, code: &str) -> bool {
        let mut pending = self.pending.lock().unwrap();
        if pending
            .as_ref()
            .is_some_and(|(key, issued)| key == code && issued.elapsed() < Duration::from_secs(120))
        {
            pending.take();
            true
        } else {
            false
        }
    }
}
pub fn start(e: Engine, dir: &Dir) -> io::Result<Option<Pairing>> {
    let cfg = e.config();
    let Some(addr) = cfg.remote_bind else {
        return Ok(None);
    };
    let origin = cfg
        .remote_origin
        .ok_or_else(|| io::Error::other("Configure remote_origin"))?;
    let url = url::Url::parse(&origin).map_err(io::Error::other)?;
    if url.scheme() != "https" || url.origin().ascii_serialization() != origin {
        return Err(io::Error::other(
            "remote_origin precisa ser uma origem HTTPS sem barra final",
        ));
    }
    let certs = CertificateDer::pem_file_iter(dir.join("remote.crt"))
        .map_err(io::Error::other)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    let key = PrivateKeyDer::from_pem_file(dir.join("remote.key")).map_err(io::Error::other)?;
    // Mesmo provedor ring usado pelo cliente HTTP do workspace.
    #[allow(deprecated)]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let tls = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(io::Error::other)?;
    let tls = TlsAcceptor::from(Arc::new(tls));
    let listener = std::net::TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let pair = Pairing {
        origin,
        pending: Default::default(),
    };
    let check = pair.clone();
    let session = format!(
        "{:032x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    let app = router(e, session.clone())
        .route(
            "/",
            get(|| async { axum::response::Html(include_str!("mobile.html")) }),
        )
        .route(
            "/pair",
            post(move |Json(code): Json<String>| async move {
                if check.consume(&code) {
                    Ok(Json(session))
                } else {
                    Err(StatusCode::UNAUTHORIZED)
                }
            }),
        )
        .layer(axum::middleware::map_response(
            |mut r: Response| async move {
                r.headers_mut().insert(
                    "cache-control",
                    axum::http::HeaderValue::from_static("no-store"),
                );
                r.headers_mut().insert(
                    "x-frame-options",
                    axum::http::HeaderValue::from_static("DENY"),
                );
                r
            },
        ));
    tokio::spawn(async move {
        let slots = Arc::new(tokio::sync::Semaphore::new(32));
        while let Ok((stream, _)) = listener.accept().await {
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let tls = tls.clone();
            let service = TowerToHyperService::new(app.clone());
            tokio::spawn(async move {
                let _slot = permit;
                if let Ok(Ok(stream)) =
                    tokio::time::timeout(Duration::from_secs(10), tls.accept(stream)).await
                {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(120),
                        Builder::new(TokioExecutor::new())
                            .serve_connection_with_upgrades(TokioIo::new(stream), service),
                    )
                    .await;
                }
            });
        }
    });
    Ok(Some(pair))
}
#[test]
fn pairing_is_single_use() {
    let p = Pairing {
        origin: "https://localhost".into(),
        pending: Default::default(),
    };
    assert!(p.qr().is_some());
    let key = p.pending.lock().unwrap().as_ref().unwrap().0.clone();
    assert!(!p.consume("wrong"));
    assert!(p.consume(&key));
    assert!(!p.consume(&key));
}

#[tokio::test]
async fn local_tls_pairing() {
    let d = tempfile::tempdir().unwrap();
    let cert = std::process::Command::new("openssl")
        .current_dir(d.path())
        .args([
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-x509",
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
            "remote.key",
            "-out",
            "remote.crt",
        ])
        .output();
    let Ok(cert) = cert else { return };
    assert!(cert.status.success());
    let e = Engine::open(d.path()).unwrap();
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let origin = format!("https://{addr}");
    e.update_config(|c| {
        c.remote_bind = Some(addr);
        c.remote_origin = Some(origin.clone())
    })
    .unwrap();
    let p = start(e, d.path()).unwrap().unwrap();
    p.qr().unwrap();
    let key = p.pending.lock().unwrap().as_ref().unwrap().0.clone();
    let cert =
        reqwest::Certificate::from_pem(&fs::read(d.path().join("remote.crt")).unwrap()).unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(cert)
        .build()
        .unwrap();
    let session = client
        .post(format!("{origin}/pair"))
        .json(&key)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<String>()
        .await
        .unwrap();
    assert_eq!(
        client
            .post(format!("{origin}/pair"))
            .json(&key)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(format!("{origin}/downloads"))
            .bearer_auth(session)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}
