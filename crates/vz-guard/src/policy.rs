//! Regras antes do download: domínios bloqueados e aviso para executáveis.

/// Extensões que o Windows executa ao abrir (duplo clique).
const EXECUTABLE: &[&str] = &[
    "exe",
    "scr",
    "bat",
    "cmd",
    "com",
    "pif",
    "msi",
    "msix",
    "msp",
    "appx",
    "appxbundle",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "cpl",
    "jar",
    "lnk",
    "reg",
    "scf",
];

/// O arquivo roda código ao ser aberto? (`setup.exe`, `script.ps1`…)
pub fn is_executable(name: &str) -> bool {
    let n = name.trim().trim_end_matches('.').to_ascii_lowercase();
    match n.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => EXECUTABLE.contains(&ext),
        _ => false,
    }
}

/// Normaliza uma entrada da lista de bloqueio: aceita `site.com`,
/// `*.site.com`, `https://www.site.com/caminho`. Vazio se não sobrar nada.
pub fn normalize_domain(entry: &str) -> String {
    let host = vz_core::model::host_of(entry.trim());
    host.trim_start_matches("*.")
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_string()
}

/// Lê a lista digitada pelo usuário (vírgulas, espaços ou linhas),
/// sem repetidos e na ordem em que apareceram.
pub fn parse_domains(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(normalize_domain)
    {
        if !d.is_empty() && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// Entrada da lista que bloqueia `host` (o domínio ou um subdomínio dele).
pub fn blocked_by<'a>(host: &str, list: &'a [String]) -> Option<&'a str> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let host = host.trim_start_matches("www.");
    list.iter().map(String::as_str).find(|d| {
        !d.is_empty()
            && (host == *d
                || (host.len() > d.len() && host.ends_with(d) && {
                    host.as_bytes()[host.len() - d.len() - 1] == b'.'
                }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executables() {
        for n in [
            "setup.exe",
            "A.MSI",
            "run.bat",
            "x.ps1",
            "jogo.part1.exe",
            "foo.exe.",
        ] {
            assert!(is_executable(n), "{n}");
        }
        for n in [
            "filme.mkv",
            "pacote.zip",
            "exe",
            ".exe",
            "nota.txt",
            "setup.exe.txt",
        ] {
            assert!(!is_executable(n), "{n}");
        }
    }

    #[test]
    fn domain_list_parsing() {
        assert_eq!(
            parse_domains("site.com, *.Ruim.net\nhttps://www.outro.org/x  site.com ;"),
            vec!["site.com", "ruim.net", "outro.org"]
        );
        assert!(parse_domains("  ,, ").is_empty());
    }

    #[test]
    fn blocking_matches_domain_and_subdomains_only() {
        let list = parse_domains("ruim.net");
        assert_eq!(blocked_by("ruim.net", &list), Some("ruim.net"));
        assert_eq!(blocked_by("cdn.ruim.net", &list), Some("ruim.net"));
        assert_eq!(blocked_by("www.Ruim.NET", &list), Some("ruim.net"));
        assert_eq!(blocked_by("naoruim.net", &list), None);
        assert_eq!(blocked_by("ruim.net.br", &list), None);
        assert_eq!(blocked_by("ruim.net", &[]), None);
    }
}
