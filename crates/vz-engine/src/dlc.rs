//! Importação de arquivos `.dlc` (Download Link Container).
//!
//! O arquivo traz os links cifrados em Base64 e, no final, uma chave de 88
//! caracteres. Essa chave é trocada por uma chave de conteúdo no serviço do
//! JDownloader (`destType=pylo`, o mesmo usado por gerenciadores livres). O
//! conteúdo em si é decifrado localmente com AES-128-CBC.
//!
//! O protocolo segue as implementações livres do formato (pyload e
//! `dlc-decoder`), além do `D.java` do JDownloader.

use base64::Engine as _;
use std::time::Duration;

/// Serviço de troca da chave do DLC.
pub const DEFAULT_SERVICE: &str = "https://service.jdownloader.org/dlcrypt/service.php";
const JD_KEY: &[u8; 16] = b"cb99b5cbc24db398";
const JD_IV: &[u8; 16] = b"9bc24cb995cb8db3";

#[derive(Debug, thiserror::Error)]
pub enum DlcError {
    #[error("arquivo DLC inválido: {0}")]
    Invalid(String),
    #[error("não foi possível falar com o serviço DLC: {0}")]
    Network(String),
    #[error("o serviço DLC recusou a chave do arquivo")]
    Rejected,
    #[error("não foi possível decifrar o arquivo DLC: {0}")]
    Decrypt(String),
    #[error("o arquivo DLC não contém links")]
    NoLinks,
}

/// Um pacote dentro de um arquivo `.dlc`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcPackage {
    pub name: Option<String>,
    pub urls: Vec<String>,
}

/// Resultado da leitura de um `.dlc`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DlcContent {
    pub packages: Vec<DlcPackage>,
}

impl DlcContent {
    /// Todas as URLs, na ordem em que aparecem no arquivo.
    pub fn urls(&self) -> Vec<String> {
        self.packages
            .iter()
            .flat_map(|p| p.urls.iter().cloned())
            .collect()
    }
}

/// Lê um `.dlc` usando o serviço público padrão (ou `RIVERHAUL_DLC_SERVICE`).
pub async fn import(data: &[u8]) -> Result<DlcContent, DlcError> {
    let endpoint =
        std::env::var("RIVERHAUL_DLC_SERVICE").unwrap_or_else(|_| DEFAULT_SERVICE.into());
    import_with(data, &endpoint).await
}

/// Lê um `.dlc` usando outro endereço de serviço (testes e espelhos).
pub async fn import_with(data: &[u8], endpoint: &str) -> Result<DlcContent, DlcError> {
    let data_key = split_key(data)?;
    let rc = fetch_server_key(&data_key, endpoint).await?;
    decode_with_server_key(data, &rc)
}

/// Separa os 88 caracteres finais (chave) do restante (conteúdo Base64).
fn split_key(data: &[u8]) -> Result<String, DlcError> {
    let cleaned: Vec<u8> = data
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut padded = cleaned;
    while !padded.len().is_multiple_of(4) {
        padded.push(b'=');
    }
    if padded.len() <= 88 {
        return Err(DlcError::Invalid(
            "arquivo menor que os 88 caracteres da chave".into(),
        ));
    }
    let key_bytes = &padded[padded.len() - 88..];
    let key = std::str::from_utf8(key_bytes)
        .map_err(|_| DlcError::Invalid("a chave final não é texto ASCII".into()))?;
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return Err(DlcError::Invalid(
            "a chave final tem caracteres estranhos".into(),
        ));
    }
    Ok(key.to_string())
}

fn payload_and_rc(data: &[u8]) -> Result<(Vec<u8>, Vec<u8>), DlcError> {
    let cleaned: Vec<u8> = data
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut padded = cleaned;
    while !padded.len().is_multiple_of(4) {
        padded.push(b'=');
    }
    if padded.len() <= 88 {
        return Err(DlcError::Invalid(
            "arquivo menor que os 88 caracteres da chave".into(),
        ));
    }
    let (payload_b64, key) = padded.split_at(padded.len() - 88);
    if std::str::from_utf8(key).is_err() {
        return Err(DlcError::Invalid("a chave final não é texto ASCII".into()));
    }
    let payload = decode_b64(std::str::from_utf8(payload_b64).unwrap_or(""))
        .ok_or_else(|| DlcError::Invalid("conteúdo Base64 inválido".into()))?;
    Ok((payload, key.to_vec()))
}

