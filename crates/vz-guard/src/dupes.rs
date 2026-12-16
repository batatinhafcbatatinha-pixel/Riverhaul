//! Duplicados: trocar uma cópia idêntica por um hardlink para o original.

use std::io;
use std::path::Path;

/// Troca `copy` por um hardlink para `original` (mesmo conteúdo, sem ocupar
/// espaço de novo). Só funciona no mesmo disco e em NTFS/ext4/APFS…; se
/// falhar, `copy` continua intacto.
pub fn replace_with_hardlink(original: &Path, copy: &Path) -> io::Result<()> {
    let name = copy
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = copy.with_file_name(format!("{name}.vzlink"));
    let _ = std::fs::remove_file(&tmp);
    std::fs::hard_link(original, &tmp)?;
    // `rename` substitui o arquivo existente (no Windows também).
    std::fs::rename(&tmp, copy).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_becomes_link_to_original() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a.bin"), d.path().join("b.bin"));
        std::fs::write(&a, b"igual").unwrap();
        std::fs::write(&b, b"igual").unwrap();
        replace_with_hardlink(&a, &b).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"igual");
        // Mesmo arquivo: escrever por um nome aparece pelo outro.
        std::fs::write(&a, b"mudou").unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"mudou");
        assert!(!d.path().join("b.bin.vzlink").exists());
    }

    #[test]
    fn failure_keeps_the_copy() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("b.bin");
        std::fs::write(&b, b"x").unwrap();
        assert!(replace_with_hardlink(&d.path().join("nao-existe"), &b).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"x");
    }
}
