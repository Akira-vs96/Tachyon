use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: Option<u64>,
}

/// Scores and selects the best release asset for the target `os` (`"linux"`/`"windows"`)
/// and `arch` (`"x86_64"`/`"aarch64"`). Skips signature and checksum sidecar files.
pub fn select_best_asset<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<&'a ReleaseAsset> {
    let os_lower = os.to_ascii_lowercase();
    let arch_lower = arch.to_ascii_lowercase();

    let mut best: Option<(i32, &'a ReleaseAsset)> = None;

    for asset in assets {
        let name = asset.name.to_ascii_lowercase();

        // Skip signatures, checksums, source archives, and symbols.
        if is_metadata_or_signature(&name) {
            continue;
        }

        let mut score = 0i32;

        // OS matching
        let matches_os = match os_lower.as_str() {
            "linux" => name.contains("linux") || name.ends_with(".appimage") || name.ends_with(".deb"),
            "windows" => name.contains("windows") || name.contains("win64") || name.contains("msvc") || name.ends_with(".msi") || name.ends_with(".exe"),
            _ => name.contains(&os_lower),
        };
        let wrong_os = match os_lower.as_str() {
            "linux" => name.contains("darwin") || name.contains("macos") || name.contains("windows") || name.contains("win64") || name.ends_with(".exe") || name.ends_with(".msi") || name.ends_with(".dmg"),
            "windows" => name.contains("linux") || name.contains("darwin") || name.contains("macos") || name.ends_with(".deb") || name.ends_with(".rpm") || name.ends_with(".appimage") || name.ends_with(".dmg"),
            _ => false,
        };
        if wrong_os {
            continue;
        }
        if matches_os {
            score += 40;
        } else {
            continue;
        }

        // Architecture matching
        let arch_aliases: &[&str] = match arch_lower.as_str() {
            "x86_64" | "amd64" => &["x86_64", "amd64", "x64", "win64"],
            "aarch64" | "arm64" => &["aarch64", "arm64"],
            _ => &[arch_lower.as_str()],
        };
        let wrong_arch_aliases: &[&str] = match arch_lower.as_str() {
            "x86_64" | "amd64" => &["aarch64", "arm64", "armv7", "i686", "x86-32", "win32"],
            "aarch64" | "arm64" => &["x86_64", "amd64", "x64", "i686", "win32", "win64"],
            _ => &[],
        };

        if wrong_arch_aliases.iter().any(|a| name.contains(a)) {
            continue;
        }
        if arch_aliases.iter().any(|a| name.contains(a)) {
            score += 35;
        }

        // Format preference
        if os_lower == "linux" {
            if name.ends_with(".tar.zst") {
                score += 20;
            } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
                score += 18;
            } else if name.ends_with(".tar.xz") {
                score += 16;
            } else if name.ends_with(".zip") {
                score += 14;
            } else if name.ends_with(".appimage") {
                score += 12;
            } else if name.ends_with(".deb") {
                score += 10;
            }
            if name.contains("musl") {
                score += 3;
            }
        } else if os_lower == "windows" {
            if name.ends_with(".zip") {
                score += 20;
            } else if name.ends_with(".msi") {
                score += 16;
            } else if name.ends_with(".exe") {
                score += 14;
            }
            if name.contains("msvc") {
                score += 3;
            }
        }

        match best {
            None => best = Some((score, asset)),
            Some((best_score, _)) if score > best_score => best = Some((score, asset)),
            _ => {}
        }
    }

    best.map(|(_, asset)| asset)
}

fn is_metadata_or_signature(lower_name: &str) -> bool {
    const SKIP_SUFFIXES: &[&str] = &[
        ".sha256",
        ".sha512",
        ".sha1",
        ".b3sum",
        ".sig",
        ".asc",
        ".sbom",
        ".json",
        ".txt",
        ".md",
        ".pem",
        ".pub",
        ".minisig",
        ".ddeb",
        ".pdb",
    ];
    SKIP_SUFFIXES.iter().any(|s| lower_name.ends_with(s))
        || lower_name.contains("checksums")
        || lower_name.contains("sha256sums")
}
