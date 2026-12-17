//! Desafios de captcha que os plugins podem entregar ao resolvedor do motor.
//!
//! O plugin monta o desafio (imagem em Base64 ou token de site) e chama
//! `ctx.captcha.request(desafio)`. O motor decide a ordem: OCR local, serviço
//! escolhido pelo usuário e, por fim, a janela manual. Sem resolvedor
//! automático (ou se ele falhar), o link volta a aguardar o captcha manual.

use serde::{Deserialize, Serialize};

/// Desafio informado por um plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Challenge {
    /// Captcha de imagem: Base64 puro ou data URL (`data:image/...;base64,...`).
    Image {
        image: String,
        #[serde(default)]
        case_sensitive: Option<bool>,
        #[serde(default)]
        numeric: Option<bool>,
        #[serde(default)]
        uppercase: Option<bool>,
        #[serde(default)]
        min_length: Option<u32>,
        #[serde(default)]
        max_length: Option<u32>,
    },
    /// reCAPTCHA v2 (caixa ou invisível).
    // `site_key` é opcional: o navegador interno só precisa da página; os
    // fornecedores externos exigem a chave. `link` (expressão regular) pede ao
    // navegador interno que deixe o site seguir o próprio fluxo e devolva o
    // primeiro link da página que casar, em vez do token.
    RecaptchaV2 {
        #[serde(default)]
        site_key: String,
        page_url: String,
        #[serde(default)]
        link: Option<String>,
    },
    Hcaptcha {
        #[serde(default)]
        site_key: String,
        page_url: String,
        #[serde(default)]
        link: Option<String>,
    },
    Turnstile {
        #[serde(default)]
        site_key: String,
        page_url: String,
        #[serde(default)]
        link: Option<String>,
    },
}

impl Challenge {
    /// Página do desafio (captchas de site).
    pub fn page_url(&self) -> Option<&str> {
        match self {
            Self::Image { .. } => None,
            Self::RecaptchaV2 { page_url, .. }
            | Self::Hcaptcha { page_url, .. }
            | Self::Turnstile { page_url, .. } => Some(page_url),
        }
    }

    /// Padrão do link final, quando o plugin prefere o fluxo do próprio site.
    pub fn link_pattern(&self) -> Option<&str> {
        match self {
            Self::Image { .. } => None,
            Self::RecaptchaV2 { link, .. }
            | Self::Hcaptcha { link, .. }
            | Self::Turnstile { link, .. } => link.as_deref(),
        }
    }

    pub fn site_key(&self) -> Option<&str> {
        match self {
            Self::Image { .. } => None,
            Self::RecaptchaV2 { site_key, .. }
            | Self::Hcaptcha { site_key, .. }
            | Self::Turnstile { site_key, .. } => Some(site_key),
        }
    }

    /// Imagem sem o prefixo de data URL, pronta para os fornecedores.
    pub fn image_base64(&self) -> Option<String> {
        let Self::Image { image, .. } = self else {
            return None;
        };
        let raw = image.trim();
        let raw = match raw.strip_prefix("data:") {
            Some(rest) => rest.split_once("base64,").map(|(_, b)| b).unwrap_or(rest),
            None => raw,
        };
        let cleaned: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        (!cleaned.is_empty()).then_some(cleaned)
    }
}

/// Quem resolve o desafio. A chamada é bloqueante (roda na thread do plugin).
pub trait CaptchaSolve: Send + Sync {
    fn solve(&self, challenge: &Challenge) -> Result<String, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_base64_strips_data_url_and_whitespace() {
        let c = Challenge::Image {
            image: "data:image/png;base64,QUJD\nREVG".into(),
            case_sensitive: None,
            numeric: None,
            uppercase: None,
            min_length: None,
            max_length: None,
        };
        assert_eq!(c.image_base64().as_deref(), Some("QUJDREVG"));
        let c = Challenge::Turnstile {
            site_key: "k".into(),
            page_url: "https://x/".into(),
            link: None,
        };
        assert_eq!(c.image_base64(), None);
    }

    #[test]
    fn challenge_json_roundtrip() {
        let c = Challenge::Image {
            image: "QUJD".into(),
            case_sensitive: Some(true),
            numeric: None,
            uppercase: None,
            min_length: Some(4),
            max_length: Some(6),
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"type\":\"image\""));
        assert_eq!(serde_json::from_str::<Challenge>(&json).unwrap(), c);
    }
}
