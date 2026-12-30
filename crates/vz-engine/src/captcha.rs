//! Resolução automática de captchas: OCR local e serviços externos opcionais
//! (2Captcha, Anti-Captcha e CapSolver), sempre com a chave do próprio usuário.
//!
//! O desafio chega pelo plugin (`ctx.captcha.request(desafio)`). Se nada
//! resolver, o plugin continua no fluxo manual (WebView2). As chaves ficam no
//! cofre criptografado (`vault.bin`).

use crate::ocr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use vz_core::config::CaptchaProvider;
use vz_plugins::captcha::{CaptchaSolve, Challenge};

/// Endereços dos serviços (trocáveis em testes).
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub two_captcha: String,
    pub anti_captcha: String,
    pub capsolver: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            two_captcha: "https://2captcha.com".into(),
            anti_captcha: "https://api.anti-captcha.com".into(),
            capsolver: "https://api.capsolver.com".into(),
        }
    }
}

/// Resolvedor ligado ao cofre e à configuração viva do motor.
/// Quanto o navegador interno espera o captcha se resolver sozinho.
const BROWSER_TIMEOUT: Duration = Duration::from_secs(60);

/// Resolvedor de captcha de site num navegador (fornecido pela interface).
/// Recebe a página, o padrão do link final (se o plugin quer o fluxo do
/// próprio site) e o prazo; devolve o token ou o link.
pub type BrowserSolver =
    Arc<dyn Fn(&str, Option<&str>, Duration) -> Result<String, String> + Send + Sync>;

pub struct EngineCaptcha {
    inner: Weak<crate::Inner>,
    rt: tokio::runtime::Handle,
    ocr_dir: PathBuf,
    poll: Duration,
    timeout: Duration,
    endpoints: Endpoints,
}

impl EngineCaptcha {
    pub(crate) fn new(
        inner: &Arc<crate::Inner>,
        data_dir: &Path,
        rt: tokio::runtime::Handle,
    ) -> Self {
        let ocr_dir = std::env::var_os("RIVERHAUL_OCR_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("ocr"));
        Self {
            inner: Arc::downgrade(inner),
            rt,
            ocr_dir,
            poll: Duration::from_secs(5),
            timeout: Duration::from_secs(180),
            endpoints: Endpoints::default(),
        }
    }

    fn solve_ocr(&self, challenge: &Challenge) -> Result<String, String> {
        let Challenge::Image {
            numeric, uppercase, ..
        } = challenge
        else {
            return Err("OCR local só resolve captcha de imagem".into());
        };
        let b64 = challenge
            .image_base64()
            .ok_or_else(|| "imagem do captcha ausente".to_string())?;
        let bytes =
            decode_image(&b64).ok_or_else(|| "imagem do captcha em Base64 inválido".to_string())?;
        let model_dir = &self.ocr_dir;
        let has_models = model_dir.join("text-detection.onnx").is_file()
            && model_dir.join("text-recognition.onnx").is_file();
        if !has_models {
            self.rt
                .block_on(ocr::ensure_models(model_dir))
                .map_err(|e| e.to_string())?;
        }
        let raw = ocr::recognize(&bytes, model_dir).map_err(|e| e.to_string())?;
        let token = ocr::clean_token(&raw, numeric.unwrap_or(false), uppercase.unwrap_or(false));
        if token.is_empty() {
            return Err("o OCR não reconheceu um código utilizável".into());
        }
        Ok(token)
    }
}

impl CaptchaSolve for EngineCaptcha {
    fn solve(&self, challenge: &Challenge) -> Result<String, String> {
        let Some(inner) = self.inner.upgrade() else {
            return Err("o motor encerrou".into());
        };
        let cfg = inner.cfg.read().unwrap().clone();
        let mut errors: Vec<String> = Vec::new();

        if cfg.captcha_ocr && matches!(challenge, Challenge::Image { .. }) {
            match self.solve_ocr(challenge) {
                Ok(token) => return Ok(token),
                Err(e) => errors.push(format!("OCR local: {e}")),
            }
        }

        // Captcha de site: navegador interno fora da tela, sem chave nem custo.
        if cfg.captcha_browser {
            if let Some(page) = challenge.page_url() {
                let solver = inner.browser_captcha.read().unwrap().clone();
                if let Some(solver) = solver {
                    match solver(page, challenge.link_pattern(), BROWSER_TIMEOUT) {
                        Ok(token) => return Ok(token),
                        Err(e) => errors.push(format!("navegador interno: {e}")),
                    }
                }
            }
        }

        let provider = cfg.captcha_provider;
        let Some(id) = provider.id() else {
            return Err(if errors.is_empty() {
                "nenhum resolvedor de captcha configurado".into()
            } else {
                errors.join("; ")
            });
        };
        let key = {
            let guard = inner.vault.lock().unwrap();
            guard
                .as_ref()
                .and_then(|v| v.data.captcha_keys.get(id))
                .map(|k| k.to_string())
        };
        if challenge.site_key().is_some_and(|k| k.trim().is_empty()) {
            errors.push(format!(
                "{}: o plugin não informou a chave do site",
                provider.label()
            ));
            return Err(errors.join("; "));
        }
        let Some(key) = key.filter(|k| !k.trim().is_empty()) else {
            errors.push(format!(
                "{}: chave não cadastrada no cofre",
                provider.label()
            ));
            return Err(errors.join("; "));
        };
        match self.rt.block_on(solve_provider_with(
            provider,
            &key,
            challenge,
            &self.endpoints,
            self.poll,
            self.timeout,
        )) {
            Ok(token) => Ok(token),
            Err(e) => {
                errors.push(format!("{}: {e}", provider.label()));
                Err(errors.join("; "))
            }
        }
    }
}

fn decode_image(b64: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .or_else(|_| {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(b64.trim_end_matches('='))
        })
        .or_else(|_| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(b64.trim_end_matches('='))
        })
        .ok()
}

