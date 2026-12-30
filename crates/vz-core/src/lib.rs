//! Núcleo do Riverhaul.
//!
//! Tudo aqui é independente de interface: a UI (Slint), a API e a CLI usam
//! os mesmos tipos e o mesmo barramento de eventos.

pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod fmt;
pub mod lang;
pub mod log;
pub mod model;
pub mod order;
pub mod parts;
pub mod speed;

pub use error::{Error, Result};

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Pasta de dados do programa (`%APPDATA%\Riverhaul` no Windows).
/// A variável `RIVERHAUL_DATA_DIR` troca o local (testes, versão portátil).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RIVERHAUL_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| adopt_old_dir(&dirs::config_dir().unwrap_or_else(|| PathBuf::from("."))))
        .clone()
}

/// Até dezembro de 2026 o programa se chamava Vazão. A pasta antiga ganha o
/// nome novo; se o Windows não deixar (programa aberto), ela segue em uso.
fn adopt_old_dir(base: &Path) -> PathBuf {
    let (old, new) = (base.join("Vazao"), base.join("Riverhaul"));
    if !new.exists() && old.is_dir() && std::fs::rename(&old, &new).is_err() {
        return old;
    }
    new
}

/// O banco dentro da pasta de dados, com o nome antigo já trocado.
pub fn db_path(dir: &Path) -> PathBuf {
    let new = dir.join("riverhaul.db");
    if !new.exists() && dir.join("vazao.db").is_file() {
        // O principal por último: interrompido no meio, a próxima abertura
        // recomeça daqui em vez de criar um banco vazio.
        for ext in ["db-wal", "db-shm", "db"] {
            let old = dir.join(format!("vazao.{ext}"));
            if old.exists() && std::fs::rename(&old, dir.join(format!("riverhaul.{ext}"))).is_err()
            {
                return dir.join("vazao.db");
            }
        }
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_folder_and_database_keep_their_data() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("Vazao");
        std::fs::create_dir(&old).unwrap();
        for (f, text) in [
            ("vazao.db", "dados"),
            ("vazao.db-wal", "wal"),
            ("vault.bin", "c"),
        ] {
            std::fs::write(old.join(f), text).unwrap();
        }
        let dir = adopt_old_dir(base.path());
        assert_eq!(dir, base.path().join("Riverhaul"));
        assert!(!old.exists() && dir.join("vault.bin").exists());
        let db = db_path(&dir);
        assert_eq!(std::fs::read_to_string(&db).unwrap(), "dados");
        assert_eq!(
            std::fs::read_to_string(dir.join("riverhaul.db-wal")).unwrap(),
            "wal"
        );
        // Já trocado: uma pasta antiga que apareça depois não é tocada.
        std::fs::create_dir(&old).unwrap();
        std::fs::write(dir.join("vazao.db"), "outro").unwrap();
        assert_eq!(adopt_old_dir(base.path()), dir);
        assert_eq!(std::fs::read_to_string(db_path(&dir)).unwrap(), "dados");
        assert!(old.exists());
    }
}
