//! Conversão do estado do engine em texto e linhas para a interface.
//! Sem dependência de Slint além dos tipos gerados, e com testes.

use crate::{LinkRow, PluginRow, Settings};
use std::path::Path;
use std::time::Duration;
use vz_engine::vz_core::config::{Config, Connections, DuplicateAction, Theme};
use vz_engine::vz_core::fmt::{human_duration, human_size, human_speed};
use vz_engine::vz_core::model::{LinkState, Package, PackageId};
use vz_engine::{AddResult, Forecast, LinkView};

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

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Resumo de "adicionar links" para o aviso: (texto, é alerta?).
/// `added_to` diz para onde foram ("a lista", "o Coletor"…).
pub fn add_message(r: &AddResult, added_to: &str) -> Option<(String, bool)> {
    let added: usize = r.packages.iter().map(|(_, l)| l.len()).sum();
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!(
            "{} para {added_to}",
            plural(added, "link adicionado", "links adicionados")
        ));
    }
    if !r.duplicates.is_empty() {
        parts.push(format!(
            "{} já {} na lista",
            plural(r.duplicates.len(), "link", "links"),
            if r.duplicates.len() == 1 {
                "estava"
            } else {
                "estavam"
            }
        ));
    }
    if !r.blocked.is_empty() {
        let mut domains: Vec<&str> = r.blocked.iter().map(|(_, d)| d.as_str()).collect();
        domains.dedup();
        parts.push(format!(
            "{} de domínio bloqueado ({})",
            plural(r.blocked.len(), "link recusado", "links recusados"),
            domains.join(", ")
        ));
    }
    if !r.executables.is_empty() {
        let names = match r.executables.as_slice() {
            [one] => one.clone(),
            [a, b] => format!("{a} e {b}"),
            [a, rest @ ..] => format!("{a} e mais {}", rest.len()),
            [] => unreachable!(),
        };
        parts.push(format!(
            "atenção: {names} {} executáve{}, só abra se confiar na origem",
            if r.executables.len() == 1 {
                "é"
            } else {
                "são"
            },
            if r.executables.len() == 1 { "l" } else { "is" }
        ));
    }
    if parts.is_empty() {
        return None;
    }
    let mut text = parts.join(" · ");
    if let Some(c) = text.get(..1) {
        text = c.to_uppercase() + &text[1..];
    }
    Some((text, !r.blocked.is_empty() || !r.executables.is_empty()))
}

/// Texto do diálogo de falta de espaço. `pending` = quantos downloads
/// pararam por isso até agora (incluindo este).
pub fn space_text(name: &str, pending: usize, need: u64, free: u64, dir: &Path) -> String {
    let who = if pending <= 1 {
        format!("«{name}»")
    } else {
        format!("{pending} downloads (o último é «{name}»)")
    };
    format!(
        "Não há espaço para {who} em {}: precisa de {}, há {} livres.",
        dir.display(),
        human_size(need),
        human_size(free)
    )
}

/// Título e texto do pedido de senha (vindo do link ou de um compactado).
pub fn password_texts(package: &str, file: &str, archive: bool, message: &str) -> (String, String) {
    if archive {
        (
            "Arquivo com senha".into(),
            format!("{message}. Informe a senha do pacote «{package}» para poder extrair."),
        )
    } else {
        (
            "O link pede senha".into(),
            format!("{file}: {message}. Com a senha, o download tenta de novo sozinho."),
        )
    }
}

/// Título e texto ao definir a senha de um pacote pela barra de ferramentas.
pub fn password_edit_texts(package: &str, has: bool) -> (String, String) {
    (
        format!("Senha do pacote «{package}»"),
        if has {
            "O pacote já tem uma senha; a nova substitui a anterior.".into()
        } else {
            "Para links protegidos e arquivos compactados com senha.".into()
        },
    )
}

pub fn plugin_row(p: &vz_engine::vz_plugins::PluginInfo) -> PluginRow {
    use vz_engine::vz_plugins::Source;
    PluginRow {
        name: p.name.as_str().into(),
        version: p.version.as_str().into(),
        origin: match p.source {
            Source::Builtin => "embutido".into(),
            Source::Signed => "assinado".into(),
            Source::File(_) => "pasta de plugins".into(),
        },
        domains: p.domains.join(", ").into(),
    }
}

/// Aviso de recarga de plugins: (texto, é erro?). Erro tem prioridade.
pub fn plugins_message(
    loaded: &[String],
    removed: &[String],
    errors: &[String],
) -> Option<(String, bool)> {
    if let Some(first) = errors.first() {
        let more = match errors.len() {
            1 => String::new(),
            n => format!(" (e mais {})", n - 1),
        };
        return Some((
            format!("Plugin com erro, a versão anterior continua: {first}{more}"),
            true,
        ));
    }
    let mut parts = Vec::new();
    if !loaded.is_empty() {
        parts.push(format!(
            "{} {}",
            if loaded.len() == 1 {
                "Plugin carregado:"
            } else {
                "Plugins carregados:"
            },
            loaded.join(", ")
        ));
    }
    if !removed.is_empty() {
        parts.push(format!("Plugin removido: {}", removed.join(", ")));
    }
    (!parts.is_empty()).then(|| (parts.join(" · "), false))
}

#[cfg(test)]
pub fn settings_from(c: &Config) -> Settings {
    settings_from_with_keys(c, &[])
}

