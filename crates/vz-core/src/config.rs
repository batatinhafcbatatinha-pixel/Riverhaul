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
    /// Ajusta conforme CPU, RAM livre e ocupação do disco.
    Auto {
        max_cpu_percent: u8,
        min_free_ram_mb: u32,
        /// Não começa outra extração com algum disco ocupado acima disto
        /// (100 desliga o critério). Configurações antigas ganham 90.
        #[serde(default = "default_disk_busy")]
        max_disk_percent: u8,
    },
}

/// Domínios em minúsculas, sem "*." nem "www.", sem vazios nem repetidos.
fn clean_domains(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter()
        .map(|d| {
            d.trim()
                .trim_start_matches("*.")
                .trim_start_matches("www.")
                .to_ascii_lowercase()
        })
        .filter(|d| !d.is_empty() && seen.insert(d.clone()))
        .collect()
}

fn default_disk_busy() -> u8 {
    90
}

/// Faixa do dia com outro limite de velocidade, como "sem limite de
/// madrugada". `from_hour` a `to_hour` (0–23, hora local) pode virar a
/// meia-noite: 22 → 6 vale das 22h às 5h59.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedSchedule {
    pub from_hour: u8,
    pub to_hour: u8,
    /// Limite dentro da faixa, em bytes/s; ausente = sem limite.
    #[serde(default)]
    pub limit: Option<u64>,
}

impl SpeedSchedule {
    /// A hora (0–23) está dentro da faixa? Início igual ao fim = nunca.
    pub fn contains(&self, hour: u8) -> bool {
        let (from, to, h) = (self.from_hour % 24, self.to_hour % 24, hour % 24);
        match from.cmp(&to) {
            std::cmp::Ordering::Equal => false,
            std::cmp::Ordering::Less => (from..to).contains(&h),
            std::cmp::Ordering::Greater => h >= from || h < to,
        }
    }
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

/// Fornecedor externo de resolução de captcha. A chave fica no cofre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptchaProvider {
    #[default]
    None,
    TwoCaptcha,
    AntiCaptcha,
    Capsolver,
}

impl CaptchaProvider {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::TwoCaptcha,
            2 => Self::AntiCaptcha,
            3 => Self::Capsolver,
            _ => Self::None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::None => 0,
            Self::TwoCaptcha => 1,
            Self::AntiCaptcha => 2,
            Self::Capsolver => 3,
        }
    }

    pub fn id(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::TwoCaptcha => Some("2captcha"),
            Self::AntiCaptcha => Some("anticaptcha"),
            Self::Capsolver => Some("capsolver"),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "2captcha" => Some(Self::TwoCaptcha),
            "anticaptcha" => Some(Self::AntiCaptcha),
            "capsolver" => Some(Self::Capsolver),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Nenhum",
            Self::TwoCaptcha => "2Captcha",
            Self::AntiCaptcha => "Anti-Captcha",
            Self::Capsolver => "CapSolver",
        }
    }
}

