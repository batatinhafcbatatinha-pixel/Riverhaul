#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Interface desktop do Riverhaul.
//!
//! O engine roda num runtime tokio em segundo plano; a interface Slint fica
//! na thread principal e lê o estado a cada 500 ms (barato: SQLite em WAL).
//! Eventos urgentes (avisos, falhas) chegam pelo barramento e viram toasts.

mod browser_solver;
#[cfg(windows)]
mod drop_target;
mod notify;
mod view;
#[cfg(windows)]
mod web_login;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use vz_engine::vz_core::config::{
    CaptchaProvider, Connections, DuplicateAction, Theme as ThemeMode,
};
use vz_engine::vz_core::events::{Event, NoticeLevel};
use vz_engine::vz_core::lang::{self, tr, trf};
use vz_engine::vz_core::log;
use vz_engine::vz_core::model::{LinkId, LinkState, PackageId, Priority};
use vz_engine::vz_core::order::{Shift, SortKey};
use vz_engine::vz_guard::policy;
use vz_engine::Engine;

slint::include_modules!();

/// Downloads parados por falta de espaço, à espera de uma escolha no
/// diálogo. Compartilhado com a tarefa que escuta o engine.
type SpacePending = Arc<Mutex<Vec<LinkId>>>;

/// Pacotes esperando senha: (pacote, título, texto). O primeiro está na tela.
type PasswordQueue = Arc<Mutex<Vec<(PackageId, String, String)>>>;

#[derive(Default)]
struct UiState {
    selected: HashSet<i64>,
    search: String,
    /// Ordem visível atual (para seleção com Ctrl+A).
    visible: Vec<i64>,
    last_clipboard: String,
}

