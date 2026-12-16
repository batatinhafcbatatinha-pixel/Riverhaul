//! Arquivos de checksum que acompanham downloads: `.sfv` (CRC32),
//! `.md5`, `.sha1`, `.sha256` (formato `hash  nome` / `hash *nome`).

use std::collections::HashMap;
use std::path::Path;
use vz_core::model::Checksum;

/// Lê um arquivo de checksum e devolve `nome (minúsculo) → hash`.
pub fn parse(file_name: &str, content: &str) -> HashMap<String, Checksum> {
    let ext = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut out = HashMap::new();
    for line in content.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        let entry = if ext == "sfv" {
            // nome CRC32
            l.rsplit_once(char::is_whitespace).and_then(|(name, crc)| {
                let crc = crc.trim();
                (crc.len() == 8 && crc.chars().all(|c| c.is_ascii_hexdigit())).then(|| {
                    (
                        name.trim().to_string(),
                        Checksum {
                            algo: "crc32".into(),
                            hex: crc.to_ascii_lowercase(),
                        },
                    )
                })
            })
        } else {
            let algo = match ext.as_str() {
                "md5" => "md5",
                "sha1" => "sha1",
                "sha256" => "sha256",
                _ => return out,
            };
            l.split_once(char::is_whitespace).and_then(|(h, name)| {
                let name = name.trim().trim_start_matches('*');
                (h.chars().all(|c| c.is_ascii_hexdigit()) && !name.is_empty()).then(|| {
                    (
                        name.to_string(),
                        Checksum {
                            algo: algo.into(),
                            hex: h.to_ascii_lowercase(),
                        },
                    )
                })
            })
        };
        if let Some((name, ck)) = entry {
            let base = name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&name)
                .to_lowercase();
            out.insert(base, ck);
        }
    }
    out
}

/// Procura, nos arquivos de checksum da pasta, o hash esperado de `name`.
pub fn find_expected(dir: &Path, name: &str) -> Option<Checksum> {
    let want = name.to_lowercase();
    let rd = std::fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().into_owned();
        let ext = fname.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "sfv" | "md5" | "sha1" | "sha256") {
            continue;
        }
        // Arquivos de checksum são pequenos; ignora qualquer coisa grande.
        if e.metadata()
            .map(|m| m.len() > 4 * 1024 * 1024)
            .unwrap_or(true)
        {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        if let Some(ck) = parse(&fname, &content).remove(&want) {
            return Some(ck);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sfv_and_md5sum_formats() {
        let sfv = "; gerado\nFilme.part1.rar 1A2B3C4D\nFilme.part2.rar\tdeadbeef\nlixo\n";
        let m = parse("Filme.sfv", sfv);
        assert_eq!(m["filme.part1.rar"].hex, "1a2b3c4d");
        assert_eq!(m["filme.part2.rar"].algo, "crc32");
        assert_eq!(m.len(), 2);

        let md5 = "900150983cd24fb0d6963f7d28e17f72 *pasta/abc.bin\nBA7816BF  outro.txt\n";
        let m = parse("x.MD5", md5);
        assert_eq!(m["abc.bin"].hex, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(m["outro.txt"].hex, "ba7816bf");
        assert!(parse("x.txt", md5).is_empty());
    }

    #[test]
    fn finds_in_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("pacote.sha256"), "abcd  Arquivo.ZIP\n").unwrap();
        let ck = find_expected(d.path(), "arquivo.zip").unwrap();
        assert_eq!((ck.algo.as_str(), ck.hex.as_str()), ("sha256", "abcd"));
        assert!(find_expected(d.path(), "outro.zip").is_none());
        assert!(find_expected(&d.path().join("nao"), "x").is_none());
    }
}