async fn solve_provider_with(
    provider: CaptchaProvider,
    key: &str,
    challenge: &Challenge,
    ep: &Endpoints,
    poll: Duration,
    timeout: Duration,
) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("chave vazia".into());
    }
    match provider {
        CaptchaProvider::TwoCaptcha => {
            solve_two_captcha(key, challenge, &ep.two_captcha, poll, timeout).await
        }
        CaptchaProvider::AntiCaptcha => {
            solve_task_api(
                "Anti-Captcha",
                key,
                challenge,
                &ep.anti_captcha,
                poll,
                timeout,
            )
            .await
        }
        CaptchaProvider::Capsolver => {
            solve_task_api("CapSolver", key, challenge, &ep.capsolver, poll, timeout).await
        }
        CaptchaProvider::None => Err("nenhum fornecedor escolhido".into()),
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(45))
        .user_agent(crate::vz_plugins::http::USER_AGENT)
        .build()
        .map_err(|e| e.to_string())
}

fn scalar(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

async fn solve_two_captcha(
    key: &str,
    challenge: &Challenge,
    base: &str,
    poll: Duration,
    timeout: Duration,
) -> Result<String, String> {
    let base = base.trim_end_matches('/');
    let http = client()?;
    let mut form: Vec<(&str, String)> = vec![("key", key.to_string()), ("json", "1".into())];
    match challenge {
        Challenge::Image { .. } => {
            form.push(("method", "base64".into()));
            form.push((
                "body",
                challenge
                    .image_base64()
                    .ok_or_else(|| "imagem do captcha ausente".to_string())?,
            ));
        }
        Challenge::RecaptchaV2 {
            site_key, page_url, ..
        } => {
            form.push(("method", "userrecaptcha".into()));
            form.push(("googlekey", site_key.clone()));
            form.push(("pageurl", page_url.clone()));
        }
        Challenge::Hcaptcha {
            site_key, page_url, ..
        } => {
            form.push(("method", "hcaptcha".into()));
            form.push(("sitekey", site_key.clone()));
            form.push(("pageurl", page_url.clone()));
        }
        Challenge::Turnstile {
            site_key, page_url, ..
        } => {
            form.push(("method", "turnstile".into()));
            form.push(("sitekey", site_key.clone()));
            form.push(("pageurl", page_url.clone()));
        }
    }
    let resp = http
        .post(format!("{base}/in.php"))
        .form(&form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "HTTP {status}: {}",
            body.trim().chars().take(200).collect::<String>()
        ));
    }
    let v: serde_json::Value = serde_json::from_str(body.trim()).map_err(|_| {
        format!(
            "resposta inesperada: {}",
            body.trim().chars().take(120).collect::<String>()
        )
    })?;
    if v.get("status").and_then(|x| x.as_i64()) != Some(1) {
        return Err(format!(
            "recusado: {}",
            v.get("request")
                .map(scalar)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| body.trim().chars().take(120).collect())
        ));
    }
    let id = v
        .get("request")
        .map(scalar)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "resposta sem id de tarefa".to_string())?;
    let start = Instant::now();
    loop {
        let resp = http
            .get(format!("{base}/res.php"))
            .query(&[
                ("key", key),
                ("action", "get"),
                ("id", id.as_str()),
                ("json", "1"),
            ])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "HTTP {status}: {}",
                body.trim().chars().take(200).collect::<String>()
            ));
        }
        let v: serde_json::Value = serde_json::from_str(body.trim()).map_err(|_| {
            format!(
                "resposta inesperada: {}",
                body.trim().chars().take(120).collect::<String>()
            )
        })?;
        if v.get("status").and_then(|x| x.as_i64()) == Some(1) {
            let token = v.get("request").map(scalar).unwrap_or_default();
            if token.is_empty() {
                return Err("resposta sem solução".into());
            }
            return Ok(token);
        }
        let msg = v.get("request").map(scalar).unwrap_or_default();
        if msg == "CAPCHA_NOT_READY" {
            if start.elapsed() >= timeout {
                return Err("tempo esgotado aguardando a solução".into());
            }
            tokio::time::sleep(poll).await;
            continue;
        }
        return Err(format!(
            "recusado: {}",
            if msg.is_empty() {
                body.trim().chars().take(120).collect()
            } else {
                msg
            }
        ));
    }
}

