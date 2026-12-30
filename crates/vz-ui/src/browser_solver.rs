//! Resolvedor de captcha "de navegador" sem incomodar o usuário: abre a
//! página do site num WebView2 (o Edge que já vem no Windows) numa janela
//! fora da tela e deixa o próprio widget do captcha rodar. O Turnstile, na
//! maioria das vezes, libera um navegador de verdade sem pedir clique.
//!
//! Dois modos:
//! - **token**: lê o token que o widget grava no formulário
//!   (`cf-turnstile-response`, `g-recaptcha-response`, `h-captcha-response`).
//!   Serve para sites em que a página só envia o token quando o usuário clica.
//! - **link**: o plugin informa o padrão do link final; o site segue o próprio
//!   fluxo (inclusive gastar o token) e o primeiro link da página que casar,
//!   ou o download que a página iniciar, volta para o plugin. Serve para
//!   páginas que usam o token sozinhas assim que ele chega.
//!
//! Não há disfarce nem manipulação do desafio: é um navegador comum. Quando
//! o captcha exige interação, o prazo esgota e o Riverhaul passa para o próximo
//! resolvedor (serviço do usuário ou janela manual).

use std::sync::mpsc;
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalPosition, LogicalSize},
    event::Event,
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::{run_return::EventLoopExtRunReturn, windows::EventLoopBuilderExtWindows},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

/// Roda na página a cada meio segundo e avisa o Riverhaul pelo canal IPC.
/// `__vzLink` é o padrão do link final (modo link) ou `null` (modo token).
const WATCH: &str = r#"(function () {
  // Diálogos modais travariam a janela invisível.
  window.alert = function () {};
  window.confirm = function () { return true; };
  window.prompt = function () { return null; };
  const post = (m) => { try { window.ipc.postMessage(m); } catch (e) {} };
  const names = ["cf-turnstile-response", "g-recaptcha-response", "h-captcha-response"];
  const link = window.__vzLink ? new RegExp(window.__vzLink) : null;
  post("ua:" + navigator.userAgent);
  setInterval(function () {
    if (link) {
      for (const a of document.querySelectorAll("a[href]")) {
        if (link.test(a.href)) { post("link:" + a.href); return; }
      }
      return;
    }
    for (const n of names) {
      for (const el of document.getElementsByName(n)) {
        if (el.value && el.value.length > 20) { post("token:" + el.value); return; }
      }
    }
  }, 500);
})();"#;

enum Msg {
    /// Token do widget (modo token) ou link final/download (modo link).
    Found(String),
    UserAgent(String),
    Timeout,
}

/// Abre `page_url` e espera, por até `timeout`, o token do captcha ou, com
/// `link`, o primeiro link da página que casar (ou o download que a página
/// iniciar), devolvido como JSON `{"url": …, "headers": [[nome, valor], …]}`
/// com os cookies e o user-agent da sessão do navegador.
/// Uma janela por vez: duas instâncias do WebView2 juntas se atrapalham.
pub fn solve(page_url: &str, link: Option<&str>, timeout: Duration) -> Result<String, String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    run(page_url, link, timeout)
}

fn run(page_url: &str, link: Option<&str>, timeout: Duration) -> Result<String, String> {
    let url = url::Url::parse(page_url).map_err(|_| "endereço do captcha inválido".to_string())?;
    if url.scheme() != "https" {
        return Err("o captcha só é aberto em páginas https".into());
    }
    if let Some(p) = link {
        regex::Regex::new(p).map_err(|e| format!("padrão de link inválido: {e}"))?;
    }
    let mut events = EventLoopBuilder::<Msg>::with_user_event()
        .with_any_thread(true)
        .build();
    // Janela de verdade (o WebView2 congela janelas ocultas), mas fora da
    // tela, sem barra de tarefas e sem foco.
    let show = std::env::var_os("RIVERHAUL_SOLVER_VISIBLE").is_some();
    let mut builder = WindowBuilder::new()
        .with_title("Riverhaul • captcha")
        .with_inner_size(LogicalSize::new(480.0, 640.0))
        .with_focused(false);
    if !show {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder = builder
            .with_position(LogicalPosition::new(-32000.0, -32000.0))
            .with_skip_taskbar(true)
            .with_decorations(false);
    }
    let window = builder.build(&events).map_err(|e| e.to_string())?;
    let proxy = events.create_proxy();
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut context = WebContext::new(Some(temp.path().to_path_buf()));
    let pattern = serde_json::to_string(&link).unwrap_or_else(|_| "null".into());
    let in_link_mode = link.is_some();
    let view = WebViewBuilder::new_with_web_context(&mut context)
        // Fora da tela o Chromium trataria a janela como encoberta e
        // pararia os timers da página (e o captcha junto).
        .with_additional_browser_args(
            "--disable-features=CalculateNativeWinOcclusion \
             --disable-backgrounding-occluded-windows --disable-renderer-backgrounding",
        )
        .with_url(url.as_str())
        .with_incognito(true)
        .with_devtools(false)
        .with_initialization_script(format!("window.__vzLink = {pattern};\n{WATCH}"))
        .with_navigation_handler(|u| u.starts_with("https://") || u == "about:blank")
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        // Nada é baixado por esta janela: no modo link, o endereço vai para
        // o plugin.
        .with_download_started_handler({
            let proxy = proxy.clone();
            move |url, _| {
                if in_link_mode && url.starts_with("https://") {
                    let _ = proxy.send_event(Msg::Found(url));
                }
                false
            }
        })
        .with_ipc_handler(move |req| {
            let body = req.body();
            if let Some(v) = body
                .strip_prefix("token:")
                .or_else(|| body.strip_prefix("link:"))
            {
                let _ = proxy.send_event(Msg::Found(v.to_string()));
            } else if let Some(v) = body.strip_prefix("ua:") {
                let _ = proxy.send_event(Msg::UserAgent(v.to_string()));
            }
        })
        .build(&window)
        .map_err(|e| e.to_string())?;

    let deadline = Instant::now() + timeout;
    // Vigia: acorda o laço no fim do prazo mesmo que a página o mantenha ocupado.
    {
        let proxy = events.create_proxy();
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            let _ = proxy.send_event(Msg::Timeout);
        });
    }
    let (tx, rx) = mpsc::channel();
    let mut agent = String::new();
    events.run_return(|event, _, flow| {
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250));
        match event {
            Event::UserEvent(Msg::Timeout) => *flow = ControlFlow::Exit,
            Event::UserEvent(Msg::UserAgent(ua)) => agent = ua,
            Event::UserEvent(Msg::Found(v)) => {
                let _ = tx.send(v);
                *flow = ControlFlow::Exit;
            }
            // Prazo conferido em qualquer evento (sites que redesenham sem
            // parar nunca deixam o laço ocioso).
            _ if Instant::now() >= deadline => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
    let found = rx
        .try_recv()
        .map_err(|_| "o captcha não se resolveu sozinho no navegador interno".to_string())?;
    if !in_link_mode {
        return Ok(found);
    }
    // Modo link: o link pode depender da sessão deste navegador.
    let cookie = view
        .cookies_for_url(&found)
        .unwrap_or_default()
        .iter()
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect::<Vec<_>>()
        .join("; ");
    let mut headers = vec![];
    if !cookie.is_empty() {
        headers.push(("Cookie", cookie));
    }
    if !agent.is_empty() {
        headers.push(("User-Agent", agent));
    }
    Ok(serde_json::json!({ "url": found, "headers": headers }).to_string())
}

