use super::*;
use crate::http::Response;
use std::collections::HashMap;

/// Respostas prontas por URL; registra o que foi pedido.
#[derive(Default)]
pub(crate) struct Fake {
    pub pages: HashMap<String, Response>,
    /// Respostas específicas para POST na mesma URL (ex.: captcha do Turnstile).
    pub posts: HashMap<String, Response>,
    pub seen: Arc<Mutex<Vec<Request>>>,
}

impl Fake {
    pub fn page(mut self, url: &str, status: u16, body: &str) -> Self {
        self.pages.insert(
            url.to_string(),
            Response {
                status,
                url: url.to_string(),
                headers: vec![("content-type".into(), "text/html".into())],
                body: body.to_string(),
            },
        );
        self
    }
}

impl Fake {
    pub fn json(self, url: &str, body: &str) -> Self {
        self.with(url, 200, &[("content-type", "application/json")], body)
    }

    pub fn with(mut self, url: &str, status: u16, headers: &[(&str, &str)], body: &str) -> Self {
        self.pages.insert(
            url.to_string(),
            Response {
                status,
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                body: body.to_string(),
            },
        );
        self
    }

    /// Resposta que chega depois de um redirecionamento.
    pub fn redirect(mut self, from: &str, to: &str, body: &str) -> Self {
        self.pages.insert(
            from.to_string(),
            Response {
                status: 200,
                url: to.to_string(),
                headers: vec![("content-type".into(), "text/html".into())],
                body: body.to_string(),
            },
        );
        self
    }

    /// Resposta só para POST na URL (GET continua usando `pages`).
    pub fn post(mut self, url: &str, status: u16, headers: &[(&str, &str)], body: &str) -> Self {
        self.posts.insert(
            url.to_string(),
            Response {
                status,
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                body: body.to_string(),
            },
        );
        self
    }
}

impl Http for Fake {
    fn session(&self) -> Box<dyn Session> {
        struct S {
            pages: HashMap<String, Response>,
            posts: HashMap<String, Response>,
            seen: Arc<Mutex<Vec<Request>>>,
        }
        impl Session for S {
            fn send(&mut self, req: Request) -> Result<Response, String> {
                self.seen.lock().unwrap().push(req.clone());
                let reply = if req.method == "POST" {
                    self.posts
                        .get(&req.url)
                        .or_else(|| self.pages.get(&req.url))
                } else {
                    self.pages.get(&req.url)
                };
                reply
                    .cloned()
                    .ok_or_else(|| format!("sem página para {}", req.url))
            }
            fn cookie_header(&self, url: &str) -> Option<String> {
                url.contains("cookie").then(|| "sessao=1".to_string())
            }
        }
        Box::new(S {
            pages: self.pages.clone(),
            posts: self.posts.clone(),
            seen: self.seen.clone(),
        })
    }
}

pub(crate) fn env_with(http: impl Http + 'static) -> Arc<Env> {
    let mut e = Env::new(Arc::new(http), Arc::new(Storage::in_memory()));
    e.log = Arc::new(|_, _| {});
    e.limits.time = Duration::from_secs(2);
    Arc::new(e)
}

pub(crate) fn link(url: &str) -> Link {
    Link {
        id: vz_core::model::LinkId(1),
        package: vz_core::model::PackageId(1),
        url: url.into(),
        host: vz_core::model::host_of(url),
        name: vz_core::model::host_of(url),
        size: None,
        done: 0,
        state: vz_core::model::LinkState::Queued,
        priority: vz_core::model::Priority::Normal,
        position: 0,
        added_at: 0,
        expected_hash: None,
        speed_limit: None,
        password: None,
    }
}

const HEAD: &str = r#"export const manifest = { id: "t", version: "1", domains: ["t.com"],
  patterns: ["https?://t\\.com/.+"], maxConnections: { free: 2 } };
"#;

