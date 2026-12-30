//! Língua da interface: português, como está no código, ou inglês.
//!
//! O código e o banco guardam sempre o português; a tradução acontece ao
//! mostrar. Assim os registros não mudam de língua, e trocar a do Windows
//! traduz também os motivos já gravados. O catálogo é `lang/en.txt`, que o
//! `build.rs` da interface também usa para os textos das telas.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Segue a língua do Windows: português do Brasil ou de Portugal, senão
/// inglês. `RIVERHAUL_LANG=pt` ou `en` troca (testes).
pub fn init() {
    let locale = std::env::var("RIVERHAUL_LANG")
        .ok()
        .filter(|l| !l.is_empty())
        .or_else(sys_locale::get_locale);
    ENGLISH.store(!is_portuguese(locale.as_deref()), Ordering::Relaxed);
}

fn is_portuguese(locale: Option<&str>) -> bool {
    locale.is_some_and(|l| {
        l.split(['-', '_'])
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case("pt"))
    })
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Troca o ponto decimal pela vírgula quando a interface está em português.
pub fn decimal(number: String) -> String {
    if english() {
        number
    } else {
        number.replace('.', ",")
    }
}

/// Texto fixo do programa.
pub fn tr(text: &str) -> &str {
    if english() {
        exact(text).unwrap_or(text)
    } else {
        text
    }
}

/// Texto do programa com `{}` preenchidos na ordem.
pub fn trf(template: &str, args: &[&dyn Display]) -> String {
    fill(tr(template), args.iter().map(|a| a.to_string()))
}

/// Mensagem já montada (erro, aviso, motivo de falha), vinda do motor ou de
/// um plugin. O que o catálogo não conhece sai como veio.
pub fn message(text: &str) -> String {
    if english() {
        to_english(text)
    } else {
        text.to_string()
    }
}

struct Pattern {
    /// Pedaços fixos entre as lacunas (uma lacuna a menos que pedaços).
    fixed: Vec<&'static str>,
    /// Se cada lacuna também é traduzida.
    nested: Vec<bool>,
    english: &'static str,
}

struct Catalog {
    exact: HashMap<&'static str, &'static str>,
    /// Do mais específico para o mais genérico.
    patterns: Vec<Pattern>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut exact = HashMap::new();
    let mut patterns = Vec::new();
    let mut messages = false;
    for line in include_str!("../lang/en.txt").lines() {
        if line.starts_with('[') && line.ends_with(']') {
            messages = line == "[mensagens]";
            continue;
        }
        let Some((pt, en)) = line.split_once(" => ").filter(|_| !line.starts_with('#')) else {
            continue;
        };
        exact.insert(pt, en);
        if messages && pt.contains('{') {
            let (mut fixed, mut nested, mut rest) = (Vec::new(), Vec::new(), pt);
            // Outras chaves no texto são chaves mesmo.
            for (at, _) in pt.match_indices('{') {
                let gap = ["{}", "{*}"].into_iter().find(|g| pt[at..].starts_with(g));
                if let Some(gap) = gap {
                    fixed.push(&rest[..at - (pt.len() - rest.len())]);
                    nested.push(gap == "{*}");
                    rest = &pt[at + gap.len()..];
                }
            }
            if nested.is_empty() {
                continue;
            }
            fixed.push(rest);
            patterns.push(Pattern {
                fixed,
                nested,
                english: en,
            });
        }
    }
    patterns.sort_by_key(|p| std::cmp::Reverse(p.fixed.iter().map(|f| f.len()).sum::<usize>()));
    Catalog { exact, patterns }
});

fn exact(text: &str) -> Option<&'static str> {
    CATALOG.exact.get(text).copied()
}

fn to_english(text: &str) -> String {
    if text.contains('\n') {
        return text.lines().map(to_english).collect::<Vec<_>>().join("\n");
    }
    if let Some(en) = exact(text) {
        return en.to_string();
    }
    for p in &CATALOG.patterns {
        if let Some(gaps) = capture(text, &p.fixed) {
            // "arquivo: motivo" se resolve no padrão "{}: {*}"; uma lacuna no
            // começo não pode engolir o arquivo e um pedaço do motivo.
            if p.fixed[0].is_empty() && !p.nested[0] && gaps[0].contains(": ") {
                continue;
            }
            let parts = gaps.into_iter().zip(&p.nested).map(|(gap, nested)| {
                if *nested {
                    to_english(gap)
                } else {
                    gap.to_string()
                }
            });
            return fill(p.english, parts);
        }
    }
    text.to_string()
}

