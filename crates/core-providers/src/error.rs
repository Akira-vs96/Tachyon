use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("download error: {0}")]
    Download(#[from] core_downloader::DownloadError),

    #[error("extraction error: {0}")]
    Extract(#[from] core_extractor::ExtractError),

    #[error("state error: {0}")]
    State(#[from] core_state::StateError),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid install target: {0}")]
    InvalidTarget(String),

    #[error("no compatible release asset found for {os}/{arch} in {repo}")]
    NoMatchingAsset {
        repo: String,
        os: String,
        arch: String,
    },

    #[error("missing system tool '{tool}': {hint}")]
    MissingSystemTool { tool: String, hint: String },

    #[error("unsupported operation on current platform: {0}")]
    UnsupportedPlatform(String),

    #[error("package installation failed: {0}")]
    InstallFailed(String),
}
