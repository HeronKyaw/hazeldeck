use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use thiserror::Error;
use tracing::{info, warn};
use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::PCWSTR;

use super::schema::{Config, FileIndexProvider, SchemaError};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to resolve Windows known folder: {0}")]
    KnownFolder(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("TOML parse error: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("TOML serialize error: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("schema validation error: {0}")]
    Schema(#[from] SchemaError),
    #[error("atomic replace failed for {path}: {source}")]
    AtomicReplace {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
}

#[derive(Debug, Clone)]
pub struct ConfigPaths {
    #[allow(dead_code)]
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub log_dir: PathBuf,
}

impl ConfigPaths {
    pub fn resolve() -> Result<Self, ConfigError> {
        let roaming = known_folder_path(&FOLDERID_RoamingAppData)?;
        let local = known_folder_path(&FOLDERID_LocalAppData)?;

        let config_dir = roaming.join("HazelDeck");
        let config_file = config_dir.join("config.toml");
        let log_dir = local.join("HazelDeck").join("logs");

        Ok(Self {
            config_dir,
            config_file,
            log_dir,
        })
    }
}

fn known_folder_path(folder_id: &windows::core::GUID) -> Result<PathBuf, ConfigError> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None)
            .map_err(|e| ConfigError::KnownFolder(e.to_string()))?;
        let s = pwstr
            .to_string()
            .map_err(|e| ConfigError::KnownFolder(e.to_string()))?;
        CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
        Ok(PathBuf::from(s))
    }
}

pub fn load_or_create(path: &Path) -> Result<Config, ConfigError> {
    if !path.exists() {
        // Fallback migration: if a legacy AquaDock config exists beside the new HazelDeck dir,
        // load and migrate it so existing dev/user configs are preserved.
        if let Some(legacy_path) = legacy_config_path(path) {
            if legacy_path.exists() {
                match load_from_path(&legacy_path) {
                    Ok(mut migrated) => {
                        // Upgrade legacy default FluentNative preset to HazelDeck Signature
                        // so migrated users immediately get the warm hazelnut-amber theme.
                        if migrated.theme.preset == super::schema::ThemePreset::FluentNative
                            && migrated.theme.accent_override.is_none()
                        {
                            migrated.theme.preset = super::schema::ThemePreset::HazelDeck;
                        }
                        if let Err(err) = write_atomic(path, &migrated) {
                            warn!(
                                from = %legacy_path.display(),
                                to = %path.display(),
                                error = %err,
                                "loaded legacy config but failed to persist migrated copy"
                            );
                        } else {
                            info!(
                                from = %legacy_path.display(),
                                to = %path.display(),
                                "migrated legacy config.toml to HazelDeck"
                            );
                        }
                        return Ok(migrated);
                    }
                    Err(err) => {
                        warn!(
                            path = %legacy_path.display(),
                            error = %err,
                            "legacy config found but could not be parsed; creating fresh default"
                        );
                    }
                }
            }
        }

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let default_cfg = Config::default();
        write_atomic(path, &default_cfg)?;
        info!(path = %path.display(), "created default config.toml");
        return Ok(default_cfg);
    }

    load_from_path(path)
}

fn legacy_config_path(new_path: &Path) -> Option<PathBuf> {
    let parent = new_path.parent()?;
    if !parent
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("HazelDeck"))
    {
        return None;
    }
    let root = parent.parent()?;
    let file_name = new_path.file_name()?;
    Some(root.join("AquaDock").join(file_name))
}

pub fn load_from_path(path: &Path) -> Result<Config, ConfigError> {
    let raw = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut cfg: Config = toml::from_str(&raw)?;
    cfg.validate_and_normalize()?;
    if cfg.search.file_index.provider == FileIndexProvider::WindowsSearch {
        warn!(
            "search.file_index.provider = \"windows_search\" is not yet implemented; falling back to builtin indexer"
        );
    }
    Ok(cfg)
}

/// Atomically persists `config.toml` via temp file + fsync + `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
pub fn write_atomic(path: &Path, cfg: &Config) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let serialized = toml::to_string_pretty(cfg)?;
    let tmp_path = path.with_extension("toml.tmp");

    {
        let mut f = File::create(&tmp_path).map_err(|source| ConfigError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        f.write_all(serialized.as_bytes())
            .map_err(|source| ConfigError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        f.sync_all().map_err(|source| ConfigError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    }

    let src_w = to_wide_null(tmp_path.as_os_str());
    let dst_w = to_wide_null(path.as_os_str());
    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING,
        )
        .map_err(|source| ConfigError::AtomicReplace {
            path: path.to_path_buf(),
            source,
        })?;
    }

    Ok(())
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_and_reload_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "hazeldeck_cfg_test_{}",
            std::process::id()
        ));
        let path = dir.join("config.toml");

        let mut cfg = Config::default();
        cfg.hud.timeout_ms = 2100;
        write_atomic(&path, &cfg).expect("atomic write should succeed");

        let loaded = load_from_path(&path).expect("reload should succeed");
        assert_eq!(loaded.hud.timeout_ms, 2100);

        // Corrupt write should error cleanly without panicking.
        fs::write(&path, "not valid = [toml").unwrap();
        assert!(load_from_path(&path).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
