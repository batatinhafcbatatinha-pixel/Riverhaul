pub mod mobile;
use axum::{
    extract::{ws::Message, Path, Query, Request, State, WebSocketUpgrade},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Form, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Write},
    path::Path as Dir,
};
use vz_engine::{
    vz_core::{
        events::{Event, NoticeLevel},
        model::LinkId,
        order::{Shift, SortKey},
    },
    Engine,
};
type Reply = Result<Json<Value>, StatusCode>;
fn err<E>(_: E) -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}

fn token(dir: &Dir) -> io::Result<String> {
    let path = dir.join("api.token");
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            let s = format!(
                "{:032x}{:032x}",
                rand::random::<u128>(),
                rand::random::<u128>()
            );
            f.write_all(s.as_bytes())?;
            Ok(s)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let s = fs::read_to_string(path)?;
            if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(s)
        }
        Err(e) => Err(e),
    }
}

#[derive(Deserialize)]
struct Links {
    urls: Vec<String>,
    package: Option<String>,
    #[serde(default)]
    start: bool,
}
fn valid(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}
async fn add(State(e): State<Engine>, Json(l): Json<Links>) -> Reply {
    if l.urls.is_empty() || l.urls.len() > 1000 || !l.urls.iter().all(|u| valid(u)) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let r = e
        .add_links(&l.urls, l.package.as_deref(), l.start)
        .map_err(err)?;
    Ok(Json(
        json!({"packages":r.packages,"duplicates":r.duplicates.len(),"blocked":r.blocked.len(),"executables":r.executables}),
    ))
}
async fn downloads(State(e): State<Engine>) -> Reply {
    let rows=e.snapshot().map_err(err)?.into_iter().map(|v|json!({"id":v.link.id,"package":v.link.package,"name":v.link.name,"host":v.link.host,"size":v.link.size,"done":v.link.done,"state":v.link.state,"speed":v.speed,"connections":v.connections,"speed_limit":v.link.speed_limit})).collect::<Vec<_>>();
    Ok(Json(json!(rows)))
}
async fn control(State(e): State<Engine>, Path((id, action)): Path<(i64, String)>) -> Reply {
    let id = LinkId(id);
    e.link(id).map_err(|_| StatusCode::NOT_FOUND)?;
    match action.as_str() {
        "pause" => e.pause(&[id]),
        "start" => e.start(&[id]),
        // Fura a fila: começa mesmo com as vagas cheias (limite do site vale).
        "now" => e.start_now(&[id]).map(|_| ()),
        // Ordem manual da fila.
        "top" => e.shift(&[id], Shift::Top),
        "up" => e.shift(&[id], Shift::Up),
        "down" => e.shift(&[id], Shift::Down),
        "bottom" => e.shift(&[id], Shift::Bottom),
        _ => return Err(StatusCode::NOT_FOUND),
    }
    .map_err(err)?;
    Ok(Json(json!({"ok":true})))
}
/// Corpo: bytes por segundo, ou `null` para tirar o limite do link.
async fn limit(
    State(e): State<Engine>,
    Path(id): Path<i64>,
    Json(bps): Json<Option<u64>>,
) -> Reply {
    let id = LinkId(id);
    e.link(id).map_err(|_| StatusCode::NOT_FOUND)?;
    e.set_link_limit(&[id], bps).map_err(err)?;
    Ok(Json(json!({"ok":true})))
}
async fn order(State(e): State<Engine>, Json(key): Json<SortKey>) -> Reply {
    e.set_sort(key).map_err(err)?;
    Ok(Json(json!(key)))
}
async fn stats(State(e): State<Engine>) -> Reply {
    let [today, week, month] = e.totals().map_err(err)?;
    Ok(Json(json!({
        "hosts": e.statistics().map_err(err)?,
        "seconds_saved": e.seconds_saved().map_err(err)?,
        "saved_bytes": e.savings().map_err(err)?,
        "today": today, "last_seven_days": week, "month": month
    })))
}
#[derive(Deserialize)]
struct Search {
    q: String,
}
async fn search(State(e): State<Engine>, Query(s): Query<Search>) -> Reply {
    let rows = e.search(&s.q).map_err(err)?;
    Ok(Json(Value::Array(rows.into_iter().map(|(id,name,host,state)|{
        json!({"id":id.abs(),"history":id<0,"name":name,"host":host,"state":state})
    }).collect())))
}
async fn plugins(State(e): State<Engine>) -> Reply {
    Ok(Json(json!(e
        .plugins()
        .0
        .into_iter()
        .map(|p| json!({"id":p.id,"name":p.name,"domains":p.domains,"version":p.version}))
        .collect::<Vec<_>>())))
}
async fn events(State(e): State<Engine>, ws: WebSocketUpgrade) -> Response {
    let mut rx = e.subscribe();
    ws.on_upgrade(move |mut socket| async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            let event = tokio::select! {
                msg=socket.recv()=>match msg{
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                    _=>continue
                },
                event=rx.recv()=>event
            };
            let data = match event {
                Ok(ev) => json!(ev),
                Err(RecvError::Lagged(_)) => json!({"type":"resync"}),
                Err(RecvError::Closed) => break,
            };
            if socket.send(Message::Text(data.to_string())).await.is_err() {
                break;
            }
        }
    })
}
/// Comparação em tempo constante: o tempo de resposta não revela quantos
/// caracteres do token acertaram (importa no acesso remoto).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
fn router(e: Engine, key: String) -> Router {
    let auth = format!("Bearer {key}");
    Router::new()
        .route("/links", post(add))
        .route("/downloads", get(downloads))
        .route("/downloads/:id/:action", post(control))
        .route("/downloads/:id/limit", patch(limit))
        .route("/queue/order", patch(order))
        .route("/stats", get(stats))
        .route("/search", get(search))
        .route("/plugins", get(plugins))
        .route("/events", get(events))
        .route(
            "/openapi.json",
            get(|| async {
                Json(
                    serde_json::from_str::<Value>(include_str!("../../../docs/openapi.json"))
                        .unwrap(),
                )
            }),
        )
        .layer(middleware::from_fn(move |req: Request, next: Next| {
            let ok = req
                .headers()
                .get("authorization")
                .is_some_and(|v| same(v.as_bytes(), auth.as_bytes()));
            async move {
                if ok {
                    next.run(req).await
                } else {
                    StatusCode::UNAUTHORIZED.into_response()
                }
            }
        }))
        .with_state(e)
}
#[derive(Deserialize)]
struct Cnl {
    urls: String,
}
#[derive(Deserialize)]
struct EncryptedLinks {
    crypted: String,
    jk: String,
}
fn decode_links(data: EncryptedLinks) -> Option<String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    // Nunca execute o JavaScript recebido. Aceite apenas uma chave literal.
    let re = regex::Regex::new(r#"(?i)(?:^|return\s*['"])([a-f0-9]{32})(?:$|['"])"#).ok()?;
    let hex = re.captures(data.jk.trim())?.get(1)?.as_str();
    let key = (0..32)
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let bytes = STANDARD
        .decode(data.crypted.trim().replace(' ', "+"))
        .ok()?;
    let plain = vz_engine::vz_plugins::crypto::aes("cbc", true, &key, &bytes, &key).ok()?;
    Some(
        String::from_utf8(plain)
            .ok()?
            .trim_end_matches(|c: char| c.is_control())
            .to_string(),
    )
}
async fn encrypted(
    state: State<(Engine, Consent)>,
    Form(data): Form<EncryptedLinks>,
) -> Result<&'static str, StatusCode> {
    let urls = decode_links(data).ok_or(StatusCode::BAD_REQUEST)?;
    collect(state, Form(Cnl { urls })).await
}
type Consent = fn(usize, &str) -> bool;
async fn collect(
    State((e, consent)): State<(Engine, Consent)>,
    Form(data): Form<Cnl>,
) -> Result<&'static str, StatusCode> {
    let urls = data
        .urls
        .split_whitespace()
        .map(String::from)
        .collect::<Vec<_>>();
    if urls.is_empty() || urls.len() > 100 || !urls.iter().all(|u| valid(u)) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let host = url::Url::parse(&urls[0])
        .map_err(err)?
        .host_str()
        .unwrap_or_default()
        .to_string();
    let count = urls.len();
    if !tokio::task::spawn_blocking(move || consent(count, &host))
        .await
        .map_err(err)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    e.add_links(&urls, None, false).map_err(err)?;
    Ok("success\r\n")
}
fn serve(e: Engine, port: u16, app: Router) {
    tokio::spawn(async move {
        let result = async {
            let listener =
                tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
            axum::serve(listener, app).await
        }
        .await;
        if let Err(error) = result {
            e.bus().emit(Event::Notice {
                level: NoticeLevel::Warning,
                text: format!("Serviço local na porta {port}: {error}"),
            })
        }
    });
}
pub fn start(e: Engine, dir: &Dir, consent: Consent) {
    let cfg = e.config();
    if cfg.api_enabled {
        match token(dir) {
            Ok(key) => serve(e.clone(), cfg.api_port, router(e.clone(), key)),
            Err(_) => e.bus().emit(Event::Notice {
                level: NoticeLevel::Error,
                text: "Não foi possível abrir api.token".into(),
            }),
        }
    }
    if cfg.click_n_load {
        let app = Router::new()
            .route("/jdcheck.js", get(|| async { "var jdownloader=true;" }))
            .route("/flash/add", post(collect))
            .route("/flash/addcrypted2", post(encrypted))
            .layer(axum::extract::DefaultBodyLimit::max(65536))
            .with_state((e.clone(), consent));
        serve(e, 9666, app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cnl_literal() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let key = [0u8; 16];
        let mut data = b"https://test.example/a\r\n".to_vec();
        data.resize(32, 0);
        let bytes = vz_engine::vz_plugins::crypto::aes("cbc", false, &key, &data, &key).unwrap();
        let decoded = decode_links(EncryptedLinks {
            crypted: STANDARD.encode(bytes),
            jk: format!("function f(){{return '{}';}}", "0".repeat(32)),
        });
        assert_eq!(decoded.as_deref(), Some("https://test.example/a"));
    }
    #[tokio::test]
    async fn local_api() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let dir = tempfile::tempdir().unwrap();
        let key = token(dir.path()).unwrap();
        assert_eq!(key, token(dir.path()).unwrap());
        let e = Engine::open(dir.path()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = router(e.clone(), key.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(
            client
                .get(format!("{base}/downloads"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        let mut handshake = format!("{}/events", base.replace("http://", "ws://"))
            .into_client_request()
            .unwrap();
        handshake
            .headers_mut()
            .insert("authorization", format!("Bearer {key}").parse().unwrap());
        let (mut events, _) = tokio_tungstenite::connect_async(handshake).await.unwrap();
        let response = client
            .post(format!("{base}/links"))
            .bearer_auth(&key)
            .json(&json!({"urls":["https://example.org/test.zip"],"package":"Férias"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let msg = events.next().await.unwrap().unwrap();
                let item: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
                if item["type"] == "links_added" {
                    break;
                }
            }
        })
        .await
        .unwrap();
        for route in [
            "downloads",
            "plugins",
            "stats",
            "search?q=ferias",
            "openapi.json",
        ] {
            let result = client
                .get(format!("{base}/{route}"))
                .bearer_auth(&key)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            if route.starts_with("search") {
                assert_eq!(result[0]["host"], "example.org")
            }
        }
        server.abort();
    }
}
