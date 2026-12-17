use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_URL: &str = "https://onebox.huawei.com/#teamspaceFile/1/0/24200770";
/// OneBox "Upload" button, as seen on the team-space page (2026-11).
pub const BUILTIN_SELECTORS: &[&str] = &[
    "#fileUpload",
    "#hoverDiv",
    "/html/body/div[3]/div[3]/div[6]/div[1]/div/div[1]/div[9]/div[1]/div[6]/div[4]",
    "text:Upload",
    "text:Carregar",
];
pub const INTERVALS: &[u32] = &[5, 10, 15, 30, 60, 120, 240];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserKind {
    Edge,
    Chrome,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileEntry {
    pub id: u64,
    pub path: PathBuf,
    pub interval_min: u32,
    /// Overrides the default destination when set.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub default_url: String,
    pub browser: BrowserKind,
    /// Show the browser window while uploading (otherwise headless).
    pub visible_browser: bool,
    pub autostart: bool,
    /// Skip a cycle when the file has not changed since the last backup.
    pub skip_unchanged: bool,
    pub paused: bool,
    /// Max seconds to wait for a single upload to finish.
    #[serde(default = "upload_timeout")]
    pub upload_timeout_s: u64,
    /// Extra Upload-button selector (CSS, XPath or text:Label), tried before the built-ins.
    #[serde(default)]
    pub upload_selector: String,
    pub files: Vec<FileEntry>,
}

fn yes() -> bool {
    true
}
fn upload_timeout() -> u64 {
    600
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_url: DEFAULT_URL.into(),
            browser: BrowserKind::Edge,
            visible_browser: false,
            autostart: true,
            skip_unchanged: true,
            paused: false,
            upload_timeout_s: upload_timeout(),
            upload_selector: String::new(),
            files: Vec::new(),
        }
    }
}

impl Config {
    pub fn url_for(&self, e: &FileEntry) -> String {
        match &e.url {
            Some(u) if !u.trim().is_empty() => u.trim().to_string(),
            _ => self.default_url.trim().to_string(),
        }
    }

    /// Upload-button candidates, in the order they are tried.
    pub fn upload_candidates(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        let custom = self.upload_selector.trim();
        if !custom.is_empty() {
            v.push(custom.to_string());
        }
        for s in BUILTIN_SELECTORS {
            if !v.iter().any(|x| x == s) {
                v.push(s.to_string());
            }
        }
        v
    }

    pub fn load() -> Self {
        std::fs::read(config_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = config_path();
        let tmp = p.with_extension("json.tmp");
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }

    pub fn next_id(&self) -> u64 {
        self.files.iter().map(|f| f.id).max().unwrap_or(0) + 1
    }
}

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// %APPDATA%\BackupRobot — settings.
pub fn config_dir() -> PathBuf {
    let d = env_dir("APPDATA").join("BackupRobot");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// %LOCALAPPDATA%\BackupRobot — browser profile + staging copies.
pub fn data_dir() -> PathBuf {
    let d = env_dir("LOCALAPPDATA").join("BackupRobot");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn staging_dir() -> PathBuf {
    let d = data_dir().join("staging");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn staging_for(id: u64) -> PathBuf {
    let d = staging_dir().join(id.to_string());
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn browser_profile_dir() -> PathBuf {
    data_dir().join("browser-profile")
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

pub fn interval_label(min: u32) -> String {
    if min >= 60 && min % 60 == 0 {
        format!("{} h", min / 60)
    } else {
        format!("{min} min")
    }
}