fn task_body(provider: &str, challenge: &Challenge) -> Result<serde_json::Value, String> {
    let mut task = serde_json::Map::new();
    match challenge {
        Challenge::Image {
            case_sensitive,
            numeric,
            min_length,
            max_length,
            ..
        } => {
            task.insert("type".into(), "ImageToTextTask".into());
            task.insert(
                "body".into(),
                challenge
                    .image_base64()
                    .ok_or_else(|| "imagem do captcha ausente".to_string())?
                    .into(),
            );
            if provider == "Anti-Captcha" {
                if let Some(c) = case_sensitive {
                    task.insert("case".into(), (*c).into());
                }
                if let Some(n) = numeric {
                    task.insert("numeric".into(), (*n).into());
                }
                if let Some(n) = min_length {
                    task.insert("minLength".into(), (*n).into());
                }
                if let Some(n) = max_length {
                    task.insert("maxLength".into(), (*n).into());
                }
            }
        }
        Challenge::RecaptchaV2 {
            site_key, page_url, ..
        } => {
            let kind = if provider == "Anti-Captcha" {
                "RecaptchaV2TaskProxyless"
            } else {
                "ReCaptchaV2TaskProxyLess"
            };
            task.insert("type".into(), kind.into());
            task.insert("websiteURL".into(), page_url.clone().into());
            task.insert("websiteKey".into(), site_key.clone().into());
        }
        Challenge::Hcaptcha {
            site_key, page_url, ..
        } => {
            let kind = if provider == "Anti-Captcha" {
                "HCaptchaTaskProxyless"
            } else {
                "HCaptchaTaskProxyLess"
            };
            task.insert("type".into(), kind.into());
            task.insert("websiteURL".into(), page_url.clone().into());
            task.insert("websiteKey".into(), site_key.clone().into());
        }
        Challenge::Turnstile {
            site_key, page_url, ..
        } => {
            let kind = if provider == "Anti-Captcha" {
                "TurnstileTaskProxyless"
            } else {
                "AntiTurnstileTaskProxyLess"
            };
            task.insert("type".into(), kind.into());
            task.insert("websiteURL".into(), page_url.clone().into());
            task.insert("websiteKey".into(), site_key.clone().into());
        }
    }
    Ok(serde_json::Value::Object(task))
}

