use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetBoostError {
    #[error("Cloudflare WARP CLI ('warp-cli') not installed: {hint}")]
    WarpNotInstalled { hint: String },

    #[error("command '{program}' failed: {message}")]
    CommandFailed { program: String, message: String },

    #[error("route benchmark failed: {0}")]
    BenchmarkFailed(String),

    #[error("local proxy error: {0}")]
    ProxyError(String),

    #[error("process not found: {0}")]
    ProcessNotFound(String),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("invalid URL: {0}")]
    InvalidUrl(#[from] url::ParseError),

    #[error("DNS stalled after WARP state change: {warning}")]
    DnsStalled { warning: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
