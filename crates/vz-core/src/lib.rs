//! Núcleo do Vazão.
//!
//! Tudo aqui é independente de interface: a UI (Slint), a API e a CLI usam
//! os mesmos tipos e o mesmo barramento de eventos.

pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod fmt;
pub mod log;
pub mod model;
pub mod order;
pub mod parts;
pub mod speed;

pub use error::{Error, Result};

use std::path::PathBuf;

/// Pasta de dados do programa (`%APPDATA%\Vazao` no Windows).
/// A variável `VAZAO_DATA_DIR` troca o local (testes, versão portátil).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("VAZAO_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Vazao")
}
