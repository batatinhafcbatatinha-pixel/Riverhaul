//! Espaço em disco.

use std::path::Path;

/// Espaço livre no disco de `dir` (sobe até achar uma pasta que exista).
pub fn free(dir: &Path) -> Option<u64> {
    let mut p = Some(dir);
    while let Some(d) = p {
        if d.exists() {
            return fs2::available_space(d).ok();
        }
        p = d.parent();
    }
    None
}

/// Falta espaço: quanto precisa e quanto tem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortage {
    pub need: u64,
    pub free: u64,
}

impl std::fmt::Display for Shortage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use vz_core::fmt::human_size;
        write!(
            f,
            "espaço insuficiente: precisa de {}, há {} livres",
            human_size(self.need),
            human_size(self.free)
        )
    }
}

/// Bytes necessários: o que falta baixar, vezes `factor` (2 quando o
/// arquivo será extraído no mesmo disco), mais a folga.
pub fn needed(remaining: u64, factor: f64, margin: u64) -> u64 {
    (remaining as f64 * factor.max(1.0)) as u64 + margin
}

/// `Err` se não cabe. Sem como medir (pasta inacessível), deixa passar.
pub fn check(dir: &Path, need: u64) -> Result<(), Shortage> {
    match free(dir) {
        Some(free) if free < need => Err(Shortage { need, free }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_walks_up_and_check_works() {
        let d = tempfile::tempdir().unwrap();
        let deep = d.path().join("nao").join("existe");
        let f = free(&deep).unwrap();
        assert!(f > 0);
        assert!(check(&deep, 1).is_ok());
        let e = check(&deep, u64::MAX).unwrap_err();
        assert_eq!(e.need, u64::MAX);
        assert!(e.to_string().starts_with("espaço insuficiente"));
    }

    #[test]
    fn needed_math() {
        assert_eq!(needed(100, 1.0, 10), 110);
        assert_eq!(needed(100, 2.0, 0), 200);
        assert_eq!(needed(100, 0.5, 0), 100);
    }
}
