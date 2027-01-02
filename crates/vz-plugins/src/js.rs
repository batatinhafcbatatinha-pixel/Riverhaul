//! Plugins em JavaScript, rodando no QuickJS.
//!
//! Cada chamada cria um runtime novo e isolado (sem estado entre chamadas,
//! fora o `ctx.storage`), com limite de memória e de tempo. O plugin não tem
//! `require`, `import`, sistema de arquivos nem processos: só o objeto `ctx`
//! descrito em `docs/PLUGINS.md`.
//!
//! As funções de `ctx` são síncronas por baixo (a chamada inteira roda numa
//! thread de bloqueio), então `await ctx.http.get(…)` funciona e o plugin
//! pode ser escrito com `async`/`await` normalmente.

use crate::captcha::{CaptchaSolve, Challenge};
use crate::http::{Http, Request, Session, USER_AGENT};
use crate::storage::Storage;
use crate::{AccountStatus, Expanded, HostPlugin, Manifest, PluginError, Resolved};
use async_trait::async_trait;
use base64::Engine as _;
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Exception, Function, Module, Object, Runtime, Value,
};
use serde::Deserialize;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vz_core::model::{Checksum, Link};

/// Limites de cada chamada.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Tempo total da chamada, sem contar `ctx.wait`.
    pub time: Duration,
    pub memory: usize,
    /// Maior espera aceita em `ctx.wait`.
    pub max_wait: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(90),
            memory: 64 * 1024 * 1024,
            max_wait: Duration::from_secs(600),
        }
    }
}

pub type LogFn = dyn Fn(&str, &str) + Send + Sync;

/// O que os plugins JS recebem do programa.
pub struct Env {
    pub vault: Arc<Mutex<Option<vz_vault::Vault>>>,
    pub http: Arc<dyn Http>,
    pub storage: Arc<Storage>,
    /// Resolvedor automático de captchas (OCR local e/ou serviço externo).
    pub captcha: Option<Arc<dyn CaptchaSolve>>,
    /// `(id do plugin, mensagem)`.
    pub log: Arc<LogFn>,
    pub limits: Limits,
}

impl Env {
    pub fn new(http: Arc<dyn Http>, storage: Arc<Storage>) -> Self {
        Self {
            http,
            vault: Default::default(),
            storage,
            captcha: None,
            log: Arc::new(|id, msg| eprintln!("[plugin {id}] {msg}")),
            limits: Limits::default(),
        }
    }
}

/// Erro ao carregar: com a linha, quando dá para saber.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    pub line: Option<u32>,
    pub message: String,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(l) => write!(f, "linha {l}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

pub struct JsPlugin {
    builtin: bool,
    manifest: Manifest,
    file: String,
    source: Arc<str>,
    env: Arc<Env>,
}

impl std::fmt::Debug for JsPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsPlugin")
            .field("id", &self.manifest.id)
            .field("file", &self.file)
            .finish()
    }
}