fn run(body: &str, http: Fake, url: &str) -> Result<Resolved, PluginError> {
    let src = format!("{HEAD}{body}");
    let p = JsPlugin::load("t.js", &src, env_with(http)).unwrap();
    p.resolve_blocking(&link(url))
}

#[test]
fn captcha_returns_control_to_scheduler() {
    let r = run(
        "export async function resolve(link,ctx){ctx.captcha.request()}",
        Fake::default(),
        "https://t.com/page",
    );
    assert_eq!(r.unwrap_err(), PluginError::Captcha);
}

struct TestCaptcha {
    answer: Result<String, String>,
    seen: Arc<Mutex<Vec<crate::captcha::Challenge>>>,
}

impl crate::captcha::CaptchaSolve for TestCaptcha {
    fn solve(&self, challenge: &crate::captcha::Challenge) -> Result<String, String> {
        self.seen.lock().unwrap().push(challenge.clone());
        self.answer.clone()
    }
}

fn run_with_captcha(
    body: &str,
    answer: Result<String, String>,
) -> (
    Result<Resolved, PluginError>,
    Arc<Mutex<Vec<crate::captcha::Challenge>>>,
) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut env = Env::new(Arc::new(Fake::default()), Arc::new(Storage::in_memory()));
    env.log = Arc::new(|_, _| {});
    env.limits.time = Duration::from_secs(2);
    env.captcha = Some(Arc::new(TestCaptcha {
        answer,
        seen: seen.clone(),
    }));
    let src = format!("{HEAD}{body}");
    let p = JsPlugin::load("t.js", &src, Arc::new(env)).unwrap();
    (p.resolve_blocking(&link("https://t.com/a")), seen)
}

#[test]
fn captcha_automatic_solver_returns_token_or_falls_back_to_manual() {
    let (r, seen) = run_with_captcha(
        r#"export async function resolve(link, ctx) {
            const token = ctx.captcha.request({type:"image", image:"data:image/png;base64,QUJD", uppercase:true, max_length:6});
            return "https://t.com/" + token;
        }"#,
        Ok("AB12".into()),
    );
    assert_eq!(r.unwrap().url, "https://t.com/AB12");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    match &seen[0] {
        crate::captcha::Challenge::Image {
            image,
            uppercase,
            max_length,
            ..
        } => {
            assert_eq!(image, "data:image/png;base64,QUJD");
            assert_eq!(*uppercase, Some(true));
            assert_eq!(*max_length, Some(6));
        }
        other => panic!("{other:?}"),
    }

    // Sem resposta do resolvedor, o link fica esperando a janela manual.
    let (r, seen) = run_with_captcha(
        r#"export async function resolve(link, ctx) {
            ctx.captcha.request({type:"recaptcha_v2", site_key:"k", page_url:"https://t.com"});
        }"#,
        Err("sem chave".into()),
    );
    assert_eq!(r.unwrap_err(), PluginError::Captcha);
    assert!(matches!(
        seen.lock().unwrap()[0],
        crate::captcha::Challenge::RecaptchaV2 { .. }
    ));

    // Sem resolvedor configurado, também cai no manual.
    let r = run(
        r#"export async function resolve(link, ctx) {
            ctx.captcha.request({type:"turnstile", site_key:"k", page_url:"https://t.com"});
        }"#,
        Fake::default(),
        "https://t.com/a",
    );
    assert_eq!(r.unwrap_err(), PluginError::Captcha);
}

#[test]
fn captcha_solve_reports_provider_errors() {
    let (r, _) = run_with_captcha(
        r#"export async function resolve(link, ctx) {
            return "https://t.com/" + ctx.captcha.solve({type:"image", image:"QUJD"});
        }"#,
        Err("chave inválida".into()),
    );
    assert!(
        matches!(&r, Err(PluginError::Failed(m)) if m.contains("chave inválida")),
        "{r:?}"
    );
    let (r, _) = run_with_captcha(
        r#"export async function resolve(link, ctx) {
            ctx.captcha.solve({type:"image"});
        }"#,
        Ok("x".into()),
    );
    assert!(
        matches!(&r, Err(PluginError::Failed(m)) if m.contains("desafio de captcha")),
        "{r:?}"
    );
}

