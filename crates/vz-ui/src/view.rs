//! Conversão do estado do engine em texto e linhas para a interface.
//! Sem dependência de Slint além dos tipos gerados, e com testes.

use crate::{AccountRow, HostRow, LinkRow, PluginRow, SearchRow, Settings, Totals};
use std::path::Path;
use std::time::Duration;
use vz_engine::vz_core::config::{Config, Connections, DuplicateAction, ExtractWorkers, Theme};
use vz_engine::vz_core::db::HostStats;
use vz_engine::vz_core::fmt::{human_duration, human_size, human_speed};
use vz_engine::vz_core::lang::{decimal, english, message as translated, tr, trf};
use vz_engine::vz_core::model::{LinkState, Package, PackageId};
use vz_engine::{AccountEntry, AddResult, Forecast, LinkView};

/// Data local curta (dd/mm/aaaa) de um instante Unix.
fn date_text(unix: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|d| {
            let shape = if english() { "%Y-%m-%d" } else { "%d/%m/%Y" };
            d.format(shape).to_string()
        })
        .unwrap_or_default()
}

/// "há 5 min", "há 3 h", "há 2 dias".
fn ago(secs: i64) -> String {
    match secs.max(0) {
        s if s < 90 => tr("agora").into(),
        s if s < 3_600 => trf("há {} min", &[&(s / 60)]),
        s if s < 86_400 => trf("há {} h", &[&(s / 3_600)]),
        s if s < 2 * 86_400 => tr("ontem").into(),
        s => trf("há {} dias", &[&(s / 86_400)]),
    }
}

/// Uma linha da tabela de contas. `now` em segundos Unix.
pub fn account_row(a: &AccountEntry, now: i64) -> AccountRow {
    const DAY: i64 = 86_400;
    let mut status = if a.rejected {
        tr("Sessão recusada pelo site").to_string()
    } else if a.expired {
        let days = (now - a.expires) / DAY;
        match days {
            0 => tr("Expirou hoje").to_string(),
            1 => tr("Expirou ontem").to_string(),
            d => trf("Expirou há {} dias", &[&d]),
        }
    } else if a.expires != 0 && a.expires - now < 7 * DAY {
        let days = (a.expires - now) / DAY;
        if days == 0 {
            tr("Ativa, vence hoje").to_string()
        } else {
            trf("Ativa, vence em {} d", &[&days])
        }
    } else {
        tr("Ativa").to_string()
    };
    if let Some(t) = a.traffic_left.filter(|_| !a.rejected && !a.expired) {
        status.push_str(&trf(", {} livres", &[&human_size(t)]));
    }
    AccountRow {
        domain: a.domain.clone().into(),
        kind: if a.premium { "Premium" } else { tr("Comum") }.into(),
        validity: if a.expires == 0 {
            tr("sem data").into()
        } else {
            trf("até {}", &[&date_text(a.expires)]).into()
        },
        status: status.into(),
        expired: a.expired || a.rejected,
        checked: if a.checked_at == 0 {
            tr("nunca").into()
        } else {
            ago(now - a.checked_at).into()
        },
        note: translated(a.note.as_deref().unwrap_or_default()).into(),
    }
}

pub fn host_row(h: &HostStats) -> HostRow {
    HostRow {
        host: h.host.clone().into(),
        completed: h.completed.to_string().into(),
        failed: h.failed.to_string().into(),
        failed_any: h.failed > 0,
        data: human_size(h.bytes).into(),
        speed: if h.bps > 0.0 {
            human_speed(h.bps).into()
        } else {
            "—".into()
        },
        success: (h.success_percent / 100.0).clamp(0.0, 1.0) as f32,
        success_text: format!("{:.0}%", h.success_percent).into(),
    }
}

/// Estado gravado no índice de busca, na língua da interface.
fn state_label(state: &str) -> &str {
    tr(match state {
        "collected" => "No coletor",
        "queued" => "Na fila",
        "waiting" => "Aguardando",
        "downloading" => "Baixando",
        "paused" => "Pausado",
        "verifying" => "Verificando",
        "extracting" => "Extraindo",
        "finished" => "Concluído",
        "failed" => "Falhou",
        "skipped" => "Ignorado",
        other => other,
    })
}

pub fn search_row(id: i64, name: &str, host: &str, state: &str) -> SearchRow {
    SearchRow {
        origin: tr(if id < 0 { "Histórico" } else { "Fila" }).into(),
        name: name.into(),
        host: host.into(),
        state: state_label(state).into(),
    }
}

