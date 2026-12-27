use serde::Deserialize;

use crate::asset_matcher::{select_best_asset, ReleaseAsset};
use crate::error::ProviderError;

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ResolvedRelease {
    pub name: String,
    pub version: String,
    pub asset: ReleaseAsset,
    pub provider: String,
}

pub async fn resolve_github_release(
    owner: &str,
    repo: &str,
    tag: Option<&str>,
    os: &str,
    arch: &str,
) -> Result<ResolvedRelease, ProviderError> {
    let url = match tag {
        Some(t) => format!("https://api.github.com/repos/{owner}/{repo}/releases/tags/{t}"),
        None => format!("https://api.github.com/repos/{owner}/{repo}/releases/latest"),
    };

    let client = reqwest::Client::builder()
        .user_agent("Tachyon/0.1")
        .build()?;

    let mut req = client
        .get(&url)
        .header("Accept", "application/vnd.github+json");
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        if !token.trim().is_empty() {
            req = req.bearer_auth(token.trim());
        }
    }

    let release: GhRelease = req.send().await?.error_for_status()?.json().await?;
    let assets: Vec<ReleaseAsset> = release
        .assets
        .into_iter()
        .map(|a| ReleaseAsset {
            name: a.name,
            download_url: a.browser_download_url,
            size: a.size,
        })
        .collect();

    let chosen = select_best_asset(&assets, os, arch)
        .cloned()
        .ok_or_else(|| ProviderError::NoMatchingAsset {
            repo: format!("{owner}/{repo}"),
            os: os.to_string(),
            arch: arch.to_string(),
        })?;

    Ok(ResolvedRelease {
        name: repo.to_string(),
        version: release.tag_name,
        asset: chosen,
        provider: "github".to_string(),
    })
}
