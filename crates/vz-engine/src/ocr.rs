//! OCR local para captchas simples de imagem.
//!
//! Usa o motor [`ocrs`], que roda inteiramente no processo (sem enviar a
//! imagem para a internet). Na primeira utilização os dois modelos ONNX são
//! baixados para a pasta de dados do Riverhaul e ficam em cache.

use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten::Model;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DETECTION_URL: &str = "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx";
const RECOGNITION_URL: &str =
    "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.onnx";
const DETECTION_FILE: &str = "text-detection.onnx";
const RECOGNITION_FILE: &str = "text-recognition.onnx";
/// Limite de segurança para cada modelo (os oficiais têm ~12 MB juntos).
const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("imagem inválida: {0}")]
    Image(String),
    #[error("modelos de OCR ausentes em {0}")]
    MissingModels(String),
    #[error("não foi possível baixar os modelos de OCR: {0}")]
    Download(String),
    #[error("falha no OCR: {0}")]
    Engine(String),
    #[error("o OCR não reconheceu texto na imagem")]
    Empty,
}

fn model_paths(dir: &Path) -> (PathBuf, PathBuf) {
    (dir.join(DETECTION_FILE), dir.join(RECOGNITION_FILE))
}

/// Garante que os modelos existem, baixando-os para `dir` se necessário.
pub async fn ensure_models(dir: &Path) -> Result<(), OcrError> {
    ensure_models_from(dir, DETECTION_URL, RECOGNITION_URL).await
}

async fn ensure_models_from(dir: &Path, det_url: &str, rec_url: &str) -> Result<(), OcrError> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| OcrError::Download(e.to_string()))?;
    let (det, rec) = model_paths(dir);
    let mut client = None;
    for (path, url) in [(&det, det_url), (&rec, rec_url)] {
        if tokio::fs::metadata(path)
            .await
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            continue;
        }
        let http = match &client {
            Some(c) => c,
            None => {
                let c = reqwest::Client::builder()
                    .timeout(Duration::from_secs(90))
                    .user_agent(crate::vz_plugins::http::USER_AGENT)
                    .build()
                    .map_err(|e| OcrError::Download(e.to_string()))?;
                client.insert(c)
            }
        };
        let resp = http
            .get(url)
            .send()
            .await
            .map_err(|e| OcrError::Download(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(OcrError::Download(format!("HTTP {}", resp.status())));
        }
        if resp.content_length().is_some_and(|n| n > MAX_MODEL_BYTES) {
            return Err(OcrError::Download("modelo grande demais".into()));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| OcrError::Download(e.to_string()))?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_MODEL_BYTES {
            return Err(OcrError::Download("tamanho do modelo inválido".into()));
        }
        let tmp = path.with_extension("onnx.tmp");
        tokio::fs::write(&tmp, &bytes)
            .await
            .map_err(|e| OcrError::Download(e.to_string()))?;
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| OcrError::Download(e.to_string()))?;
    }
    Ok(())
}

