#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Interface desktop do Vazão.
//!
//! O engine roda num runtime tokio em segundo plano; a interface Slint fica
//! na thread principal e lê o estado a cada 500 ms (barato: SQLite em WAL).
//! Eventos urgentes (avisos, falhas) chegam pelo barramento e viram toasts.

mod notify;
mod view;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use vz_engine::vz_core::config::{Connections, DuplicateAction, Theme as ThemeMode};
use vz_engine::vz_core::events::{Event, NoticeLevel};
use vz_engine::vz_core::model::{LinkId, LinkState, PackageId};
use vz_engine::vz_core::order::SortKey;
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
        .thread_name("vazao-io")
        .build()
        .expect("runtime tokio");
    let dir = vz_engine::vz_core::data_dir();
    let engine = {
        let _g = rt.enter();
        match Engine::open(&dir) {
            Ok(e) => e,
            Err(e) => {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Vazão")
                    .set_description(format!(
                        "Não foi possível abrir os dados em {}:\n{e}",
                        dir.display()
                    ))
                    .show();
                return;
            }
        }
    };

    // Assina antes de adicionar os links da linha de comando: um aviso
    // (ex.: falta de espaço) pode sair antes de a janela existir.
    let events = engine.subscribe();

    // `vazao.exe <links…>`: adiciona e inicia (atalhos, "abrir com", scripts).
    let arg_urls = view::extract_urls(&std::env::args().skip(1).collect::<Vec<_>>().join(" "));
    if !arg_urls.is_empty() {
        if let Err(e) = engine.add_links(&arg_urls, None, true) {
            eprintln!("não foi possível adicionar os links: {e}");
        }
    }

    let ui = AppWindow::new().expect("criar janela");
    let st = Rc::new(RefCell::new(UiState::default()));
    let rows: Rc<VecModel<LinkRow>> = Rc::new(VecModel::default());
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_sort_options(ModelRc::new(VecModel::from(
        SortKey::ALL
            .iter()
            .map(|k| SharedString::from(k.label()))
            .collect::<Vec<_>>(),
    )));
    let cfg = engine.config();
    ui.set_sort_index(
        SortKey::ALL
            .iter()
            .position(|k| *k == cfg.sort)
            .unwrap_or(0) as i32,
    );
    ui.set_settings(view::settings_from(&cfg));
    ui.invoke_apply_theme(theme_index(cfg.theme));

    let space: SpacePending = Arc::default();
    let passwords: PasswordQueue = Arc::default();
    wire_callbacks(&ui, &engine, &st, &rows);
    wire_space_dialog(&ui, &engine, &space);
    wire_password_dialog(&ui, &engine, &st, &passwords);
    show_plugins(&ui, &engine);
    {
        let dir = dir.join("plugins");
        ui.on_open_plugins(move || {
            let _ = std::fs::create_dir_all(&dir);
            open_folder(&dir);
        });
    }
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

fn toast(ui: &AppWindow, text: impl Into<SharedString>, error: bool) {
    ui.set_toast(text.into());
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
                ui.set_add_text("".into());
                ui.set_add_package("".into());
                ui.set_add_count(0);
                ui.set_add_start(true);
                ui.set_show_add(true);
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
            if let Some(r) = report(
                &ui,
                engine.add_links(&urls, pkg.as_deref(), ui.get_add_start()),
            ) {
                ui.set_show_add(false);
                let pw = ui.get_add_password().trim().to_string();
                if !pw.is_empty() {
                    for (p, _) in &r.packages {
                        report(&ui, engine.set_package_password(*p, Some(&pw)));
                    }
                    ui.set_add_password("".into());
                }
                let to = if ui.get_add_start() || engine.config().autostart {
                    "a fila"
                } else {
                    "o Coletor"
                };
                if let Some((msg, alert)) = view::add_message(&r, to) {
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
            ui.set_add_text(urls.join("\n").into());
            ui.set_add_count(urls.len() as i32);
            ui.set_add_package("".into());
            ui.set_add_start(true);
            ui.set_show_add(true);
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
            if let Ok(Some(path)) = engine.file_path(LinkId(id as i64)) {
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
            let r = engine.update_config(|c| {
                c.download_dir = s.download_dir.as_str().into();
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
                c.theme = match s.theme {
                    1 => ThemeMode::Light,
                    2 => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                c.autostart = s.autostart;
                c.watch_clipboard = s.watch_clipboard;
                c.extract = s.extract;
                c.verify_hash = s.verify_hash;
                c.defender_scan = s.defender;
                c.duplicates = match s.duplicates {
                    1 => DuplicateAction::Delete,
                    2 => DuplicateAction::Hardlink,
                    _ => DuplicateAction::Keep,
                };
                c.warn_executables = s.warn_executables;
                c.blocked_domains = policy::parse_domains(&s.blocked_domains);
                c.dns_fallback = s.dns_fallback;
                c.notify_finished = s.notify_finished;
                c.notify_failed = s.notify_failed;
            });
            if report(&ui, r).is_some() {
                let cfg = engine.config();
                ui.set_settings(view::settings_from(&cfg));
                ui.invoke_apply_theme(theme_index(cfg.theme));
                ui.set_saved_note("Salvo".into());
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
                .set_title("Baixar em outra pasta")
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
            format!("{file}: {e}").into()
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
                Event::Notice { level, text } => Some((text, level != NoticeLevel::Info)),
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
                    if cfg.notify_failed {
                        notify::show("Download falhou", &format!("{name}\n{reason}"));
                    }
                    Some((format!("{name}: {reason}"), true))
                }
                Event::PackageFinished { package } => {
                    if cfg.notify_finished {
                        let name = engine
                            .packages()
                            .ok()
                            .and_then(|ps| ps.into_iter().find(|p| p.id == package))
                            .map(|p| p.name)
                            .unwrap_or_default();
                        notify::show("Download concluído", &name);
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
        let dest = if start { "a fila" } else { "o Coletor" };
        if let Some((msg, alert)) = view::add_message(&r, dest) {
            toast(ui, msg, alert);
        }
    }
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
    let new_rows: Vec<LinkRow> = filtered
        .iter()
        .map(|v| view::row(v, &packages, s.selected.contains(&v.link.id.0)))
        .collect();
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
        cfg.speed_limit
            .map(|l| format!("Limite: {}", view::speed_text(l as f64)))
            .unwrap_or_default()
            .into(),
    );
    let title = if forecast.speed > 0.0 {
        format!("Vazão — {}", view::speed_text(forecast.speed))
    } else {
        "Vazão".to_string()
    };
    ui.set_title_text(title.into());
}
