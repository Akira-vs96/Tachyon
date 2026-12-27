use serde::Deserialize;

use crate::asset_matcher::{select_best_asset, ReleaseAsset};
use crate::error::ProviderError;
use crate::github::ResolvedRelease;

#[derive(Debug, Deserialize)]
struct GlRelease {
    tag_name: String,
    assets: GlAssets,
}

#[derive(Debug, Deserialize)]
struct GlAssets {
    links: Vec<GlLink>,
}

#[derive(Debug, Deserialize)]
struct GlLink {
    name: String,
    url: String,
    direct_asset_url: Option<String>,
}

pub async fn resolve_gitlab_release(
    project_path: &str,
    tag: Option<&str>,
    os: &str,
    arch: &str,
) -> Result<ResolvedRelease, ProviderError> {
    let encoded: String = url::form_urlencoded::byte_serialize(project_path.as_bytes()).collect();
    let url = match tag {
        Some(t) => format!("https://gitlab.com/api/v4/projects/{encoded}/releases/{t}"),
        None => format!("https://gitlab.com/api/v4/projects/{encoded}/releases/permalink/latest"),
    };

    let client = reqwest::Client::builder()
        .user_agent("Tachyon/0.1")
        .build()?;

    let mut req = client.get(&url);
    if let Ok(token) = std::env::var("GITLAB_TOKEN") {
        if !token.trim().is_empty() {
            req = req.header("PRIVATE-TOKEN", token.trim());
        }
    }

    let release: GlRelease = req.send().await?.error_for_status()?.json().await?;
    let assets: Vec<ReleaseAsset> = release
        .assets
        .links
        .into_iter()
        .map(|l| ReleaseAsset {
            name: l.name,
            download_url: l.direct_asset_url.unwrap_or(l.url),
            size: None,
        })
        .collect();

    let chosen = select_best_asset(&assets, os, arch)
        .cloned()
        .ok_or_else(|| ProviderError::NoMatchingAsset {
            repo: project_path.to_string(),
            os: os.to_string(),
            arch: arch.to_string(),
        })?;

    let name = project_path
        .rsplit('/')
        .next()
        .unwrap_or(project_path)
        .to_string();

    Ok(ResolvedRelease {
        name,
        version: release.tag_name,
        asset: chosen,
        provider: "gitlab".to_string(),
    })
}
