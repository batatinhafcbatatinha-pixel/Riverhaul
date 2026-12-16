use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("o servidor respondeu HTTP {0}")]
    Http(u16),
    #[error("{}", describe(.0))]
    Request(#[from] reqwest::Error),
    #[error("erro ao gravar no disco: {0}")]
    Io(#[from] std::io::Error),
    #[error("o arquivo mudou no servidor durante o download")]
    RemoteChanged,
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    NoSpace(vz_guard::space::Shortage),
}

/// Erro de rede em português, sem jargão da biblioteca.
fn describe(e: &reqwest::Error) -> String {
    let chain = {
        let mut s = String::new();
        let mut cur: Option<&dyn std::error::Error> = Some(e);
        while let Some(c) = cur {
            s.push_str(&c.to_string().to_lowercase());
            s.push(' ');
            cur = c.source();
        }
        s
    };
    let host = e.url().and_then(|u| u.host_str()).unwrap_or("o servidor");
    if e.is_timeout() {
        format!("{host} demorou demais para responder")
    } else if chain.contains("dns") || chain.contains("resolve") || chain.contains("no such host") {
        format!("endereço não encontrado ({host})")
    } else if chain.contains("certificate") || chain.contains("tls") {
        format!("conexão segura com {host} falhou (certificado)")
    } else if e.is_connect() {
        if chain.contains("refused") || chain.contains("recus") || chain.contains("10061") {
            format!("{host} recusou a conexão")
        } else {
            format!("não foi possível conectar a {host}")
        }
    } else if e.is_body() || e.is_decode() {
        format!("a conexão com {host} caiu no meio do download")
    } else {
        format!("falha de rede com {host}")
    }
}

impl NetError {
    /// Tentar de novo não vai adiantar.
    pub fn is_permanent(&self) -> bool {
        match self {
            NetError::Http(s) => (400..500).contains(s) && !matches!(s, 408 | 425 | 429),
            NetError::RemoteChanged | NetError::Io(_) | NetError::NoSpace(_) => true,
            NetError::Request(_) | NetError::Protocol(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert!(NetError::Http(404).is_permanent());
        assert!(NetError::Http(403).is_permanent());
        assert!(!NetError::Http(429).is_permanent());
        assert!(!NetError::Http(503).is_permanent());
        assert!(!NetError::Protocol("x".into()).is_permanent());
        assert!(NetError::RemoteChanged.is_permanent());
    }
}
