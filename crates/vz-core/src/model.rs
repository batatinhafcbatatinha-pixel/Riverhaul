//! Tipos centrais: pacotes, links e seus estados.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub i64);

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

id_type!(PackageId);
id_type!(LinkId);

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low = -1,
    #[default]
    Normal = 0,
    High = 1,
}

impl Priority {
    pub fn from_i64(v: i64) -> Self {
        match v {
            i64::MIN..=-1 => Self::Low,
            0 => Self::Normal,
            _ => Self::High,
        }
    }
}

/// Estado de um link. A ordem das variantes segue o ciclo de vida.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LinkState {
    /// No coletor, ainda não confirmado para download.
    Collected,
    /// Na fila, aguardando vaga.
    Queued,
    /// Esperando algo específico (vaga no host, captcha, tempo de espera do host).
    Waiting {
        reason: String,
    },
    Downloading,
    Paused,
    /// Hash / antivírus em andamento.
    Verifying,
    Extracting,
    Finished,
    Failed {
        reason: String,
    },
    /// Ignorado de propósito (ex.: duplicado).
    Skipped {
        reason: String,
    },
}

impl LinkState {
    /// Ocupa (ou está prestes a ocupar) uma vaga de download.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Downloading | Self::Verifying | Self::Extracting)
    }

    /// Não vai mais mudar sem ação do usuário.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Finished | Self::Failed { .. } | Self::Skipped { .. }
        )
    }

    /// Pode ser escolhido pelo agendador.
    pub fn is_runnable(&self) -> bool {
        matches!(self, Self::Queued)
    }

    /// Nome curto e estável, usado no banco e na API.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Collected => "collected",
            Self::Queued => "queued",
            Self::Waiting { .. } => "waiting",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Verifying => "verifying",
            Self::Extracting => "extracting",
            Self::Finished => "finished",
            Self::Failed { .. } => "failed",
            Self::Skipped { .. } => "skipped",
        }
    }

    /// Texto explicativo associado ao estado, se houver.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Waiting { reason } | Self::Failed { reason } | Self::Skipped { reason } => {
                Some(reason)
            }
            _ => None,
        }
    }

    /// Reconstrói a partir de `kind()` + `reason()` (formato do banco).
    pub fn from_parts(kind: &str, reason: Option<String>) -> Self {
        let r = reason.unwrap_or_default();
        match kind {
            "collected" => Self::Collected,
            "queued" => Self::Queued,
            "waiting" => Self::Waiting { reason: r },
            "downloading" => Self::Downloading,
            "verifying" => Self::Verifying,
            "extracting" => Self::Extracting,
            "paused" => Self::Paused,
            "finished" => Self::Finished,
            "skipped" => Self::Skipped { reason: r },
            "failed" => Self::Failed { reason: r },
            other => Self::Failed {
                reason: format!("estado desconhecido: {other}"),
            },
        }
    }
}

/// Cifra de um arquivo que chega criptografado (MEGA): AES-128-CTR com o
/// contador começando em `iv`. `mega_mac`: MAC do MEGA (8 bytes), conferido
/// enquanto o arquivo é decifrado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cipher {
    pub key: [u8; 16],
    pub iv: [u8; 16],
    pub mega_mac: Option<[u8; 8]>,
}

/// Hash informado pela fonte ou calculado.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checksum {
    /// `md5`, `sha1`, `sha256`, `crc32`.
    pub algo: String,
    /// Hex minúsculo.
    pub hex: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub id: LinkId,
    pub package: PackageId,
    /// URL como o usuário colou.
    pub url: String,
    /// Host (para limites, estatísticas e ordenação por fonte).
    pub host: String,
    /// Nome do arquivo (do plugin ou da URL).
    pub name: String,
    /// Tamanho total, se conhecido.
    pub size: Option<u64>,
    /// Bytes já baixados.
    pub done: u64,
    pub state: LinkState,
    pub priority: Priority,
    /// Posição manual dentro da fila (menor = antes).
    pub position: i64,
    /// Momento em que entrou no programa (Unix, segundos).
    pub added_at: i64,
    pub expected_hash: Option<Checksum>,
    /// Limite só deste link, em bytes/s (além do global).
    #[serde(default)]
    pub speed_limit: Option<u64>,
    /// Senha do pacote (para o site ou para o arquivo compactado). Vem do
    /// pacote; não é gravada no link.
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
}

impl Link {
    /// Bytes que faltam; desconhecido se o tamanho não é conhecido.
    pub fn remaining(&self) -> Option<u64> {
        self.size.map(|s| s.saturating_sub(self.done))
    }

    pub fn progress(&self) -> Option<f32> {
        match self.size {
            Some(0) => Some(1.0),
            Some(s) => Some((self.done as f64 / s as f64).min(1.0) as f32),
            None => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub id: PackageId,
    pub name: String,
    /// Pasta de destino deste pacote.
    pub dest: PathBuf,
    pub priority: Priority,
    pub position: i64,
    pub added_at: i64,
    /// Extrair ao terminar (None = seguir configuração global).
    pub extract: Option<bool>,
    /// Senha do pacote: link protegido por senha ou arquivo compactado com senha.
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
}

/// Host de uma URL, sem `www.` e em minúsculas. Não valida a URL a fundo.
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = if auth.starts_with('[') {
        auth.split_once(']')
            .map_or(auth, |(h, _)| h)
            .trim_start_matches('[')
    } else {
        auth.split(':').next().unwrap_or("")
    };
    host.trim_start_matches("www.").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://www.Example.com/a/b?c"), "example.com");
        assert_eq!(host_of("http://user:pw@files.x.org:8080/f"), "files.x.org");
        assert_eq!(host_of("https://[::1]:9666/x"), "::1");
        assert_eq!(host_of("mega.nz/file/abc"), "mega.nz");
    }

    #[test]
    fn state_roundtrip() {
        for s in [
            LinkState::Collected,
            LinkState::Queued,
            LinkState::Downloading,
            LinkState::Verifying,
            LinkState::Extracting,
            LinkState::Paused,
            LinkState::Finished,
            LinkState::Failed {
                reason: "404".into(),
            },
            LinkState::Waiting {
                reason: "captcha".into(),
            },
            LinkState::Skipped {
                reason: "duplicado".into(),
            },
        ] {
            let back = LinkState::from_parts(s.kind(), s.reason().map(str::to_owned));
            assert_eq!(back, s);
        }
    }

    #[test]
    fn remaining_and_progress() {
        let mut l = Link {
            id: LinkId(1),
            package: PackageId(1),
            url: String::new(),
            host: String::new(),
            name: String::new(),
            size: Some(200),
            done: 50,
            state: LinkState::Queued,
            priority: Priority::Normal,
            position: 0,
            added_at: 0,
            expected_hash: None,
            speed_limit: None,
            password: None,
        };
        assert_eq!(l.remaining(), Some(150));
        assert_eq!(l.progress(), Some(0.25));
        l.size = None;
        assert_eq!(l.remaining(), None);
        assert_eq!(l.progress(), None);
    }

    #[test]
    fn priority_order() {
        assert!(Priority::High > Priority::Normal && Priority::Normal > Priority::Low);
        assert_eq!(Priority::from_i64(Priority::High as i64), Priority::High);
        assert_eq!(Priority::from_i64(-5), Priority::Low);
    }
}
