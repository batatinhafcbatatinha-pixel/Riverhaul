//! Motor de download do Riverhaul.
//!
//! - várias conexões por arquivo, com divisão dinâmica de segmentos;
//! - retomada após pausa ou queda do programa (arquivo `.vzpart.json`);
//! - limite de velocidade global e por download, ajustável ao vivo;
//! - número de conexões fixo ou automático (cresce enquanto a vazão sobe);
//! - novas tentativas com espera crescente; erros permanentes param na hora.

pub mod dns;
mod engine;
mod error;
mod io;
pub mod limiter;
pub mod segments;

pub use engine::{
    Conns, Control, Downloader, Options, Outcome, Progress, Signal, SpaceCheck, Task,
};
pub use error::NetError;
pub use io::{meta_path, part_path};
pub use limiter::RateLimiter;