/// Totais do topo da tela de estatísticas. `seconds` é o tempo estimado
/// economizado com várias conexões.
pub fn totals(day: u64, week: u64, month: u64, dupes: u64, seconds: f64) -> Totals {
    Totals {
        today: human_size(day).into(),
        week: human_size(week).into(),
        month: human_size(month).into(),
        dupes: human_size(dupes).into(),
        saved_time: if seconds < 1.0 {
            "0 s".into()
        } else {
            human_duration(Duration::from_secs_f64(seconds)).into()
        },
    }
}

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

/// Arquivo que traz links (pela extensão).
pub fn is_link_list(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["txt", "crawljob", "url", "dlc"]
            .iter()
            .any(|k| e.eq_ignore_ascii_case(k))
    })
}

/// O que vale a pena de um texto solto na janela: os links. Um atalho `.url`
/// ou uma lista também passam por aqui, já lidos.
pub fn append_urls(current: &str, more: &str) -> Vec<String> {
    extract_urls(&format!("{current}\n{more}"))
}

/// "2,5" ou "2.5" MB/s → bytes/s. Vazio ou 0 = sem limite.
pub fn parse_limit(s: &str) -> Result<Option<u64>, String> {
    let t = s.trim().replace(',', ".");
    if t.is_empty() {
        return Ok(None);
    }
    let v: f64 = t
        .parse()
        .map_err(|_| trf("Limite inválido: \"{}\". Use um número em MB/s.", &[&s]))?;
    if !(v.is_finite() && v >= 0.0) {
        return Err(tr("O limite precisa ser um número positivo.").into());
    }
    let bytes = (v * 1024.0 * 1024.0) as u64;
    Ok((bytes > 0).then_some(bytes))
}

/// O texto do singular (sem lacuna) ou o do plural, com o número.
fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        tr(one).to_string()
    } else {
        trf(many, &[&n])
    }
}