async fn solve_task_api(
    provider: &str,
    key: &str,
    challenge: &Challenge,
    base: &str,
    poll: Duration,
    timeout: Duration,
) -> Result<String, String> {
    let base = base.trim_end_matches('/');
    let http = client()?;
    let body = task_body(provider, challenge)?;
    let create = serde_json::json!({
        "clientKey": key,
        "task": body,
    });
    let resp = http
        .post(format!("{base}/createTask"))
        .json(&create)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "HTTP {status}: {}",
            text.trim().chars().take(200).collect::<String>()
        ));
    }
    let v: serde_json::Value = serde_json::from_str(text.trim()).map_err(|_| {
        format!(
            "resposta inesperada: {}",
            text.trim().chars().take(120).collect::<String>()
        )
    })?;
    if v.get("errorId").and_then(|x| x.as_i64()).unwrap_or(1) != 0 {
        return Err(api_error(&v));
    }
    let task_id = v
        .get("taskId")
        .cloned()
        .filter(|x| {
            let s = scalar(x);
            !x.is_null() && s != "0" && !s.is_empty()
        })
        .ok_or_else(|| "resposta sem taskId".to_string())?;
    let start = Instant::now();
    loop {
        let poll_body = serde_json::json!({"clientKey": key, "taskId": task_id});
        let resp = http
            .post(format!("{base}/getTaskResult"))
            .json(&poll_body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "HTTP {status}: {}",
                text.trim().chars().take(200).collect::<String>()
            ));
        }
        let v: serde_json::Value = serde_json::from_str(text.trim()).map_err(|_| {
            format!(
                "resposta inesperada: {}",
                text.trim().chars().take(120).collect::<String>()
            )
        })?;
        if v.get("errorId").and_then(|x| x.as_i64()).unwrap_or(1) != 0 {
            return Err(api_error(&v));
        }
        match v.get("status").and_then(|x| x.as_str()).unwrap_or("") {
            "processing" => {
                if start.elapsed() >= timeout {
                    return Err("tempo esgotado aguardando a solução".into());
                }
                tokio::time::sleep(poll).await;
            }
            "ready" => {
                let solution = v
                    .get("solution")
                    .and_then(|s| s.as_object())
                    .ok_or_else(|| "resposta sem solution".to_string())?;
                for field in ["text", "gRecaptchaResponse", "token", "resp"] {
                    if let Some(s) = solution.get(field).and_then(|x| x.as_str()) {
                        if !s.trim().is_empty() {
                            return Ok(s.trim().to_string());
                        }
                    }
                }
                return Err("solução vazia".into());
            }
            other => {
                return Err(if other.is_empty() {
                    "resposta sem status".into()
                } else {
                    format!("status inesperado: {other}")
                })
            }
        }
    }
}