/// Teto para um número fixo de downloads simultâneos.
pub const MAX_PARALLEL: u16 = 999;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct VideoPreset {
    pub height: u16,
    pub container: u8,
    pub codec: u8,
    pub audio: String,
    pub subtitles: String,
    pub srt: bool,
}
impl VideoPreset {
    pub fn apply(self, c: &mut Config) {
        c.video_height = self.height;
        c.video_container = self.container;
        c.video_codec = self.codec;
        c.video_audio = self.audio;
        c.video_subtitles = self.subtitles;
        c.video_srt = self.srt;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub download_dir: PathBuf,
    /// Subpasta de cada pacote dentro de `download_dir`. Variáveis:
    /// `{pacote}`, `{host}`, `{data}`; `/` cria níveis.
    pub package_dir: String,
    /// Downloads ao mesmo tempo; 0 = sem limite.
    pub max_parallel: u16,
    pub connections: Connections,
    /// Limite global em bytes/s; `None` = sem limite.
    pub speed_limit: Option<u64>,
    /// Faixa de horário com outro limite (substitui `speed_limit` nela).
    pub speed_schedule: Option<SpeedSchedule>,
    pub sort: SortKey,
    /// Começar a baixar assim que o link é coletado.
    pub autostart: bool,
    /// Sites que começam assim que coletados mesmo com `autostart`
    /// desligado (vale também para os subdomínios).
    pub autostart_hosts: Vec<String>,
    pub watch_clipboard: bool,
    pub extract: bool,
    pub extract_workers: ExtractWorkers,
    pub delete_archives_after_extract: bool,
    pub trash_archives_after_extract: bool,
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
    pub quiet: bool,
    pub notify_file: bool,
    pub notify_captcha: bool,
    pub notify_space: bool,
    pub notify_account: bool,
    pub theme: Theme,
    pub api_enabled: bool,
    pub developer_mode: bool,
    pub plugin_feed: Option<String>,
    pub plugin_public_key: Option<String>,
    pub video_height: u16,
    pub video_container: u8,
    pub video_codec: u8,
    pub video_audio: String,
    pub video_subtitles: String,
    pub video_srt: bool,
    pub api_port: u16,
    pub remote_bind: Option<std::net::SocketAddr>,
    pub remote_origin: Option<String>,
    /// Click'n'Load (porta 9666) para extensões de navegador.
    pub click_n_load: bool,
    /// Fornecedor externo usado quando o plugin informa o desafio de captcha.
    pub captcha_provider: CaptchaProvider,
    /// Tenta OCR local em captchas de imagem antes do fornecedor e do manual.
    pub captcha_ocr: bool,
    /// Tenta captchas de site (Turnstile, reCAPTCHA, hCaptcha) num navegador
    /// interno fora da tela antes do fornecedor e do manual.
    pub captcha_browser: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            download_dir: dirs::download_dir().unwrap_or_else(|| PathBuf::from("Downloads")),
            package_dir: "{pacote}".into(),
            max_parallel: 5,
            connections: Connections::Auto,
            speed_limit: None,
            speed_schedule: None,
            sort: SortKey::Manual,
            autostart: false,
            autostart_hosts: Vec::new(),
            watch_clipboard: true,
            extract: true,
            extract_workers: ExtractWorkers::Auto {
                max_cpu_percent: 70,
                min_free_ram_mb: 2048,
                max_disk_percent: default_disk_busy(),
            },
            delete_archives_after_extract: false,
            trash_archives_after_extract: false,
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
            quiet: false,
            notify_file: false,
            notify_captcha: true,
            notify_space: true,
            notify_account: true,
            theme: Theme::System,
            api_enabled: false,
            developer_mode: false,
            plugin_feed: None,
            plugin_public_key: None,
            video_height: 1080,
            video_container: 0,
            video_codec: 0,
            video_audio: String::new(),
            video_subtitles: String::new(),
            video_srt: false,
            api_port: 9765,
            remote_bind: None,
            remote_origin: None,
            click_n_load: true,
            captcha_provider: CaptchaProvider::None,
            captcha_ocr: false,
            captcha_browser: true,
        }
    }
}

impl Config {
    /// Limite que vale na hora local `hour` (0–23), com a faixa de horário.
    pub fn effective_speed_limit(&self, hour: u8) -> Option<u64> {
        match self.speed_schedule {
            Some(s) if s.contains(hour) => s.limit,
            _ => self.speed_limit,
        }
    }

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
                max_cpu_percent,
                max_disk_percent,
                ..
            } => {
                *max_cpu_percent = (*max_cpu_percent).clamp(10, 100);
                *max_disk_percent = (*max_disk_percent).clamp(10, 100);
            }
        }
        if self.speed_limit == Some(0) {
            self.speed_limit = None;
        }
        if let Some(s) = &mut self.speed_schedule {
            s.from_hour %= 24;
            s.to_hour %= 24;
            if s.limit == Some(0) {
                s.limit = None;
            }
        }
        self.blocked_domains = clean_domains(std::mem::take(&mut self.blocked_domains));
        self.autostart_hosts = clean_domains(std::mem::take(&mut self.autostart_hosts));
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
    fn speed_schedule_windows() {
        let night = SpeedSchedule {
            from_hour: 22,
            to_hour: 6,
            limit: None,
        };
        assert!(night.contains(23) && night.contains(0) && night.contains(5));
        assert!(!night.contains(6) && !night.contains(12) && !night.contains(21));
        let day = SpeedSchedule {
            from_hour: 9,
            to_hour: 18,
            limit: Some(1),
        };
        assert!(day.contains(9) && day.contains(17) && !day.contains(18));
        assert!(!SpeedSchedule {
            from_hour: 3,
            to_hour: 3,
            limit: None
        }
        .contains(3));
        let c = Config {
            speed_limit: Some(500),
            speed_schedule: Some(night),
            ..Config::default()
        };
        assert_eq!(c.effective_speed_limit(2), None);
        assert_eq!(c.effective_speed_limit(14), Some(500));
        assert_eq!(Config::default().effective_speed_limit(2), None);
    }

    #[test]
    fn old_auto_workers_gain_disk_target() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        std::fs::write(
            &p,
            "[extract_workers.auto]\nmax_cpu_percent = 50\nmin_free_ram_mb = 512\n",
        )
        .unwrap();
        assert_eq!(
            Config::load(&p).unwrap().extract_workers,
            ExtractWorkers::Auto {
                max_cpu_percent: 50,
                min_free_ram_mb: 512,
                max_disk_percent: 90
            }
        );
    }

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
