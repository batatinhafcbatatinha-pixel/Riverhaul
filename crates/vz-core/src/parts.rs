//! Agrupa arquivos que formam um mesmo conteúdo: RAR/7z/ZIP em partes,
//! discos múltiplos, cue+bin, faixas. Usado para montar pacotes no coletor.

use regex::Regex;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Um grupo: rótulo legível + índices dos arquivos na lista de entrada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub label: String,
    pub members: Vec<usize>,
    pub total: u64,
}

struct Res {
    multipart: Vec<Regex>,
    ext: Regex,
    disc: Regex,
    disc_tail: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        multipart: vec![
            Regex::new(r"(?i)^(.*)\.part\d+\.rar$").unwrap(),
            Regex::new(r"(?i)^(.*)\.(?:7z|zip|rar|iso|bin)\.\d{3}$").unwrap(),
            Regex::new(r"(?i)^(.*)\.\d{3}$").unwrap(),
            Regex::new(r"(?i)^(.*)\.[rz]\d{2}$").unwrap(),
        ],
        ext: Regex::new(r"^(.+)\.[A-Za-z0-9]{1,5}$").unwrap(),
        disc: Regex::new(r"(?i)\s*[\(\[]\s*(?:disc|disk|cd|track)\s*\d+(?:\s*of\s*\d+)?\s*[\)\]]")
            .unwrap(),
        disc_tail: Regex::new(r"(?i)[\s_-]*(?:disc|disk|cd)[\s_-]*\d+$").unwrap(),
    })
}

/// Nome-base do conteúdo a que o arquivo pertence (mantém a caixa original).
pub fn base_name(name: &str) -> String {
    let r = res();
    let (dir, file) = match name.rfind('/') {
        Some(i) => (&name[..=i], &name[i + 1..]),
        None => ("", name),
    };
    let mut s = file.to_string();
    let mut stripped = false;
    for re in &r.multipart {
        if let Some(c) = re.captures(&s) {
            s = c[1].to_string();
            stripped = true;
            break;
        }
    }
    if !stripped {
        if let Some(c) = r.ext.captures(&s) {
            s = c[1].to_string();
        }
    }
    s = r.disc.replace_all(&s, "").to_string();
    s = r.disc_tail.replace(&s, "").to_string();
    let s = s.trim();
    let s = if s.is_empty() { file } else { s };
    format!("{dir}{s}")
}

/// Agrupa `(nome, tamanho)`. Grupos saem em ordem alfabética do rótulo;
/// membros, na ordem alfabética do nome.
pub fn group<S: AsRef<str>>(files: &[(S, u64)]) -> Vec<Group> {
    let mut map: BTreeMap<String, Group> = BTreeMap::new();
    for (i, (name, size)) in files.iter().enumerate() {
        let label = base_name(name.as_ref());
        let g = map.entry(label.to_lowercase()).or_insert_with(|| Group {
            label,
            members: Vec::new(),
            total: 0,
        });
        g.total += size;
        g.members.push(i);
    }
    let mut out: Vec<Group> = map.into_values().collect();
    for g in &mut out {
        g.members
            .sort_by(|&a, &b| files[a].0.as_ref().cmp(files[b].0.as_ref()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(names: &[&str]) -> Vec<(String, usize)> {
        let files: Vec<_> = names.iter().map(|n| (*n, 1)).collect();
        group(&files)
            .into_iter()
            .map(|g| (g.label, g.members.len()))
            .collect()
    }

    #[test]
    fn rar_parts() {
        assert_eq!(
            labels(&["g.part1.rar", "g.part2.rar", "g.part10.rar"]),
            vec![("g".into(), 3)]
        );
    }

    #[test]
    fn numbered_parts() {
        assert_eq!(labels(&["x.001", "x.002"]), vec![("x".into(), 2)]);
        assert_eq!(labels(&["x.7z.001", "x.7z.002"]), vec![("x".into(), 2)]);
    }

    #[test]
    fn old_style_rar() {
        assert_eq!(labels(&["x.rar", "x.r00", "x.r01"]), vec![("x".into(), 3)]);
    }

    #[test]
    fn discs_and_cue_bin() {
        assert_eq!(
            labels(&["Filme (Disc 1).iso", "Filme (Disc 2).iso"]),
            vec![("Filme".into(), 2)]
        );
        assert_eq!(
            labels(&[
                "J (Disc 1).cue",
                "J (Disc 1).bin",
                "J (Disc 2) (Track 02).bin",
                "J CD2.iso"
            ]),
            vec![("J".into(), 4)]
        );
    }

    #[test]
    fn separate_stay_separate() {
        assert_eq!(
            labels(&["a.zip", "b.zip"]),
            vec![("a".into(), 1), ("b".into(), 1)]
        );
    }

    #[test]
    fn members_sorted_and_totals() {
        let g = group(&[("a.part2.rar", 5), ("a.part1.rar", 10)]);
        assert_eq!(g[0].total, 15);
        assert_eq!(g[0].members, vec![1, 0]);
    }
}