/// API `ctx` montada em JavaScript sobre as funções do host (`__vz`).
const PRELUDE: &str = r#"
(() => {
  const vz = globalThis.__vz;
  delete globalThis.__vz;
  const asText = (v) => (v === undefined || v === null ? "" : String(v));
  function request(method, url, o) {
    o = o || {};
    const headers = {};
    for (const [k, v] of Object.entries(o.headers || {})) headers[String(k).toLowerCase()] = String(v);
    let body = null;
    if (o.form) {
      body = Object.entries(o.form)
        .map(([k, v]) => encodeURIComponent(k) + "=" + encodeURIComponent(asText(v)))
        .join("&");
      headers["content-type"] ??= "application/x-www-form-urlencoded";
    } else if (o.json !== undefined) {
      body = JSON.stringify(o.json);
      headers["content-type"] ??= "application/json";
    } else if (o.body !== undefined && o.body !== null) {
      body = String(o.body);
    }
    const r = JSON.parse(vz.http(JSON.stringify({
      method, url: asText(url), headers: Object.entries(headers), body,
      follow: o.followRedirects !== false,
    })));
    r.ok = r.status >= 200 && r.status < 300;
    r.header = (n) => r.headers[String(n).toLowerCase()] ?? null;
    r.json = () => JSON.parse(r.text);
    return r;
  }
  const select = (html, sel) => JSON.parse(vz.select(asText(html), String(sel)));
  const toRe = (p, flags) => (p instanceof RegExp ? p : new RegExp(String(p), flags || ""));
  // Tokens nunca começam com "{": isso marca o resultado do modo link.
  const captchaResult = (r) => {
    if (typeof r !== "string" || r.length === 0) return null;
    if (r[0] !== "{") return r;
    const o = JSON.parse(r);
    return { url: String(o.url), headers: Object.fromEntries(o.headers || []) };
  };
  const ctx = {
    captcha: {
      // Com um desafio, tenta OCR local, o navegador interno e o serviço
      // configurado e devolve o texto/token. Com `link` no desafio, o
      // navegador interno pode devolver `{url, headers}` (o link final do
      // site com a sessão do navegador). Se nada resolver, o link volta a
      // aguardar a resolução manual.
      request: (challenge) => {
        if (challenge !== undefined && challenge !== null) {
          try {
            const token = captchaResult(vz.captcha(JSON.stringify(challenge)));
            if (token) return token;
          } catch (_) {}
        }
        const e = new Error("Captcha pendente");
        e.name = "VzCaptcha";
        throw e;
      },
      solve: (challenge) => captchaResult(vz.captcha(JSON.stringify(challenge))),
    },
    account: globalThis.__vzAccount ?? null,
    http: {
      get: (url, o) => request("GET", url, o),
      head: (url, o) => request("HEAD", url, o),
      post: (url, o) => request("POST", url, o),
      request: (method, url, o) => request(String(method), url, o),
    },
    html: {
      select,
      first: (html, sel) => select(html, sel)[0] ?? null,
      attr: (html, sel, name) => {
        const e = select(html, sel)[0];
        return e ? e.attrs[String(name).toLowerCase()] ?? null : null;
      },
      text: (html, sel) => {
        const e = select(html, sel)[0];
        return e ? e.text : null;
      },
      form: (html, sel) => {
        const f = select(html, sel || "form")[0];
        if (!f) return null;
        const fields = {};
        for (const i of select(f.html, "input[name], textarea[name], select[name]")) {
          fields[i.attrs.name] = i.attrs.value ?? i.text ?? "";
        }
        return { action: f.attrs.action ?? "", method: (f.attrs.method || "get").toUpperCase(), fields };
      },
    },
    regex: (text, pattern, group) => {
      const m = toRe(pattern).exec(asText(text));
      if (!m) return null;
      const g = group === undefined ? (m.length > 1 ? 1 : 0) : group;
      return m[g] ?? null;
    },
    regexAll: (text, pattern, group) => {
      const re = toRe(pattern);
      const g = new RegExp(re.source, re.flags.includes("g") ? re.flags : re.flags + "g");
      const out = [];
      for (const m of asText(text).matchAll(g)) {
        out.push(m[group === undefined ? (m.length > 1 ? 1 : 0) : group] ?? null);
      }
      return out;
    },
    url: {
      join: (base, rel) => vz.urlJoin(asText(base), asText(rel)),
      query: (url) => JSON.parse(vz.urlQuery(asText(url))),
      host: (url) => vz.urlHost(asText(url)),
    },
    base64: {
      decode: (s) => vz.b64decode(asText(s)),
      encode: (s) => vz.b64encode(asText(s)),
    },
    // AES sobre strings "binárias" (um caractere por byte, como atob):
    // modos "ecb" e "cbc" (iv opcional, zeros), sem preenchimento.
    crypto: {
      aesDecrypt: (mode, key, data, iv) => vz.aes(String(mode), true, asText(key), asText(data), asText(iv)),
      aesEncrypt: (mode, key, data, iv) => vz.aes(String(mode), false, asText(key), asText(data), asText(iv)),
    },
    hash: {
      sha256: (s) => vz.hash("sha256", asText(s)),
      sha1: (s) => vz.hash("sha1", asText(s)),
      md5: (s) => vz.hash("md5", asText(s)),
    },
    storage: {
      get: (key) => JSON.parse(vz.storageGet(String(key))),
      set: (key, value) => vz.storageSet(String(key), value === undefined ? "null" : JSON.stringify(value)),
      remove: (key) => vz.storageSet(String(key), "null"),
    },
    log: (...a) => vz.log(a.map((x) => (typeof x === "string" ? x : JSON.stringify(x))).join(" ")),
    wait: (seconds) => vz.wait(Number(seconds) || 0),
    offline: (why) => {
      throw new Error("arquivo indisponível" + (why ? ": " + why : ""));
    },
    // O navegador que os pedidos anunciam (alguns sites amarram tokens a ele).
    userAgent: vz.userAgent,
    needPassword: (why) => {
      const e = new Error(why ? String(why) : "o link pede senha");
      e.name = "VzPassword";
      throw e;
    },
    // O site pediu espera longa: o link volta para a fila sozinho depois.
    retryLater: (seconds, why) => {
      const e = new Error(why ? String(why) : "o site pediu para esperar");
      e.name = "VzRetry";
      e.vzSeconds = Math.max(1, Math.round(Number(seconds) || 60));
      throw e;
    },
    // Só há streaming (HLS/DASH): o Riverhaul baixa a página original pelo yt-dlp.
    useYtdlp: (why) => {
      const e = new Error(why ? String(why) : "vídeo em streaming");
      e.name = "VzYtdlp";
      throw e;
    },
  };
  Object.freeze(ctx);
  globalThis.__vzCtx = ctx;
  // Como nos navegadores: strings "binárias" (um caractere por byte).
  globalThis.atob = (s) => vz.atob(asText(s));
  globalThis.btoa = (s) => vz.btoa(asText(s));
})();
"#;