/// Resumo de "adicionar links" para o aviso: (texto, é alerta?).
/// `queued` diz se foram para a fila ou para o Coletor.
pub fn add_message(r: &AddResult, queued: bool) -> Option<(String, bool)> {
    let added: usize = r.packages.iter().map(|(_, l)| l.len()).sum();
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(if queued {
            plural(
                added,
                "1 link adicionado para a fila",
                "{} links adicionados para a fila",
            )
        } else {
            plural(
                added,
                "1 link adicionado para o Coletor",
                "{} links adicionados para o Coletor",
            )
        });
    }
    if !r.duplicates.is_empty() {
        parts.push(plural(
            r.duplicates.len(),
            "1 link já estava na lista",
            "{} links já estavam na lista",
        ));
    }
    if !r.blocked.is_empty() {
        let mut domains: Vec<&str> = r.blocked.iter().map(|(_, d)| d.as_str()).collect();
        domains.dedup();
        let domains = domains.join(", ");
        parts.push(match r.blocked.len() {
            1 => trf("1 link recusado de domínio bloqueado ({})", &[&domains]),
            n => trf(
                "{} links recusados de domínio bloqueado ({})",
                &[&n, &domains],
            ),
        });
    }
    if !r.executables.is_empty() {
        let names = match r.executables.as_slice() {
            [one] => one.clone(),
            [a, b] => trf("{} e {}", &[a, b]),
            [a, rest @ ..] => trf("{} e mais {}", &[a, &rest.len()]),
            [] => unreachable!(),
        };
        parts.push(trf(
            if r.executables.len() == 1 {
                "atenção: {} é executável, só abra se confiar na origem"
            } else {
                "atenção: {} são executáveis, só abra se confiar na origem"
            },
            &[&names],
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
        trf("«{}»", &[&name])
    } else {
        trf("{} downloads (o último é «{}»)", &[&pending, &name])
    };
    trf(
        "Não há espaço para {} em {}: precisa de {}, há {} livres.",
        &[&who, &dir.display(), &human_size(need), &human_size(free)],
    )
}

/// Título e texto do pedido de senha (vindo do link ou de um compactado).
pub fn password_texts(package: &str, file: &str, archive: bool, message: &str) -> (String, String) {
    let message = translated(message);
    if archive {
        (
            tr("Arquivo com senha").into(),
            trf(
                "{}. Informe a senha do pacote «{}» para poder extrair.",
                &[&message, &package],
            ),
        )
    } else {
        (
            tr("O link pede senha").into(),
            trf(
                "{}: {}. Com a senha, o download tenta de novo sozinho.",
                &[&file, &message],
            ),
        )
    }
}

/// Título e texto ao definir a senha de um pacote pela barra de ferramentas.
pub fn password_edit_texts(package: &str, has: bool) -> (String, String) {
    (
        trf("Senha do pacote «{}»", &[&package]),
        if has {
            tr("O pacote já tem uma senha; a nova substitui a anterior.").into()
        } else {
            tr("Para links protegidos e arquivos compactados com senha.").into()
        },
    )
}

pub fn plugin_row(p: &vz_engine::vz_plugins::PluginInfo) -> PluginRow {
    use vz_engine::vz_plugins::Source;
    PluginRow {
        name: p.name.as_str().into(),
        version: p.version.as_str().into(),
        origin: match p.source {
            Source::Builtin => tr("embutido").into(),
            Source::Signed => tr("assinado").into(),
            Source::File(_) => tr("pasta de plugins").into(),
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
            n => trf(" (e mais {})", &[&(n - 1)]),
        };
        return Some((
            trf(
                "Plugin com erro, a versão anterior continua: {}{}",
                &[&translated(first), &more],
            ),
            true,
        ));
    }
    let mut parts = Vec::new();
    if !loaded.is_empty() {
        parts.push(trf(
            if loaded.len() == 1 {
                "Plugin carregado: {}"
            } else {
                "Plugins carregados: {}"
            },
            &[&loaded.join(", ")],
        ));
    }
    if !removed.is_empty() {
        parts.push(trf("Plugin removido: {}", &[&removed.join(", ")]));
    }
    (!parts.is_empty()).then(|| (parts.join(" · "), false))
}

/// Bytes/s → "3,0" (MB/s com vírgula); sem limite → vazio.
fn limit_text(limit: Option<u64>) -> String {
    limit
        .map(|b| decimal(format!("{:.1}", b as f64 / 1024.0 / 1024.0)))
        .unwrap_or_default()
}

#[cfg(test)]
pub fn settings_from(c: &Config) -> Settings {
    settings_from_with_keys(c, &[])
}

pub fn settings_from_with_keys(c: &Config, captcha_keys: &[String]) -> Settings {
    // Alvos do modo automático; com workers fixos, mostra os padrões.
    let auto = match c.extract_workers {
        ExtractWorkers::Auto {
            max_cpu_percent,
            min_free_ram_mb,
            max_disk_percent,
        } => (max_cpu_percent, min_free_ram_mb, max_disk_percent),
        ExtractWorkers::Fixed(_) => match Config::default().extract_workers {
            ExtractWorkers::Auto {
                max_cpu_percent,
                min_free_ram_mb,
                max_disk_percent,
            } => (max_cpu_percent, min_free_ram_mb, max_disk_percent),
            ExtractWorkers::Fixed(_) => (70, 2048, 90),
        },
    };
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
        package_dir: if english() {
            c.package_dir
                .replace("{pacote}", "{package}")
                .replace("{data}", "{date}")
                .into()
        } else {
            c.package_dir.clone().into()
        },
        max_parallel: if c.max_parallel == 0 {
            5
        } else {
            c.max_parallel as i32
        },
        unlimited_parallel: c.max_parallel == 0,
        connections,
        speed_limit: limit_text(c.speed_limit).into(),
        schedule_on: c.speed_schedule.is_some(),
        schedule_from: c.speed_schedule.map_or(0, |s| s.from_hour.into()),
        schedule_to: c.speed_schedule.map_or(7, |s| s.to_hour.into()),
        schedule_limit: limit_text(c.speed_schedule.and_then(|s| s.limit)).into(),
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
        autostart_hosts: c.autostart_hosts.join(", ").into(),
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
        auto_cpu: auto.0.into(),
        auto_ram_gb: (auto.1 / 1024) as i32,
        auto_disk: auto.2.into(),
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
        LinkState::Collected => tr("Coletado").into(),
        LinkState::Queued => tr("Na fila").into(),
        LinkState::Waiting { reason } => match vz_engine::retry_info(reason) {
            Some((until, message)) => {
                let at = chrono::DateTime::from_timestamp(until as i64, 0)
                    .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
                    .unwrap_or_default();
                trf("Aguardando até {}: {}", &[&at, &translated(message)])
            }
            None => trf("Aguardando: {}", &[&translated(reason)]),
        },
        LinkState::Downloading if v.connections > 1 => {
            trf("Baixando, {} conexões", &[&v.connections])
        }
        LinkState::Downloading if v.connections == 1 => tr("Baixando, 1 conexão").into(),
        LinkState::Downloading => tr("Conectando…").into(),
        LinkState::Paused => tr("Pausado").into(),
        LinkState::Verifying => tr("Verificando…").into(),
        LinkState::Extracting => tr("Extraindo…").into(),
        LinkState::Finished => tr("Concluído").into(),
        LinkState::Failed { reason } => trf("Falhou: {}", &[&translated(reason)]),
        LinkState::Skipped { reason } => trf("Ignorado: {}", &[&translated(reason)]),
    }
}

