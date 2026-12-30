//! Importa cookies no formato `cookies.txt` (Netscape), o mesmo que as
//! extensões de navegador, o curl e o yt-dlp usam.

/// Cookies de `domain` (e subdomínios) como `nome=valor; outro=valor`.
/// Vencidos e de outros sites ficam de fora. `now` em segundos Unix.
pub fn from_netscape(text: &str, domain: &str, now: i64) -> Result<String, String> {
    let domain = domain
        .trim()
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    if domain.is_empty() {
        return Err("Informe o domínio antes de importar os cookies.".into());
    }
    let mut recognized = false;
    let mut out: Vec<(&str, &str)> = Vec::new();
    for line in text.lines() {
        // `#HttpOnly_` marca um cookie; os outros `#` são comentários.
        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let [host, _, _, _, expires, name, value] = f[..] else {
            continue;
        };
        recognized = true;
        let host = host.trim_start_matches('.').to_ascii_lowercase();
        let ours = host == domain
            || host == format!("www.{domain}")
            || host.ends_with(&format!(".{domain}"));
        let expires = expires.parse::<f64>().unwrap_or(0.0) as i64;
        if !ours || name.is_empty() || (expires > 0 && expires <= now) {
            continue;
        }
        // O mesmo nome em caminhos diferentes: vale o último.
        out.retain(|(n, _)| *n != name);
        out.push((name, value));
    }
    if !recognized {
        return Err("O arquivo não está no formato cookies.txt (Netscape).".into());
    }
    if out.is_empty() {
        return Err(format!("O arquivo não tem cookies válidos de {domain}."));
    }
    Ok(out
        .iter()
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; "))
}

/// O caminho inverso: a sessão do cofre no formato que o yt-dlp lê. Sem
/// validade (0), cada cookie vale só para aquela execução.
pub fn to_netscape(header: &str, domain: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for (name, value) in header.split(';').filter_map(|c| c.trim().split_once('=')) {
        if name.is_empty() || name.contains('\t') || value.contains('\t') {
            continue;
        }
        out.push_str(&format!(".{domain}\tTRUE\t/\tTRUE\t0\t{name}\t{value}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Netscape HTTP Cookie File\r\n\
        .site.com\tTRUE\t/\tTRUE\t2000\tsessao\tabc=1\r\n\
        #HttpOnly_www.site.com\tFALSE\t/\tTRUE\t0\tauth\txyz\r\n\
        .site.com\tTRUE\t/\tTRUE\t500\tvelho\tnao\r\n\
        .outrosite.com\tTRUE\t/\tTRUE\t0\toutro\tnao\r\n";

    #[test]
    fn only_live_cookies_of_the_domain() {
        assert_eq!(
            from_netscape(FILE, "www.Site.com", 1000).unwrap(),
            "sessao=abc=1; auth=xyz"
        );
    }

    #[test]
    fn vault_session_round_trips() {
        let session = "sessao=abc=1; auth=xyz";
        let file = to_netscape(session, "site.com");
        assert_eq!(from_netscape(&file, "site.com", 1000).unwrap(), session);
    }

    #[test]
    fn explains_what_is_wrong() {
        assert!(from_netscape(FILE, "nada.com", 1000)
            .unwrap_err()
            .contains("nada.com"));
        assert!(from_netscape("{\"json\": 1}", "site.com", 0)
            .unwrap_err()
            .contains("formato"));
        assert!(from_netscape(FILE, " ", 0).is_err());
    }
}