/// Lê o texto de uma imagem de captcha (PNG, JPEG, GIF, WebP ou BMP).
pub fn recognize(image: &[u8], dir: &Path) -> Result<String, OcrError> {
    let (det, rec) = model_paths(dir);
    if !det.is_file() || !rec.is_file() {
        return Err(OcrError::MissingModels(dir.display().to_string()));
    }
    let img = image::load_from_memory(image).map_err(|e| OcrError::Image(e.to_string()))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Err(OcrError::Image("imagem vazia".into()));
    }
    // Fundo claro: captchas com transparência costumam ser desenhados para
    // aparecer sobre branco.
    let mut rgb = image::RgbImage::new(w, h);
    for (x, y, p) in rgba.enumerate_pixels() {
        let a = p[3] as u32;
        let blend = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        rgb.put_pixel(x, y, image::Rgb([blend(p[0]), blend(p[1]), blend(p[2])]));
    }
    // Captchas pequenos rendem melhor ampliados antes da detecção.
    let rgb = if h < 80 || w < 160 {
        let sy = 80_u32.div_ceil(h);
        let sx = 160_u32.div_ceil(w);
        let scale = sy.max(sx).clamp(1, 4);
        if scale > 1 {
            image::imageops::resize(
                &rgb,
                w * scale,
                h * scale,
                image::imageops::FilterType::Lanczos3,
            )
        } else {
            rgb
        }
    } else {
        rgb
    };
    let detection = Model::load_file(&det).map_err(|e| OcrError::Engine(e.to_string()))?;
    let recognition = Model::load_file(&rec).map_err(|e| OcrError::Engine(e.to_string()))?;
    let engine = OcrEngine::new(OcrEngineParams {
        detection_model: Some(detection),
        recognition_model: Some(recognition),
        ..Default::default()
    })
    .map_err(|e| OcrError::Engine(e.to_string()))?;
    let source = ImageSource::from_bytes(rgb.as_raw(), rgb.dimensions())
        .map_err(|e| OcrError::Engine(e.to_string()))?;
    let input = engine
        .prepare_input(source)
        .map_err(|e| OcrError::Engine(e.to_string()))?;
    let text = engine
        .get_text(&input)
        .map_err(|e| OcrError::Engine(e.to_string()))?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err(OcrError::Empty);
    }
    Ok(text)
}

/// Ajusta o texto reconhecido para o formato comum de captcha: sem espaços,
/// só dígitos quando pedido como numérico e maiúsculas quando pedido.
pub fn clean_token(text: &str, numeric: bool, uppercase: bool) -> String {
    let mut out: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .filter(|c| !numeric || c.is_ascii_digit())
        .collect();
    if uppercase {
        out = out.to_ascii_uppercase();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_tokens() {
        assert_eq!(clean_token(" ab 12 \ncd ", false, true), "AB12CD");
        assert_eq!(clean_token("ab12-cd", true, false), "12");
        assert_eq!(clean_token("AbC", false, false), "AbC");
    }

    #[test]
    fn missing_models_and_bad_image_are_reported() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(
            recognize(b"nao e imagem", d.path()),
            Err(OcrError::MissingModels(_))
        ));
        std::fs::write(d.path().join(DETECTION_FILE), b"x").unwrap();
        std::fs::write(d.path().join(RECOGNITION_FILE), b"y").unwrap();
        assert!(matches!(
            recognize(b"nao e imagem", d.path()),
            Err(OcrError::Image(_))
        ));
        let img = image::RgbImage::from_pixel(16, 16, image::Rgb([255, 255, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(matches!(
            recognize(&png, d.path()),
            Err(OcrError::Engine(_))
        ));
    }

    #[tokio::test]
    async fn downloads_models_once_and_caches_them() {
        use axum::{routing::get, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let hits = Arc::new(AtomicUsize::new(0));
        let h1 = hits.clone();
        let h2 = hits.clone();
        let app = Router::new()
            .route(
                "/det",
                get(move || {
                    h1.fetch_add(1, Ordering::SeqCst);
                    async { "det-modelo" }
                }),
            )
            .route(
                "/rec",
                get(move || {
                    h2.fetch_add(1, Ordering::SeqCst);
                    async { "rec-modelo" }
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("ocr");
        let det = format!("http://{addr}/det");
        let rec = format!("http://{addr}/rec");
        ensure_models_from(&dir, &det, &rec).await.unwrap();
        assert_eq!(
            std::fs::read(dir.join(DETECTION_FILE)).unwrap(),
            b"det-modelo"
        );
        assert_eq!(
            std::fs::read(dir.join(RECOGNITION_FILE)).unwrap(),
            b"rec-modelo"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        ensure_models_from(&dir, &det, &rec).await.unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        let bad = format!("http://{addr}/nao-existe");
        let d2 = tempfile::tempdir().unwrap();
        assert!(matches!(
            ensure_models_from(d2.path(), &bad, &rec).await,
            Err(OcrError::Download(_))
        ));
    }
}
