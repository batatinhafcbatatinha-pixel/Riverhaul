use super::*;
use tao::{
    event::{Event as WindowEventLoop, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::{run_return::EventLoopExtRunReturn, windows::EventLoopBuilderExtWindows},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

enum Task {
    Login(String, bool),
    Captcha(LinkId, String),
}

pub fn wire(ui: &AppWindow, engine: &Engine) {
    ui.set_web_login(true);
    let w = ui.as_weak();
    let e = engine.clone();
    ui.on_account_login(move |domain, premium| {
        // Plugin da pasta do usuário não recebe a sessão do cofre.
        let local = |host: &String| {
            e.plugins().0.iter().any(|p| {
                !matches!(p.source, vz_engine::vz_plugins::Source::Builtin)
                    && p.domains.contains(host)
            })
        };
        let Some(host) = e.account_domain(&domain).filter(|h| !local(h)) else {
            if let Some(ui) = w.upgrade() {
                toast(
                    &ui,
                    "Informe um site que o Riverhaul conhece, como youtube.com.",
                    true,
                )
            }
            return;
        };
        launch(w.clone(), e.clone(), Task::Login(host, premium));
    });
    let w = ui.as_weak();
    let e = engine.clone();
    ui.on_captcha_open(move || {
        if let Some(l) = first_captcha(&e) {
            launch(w.clone(), e.clone(), Task::Captcha(l.id, l.url))
        }
    });
}
fn launch(w: slint::Weak<AppWindow>, engine: Engine, task: Task) {
    let login = match &task {
        Task::Login(host, _) => Some(host.clone()),
        Task::Captcha(..) => None,
    };
    std::thread::spawn(move || {
        let result = run(&engine, task).map_err(|e| e.to_string());
        let _ = w.upgrade_in_event_loop(move |ui| {
            crate::show_accounts(&ui, &engine);
            if let (Some(host), Ok(Some(_))) = (&login, &result) {
                engine.check_accounts(Some(host));
            }
            match result {
                Ok(Some(msg)) => toast(&ui, msg, false),
                Ok(None) => {}
                Err(msg) => toast(&ui, msg, true),
            }
        });
    });
}
fn run(engine: &Engine, task: Task) -> Result<Option<&'static str>, Box<dyn std::error::Error>> {
    let (url, title) = match &task {
        Task::Login(host, _) => (
            format!("https://{host}/"),
            trf(
                "{} • Entre na conta e feche esta janela para confirmar",
                &[&format!("Riverhaul • {host}")],
            ),
        ),
        Task::Captcha(_, url) => (
            url.replacen("http://", "https://", 1),
            format!(
                "Riverhaul • {}",
                tr("Resolva o captcha e clique no download")
            ),
        ),
    };
    if url::Url::parse(&url)?.scheme() != "https" {
        return Err("Endereço inválido".into());
    }
    let mut events = EventLoopBuilder::<String>::with_user_event()
        .with_any_thread(true)
        .build();
    let window = WindowBuilder::new().with_title(&title).build(&events)?;
    let proxy = events.create_proxy();
    let temp = tempfile::tempdir()?;
    let mut context = WebContext::new(Some(temp.path().to_path_buf()));
    let captcha = matches!(task, Task::Captcha(..));
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(&url)
        .with_incognito(true)
        .with_devtools(false)
        .with_navigation_handler(|u| u.starts_with("https://"))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_download_started_handler(move |url, _| {
            if captcha && url.starts_with("https://") {
                let _ = proxy.send_event(url);
            }
            false
        })
        .build(&window)?;
    let mut direct = None;
    events.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            WindowEventLoop::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::Exit,
            WindowEventLoop::UserEvent(url) => {
                direct = Some(url);
                *flow = ControlFlow::Exit
            }
            _ => {}
        }
    });
    let confirm = |message: String| {
        rfd::MessageDialog::new()
            .set_title("Riverhaul")
            .set_description(message)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show()
            == rfd::MessageDialogResult::Yes
    };
    match task {
        Task::Captcha(id, _) => {
            if let Some(url) = direct {
                let host = url::Url::parse(&url)?
                    .host_str()
                    .unwrap_or_default()
                    .to_string();
                if confirm(trf("Continuar o download de {} no Riverhaul?", &[&host])) {
                    engine.resume_captcha(id, &url)?;
                    return Ok(Some("Download retomado"));
                }
            }
        }
        Task::Login(host, premium) => {
            if confirm(trf(
                "Salvar a sessão desta janela de {} no cofre para os próximos downloads?",
                &[&host],
            )) {
                let mut header = zeroize::Zeroizing::new(String::new());
                for c in view.cookies_for_url(&url)? {
                    if !header.is_empty() {
                        header.push_str("; ")
                    }
                    header.push_str(c.name());
                    header.push('=');
                    header.push_str(c.value());
                }
                if header.is_empty() {
                    return Err("O site não forneceu uma sessão para este domínio.".into());
                }
                engine.save_account(&host, &header, premium, 0)?;
                return Ok(Some("Sessão salva no cofre"));
            }
        }
    }
    Ok(None)
}
