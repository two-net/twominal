//! Per-user locations (SI-10).
//!
//! The settings file lives in the XDG configuration directory, where terminal users look for a
//! file to edit by hand, or on Windows in the roaming application data. History and app state
//! are data, kept in the app's data directory (`~/Library/Application Support/<identifier>` on
//! macOS).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Where the settings file lives: `$XDG_CONFIG_HOME/twominal`, else `~/.config/twominal`, or on
/// Windows `%APPDATA%\\twominal`.
pub fn config_dir() -> PathBuf {
    config_dir_from(std::env::var_os("XDG_CONFIG_HOME"), &default_config_home())
}

#[cfg(unix)]
fn default_config_home() -> PathBuf {
    super::home_dir().join(".config")
}

#[cfg(windows)]
fn default_config_home() -> PathBuf {
    known_dir("APPDATA", r"AppData\Roaming")
}

fn config_dir_from(xdg_config_home: Option<OsString>, default: &Path) -> PathBuf {
    // The XDG spec says to ignore relative values.
    xdg_config_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| default.to_owned())
        .join("twominal")
}

/// The folder Windows names in the variable `var`, else its usual place in the user's profile.
#[cfg(windows)]
fn known_dir(var: &str, in_profile: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| super::home_dir().join(in_profile))
}

/// Where the app keeps its data, such as the history and app state: `~/Library/Application
/// Support/<identifier>`.
#[cfg(target_os = "macos")]
pub fn data_dir(identifier: &str) -> PathBuf {
    super::home_dir()
        .join("Library/Application Support")
        .join(identifier)
}

/// Where the app keeps its data, such as the history and app state: `$XDG_DATA_HOME/<identifier>`,
/// else `~/.local/share/<identifier>`.
#[cfg(target_os = "linux")]
pub fn data_dir(identifier: &str) -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| super::home_dir().join(".local/share"))
        .join(identifier)
}

/// Where crash reports are kept (REL-05): `~/Library/Logs/Twominal`, where Console lists them.
#[cfg(target_os = "macos")]
pub fn logs_dir() -> PathBuf {
    super::home_dir().join("Library/Logs/Twominal")
}

/// Where crash reports are kept (REL-05): `$XDG_STATE_HOME/twominal/logs`, else
/// `~/.local/state/twominal/logs`.
#[cfg(target_os = "linux")]
pub fn logs_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| super::home_dir().join(".local/state"))
        .join("twominal/logs")
}

/// Where the app keeps its data, such as the history and app state: `%APPDATA%\\<identifier>`,
/// which roams with the user's profile.
#[cfg(windows)]
pub fn data_dir(identifier: &str) -> PathBuf {
    known_dir("APPDATA", r"AppData\Roaming").join(identifier)
}

/// Where crash reports are kept (REL-05): `%LOCALAPPDATA%\\Twominal\\Logs`, on this computer only.
#[cfg(windows)]
pub fn logs_dir() -> PathBuf {
    known_dir("LOCALAPPDATA", r"AppData\Local").join(r"Twominal\Logs")
}

/// Expands a leading `~` to `home`. `~user` is left alone.
pub fn expand_tilde(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home.to_owned(),
        Some(rest) if rest.starts_with(std::path::is_separator) => {
            home.join(rest.trim_start_matches(std::path::is_separator))
        }
        _ => PathBuf::from(path),
    }
}

/// Where `path`, an argument as typed, leads from `cwd`.
pub fn resolve(path: &str, cwd: &Path, home: &Path) -> PathBuf {
    cwd.join(expand_tilde(path, home))
}

/// `/Users/me/src` → `~/src`, `/Users/me` → `~`; other paths are unchanged.
pub fn shorten_home(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if home != Path::new("/") => {
            if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~/{}", rest.display())
            }
        }
        _ => path.display().to_string(),
    }
}

/// The directories of a `PATH` value, in order.
pub fn split_paths(path_env: &str) -> Vec<PathBuf> {
    std::env::split_paths(path_env).collect()
}

/// The directory for temporary files.
pub fn temp_dir() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn config_dir_honours_absolute_xdg_config_home() {
        let home = Path::new("/Users/me/.config");
        assert_eq!(
            config_dir_from(Some("/cfg".into()), home),
            Path::new("/cfg/twominal")
        );
        assert_eq!(
            config_dir_from(Some("relative".into()), home),
            Path::new("/Users/me/.config/twominal")
        );
        assert_eq!(
            config_dir_from(None, home),
            Path::new("/Users/me/.config/twominal")
        );
        assert!(config_dir().ends_with("twominal"));
    }

    #[test]
    fn tilde_expands_to_home_only() {
        let home = Path::new("/Users/me");
        assert_eq!(expand_tilde("~", home), Path::new("/Users/me"));
        assert_eq!(expand_tilde("~/src", home), Path::new("/Users/me/src"));
        assert_eq!(expand_tilde("~other/src", home), Path::new("~other/src"));
        assert_eq!(expand_tilde("src/~", home), Path::new("src/~"));
    }
}
