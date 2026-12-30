//! HTTP controlado para plugins.
//!
//! Cada chamada de plugin ganha uma [`Session`] com cookie jar próprio. As
//! respostas têm tamanho limitado, só `http`/`https` são aceitos e endereços
//! da rede local ficam de fora (um plugin não fala com o roteador do usuário).
//! Nos testes, [`Http`] é trocado por respostas prontas.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

/// Navegador comum: muitos sites recusam clientes que não parecem um.
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                              (KHTML, like Gecko) Chrome/143.0 Safari/537.36";

/// Corpo máximo lido de uma resposta (o plugin lê páginas, não arquivos).
pub const MAX_BODY: usize = 8 * 1024 * 1024;

/// Requisições por chamada de plugin (evita laço infinito batendo no site).
pub const MAX_REQUESTS: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub follow_redirects: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// URL final (depois dos redirecionamentos).
    pub url: String,
    /// Nomes em minúsculas.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

pub trait Http: Send + Sync {
    fn session(&self) -> Box<dyn Session>;
}

/// Sequência de requisições de uma chamada (compartilha cookies).
pub trait Session {
    fn seed_cookie(&mut self, _domain: &str, _cookie: &str) {}
    fn send(&mut self, req: Request) -> Result<Response, String>;

    /// Cookies que o downloader deve mandar para `url`.
    fn cookie_header(&self, _url: &str) -> Option<String> {
        None
    }
}

/// HTTP de verdade (reqwest), bloqueando no runtime tokio. Só pode ser
/// usado fora de uma tarefa async (o plugin roda em `spawn_blocking`).
pub struct Web {
    handle: tokio::runtime::Handle,
    allow_local: bool,
}

impl Web {
    pub fn new(handle: tokio::runtime::Handle) -> Self {
        Self {
            handle,
            allow_local: false,
        }
    }

    /// Libera endereços locais (testes com servidor em 127.0.0.1).
    pub fn allow_local(mut self) -> Self {
        self.allow_local = true;
        self
    }
}

impl Http for Web {
    fn session(&self) -> Box<dyn Session> {
        Box::new(WebSession::new(self.handle.clone(), self.allow_local))
    }
}

struct WebSession {
    handle: tokio::runtime::Handle,
    jar: Arc<reqwest::cookie::Jar>,
    follow: Option<reqwest::Client>,
    manual: Option<reqwest::Client>,
    allow_local: bool,
    count: usize,
}

impl WebSession {
    fn new(handle: tokio::runtime::Handle, allow_local: bool) -> Self {
        Self {
            handle,
            jar: Arc::new(reqwest::cookie::Jar::default()),
            follow: None,
            manual: None,
            allow_local,
            count: 0,
        }
    }

    fn client(&mut self, follow: bool) -> Result<reqwest::Client, String> {
        let slot = if follow {
            &mut self.follow
        } else {
            &mut self.manual
        };
        if let Some(c) = slot {
            return Ok(c.clone());
        }
        let allow_local = self.allow_local;
        let policy = if follow {
            reqwest::redirect::Policy::custom(move |a| {
                if a.previous().len() >= 10 {
                    a.error("redirecionamentos demais")
                } else if !allow_local && is_local(a.url()) {
                    a.error("redirecionado para um endereço local")
                } else {
                    a.follow()
                }
            })
        } else {
            reqwest::redirect::Policy::none()
        };
        let c = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .cookie_provider(self.jar.clone())
            .redirect(policy)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .dns_resolver(if allow_local {
                vz_net::dns::Resolver::new().shared()
            } else {
                vz_net::dns::Resolver::blocking_local().shared()
            })
            .build()
            .map_err(|e| format!("não foi possível iniciar o HTTP: {e}"))?;
        *slot = Some(c.clone());
        Ok(c)
    }
}

fn is_local(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => is_local_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => is_local_ip(IpAddr::V6(ip)),
        None => true,
    }
}

fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]) // CGNAT
        }
        IpAddr::V6(v) => {
            v.is_loopback()
                || v.is_unspecified()
                || (v.segments()[0] & 0xfe00) == 0xfc00 // ULA
                || (v.segments()[0] & 0xffc0) == 0xfe80 // link-local
                || v.to_ipv4_mapped().is_some_and(|m| is_local_ip(IpAddr::V4(m)))
        }
    }
}

