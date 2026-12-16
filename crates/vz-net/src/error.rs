use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("o servidor respondeu HTTP {0}")]
    Http(u16),
    #[error("falha de rede: {0}")]
    Request(#[from] reqwest::Error),
    #[error("erro ao gravar no disco: {0}")]
    Io(#[from] std::io::Error),
    #[error("o arquivo mudou no servidor durante o download")]
    RemoteChanged,
    #[error("{0}")]
    Protocol(String),
}

impl NetError {
    /// Tentar de novo não vai adiantar.
    pub fn is_permanent(&self) -> bool {
        match self {
            NetError::Http(s) => (400..500).contains(s) && !matches!(s, 408 | 425 | 429),
            NetError::RemoteChanged | NetError::Io(_) => true,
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
