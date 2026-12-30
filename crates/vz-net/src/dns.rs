//! Resolução de nomes com reserva por DNS sobre HTTPS (DoH).
//!
//! Primeiro o DNS do sistema. Se ele não achar o nome (alguns provedores e
//! roteadores "somem" com domínios), pergunta ao DNS público da Cloudflare
//! (1.1.1.1) e, se preciso, ao do Google (8.8.8.8), por HTTPS. Os servidores
//! são acessados pelo IP, então a reserva não depende do DNS que falhou.

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static FALLBACK: AtomicBool = AtomicBool::new(true);

/// Liga ou desliga a reserva por DoH (configuração do usuário). Vale para os
/// próximos nomes resolvidos, em todos os clientes.
pub fn set_fallback(on: bool) {
    FALLBACK.store(on, Ordering::Relaxed);
}

pub fn fallback_enabled() -> bool {
    FALLBACK.load(Ordering::Relaxed)
}

const SERVERS: &[&str] = &["https://1.1.1.1/dns-query", "https://8.8.8.8/resolve"];

type Cache = Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn doh_client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(8))
            .build()
            .expect("cliente DoH")
    })
}

/// Resolvedor para o `reqwest`: sistema primeiro, DoH na falha.
#[derive(Clone, Debug, Default)]
pub struct Resolver {
    /// Recusa nomes que levam a endereços locais (para pedidos de plugins).
    block_local: bool,
}

impl Resolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Para clientes de plugins: um domínio não pode levar à rede local.
    pub fn blocking_local() -> Self {
        Self { block_local: true }
    }

    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let block_local = self.block_local;
        let host = name.as_str().to_string();
        Box::pin(async move {
            let ips = lookup(&host).await?;
            let ips: Vec<IpAddr> = if block_local {
                ips.into_iter().filter(|ip| !is_local_ip(*ip)).collect()
            } else {
                ips
            };
            if ips.is_empty() {
                return Err(format!("{host} leva a um endereço da rede local").into());
            }
            let addrs: Addrs = Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

async fn lookup(host: &str) -> Result<Vec<IpAddr>, BoxError> {
    let system = tokio::net::lookup_host((host, 0))
        .await
        .map(|it| it.map(|a| a.ip()).collect::<Vec<_>>());
    match system {
        Ok(v) if !v.is_empty() => Ok(v),
        other => {
            if !fallback_enabled() {
                return Err(match other {
                    Err(e) => e.into(),
                    Ok(_) => format!("{host}: nenhum endereço").into(),
                });
            }
            doh(host).await.map_err(|e| {
                let sys = match other {
                    Err(e) => e.to_string(),
                    Ok(_) => "nenhum endereço".into(),
                };
                format!("{host} não foi encontrado (DNS do sistema: {sys}; DNS seguro: {e})").into()
            })
        }
    }
}

/// Consulta A e AAAA por DoH (formato JSON), com cache pelo TTL.
pub async fn doh(host: &str) -> Result<Vec<IpAddr>, String> {
    let key = host.to_ascii_lowercase();
    if let Some((ips, until)) = cache().lock().unwrap().get(&key) {
        if *until > Instant::now() {
            return Ok(ips.clone());
        }
    }
    let mut last_err = String::from("sem resposta");
    for server in SERVERS {
        let mut ips = Vec::new();
        let mut ttl = u64::MAX;
        let mut answered = false;
        for kind in ["A", "AAAA"] {
            match query(server, &key, kind).await {
                Ok((found, t)) => {
                    answered = true;
                    ttl = ttl.min(t);
                    ips.extend(found);
                }
                Err(e) => last_err = e,
            }
        }
        if !answered {
            continue;
        }
        if ips.is_empty() {
            return Err("o domínio não existe".into());
        }
        let ttl = Duration::from_secs(ttl.clamp(30, 3600));
        cache()
            .lock()
            .unwrap()
            .insert(key, (ips.clone(), Instant::now() + ttl));
        return Ok(ips);
    }
    Err(last_err)
}

async fn query(server: &str, host: &str, kind: &str) -> Result<(Vec<IpAddr>, u64), String> {
    let resp = doh_client()
        .get(server)
        .query(&[("name", host), ("type", kind)])
        .header("accept", "application/dns-json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let text = resp.text().await.map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(parse_answer(&v))
}

/// Endereços (A/AAAA) e o menor TTL de uma resposta DoH em JSON.
fn parse_answer(v: &serde_json::Value) -> (Vec<IpAddr>, u64) {
    let mut ips = Vec::new();
    let mut ttl = u64::MAX;
    for a in v["Answer"].as_array().into_iter().flatten() {
        let t = a["type"].as_u64().unwrap_or(0);
        if t != 1 && t != 28 {
            continue;
        }
        if let Some(ip) = a["data"].as_str().and_then(|d| d.parse::<IpAddr>().ok()) {
            ips.push(ip);
            ttl = ttl.min(a["TTL"].as_u64().unwrap_or(300));
        }
    }
    (ips, if ttl == u64::MAX { 300 } else { ttl })
}

/// Endereço de rede local, loopback, link-local, CGNAT ou ULA.
pub fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || o[0] == 0
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_doh_json() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"Status":0,"Answer":[
              {"name":"a.com","type":5,"TTL":60,"data":"b.com."},
              {"name":"b.com","type":1,"TTL":120,"data":"104.21.24.40"},
              {"name":"b.com","type":1,"TTL":90,"data":"172.67.216.195"}]}"#,
        )
        .unwrap();
        let (ips, ttl) = parse_answer(&v);
        assert_eq!(
            ips,
            [
                "104.21.24.40".parse::<IpAddr>().unwrap(),
                "172.67.216.195".parse().unwrap()
            ]
        );
        assert_eq!(ttl, 90);
        assert!(parse_answer(&serde_json::json!({"Status": 3})).0.is_empty());
    }

    #[test]
    fn local_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.5",
            "192.168.1.1",
            "100.64.0.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.0.1",
        ] {
            assert!(is_local_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "104.21.24.40", "2606:4700::1111"] {
            assert!(!is_local_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    /// Rede de verdade: `cargo test -p vz-net dns_live -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn dns_live() {
        let ips = doh("archive.org").await.unwrap();
        assert!(!ips.is_empty());
        assert!(doh("nao-existe-riverhaul-teste.invalid").await.is_err());
        // Domínio que alguns provedores escondem: com a reserva, conecta.
        if let Ok(host) = std::env::var("RIVERHAUL_DNS_BLOCKED") {
            let c = reqwest::Client::builder()
                .dns_resolver(Resolver::new().shared())
                .build()
                .unwrap();
            let r = c.get(format!("https://{host}/")).send().await.unwrap();
            println!("{host}: HTTP {}", r.status());
        }
    }
}
