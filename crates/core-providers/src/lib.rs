#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod asset_matcher;
pub mod direct;
pub mod error;
pub mod github;
pub mod gitlab;
pub mod linux;
pub mod pipeline;
pub mod target;
pub mod windows;

pub use asset_matcher::{select_best_asset, ReleaseAsset};
pub use error::ProviderError;
pub use pipeline::{
    install_pipeline, uninstall_package, PipelineEvent, PipelineOptions,
};
pub use target::InstallTarget;
