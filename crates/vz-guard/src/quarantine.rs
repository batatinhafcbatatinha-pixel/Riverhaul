//! Quarentena: arquivos reprovados saem da pasta de destino, com o motivo
//! registrado num `.txt` ao lado.

use std::path::{Path, PathBuf};

/// Caminho livre: `nome.ext`, `nome (1).ext`, `nome (2).ext`…
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("sempre há um nome livre")
}

/// Move `file` para `qdir` com o nome `name` e grava o motivo.
pub fn quarantine(file: &Path, qdir: &Path, name: &str, reason: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(qdir)?;
    let dest = unique_path(qdir, name);
    if std::fs::rename(file, &dest).is_err() {
        // Outro disco: copia e apaga.
        std::fs::copy(file, &dest)?;
        std::fs::remove_file(file)?;
    }
    let mut note = dest.as_os_str().to_owned();
    note.push(".motivo.txt");
    let _ = std::fs::write(PathBuf::from(note), format!("{reason}\n"));
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(unique_path(d.path(), "a.zip"), d.path().join("a.zip"));
        std::fs::write(d.path().join("a.zip"), b"").unwrap();
        assert_eq!(unique_path(d.path(), "a.zip"), d.path().join("a (1).zip"));
        std::fs::write(d.path().join("a (1).zip"), b"").unwrap();
        assert_eq!(unique_path(d.path(), "a.zip"), d.path().join("a (2).zip"));
        std::fs::write(d.path().join("LEIAME"), b"").unwrap();
        assert_eq!(unique_path(d.path(), "LEIAME"), d.path().join("LEIAME (1)"));
    }

    #[test]
    fn moves_and_records_reason() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.vzpart");
        std::fs::write(&f, b"ruim").unwrap();
        let q = d.path().join("_quarentena");
        let dest = quarantine(&f, &q, "x.exe", "ameaça").unwrap();
        assert!(!f.exists());
        assert_eq!(dest, q.join("x.exe"));
        assert_eq!(
            std::fs::read_to_string(q.join("x.exe.motivo.txt")).unwrap(),
            "ameaça\n"
        );
    }
}
