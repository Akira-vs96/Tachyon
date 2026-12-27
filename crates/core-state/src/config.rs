use std::fs;
use std::path::{Path, PathBuf};

use directories::{BaseDirs, ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};

use crate::error::StateError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppConfig {
    pub download_dir: PathBuf,
    pub default_connections: usize,
    pub speed_limit_bps: Option<u64>,
    pub torrent_upload_limit_bps: Option<u64>,
    pub auto_boost_enabled: bool,
    pub auto_boost_threshold_pct: f64,
    pub proxy_port: u16,
    pub clipboard_monitor: bool,
    pub doh_resolvers: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            download_dir: Self::default_download_dir(),
            default_connections: 16,
            speed_limit_bps: None,
            torrent_upload_limit_bps: None,
            auto_boost_enabled: false,
            auto_boost_threshold_pct: 25.0,
            proxy_port: 18080,
            clipboard_monitor: false,
            doh_resolvers: vec![
                "https://1.1.1.1/dns-query".to_string(),
                "https://8.8.8.8/dns-query".to_string(),
                "https://9.9.9.9/dns-query".to_string(),
            ],
        }
    }
}

impl AppConfig {
    pub fn clamped_connections(&self) -> usize {
        self.default_connections.clamp(1, 32)
    }

    pub fn project_dirs() -> Result<ProjectDirs, StateError> {
        ProjectDirs::from("dev", "tachyon", "Tachyon")
            .ok_or_else(|| StateError::Config("unable to resolve platform config directory".into()))
    }

    pub fn default_data_dir() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(base) = BaseDirs::new() {
                return base.data_local_dir().join("Tachyon");
            }
            if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                return PathBuf::from(local_app_data).join("Tachyon");
            }
            std::env::temp_dir().join("Tachyon")
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(base) = BaseDirs::new() {
                return base.data_local_dir().join("tachyon");
            }
            if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
                return PathBuf::from(xdg).join("tachyon");
            }
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("tachyon");
            }
            std::env::temp_dir().join("tachyon")
        }
    }

    pub fn default_download_dir() -> PathBuf {
        UserDirs::new()
            .and_then(|u| u.download_dir().map(Path::to_path_buf))
            .or_else(|| BaseDirs::new().map(|b| b.home_dir().join("Downloads")))
            .unwrap_or_else(|| Self::default_data_dir().join("downloads"))
    }

    pub fn default_log_path() -> PathBuf {
        Self::default_data_dir().join("tachyon.log")
    }

    pub fn default_staging_dir() -> PathBuf {
        Self::default_data_dir().join("staging")
    }

    pub fn default_config_path() -> Result<PathBuf, StateError> {
        Ok(Self::default_data_dir().join("config.json"))
    }

    pub fn default_db_path() -> Result<PathBuf, StateError> {
        Ok(Self::default_data_dir().join("tachyon.db"))
    }

    pub fn default_bin_dir() -> Result<PathBuf, StateError> {
        #[cfg(target_os = "windows")]
        {
            Ok(Self::default_data_dir().join("bin"))
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(base) = BaseDirs::new() {
                return Ok(base.home_dir().join(".local").join("bin"));
            }
            Ok(Self::default_data_dir().join("bin"))
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, StateError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = fs::read_to_string(path)?;
        let mut cfg: Self = serde_json::from_str(&content)?;
        cfg.default_connections = cfg.clamped_connections();
        if cfg.auto_boost_threshold_pct < 0.0 {
            cfg.auto_boost_threshold_pct = 0.0;
        }
        Ok(cfg)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), StateError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut normalized = self.clone();
        normalized.default_connections = normalized.clamped_connections();
        let json = serde_json::to_string_pretty(&normalized)?;
        fs::write(path, json)?;
        Ok(())
    }

    pub fn load_or_default() -> Result<Self, StateError> {
        let path = Self::default_config_path()?;
        Self::load_from(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_clamp() {
        let tmp = std::env::temp_dir().join(format!("tachyon_cfg_test_{}.json", uuid::Uuid::new_v4()));
        let cfg = AppConfig {
            default_connections: 99,
            auto_boost_threshold_pct: 30.0,
            ..Default::default()
        };
        cfg.save_to(&tmp).unwrap();

        let loaded = AppConfig::load_from(&tmp).unwrap();
        assert_eq!(loaded.default_connections, 32);
        assert_eq!(loaded.auto_boost_threshold_pct, 30.0);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn default_paths_are_absolute_and_cwd_independent() {
        let paths = [
            AppConfig::default_data_dir(),
            AppConfig::default_download_dir(),
            AppConfig::default_log_path(),
            AppConfig::default_staging_dir(),
            AppConfig::default_config_path().unwrap(),
            AppConfig::default_db_path().unwrap(),
        ];
        for p in paths {
            assert!(p.is_absolute(), "expected absolute path, got {}", p.display());
            assert_ne!(p, PathBuf::from("."));
        }
    }
}
