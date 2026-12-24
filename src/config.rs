//! Configuration files and persisted state.
//!
//! Every YAML file follows the same rule: a user copy in the config
//! directory overrides the embedded default; a user file that fails to
//! parse is reported and the embedded default is used instead. Parse
//! problems are collected in [`warnings`] so the UI can show them once
//! at startup instead of printing to a terminal nobody watches.
//!
//! Locations:
//! - Linux: `$XDG_CONFIG_HOME/explorer` (default `~/.config/explorer`)
//! - Windows: `%APPDATA%\explorer`

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The per-user config directory (may not exist yet).
pub fn dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("explorer"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home().map(|h| h.join(".config")))
            .map(|d| d.join("explorer"))
    }
}

/// The user's home directory.
pub fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    let var = "USERPROFILE";
    #[cfg(not(windows))]
    let var = "HOME";
    std::env::var_os(var).map(PathBuf::from)
}

/// Path of a user config file (`dir()/name`).
pub fn user_file(name: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(name))
}

static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Record a configuration problem (also echoed to stderr).
pub fn warn(msg: impl Into<String>) {
    let msg = msg.into();
    eprintln!("config: {msg}");
    if let Ok(mut w) = WARNINGS.lock() {
        w.push(msg);
    }
}

/// Drain the collected configuration problems.
pub fn warnings() -> Vec<String> {
    WARNINGS.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default()
}

/// Text of the user file `name`, if present and readable.
pub fn read_user(name: &str) -> Option<(PathBuf, String)> {
    let p = user_file(name)?;
    let text = std::fs::read_to_string(&p).ok()?;
    Some((p, text))
}

/// Parse `name`: the user file when it exists and parses, else the
/// embedded default. A broken embedded default is a build bug.
pub fn load<T: DeserializeOwned>(name: &str, embedded: &str) -> T {
    if let Some((p, text)) = read_user(name) {
        match serde_yaml::from_str::<T>(&text) {
            Ok(v) => return v,
            Err(e) => warn(format!("{}: {e} (using the built-in default)", p.display())),
        }
    }
    match serde_yaml::from_str::<T>(embedded) {
        Ok(v) => v,
        Err(e) => panic!("embedded {name} is invalid: {e}"),
    }
}

/// User text of `name` or the embedded text (for loaders that parse
/// themselves, e.g. the ribbon markup).
pub fn text(name: &str, embedded: &str) -> String {
    read_user(name).map(|(_, t)| t).unwrap_or_else(|| embedded.to_string())
}

// ---------------------------------------------------------------------------
// persisted UI state

const SETTINGS_FILE: &str = "settings.yaml";

/// UI state saved on exit and restored at startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub window_w: f32,
    pub window_h: f32,
    pub maximized: bool,
    pub dark: bool,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub infotips: bool,
    pub view_index: Option<u8>,
    pub sort: String,
    pub sort_asc: bool,
    pub pane: String,
    pub pane_width: Option<f32>,
    pub nav_width: Option<f32>,
    pub self_border: Option<bool>,
    /// Folders pinned to Quick access, in display order.
    pub pinned: Vec<PathBuf>,
    /// Last search queries, newest first.
    pub recent_searches: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window_w: 1152.0,
            window_h: 720.0,
            maximized: false,
            dark: false,
            show_hidden: false,
            show_extensions: true,
            infotips: true,
            view_index: None,
            sort: "name".into(),
            sort_asc: true,
            pane: "none".into(),
            pane_width: None,
            nav_width: None,
            self_border: None,
            pinned: Vec::new(),
            recent_searches: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let Some((p, text)) = read_user(SETTINGS_FILE) else {
            return Self::default();
        };
        serde_yaml::from_str(&text).unwrap_or_else(|e| {
            warn(format!("{}: {e} (settings reset)", p.display()));
            Self::default()
        })
    }

    /// Write atomically (temp file + rename).
    pub fn save(&self) -> Result<(), String> {
        let p = user_file(SETTINGS_FILE).ok_or("no config directory")?;
        write_atomic(&p, &serde_yaml::to_string(self).map_err(|e| e.to_string())?)
    }
}

fn write_atomic(p: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("yaml.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, p).map_err(|e| e.to_string())
}

/// Settings loaded once at startup; read by code without access to the
/// model (window size in `main`, Quick access in the nav pane).
pub fn startup() -> &'static Settings {
    static S: std::sync::OnceLock<Settings> = std::sync::OnceLock::new();
    S.get_or_init(Settings::load)
}

/// Quick access pins, kept in sync by the model (pin / unpin) so the nav
/// pane can read them without a model reference.
static PINNED: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

pub fn pinned() -> Vec<PathBuf> {
    let mut g = PINNED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| startup().pinned.clone()).clone()
}

pub fn set_pinned(p: Vec<PathBuf>) {
    *PINNED.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let s = Settings { dark: true, pinned: vec!["/tmp".into()], ..Default::default() };
        let t = serde_yaml::to_string(&s).unwrap();
        let back: Settings = serde_yaml::from_str(&t).unwrap();
        assert!(back.dark);
        assert_eq!(back.pinned, vec![PathBuf::from("/tmp")]);
    }

    #[test]
    fn missing_keys_use_defaults() {
        let s: Settings = serde_yaml::from_str("dark: true\n").unwrap();
        assert!(s.dark && s.infotips && s.sort_asc);
    }
}
