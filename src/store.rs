//! On-disk state: config, history, session and logs. Plain text formats, no
//! dependencies — easy to read, robust, and cheap to parse.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// User-tweakable browser settings.
#[derive(Debug, Clone)]
pub struct Config {
    /// Reopen the previous tabs on startup.
    pub restore_session: bool,
    /// Use the GPU for rendering/compositing (needs a restart to change).
    pub hardware_acceleration: bool,
    /// Allow media to play without a user gesture (off keeps background tabs light).
    pub autoplay: bool,
    /// Fully suspend background tabs (max savings) instead of just throttling them.
    pub suspend_background: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            restore_session: true,
            hardware_acceleration: true,
            autoplay: false,
            suspend_background: false,
        }
    }
}

impl Config {
    pub fn set(&mut self, key: &str, value: bool) {
        match key {
            "restore_session" => self.restore_session = value,
            "hardware_acceleration" => self.hardware_acceleration = value,
            "autoplay" => self.autoplay = value,
            "suspend_background" => self.suspend_background = value,
            _ => {}
        }
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn config_path(dir: &Path) -> PathBuf {
    dir.join("config.txt")
}
fn history_path(dir: &Path) -> PathBuf {
    dir.join("history.txt")
}
fn session_path(dir: &Path) -> PathBuf {
    dir.join("session.txt")
}
fn log_path(dir: &Path) -> PathBuf {
    dir.join("voltris.log")
}

/// Profile directory (cookies, cache, config, history…). Created if missing.
pub fn profile_dir() -> PathBuf {
    let base: Option<PathBuf> = {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        }
    };
    let dir = base.unwrap_or_else(std::env::temp_dir).join("Voltris");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

// ----- config -----

pub fn load_config(dir: &Path) -> Config {
    let mut cfg = Config::default();
    if let Ok(text) = std::fs::read_to_string(config_path(dir)) {
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=') {
                cfg.set(key.trim(), value.trim() == "true");
            }
        }
    }
    cfg
}

pub fn save_config(dir: &Path, cfg: &Config) {
    let text = format!(
        "restore_session={}\nhardware_acceleration={}\nautoplay={}\nsuspend_background={}\n",
        cfg.restore_session, cfg.hardware_acceleration, cfg.autoplay, cfg.suspend_background
    );
    let _ = std::fs::write(config_path(dir), text);
}

// ----- history -----

fn sanitize(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

pub fn append_history(dir: &Path, url: &str, title: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(history_path(dir)) {
        let _ = writeln!(f, "{}\t{}\t{}", now_secs(), sanitize(url), sanitize(title));
    }
}

/// Most recent first, capped to `limit` entries. Returns `(secs, url, title)`.
pub fn read_history(dir: &Path, limit: usize) -> Vec<(u64, String, String)> {
    let text = std::fs::read_to_string(history_path(dir)).unwrap_or_default();
    let mut out: Vec<(u64, String, String)> = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let secs = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let url = parts.next().unwrap_or("").to_string();
        let title = parts.next().unwrap_or("").to_string();
        if !url.is_empty() {
            out.push((secs, url, title));
        }
    }
    out.reverse();
    out.truncate(limit);
    out
}

pub fn clear_history(dir: &Path) {
    let _ = File::create(history_path(dir)); // truncate to empty
}

// ----- session -----

pub fn read_session(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(session_path(dir))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

pub fn write_session(dir: &Path, urls: &[String]) {
    let _ = std::fs::write(session_path(dir), urls.join("\n"));
}

// ----- logs -----

pub fn log(dir: &Path, level: &str, msg: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path(dir)) {
        let _ = writeln!(f, "{} [{}] {}", now_secs(), level, sanitize(msg));
    }
}

/// Last `max_lines` log lines, oldest first.
pub fn read_log(dir: &Path, max_lines: usize) -> String {
    let text = std::fs::read_to_string(log_path(dir)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}