impl Session for WebSession {
    fn seed_cookie(&mut self, domain: &str, cookie: &str) {
        if let Ok(url) = reqwest::Url::parse(&format!("https://{domain}/")) {
            for pair in cookie.split(';').map(str::trim).filter(|s| s.contains('=')) {
                // Com Domain a sessão vale também em www. e nos outros
                // subdomínios; o prefixo __Host- proíbe esse atributo.
                let scope = if pair.starts_with("__Host-") {
                    String::new()
                } else {
                    format!("; Domain={domain}")
                };
                self.jar
                    .add_cookie_str(&format!("{pair}; Path=/; Secure; HttpOnly{scope}"), &url);
            }
        }
    }
    fn send(&mut self, req: Request) -> Result<Response, String> {
        self.count += 1;
        if self.count > MAX_REQUESTS {
            return Err(format!("o plugin passou de {MAX_REQUESTS} requisições"));
        }
        let url =
            reqwest::Url::parse(&req.url).map_err(|_| format!("URL inválida: {}", req.url))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("só http e https são permitidos ({})", url.scheme()));
        }
        if !self.allow_local && is_local(&url) {
            return Err(format!("endereço local não permitido ({})", url));
        }
        let method = reqwest::Method::from_bytes(req.method.to_ascii_uppercase().as_bytes())
            .map_err(|_| format!("método HTTP inválido: {}", req.method))?;
        let client = self.client(req.follow_redirects)?;
        let mut rb = client.request(method, url.clone());
        for (k, v) in &req.headers {
            // Cookie do plugin entra no jar da sessão: vale nas próximas
            // requisições e não apaga os cookies que o site já definiu.
            if k.eq_ignore_ascii_case("cookie") {
                for pair in v.split(';').map(str::trim).filter(|p| p.contains('=')) {
                    self.jar.add_cookie_str(&format!("{pair}; Path=/"), &url);
                }
                continue;
            }
            rb = rb.header(k.as_str(), v.as_str());
        }
        if let Some(b) = req.body {
            rb = rb.body(b);
        }
        self.handle.block_on(async move {
            let mut resp = rb.send().await.map_err(|e| describe(&e))?;
            let status = resp.status().as_u16();
            let final_url = resp.url().to_string();
            let headers = resp
                .headers()
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().to_ascii_lowercase(),
                        String::from_utf8_lossy(v.as_bytes()).into_owned(),
                    )
                })
                .collect();
            let mut body = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| describe(&e))? {
                let room = MAX_BODY - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                if body.len() >= MAX_BODY {
                    break; // página grande demais: o resto não interessa
                }
            }
            Ok(Response {
                status,
                url: final_url,
                headers,
                body: String::from_utf8_lossy(&body).into_owned(),
            })
        })
    }

    fn cookie_header(&self, url: &str) -> Option<String> {
        use reqwest::cookie::CookieStore;
        let url = reqwest::Url::parse(url).ok()?;
        self.jar
            .cookies(&url)
            .and_then(|v| v.to_str().ok().map(str::to_string))
    }
}

fn describe(e: &reqwest::Error) -> String {
    let host = e
        .url()
        .and_then(|u| u.host_str())
        .unwrap_or("o site")
        .to_string();
    if e.is_timeout() {
        format!("{host} demorou demais para responder")
    } else if e.is_connect() {
        format!("não foi possível conectar a {host}")
    } else if e.is_redirect() {
        format!("{host}: redirecionamento recusado ({e})")
    } else {
        format!("falha de rede com {host}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses_are_detected() {
        for u in [
            "http://localhost/x",
            "http://127.0.0.1:9666/",
            "http://192.168.0.1/",
            "http://10.1.2.3/",
            "http://[::1]/",
            "http://roteador.local/",
            "http://100.64.0.1/",
        ] {
            assert!(is_local(&reqwest::Url::parse(u).unwrap()), "{u}");
        }
        for u in [
            "https://exemplo.com/",
            "http://8.8.8.8/",
            "http://[2001:db8::1]/",
        ] {
            assert!(!is_local(&reqwest::Url::parse(u).unwrap()), "{u}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn saved_session_reaches_subdomains_and_no_other_site() {
        let mut s = Web::new(tokio::runtime::Handle::current()).session();
        s.seed_cookie("site.com", "sessao=1");
        for url in ["https://site.com/", "https://www.site.com/x"] {
            assert_eq!(s.cookie_header(url).as_deref(), Some("sessao=1"), "{url}");
        }
        for url in ["https://outrosite.com/", "http://www.site.com/"] {
            assert_eq!(s.cookie_header(url), None, "{url}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refuses_local_and_odd_schemes() {
        let web = Web::new(tokio::runtime::Handle::current());
        let r = tokio::task::spawn_blocking(move || {
            let mut s = web.session();
            let get = |url: &str| Request {
                method: "GET".into(),
                url: url.into(),
                follow_redirects: true,
                ..Request::default()
            };
            (
                s.send(get("http://127.0.0.1:1/")).unwrap_err(),
                s.send(get("file:///C:/Windows/win.ini")).unwrap_err(),
            )
        })
        .await
        .unwrap();
        assert!(r.0.contains("local"), "{}", r.0);
        assert!(r.1.contains("http"), "{}", r.1);
    }
}