const CONN_OPTIONS: [Option<u8>; 6] = [None, Some(1), Some(2), Some(4), Some(8), Some(16)];

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .thread_name("riverhaul-io")
        .build()
        .expect("runtime tokio");
    lang::init();
    let dir = vz_engine::vz_core::data_dir();
    let logs = dir.join("logs");
    log::init(&logs);
    log::info(concat!("Riverhaul ", env!("CARGO_PKG_VERSION"), " aberto"));
    // Sem terminal (versão final), um pânico só aparece aqui.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        log::error(format!("pânico: {p}"));
        default_hook(p);
    }));
    let engine = {
        let _g = rt.enter();
        match Engine::open(&dir) {
            Ok(e) => e,
            Err(e) => {
                log::error(format!("não foi possível abrir os dados: {e}"));
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Riverhaul")
                    .set_description(format!(
                        "{}\n{}",
                        trf("Não foi possível abrir os dados em {}:", &[&dir.display()]),
                        lang::message(&e.to_string())
                    ))
                    .show();
                return;
            }
        }
    };
    engine.log_events();
    // Captchas de site: navegador interno fora da tela antes do manual.
    engine.set_browser_captcha(std::sync::Arc::new(browser_solver::solve));

    // Assina antes de adicionar os links da linha de comando: um aviso
    // (ex.: falta de espaço) pode sair antes de a janela existir.
    let events = engine.subscribe();
    {
        let _guard = rt.enter();
        vz_api::start(engine.clone(), &dir, |count, host| {
            rfd::MessageDialog::new().set_title("Click'n'Load").set_description(trf("Adicionar {} link(s)? Primeiro domínio: {}. Se o início automático estiver ativo, o download começará agora.", &[&count, &host])).set_buttons(rfd::MessageButtons::YesNo).show()==rfd::MessageDialogResult::Yes
        });
    }

    // `riverhaul.exe <links…>`: adiciona e inicia (atalhos, "abrir com", scripts).
    let arg_urls = view::extract_urls(&std::env::args().skip(1).collect::<Vec<_>>().join(" "));
    if !arg_urls.is_empty() {
        if let Err(e) = engine.add_links(&arg_urls, None, true) {
            log::error(format!("não foi possível adicionar os links: {e}"));
        }
    }

    let ui = AppWindow::new().expect("criar janela");
    select_language();
    {
        let w = ui.as_weak();
        let handle = rt.handle().clone();
        let engine = engine.clone();
        ui.on_probe(move || {
            let Some(ui) = w.upgrade() else { return };
            let links = view::extract_urls(&ui.get_add_text());
            let [url] = links.as_slice() else {
                toast(&ui, "Informe um único vídeo para listar as faixas.", true);
                return;
            };
            if ui.get_probing() {
                return;
            }
            ui.set_probing(true);
            let url = url.clone();
            let w = w.clone();
            let engine = engine.clone();
            handle.spawn(async move {
                let result = engine.audio_tracks(&url).await;
                let _ = w.upgrade_in_event_loop(move |ui| {
                    ui.set_probing(false);
                    if view::extract_urls(&ui.get_add_text()) != [url] {
                        return;
                    }
                    match result {
                        Ok(items) => {
                            let mut tracks = vec![SharedString::from(tr("Automático"))];
                            tracks.extend(items.into_iter().map(SharedString::from));
                            ui.set_tracks(ModelRc::new(VecModel::from(tracks)));
                        }
                        Err(e) => toast(&ui, e, true),
                    }
                });
            });
        });
    }
    {
        let w = ui.as_weak();
        let handle = rt.handle().clone();
        ui.on_update_media(move || {
            let Some(ui) = w.upgrade() else { return };
            if ui.get_updating() {
                return;
            }
            ui.set_updating(true);
            let w = w.clone();
            handle.spawn(async move {
                let result = vz_engine::media_tools::update()
                    .await
                    .map_err(|e| e.to_string());
                let _ = w.upgrade_in_event_loop(move |ui| {
                    ui.set_updating(false);
                    match result {
                        Ok(()) => toast(&ui, "yt-dlp e FFmpeg atualizados", false),
                        Err(e) => toast(&ui, format!("Falha na atualização: {e}"), true),
                    }
                });
            });
        });
    }
    {
        let w = ui.as_weak();
        let handle = rt.handle().clone();
        ui.on_import_links(move || {
            let Some(ui) = w.upgrade() else { return };
            let Some(path) = rfd::FileDialog::new()
                .add_filter(tr("Listas e DLC"), &["txt", "crawljob", "url", "dlc"])
                .pick_file()
            else {
                return;
            };
            import_file(&ui, &handle, &path);
        });
    }
    #[cfg(windows)]
    web_login::wire(&ui, &engine);
    ui.on_matches_settings(|needle, options| {
        options
            .to_lowercase()
            .contains(&needle.trim().to_lowercase())
    });
    {
        let e = engine.clone();
        let w = ui.as_weak();
        ui.on_captcha_continue(move |url| {
            if let (Some(ui), Some(l)) = (w.upgrade(), first_captcha(&e)) {
                report(&ui, e.resume_captcha(l.id, url.trim()));
            }
        });
        #[cfg(not(windows))]
        let e = engine.clone();
        #[cfg(not(windows))]
        ui.on_captcha_open(move || {
            if let Some(l) = first_captcha(&e) {
                if l.url.starts_with("https://") || l.url.starts_with("http://") {
                    open_folder(Path::new(&l.url));
                }
            }
        });
    }
    {
        let _guard = rt.enter();
        match vz_api::mobile::start(engine.clone(), &dir) {
            Ok(Some(pair)) => {
                ui.set_mobile_enabled(true);
                let w = ui.as_weak();
                ui.on_pair_mobile(move || {
                    if let (Some(ui), Some((n, rgb))) = (w.upgrade(), pair.qr()) {
                        let pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(
                            &rgb, n, n,
                        );
                        ui.set_pairing_code(slint::Image::from_rgb8(pixels));
                    }
                });
            }
            Err(e) => toast(&ui, format!("Acesso móvel desativado: {e}"), true),
            Ok(None) => {}
        }
    }
    show_accounts(&ui, &engine);
    engine.check_accounts(None);
    {
        let e = engine.clone();
        ui.on_check_accounts(move |d| {
            e.check_accounts(if d.is_empty() { None } else { Some(d.as_str()) });
        });
    }
    // Reconsulta as contas a cada 6 h com o programa aberto.
    let account_timer = Timer::default();
    {
        let e = engine.clone();
        account_timer.start(
            TimerMode::Repeated,
            Duration::from_secs(6 * 3600),
            move || {
                e.check_accounts(None);
            },
        );
    }
    {
        let w = ui.as_weak();
        let e = engine.clone();
        let dir = dir.clone();
        ui.on_unlock_vault(move |pass| {
            if let Some(ui) = w.upgrade() {
                match e.unlock(&dir, Some(pass.as_str())) {
                    Ok(()) => {
                        show_accounts(&ui, &e);
                        e.check_accounts(None);
                        let keys = e.captcha_keys();
                        let cfg = e.config();
                        let mut s = ui.get_settings();
                        s.captcha_key_set = cfg
                            .captcha_provider
                            .id()
                            .is_some_and(|id| keys.iter().any(|k| k == id));
                        ui.set_settings(s);
                        toast(&ui, "Cofre desbloqueado", false)
                    }
                    Err(err) => toast(&ui, err.to_string(), true),
                }
            }
        });
    }
    {
        let w = ui.as_weak();
        let e = engine.clone();
        ui.on_save_account(move |domain, secret, premium, validity| {
            if let Some(ui) = w.upgrade() {
                let expires =
                    if validity.trim().is_empty() || secret.is_empty() || domain.is_empty() {
                        0
                    } else {
                        let Ok(date) =
                            chrono::NaiveDate::parse_from_str(validity.trim(), "%Y-%m-%d")
                        else {
                            toast(&ui, "Use AAAA-MM-DD para a validade", true);
                            return;
                        };
                        date.and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp()
                    };
                match e.save_account(&domain, &secret, premium, expires) {
                    Ok(()) => {
                        show_accounts(&ui, &e);
                        if !domain.is_empty() && !secret.is_empty() {
                            e.check_accounts(Some(domain.trim().trim_start_matches("www.")));
                        }
                        toast(&ui, "Cofre atualizado", false)
                    }
                    Err(err) => toast(&ui, err.to_string(), true),
                }
            }
        });
    }
    {
        let w = ui.as_weak();
        let e = engine.clone();
        ui.on_import_cookies(move |domain, premium| {
            let Some(ui) = w.upgrade() else { return };
            let Some(path) = rfd::FileDialog::new()
                .add_filter("cookies.txt", &["txt"])
                .pick_file()
            else {
                return;
            };
            let saved = std::fs::read_to_string(path)
                .map_err(|_| "Não foi possível ler o arquivo de cookies.".to_string())
                .and_then(|text| {
                    let now = vz_engine::vz_core::db::now();
                    vz_engine::cookies::from_netscape(&text, &domain, now)
                })
                .and_then(|c| {
                    e.save_account(&domain, &c, premium, 0)
                        .map_err(|err| err.to_string())
                });
            match saved {
                Ok(()) => {
                    show_accounts(&ui, &e);
                    e.check_accounts(Some(domain.trim().trim_start_matches("www.")));
                    toast(
                        &ui,
                        "Cookies importados. Apague o arquivo: ele dá acesso à conta.",
                        false,
                    )
                }
                Err(msg) => toast(&ui, msg, true),
            }
        });
    }
    {
        let w = ui.as_weak();
        let e = engine.clone();
        ui.on_save_captcha_key(move |provider, key| {
            if let Some(ui) = w.upgrade() {
                let p = CaptchaProvider::from_index(provider.max(0) as usize);
                let Some(id) = p.id() else {
                    toast(&ui, "Escolha um serviço de captcha.", true);
                    return;
                };
                if key.trim().is_empty() {
                    toast(&ui, "Digite a chave da API.", true);
                    return;
                }
                match e.save_captcha_key(id, key.as_str()) {
                    Ok(()) => {
                        let mut s = ui.get_settings();
                        s.captcha_key = "".into();
                        s.captcha_key_set = e.captcha_keys().iter().any(|k| k == id);
                        ui.set_settings(s);
                        toast(&ui, "Chave salva no cofre", false)
                    }
                    Err(err) => toast(&ui, err.to_string(), true),
                }
            }
        });
    }
    {
        let w = ui.as_weak();
        let e = engine.clone();
        ui.on_clear_captcha_key(move |provider| {
            if let Some(ui) = w.upgrade() {
                let p = CaptchaProvider::from_index(provider.max(0) as usize);
                let Some(id) = p.id() else { return };
                match e.save_captcha_key(id, "") {
                    Ok(()) => {
                        let mut s = ui.get_settings();
                        s.captcha_key_set = false;
                        ui.set_settings(s);
                        toast(&ui, "Chave removida do cofre", false)
                    }
                    Err(err) => toast(&ui, err.to_string(), true),
                }
            }
        });
    }
    {
        let w = ui.as_weak();
        let e = engine.clone();
        ui.on_history_search(move |q| {
            if let Some(ui) = w.upgrade() {
                show_history(&ui, &e, &q)
            }
        });
    }
    let st = Rc::new(RefCell::new(UiState::default()));
    let rows: Rc<VecModel<LinkRow>> = Rc::new(VecModel::default());
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_sort_options(ModelRc::new(VecModel::from(
        SortKey::ALL
            .iter()
            .map(|k| SharedString::from(tr(k.label())))
            .collect::<Vec<_>>(),
    )));
    let cfg = engine.config();
    ui.set_sort_index(
        SortKey::ALL
            .iter()
            .position(|k| *k == cfg.sort)
            .unwrap_or(0) as i32,
    );
    ui.set_settings(view::settings_from_with_keys(&cfg, &engine.captcha_keys()));
    ui.invoke_apply_theme(theme_index(cfg.theme));

    let space: SpacePending = Arc::default();
    let passwords: PasswordQueue = Arc::default();
    wire_callbacks(&ui, &engine, &st, &rows);
    wire_space_dialog(&ui, &engine, &space);
    wire_password_dialog(&ui, &engine, &st, &passwords);
    show_plugins(&ui, &engine);
    {
        let engine = engine.clone();
        let path = dir.join("plugins");
        ui.on_reload_plugins(move || engine.reload_plugins(&path));
    }
    {
        let dir = dir.join("plugins");
        ui.on_open_plugins(move || {
            let _ = std::fs::create_dir_all(&dir);
            open_folder(&dir);
        });
    }
    ui.on_open_logs(move || {
        let _ = std::fs::create_dir_all(&logs);
        open_folder(&logs);
    });
    #[cfg(windows)]
    wire_drop(&ui, rt.handle().clone());
    forward_events(&rt, events, &engine, ui.as_weak(), space, passwords);

    let refresh_timer = Timer::default();
    {
        let (ui, engine, st, rows) = (ui.as_weak(), engine.clone(), st.clone(), rows.clone());
        refresh_timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
            if let Some(ui) = ui.upgrade() {
                refresh(&ui, &engine, &st, &rows);
                watch_clipboard(&ui, &engine, &st);
            }
        });
    }
    refresh(&ui, &engine, &st, &rows);

    ui.run().expect("loop da interface");
    rt.block_on(engine.shutdown());
}

