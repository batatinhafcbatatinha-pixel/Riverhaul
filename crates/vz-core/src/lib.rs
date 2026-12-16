//! Núcleo do Vazão.
//!
//! Tudo aqui é independente de interface: a UI (Slint), a API e a CLI usam
//! os mesmos tipos e o mesmo barramento de eventos.

pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod fmt;
pub mod model;
pub mod order;
pub mod parts;
pub mod speed;

pub use error::{Error, Result};

use std::path::PathBuf;

/// Pasta de dados do programa (`%APPDATA%\Vazao` no Windows).
pub fn data_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Vazao")
}