#[test]
fn account_is_scoped_to_builtin_domain() {
    let dir = tempfile::tempdir().unwrap();
    let mut v = vz_vault::Vault::open(dir.path(), Some("teste")).unwrap();
    v.data.accounts.push(vz_vault::Account {
        domain: "t.com".into(),
        cookie: "sid=secret".into(),
        premium: true,
        expires: 0,
        checked_at: 0,
        valid: None,
        traffic_left: None,
        note: None,
    });
    let env = env_with(Fake::default());
    *env.vault.lock().unwrap() = Some(v);
    let src=format!("{HEAD} export async function resolve(link,ctx){{return ctx.account?.premium ? 'https://t.com/vip' : 'https://t.com/free'}}");
    let plugin = JsPlugin::load("t.js", &src, env).unwrap();
    let check = |p: &JsPlugin, url: &str| p.resolve_blocking(&link(url)).unwrap().url;
    assert_eq!(check(&plugin, "https://t.com/a"), "https://t.com/free");
    let builtin = plugin.builtin();
    assert_eq!(check(&builtin, "https://t.com/a"), "https://t.com/vip");
    assert_eq!(check(&builtin, "https://other.com/a"), "https://t.com/free");
    assert_eq!(check(&builtin, "http://t.com/a"), "https://t.com/free");
}

#[test]
fn account_status_comes_from_site_even_after_local_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let mut v = vz_vault::Vault::open(dir.path(), Some("teste")).unwrap();
    v.data.accounts.push(vz_vault::Account {
        domain: "t.com".into(),
        cookie: "sid=secret".into(),
        premium: false,
        expires: 1,
        checked_at: 0,
        valid: None,
        traffic_left: None,
        note: None,
    });
    let env = env_with(Fake::default().json(
        "https://t.com/api/me",
        r#"{"plan":"pro","until":1900000000,"left":5368709120}"#,
    ));
    *env.vault.lock().unwrap() = Some(v);
    let body = r#"
export async function resolve(link) { return link.url; }
export async function account(link, ctx) {
  const me = ctx.http.get("https://" + link.host + "/api/me").json();
  return { valid: true, premium: me.plan === "pro", expires: me.until, trafficLeft: me.left, message: "plano " + me.plan };
}"#;
    let src = format!("{HEAD}{body}");
    let local = JsPlugin::load("t.js", &src, env.clone()).unwrap();
    // Plugin local não recebe a sessão do cofre: nada a consultar.
    assert_eq!(local.account_blocking("t.com").unwrap(), None);
    let builtin = local.builtin();
    let s = builtin.account_blocking("t.com").unwrap().unwrap();
    assert_eq!(
        s,
        AccountStatus {
            valid: true,
            premium: Some(true),
            expires: Some(1_900_000_000),
            traffic_left: Some(5 << 30),
            message: Some("plano pro".into()),
        }
    );
    // Sem conta para o domínio, não roda.
    assert_eq!(builtin.account_blocking("outro.com").unwrap(), None);
    // Plugin sem `account`: não sabe consultar.
    let plain = JsPlugin::load(
        "p.js",
        &format!("{HEAD} export async function resolve(l) {{ return l.url; }}"),
        env,
    )
    .unwrap()
    .builtin();
    assert_eq!(plain.account_blocking("t.com").unwrap(), None);
}