fn sizes_text(v: &LinkView) -> String {
    let l = &v.link;
    match (l.size, &l.state) {
        (Some(s), LinkState::Finished) => human_size(s),
        (Some(s), _) if l.done > 0 => trf("{} de {}", &[&human_size(l.done), &human_size(s)]),
        (Some(s), _) => human_size(s),
        (None, _) if l.done > 0 => human_size(l.done),
        (None, _) => String::new(),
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
    // Chute do histórico do host, só para quem ainda vai baixar.
    let guess = v.guess.filter(|_| {
        matches!(
            l.state,
            LinkState::Queued | LinkState::Collected | LinkState::Paused
        )
    });
    LinkRow {
        id: l.id.0 as i32,
        name: l.name.clone().into(),
        package: package_name(pkgs, l.package).into(),
        host: match l.speed_limit {
            Some(b) => trf("{}, até {}", &[&l.host, &human_speed(b as f64)]).into(),
            None => l.host.clone().into(),
        },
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
        } else if let Some(g) = guess {
            format!("≈ {}", human_speed(g)).into()
        } else {
            "".into()
        },
        eta: if downloading {
            eta_text(v.eta).into()
        } else if let (Some(g), Some(rem)) = (guess, l.remaining()) {
            format!(
                "≈ {}",
                human_duration(Duration::from_secs_f64(rem as f64 / g))
            )
            .into()
        } else {
            "".into()
        },
        priority: l.priority as i32,
        selected,
        header: false,
        estimate: !downloading && guess.is_some(),
    }
}

/// Linhas da lista agrupadas por pacote, na ordem em que cada pacote aparece
/// primeiro (a ordem dentro do pacote é mantida). Pacotes com dois links ou
/// mais ganham uma linha de cabeçalho com id negativo (`-id do pacote`).
pub fn grouped_rows(
    views: &[&LinkView],
    pkgs: &[Package],
    selected: &std::collections::HashSet<i64>,
) -> Vec<LinkRow> {
    let mut order: Vec<PackageId> = Vec::new();
    let mut groups: std::collections::HashMap<PackageId, Vec<&LinkView>> = Default::default();
    for v in views {
        let g = groups.entry(v.link.package).or_default();
        if g.is_empty() {
            order.push(v.link.package);
        }
        g.push(v);
    }
    let mut out = Vec::with_capacity(views.len() + order.len());
    for id in order {
        let members = &groups[&id];
        if members.len() > 1 {
            out.push(package_row(id, members, pkgs, selected));
        }
        out.extend(
            members
                .iter()
                .map(|v| row(v, pkgs, selected.contains(&v.link.id.0))),
        );
    }
    out
}

