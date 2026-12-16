//! Ponto de extensão para plugins: transformar o link do usuário na URL
//! que realmente baixa o arquivo (com cookies, cabeçalhos etc.).

use async_trait::async_trait;
use vz_core::model::Link;

pub use vz_plugins::{Expanded, PluginError, Resolved};

#[async_trait]
pub trait Resolver: Send + Sync {
    async fn resolve(&self, link: &Link) -> Result<Resolved, PluginError>;

    /// O plugin reconhece esta URL (usado ao capturar a área de transferência).
    fn accepts(&self, _url: &str) -> bool {
        false
    }

    /// Downloads simultâneos permitidos no host.
    fn host_slots(&self, _host: &str) -> Option<usize> {
        None
    }

    /// A URL é uma lista (pasta, galeria) que vira vários links.
    fn expands(&self, _url: &str) -> bool {
        false
    }

    async fn expand(&self, _link: &Link) -> Result<Vec<Expanded>, PluginError> {
        Err(PluginError::Failed(
            "nenhum plugin expande este link".into(),
        ))
    }
}

/// Sem plugin: a URL já é o arquivo.
pub struct Direct;

#[async_trait]
impl Resolver for Direct {
    async fn resolve(&self, link: &Link) -> Result<Resolved, PluginError> {
        Ok(Resolved {
            url: link.url.clone(),
            ..Resolved::default()
        })
    }
}

/// Extensões que indicam um arquivo para baixar (e não uma página).
const FILE_EXTS: &[&str] = &[
    "7z", "aac", "apk", "avi", "bin", "bz2", "cbr", "cbz", "chd", "deb", "dmg", "doc", "docx",
    "epub", "exe", "flac", "gz", "img", "iso", "jar", "m4a", "m4v", "mkv", "mobi", "mov", "mp3",
    "mp4", "msi", "nsp", "ogg", "opus", "pdf", "pkg", "ppt", "pptx", "rar", "rpm", "srt", "tar",
    "tgz", "torrent", "ts", "txz", "wav", "webm", "wmv", "xci", "xls", "xlsx", "xz", "z64", "zip",
    "zst",
];

/// A URL aponta para um arquivo (pela extensão, inclusive `.part1.rar`,
/// `.001`, `.r00`). Páginas comuns (`.html`, sem extensão) ficam de fora.
pub fn looks_like_file(url: &str) -> bool {
    let name = name_from_url(url).to_ascii_lowercase();
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    FILE_EXTS.contains(&ext)
        || (ext.len() == 3 && ext.chars().all(|c| c.is_ascii_digit()))
        || (ext.len() == 3 && ext.starts_with('r') && ext[1..].chars().all(|c| c.is_ascii_digit()))
}

/// Nome do arquivo a partir da URL: último segmento do caminho, decodificado.
pub fn name_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let path = path.split_once("://").map_or(path, |(_, r)| r);
    let last = path
        .split_once('/')
        .map_or("", |(_, p)| p)
        .rsplit('/')
        .next()
        .unwrap_or("");
    let decoded = percent_decode(last);
    let t = decoded.trim();
    if t.is_empty() {
        "download".into()
    } else {
        t.to_string()
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(b[i + 1]) * 16 + hex(b[i + 2]));
            i += 3;
            continue;
        }
        out.push(b[i]); // `+` é literal no caminho (só vira espaço em query)
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_like_urls() {
        assert!(looks_like_file("https://h.com/a/Filme.mkv?token=1"));
        assert!(looks_like_file("https://h.com/x.part2.rar"));
        assert!(looks_like_file("https://h.com/x.7z.001"));
        assert!(looks_like_file("https://h.com/x.r05"));
        assert!(!looks_like_file("https://h.com/noticia.html"));
        assert!(!looks_like_file("https://h.com/watch?v=abc"));
        assert!(!looks_like_file("https://h.com/"));
    }

    #[test]
    fn names() {
        assert_eq!(
            name_from_url("https://h.com/a/b/Meu%20Arquivo.part1.rar?x=1"),
            "Meu Arquivo.part1.rar"
        );
        assert_eq!(name_from_url("https://h.com/"), "download");
        assert_eq!(name_from_url("https://h.com"), "download");
        assert_eq!(name_from_url("https://h.com/f%C3%A9rias.zip"), "férias.zip");
        assert_eq!(name_from_url("https://h.com/bad%zz.bin"), "bad%zz.bin");
        assert_eq!(name_from_url("https://h.com/x%2"), "x%2");
    }
}