async fn fetch_server_key(data_key: &str, endpoint: &str) -> Result<Vec<u8>, DlcError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent(crate::vz_plugins::http::USER_AGENT)
        .build()
        .map_err(|e| DlcError::Network(e.to_string()))?;
    let resp = client
        .get(endpoint)
        .query(&[("srcType", "dlc"), ("destType", "pylo"), ("data", data_key)])
        .send()
        .await
        .map_err(|e| DlcError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let preview: String = body.trim().chars().take(120).collect();
        return Err(DlcError::Network(if preview.is_empty() {
            format!("HTTP {code}")
        } else {
            format!("HTTP {code}: {preview}")
        }));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| DlcError::Network(e.to_string()))?;
    parse_server_key(&body)
}

fn parse_server_key(body: &str) -> Result<Vec<u8>, DlcError> {
    let start = body.find("<rc>").map(|i| i + 4).ok_or(DlcError::Rejected)?;
    let end = body[start..]
        .find("</rc>")
        .map(|i| start + i)
        .ok_or(DlcError::Rejected)?;
    let raw = body[start..end].trim();
    let raw = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(raw);
    let bytes = decode_b64(raw).ok_or(DlcError::Rejected)?;
    if bytes.len() < 16 {
        return Err(DlcError::Rejected);
    }
    Ok(bytes)
}

/// Decifra o conteúdo com a chave recebida do serviço (`<rc>`, já decodificada
/// de Base64). Exposto para testes e para quem quiser usar outro serviço.
pub fn decode_with_server_key(data: &[u8], rc: &[u8]) -> Result<DlcContent, DlcError> {
    if rc.len() < 16 {
        return Err(DlcError::Rejected);
    }
    let (payload, _) = payload_and_rc(data)?;
    let content_key = crate::vz_plugins::crypto::aes("cbc", true, JD_KEY, &rc[..16], JD_IV)
        .map_err(DlcError::Decrypt)?;
    if content_key.len() != 16 || payload.is_empty() || !payload.len().is_multiple_of(16) {
        return Err(DlcError::Decrypt(
            "tamanho do conteúdo cifrado inválido".into(),
        ));
    }
    let mut decrypted =
        crate::vz_plugins::crypto::aes("cbc", true, &content_key, &payload, &content_key)
            .map_err(DlcError::Decrypt)?;
    while decrypted.last().is_some_and(|b| *b == 0 || *b == b' ') {
        decrypted.pop();
    }
    let xml_b64 = std::str::from_utf8(&decrypted)
        .map_err(|_| DlcError::Decrypt("conteúdo não é texto Base64".into()))?;
    let xml_bytes =
        decode_b64(xml_b64).ok_or_else(|| DlcError::Decrypt("XML em Base64 inválido".into()))?;
    let xml =
        String::from_utf8(xml_bytes).map_err(|_| DlcError::Decrypt("XML não é UTF-8".into()))?;
    parse_xml(&xml)
}

fn decode_b64(s: &str) -> Option<Vec<u8>> {
    let t: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if t.is_empty() {
        return None;
    }
    let eng = base64::engine::general_purpose::STANDARD;
    eng.decode(&t)
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(t.trim_end_matches('='))
                .ok()
        })
        .or_else(|| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(t.trim_end_matches('='))
                .ok()
        })
}

fn decode_text_value(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(bytes) = decode_b64(raw) {
        if let Ok(text) = String::from_utf8(bytes) {
            if !text.is_empty() && !text.chars().any(char::is_control) {
                return text;
            }
        }
    }
    raw.replace("&amp;", "&")
}

