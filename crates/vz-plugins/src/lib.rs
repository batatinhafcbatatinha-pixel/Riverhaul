//! Plugins de sites.
//!
//! Um plugin transforma o link que o usuário colou (`https://site.com/f/abc`)
//! no endereço que realmente baixa o arquivo, com cabeçalhos e cookies.
//!
//! - [`HostPlugin`]: a interface comum, para plugins nativos (Rust) e JS.
//! - [`js::JsPlugin`]: plugin em JavaScript, rodando isolado no QuickJS com
//!   uma API restrita (`ctx.http`, `ctx.html`, `ctx.regex`, `ctx.storage`…).
//! - [`Registry`]: os plugins ativos, trocados de uma vez (`arc-swap`) quando
//!   um arquivo da pasta `plugins/` muda ([`Registry::watch`]).
//!
//! O guia para escrever plugins está em `docs/PLUGINS.md`.

pub mod builtin;
pub mod captcha;
pub mod crypto;
pub mod http;
pub mod js;
pub mod manifest;
pub mod registry;
pub mod storage;
mod templates;

use async_trait::async_trait;
use vz_core::model::{Checksum, Link};

pub use manifest::Manifest;
pub use registry::PluginWatcher;
pub use registry::{PluginInfo, Registry, ReloadReport, Source};

/// O que o plugin devolve: como baixar o arquivo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolved {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Nome definitivo, se o plugin souber.
    pub name: Option<String>,
    /// Conexões máximas que o host aceita para este arquivo.
    pub max_connections: Option<u8>,
    /// Hash informado pelo site (conferido depois do download).
    pub hash: Option<Checksum>,
    /// Senha que o site mostrou (ex.: do arquivo compactado). Vira a senha do
    /// pacote, se ele ainda não tiver uma.
    pub password: Option<String>,
    /// O arquivo chega cifrado (MEGA): decifrado depois do download.
    pub decrypt: Option<vz_core::model::Cipher>,
}

/// Um item de uma lista expandida (pasta, galeria, post com vários arquivos).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expanded {
    pub url: String,
    pub name: Option<String>,
    pub size: Option<u64>,
    /// Pacote sugerido (ex.: título da pasta). `None`: o da lista.
    pub package: Option<String>,
    /// Senha do pacote, se o site informar.
    pub password: Option<String>,
    /// Hash informado pela lista (conferido depois do download).
    pub hash: Option<Checksum>,
    /// O link é a continuação desta mesma lista (próxima página), não uma
    /// lista dentro dela.
    pub next: bool,
}

/// Situação da conta informada pelo próprio site (`account` do plugin).
/// Campos `None`: o site não informa.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountStatus {
    /// A sessão ainda entra na conta.
    pub valid: bool,
    pub premium: Option<bool>,
    /// Fim do plano, em segundos Unix.
    pub expires: Option<i64>,
    /// Tráfego que ainda pode ser baixado, em bytes.
    pub traffic_left: Option<u64>,
    /// Observação do site ("plano Pro", "limite diário").
    pub message: Option<String>,
}

/// Erro de plugin, já em texto para o usuário.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PluginError {
    #[error("Captcha pendente")]
    Captcha,
    /// O plugin rodou e informou um problema ("arquivo removido").
    #[error("{0}")]
    Failed(String),
    /// O plugin não carrega ou quebrou (erro de programação, tempo esgotado).
    #[error("plugin {plugin}: {message}")]
    Broken { plugin: String, message: String },
    /// O link pede senha (ou a senha do pacote está errada).
    #[error("{0}")]
    NeedsPassword(String),
    /// O site pediu para esperar (limite de downloads gratuitos etc.).
    #[error("{message}")]
    RetryLater { seconds: u64, message: String },
    /// O site só oferece o vídeo em streaming (HLS/DASH): o download vai
    /// pelo yt-dlp com a URL original.
    #[error("{0}")]
    UseYtdlp(String),
}

#[async_trait]
pub trait HostPlugin: Send + Sync {
    fn manifest(&self) -> &Manifest;

    /// Endereço final do arquivo, com cabeçalhos e cookies.
    async fn resolve(&self, link: &Link) -> Result<Resolved, PluginError>;

    /// Expande uma URL de lista em links (só para `manifest.list_patterns`).
    async fn expand(&self, _link: &Link) -> Result<Vec<Expanded>, PluginError> {
        Err(PluginError::Failed("este plugin não expande listas".into()))
    }

    /// Situação da conta salva para `domain`, consultada no site.
    /// `Ok(None)`: o plugin não sabe consultar ou não há sessão salva.
    async fn account(&self, _domain: &str) -> Result<Option<AccountStatus>, PluginError> {
        Ok(None)
    }

    /// Este plugin cuida da URL (arquivo ou lista)?
    fn accepts(&self, url: &str) -> bool {
        self.manifest().matches(url) || self.expands(url)
    }

    /// A URL é uma lista que este plugin expande.
    fn expands(&self, url: &str) -> bool {
        self.manifest().matches_list(url)
    }
}