#[cfg(test)]
mod tests {
    use vz_engine::vz_core::model::{host_of, Link, LinkId, LinkState, PackageId, Priority};
    use vz_engine::vz_plugins::captcha::{CaptchaSolve, Challenge};
    use vz_engine::vz_plugins::{http::Web, js::Env, storage::Storage, Registry};

    /// Abre uma página real com captcha e espera o token (ou o link, com
    /// `RIVERHAUL_SOLVER_PATTERN`):
    /// `RIVERHAUL_SOLVER_URL=<página> cargo test -p vz-ui solver_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn solver_live() {
        let url = std::env::var("RIVERHAUL_SOLVER_URL").expect("defina RIVERHAUL_SOLVER_URL");
        let pattern = std::env::var("RIVERHAUL_SOLVER_PATTERN").ok();
        let started = std::time::Instant::now();
        let r = super::solve(&url, pattern.as_deref(), std::time::Duration::from_secs(60));
        println!("{r:?} em {:?}", started.elapsed());
        assert!(r.is_ok(), "{r:?}");
    }

    struct Browser;
    impl CaptchaSolve for Browser {
        fn solve(&self, c: &Challenge) -> Result<String, String> {
            super::solve(
                c.page_url().ok_or("sem página")?,
                c.link_pattern(),
                std::time::Duration::from_secs(60),
            )
        }
    }

    /// Plugin real + captcha pelo navegador interno, até o primeiro KB:
    /// `RIVERHAUL_SOLVER_LINK=<link> cargo test -p vz-ui plugin_captcha_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn plugin_captcha_live() {
        let url = std::env::var("RIVERHAUL_SOLVER_LINK").expect("defina RIVERHAUL_SOLVER_LINK");
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut env = Env::new(
            std::sync::Arc::new(Web::new(rt.handle().clone())),
            std::sync::Arc::new(Storage::in_memory()),
        );
        env.captcha = Some(std::sync::Arc::new(Browser));
        let registry = Registry::new(std::sync::Arc::new(env));
        let p = registry.find(&url).expect("URL sem plugin");
        let link = Link {
            id: LinkId(1),
            package: PackageId(1),
            url: url.clone(),
            host: host_of(&url),
            name: host_of(&url),
            size: None,
            done: 0,
            state: LinkState::Queued,
            priority: Priority::Normal,
            position: 0,
            added_at: 0,
            expected_hash: None,
            speed_limit: None,
            password: None,
        };
        let r = rt.block_on(p.resolve(&link));
        println!("{r:?}");
        let r = r.expect("falha ao resolver");
        let mut cmd = std::process::Command::new("curl");
        cmd.args([
            "-s",
            "-L",
            "-o",
            "NUL",
            "-w",
            "%{http_code}",
            "-r",
            "0-1023",
        ]);
        for (k, v) in &r.headers {
            cmd.arg("-H").arg(format!("{k}: {v}"));
        }
        let out = cmd.arg(&r.url).output().unwrap();
        let code = String::from_utf8_lossy(&out.stdout).to_string();
        println!("download: HTTP {code}");
        assert!(code.starts_with('2'), "HTTP {code}");
    }
}
