use std::io;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("csv error: {0}")]
    Csv(#[from] csv::Error),

    #[error("io error: {0}")]
    Io(#[from] io::Error),

    #[error("url error: {0}")]
    Url(#[from] url::ParseError),

    #[error("authentication failed: {0}")]
    Auth(String),

    #[error("unauthorized session")]
    Unauthorized,

    #[error("invalid token format (expected user_id:token)")]
    InvalidToken,

    #[error("family member not found: {0}")]
    MemberNotFound(String),

    #[error("no scale readings returned")]
    NoReadings,
}

pub type Result<T> = std::result::Result<T, Error>;
