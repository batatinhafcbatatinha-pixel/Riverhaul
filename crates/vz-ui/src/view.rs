//! Conversão do estado do engine em texto e linhas para a interface.
//! Sem dependência de Slint além dos tipos gerados, e com testes.

use crate::{LinkRow, Settings};
use std::path::Path;
use std::time::Duration;
use vz_engine::vz_core::config::{Config, Connections, Theme};
use vz_engine::vz_core::fmt::{human_duration, human_size, human_speed};
use vz_engine::vz_core::model::{LinkState, Package, PackageId};
use vz_engine::{Forecast, LinkView};

pub fn speed_text(bps: f64) -> String {
    human_speed(bps)
}

/// URLs http(s) em qualquer texto (uma por "palavra"), sem repetir.
pub fn extract_urls(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>')
        .filter_map(|w| {
            let start = w.find("http://").or_else(|| w.find("https://"))?;
            let u = w[start..].trim_end_matches([',', ';', ')', ']', '.']);
            let host = u.split_once("://")?.1.split('/').next()?;
            (!host.is_empty()).then(|| u.to_string())
        })
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

/// "2,5" ou "2.5" MB/s → bytes/s. Vazio ou 0 = sem limite.
pub fn parse_limit(s: &str) -> Result<Option<u64>, String> {
    let t = s.trim().replace(',', ".");
    if t.is_empty() {
        return Ok(None);
    }
    let v: f64 = t
        .parse()
        .map_err(|_| format!("Limite inválido: \"{s}\". Use um número em MB/s."))?;
    if !(v.is_finite() && v >= 0.0) {
        return Err("O limite precisa ser um número positivo.".into());
    }
    let bytes = (v * 1024.0 * 1024.0) as u64;
    Ok((bytes > 0).then_some(bytes))
}

pub fn settings_from(c: &Config) -> Settings {
    let connections = match c.connections {
        Connections::Auto => 0,
        Connections::Fixed(n) => match n {
            0..=1 => 1,
            2..=3 => 2,
            4..=7 => 3,
            8..=15 => 4,
            _ => 5,
        },
    };
    Settings {
        download_dir: c.download_dir.display().to_string().into(),
        max_parallel: if c.max_parallel == 0 {
            5
        } else {
            c.max_parallel as i32
        },
        unlimited_parallel: c.max_parallel == 0,
        connections,
        speed_limit: c
            .speed_limit
            .map(|b| format!("{:.1}", b as f64 / 1024.0 / 1024.0).replace('.', ","))
            .unwrap_or_default()
            .into(),
        theme: match c.theme {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        },
        autostart: c.autostart,
        watch_clipboard: c.watch_clipboard,
        extract: c.extract,
        verify_hash: c.verify_hash,
        defender: c.defender_scan,
        delete_duplicates: c.delete_duplicates,
        notify_finished: c.notify_finished,
        notify_failed: c.notify_failed,
    }
}

fn package_name(pkgs: &[Package], id: PackageId) -> &str {
    pkgs.iter()
        .find(|p| p.id == id)
        .map_or("", |p| p.name.as_str())
}

pub fn matches(v: &LinkView, pkgs: &[Package], needle: &str) -> bool {
    needle.is_empty()
        || v.link.name.to_lowercase().contains(needle)
        || v.link.host.contains(needle)
        || package_name(pkgs, v.link.package)
            .to_lowercase()
            .contains(needle)
}

pub fn status_text(v: &LinkView) -> String {
    match &v.link.state {
        LinkState::Collected => "Coletado".into(),
        LinkState::Queued => "Na fila".into(),
        LinkState::Waiting { reason } => format!("Aguardando: {reason}"),
        LinkState::Downloading if v.connections > 1 => {
            format!("Baixando · {} conexões", v.connections)
        }
        LinkState::Downloading if v.connections == 1 => "Baixando · 1 conexão".into(),
        LinkState::Downloading => "Conectando…".into(),
        LinkState::Paused => "Pausado".into(),
        LinkState::Verifying => "Verificando…".into(),
        LinkState::Extracting => "Extraindo…".into(),
        LinkState::Finished => "Concluído".into(),
        LinkState::Failed { reason } => format!("Falhou: {reason}"),
        LinkState::Skipped { reason } => format!("Ignorado: {reason}"),
    }
}

fn sizes_text(v: &LinkView) -> String {
    let l = &v.link;
    match (l.size, &l.state) {
        (Some(s), LinkState::Finished) => human_size(s),
        (Some(s), _) if l.done > 0 => format!("{} de {}", human_size(l.done), human_size(s)),
        (Some(s), _) => human_size(s),
        (None, _) if l.done > 0 => human_size(l.done),
        (None, _) => "—".into(),
    }
}

pub fn eta_text(eta: Option<(Duration, Duration)>) -> String {
    match eta {
        None => String::new(),
        Some((a, b)) if a == b || human_duration(a) == human_duration(b) => human_duration(a),
        Some((a, b)) => format!("{} – {}", human_duration(a), human_duration(b)),
    }
}

pub fn row(v: &LinkView, pkgs: &[Package], selected: bool) -> LinkRow {
    let l = &v.link;
    let downloading = l.state == LinkState::Downloading;
    LinkRow {
        id: l.id.0 as i32,
        name: l.name.clone().into(),
        package: package_name(pkgs, l.package).into(),
        host: l.host.clone().into(),
        state: l.state.kind().into(),
        status: status_text(v).into(),
        progress: if l.state == LinkState::Finished {
            1.0
        } else {
            l.progress().unwrap_or(0.0)
        },
        known_size: l.size.is_some(),
        sizes: sizes_text(v).into(),
        speed: if downloading && v.speed > 0.0 {
            human_speed(v.speed).into()
        } else {
            "".into()
        },
        eta: if downloading {
            eta_text(v.eta).into()
        } else {
            "".into()
        },
        priority: l.priority as i32,
        selected,
    }
}

/// "14:32 (em 12 min)", ou o motivo de não haver previsão.
pub fn finish_text(f: &Forecast, pending: usize) -> String {
    if pending == 0 {
        return "—".into();
    }
    match f.finish_in {
        Some(d) => {
            let at = chrono::Local::now() + chrono::Duration::from_std(d).unwrap_or_default();
            let when = if d >= Duration::from_secs(20 * 3600) {
                at.format("%d/%m %H:%M").to_string()
            } else {
                at.format("%H:%M").to_string()
            };
            // Com tamanhos pendentes, é só um mínimo.
            let prefix = if f.partial { "≥ " } else { "" };
            format!("{prefix}{when} (em {})", human_duration(d))
        }
        None if f.speed <= 0.0 => "aguardando velocidade".into(),
        None => "calculando…".into(),
    }
}

/// Espaço livre no destino (sobe até achar uma pasta que exista).
pub fn free_space(dir: &Path) -> String {
    let mut p = Some(dir);
    while let Some(d) = p {
        if d.exists() {
            return fs2::available_space(d)
                .map(human_size)
                .unwrap_or_else(|_| "—".into());
        }
        p = d.parent();
    }
    "—".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_from_messy_text() {
        let t = "veja https://a.com/x.rar, e (https://b.org/y?z=1) <http://c.net/>\nhttps://a.com/x.rar ftp://no";
        assert_eq!(
            extract_urls(t),
            [
                "https://a.com/x.rar",
                "https://b.org/y?z=1",
                "http://c.net/"
            ]
        );
        assert!(extract_urls("https:// nada").is_empty());
    }

    #[test]
    fn limits() {
        assert_eq!(parse_limit(""), Ok(None));
        assert_eq!(parse_limit("0"), Ok(None));
        assert_eq!(parse_limit("2,5"), Ok(Some(2_621_440)));
        assert_eq!(parse_limit(" 1.0 "), Ok(Some(1_048_576)));
        assert!(parse_limit("rápido").is_err());
        assert!(parse_limit("-1").is_err());
    }

    #[test]
    fn eta_ranges() {
        let s = Duration::from_secs;
        assert_eq!(eta_text(None), "");
        assert_eq!(eta_text(Some((s(90), s(90)))), "2 min");
        assert_eq!(eta_text(Some((s(61), s(119)))), "2 min");
        assert_eq!(eta_text(Some((s(60), s(600)))), "1 min – 10 min");
    }

    #[test]
    fn settings_roundtrip_connections() {
        let c = Config {
            connections: Connections::Fixed(8),
            speed_limit: Some(3 * 1024 * 1024),
            max_parallel: 0,
            ..Config::default()
        };
        let s = settings_from(&c);
        assert_eq!(s.connections, 4);
        assert!(s.unlimited_parallel);
        assert_eq!(s.max_parallel, 5);
        assert_eq!(s.speed_limit.as_str(), "3,0");
        assert_eq!(parse_limit(&s.speed_limit), Ok(Some(3 * 1024 * 1024)));
    }
}
