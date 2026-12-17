use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// VO Change Mgmt of project 56A0NSV, as the user opens it.
pub const PORTAL_URL: &str = "https://isdp-br.huawei.com/sdcloud/portalmgt/index.html?projectNumber=56A0NSV&roleName=ESURVEY-PM#/project/dochq/VOChangeMgmt_HW_proj";
/// Where the site lists finished exports (it opens this page itself after Export).
pub const EXPORT_LIST_URL: &str = "https://isdp-mx.huawei.com/sdcloud/psc/sdcpweb/index.html#/config/task/listexport";

pub const INTERVALS: &[u32] = &[15, 30, 60, 120, 240];
pub const SLA_ME_HOURS: &[u32] = &[4, 8, 12, 24, 48, 72];
pub const SLA_STAGE_HOURS: &[u32] = &[24, 48, 72, 96, 120, 168];
pub const SLA_TOTAL_DAYS: &[u32] = &[10, 15, 20, 25, 30, 45];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserKind {
    Edge,
    Chrome,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub portal_url: String,
    pub browser: BrowserKind,
    /// Show the browser window while checking (otherwise headless).
    pub visible_browser: bool,
    pub autostart: bool,
    pub paused: bool,
    /// Minutes between checks.
    pub interval_min: u32,
    /// Hours a VO may stay with the user before it is late.
    pub sla_me_h: u32,
    /// Hours a VO may stay at any other approval stage before it is late.
    pub sla_stage_h: u32,
    /// Days a VO may take from its first submission to the end before it is late.
    pub sla_total_d: u32,
    /// Delete from the ISDP export list the exports the robot itself created.
    pub delete_exports: bool,
    /// Toast when new VOs arrive with the user or pass their SLA.
    pub notify: bool,
    /// Logged-in user, read from the portal ("Name 50055554" and w3 account). Filled automatically.
    pub me_name: String,
    pub me_w3: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            portal_url: PORTAL_URL.into(),
            browser: BrowserKind::Chrome,
            visible_browser: false,
            autostart: true,
            paused: false,
            interval_min: 60,
            sla_me_h: 24,
            sla_stage_h: 48,
            sla_total_d: 20,
            delete_exports: true,
            notify: true,
            me_name: String::new(),
            me_w3: String::new(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        std::fs::read(config_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        write_atomic(&config_path(), &serde_json::to_vec_pretty(self).unwrap_or_default());
    }

    pub fn portal(&self) -> String {
        let u = self.portal_url.trim();
        if u.is_empty() { PORTAL_URL.to_string() } else { u.to_string() }
    }
}

/// Writes through a temp file so a crash never leaves a half-written file.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> bool {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, path).is_ok()
}

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// %APPDATA%\VOControl — settings and the VO history.
pub fn config_dir() -> PathBuf {
    let d = env_dir("APPDATA").join("VOControl");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// %LOCALAPPDATA%\VOControl — browser profiles, saved session, downloads in transit, diagnostics.
pub fn data_dir() -> PathBuf {
    let d = env_dir("LOCALAPPDATA").join("VOControl");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn history_path() -> PathBuf {
    config_dir().join("historico.json")
}

pub fn downloads_dir() -> PathBuf {
    let d = data_dir().join("downloads");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn diag_dir() -> PathBuf {
    let d = data_dir().join("diagnostico");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn browser_profile_dir(kind: BrowserKind) -> PathBuf {
    data_dir().join(match kind {
        BrowserKind::Edge => "browser-profile-edge",
        BrowserKind::Chrome => "browser-profile-chrome",
    })
}

/// ISDP session cookies, encrypted for this Windows user (DPAPI).
pub fn session_path(kind: BrowserKind) -> PathBuf {
    browser_profile_dir(kind).with_extension("session")
}

pub fn interval_label(min: u32) -> String {
    if min >= 60 && min % 60 == 0 {
        format!("{} h", min / 60)
    } else {
        format!("{min} min")
    }
}

pub fn hours_label(h: u32) -> String {
    if h >= 48 && h % 24 == 0 {
        format!("{} dias", h / 24)
    } else {
        format!("{h} h")
    }
}