#[test]
fn string_result_gets_manifest_defaults() {
    let r = run(
        "export async function resolve(link) { return link.url + '/direto'; }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap();
    assert_eq!(r.url, "https://t.com/a/direto");
    assert_eq!(r.max_connections, Some(2));
    assert!(r.headers.is_empty(), "sem HTTP, sem cabeçalhos extras");
}

#[test]
fn page_parsing_with_html_regex_and_form() {
    let html = r#"<html><body>
        <a id="dl" class="btn" href="/arquivo/123?k=1">Baixar <b>agora</b></a>
        <script>var size = "4096";</script>
        <form id="f" action="https://t.com/go" method="post">
          <input type="hidden" name="op" value="download2"><input name="id" value="abc">
        </form></body></html>"#;
    let http = Fake::default().page("https://t.com/f/1", 200, html);
    let seen = http.seen.clone();
    let r = run(
        r##"export async function resolve(link, ctx) {
            const page = await ctx.http.get(link.url, { headers: { Referer: "https://t.com/" } });
            if (!page.ok) throw new Error("http " + page.status);
            const a = ctx.html.first(page.text, "a#dl");
            const form = ctx.html.form(page.text, "#f");
            const size = ctx.regex(page.text, /size = "(\d+)"/);
            const all = ctx.regexAll("a1 b2 c3", "[a-z](\\d)");
            return {
              url: ctx.url.join(page.url, ctx.html.attr(page.text, "a#dl", "href")),
              name: a.text + "-" + size + "-" + form.fields.op + "-" + form.method + "-" + all.join(""),
              headers: { "X-Teste": ctx.base64.decode(ctx.base64.encode("ok")) },
              hash: { algo: "SHA256", hex: "ABCD" },
            };
        }"##,
        http,
        "https://t.com/f/1",
    )
    .unwrap();
    assert_eq!(r.url, "https://t.com/arquivo/123?k=1");
    assert_eq!(
        r.name.as_deref(),
        Some("Baixar agora-4096-download2-POST-123")
    );
    assert!(r.headers.contains(&("X-Teste".into(), "ok".into())));
    assert!(r.headers.iter().any(|(k, _)| k == "User-Agent"));
    assert_eq!(r.hash.as_ref().unwrap().algo, "sha256");
    assert_eq!(r.hash.unwrap().hex, "abcd");
    let req = &seen.lock().unwrap()[0];
    assert!(req
        .headers
        .contains(&("referer".into(), "https://t.com/".into())));
}

#[test]
fn post_form_and_json_bodies() {
    let http = Fake::default()
        .page(
            "https://t.com/form",
            200,
            "{\"link\":\"https://cdn.t.com/x.bin\"}",
        )
        .page("https://t.com/json", 200, "{}");
    let seen = http.seen.clone();
    let r = run(
        r#"export async function resolve(link, ctx) {
            ctx.http.post("https://t.com/json", { json: { a: 1 } });
            const r = ctx.http.post("https://t.com/form", { form: { op: "baixar", nome: "a b" } });
            return r.json().link;
        }"#,
        http,
        "https://t.com/f/1",
    )
    .unwrap();
    assert_eq!(r.url, "https://cdn.t.com/x.bin");
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].body.as_deref(), Some(&b"{\"a\":1}"[..]));
    assert!(seen[0]
        .headers
        .contains(&("content-type".into(), "application/json".into())));
    assert_eq!(seen[1].method, "POST");
    assert_eq!(seen[1].body.as_deref(), Some(&b"op=baixar&nome=a%20b"[..]));
}

#[test]
fn cookies_of_the_session_go_to_the_download() {
    let r = run(
        r#"export async function resolve(link, ctx) {
            ctx.http.get("https://t.com/cookie");
            return "https://cdn.t.com/cookie/arquivo";
        }"#,
        Fake::default().page("https://t.com/cookie", 200, ""),
        "https://t.com/a",
    )
    .unwrap();
    assert!(r.headers.contains(&("Cookie".into(), "sessao=1".into())));
}

