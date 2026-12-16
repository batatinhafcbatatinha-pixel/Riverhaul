//! E/S de arquivo: gravação posicional e caminhos auxiliares.

use std::fs::File;
use std::path::{Path, PathBuf};

fn with_suffix(dest: &Path, suffix: &str) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Arquivo em andamento: `nome.ext.vzpart`.
pub fn part_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".vzpart")
}

/// Estado para retomada: `nome.ext.vzpart.json`.
pub fn meta_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".vzpart.json")
}

/// Grava `buf` inteiro na posição `off`, sem mexer no cursor compartilhado
/// (várias conexões gravam no mesmo arquivo ao mesmo tempo).
#[cfg(windows)]
pub fn write_all_at(f: &File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = f.seek_write(buf, off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
pub fn write_all_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, off)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let d = Path::new("x").join("a.part1.rar");
        assert_eq!(part_path(&d), Path::new("x").join("a.part1.rar.vzpart"));
        assert_eq!(
            meta_path(&d),
            Path::new("x").join("a.part1.rar.vzpart.json")
        );
    }

    #[test]
    fn positional_writes_out_of_order() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&p)
            .unwrap();
        f.set_len(6).unwrap();
        write_all_at(&f, b"def", 3).unwrap();
        write_all_at(&f, b"abc", 0).unwrap();
        drop(f);
        assert_eq!(std::fs::read(&p).unwrap(), b"abcdef");
    }
}