fn api_error(v: &serde_json::Value) -> String {
    let code = v.get("errorCode").map(scalar).unwrap_or_default();
    let desc = v
        .get("errorDescription")
        .and_then(|x| x.as_str())
        .unwrap_or("erro desconhecido");
    if code.is_empty() {
        desc.to_string()
    } else {
        format!("{desc} ({code})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Query, http::StatusCode, routing::get, routing::post, Json, Router};
    use base64::Engine as _;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn image_challenge() -> Challenge {
        Challenge::Image {
            image: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(b"fake-png")
            ),
            case_sensitive: Some(true),
            numeric: None,
            uppercase: None,
            min_length: Some(4),
            max_length: Some(6),
        }
    }

    #[tokio::test]
    async fn two_captcha_image_polls_until_ready() {
        let calls = Arc::new(AtomicUsize::new(0));
        let state = calls.clone();
        let res_state = calls.clone();
        let app = Router::new()
            .route(
                "/in.php",
                post(move |body: String| {
                    let state = state.clone();
                    async move {
                        let q: HashMap<String, String> =
                            url::form_urlencoded::parse(body.as_bytes())
                                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                                .collect();
                        assert_eq!(q.get("key").map(String::as_str), Some("segredo"));
                        assert_eq!(q.get("method").map(String::as_str), Some("base64"));
                        assert_eq!(q.get("json").map(String::as_str), Some("1"));
                        assert!(q.get("body").is_some_and(|b| !b.is_empty()));
                        state.store(0, Ordering::SeqCst);
                        Json(serde_json::json!({"status": 1, "request": "42"}))
                    }
                }),
            )
            .route(
                "/res.php",
                get(move |Query(q): Query<HashMap<String, String>>| {
                    let state = res_state.clone();
                    async move {
                        assert_eq!(q.get("action").map(String::as_str), Some("get"));
                        assert_eq!(q.get("id").map(String::as_str), Some("42"));
                        if state.fetch_add(1, Ordering::SeqCst) == 0 {
                            Json(serde_json::json!({"status": 0, "request": "CAPCHA_NOT_READY"}))
                        } else {
                            Json(serde_json::json!({"status": 1, "request": "AB12"}))
                        }
                    }
                }),
            );
        let base = serve(app).await;
        let ep = Endpoints {
            two_captcha: base,
            ..Endpoints::default()
        };
        let token = solve_provider_with(
            CaptchaProvider::TwoCaptcha,
            "segredo",
            &image_challenge(),
            &ep,
            Duration::from_millis(5),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(token, "AB12");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn two_captcha_reports_rejection() {
        let app = Router::new().route(
            "/in.php",
            post(|| async {
                Json(serde_json::json!({"status": 0, "request": "ERROR_WRONG_USER_KEY"}))
            }),
        );
        let base = serve(app).await;
        let ep = Endpoints {
            two_captcha: base,
            ..Endpoints::default()
        };
        let err = solve_provider_with(
            CaptchaProvider::TwoCaptcha,
            "ruim",
            &image_challenge(),
            &ep,
            Duration::from_millis(5),
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert!(err.contains("ERROR_WRONG_USER_KEY"), "{err}");
    }

    #[tokio::test]
    async fn anti_captcha_token_task() {
        let app = Router::new()
            .route(
                "/createTask",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert!(body["clientKey"] == "chave" || body["clientKey"] == "outra");
                    assert_eq!(body["task"]["type"], "RecaptchaV2TaskProxyless");
                    assert_eq!(body["task"]["websiteURL"], "https://site.test/p");
                    assert_eq!(body["task"]["websiteKey"], "site-key");
                    Json(serde_json::json!({"errorId": 0, "taskId": 77}))
                }),
            )
            .route(
                "/getTaskResult",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["taskId"], 77);
                    if body["clientKey"] != "chave" {
                        return Json(serde_json::json!({"errorId": 1, "errorCode": "ERROR_KEY_DOES_NOT_EXIST"}));
                    }
                    Json(serde_json::json!({
                        "errorId": 0,
                        "status": "ready",
                        "solution": {"gRecaptchaResponse": "token-123"}
                    }))
                }),
            );
        let base = serve(app).await;
        let ep = Endpoints {
            anti_captcha: base,
            ..Endpoints::default()
        };
        let challenge = Challenge::RecaptchaV2 {
            site_key: "site-key".into(),
            page_url: "https://site.test/p".into(),
            link: None,
        };
        let token = solve_provider_with(
            CaptchaProvider::AntiCaptcha,
            "chave",
            &challenge,
            &ep,
            Duration::from_millis(5),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(token, "token-123");
        let err = solve_provider_with(
            CaptchaProvider::AntiCaptcha,
            "outra",
            &challenge,
            &ep,
            Duration::from_millis(5),
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert!(err.contains("ERROR_KEY_DOES_NOT_EXIST"), "{err}");
    }

    #[tokio::test]
    async fn capsolver_turnstile_task() {
        let app = Router::new()
            .route(
                "/createTask",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["task"]["type"], "AntiTurnstileTaskProxyLess");
                    assert_eq!(body["task"]["websiteKey"], "turn-key");
                    Json(serde_json::json!({"errorId": 0, "taskId": "abc"}))
                }),
            )
            .route(
                "/getTaskResult",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["taskId"], "abc");
                    Json(serde_json::json!({"errorId": 0, "status": "ready", "solution": {"token": "ts-1"}}))
                }),
            );
        let base = serve(app).await;
        let ep = Endpoints {
            capsolver: base,
            ..Endpoints::default()
        };
        let challenge = Challenge::Turnstile {
            site_key: "turn-key".into(),
            page_url: "https://site.test/".into(),
            link: None,
        };
        let token = solve_provider_with(
            CaptchaProvider::Capsolver,
            "chave",
            &challenge,
            &ep,
            Duration::from_millis(5),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(token, "ts-1");
    }

    #[tokio::test]
    async fn provider_http_errors_are_readable() {
        let app = Router::new().route(
            "/createTask",
            post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "falhou") }),
        );
        let base = serve(app).await;
        let ep = Endpoints {
            capsolver: base,
            ..Endpoints::default()
        };
        let err = solve_provider_with(
            CaptchaProvider::Capsolver,
            "chave",
            &image_challenge(),
            &ep,
            Duration::from_millis(5),
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert!(err.contains("HTTP 500"), "{err}");
    }
}