#[test]
fn plugin_errors_vs_bugs() {
    // Error comum: mensagem do plugin, sem "plugin quebrado".
    let e = run(
        "export async function resolve(link, ctx) { ctx.offline('removido pelo dono'); }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert_eq!(
        e,
        PluginError::Failed("arquivo indisponível: removido pelo dono".into())
    );

    // Erro de rede vira Error comum.
    let e = run(
        "export async function resolve(link, ctx) { return ctx.http.get('https://t.com/nada').url; }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert!(
        matches!(e, PluginError::Failed(ref m) if m.contains("sem página")),
        "{e:?}"
    );

    // Bug (TypeError) com a linha.
    let e = run(
        "export async function resolve(link, ctx) {\n  const x = null;\n  return x.url;\n}",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    match e {
        PluginError::Broken { plugin, message } => {
            assert_eq!(plugin, "t");
            assert!(
                message.contains("linha 5") && message.contains("TypeError"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }

    // Resultado inválido.
    let e = run(
        "export async function resolve() { return { endereco: 'x' }; }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert!(matches!(e, PluginError::Broken { .. }), "{e:?}");
    let e = run(
        "export async function resolve() { return 'ftp://t.com/a'; }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert!(e.to_string().contains("URL inválida"), "{e}");
}

#[test]
fn infinite_loop_is_stopped() {
    let t = Instant::now();
    let e = run(
        "export async function resolve() { while (true) {} }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert!(e.to_string().contains("demorou demais"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[test]
fn memory_hog_is_stopped() {
    let e = run(
        "export async function resolve() { const a = []; while (true) a.push('x'.repeat(1e6)); }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert!(
        e.to_string().contains("memória") || e.to_string().contains("demorou"),
        "{e}"
    );
}

#[test]
fn no_filesystem_or_imports() {
    let src = format!("import * as os from 'os';\n{HEAD}export async function resolve() {{ return 'https://t.com/'; }}");
    assert!(JsPlugin::load("t.js", &src, env_with(Fake::default())).is_err());
    let e = run(
        "export async function resolve() { return typeof require + typeof std + typeof os + typeof __vz; }",
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    // Devolveu "undefined…": não é URL, então é recusado (mas sem acesso a nada).
    assert!(
        e.to_string()
            .contains("undefinedundefinedundefinedundefined"),
        "{e}"
    );
}

#[test]
fn storage_persists_between_calls_and_wait_extends_deadline() {
    let src = format!(
        "{HEAD}export async function resolve(link, ctx) {{
            const n = (ctx.storage.get('n') ?? 0) + 1;
            ctx.storage.set('n', n);
            ctx.wait(0.05);
            return 'https://t.com/' + n;
        }}"
    );
    let p = JsPlugin::load("t.js", &src, env_with(Fake::default())).unwrap();
    assert_eq!(
        p.resolve_blocking(&link("https://t.com/a")).unwrap().url,
        "https://t.com/1"
    );
    assert_eq!(
        p.resolve_blocking(&link("https://t.com/a")).unwrap().url,
        "https://t.com/2"
    );
}

#[test]
fn load_errors_are_explained() {
    let bad = |src: &str, hint: &str| {
        let e = JsPlugin::load("t.js", src, env_with(Fake::default())).unwrap_err();
        assert!(e.to_string().contains(hint), "{e}");
    };
    bad("export async function resolve() {}", "manifest");
    bad(HEAD, "resolve");
    bad(&format!("{HEAD}export const resolve = 1;"), "resolve");
    bad(
        "export const manifest = { id: 'T' };\nexport async function resolve() {}",
        "manifesto",
    );
    bad("export const manifest = {\n\n  id: ;\n};", "linha 3");
}

#[test]
fn expand_lists_with_package() {
    let src = r#"export const manifest = { id: "g", version: "1", domains: ["g.com"],
      patterns: ["https?://g\\.com/f/.+"], listPatterns: ["https?://g\\.com/album/.+"] };
    export async function resolve(link) { return link.url; }
    export async function expand(link, ctx) {
      return { package: "Álbum", items: ["https://g.com/f/1", { url: "https://g.com/f/2", name: "b.jpg", size: 10 },
        { url: "https://outro.com/x.zip", package: "Outro" }] };
    }"#;
    let p = JsPlugin::load("g.js", src, env_with(Fake::default())).unwrap();
    assert!(p.expands("https://g.com/album/9") && !p.expands("https://g.com/f/1"));
    assert!(p.accepts("https://g.com/album/9") && p.accepts("https://g.com/f/1"));
    let items = p.expand_blocking(&link("https://g.com/album/9")).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].package.as_deref(), Some("Álbum"));
    assert_eq!(items[1].name.as_deref(), Some("b.jpg"));
    assert_eq!(items[1].size, Some(10));
    assert_eq!(items[2].package.as_deref(), Some("Outro"));

    // Lista sem expand: recusado ao carregar.
    let bad = src.replace("export async function expand", "async function expand");
    let e = JsPlugin::load("g.js", &bad, env_with(Fake::default())).unwrap_err();
    assert!(e.message.contains("expand"), "{e}");
}

#[test]
fn binary_strings_hashes_and_password() {
    // XOR com chave, como o Bunkr faz com a URL final.
    let mut l = link("https://t.com/x");
    l.password = Some("abc".into());
    let src = format!(
        "{HEAD}{}",
        r#"export async function resolve(link, ctx) {
            const key = "K";
            const enc = btoa(Array.from("https://cdn.t.com/a.zip")
              .map((c) => String.fromCharCode(c.charCodeAt(0) ^ key.charCodeAt(0))).join(""));
            const dec = Array.from(atob(enc))
              .map((c) => String.fromCharCode(c.charCodeAt(0) ^ key.charCodeAt(0))).join("");
            const bin = atob("/wA=");
            return {
              url: dec,
              name: bin.charCodeAt(0) + "-" + bin.length + "-" + ctx.hash.sha256("abc").slice(0, 8)
                + "-" + ctx.hash.md5("") + "-" + link.password,
              password: " senha do post ",
            };
        }"#
    );
    let p = JsPlugin::load("t.js", &src, env_with(Fake::default())).unwrap();
    let r = p.resolve_blocking(&l).unwrap();
    assert_eq!(r.url, "https://cdn.t.com/a.zip");
    assert_eq!(
        r.name.as_deref(),
        Some("255-2-ba7816bf-d41d8cd98f00b204e9800998ecf8427e-abc")
    );
    assert_eq!(r.password.as_deref(), Some("senha do post"));
}

#[test]
fn need_password_is_its_own_error() {
    let e = run(
        r#"export async function resolve(link, ctx) {
            if (!link.password) ctx.needPassword("este link pede senha");
            return link.url;
        }"#,
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert_eq!(e, PluginError::NeedsPassword("este link pede senha".into()));
}

#[test]
fn retry_later_and_ytdlp_are_their_own_errors() {
    let e = run(
        r#"export async function resolve(link, ctx) { ctx.retryLater(90, "limite"); }"#,
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert_eq!(
        e,
        PluginError::RetryLater {
            seconds: 90,
            message: "limite".into()
        }
    );
    let e = run(
        r#"export async function resolve(link, ctx) { ctx.useYtdlp("só HLS"); }"#,
        Fake::default(),
        "https://t.com/a",
    )
    .unwrap_err();
    assert_eq!(e, PluginError::UseYtdlp("só HLS".into()));
}

#[test]
fn expand_passes_password_to_items() {
    let src = r#"export const manifest = { id: "g", version: "1", domains: ["g.com"],
      listPatterns: ["https?://g\\.com/a/.+"] };
    export async function expand(link, ctx) {
      return { package: "Álbum", password: "x1", items: [
        "https://g.com/f/1", { url: "https://g.com/f/2", password: "outra" } ] };
    }"#;
    let p = JsPlugin::load("g.js", src, env_with(Fake::default())).unwrap();
    let items = p.expand_blocking(&link("https://g.com/a/1")).unwrap();
    assert_eq!(items[0].password.as_deref(), Some("x1"));
    assert_eq!(items[1].password.as_deref(), Some("outra"));
    assert_eq!(items[0].package.as_deref(), Some("Álbum"));
}
