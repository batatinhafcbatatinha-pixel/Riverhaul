//! Plugins que vêm com o programa (os arquivos de `plugins/` do repositório,
//! embutidos pelo `build.rs`). Um arquivo com o mesmo `id` na pasta de
//! plugins do usuário os substitui.

include!(concat!(env!("OUT_DIR"), "/builtin_sources.rs"));

#[cfg(test)]
mod tests;