fn decode_url_value(raw: &str) -> String {
    let value = decode_text_value(raw);
    let trimmed = value.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    // Alguns emissores já gravam a URL em texto puro com escape XML.
    raw.trim().replace("&amp;", "&")
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let pat = format!("{name}=\"");
    let start = tag.find(&pat)? + pat.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn tag_text(scope: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = scope.find(&open)? + open.len();
    let end = scope[start..].find(&close)?;
    let raw = scope[start..start + end].trim();
    if let Some(cdata) = raw.strip_prefix("<![CDATA[") {
        return Some(
            cdata
                .strip_suffix("]]>")
                .unwrap_or(cdata)
                .trim()
                .to_string(),
        );
    }
    Some(raw.to_string())
}

fn parse_xml(xml: &str) -> Result<DlcContent, DlcError> {
    let mut out = DlcContent::default();
    let mut rest = xml;
    while let Some(start) = rest.find("<package") {
        let after = &rest[start + "<package".len()..];
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let tag = &after[..tag_end];
        let body_start = &after[tag_end + 1..];
        let body_end = body_start.find("</package>").unwrap_or(body_start.len());
        let body = &body_start[..body_end];
        let name = attribute(tag, "name")
            .map(|n| decode_text_value(&n))
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        let mut urls = Vec::new();
        let mut files = body;
        while let Some(f) = files.find("<file") {
            let after_file = &files[f + "<file".len()..];
            let Some(te) = after_file.find('>') else {
                break;
            };
            let inner = &after_file[te + 1..];
            let end = inner.find("</file>").unwrap_or(inner.len());
            let chunk = &inner[..end];
            let url = tag_text(chunk, "url")
                .or_else(|| {
                    let open = "<url><![CDATA[";
                    let start = chunk.find(open)? + open.len();
                    let end = chunk[start..].find("]]>")?;
                    Some(chunk[start..start + end].to_string())
                })
                .map(|u| decode_url_value(&u))
                .unwrap_or_default();
            if (url.starts_with("http://") || url.starts_with("https://")) && !urls.contains(&url) {
                urls.push(url);
            }
            let consumed = f + "<file".len() + te + 1 + end + "</file>".len();
            if consumed >= files.len() {
                break;
            }
            files = &files[consumed..];
        }
        if !urls.is_empty() {
            out.packages.push(DlcPackage { name, urls });
        }
        let next = start + "<package".len() + tag_end + 1 + body_end;
        if next >= rest.len() {
            break;
        }
        rest = &rest[next..];
    }
    if out.packages.is_empty() {
        return Err(DlcError::NoLinks);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;

    fn make_dlc(xml: &str, content_key: &[u8; 16]) -> (Vec<u8>, String) {
        let mut layer = B64.encode(xml.as_bytes()).into_bytes();
        while !layer.len().is_multiple_of(16) {
            layer.push(b' ');
        }
        let enc =
            crate::vz_plugins::crypto::aes("cbc", false, content_key, &layer, content_key).unwrap();
        let mut data = B64.encode(&enc).into_bytes();
        data.extend(std::iter::repeat_n(b'A', 88));
        let rc = crate::vz_plugins::crypto::aes("cbc", false, JD_KEY, content_key, JD_IV).unwrap();
        (data, B64.encode(rc))
    }

    fn sample_xml() -> String {
        format!(
            r#"<content><package name="{}" passwords="{}"><file><url>{}</url><filename>{}</filename></file>
            <file><url><![CDATA[{}]]></url></file></package>
            <package name="{}"><file><url>{}</url></file></package></content>"#,
            B64.encode("Pacote"),
            B64.encode("senha"),
            B64.encode("https://exemplo.com/a.zip"),
            B64.encode("a.zip"),
            "https://exemplo.com/b.zip",
            B64.encode("Outro"),
            B64.encode("https://exemplo.com/c.zip"),
        )
    }

    #[test]
    fn parses_v1_v2_and_v3_xml_variants() {
        let xml = sample_xml();
        let r = parse_xml(&xml).unwrap();
        assert_eq!(r.packages.len(), 2);
        assert_eq!(r.packages[0].name.as_deref(), Some("Pacote"));
        assert_eq!(
            r.packages[0].urls,
            ["https://exemplo.com/a.zip", "https://exemplo.com/b.zip"]
        );
        assert_eq!(r.packages[1].name.as_deref(), Some("Outro"));
        assert_eq!(r.packages[1].urls, ["https://exemplo.com/c.zip"]);
        let plain = r#"<content><package name="P"><file><url>https://exemplo.com/d.zip</url></file></package></content>"#;
        assert_eq!(
            parse_xml(plain).unwrap().packages[0].urls,
            ["https://exemplo.com/d.zip"]
        );
        assert!(matches!(
            parse_xml("<content><package name=\"x\"/></content>"),
            Err(DlcError::NoLinks)
        ));
    }

    #[test]
    fn decodes_container_with_known_server_key() {
        let content_key = *b"0123456789abcdef";
        let (data, rc_b64) = make_dlc(&sample_xml(), &content_key);
        let rc = B64.decode(rc_b64).unwrap();
        let got = decode_with_server_key(&data, &rc).unwrap();
        assert_eq!(got.packages[0].name.as_deref(), Some("Pacote"));
        assert_eq!(got.urls().len(), 3);
        assert_eq!(got.urls()[2], "https://exemplo.com/c.zip");

        // Chave errada não pode produzir um XML válido.
        let wrong = [0u8; 16];
        assert!(decode_with_server_key(&data, &wrong).is_err());
        assert!(matches!(
            decode_with_server_key(b"curto", &rc),
            Err(DlcError::Invalid(_))
        ));
    }

    #[test]
    fn server_key_response_must_be_rc() {
        let ok = B64.encode([7u8; 16]);
        assert_eq!(
            parse_server_key(&format!("<rc>{ok}</rc>")).unwrap(),
            vec![7u8; 16]
        );
        assert!(matches!(
            parse_server_key("<rc>0</rc>"),
            Err(DlcError::Rejected)
        ));
        assert!(matches!(parse_server_key("erro"), Err(DlcError::Rejected)));
    }

    #[test]
    fn split_key_validates_size_and_alphabet() {
        let mut data = vec![b'A'; 120];
        assert!(split_key(&data).is_ok());
        data[40] = b'!';
        assert!(matches!(split_key(&data), Err(DlcError::Invalid(_))));
        assert!(matches!(split_key(b"curto"), Err(DlcError::Invalid(_))));
    }

    #[tokio::test]
    async fn import_uses_service_query_and_decodes() {
        use axum::{extract::Query, http::StatusCode, routing::get, Router};
        use std::collections::HashMap;
        let content_key = *b"fedcba9876543210";
        let (data, rc_b64) = make_dlc(&sample_xml(), &content_key);
        let expected_rc = format!("<rc>{rc_b64}</rc>");
        let app = Router::new().route(
            "/service.php",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let expected_rc = expected_rc.clone();
                async move {
                    assert_eq!(q.get("srcType").map(String::as_str), Some("dlc"));
                    assert_eq!(q.get("destType").map(String::as_str), Some("pylo"));
                    assert_eq!(q.get("data").map(String::len), Some(88));
                    (StatusCode::OK, expected_rc)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let got = import_with(&data, &format!("http://{addr}/service.php"))
            .await
            .unwrap();
        assert_eq!(got.packages.len(), 2);
        assert_eq!(got.urls().len(), 3);
    }

    #[tokio::test]
    async fn import_reports_service_errors() {
        use axum::{http::StatusCode, routing::get, Router};
        let app = Router::new().route(
            "/service.php",
            get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "falhou") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (data, _) = make_dlc(&sample_xml(), b"0123456789abcdef");
        let err = import_with(&data, &format!("http://{addr}/service.php"))
            .await
            .unwrap_err();
        assert!(matches!(err, DlcError::Network(_)), "{err:?}");
    }
}