/// O que ocupa cada lacuna, se o texto tiver os pedaços fixos na ordem.
fn capture<'a>(text: &'a str, fixed: &[&str]) -> Option<Vec<&'a str>> {
    let (first, rest) = fixed.split_first()?;
    let (last, middle) = rest.split_last()?;
    let mut text = text.strip_prefix(first)?.strip_suffix(last)?;
    let mut gaps = Vec::with_capacity(rest.len());
    for piece in middle {
        let (gap, after) = text.split_once(piece)?;
        gaps.push(gap);
        text = after;
    }
    gaps.push(text);
    gaps.iter().all(|g| !g.is_empty()).then_some(gaps)
}

fn fill(template: &str, args: impl Iterator<Item = String>) -> String {
    let mut pieces = template.split("{}");
    let mut out = pieces.next().unwrap_or_default().to_string();
    let mut args = args;
    for piece in pieces {
        out.push_str(&args.next().unwrap_or_default());
        out.push_str(piece);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_system_language() {
        assert!(is_portuguese(Some("pt-BR")));
        assert!(is_portuguese(Some("pt_PT.UTF-8")));
        assert!(!is_portuguese(Some("en-US")));
        assert!(!is_portuguese(Some("es-ES")));
        assert!(!is_portuguese(None));
    }

    #[test]
    fn messages_from_engine_and_plugins() {
        for (pt, en) in [
            ("post removido", "post removed"),
            (
                "expand deve devolver uma lista de URLs ou de { url, name, size, package } (x)",
                "expand must return a list of URLs or of { url, name, size, package } (x)",
            ),
            (
                "o GitHub respondeu HTTP 500",
                "GitHub answered with HTTP 500",
            ),
            (
                "Série: T1.rar: a API do MEGA respondeu HTTP 402",
                "Série: T1.rar: the MEGA API answered with HTTP 402",
            ),
            (
                "Extração pendente de Pacote: espaço insuficiente: precisa de 2,0 GB, há 1,0 GB livres",
                "Extraction pending for Pacote: not enough space: needs 2,0 GB, 1,0 GB free",
            ),
            (
                "x.org não foi encontrado (DNS do sistema: nenhum endereço; DNS seguro: sem resposta)",
                "x.org wasn't found (system DNS: no address; secure DNS: no answer)",
            ),
            ("hoje.zip\npost removido", "hoje.zip\npost removed"),
            ("algo que o catálogo não tem", "algo que o catálogo não tem"),
        ] {
            assert_eq!(to_english(pt), en);
        }
    }

    #[test]
    fn both_sides_have_the_same_gaps() {
        let mut seen = std::collections::HashSet::new();
        for line in include_str!("../lang/en.txt").lines() {
            if line.is_empty() || line.starts_with(['#', '[']) {
                continue;
            }
            let (pt, en) = line.split_once(" => ").expect(line);
            let gaps = |s: &str| s.replace("{*}", "{}").matches("{}").count();
            assert_eq!(gaps(pt), gaps(en), "{line}");
            assert!(seen.insert(pt), "repetido: {line}");
        }
    }

    /// Os erros que os plugins embutidos lançam têm tradução.
    #[test]
    fn plugin_errors_are_translated() {
        let call = regex::Regex::new(
            r#"(?:Error|offline|retryLater|needPassword|password)\((?:[^"`\n]*?)["`]((?:[^"`\\]|\\.)*)["`]( \+)?"#,
        )
        .unwrap();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins");
        let mut missing = Vec::new();
        for f in std::fs::read_dir(dir).unwrap() {
            let js = std::fs::read_to_string(f.unwrap().path()).unwrap_or_default();
            for c in call.captures_iter(&js) {
                let mut text = c[1].replace("\\\"", "\"");
                while let Some((a, b)) = text.split_once("${") {
                    text = format!("{a}X{}", b.split_once('}').unwrap().1);
                }
                if c.get(2).is_some() {
                    text.push('7');
                    if text.contains('(') && !text.contains(')') {
                        text.push(')');
                    }
                }
                let portuguese =
                    text.split(' ').count() > 1 && !text.contains(": ") || !text.is_ascii();
                if portuguese && to_english(&text) == text {
                    missing.push(text);
                }
            }
        }
        assert!(missing.is_empty(), "sem tradução: {missing:#?}");
    }
}
