//! Manifesto do plugin: quem é, de que sites cuida e quais URLs reconhece.

use regex::Regex;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct MaxConnections {
    /// Sem conta (ou conta gratuita).
    pub free: Option<u8>,
    /// Com conta premium (usado a partir da fase de contas).
    pub premium: Option<u8>,
}

/// Como está escrito no plugin (`export const manifest = {…}`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Raw {
    id: String,
    name: Option<String>,
    version: String,
    author: Option<String>,
    domains: Vec<String>,
    #[serde(default)]
    patterns: Vec<String>,
    #[serde(default)]
    list_patterns: Vec<String>,
    #[serde(default)]
    max_connections: MaxConnections,
    max_downloads: Option<u16>,
    #[serde(default)]
    needs_account: bool,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    /// Identificador estável: letras minúsculas, números, `-` e `_`.
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub domains: Vec<String>,
    /// URLs de um arquivo (vão para `resolve`).
    pub patterns: Vec<Regex>,
    /// URLs de lista, pasta ou galeria (vão para `expand`).
    pub list_patterns: Vec<Regex>,
    pub max_connections: MaxConnections,
    /// Downloads simultâneos no host.
    pub max_downloads: Option<u16>,
    pub needs_account: bool,
}

impl Manifest {
    /// Lê e valida o JSON do manifesto. O erro já vem em português, pronto
    /// para mostrar ao autor do plugin.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let raw: Raw =
            serde_json::from_str(json).map_err(|e| format!("manifesto inválido: {e}"))?;
        let id = raw.id.trim().to_string();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(format!(
                "manifesto: id \"{id}\" inválido (use letras minúsculas, números, - e _)"
            ));
        }
        if raw.version.trim().is_empty() {
            return Err("manifesto: version vazio".into());
        }
        let domains: Vec<String> = raw
            .domains
            .iter()
            .map(|d| d.trim().trim_start_matches("www.").to_ascii_lowercase())
            .filter(|d| !d.is_empty())
            .collect();
        if domains.is_empty() {
            return Err("manifesto: domains precisa ter pelo menos um domínio".into());
        }
        if raw.patterns.is_empty() && raw.list_patterns.is_empty() {
            return Err(
                "manifesto: patterns (ou listPatterns) precisa ter pelo menos um padrão de URL"
                    .into(),
            );
        }
        let patterns = compile(&raw.patterns)?;
        let list_patterns = compile(&raw.list_patterns)?;
        for n in [raw.max_connections.free, raw.max_connections.premium]
            .into_iter()
            .flatten()
        {
            if n == 0 {
                return Err("manifesto: maxConnections precisa ser 1 ou mais".into());
            }
        }
        if raw.max_downloads == Some(0) {
            return Err("manifesto: maxDownloads precisa ser 1 ou mais".into());
        }
        Ok(Self {
            name: raw
                .name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| id.clone()),
            id,
            version: raw.version.trim().to_string(),
            author: raw.author.unwrap_or_default(),
            domains,
            patterns,
            list_patterns,
            max_connections: raw.max_connections,
            max_downloads: raw.max_downloads,
            needs_account: raw.needs_account,
        })
    }

    /// A URL é de um arquivo que o plugin resolve.
    pub fn matches(&self, url: &str) -> bool {
        let url = url.trim();
        self.patterns.iter().any(|p| p.is_match(url))
    }

    /// A URL é de uma lista que o plugin expande em vários links.
    pub fn matches_list(&self, url: &str) -> bool {
        let url = url.trim();
        self.list_patterns.iter().any(|p| p.is_match(url))
    }

    /// O host (`site.com`, `cdn.site.com`) é de um domínio do plugin.
    pub fn covers_host(&self, host: &str) -> bool {
        let host = host.trim_start_matches("www.").to_ascii_lowercase();
        self.domains.iter().any(|d| {
            host == *d
                || (host.ends_with(d.as_str()) && host[..host.len() - d.len()].ends_with('.'))
        })
    }
}

fn compile(patterns: &[String]) -> Result<Vec<Regex>, String> {
    patterns
        .iter()
        .map(|p| {
            // Ancorado no começo: o padrão descreve a URL inteira, não um pedaço dela.
            let anchored = if p.starts_with('^') {
                p.clone()
            } else {
                format!("^(?:{p})")
            };
            Regex::new(&format!("(?i){anchored}"))
                .map_err(|e| format!("manifesto: padrão {p:?} inválido: {e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"{
        "id": "exemplo", "version": "1.0.0", "author": "fulano",
        "domains": ["www.Exemplo.com"],
        "patterns": ["https?://(www\\.)?exemplo\\.com/f/(\\w+)"],
        "maxConnections": {"free": 1, "premium": 8}, "maxDownloads": 2
    }"#;

    #[test]
    fn valid_manifest() {
        let m = Manifest::from_json(OK).unwrap();
        assert_eq!(m.id, "exemplo");
        assert_eq!(m.name, "exemplo");
        assert_eq!(m.domains, vec!["exemplo.com"]);
        assert_eq!(m.max_connections.free, Some(1));
        assert_eq!(m.max_downloads, Some(2));
        assert!(m.matches("https://www.exemplo.com/f/abc"));
        assert!(m.matches("HTTP://exemplo.com/f/abc"));
        // Ancorado: não pega a URL dentro de outra.
        assert!(!m.matches("https://outro.com/?u=https://exemplo.com/f/abc"));
        assert!(m.covers_host("cdn.exemplo.com"));
        assert!(!m.covers_host("naoexemplo.com"));
    }

    #[test]
    fn invalid_manifests_explain_why() {
        let bad = |json: &str, hint: &str| {
            let e = Manifest::from_json(json).unwrap_err();
            assert!(e.contains(hint), "{e}");
        };
        bad(&OK.replace("\"exemplo\"", "\"Exemplo X\""), "id");
        bad(&OK.replace("[\"www.Exemplo.com\"]", "[]"), "domains");
        bad(&OK.replace("(\\\\w+)", "(\\\\w+"), "padrão");
        bad(&OK.replace("\"free\": 1", "\"free\": 0"), "maxConnections");
        bad(&OK.replace("\"author\"", "\"autor\""), "manifesto inválido");
        bad("{}", "manifesto inválido");
    }
}
