//! Hashes de arquivo, vários algoritmos numa única leitura.

use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Algo {
    Md5,
    Sha1,
    Sha256,
    Crc32,
}

impl Algo {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
            "md5" => Some(Self::Md5),
            "sha1" => Some(Self::Sha1),
            "sha256" => Some(Self::Sha256),
            "crc32" | "crc" | "sfv" => Some(Self::Crc32),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Crc32 => "crc32",
        }
    }
}

enum State {
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
    Crc32(crc32fast::Hasher),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lê o arquivo uma vez e devolve `(algoritmo, hex minúsculo)` na ordem pedida.
pub fn hash_file(path: &Path, algos: &[Algo]) -> std::io::Result<Vec<(Algo, String)>> {
    let mut states: Vec<State> = algos
        .iter()
        .map(|a| match a {
            Algo::Md5 => State::Md5(Md5::new()),
            Algo::Sha1 => State::Sha1(Sha1::new()),
            Algo::Sha256 => State::Sha256(Sha256::new()),
            Algo::Crc32 => State::Crc32(crc32fast::Hasher::new()),
        })
        .collect();
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for s in &mut states {
            match s {
                State::Md5(h) => h.update(&buf[..n]),
                State::Sha1(h) => h.update(&buf[..n]),
                State::Sha256(h) => h.update(&buf[..n]),
                State::Crc32(h) => h.update(&buf[..n]),
            }
        }
    }
    Ok(algos
        .iter()
        .zip(states)
        .map(|(a, s)| {
            let h = match s {
                State::Md5(h) => hex(&h.finalize()),
                State::Sha1(h) => hex(&h.finalize()),
                State::Sha256(h) => hex(&h.finalize()),
                State::Crc32(h) => format!("{:08x}", h.finalize()),
            };
            (*a, h)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors_in_one_pass() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        std::fs::write(&p, b"abc").unwrap();
        let r = hash_file(&p, &[Algo::Crc32, Algo::Md5, Algo::Sha1, Algo::Sha256]).unwrap();
        assert_eq!(r[0], (Algo::Crc32, "352441c2".into()));
        assert_eq!(r[1], (Algo::Md5, "900150983cd24fb0d6963f7d28e17f72".into()));
        assert_eq!(
            r[2],
            (
                Algo::Sha1,
                "a9993e364706816aba3e25717850c26c9cd0d89d".into()
            )
        );
        assert_eq!(
            r[3].1,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parse_names() {
        assert_eq!(Algo::parse("SHA-256"), Some(Algo::Sha256));
        assert_eq!(Algo::parse("sfv"), Some(Algo::Crc32));
        assert_eq!(Algo::parse("blake3"), None);
        assert_eq!(Algo::parse(Algo::Sha1.name()), Some(Algo::Sha1));
    }
}
