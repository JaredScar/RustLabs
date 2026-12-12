//! Platform directories. Everything the studio writes lives under [`data_dir`].

use std::path::PathBuf;

/// Writable application data. Windows keeps this in `%LOCALAPPDATA%\RustLabs`,
/// Linux follows the XDG base directory specification.
pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("RustLabs")
    }

    #[cfg(target_os = "linux")]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })
            .unwrap_or_else(std::env::temp_dir);
        base.join("RustLabs")
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        std::env::temp_dir().join("RustLabs")
    }
}

/// Where the studio records by default.
pub fn videos_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Videos")
            .join("RustLabs")
    }

    #[cfg(target_os = "linux")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if let Some(dir) = std::env::var_os("XDG_VIDEOS_DIR") {
            return PathBuf::from(dir).join("RustLabs");
        }
        if let Some(dir) = home
            .as_ref()
            .and_then(|home| xdg_user_dir(home, "XDG_VIDEOS_DIR"))
        {
            return dir.join("RustLabs");
        }
        home.unwrap_or_else(std::env::temp_dir)
            .join("Videos")
            .join("RustLabs")
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        std::env::temp_dir().join("RustLabs")
    }
}

#[cfg(target_os = "linux")]
fn xdg_user_dir(home: &std::path::Path, key: &str) -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    for line in text.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix(key) else {
            continue;
        };
        let Some(value) = value.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if let Some(relative) = value.strip_prefix("$HOME/") {
            return Some(home.join(relative));
        }
        if value == "$HOME" {
            return Some(home.to_path_buf());
        }
        if !value.is_empty() {
            return Some(PathBuf::from(value));
        }
    }
    None
}
