use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("erro de E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("erro no banco de dados: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("configuração inválida: {0}")]
    ConfigParse(#[from] toml::de::Error),
    #[error("não foi possível salvar a configuração: {0}")]
    ConfigWrite(#[from] toml::ser::Error),
    #[error("JSON inválido: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0} não encontrado")]
    NotFound(String),
}

pub type Result<T> = std::result::Result<T, Error>;
