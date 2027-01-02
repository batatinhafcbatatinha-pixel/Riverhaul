use crate::{HostPlugin, Manifest, PluginError, Registry, Resolved};
use async_trait::async_trait;
use std::sync::Arc;
use vz_core::model::Link;

/// São arquivos públicos, sem sessão. KDE e Debian Salsa recusam (501 e 429) um
/// navegador que não roda JavaScript, mas atendem quem se identifica.
const USER_AGENT: &str = concat!("Riverhaul/", env!("CARGO_PKG_VERSION"));

struct Rewrite {
    manifest: Manifest,
    replacement: &'static str,
}
fn rule(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "github" => (
            r"([^/?#]+/[^/?#]+)/blob/([^?#]+)",
            "https://raw.githubusercontent.com/$1/$2",
        ),
        "gitlab" => (r"([^?#]+?)/-/blob/([^?#]+)", "https://HOST/$1/-/raw/$2"),
        "forgejo" => (
            r"([^/?#]+/[^/?#]+)/src/((?:branch|tag|commit)/[^?#]+)",
            "https://HOST/$1/raw/$2",
        ),
        "bitbucket" => (r"([^/?#]+/[^/?#]+)/src/([^?#]+)", "https://HOST/$1/raw/$2"),
        "huggingface" => (
            r"((?:(?:datasets|spaces)/)?[^/?#]+/[^/?#]+)/blob/([^?#]+)",
            "https://HOST/$1/resolve/$2",
        ),
        "arxiv" => (
            r"abs/([0-9]{4}\.[0-9]{4,5}(?:v[0-9]+)?)",
            "https://HOST/pdf/$1",
        ),
        "pastebin" => (r"([a-zA-Z0-9]{8})", "https://HOST/raw/$1"),
        "zenodo" => (
            r"records/([0-9]+)/files/([^?#]+)",
            "https://HOST/records/$1/files/$2?download=1",
        ),
        _ => unreachable!("template desconhecido"),
    }
}
fn templates() -> Vec<Rewrite> {
    let list: Vec<(&str, &str, &str, &str)> =
        serde_json::from_str(include_str!("templates.json")).unwrap();
    list.into_iter()
        .map(|(id, name, domain, kind)| {
            let (pattern, replacement) = rule(kind);
            let host = regex::escape(domain);
            let pattern = format!(r"https?://(?:www\.)?{host}/{pattern}(?:[?#].*)?$");
            let raw = serde_json::json!({
                "id":id,"name":name,"version":"1.0.0","author":"Riverhaul",
                "domains":[domain],"patterns":[pattern]
            });
            let manifest = Manifest::from_json(&raw.to_string()).unwrap();
            Rewrite {
                manifest,
                replacement,
            }
        })
        .collect()
}
pub fn register(reg: &mut Registry) {
    for p in templates() {
        reg.add_native(Arc::new(p));
    }
}
impl Rewrite {
    fn resolve_url(&self, url: &str) -> Result<Resolved, PluginError> {
        let pattern = &self.manifest.patterns[0];
        let replacement = self.replacement.replace("HOST", &self.manifest.domains[0]);
        let mut raw = String::new();
        pattern
            .captures(url)
            .ok_or_else(|| PluginError::Failed("URL inválida".into()))?
            .expand(&replacement, &mut raw);
        let path = url::Url::parse(&raw).map_err(|_| PluginError::Failed("URL inválida".into()))?;
        let name = match self.manifest.id.as_str() {
            "arxiv" => Some(format!(
                "{}.pdf",
                path.path().rsplit('/').next().unwrap_or("paper")
            )),
            "pastebin" => Some(format!(
                "{}.txt",
                path.path().rsplit('/').next().unwrap_or("paste")
            )),
            _ => None,
        };
        Ok(Resolved {
            url: raw,
            name,
            headers: vec![("User-Agent".into(), USER_AGENT.into())],
            ..Default::default()
        })
    }
}
#[async_trait]
impl HostPlugin for Rewrite {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    async fn resolve(&self, link: &Link) -> Result<Resolved, PluginError> {
        self.resolve_url(&link.url)
    }
}
#[test]
fn template_routes() {
    for p in templates() {
        let host = &p.manifest.domains[0];
        let (input, output) = match p.manifest.id.as_str() {
            "github" => ("u/r/blob/main/a.zip", "u/r/main/a.zip"),
            "codeberg" | "gitea" | "forgejo" => {
                ("u/r/src/branch/main/a.zip", "u/r/raw/branch/main/a.zip")
            }
            "huggingface" => (
                "datasets/u/r/blob/main/a.zip",
                "datasets/u/r/resolve/main/a.zip",
            ),
            "bitbucket" => ("u/r/src/main/a.zip", "u/r/raw/main/a.zip"),
            "arxiv" => ("abs/1706.03762", "pdf/1706.03762"),
            "pastebin" => ("abcd1234", "raw/abcd1234"),
            "zenodo" => (
                "records/42/files/a.zip",
                "records/42/files/a.zip?download=1",
            ),
            _ => ("u/r/-/blob/main/a.zip", "u/r/-/raw/main/a.zip"),
        };
        let target = if host == "github.com" {
            "raw.githubusercontent.com"
        } else {
            host
        };
        let url = format!("https://{host}/{input}#L2");
        assert!(p.accepts(&url), "{host}");
        let resolved = p.resolve_url(&url).unwrap();
        assert_eq!(resolved.url, format!("https://{target}/{output}"));
        assert_eq!(
            resolved.headers,
            [("User-Agent".to_string(), USER_AGENT.to_string())]
        );
        assert!(!p.accepts(&format!("https://{host}.invalid/{input}")));
    }
}
