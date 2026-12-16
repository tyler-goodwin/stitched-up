#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid project JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported project version {0} (this build understands version 1)")]
    Version(u32),
    #[error("{0}")]
    Invalid(String),
    #[error("the project has no stitches")]
    Empty,
    #[error(transparent)]
    Jef(#[from] jef::Error),
}
