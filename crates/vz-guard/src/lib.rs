//! Segurança e integridade dos arquivos baixados.
//!
//! Fluxo usado pelo engine depois que um arquivo termina de baixar (ainda
//! com a extensão `.vzpart`, ou seja, fora do nome final):
//!
//! ```text
//! hash (esperado? confere) → Windows Defender → nome final
//!            └─ problema ─→ _quarentena/ (com o motivo)
//! ```
//!
//! Antes do download: [`space::check`] (espaço livre), duplicados por hash,
//! domínios bloqueados e aviso para executáveis ([`policy`]).

pub mod archive;
pub mod av;
pub mod cipher;
pub mod dupes;
pub mod hash;
pub mod policy;
pub mod quarantine;
pub mod sidecar;
pub mod space;

use std::path::Path;
use vz_core::model::Checksum;

pub use av::{AvResult, Defender, Scanner};
pub use hash::Algo;

/// O que verificar.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub verify_hash: bool,
    pub antivirus: bool,
}

/// Resultado da verificação de um arquivo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// SHA-256 do arquivo (sempre calculado: serve para achar duplicados).
    pub sha256: String,
    /// `Some(ok)` quando havia hash esperado.
    pub hash_ok: Option<bool>,
    pub av: AvResult,
}

impl Verdict {
    /// Motivo para mandar para a quarentena, se houver.
    pub fn problem(&self) -> Option<String> {
        if self.hash_ok == Some(false) {
            return Some("o hash não confere: arquivo corrompido ou alterado".into());
        }
        if let AvResult::Threat(name) = &self.av {
            return Some(if name.is_empty() {
                "o Windows Defender encontrou uma ameaça".into()
            } else {
                format!("o Windows Defender encontrou uma ameaça ({name})")
            });
        }
        None
    }

    /// Resumo curto para a interface ("hash conferido · Defender: limpo").
    pub fn summary(&self) -> String {
        let h = match self.hash_ok {
            Some(true) => "hash conferido",
            Some(false) => "hash não confere",
            None => "sem hash para conferir",
        };
        let a = match &self.av {
            AvResult::Clean => "Defender: limpo",
            AvResult::Threat(_) => "Defender: ameaça",
            AvResult::Unavailable => "Defender indisponível",
            AvResult::Skipped => "antivírus desligado",
        };
        format!("{h} · {a}")
    }
}

/// Verifica `path`. O SHA-256 é sempre calculado; o hash esperado (de
/// qualquer algoritmo) é calculado na mesma leitura do arquivo.
pub fn verify(
    path: &Path,
    expected: Option<&Checksum>,
    opts: Options,
    scanner: &dyn Scanner,
) -> std::io::Result<Verdict> {
    let want = expected
        .filter(|_| opts.verify_hash)
        .and_then(|c| Algo::parse(&c.algo).map(|a| (a, c.hex.to_ascii_lowercase())));
    let mut algos = vec![Algo::Sha256];
    if let Some((a, _)) = &want {
        if *a != Algo::Sha256 {
            algos.push(*a);
        }
    }
    let sums = hash::hash_file(path, &algos)?;
    let get = |a: Algo| sums.iter().find(|(x, _)| *x == a).map(|(_, h)| h.clone());
    let sha256 = get(Algo::Sha256).unwrap_or_default();
    let hash_ok = want.map(|(a, hex)| get(a).is_some_and(|h| h == hex));
    // Arquivo corrompido nem passa pelo antivírus.
    let av = if hash_ok == Some(false) || !opts.antivirus {
        AvResult::Skipped
    } else {
        scanner.scan(path)
    };
    Ok(Verdict {
        sha256,
        hash_ok,
        av,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(AvResult);
    impl Scanner for Fixed {
        fn scan(&self, _: &Path) -> AvResult {
            self.0.clone()
        }
    }

    fn file(dir: &Path) -> std::path::PathBuf {
        let p = dir.join("abc.bin");
        std::fs::write(&p, b"abc").unwrap();
        p
    }

    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn expected_md5_checked_in_same_pass() {
        let d = tempfile::tempdir().unwrap();
        let p = file(d.path());
        let exp = Checksum {
            algo: "MD5".into(),
            hex: "900150983CD24FB0D6963F7D28E17F72".into(),
        };
        let o = Options {
            verify_hash: true,
            antivirus: true,
        };
        let v = verify(&p, Some(&exp), o, &Fixed(AvResult::Clean)).unwrap();
        assert_eq!(v.sha256, ABC_SHA256);
        assert_eq!(v.hash_ok, Some(true));
        assert_eq!(v.av, AvResult::Clean);
        assert!(v.problem().is_none());
    }

    #[test]
    fn bad_hash_skips_antivirus_and_is_problem() {
        let d = tempfile::tempdir().unwrap();
        let p = file(d.path());
        let exp = Checksum {
            algo: "sha1".into(),
            hex: "00".into(),
        };
        let o = Options {
            verify_hash: true,
            antivirus: true,
        };
        let v = verify(&p, Some(&exp), o, &Fixed(AvResult::Threat("x".into()))).unwrap();
        assert_eq!(v.hash_ok, Some(false));
        assert_eq!(v.av, AvResult::Skipped);
        assert!(v.problem().unwrap().contains("hash"));
    }

    #[test]
    fn threat_is_problem_and_options_respected() {
        let d = tempfile::tempdir().unwrap();
        let p = file(d.path());
        let v = verify(
            &p,
            None,
            Options {
                verify_hash: true,
                antivirus: true,
            },
            &Fixed(AvResult::Threat("EICAR".into())),
        )
        .unwrap();
        assert!(v.problem().unwrap().contains("EICAR"));
        let exp = Checksum {
            algo: "md5".into(),
            hex: "00".into(),
        };
        let v = verify(
            &p,
            Some(&exp),
            Options::default(),
            &Fixed(AvResult::Threat("x".into())),
        )
        .unwrap();
        assert_eq!((v.hash_ok, v.av), (None, AvResult::Skipped));
        assert_eq!(v.sha256, ABC_SHA256);
    }

    #[test]
    fn missing_file_is_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(verify(
            &d.path().join("x"),
            None,
            Options::default(),
            &Fixed(AvResult::Clean)
        )
        .is_err());
    }
}