/// Cabeçalho do pacote: nome, quantos terminaram, tamanho, progresso somado
/// e velocidade somada.
fn package_row(
    id: PackageId,
    members: &[&LinkView],
    pkgs: &[Package],
    selected: &std::collections::HashSet<i64>,
) -> LinkRow {
    let total = members.len();
    let done = members
        .iter()
        .filter(|v| v.link.state == LinkState::Finished)
        .count();
    let failed = members
        .iter()
        .filter(|v| matches!(v.link.state, LinkState::Failed { .. }))
        .count();
    let active = members
        .iter()
        .any(|v| v.link.state == LinkState::Downloading);
    let known = members.iter().all(|v| v.link.size.is_some());
    let size: u64 = members.iter().filter_map(|v| v.link.size).sum();
    let got: u64 = members
        .iter()
        .map(
            |v| match (v.link.state == LinkState::Finished, v.link.size) {
                (true, Some(s)) => s,
                _ => v.link.done,
            },
        )
        .sum();
    let speed: f64 = members.iter().map(|v| v.speed).sum();
    let mut status = trf("{} de {} concluídos", &[&done, &total]);
    if failed > 0 {
        status.push_str(&trf(", {} com falha", &[&failed]));
    }
    let state = if done == total {
        "finished"
    } else if failed > 0 {
        "failed"
    } else if active {
        "downloading"
    } else {
        "queued"
    };
    LinkRow {
        id: -(id.0 as i32),
        name: package_name(pkgs, id).into(),
        package: "".into(),
        host: "".into(),
        state: state.into(),
        status: status.into(),
        progress: if known && size > 0 {
            (got as f64 / size as f64).min(1.0) as f32
        } else if done == total {
            1.0
        } else {
            0.0
        },
        known_size: known,
        sizes: if !known {
            human_size(got).into()
        } else if got >= size {
            human_size(size).into()
        } else {
            trf("{} de {}", &[&human_size(got), &human_size(size)]).into()
        },
        speed: if speed > 0.0 {
            human_speed(speed).into()
        } else {
            "".into()
        },
        eta: "".into(),
        priority: 0,
        selected: members.iter().all(|v| selected.contains(&v.link.id.0)),
        header: true,
        estimate: false,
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
                at.format(if english() {
                    "%b %-d %H:%M"
                } else {
                    "%d/%m %H:%M"
                })
                .to_string()
            } else {
                at.format("%H:%M").to_string()
            };
            // Com tamanhos pendentes, é só um mínimo.
            let prefix = if f.partial { "≥ " } else { "" };
            format!("{prefix}{when}{}", trf(" (em {})", &[&human_duration(d)]))
        }
        None if f.speed <= 0.0 => tr("aguardando velocidade").into(),
        None => tr("calculando…").into(),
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
    fn dropped_text_joins_the_list() {
        assert_eq!(
            append_urls(
                "https://a.com/1",
                "https://b.com/2\nPágina B\nhttps://a.com/1"
            ),
            ["https://a.com/1", "https://b.com/2"]
        );
        // Atalho .url do Windows
        assert_eq!(
            append_urls("", "[InternetShortcut]\r\nURL=https://c.com/x\r\n"),
            ["https://c.com/x"]
        );
        assert!(is_link_list(Path::new("a/Lista.TXT")));
        assert!(!is_link_list(Path::new("a/foto.png")));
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
        assert!(!s.schedule_on);
        assert_eq!(
            (s.schedule_from, s.schedule_to, s.schedule_limit.as_str()),
            (0, 7, "")
        );
        assert_eq!(
            (s.workers, s.auto_cpu, s.auto_ram_gb, s.auto_disk),
            (0, 70, 2, 90)
        );
        let fixed = Config {
            extract_workers: ExtractWorkers::Fixed(3),
            ..Config::default()
        };
        assert_eq!(
            (
                settings_from(&fixed).workers,
                settings_from(&fixed).auto_disk
            ),
            (3, 90)
        );
    }

    #[test]
    fn add_messages() {
        use vz_engine::vz_core::model::{LinkId, PackageId};
        let mut r = AddResult {
            packages: vec![(PackageId(1), vec![LinkId(1), LinkId(2)])],
            ..AddResult::default()
        };
        assert_eq!(
            add_message(&r, true),
            Some(("2 links adicionados para a fila".into(), false))
        );
        r.duplicates = vec!["u".into()];
        r.blocked = vec![
            ("x".into(), "ruim.net".into()),
            ("y".into(), "ruim.net".into()),
        ];
        r.executables = vec!["setup.exe".into()];
        let (text, alert) = add_message(&r, true).unwrap();
        assert!(alert);
        assert_eq!(
            text,
            "2 links adicionados para a fila · 1 link já estava na lista · \
             2 links recusados de domínio bloqueado (ruim.net) · \
             atenção: setup.exe é executável, só abra se confiar na origem"
        );
        assert_eq!(add_message(&AddResult::default(), true), None);
        let only_exe = AddResult {
            executables: vec!["a.exe".into(), "b.msi".into(), "c.bat".into()],
            ..AddResult::default()
        };
        assert!(add_message(&only_exe, true)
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

    #[test]
    fn account_rows() {
        let day = 86_400;
        let now = 1_800_000_000;
        let e = |expires: i64, premium| AccountEntry {
            domain: "x.com".into(),
            premium,
            expires,
            expired: expires != 0 && expires < now,
            checked_at: 0,
            rejected: false,
            traffic_left: None,
            note: None,
        };
        assert_eq!(account_row(&e(0, true), now).status, "Ativa");
        assert_eq!(account_row(&e(0, true), now).kind, "Premium");
        assert_eq!(account_row(&e(0, false), now).validity, "sem data");
        assert_eq!(
            account_row(&e(now + 3 * day + 5, false), now).status,
            "Ativa, vence em 3 d"
        );
        assert_eq!(
            account_row(&e(now - day - 5, false), now).status,
            "Expirou ontem"
        );
        assert_eq!(
            account_row(&e(now - 10 * day, false), now).status,
            "Expirou há 10 dias"
        );
        assert!(account_row(&e(now - 10 * day, false), now).expired);
        assert_eq!(account_row(&e(0, true), now).checked, "nunca");
        let checked = AccountEntry {
            checked_at: now - 7_200,
            traffic_left: Some(3 << 30),
            note: Some("Pro".into()),
            ..e(0, true)
        };
        let r = account_row(&checked, now);
        assert_eq!((r.checked.as_str(), r.note.as_str()), ("há 2 h", "Pro"));
        assert!(
            r.status.starts_with("Ativa, ") && r.status.ends_with(" livres"),
            "{}",
            r.status
        );
        let refused = AccountEntry {
            rejected: true,
            ..e(0, true)
        };
        assert_eq!(
            account_row(&refused, now).status,
            "Sessão recusada pelo site"
        );
        assert!(account_row(&refused, now).expired);
    }

    #[test]
    fn search_and_host_rows() {
        let r = search_row(-4, "a.zip", "h.com", "failed");
        assert_eq!(
            (r.origin.as_str(), r.state.as_str()),
            ("Histórico", "Falhou")
        );
        assert_eq!(search_row(4, "a", "h", "queued").origin, "Fila");
        let h = host_row(&HostStats {
            host: "h".into(),
            completed: 3,
            failed: 1,
            bytes: 0,
            bps: 0.0,
            success_percent: 75.0,
        });
        assert_eq!((h.success_text.as_str(), h.speed.as_str()), ("75%", "—"));
        assert!(h.failed_any && (h.success - 0.75).abs() < 1e-6);
        assert_eq!(totals(0, 0, 0, 0, 0.0).saved_time, "0 s");
    }

    #[test]
    fn rows_grouped_by_package_with_headers() {
        use vz_engine::vz_core::model::{Link, LinkId, Priority};
        let link = |id: i64, pkg: i64, state: LinkState, done: u64| LinkView {
            link: Link {
                id: LinkId(id),
                package: PackageId(pkg),
                url: format!("https://h.com/{id}"),
                host: "h.com".into(),
                name: format!("f{id}"),
                size: Some(100),
                done,
                state,
                priority: Priority::Normal,
                position: 0,
                added_at: 0,
                expected_hash: None,
                speed_limit: None,
                password: None,
            },
            speed: if done > 0 && done < 100 { 10.0 } else { 0.0 },
            eta: None,
            connections: 0,
            guess: (id == 2).then_some(2.0 * 1048576.0),
        };
        let pkg = |id: i64, name: &str| Package {
            id: PackageId(id),
            name: name.into(),
            dest: Default::default(),
            priority: Priority::Normal,
            position: 0,
            added_at: 0,
            extract: None,
            password: None,
        };
        let views = [
            link(1, 7, LinkState::Finished, 100),
            link(2, 9, LinkState::Queued, 0),
            link(3, 7, LinkState::Downloading, 50),
        ];
        let refs: Vec<&LinkView> = views.iter().collect();
        let pkgs = [pkg(7, "Série"), pkg(9, "Solto")];
        let selected = [1i64, 3].into_iter().collect();
        let rows = grouped_rows(&refs, &pkgs, &selected);
        // Pacote 7 (dois links) ganha cabeçalho e fica junto; o 9, sozinho, não.
        let ids: Vec<i32> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![-7, 1, 3, 2]);
        let h = &rows[0];
        assert!(h.header && h.selected);
        assert_eq!(h.name, "Série");
        assert_eq!(h.status, "1 de 2 concluídos");
        assert_eq!(h.state, "downloading");
        assert!((h.progress - 0.75).abs() < 1e-6);
        assert!(!rows[3].header);
        // Link 2, na fila, mostra o chute do histórico do host.
        assert!(rows[3].estimate);
        assert!(rows[3].speed.starts_with("≈ "), "{}", rows[3].speed);
        assert!(rows[3].eta.starts_with("≈ "), "{}", rows[3].eta);
        assert!(!rows[1].estimate);
    }
}