#[derive(Deserialize)]
struct HttpIn {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    follow: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ResolveOut {
    Url(String),
    Full(Box<ResolveObj>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveObj {
    url: String,
    #[serde(default)]
    headers: std::collections::BTreeMap<String, String>,
    name: Option<String>,
    max_connections: Option<u8>,
    hash: Option<HashOut>,
    password: Option<String>,
    decrypt: Option<DecryptOut>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecryptOut {
    algo: String,
    key: String,
    iv: String,
    mega_mac: Option<String>,
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.trim();
    if s.len() != N * 2 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

impl DecryptOut {
    fn into_cipher(self) -> Result<vz_core::model::Cipher, String> {
        if !self.algo.eq_ignore_ascii_case("aes-128-ctr") {
            return Err(format!("decrypt: algoritmo não suportado ({})", self.algo));
        }
        let key = unhex::<16>(&self.key).ok_or("decrypt.key: 32 dígitos hex")?;
        let iv = unhex::<16>(&self.iv).ok_or("decrypt.iv: 32 dígitos hex")?;
        let mega_mac = match self.mega_mac {
            Some(m) => Some(unhex::<8>(&m).ok_or("decrypt.megaMac: 16 dígitos hex")?),
            None => None,
        };
        Ok(vz_core::model::Cipher { key, iv, mega_mac })
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ExpandOut {
    List(Vec<ExpandItem>),
    WithPackage {
        package: Option<String>,
        password: Option<String>,
        items: Vec<ExpandItem>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ExpandItem {
    Url(String),
    Full {
        url: String,
        name: Option<String>,
        size: Option<u64>,
        package: Option<String>,
        password: Option<String>,
        hash: Option<HashOut>,
        #[serde(default)]
        next: bool,
    },
}

#[derive(Deserialize)]
struct HashOut {
    algo: String,
    hex: String,
}

impl HashOut {
    fn into_checksum(self) -> Checksum {
        Checksum {
            algo: self.algo.to_ascii_lowercase(),
            hex: self.hex.to_ascii_lowercase(),
        }
    }
}

/// Estado da chamada, visto pelas funções do host e depois por quem chamou.
type CallState = Rc<RefCell<Option<Call>>>;

/// Estado de uma chamada, compartilhado com as funções do host.
struct Call {
    session: Box<dyn Session>,
    used_http: bool,
    deadline: Arc<Mutex<Instant>>,
}

impl JsPlugin {
    /// Compila, roda o topo do arquivo e valida manifesto e funções.
    pub fn load(file: &str, source: &str, env: Arc<Env>) -> Result<Self, LoadError> {
        let manifest_json = with_module(file, source, &env, |ctx, ns| {
            let m: Value = ns.get("manifest")?;
            if !m.is_object() {
                return Ok(Err(LoadError {
                    line: None,
                    message: "falta `export const manifest = {…}`".into(),
                }));
            }
            let has = |name: &str| -> rquickjs::Result<bool> {
                Ok(ns.get::<_, Value>(name)?.is_function())
            };
            let funcs = (has("resolve")?, has("expand")?);
            let json = ctx
                .json_stringify(m)?
                .map(|s| s.to_string())
                .transpose()?
                .unwrap_or_default();
            Ok(Ok((json, funcs)))
        })??;
        let (manifest_json, (has_resolve, has_expand)) = manifest_json;
        let manifest = Manifest::from_json(&manifest_json).map_err(|message| LoadError {
            line: None,
            message,
        })?;
        let missing = |message: &str| LoadError {
            line: None,
            message: message.into(),
        };
        if !manifest.patterns.is_empty() && !has_resolve {
            return Err(missing(
                "falta `export async function resolve(link, ctx)` (o manifesto tem patterns)",
            ));
        }
        if !manifest.list_patterns.is_empty() && !has_expand {
            return Err(missing(
                "falta `export async function expand(link, ctx)` (o manifesto tem listPatterns)",
            ));
        }
        Ok(Self {
            manifest,
            builtin: false,
            file: file.to_string(),
            source: source.into(),
            env,
        })
    }

    pub(crate) fn builtin(mut self) -> Self {
        self.builtin = true;
        self
    }
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Cópia barata (o código é compartilhado) para mandar a outra thread.
    fn clone_handle(&self) -> Self {
        Self {
            manifest: self.manifest.clone(),
            builtin: self.builtin,
            file: self.file.clone(),
            source: self.source.clone(),
            env: self.env.clone(),
        }
    }

    /// Chama uma função exportada e devolve o resultado em JSON.
    fn call_blocking(&self, func: &str, link: &Link) -> Result<(String, CallState), PluginError> {
        match self.call_optional(func, link)? {
            Some(out) => Ok(out),
            None => Err(self.broken(format!("{func} não devolveu nada"))),
        }
    }

    /// Como [`Self::call_blocking`], mas `None` quando a função não foi
    /// exportada ou devolveu `null`/`undefined`.
    fn call_optional(
        &self,
        func: &str,
        link: &Link,
    ) -> Result<Option<(String, CallState)>, PluginError> {
        self.call_with(link, func, false)
    }

    /// `for_account`: só roda com sessão do cofre (inclusive vencida pela
    /// data local) e devolve `None` sem ela.
    fn call_with(
        &self,
        link: &Link,
        func: &str,
        for_account: bool,
    ) -> Result<Option<(String, CallState)>, PluginError> {
        let link_json = serde_json::json!({
            "url": link.url,
            "name": link.name,
            "host": link.host,
            "size": link.size,
            "password": link.password,
            "hash": link.expected_hash,
        })
        .to_string();
        let id = self.manifest.id.clone();
        let broken = |message: String| PluginError::Broken {
            plugin: id.clone(),
            message,
        };
        let call = Rc::new(RefCell::new(None::<Call>));
        let mut session = self.env.http.session();
        let mut account = serde_json::Value::Null;
        if self.builtin {
            if let Ok(url) = url::Url::parse(&link.url) {
                let domain = url
                    .host_str()
                    .unwrap_or_default()
                    .trim_start_matches("www.");
                if url.scheme() == "https" && self.manifest.domains.iter().any(|d| d == domain) {
                    if let Some(v) = self.env.vault.lock().unwrap().as_ref() {
                        if let Some(a) = v.data.accounts.iter().find(|a| {
                            a.domain == domain
                                && (for_account || a.expires == 0 || a.expires > vz_core::db::now())
                        }) {
                            session.seed_cookie(domain, &a.cookie);
                            account = serde_json::json!({"domain":domain,"premium":a.premium});
                        }
                    }
                }
            }
        }
        if for_account && account.is_null() {
            return Ok(None);
        }
        let out = with_module_call(self, session, account, call.clone(), |ctx, ns| {
            let Some(f) = ns.get::<_, Option<Function>>(func)? else {
                return Ok(None);
            };
            let link_v = ctx.json_parse(link_json.clone())?;
            let api: Object = ctx.globals().get("__vzCtx")?;
            let v: Value = f.call((link_v, api))?;
            let v = match v.as_promise() {
                Some(p) => p.finish::<Value>()?,
                None => v,
            };
            ctx.json_stringify(v)?.map(|s| s.to_string()).transpose()
        });
        match out {
            Ok(Ok(Some(j))) if j != "null" => Ok(Some((j, call))),
            Ok(Ok(_)) => Ok(None),
            Ok(Err(e)) => Err(e.into_plugin_error(&self.manifest.id)),
            Err(e) => Err(broken(e.to_string())),
        }
    }

    fn broken(&self, message: String) -> PluginError {
        PluginError::Broken {
            plugin: self.manifest.id.clone(),
            message,
        }
    }

    /// Roda `expand` (bloqueia: use dentro de `spawn_blocking`).
    pub fn expand_blocking(&self, link: &Link) -> Result<Vec<Expanded>, PluginError> {
        let (json, _) = self.call_blocking("expand", link)?;
        let parsed: ExpandOut = serde_json::from_str(&json).map_err(|e| {
            self.broken(format!(
                "expand deve devolver uma lista de URLs ou de {{ url, name, size, package }} ({e})"
            ))
        })?;
        let (package, password, items) = match parsed {
            ExpandOut::List(items) => (None, None, items),
            ExpandOut::WithPackage {
                package,
                password,
                items,
            } => (package, password, items),
        };
        let clean = |p: Option<String>| p.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
        let password = clean(password);
        let mut out = Vec::new();
        for it in items {
            let e = match it {
                ExpandItem::Url(url) => Expanded {
                    url,
                    ..Expanded::default()
                },
                ExpandItem::Full {
                    url,
                    name,
                    size,
                    package,
                    password,
                    hash,
                    next,
                } => Expanded {
                    url,
                    name: name.filter(|n| !n.trim().is_empty()),
                    size,
                    package,
                    password: clean(password),
                    hash: hash.map(HashOut::into_checksum),
                    next,
                },
            };
            if !(e.url.starts_with("http://") || e.url.starts_with("https://")) {
                return Err(self.broken(format!("expand devolveu uma URL inválida: {:?}", e.url)));
            }
            out.push(Expanded {
                package: e
                    .package
                    .or_else(|| package.clone())
                    .filter(|p| !p.trim().is_empty()),
                password: e.password.or_else(|| password.clone()),
                ..e
            });
        }
        Ok(out)
    }

    /// Roda `resolve` (bloqueia: use dentro de `spawn_blocking`).
    pub fn resolve_blocking(&self, link: &Link) -> Result<Resolved, PluginError> {
        let (json, call) = self.call_blocking("resolve", link)?;
        let broken = |m: String| self.broken(m);
        let parsed: ResolveOut = serde_json::from_str(&json).map_err(|e| {
            broken(format!(
                "resolve deve devolver uma URL ou {{ url, headers, name, maxConnections, hash }} ({e})"
            ))
        })?;
        let mut r = match parsed {
            ResolveOut::Url(url) => Resolved {
                url,
                ..Resolved::default()
            },
            ResolveOut::Full(o) => Resolved {
                url: o.url,
                headers: o.headers.into_iter().collect(),
                name: o.name.filter(|n| !n.trim().is_empty()),
                max_connections: o.max_connections.filter(|n| *n > 0),
                hash: o.hash.map(HashOut::into_checksum),
                password: o
                    .password
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty()),
                decrypt: match o.decrypt.map(DecryptOut::into_cipher).transpose() {
                    Ok(c) => c,
                    Err(m) => {
                        return Err(PluginError::Broken {
                            plugin: self.manifest.id.clone(),
                            message: m,
                        })
                    }
                },
            },
        };
        if !(r.url.starts_with("http://") || r.url.starts_with("https://")) {
            return Err(broken(format!(
                "resolve devolveu uma URL inválida: {:?}",
                r.url
            )));
        }
        if r.max_connections.is_none() {
            r.max_connections = self.manifest.max_connections.free;
        }
        // O download continua a sessão do plugin: mesmos cookies e navegador.
        if let Some(c) = call.borrow().as_ref() {
            let has =
                |h: &[(String, String)], n: &str| h.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
            if c.used_http && !has(&r.headers, "user-agent") {
                r.headers.push(("User-Agent".into(), USER_AGENT.into()));
            }
            if !has(&r.headers, "cookie") {
                if let Some(ck) = c.session.cookie_header(&r.url) {
                    r.headers.push(("Cookie".into(), ck));
                }
            }
        }
        Ok(r)
    }
}

impl JsPlugin {
    /// Roda `account` (bloqueia): a situação da conta salva para `domain`,
    /// consultada no próprio site com a sessão do cofre.
    pub fn account_blocking(&self, domain: &str) -> Result<Option<AccountStatus>, PluginError> {
        let link = Link {
            id: vz_core::model::LinkId(0),
            package: vz_core::model::PackageId(0),
            url: format!("https://{domain}/"),
            host: domain.to_string(),
            name: String::new(),
            size: None,
            done: 0,
            state: vz_core::model::LinkState::Queued,
            priority: Default::default(),
            position: 0,
            added_at: 0,
            expected_hash: None,
            speed_limit: None,
            password: None,
        };
        // Sem sessão no cofre o plugin não tem o que consultar. Contas
        // vencidas pela data local também são consultadas: o site decide.
        let Some((json, _)) = self.call_with(&link, "account", true)? else {
            return Ok(None);
        };
        let o: AccountOut = serde_json::from_str(&json).map_err(|e| {
            self.broken(format!(
                "account deve devolver {{ valid, premium, expires, trafficLeft, message }} ({e})"
            ))
        })?;
        Ok(Some(AccountStatus {
            valid: o.valid.unwrap_or(true),
            premium: o.premium,
            expires: o.expires.filter(|e| *e > 0.0).map(|e| e as i64),
            traffic_left: o.traffic_left.filter(|t| *t >= 0.0).map(|t| t as u64),
            message: o
                .message
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty()),
        }))
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountOut {
    valid: Option<bool>,
    premium: Option<bool>,
    /// Segundos Unix.
    expires: Option<f64>,
    /// Bytes.
    traffic_left: Option<f64>,
    message: Option<String>,
}

#[async_trait]
impl HostPlugin for JsPlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    async fn resolve(&self, link: &Link) -> Result<Resolved, PluginError> {
        let me = self.clone_handle();
        let link = link.clone();
        tokio::task::spawn_blocking(move || me.resolve_blocking(&link))
            .await
            .unwrap_or_else(|e| Err(self.broken(format!("falha interna: {e}"))))
    }

    async fn expand(&self, link: &Link) -> Result<Vec<Expanded>, PluginError> {
        let me = self.clone_handle();
        let link = link.clone();
        tokio::task::spawn_blocking(move || me.expand_blocking(&link))
            .await
            .unwrap_or_else(|e| Err(self.broken(format!("falha interna: {e}"))))
    }

    async fn account(&self, domain: &str) -> Result<Option<AccountStatus>, PluginError> {
        let me = self.clone_handle();
        let domain = domain.to_string();
        tokio::task::spawn_blocking(move || me.account_blocking(&domain))
            .await
            .unwrap_or_else(|e| Err(self.broken(format!("falha interna: {e}"))))
    }
}

/// Erro de dentro do JS, já com a linha.
#[derive(Debug)]
struct JsFail {
    captcha: bool,
    /// `Error` comum (o plugin avisou de um problema) ou bug (TypeError…).
    intentional: bool,
    /// `ctx.needPassword(…)`.
    password: bool,
    /// `ctx.retryLater(segundos, …)`.
    retry: Option<u64>,
    /// `ctx.useYtdlp(…)`.
    ytdlp: bool,
    load: LoadError,
}

impl JsFail {
    fn into_plugin_error(self, id: &str) -> PluginError {
        if self.captcha {
            PluginError::Captcha
        } else if self.password {
            PluginError::NeedsPassword(self.load.message)
        } else if self.ytdlp {
            PluginError::UseYtdlp(self.load.message)
        } else if let Some(seconds) = self.retry {
            PluginError::RetryLater {
                seconds,
                message: self.load.message,
            }
        } else if self.intentional {
            PluginError::Failed(self.load.message)
        } else {
            PluginError::Broken {
                plugin: id.to_string(),
                message: self.load.to_string(),
            }
        }
    }
}

impl From<JsFail> for LoadError {
    fn from(f: JsFail) -> Self {
        f.load
    }
}

fn new_runtime(env: &Env, deadline: Arc<Mutex<Instant>>) -> rquickjs::Result<(Runtime, Context)> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(env.limits.memory);
    rt.set_max_stack_size(512 * 1024);
    rt.set_interrupt_handler(Some(Box::new(move || {
        Instant::now() > *deadline.lock().unwrap()
    })));
    let ctx = Context::full(&rt)?;
    Ok((rt, ctx))
}

/// Carrega o módulo e entrega o namespace (sem `ctx` com rede: só validação).
fn with_module<T>(
    file: &str,
    source: &str,
    env: &Env,
    f: impl for<'js> FnOnce(&Ctx<'js>, Object<'js>) -> rquickjs::Result<T>,
) -> Result<T, LoadError> {
    let deadline = Arc::new(Mutex::new(Instant::now() + Duration::from_secs(5)));
    let (_rt, context) = new_runtime(env, deadline).map_err(|e| LoadError {
        line: None,
        message: format!("não foi possível iniciar o JavaScript: {e}"),
    })?;
    context.with(|ctx| {
        let r = eval_module(&ctx, file, source).and_then(|ns| f(&ctx, ns));
        r.catch(&ctx).map_err(|e| describe(e, file).load)
    })
}

fn eval_module<'js>(ctx: &Ctx<'js>, file: &str, source: &str) -> rquickjs::Result<Object<'js>> {
    let (module, promise) = Module::declare(ctx.clone(), file, source)?.eval()?;
    promise.finish::<()>()?;
    module.namespace()
}

/// Uma chamada completa: runtime novo, funções do host, `ctx`, módulo.
#[allow(clippy::type_complexity)]
fn with_module_call<T>(
    plugin: &JsPlugin,
    session: Box<dyn Session>,
    account: serde_json::Value,
    call: Rc<RefCell<Option<Call>>>,
    f: impl for<'js> FnOnce(&Ctx<'js>, Object<'js>) -> rquickjs::Result<T>,
) -> Result<Result<T, JsFail>, String> {
    let (file, source, env, plugin_id) = (
        &plugin.file,
        &plugin.source,
        &plugin.env,
        &plugin.manifest.id,
    );
    let deadline = Arc::new(Mutex::new(Instant::now() + env.limits.time));
    let (_rt, context) = new_runtime(env, deadline.clone())
        .map_err(|e| format!("não foi possível iniciar o JavaScript: {e}"))?;
    *call.borrow_mut() = Some(Call {
        session,
        used_http: false,
        deadline,
    });
    let limit_s = env.limits.time.as_secs();
    Ok(context.with(|ctx| {
        let r = install_host(&ctx, env, plugin_id, call.clone())
            .and_then(|_| {
                ctx.globals()
                    .set("__vzAccount", ctx.json_parse(account.to_string())?)
            })
            .and_then(|_| ctx.eval::<(), _>(PRELUDE))
            .and_then(|_| eval_module(&ctx, file, source))
            .and_then(|ns| f(&ctx, ns));
        r.catch(&ctx).map_err(|e| {
            let mut fail = describe(e, file);
            let m = fail.load.message.to_ascii_lowercase();
            if m.contains("interrupted") {
                fail.intentional = false;
                fail.load.message = format!("demorou demais (limite de {limit_s} s)");
            } else if m.contains("out of memory") {
                fail.intentional = false;
                fail.load.message = "usou memória demais".into();
            }
            fail
        })
    }))
}

fn describe(e: CaughtError<'_>, file: &str) -> JsFail {
    match e {
        CaughtError::Exception(ex) => {
            let name: String = ex.get("name").unwrap_or_else(|_| "Error".into());
            let message = ex.message().unwrap_or_default();
            let line = ex.stack().and_then(|s| line_in(&s, file));
            let password = name == "VzPassword";
            let retry = if name == "VzRetry" {
                Some(
                    ex.get::<_, f64>("vzSeconds")
                        .unwrap_or(60.0)
                        .clamp(1.0, 86_400.0) as u64,
                )
            } else {
                None
            };
            let ytdlp = name == "VzYtdlp";
            let intentional = name == "Error" || password || ytdlp || retry.is_some();
            JsFail {
                captcha: name == "VzCaptcha",
                intentional,
                password,
                retry,
                ytdlp,
                load: LoadError {
                    line: if intentional { None } else { line },
                    message: if intentional || message.is_empty() {
                        if message.is_empty() {
                            name
                        } else {
                            message
                        }
                    } else {
                        format!("{name}: {message}")
                    },
                },
            }
        }
        CaughtError::Value(v) => JsFail {
            intentional: true,
            password: false,
            captcha: false,
            retry: None,
            ytdlp: false,
            load: LoadError {
                line: None,
                message: v
                    .as_string()
                    .and_then(|s| s.to_string().ok())
                    .unwrap_or_else(|| "o plugin lançou um valor que não é Error".into()),
            },
        },
        CaughtError::Error(e) => JsFail {
            intentional: false,
            password: false,
            captcha: false,
            retry: None,
            ytdlp: false,
            load: LoadError {
                line: None,
                message: e.to_string(),
            },
        },
    }
}

/// Primeira linha do arquivo do plugin citada na pilha (`at f (x.js:12:5)`).
fn line_in(stack: &str, file: &str) -> Option<u32> {
    let pat = format!("{file}:");
    stack.find(&pat).and_then(|i| {
        stack[i + pat.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .ok()
    })
}

fn throw(ctx: &Ctx<'_>, msg: &str) -> rquickjs::Error {
    Exception::throw_message(ctx, msg)
}

/// Funções que o `PRELUDE` usa para montar o `ctx`.
fn install_host<'js>(
    ctx: &Ctx<'js>,
    env: &Arc<Env>,
    plugin_id: &str,
    call: Rc<RefCell<Option<Call>>>,
) -> rquickjs::Result<()> {
    let vz = Object::new(ctx.clone())?;

    {
        let call = call.clone();
        vz.set(
            "http",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, req: String| -> rquickjs::Result<String> {
                    let r: HttpIn =
                        serde_json::from_str(&req).map_err(|e| throw(&ctx, &e.to_string()))?;
                    let mut guard = call.borrow_mut();
                    let c = guard.as_mut().expect("sessão da chamada");
                    c.used_http = true;
                    let resp = c
                        .session
                        .send(Request {
                            method: r.method,
                            url: r.url,
                            headers: r.headers,
                            body: r.body.map(String::into_bytes),
                            follow_redirects: r.follow,
                        })
                        .map_err(|e| throw(&ctx, &e))?;
                    let mut headers = serde_json::Map::new();
                    for (k, v) in resp.headers {
                        match headers.get_mut(&k) {
                            Some(serde_json::Value::String(prev)) => {
                                prev.push_str(", ");
                                prev.push_str(&v);
                            }
                            _ => {
                                headers.insert(k, v.into());
                            }
                        }
                    }
                    Ok(serde_json::json!({
                        "status": resp.status,
                        "url": resp.url,
                        "headers": headers,
                        "text": resp.body,
                    })
                    .to_string())
                },
            )?,
        )?;
    }

    vz.set(
        "select",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, html: String, sel: String| -> rquickjs::Result<String> {
                let selector = scraper::Selector::parse(&sel)
                    .map_err(|e| throw(&ctx, &format!("seletor CSS inválido {sel:?}: {e}")))?;
                let doc = scraper::Html::parse_document(&html);
                let out: Vec<serde_json::Value> = doc
                    .select(&selector)
                    .take(5000)
                    .map(|el| {
                        let attrs: serde_json::Map<String, serde_json::Value> = el
                            .value()
                            .attrs()
                            .map(|(k, v)| (k.to_ascii_lowercase(), v.into()))
                            .collect();
                        serde_json::json!({
                            "tag": el.value().name(),
                            "text": el.text().collect::<String>().trim(),
                            "html": el.html(),
                            "attrs": attrs,
                        })
                    })
                    .collect();
                Ok(serde_json::Value::Array(out).to_string())
            },
        )?,
    )?;

    vz.set(
        "urlJoin",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, base: String, rel: String| -> rquickjs::Result<String> {
                url::Url::parse(&base)
                    .and_then(|b| b.join(&rel))
                    .map(|u| u.to_string())
                    .map_err(|_| {
                        throw(&ctx, &format!("não foi possível juntar {base:?} e {rel:?}"))
                    })
            },
        )?,
    )?;
    vz.set(
        "urlQuery",
        Function::new(ctx.clone(), |u: String| -> String {
            let map: serde_json::Map<String, serde_json::Value> = url::Url::parse(&u)
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned().into()))
                        .collect()
                })
                .unwrap_or_default();
            serde_json::Value::Object(map).to_string()
        })?,
    )?;
    vz.set(
        "urlHost",
        Function::new(ctx.clone(), |u: String| -> String {
            vz_core::model::host_of(&u)
        })?,
    )?;
    vz.set(
        "b64decode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, s: String| -> rquickjs::Result<String> {
                let t = s.trim();
                base64::engine::general_purpose::STANDARD
                    .decode(t)
                    .or_else(|_| {
                        base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .decode(t.trim_end_matches('='))
                    })
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .map_err(|_| throw(&ctx, "base64 inválido"))
            },
        )?,
    )?;
    vz.set(
        "b64encode",
        Function::new(ctx.clone(), |s: String| -> String {
            base64::engine::general_purpose::STANDARD.encode(s)
        })?,
    )?;
    vz.set("userAgent", crate::http::USER_AGENT)?;
    vz.set(
        "atob",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, s: String| -> rquickjs::Result<String> {
                let t: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                base64::engine::general_purpose::STANDARD
                    .decode(&t)
                    .or_else(|_| {
                        base64::engine::general_purpose::STANDARD_NO_PAD
                            .decode(t.trim_end_matches('='))
                    })
                    .map(|b| b.into_iter().map(char::from).collect())
                    .map_err(|_| throw(&ctx, "atob: base64 inválido"))
            },
        )?,
    )?;
    vz.set(
        "btoa",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, s: String| -> rquickjs::Result<String> {
                let bytes = s
                    .chars()
                    .map(|c| u8::try_from(u32::from(c)))
                    .collect::<Result<Vec<u8>, _>>()
                    .map_err(|_| throw(&ctx, "btoa: caractere fora de Latin-1"))?;
                Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
            },
        )?,
    )?;
    vz.set(
        "aes",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>,
             mode: String,
             decrypt: bool,
             key: String,
             data: String,
             iv: String|
             -> rquickjs::Result<String> {
                let bytes = |s: &str, what: &str| {
                    s.chars()
                        .map(|c| u8::try_from(u32::from(c)))
                        .collect::<Result<Vec<u8>, _>>()
                        .map_err(|_| throw(&ctx, &format!("crypto: {what} fora de Latin-1")))
                };
                let key = bytes(&key, "chave")?;
                let data = bytes(&data, "dados")?;
                let iv = bytes(&iv, "iv")?;
                crate::crypto::aes(&mode, decrypt, &key, &data, &iv)
                    .map(|b| b.into_iter().map(char::from).collect())
                    .map_err(|m| throw(&ctx, &format!("crypto: {m}")))
            },
        )?,
    )?;
    vz.set(
        "hash",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, algo: String, s: String| -> rquickjs::Result<String> {
                use sha2::Digest;
                let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
                Ok(match algo.as_str() {
                    "sha256" => hex(&sha2::Sha256::digest(s.as_bytes())),
                    "sha1" => hex(&sha1::Sha1::digest(s.as_bytes())),
                    "md5" => hex(&md5::Md5::digest(s.as_bytes())),
                    _ => return Err(throw(&ctx, "hash: algoritmo desconhecido")),
                })
            },
        )?,
    )?;

    {
        let (storage, id) = (env.storage.clone(), plugin_id.to_string());
        vz.set(
            "storageGet",
            Function::new(ctx.clone(), move |key: String| -> String {
                storage
                    .get(&id, &key)
                    .unwrap_or(serde_json::Value::Null)
                    .to_string()
            })?,
        )?;
    }
    {
        let (storage, id) = (env.storage.clone(), plugin_id.to_string());
        vz.set(
            "storageSet",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, key: String, json: String| -> rquickjs::Result<()> {
                    let v: serde_json::Value =
                        serde_json::from_str(&json).unwrap_or(serde_json::Value::Null);
                    let v = (!v.is_null()).then_some(v);
                    storage.set(&id, &key, v).map_err(|e| throw(&ctx, &e))
                },
            )?,
        )?;
    }
    {
        let (log, id) = (env.log.clone(), plugin_id.to_string());
        vz.set(
            "log",
            Function::new(ctx.clone(), move |msg: String| {
                let msg: String = msg.chars().take(2000).collect();
                log(&id, &msg);
            })?,
        )?;
    }
    {
        let max = env.limits.max_wait;
        vz.set(
            "wait",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, secs: f64| -> rquickjs::Result<()> {
                    if !secs.is_finite() || secs < 0.0 {
                        return Err(throw(&ctx, "ctx.wait: segundos inválidos"));
                    }
                    let d = Duration::from_secs_f64(secs);
                    if d > max {
                        return Err(throw(
                            &ctx,
                            &format!(
                                "ctx.wait: espera de {secs:.0} s passa do limite de {} s",
                                max.as_secs()
                            ),
                        ));
                    }
                    // A espera não conta no limite de tempo da chamada.
                    if let Some(c) = call.borrow().as_ref() {
                        *c.deadline.lock().unwrap() += d;
                    }
                    std::thread::sleep(d);
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let solver = env.captcha.clone();
        vz.set(
            "captcha",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, req: String| -> rquickjs::Result<String> {
                    let challenge: Challenge = serde_json::from_str(&req)
                        .map_err(|e| throw(&ctx, &format!("desafio de captcha inválido: {e}")))?;
                    let solver = solver
                        .as_ref()
                        .ok_or_else(|| throw(&ctx, "nenhum resolvedor de captcha configurado"))?;
                    solver.solve(&challenge).map_err(|e| throw(&ctx, &e))
                },
            )?,
        )?;
    }

    ctx.globals().set("__vz", vz)
}

#[cfg(test)]
pub(crate) mod tests;