/// Os textos das telas seguem a mesma língua do resto do programa.
fn select_language() {
    let code = if lang::english() { "en" } else { "" };
    if let Err(e) = slint::select_bundled_translation(code) {
        log::warn(format!("tradução indisponível: {e}"));
    }
}

/// Abre "Adicionar links" vazio, com as opções padrão.
fn open_add(ui: &AppWindow) {
    ui.set_add_text("".into());
    ui.set_add_extract(0);
    ui.set_custom_video(false);
    ui.set_add_video(ui.get_settings());
    ui.set_add_password("".into());
    ui.set_add_package("".into());
    ui.set_add_count(0);
    ui.set_add_start(true);
    ui.set_show_add(true);
}

/// Junta os links de um `.txt`, `.crawljob`, `.url` ou `.dlc` aos do diálogo.
fn import_file(ui: &AppWindow, handle: &tokio::runtime::Handle, path: &Path) {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dlc"))
    {
        let Ok(data) = std::fs::read(path) else {
            toast(ui, "Não foi possível ler o arquivo DLC.", true);
            return;
        };
        let w = ui.as_weak();
        handle.spawn(async move {
            let result = vz_engine::dlc::import(&data).await;
            let _ = w.upgrade_in_event_loop(move |ui| match result {
                Ok(content) => {
                    let mut text = ui.get_add_text().to_string();
                    for url in content.urls() {
                        text.push('\n');
                        text.push_str(&url);
                    }
                    let urls = view::extract_urls(&text);
                    ui.set_add_count(urls.len() as i32);
                    ui.set_add_text(urls.join("\n").into());
                    let packages = content.packages.len();
                    if packages == 1 {
                        if let Some(name) = content.packages[0]
                            .name
                            .as_deref()
                            .map(str::trim)
                            .filter(|n| !n.is_empty())
                        {
                            ui.set_add_package(name.into());
                        }
                    }
                    let msg = if packages == 1 {
                        "1 pacote importado do DLC".to_string()
                    } else {
                        format!("{packages} pacotes importados do DLC")
                    };
                    toast(&ui, msg, false);
                }
                Err(e) => toast(&ui, format!("DLC: {e}"), true),
            });
        });
        return;
    }
    let Ok(data) = std::fs::read_to_string(path) else {
        toast(ui, "Não foi possível ler o arquivo de texto.", true);
        return;
    };
    let mut text = ui.get_add_text().to_string();
    for line in data.lines() {
        if let Some(label) = line.strip_prefix("packageName=") {
            ui.set_add_package(label.trim().into());
        }
        if !line.trim_start().starts_with('#') {
            text.push('\n');
            text.push_str(line);
        }
    }
    let urls = view::extract_urls(&text);
    ui.set_add_count(urls.len() as i32);
    ui.set_add_text(urls.join("\n").into());
}

/// Links ou arquivos soltos na janela: vão para "Adicionar links", onde a
/// pessoa confere antes de confirmar.
#[cfg(windows)]
fn on_drop(ui: &AppWindow, handle: &tokio::runtime::Handle, dropped: drop_target::Dropped) {
    use drop_target::Dropped;
    // Outro diálogo está pedindo uma resposta.
    if ui.get_show_space() || ui.get_show_password() {
        return;
    }
    match dropped {
        Dropped::Text(text) => {
            let current = if ui.get_show_add() {
                ui.get_add_text().to_string()
            } else {
                String::new()
            };
            let urls = view::append_urls(&current, &text);
            if view::extract_urls(&text).is_empty() {
                toast(ui, "O texto solto não tem nenhum link", false);
                return;
            }
            if !ui.get_show_add() {
                open_add(ui);
            }
            ui.set_add_count(urls.len() as i32);
            ui.set_add_text(urls.join("\n").into());
        }
        Dropped::Files(files) => {
            let lists: Vec<_> = files.iter().filter(|f| view::is_link_list(f)).collect();
            if lists.is_empty() {
                toast(
                    ui,
                    "Solte links ou arquivos .txt, .crawljob, .url ou .dlc",
                    true,
                );
                return;
            }
            if !ui.get_show_add() {
                open_add(ui);
            }
            for f in lists {
                import_file(ui, handle, f);
            }
        }
    }
}

/// Registra o arrastar e soltar assim que a janela do sistema existir.
#[cfg(windows)]
fn wire_drop(ui: &AppWindow, handle: tokio::runtime::Handle) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let timer = Rc::new(Timer::default());
    let (w, t) = (ui.as_weak(), timer.clone());
    timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        let Some(ui) = w.upgrade() else { return };
        let window = ui.window().window_handle();
        let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) else {
            return; // ainda não foi criada
        };
        t.stop();
        let (w, handle) = (w.clone(), handle.clone());
        let done = drop_target::register(h.hwnd.get(), move |dropped| {
            if let Some(ui) = w.upgrade() {
                on_drop(&ui, &handle, dropped);
            }
        });
        if let Err(e) = done {
            log::warn(format!("arrastar e soltar indisponível: {e}"));
        }
    });
}

fn theme_index(t: ThemeMode) -> i32 {
    match t {
        ThemeMode::System => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    }
}

fn selected_ids(st: &Rc<RefCell<UiState>>) -> Vec<LinkId> {
    st.borrow().selected.iter().map(|&i| LinkId(i)).collect()
}

fn toast(ui: &AppWindow, text: impl AsRef<str>, error: bool) {
    ui.set_toast(lang::message(text.as_ref()).into());
    ui.set_toast_error(error);
    let w = ui.as_weak();
    let shown = ui.get_toast();
    Timer::single_shot(
        Duration::from_millis(if error { 6000 } else { 3500 }),
        move || {
            if let Some(ui) = w.upgrade() {
                // Só apaga se ninguém trocou o aviso nesse meio tempo.
                if ui.get_toast() == shown {
                    ui.set_toast("".into());
                }
            }
        },
    );
}