pub fn settings_from_with_keys(c: &Config, captcha_keys: &[String]) -> Settings {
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
        api_enabled: c.api_enabled,
        developer_mode: c.developer_mode,
        video_height: c.video_height.into(),
        video_codec: c.video_codec.into(),
        video_container: c.video_container.into(),
        video_audio: c.video_audio.as_str().into(),
        video_subtitles: c.video_subtitles.as_str().into(),
        video_srt: c.video_srt,
        click_n_load: c.click_n_load,
        verify_hash: c.verify_hash,
        defender: c.defender_scan,
        duplicates: match c.duplicates {
            DuplicateAction::Keep => 0,
            DuplicateAction::Delete => 1,
            DuplicateAction::Hardlink => 2,
        },
        warn_executables: c.warn_executables,
        blocked_domains: c.blocked_domains.join(", ").into(),
        dns_fallback: c.dns_fallback,
        notify_finished: c.notify_finished,
        notify_failed: c.notify_failed,
        quiet: c.quiet,
        notify_file: c.notify_file,
        notify_captcha: c.notify_captcha,
        notify_space: c.notify_space,
        notify_account: c.notify_account,
        workers: match c.extract_workers {
            vz_engine::vz_core::config::ExtractWorkers::Fixed(n) => n.into(),
            _ => 0,
        },
        archive_action: if c.trash_archives_after_extract {
            1
        } else if c.delete_archives_after_extract {
            2
        } else {
            0
        },
        captcha_provider: c.captcha_provider.index() as i32,
        captcha_ocr: c.captcha_ocr,
        captcha_browser: c.captcha_browser,
        captcha_key: "".into(),
        captcha_key_set: c
            .captcha_provider
            .id()
            .is_some_and(|id| captcha_keys.iter().any(|k| k == id)),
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
        LinkState::Waiting { reason } => match vz_engine::retry_info(reason) {
            Some((until, message)) => {
                let at = chrono::DateTime::from_timestamp(until as i64, 0)
                    .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
                    .unwrap_or_default();
                format!("Aguardando até {at}: {message}")
            }
            None => format!("Aguardando: {reason}"),
        },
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
            captcha_provider: vz_engine::vz_core::config::CaptchaProvider::TwoCaptcha,
            captcha_ocr: true,
            ..Config::default()
        };
        let s = settings_from_with_keys(&c, &["2captcha".into()]);
        assert_eq!(s.captcha_provider, 1);
        assert!(s.captcha_ocr);
        assert!(s.captcha_key_set);
        assert_eq!(s.captcha_key, "");
        assert!(!settings_from(&c).captcha_key_set);
        assert_eq!(s.duplicates, 0);
        assert_eq!(s.blocked_domains, "");
        assert_eq!(s.connections, 4);
        assert!(s.unlimited_parallel);
        assert_eq!(s.max_parallel, 5);
        assert_eq!(s.speed_limit.as_str(), "3,0");
        assert_eq!(parse_limit(&s.speed_limit), Ok(Some(3 * 1024 * 1024)));
    }

    #[test]
    fn add_messages() {
        use vz_engine::vz_core::model::{LinkId, PackageId};
        let mut r = AddResult {
            packages: vec![(PackageId(1), vec![LinkId(1), LinkId(2)])],
            ..AddResult::default()
        };
        assert_eq!(
            add_message(&r, "a lista"),
            Some(("2 links adicionados para a lista".into(), false))
        );
        r.duplicates = vec!["u".into()];
        r.blocked = vec![
            ("x".into(), "ruim.net".into()),
            ("y".into(), "ruim.net".into()),
        ];
        r.executables = vec!["setup.exe".into()];
        let (text, alert) = add_message(&r, "a lista").unwrap();
        assert!(alert);
        assert_eq!(
            text,
            "2 links adicionados para a lista · 1 link já estava na lista · \
             2 links recusados de domínio bloqueado (ruim.net) · \
             atenção: setup.exe é executável, só abra se confiar na origem"
        );
        assert_eq!(add_message(&AddResult::default(), "a lista"), None);
        let only_exe = AddResult {
            executables: vec!["a.exe".into(), "b.msi".into(), "c.bat".into()],
            ..AddResult::default()
        };
        assert!(add_message(&only_exe, "a lista")
            .unwrap()
            .0
            .starts_with("Atenção: a.exe e mais 2 são executáveis"));
    }

    #[test]
    fn space_texts() {
        let one = space_text("a.iso", 1, 4 << 30, 1 << 30, Path::new("D:/x"));
        assert!(
            one.starts_with("Não há espaço para «a.iso» em D:/x: precisa de"),
            "{one}"
        );
        let many = space_text("b.iso", 3, 4 << 30, 1 << 30, Path::new("D:/x"));
        assert!(many.contains("3 downloads (o último é «b.iso»)"), "{many}");
    }

    #[test]
    fn plugin_messages() {
        assert_eq!(plugins_message(&[], &[], &[]), None);
        assert_eq!(
            plugins_message(&["Teste 2".into()], &[], &[]),
            Some(("Plugin carregado: Teste 2".into(), false))
        );
        let (t, err) = plugins_message(
            &["A 1".into()],
            &[],
            &["x.js: linha 3: SyntaxError".into(), "y.js: z".into()],
        )
        .unwrap();
        assert!(err);
        assert_eq!(
            t,
            "Plugin com erro, a versão anterior continua: x.js: linha 3: SyntaxError (e mais 1)"
        );
        assert_eq!(
            plugins_message(&[], &["velho".into()], &[]).unwrap().0,
            "Plugin removido: velho"
        );
    }
}
