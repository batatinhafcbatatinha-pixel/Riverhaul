//! Configuração do usuário (`config.toml`).
//!
//! Campos ausentes no arquivo assumem o padrão, então versões novas do
//! programa leem configs antigas sem quebrar.

use crate::order::SortKey;
use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Conexões por arquivo: automático ou número fixo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connections {
    Auto,
    Fixed(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractWorkers {
    Fixed(u8),
    /// Ajusta conforme CPU e RAM livres.
    Auto {
        max_cpu_percent: u8,
        min_free_ram_mb: u32,
    },
}

/// O que fazer quando o arquivo baixado é idêntico (mesmo SHA-256) a um
/// já baixado antes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateAction {
    /// Mantém as duas cópias e avisa.
    #[default]
    Keep,
    /// Apaga a cópia nova.
    Delete,
    /// Troca a cópia nova por um hardlink para a antiga (mesmo disco).
    Hardlink,
}

/// Teto para um número fixo de downloads simultâneos.
pub const MAX_PARALLEL: u16 = 999;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub download_dir: PathBuf,
    /// Downloads ao mesmo tempo; 0 = sem limite.
    pub max_parallel: u16,
    pub connections: Connections,
    /// Limite global em bytes/s; `None` = sem limite.
    pub speed_limit: Option<u64>,
    pub sort: SortKey,
    /// Começar a baixar assim que o link é coletado.
    pub autostart: bool,
    pub watch_clipboard: bool,
    pub extract: bool,
    pub extract_workers: ExtractWorkers,
    pub delete_archives_after_extract: bool,
    pub verify_hash: bool,
    pub defender_scan: bool,
    /// Não baixar se o site informa um hash que já temos no disco.
    pub skip_duplicates: bool,
    /// Depois de baixar, se for idêntico a um arquivo antigo.
    pub duplicates: DuplicateAction,
    /// Avisar ao adicionar links de executáveis (`.exe`, `.msi`, `.bat`…).
    pub warn_executables: bool,
    /// Domínios que nunca são baixados (inclui subdomínios).
    pub blocked_domains: Vec<String>,
    /// Se o DNS do sistema não achar um site, perguntar a um DNS público por
    /// HTTPS (Cloudflare, Google). Alguns provedores escondem domínios.
    pub dns_fallback: bool,
    /// Folga exigida além do tamanho do pacote, em MB.
    pub disk_margin_mb: u64,
    pub notify_finished: bool,
    pub notify_failed: bool,
    pub theme: Theme,
    pub api_enabled: bool,
    pub api_port: u16,
    /// Click'n'Load (porta 9666) para extensões de navegador.
    pub click_n_load: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            download_dir: dirs::download_dir().unwrap_or_else(|| PathBuf::from("Downloads")),
            max_parallel: 5,
            connections: Connections::Auto,
            speed_limit: None,
            sort: SortKey::Manual,
            autostart: false,
            watch_clipboard: true,
            extract: true,
            extract_workers: ExtractWorkers::Auto {
                max_cpu_percent: 70,
                min_free_ram_mb: 2048,
            },
            delete_archives_after_extract: false,
            verify_hash: true,
            defender_scan: cfg!(windows),
            skip_duplicates: true,
            duplicates: DuplicateAction::Keep,
            warn_executables: true,
            blocked_domains: Vec::new(),
            dns_fallback: true,
            disk_margin_mb: 512,
            notify_finished: true,
            notify_failed: true,
            theme: Theme::System,
            api_enabled: false,
            api_port: 9765,
            click_n_load: true,
        }
    }
}

impl Config {
    /// Vagas de download; `None` = sem limite.
    pub fn parallel_slots(&self) -> Option<usize> {
        (self.max_parallel > 0).then_some(self.max_parallel as usize)
    }

    /// Corrige valores fora da faixa em vez de recusar o arquivo inteiro.
    pub fn normalized(mut self) -> Self {
        if self.max_parallel > MAX_PARALLEL {
            self.max_parallel = MAX_PARALLEL;
        }
        if let Connections::Fixed(n) = self.connections {
            self.connections = Connections::Fixed(n.clamp(1, 32));
        }
        match &mut self.extract_workers {
            ExtractWorkers::Fixed(n) => *n = (*n).clamp(1, 16),
            ExtractWorkers::Auto {
                max_cpu_percent, ..
            } => *max_cpu_percent = (*max_cpu_percent).clamp(10, 100),
        }
        if self.speed_limit == Some(0) {
            self.speed_limit = None;
        }
        let mut seen = std::collections::HashSet::new();
        self.blocked_domains = std::mem::take(&mut self.blocked_domains)
            .into_iter()
            .map(|d| d.trim().trim_start_matches("*.").to_ascii_lowercase())
            .filter(|d| !d.is_empty() && seen.insert(d.clone()))
            .collect();
        self
    }

    /// Lê o arquivo; se não existir, devolve o padrão.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(toml::from_str::<Config>(&s)?.normalized()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Salva de forma atômica (arquivo temporário + rename), para não deixar
    /// uma config pela metade se o programa cair no meio.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_default() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            Config::load(&d.path().join("nao.toml")).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub").join("config.toml");
        let c = Config {
            max_parallel: 5,
            connections: Connections::Fixed(8),
            speed_limit: Some(1_000_000),
            sort: SortKey::RemainingAsc,
            theme: Theme::Dark,
            extract_workers: ExtractWorkers::Fixed(2),
            ..Config::default()
        };
        c.save(&p).unwrap();
        assert_eq!(Config::load(&p).unwrap(), c);
        assert!(!p.with_extension("toml.tmp").exists());
    }

    #[test]
    fn partial_file_and_clamping() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(
            &p,
            "max_parallel = 5000\nspeed_limit = 0\ntheme = \"light\"\n",
        )
        .unwrap();
        let c = Config::load(&p).unwrap();
        assert_eq!(c.max_parallel, MAX_PARALLEL);
        assert_eq!(c.speed_limit, None);
        assert_eq!(c.theme, Theme::Light);
        assert_eq!(c.api_port, Config::default().api_port);
    }

    #[test]
    fn duplicates_and_blocklist() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(
            &p,
            "duplicates = \"hardlink\"\nblocked_domains = [\" Ruim.net \", \"*.x.com\", \"ruim.net\", \"\"]\n\
             delete_duplicates = true\n",
        )
        .unwrap();
        let c = Config::load(&p).unwrap();
        assert_eq!(c.duplicates, DuplicateAction::Hardlink);
        assert_eq!(c.blocked_domains, vec!["ruim.net", "x.com"]);
        assert!(c.warn_executables);
    }

    #[test]
    fn invalid_file_is_error() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "max_parallel = \"muitos\"").unwrap();
        assert!(Config::load(&p).is_err());
    }
}