fn report<T>(ui: &AppWindow, r: vz_engine::Result<T>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            toast(ui, e.to_string(), true);
            None
        }
    }
}

fn wire_callbacks(
    ui: &AppWindow,
    engine: &Engine,
    st: &Rc<RefCell<UiState>>,
    rows: &Rc<VecModel<LinkRow>>,
) {
    macro_rules! with {
        ($($n:ident),*) => { $( let $n = $n.clone(); )* };
    }

    // --- adicionar ---
    {
        let w = ui.as_weak();
        ui.on_add_open(move || {
            if let Some(ui) = w.upgrade() {
                open_add(&ui);
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_add_text_changed(move |t| {
            if let Some(ui) = w.upgrade() {
                ui.set_add_count(view::extract_urls(&t).len() as i32);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine);
        ui.on_add_confirm(move || {
            let Some(ui) = w.upgrade() else { return };
            let urls = view::extract_urls(&ui.get_add_text());
            let pkg = ui.get_add_package().trim().to_string();
            let pkg = (!pkg.is_empty()).then_some(pkg);
            let video = ui.get_custom_video().then(|| {
                let s = ui.get_add_video();
                vz_engine::vz_core::config::VideoPreset {
                    height: s.video_height as u16,
                    codec: s.video_codec as u8,
                    container: s.video_container as u8,
                    audio: s
                        .video_audio
                        .trim()
                        .split(" · ")
                        .next()
                        .unwrap_or_default()
                        .into(),
                    subtitles: s.video_subtitles.trim().into(),
                    srt: s.video_srt,
                }
            });
            if let Some(r) = report(
                &ui,
                engine.add_configured(
                    &urls,
                    pkg.as_deref(),
                    ui.get_add_start(),
                    match ui.get_add_extract() {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    },
                    Some(&ui.get_add_password()),
                    video.as_ref(),
                ),
            ) {
                ui.set_show_add(false);
                ui.set_add_password("".into());
                let queued = ui.get_add_start() || engine.config().autostart;
                if let Some((msg, alert)) = view::add_message(&r, queued) {
                    toast(&ui, msg, alert);
                }
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_paste(move || {
            let Some(ui) = w.upgrade() else { return };
            let text = arboard::Clipboard::new()
                .and_then(|mut c| c.get_text())
                .unwrap_or_default();
            let urls = view::extract_urls(&text);
            if urls.is_empty() {
                toast(&ui, "Nenhum link na área de transferência", false);
                return;
            }
            open_add(&ui);
            ui.set_add_text(urls.join("\n").into());
            ui.set_add_count(urls.len() as i32);
        });
    }

    // --- ações sobre a seleção ---
    {
        let w = ui.as_weak();
        with!(engine, st);
        ui.on_start_selected(move || {
            if let Some(ui) = w.upgrade() {
                report(&ui, engine.start(&selected_ids(&st)));
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st);
        ui.on_pause_selected(move || {
            if let Some(ui) = w.upgrade() {
                report(&ui, engine.pause(&selected_ids(&st)));
            }
        });
    }
    // Menu de contexto da lista: age na seleção quando a linha faz parte
    // dela; senão, seleciona só a linha e age nela.
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_row_menu(move |id, action| {
            let Some(ui) = w.upgrade() else { return };
            let id = i64::from(id);
            // Cabeçalho de pacote: o menu age no pacote inteiro.
            let package = (id < 0).then_some(PackageId(-id));
            // Juntar: a seleção vai para o pacote da linha clicada, então a
            // seleção não pode ser trocada pela linha.
            if action == "merge" {
                let mut ids = selected_ids(&st);
                if ids.is_empty() {
                    return;
                }
                let target = match package {
                    Some(p) => p,
                    None => match report(&ui, engine.link(LinkId(id))) {
                        Some(l) => l.package,
                        None => return,
                    },
                };
                let views = engine.snapshot().unwrap_or_default();
                let in_target: HashSet<i64> = views
                    .iter()
                    .filter(|v| v.link.package == target)
                    .map(|v| v.link.id.0)
                    .collect();
                ids.retain(|l| !in_target.contains(&l.0));
                if ids.is_empty() {
                    toast(&ui, "Selecione os links que vão para este pacote e clique com o botão direito num link dele.", false);
                    return;
                }
                if report(&ui, engine.merge_into(&ids, target)).is_some() {
                    let n = ids.len();
                    toast(&ui, if n == 1 { "1 link juntado ao pacote".to_string() } else { format!("{n} links juntados ao pacote") }, false);
                    refresh(&ui, &engine, &st, &rows);
                }
                return;
            }
            let changed = if let Some(p) = package {
                let members = package_members(&engine, &st, p);
                let mut s = st.borrow_mut();
                if members.iter().all(|m| s.selected.contains(m)) {
                    false
                } else {
                    s.selected = members.into_iter().collect();
                    true
                }
            } else {
                let mut s = st.borrow_mut();
                if s.selected.contains(&id) {
                    false
                } else {
                    s.selected.clear();
                    s.selected.insert(id);
                    true
                }
            };
            if changed {
                refresh(&ui, &engine, &st, &rows);
            }
            match action.as_str() {
                "start" => ui.invoke_start_selected(),
                "now" => {
                    if let Some(n) = report(&ui, engine.start_now(&selected_ids(&st))) {
                        if n == 0 {
                            toast(&ui, "No topo da fila: o site já está no limite de downloads simultâneos.", false);
                        }
                        refresh(&ui, &engine, &st, &rows);
                    }
                }
                "pause" => ui.invoke_pause_selected(),
                "remove" => ui.invoke_remove_selected(),
                "password" => ui.invoke_password_selected(),
                "open" => ui.invoke_row_opened(id as i32), // negativo: pasta do pacote
                "high" | "normal" | "low" => {
                    let p = match action.as_str() {
                        "high" => Priority::High,
                        "low" => Priority::Low,
                        _ => Priority::Normal,
                    };
                    if report(&ui, engine.set_priority(&selected_ids(&st), p)).is_some() {
                        refresh(&ui, &engine, &st, &rows);
                    }
                }
                "top" | "up" | "down" | "bottom" => {
                    let to = match action.as_str() {
                        "top" => Shift::Top,
                        "up" => Shift::Up,
                        "down" => Shift::Down,
                        _ => Shift::Bottom,
                    };
                    let was = engine.config().sort;
                    if report(&ui, engine.shift(&selected_ids(&st), to)).is_some() {
                        if was != SortKey::Manual {
                            ui.set_sort_index(0);
                            toast(&ui, "A ordem de download agora é manual", false);
                        }
                        refresh(&ui, &engine, &st, &rows);
                    }
                }
                a if a.starts_with("limit:") => {
                    // KB/s; 0 tira o limite.
                    let kb: u64 = a["limit:".len()..].parse().unwrap_or(0);
                    let bps = (kb > 0).then_some(kb * 1024);
                    if report(&ui, engine.set_link_limit(&selected_ids(&st), bps)).is_some() {
                        refresh(&ui, &engine, &st, &rows);
                    }
                }
                "copy" => copy_links(&ui, &engine, &st),
                _ => {}
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_remove_selected(move || {
            let Some(ui) = w.upgrade() else { return };
            let ids = selected_ids(&st);
            if report(&ui, engine.remove(&ids, false)).is_some() {
                st.borrow_mut().selected.clear();
                toast(
                    &ui,
                    format!(
                        "{} removido{} da lista (arquivos concluídos ficam no disco)",
                        ids.len(),
                        if ids.len() == 1 { "" } else { "s" }
                    ),
                    false,
                );
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine);
        ui.on_start_all(move || {
            if let Some(ui) = w.upgrade() {
                if ui.get_page() == 2 {
                    report(&ui, engine.start_collected());
                } else {
                    report(&ui, engine.resume_all());
                }
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_page_changed(move || {
            st.borrow_mut().selected.clear();
            if let Some(ui) = w.upgrade() {
                if ui.get_page() == 3 {
                    show_history(&ui, &engine, "");
                }
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine);
        ui.on_pause_all(move || {
            if let Some(ui) = w.upgrade() {
                report(&ui, engine.pause_all());
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_clear_finished(move || {
            if let Some(ui) = w.upgrade() {
                report(&ui, engine.clear_finished());
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }

    // --- lista ---
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_sort_changed(move |i| {
            let Some(ui) = w.upgrade() else { return };
            if let Some(k) = SortKey::ALL.get(i as usize) {
                report(&ui, engine.set_sort(*k));
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_search_changed(move |t| {
            st.borrow_mut().search = t.to_string();
            if let Some(ui) = w.upgrade() {
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_row_pressed(move |id, add| {
            // Cabeçalho de pacote: seleciona (ou, com Ctrl, alterna) o pacote inteiro.
            if id < 0 {
                let members = package_members(&engine, &st, PackageId(-i64::from(id)));
                {
                    let mut s = st.borrow_mut();
                    let all = members.iter().all(|m| s.selected.contains(m));
                    if !add {
                        s.selected.clear();
                    }
                    for m in members {
                        if add && all {
                            s.selected.remove(&m);
                        } else {
                            s.selected.insert(m);
                        }
                    }
                }
                if let Some(ui) = w.upgrade() {
                    refresh(&ui, &engine, &st, &rows);
                }
                return;
            }
            {
                let mut s = st.borrow_mut();
                let id = id as i64;
                if add {
                    if !s.selected.remove(&id) {
                        s.selected.insert(id);
                    }
                } else {
                    s.selected.clear();
                    s.selected.insert(id);
                }
            }
            if let Some(ui) = w.upgrade() {
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(st);
        ui.on_shift_selected(move |action| {
            // O menu de contexto já faz o resto a partir de uma linha marcada.
            let first = st.borrow().selected.iter().next().copied();
            if let (Some(ui), Some(id)) = (w.upgrade(), first) {
                ui.invoke_row_menu(id as i32, action);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine, st, rows);
        ui.on_select_all(move || {
            {
                let mut s = st.borrow_mut();
                s.selected = s.visible.iter().copied().collect();
            }
            if let Some(ui) = w.upgrade() {
                refresh(&ui, &engine, &st, &rows);
            }
        });
    }
    {
        with!(engine);
        ui.on_row_opened(move |id| {
            // Cabeçalho de pacote (id negativo): abre a pasta do pacote.
            if id < 0 {
                let pkg = PackageId(-i64::from(id));
                if let Some(p) = engine
                    .packages()
                    .ok()
                    .and_then(|ps| ps.into_iter().find(|p| p.id == pkg))
                {
                    open_folder(&p.dest);
                }
            } else if let Ok(Some(path)) = engine.file_path(LinkId(id as i64)) {
                open_in_explorer(&path);
            }
        });
    }

    // --- configurações ---
    {
        let w = ui.as_weak();
        ui.on_pick_folder(move || {
            let Some(ui) = w.upgrade() else { return };
            let mut s = ui.get_settings();
            if let Some(p) = rfd::FileDialog::new()
                .set_directory(s.download_dir.as_str())
                .pick_folder()
            {
                s.download_dir = p.display().to_string().into();
                ui.set_settings(s);
            }
        });
    }
    {
        let w = ui.as_weak();
        with!(engine);
        ui.on_save_settings(move |s| {
            let Some(ui) = w.upgrade() else { return };
            let limit = match view::parse_limit(&s.speed_limit) {
                Ok(l) => l,
                Err(msg) => {
                    toast(&ui, msg, true);
                    return;
                }
            };
            let schedule = if s.schedule_on {
                match view::parse_limit(&s.schedule_limit) {
                    Ok(l) => Some(vz_engine::vz_core::config::SpeedSchedule {
                        from_hour: s.schedule_from.clamp(0, 23) as u8,
                        to_hour: s.schedule_to.clamp(0, 23) as u8,
                        limit: l,
                    }),
                    Err(msg) => {
                        toast(&ui, msg, true);
                        return;
                    }
                }
            } else {
                None
            };
            let r = engine.update_config(|c| {
                c.download_dir = s.download_dir.as_str().into();
                c.package_dir = s.package_dir.trim().to_string();
                c.max_parallel = if s.unlimited_parallel {
                    0
                } else {
                    s.max_parallel.clamp(1, 999) as u16
                };
                c.connections = match CONN_OPTIONS.get(s.connections as usize).copied().flatten() {
                    None => Connections::Auto,
                    Some(n) => Connections::Fixed(n),
                };
                c.speed_limit = limit;
                c.speed_schedule = schedule;
                c.theme = match s.theme {
                    1 => ThemeMode::Light,
                    2 => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                c.autostart = s.autostart;
                c.watch_clipboard = s.watch_clipboard;
                c.extract = s.extract;
                c.api_enabled = s.api_enabled;
                c.developer_mode = s.developer_mode;
                c.video_height = s.video_height.clamp(144, 4320) as u16;
                c.video_codec = s.video_codec as u8;
                c.video_container = s.video_container as u8;
                c.video_audio = s.video_audio.trim().to_string();
                c.video_subtitles = s.video_subtitles.trim().to_string();
                c.video_srt = s.video_srt;
                c.click_n_load = s.click_n_load;
                c.verify_hash = s.verify_hash;
                c.defender_scan = s.defender;
                c.duplicates = match s.duplicates {
                    1 => DuplicateAction::Delete,
                    2 => DuplicateAction::Hardlink,
                    _ => DuplicateAction::Keep,
                };
                c.warn_executables = s.warn_executables;
                c.blocked_domains = policy::parse_domains(&s.blocked_domains);
                c.autostart_hosts = policy::parse_domains(&s.autostart_hosts);
                c.dns_fallback = s.dns_fallback;
                c.notify_finished = s.notify_finished;
                c.notify_failed = s.notify_failed;
                c.quiet = s.quiet;
                c.notify_file = s.notify_file;
                c.notify_captcha = s.notify_captcha;
                c.notify_space = s.notify_space;
                c.notify_account = s.notify_account;
                c.captcha_provider =
                    CaptchaProvider::from_index(s.captcha_provider.max(0) as usize);
                c.captcha_ocr = s.captcha_ocr;
                c.captcha_browser = s.captcha_browser;
                c.delete_archives_after_extract = s.archive_action == 2;
                c.trash_archives_after_extract = s.archive_action == 1;
                if s.workers > 0 {
                    c.extract_workers = vz_engine::vz_core::config::ExtractWorkers::Fixed(
                        s.workers.clamp(1, 255) as u8,
                    )
                } else {
                    c.extract_workers = vz_engine::vz_core::config::ExtractWorkers::Auto {
                        max_cpu_percent: s.auto_cpu.clamp(10, 100) as u8,
                        min_free_ram_mb: (s.auto_ram_gb.clamp(0, 256) as u32) * 1024,
                        max_disk_percent: s.auto_disk.clamp(10, 100) as u8,
                    }
                }
            });
            if report(&ui, r).is_some() {
                let cfg = engine.config();
                ui.set_settings(view::settings_from_with_keys(&cfg, &engine.captcha_keys()));
                ui.invoke_apply_theme(theme_index(cfg.theme));
                ui.set_saved_note(tr("Salvo").into());
                let w2 = ui.as_weak();
                Timer::single_shot(Duration::from_secs(2), move || {
                    if let Some(ui) = w2.upgrade() {
                        ui.set_saved_note("".into());
                    }
                });
            }
        });
    }
}

/// Botões do diálogo de falta de espaço. Cada escolha vale para todos os
/// downloads que pararam por isso.
fn wire_space_dialog(ui: &AppWindow, engine: &Engine, space: &SpacePending) {
    fn take(ui: &AppWindow, space: &SpacePending) -> Vec<LinkId> {
        ui.set_show_space(false);
        std::mem::take(&mut *space.lock().unwrap())
    }
    {
        let (w, space) = (ui.as_weak(), space.clone());
        ui.on_space_close(move || {
            if let Some(ui) = w.upgrade() {
                take(&ui, &space);
            }
        });
    }
    {
        let (engine, space) = (engine.clone(), space.clone());
        ui.on_space_open_folder(move || {
            let first = space.lock().unwrap().first().copied();
            let dir = first
                .and_then(|id| engine.file_path(id).ok().flatten())
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .filter(|d| d.exists())
                .unwrap_or_else(|| engine.config().download_dir);
            open_folder(&dir);
        });
    }
    {
        let (w, engine, space) = (ui.as_weak(), engine.clone(), space.clone());
        ui.on_space_retry(move || {
            if let Some(ui) = w.upgrade() {
                let ids = take(&ui, &space);
                report(&ui, engine.start(&ids));
            }
        });
    }
    {
        let (w, engine, space) = (ui.as_weak(), engine.clone(), space.clone());
        ui.on_space_force(move || {
            if let Some(ui) = w.upgrade() {
                let ids = take(&ui, &space);
                report(&ui, engine.start_ignoring_space(&ids));
            }
        });
    }
    {
        let (w, engine, space) = (ui.as_weak(), engine.clone(), space.clone());
        ui.on_space_move(move || {
            let Some(ui) = w.upgrade() else { return };
            let Some(folder) = rfd::FileDialog::new()
                .set_title(tr("Baixar em outra pasta"))
                .set_directory(engine.config().download_dir)
                .pick_folder()
            else {
                return; // cancelou: o diálogo continua aberto
            };
            let ids = take(&ui, &space);
            let mut packages = Vec::new();
            for id in &ids {
                if let Ok(l) = engine.link(*id) {
                    if !packages.contains(&l.package) {
                        packages.push(l.package);
                    }
                }
            }
            for p in packages {
                if report(&ui, engine.move_package(p, &folder)).is_none() {
                    return;
                }
            }
            if report(&ui, engine.start(&ids)).is_some() {
                toast(&ui, format!("Baixando em {}", folder.display()), false);
            }
        });
    }
}

fn package_name(engine: &Engine, id: PackageId) -> String {
    engine
        .packages()
        .ok()
        .and_then(|ps| ps.into_iter().find(|p| p.id == id))
        .map(|p| p.name)
        .unwrap_or_default()
}

/// Põe o pacote na fila de senhas e mostra o diálogo se ele estiver fechado.
/// Pode ser chamada de fora da thread da interface.
fn ask_password(
    ui: &slint::Weak<AppWindow>,
    queue: &PasswordQueue,
    package: PackageId,
    title: String,
    text: String,
) {
    {
        let mut q = queue.lock().unwrap();
        if q.iter().any(|(p, _, _)| *p == package) {
            return;
        }
        q.push((package, title, text));
    }
    let (ui, queue) = (ui.clone(), queue.clone());
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui.upgrade() {
            if !ui.get_show_password() {
                show_next_password(&ui, &queue);
            }
        }
    });
}

fn show_next_password(ui: &AppWindow, queue: &PasswordQueue) {
    let q = queue.lock().unwrap();
    match q.first() {
        Some((_, title, text)) => {
            ui.set_password_title(title.as_str().into());
            ui.set_password_text(text.as_str().into());
            ui.set_password_value("".into());
            ui.set_show_password(true);
        }
        None => ui.set_show_password(false),
    }
}

fn wire_password_dialog(
    ui: &AppWindow,
    engine: &Engine,
    st: &Rc<RefCell<UiState>>,
    queue: &PasswordQueue,
) {
    {
        let (w, engine, queue) = (ui.as_weak(), engine.clone(), queue.clone());
        ui.on_password_save(move || {
            let Some(ui) = w.upgrade() else { return };
            let pw = ui.get_password_value().trim().to_string();
            let first = queue.lock().unwrap().first().map(|(p, _, _)| *p);
            if let (Some(pkg), false) = (first, pw.is_empty()) {
                if report(&ui, engine.set_package_password(pkg, Some(&pw))).is_some() {
                    toast(
                        &ui,
                        format!("Senha salva para {}", package_name(&engine, pkg)),
                        false,
                    );
                }
            }
            if !queue.lock().unwrap().is_empty() {
                queue.lock().unwrap().remove(0);
            }
            show_next_password(&ui, &queue);
        });
    }
    {
        let (w, queue) = (ui.as_weak(), queue.clone());
        ui.on_password_close(move || {
            let Some(ui) = w.upgrade() else { return };
            if !queue.lock().unwrap().is_empty() {
                queue.lock().unwrap().remove(0);
            }
            show_next_password(&ui, &queue);
        });
    }
    {
        let (w, engine, st, queue) = (ui.as_weak(), engine.clone(), st.clone(), queue.clone());
        ui.on_password_selected(move || {
            let Some(ui) = w.upgrade() else { return };
            let mut packages = Vec::new();
            for id in selected_ids(&st) {
                if let Ok(l) = engine.link(id) {
                    if !packages.contains(&l.package) {
                        packages.push(l.package);
                    }
                }
            }
            let all = engine.packages().unwrap_or_default();
            for pkg in packages {
                let Some(p) = all.iter().find(|p| p.id == pkg) else {
                    continue;
                };
                let (title, text) = view::password_edit_texts(&p.name, p.password.is_some());
                ask_password(&ui.as_weak(), &queue, pkg, title, text);
            }
        });
    }
}

/// Lista de plugins e erros nas Configurações.
fn show_plugins(ui: &AppWindow, engine: &Engine) {
    let (list, errors) = engine.plugins();
    let rows: Vec<PluginRow> = list.iter().map(view::plugin_row).collect();
    ui.set_plugins(ModelRc::new(VecModel::from(rows)));
    let errs: Vec<SharedString> = errors
        .iter()
        .map(|(f, e)| {
            let file = f.file_name().unwrap_or(f.as_os_str()).to_string_lossy();
            format!("{file}: {}", lang::message(e)).into()
        })
        .collect();
    ui.set_plugin_errors(ModelRc::new(VecModel::from(errs)));
}

/// Abre a pasta em si (não a pasta de cima, como `open_in_explorer`).
fn open_folder(dir: &Path) {
    let cmd = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

fn open_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("explorer");
        if path.is_file() {
            cmd.arg(format!("/select,{}", path.display()));
        } else if let Some(dir) = path.parent().filter(|d| d.exists()) {
            cmd.arg(dir);
        } else {
            return;
        }
        let _ = cmd.spawn();
    }
    #[cfg(not(windows))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

/// Avisos do engine viram toasts; falhas também.
fn forward_events(
    rt: &tokio::runtime::Runtime,
    mut rx: tokio::sync::broadcast::Receiver<Event>,
    engine: &Engine,
    ui: slint::Weak<AppWindow>,
    space: SpacePending,
    passwords: PasswordQueue,
) {
    let engine = engine.clone();
    rt.spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(e) => e,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return,
            };
            let cfg = engine.config();
            let msg = match ev {
                Event::Notice { level, text } => {
                    if text.starts_with("Conta expirada em ") && cfg.notify_account && !cfg.quiet {
                        notify::show("Conta expirada", &text)
                    }
                    Some((text, level != NoticeLevel::Info))
                }
                Event::AccountsChecked { .. } => {
                    let ui2 = ui.clone();
                    let engine2 = engine.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui2.upgrade() {
                            show_accounts(&ui, &engine2);
                        }
                    });
                    None
                }
                Event::PluginsChanged {
                    loaded,
                    removed,
                    errors,
                } => {
                    let ui2 = ui.clone();
                    let engine2 = engine.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui2.upgrade() {
                            show_plugins(&ui, &engine2);
                        }
                    });
                    view::plugins_message(&loaded, &removed, &errors)
                }
                Event::NoSpace { link, need, free } => {
                    if cfg.notify_space && !cfg.quiet {
                        notify::show(
                            "Disco quase cheio",
                            "Confira o espaço disponível antes de continuar.",
                        )
                    }
                    let n = {
                        let mut p = space.lock().unwrap();
                        if !p.contains(&link) {
                            p.push(link);
                        }
                        p.len()
                    };
                    let name = engine.link(link).map(|l| l.name).unwrap_or_default();
                    let dir = engine
                        .file_path(link)
                        .ok()
                        .flatten()
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .unwrap_or_else(|| cfg.download_dir.clone());
                    let text = view::space_text(&name, n, need, free, &dir);
                    let ui = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui.upgrade() {
                            ui.set_space_text(text.into());
                            ui.set_show_space(true);
                        }
                    });
                    None
                }
                Event::PasswordNeeded {
                    package,
                    file,
                    archive,
                    message,
                } => {
                    let pkg_name = package_name(&engine, package);
                    let (title, text) = view::password_texts(&pkg_name, &file, archive, &message);
                    ask_password(&ui, &passwords, package, title, text);
                    None
                }
                // O pedido de senha já aparece no diálogo.
                Event::StateChanged {
                    state: LinkState::Failed { reason },
                    ..
                } if reason.starts_with(vz_engine::PASSWORD_REASON) => None,
                // Falta de espaço já aparece no diálogo.
                Event::StateChanged {
                    link,
                    state: LinkState::Failed { .. },
                } if space.lock().unwrap().contains(&link) => None,
                Event::StateChanged {
                    link,
                    state: LinkState::Failed { reason },
                } => {
                    let name = engine.link(link).map(|l| l.name).unwrap_or_default();
                    if cfg.notify_failed && !cfg.quiet {
                        notify::show("Download falhou", &format!("{name}\n{reason}"));
                    }
                    Some((format!("{name}: {reason}"), true))
                }
                Event::StateChanged {
                    link,
                    state: LinkState::Finished,
                } if cfg.notify_file && !cfg.quiet => {
                    if let Ok(l) = engine.link(link) {
                        notify::show("Download concluído", &l.name)
                    }
                    None
                }
                Event::StateChanged {
                    link,
                    state: LinkState::Waiting { reason },
                } if reason == "Captcha pendente" && cfg.notify_captcha && !cfg.quiet => {
                    if let Ok(l) = engine.link(link) {
                        notify::show("Captcha pendente", &l.host)
                    }
                    None
                }
                Event::PackageFinished { package } => {
                    if cfg.notify_finished && !cfg.quiet {
                        let name = engine
                            .packages()
                            .ok()
                            .and_then(|ps| ps.into_iter().find(|p| p.id == package))
                            .map(|p| p.name)
                            .unwrap_or_default();
                        notify::show("Pacote concluído", &name);
                    }
                    None
                }
                _ => None,
            };
            if let Some((text, err)) = msg {
                let ui = ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui.upgrade() {
                        toast(&ui, text, err);
                    }
                });
            }
        }
    });
}
/// Captura da área de transferência, como no JDownloader: ligada por padrão,
/// pega links de arquivos (ou que um plugin reconhece) assim que são
/// copiados — inclusive de páginas copiadas como HTML — e os coloca no
/// Coletor, sem iniciar. O que já estava copiado antes de abrir é ignorado.
fn watch_clipboard(ui: &AppWindow, engine: &Engine, st: &Rc<RefCell<UiState>>) {
    if !engine.config().watch_clipboard {
        return;
    }
    let Ok(mut cb) = arboard::Clipboard::new() else {
        return;
    };
    let text = cb.get_text().unwrap_or_default();
    let html = cb.get().html().unwrap_or_default();
    let snapshot = format!("{text}\u{0}{html}");
    {
        let mut s = st.borrow_mut();
        if s.last_clipboard == snapshot {
            return;
        }
        let first = s.last_clipboard.is_empty();
        s.last_clipboard = snapshot;
        if first {
            return;
        }
    }
    let mut urls = view::extract_urls(&text);
    for u in view::extract_urls(&html.replace("href=", " ")) {
        if !urls.contains(&u) {
            urls.push(u);
        }
    }
    urls.retain(|u| engine.wants_url(u));
    if urls.is_empty() {
        return;
    }
    let start = engine.config().autostart;
    if let Some(mut r) = report(ui, engine.add_links(&urls, None, start)) {
        // Copiar de novo o que já está na lista não merece aviso.
        r.duplicates.clear();
        if let Some((msg, alert)) = view::add_message(&r, start) {
            toast(ui, msg, alert);
        }
    }
}
/// Links visíveis (fila ou coletor, com o filtro atual) de um pacote.
fn package_members(engine: &Engine, st: &Rc<RefCell<UiState>>, pkg: PackageId) -> Vec<i64> {
    let visible: HashSet<i64> = st.borrow().visible.iter().copied().collect();
    engine
        .snapshot()
        .unwrap_or_default()
        .into_iter()
        .filter(|v| v.link.package == pkg && visible.contains(&v.link.id.0))
        .map(|v| v.link.id.0)
        .collect()
}

/// Copia as URLs dos links selecionados, uma por linha.
fn copy_links(ui: &AppWindow, engine: &Engine, st: &Rc<RefCell<UiState>>) {
    let ids: HashSet<i64> = st.borrow().selected.clone();
    let Some(views) = report(ui, engine.snapshot()) else {
        return;
    };
    let urls: Vec<&str> = views
        .iter()
        .filter(|v| ids.contains(&v.link.id.0))
        .map(|v| v.link.url.as_str())
        .collect();
    let n = urls.len();
    match arboard::Clipboard::new().and_then(|mut c| c.set_text(urls.join("\n"))) {
        Ok(()) if n == 1 => toast(ui, "Link copiado", false),
        Ok(()) => toast(ui, format!("{n} links copiados"), false),
        Err(e) => toast(ui, format!("Não foi possível copiar: {e}"), true),
    }
}

/// Contas e estado do cofre na tela Contas.
pub(crate) fn show_accounts(ui: &AppWindow, engine: &Engine) {
    let now = vz_engine::vz_core::db::now();
    let rows: Vec<_> = engine
        .account_entries()
        .iter()
        .map(|a| view::account_row(a, now))
        .collect();
    ui.set_accounts(ModelRc::new(VecModel::from(rows)));
    ui.set_vault_unlocked(engine.vault_unlocked());
    ui.set_extract_passwords(engine.extract_password_count() as i32);
}

/// Estatísticas (sem busca) ou resultados da busca na fila e no histórico.
fn show_history(ui: &AppWindow, engine: &Engine, q: &str) {
    let mut message = String::new();
    if q.trim().is_empty() {
        match (|| {
            let [day, week, month] = engine.totals()?;
            Ok::<_, vz_engine::Error>((
                view::totals(day, week, month, engine.savings()?, engine.seconds_saved()?),
                engine.statistics()?,
            ))
        })() {
            Ok((totals, hosts)) => {
                ui.set_totals(totals);
                let rows: Vec<_> = hosts.iter().map(view::host_row).collect();
                ui.set_host_stats(ModelRc::new(VecModel::from(rows)));
            }
            Err(e) => message = e.to_string(),
        }
        ui.set_search_results(ModelRc::default());
    } else {
        match engine.search(q) {
            Ok(rows) => {
                let rows: Vec<_> = rows
                    .iter()
                    .map(|(id, name, host, state)| view::search_row(*id, name, host, state))
                    .collect();
                ui.set_search_results(ModelRc::new(VecModel::from(rows)));
            }
            Err(e) => message = e.to_string(),
        }
    }
    ui.set_history_message(lang::message(&message).into());
}

fn first_captcha(engine: &Engine) -> Option<vz_engine::vz_core::model::Link> {
    engine
        .snapshot()
        .ok()?
        .into_iter()
        .map(|v| v.link)
        .find(|l| matches!(&l.state,LinkState::Waiting{reason} if reason=="Captcha pendente"))
}
fn refresh(
    ui: &AppWindow,
    engine: &Engine,
    st: &Rc<RefCell<UiState>>,
    model: &Rc<VecModel<LinkRow>>,
) {
    let Some(views) = report(ui, engine.snapshot()) else {
        return;
    };
    let mut pending = views
        .iter()
        .filter(
            |v| matches!(&v.link.state,LinkState::Waiting{reason} if reason=="Captcha pendente"),
        )
        .peekable();
    ui.set_captcha_host(
        pending
            .peek()
            .map(|v| v.link.host.as_str())
            .unwrap_or("")
            .into(),
    );
    ui.set_captchas(pending.count() as i32);
    let packages = engine.packages().unwrap_or_default();
    let forecast = engine.forecast().unwrap_or_default();
    let cfg = engine.config();

    // Downloads e Coletor mostram partes diferentes da mesma lista.
    let collector_page = ui.get_page() == 2;
    let collected = views
        .iter()
        .filter(|v| v.link.state == LinkState::Collected)
        .count();
    let total = if collector_page {
        collected
    } else {
        views.len() - collected
    };
    let mut s = st.borrow_mut();
    let alive: HashSet<i64> = views.iter().map(|v| v.link.id.0).collect();
    s.selected.retain(|id| alive.contains(id));
    let needle = s.search.to_lowercase();
    let filtered: Vec<_> = views
        .iter()
        .filter(|v| (v.link.state == LinkState::Collected) == collector_page)
        .filter(|v| view::matches(v, &packages, &needle))
        .collect();
    s.visible = filtered.iter().map(|v| v.link.id.0).collect();
    let new_rows: Vec<LinkRow> = view::grouped_rows(&filtered, &packages, &s.selected);
    let has_sel = !s.selected.is_empty();
    drop(s);

    if model.row_count() == new_rows.len() {
        for (i, r) in new_rows.into_iter().enumerate() {
            if model.row_data(i).as_ref() != Some(&r) {
                model.set_row_data(i, r);
            }
        }
    } else {
        model.set_vec(new_rows);
    }

    let active = views.iter().filter(|v| v.link.state.is_active()).count();
    let queued = views.iter().filter(|v| v.link.state.is_runnable()).count();
    ui.set_total_count(total as i32);
    ui.set_has_selection(has_sel);
    ui.set_total_speed(view::speed_text(forecast.speed).into());
    ui.set_active_text(active.to_string().into());
    ui.set_queued_text(queued.to_string().into());
    ui.set_nav_badge(if active > 0 {
        active.to_string().into()
    } else {
        "".into()
    });
    ui.set_collector_badge(if collected > 0 {
        collected.to_string().into()
    } else {
        "".into()
    });
    ui.set_clipboard_on(cfg.watch_clipboard);
    ui.set_finish_text(view::finish_text(&forecast, active + queued).into());
    ui.set_free_text(view::free_space(&cfg.download_dir).into());
    ui.set_limit_text(
        engine
            .current_speed_limit()
            .map(|l| trf("Limite: {}", &[&view::speed_text(l as f64)]))
            .unwrap_or_default()
            .into(),
    );
    let title = if forecast.speed > 0.0 {
        format!("{} - Riverhaul", view::speed_text(forecast.speed))
    } else {
        "Riverhaul".to_string()
    };
    ui.set_title_text(title.into());
}

#[cfg(test)]
mod render_tests;
