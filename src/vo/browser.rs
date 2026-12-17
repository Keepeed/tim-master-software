//! Drives the robot's own Edge/Chrome profile through the DevTools protocol.
//! Real mouse and keyboard events, network-confirmed waits, controlled downloads,
//! and the ISDP session cookies kept between runs (encrypted with DPAPI).

use crate::vo::cdp::Cdp;
use crate::vo::config::{browser_profile_dir, diag_dir, session_path, BrowserKind};
use crate::vo::sys::{self, BROWSER_PID};
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Step trace for the `vo check-test` diagnostics (stderr; invisible in normal use).
/// On with [`set_trace`] or the `VOCONTROL_TRACE` environment variable.
static TRACE: AtomicBool = AtomicBool::new(false);

pub fn set_trace(on: bool) {
    TRACE.store(on, Ordering::Relaxed);
}

/// Cheap check, so callers can skip building the message.
pub fn tracing() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    TRACE.load(Ordering::Relaxed) || *ENV.get_or_init(|| std::env::var_os("VOCONTROL_TRACE").is_some())
}

pub fn trace(msg: &str) {
    if tracing() {
        eprintln!("[{}] {msg}", sys::hms(sys::unix_now()));
    }
}

pub fn find_browser(kind: BrowserKind) -> Option<PathBuf> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| "C:\\Program Files (x86)".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let candidates: Vec<PathBuf> = match kind {
        BrowserKind::Edge => vec![
            format!("{pf86}\\Microsoft\\Edge\\Application\\msedge.exe").into(),
            format!("{pf}\\Microsoft\\Edge\\Application\\msedge.exe").into(),
        ],
        BrowserKind::Chrome => vec![
            format!("{pf}\\Google\\Chrome\\Application\\chrome.exe").into(),
            format!("{pf86}\\Google\\Chrome\\Application\\chrome.exe").into(),
            format!("{local}\\Google\\Chrome\\Application\\chrome.exe").into(),
        ],
    };
    candidates.into_iter().find(|p| p.exists())
}

/// Puts the browser in a kill-on-close job: if the app exits or crashes, Windows ends
/// the robot's browser and every process it spawned. No orphans.
pub(crate) fn bind_to_app(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::*;
    static JOB: OnceLock<isize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        job.0 as isize
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle() as _));
        }
    }
}

/// Windows sometimes starts the app with `__COMPAT_LAYER` set (e.g. "DetectorsAppHealth").
/// A browser that inherits it closes and reopens itself without it, so the app loses the
/// process it launched: the login window looks closed at once and a robot browser is left over.
pub const COMPAT_ENV: &str = "__COMPAT_LAYER";

/// A robot browser still running on this profile (lost by the app, see `COMPAT_ENV`) keeps the
/// profile locked: a new one would only hand its arguments over to it and exit. Asks it to
/// close through its own DevTools port. Only ever touches the robot's own profile.
pub fn close_stale(profile: &Path) {
    let lock = profile.join("lockfile");
    // The browser holds the lockfile open while it runs; a free or missing one means none is.
    if !lock.exists() || std::fs::remove_file(&lock).is_ok() {
        return;
    }
    let ws = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok().and_then(|s| {
        let mut l = s.lines();
        Some(format!("ws://127.0.0.1:{}{}", l.next()?.trim(), l.next()?.trim()))
    });
    let Some(Ok(mut cdp)) = ws.map(|w| Cdp::connect(&w)) else {
        trace("perfil do robô em uso por um navegador sem DevTools");
        return;
    };
    trace("navegador antigo do robô ainda aberto: fechando");
    let _ = cdp.call(None, "Browser.close", json!({}));
    drop(cdp);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(250));
        if !lock.exists() || std::fs::remove_file(&lock).is_ok() {
            return;
        }
    }
}

pub fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split(['/', '#', '?']).next().unwrap_or("").to_lowercase()
}

pub struct Browser {
    child: Child,
    pub cdp: Cdp,
    /// Session of the tab the helpers act on.
    pub sid: String,
    /// Target id of the main tab.
    pub main_target: String,
    main_sid: String,
    kind: BrowserKind,
    pub headless: bool,
    /// Site notices closed during this run (for the activity log).
    pub notices: Vec<String>,
}

impl Browser {
    pub fn launch(kind: BrowserKind, headless: bool) -> Result<Self, String> {
        let exe = find_browser(kind).ok_or_else(|| {
            format!(
                "{} não encontrado neste computador.",
                match kind {
                    BrowserKind::Edge => "Microsoft Edge",
                    BrowserKind::Chrome => "Google Chrome",
                }
            )
        })?;
        let profile = browser_profile_dir(kind);
        let _ = std::fs::create_dir_all(&profile);
        close_stale(&profile);
        let port_file = profile.join("DevToolsActivePort");
        let _ = std::fs::remove_file(&port_file);
        let mut cmd = Command::new(exe);
        cmd.env_remove(COMPAT_ENV);
        cmd.arg(format!("--user-data-dir={}", profile.display())).args([
            "--no-first-run",
            "--no-default-browser-check",
            "--hide-crash-restore-bubble",
            "--disable-features=Translate,msEdgeSidebarV2,msUndersideButton",
            "--remote-debugging-port=0",
            "--disable-background-timer-throttling",
            "--disable-renderer-backgrounding",
            "--disable-backgrounding-occluded-windows",
            "--window-size=1500,950",
        ]);
        if headless {
            cmd.arg("--headless=new");
        }
        cmd.arg("about:blank").creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().map_err(|e| format!("Falha ao iniciar o navegador: {e}"))?;
        bind_to_app(&child);
        BROWSER_PID.store(child.id(), Ordering::SeqCst);

        let deadline = Instant::now() + Duration::from_secs(25);
        let ws = loop {
            if let Ok(s) = std::fs::read_to_string(&port_file) {
                let mut lines = s.lines();
                if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                    break format!("ws://127.0.0.1:{}{}", port.trim(), path.trim());
                }
            }
            if let Ok(Some(_)) = child.try_wait() {
                BROWSER_PID.store(0, Ordering::SeqCst);
                return Err("O navegador do robô fechou ao iniciar. Se uma janela dele estiver aberta, feche-a.".into());
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                BROWSER_PID.store(0, Ordering::SeqCst);
                return Err("O navegador não respondeu ao iniciar.".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };

        let mut cdp = Cdp::connect(&ws)?;
        let targets = cdp.call(None, "Target.getTargets", json!({}))?;
        let existing = targets["targetInfos"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["type"] == "page"))
            .and_then(|t| t["targetId"].as_str().map(String::from));
        let target = match existing {
            Some(t) => t,
            None => cdp.call(None, "Target.createTarget", json!({ "url": "about:blank" }))?["targetId"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        };
        let mut b = Browser {
            child,
            cdp,
            sid: String::new(),
            main_target: target.clone(),
            main_sid: String::new(),
            kind,
            headless,
            notices: Vec::new(),
        };
        b.sid = b.attach(&target)?;
        b.main_sid = b.sid.clone();
        b.restore_session();
        Ok(b)
    }

    /// Attaches to a tab and readies it (events, focus, user agent). Returns its session id.
    fn attach(&mut self, target: &str) -> Result<String, String> {
        let sid = self.cdp.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true }))?["sessionId"]
            .as_str()
            .ok_or("Não foi possível controlar a aba do navegador.")?
            .to_string();
        let s = Some(sid.as_str());
        self.cdp.call(s, "Page.enable", json!({}))?;
        self.cdp.call(s, "Network.enable", json!({}))?;
        // Behave as focused even behind other windows or headless.
        let _ = self.cdp.call(s, "Emulation.setFocusEmulationEnabled", json!({ "enabled": true }));
        if self.headless {
            // Some SSO pages refuse "HeadlessChrome" user agents.
            if let Ok(v) = self.cdp.call(None, "Browser.getVersion", json!({})) {
                if let Some(ua) = v["userAgent"].as_str() {
                    let ua = ua.replace("HeadlessChrome", "Chrome");
                    let _ = self.cdp.call(s, "Network.setUserAgentOverride", json!({ "userAgent": ua }));
                }
            }
        }
        Ok(sid)
    }

    /// Opens a second tab and makes it the one the helpers act on.
    pub fn open_tab(&mut self, url: &str) -> Result<String, String> {
        let target = self.cdp.call(None, "Target.createTarget", json!({ "url": url }))?["targetId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        self.sid = self.attach(&target)?;
        Ok(target)
    }

    pub fn close_tab(&mut self, target: &str) {
        let _ = self.cdp.call(None, "Target.closeTarget", json!({ "targetId": target }));
        self.sid = self.main_sid.clone();
    }

    /// Closes tabs the site opened by itself (Export opens the export list in a new window).
    pub fn close_popups(&mut self) -> Option<String> {
        let mut url = None;
        if let Ok(t) = self.cdp.call(None, "Target.getTargets", json!({})) {
            for info in t["targetInfos"].as_array().cloned().unwrap_or_default() {
                if info["type"] == "page" && info["openerId"].as_str() == Some(self.main_target.as_str()) {
                    url = info["url"].as_str().map(String::from).filter(|u| !u.is_empty()).or(url);
                    let _ = self.cdp.call(None, "Target.closeTarget", json!({ "targetId": info["targetId"] }));
                }
            }
        }
        url
    }

    pub fn alive(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(Some(_)))
    }

    // ---------- session cookies ----------

    fn restore_session(&mut self) {
        let Some(bytes) = std::fs::read(session_path(self.kind)).ok().and_then(|b| sys::unprotect(&b)) else { return };
        let Ok(list) = serde_json::from_slice::<Vec<Value>>(&bytes) else { return };
        let now = sys::unix_now() as f64;
        let keep = ["name", "value", "domain", "path", "secure", "httpOnly", "sameSite", "expires"];
        let cookies: Vec<Value> = list
            .into_iter()
            .filter(|c| {
                let exp = c["expires"].as_f64().unwrap_or(-1.0);
                exp <= 0.0 || exp > now
            })
            .map(|c| {
                let mut o = serde_json::Map::new();
                for k in keep {
                    if let Some(v) = c.get(k) {
                        if !(k == "expires" && v.as_f64().unwrap_or(-1.0) <= 0.0) {
                            o.insert(k.into(), v.clone());
                        }
                    }
                }
                Value::Object(o)
            })
            .collect();
        if !cookies.is_empty() {
            let n = cookies.len();
            match self.cdp.call(None, "Storage.setCookies", json!({ "cookies": cookies })) {
                Ok(_) => trace(&format!("sessao restaurada ({n} cookies)")),
                Err(e) => trace(&format!("falha ao restaurar sessao: {e}")),
            }
        }
    }

    /// Saves the Huawei SSO/ISDP cookies (most are session cookies the browser drops on close).
    pub fn save_session(&mut self) {
        let Ok(r) = self.cdp.call(None, "Storage.getCookies", json!({})) else { return };
        let list: Vec<Value> = r["cookies"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c["domain"].as_str().is_some_and(|d| d.ends_with("huawei.com")))
            .collect();
        if list.is_empty() {
            return;
        }
        if let Some(enc) = serde_json::to_vec(&list).ok().and_then(|j| sys::protect(&j)) {
            crate::vo::config::write_atomic(&session_path(self.kind), &enc);
            trace(&format!("sessao salva ({} cookies)", list.len()));
        }
    }

    // ---------- page helpers ----------

    pub fn eval(&mut self, expr: &str) -> Result<Value, String> {
        let sid = self.sid.clone();
        let r = self.cdp.call(
            Some(&sid),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true, "awaitPromise": true, "userGesture": true }),
        )?;
        if let Some(ex) = r.get("exceptionDetails") {
            let msg = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("?");
            return Err(format!("Erro de script na página: {}", msg.lines().next().unwrap_or(msg)));
        }
        Ok(r["result"]["value"].clone())
    }

    /// Evaluates with the shared helpers (`__vis`, `__tab`, `__pane`, `__btn`, ...) in scope.
    pub fn js(&mut self, body: &str) -> Result<Value, String> {
        self.eval(&format!("(()=>{{{HELPERS}\n{body}\n}})()"))
    }

    pub fn js_bool(&mut self, body: &str) -> bool {
        self.js(body).ok().and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn href(&mut self) -> String {
        self.eval("location.href").ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
    }

    pub fn navigate(&mut self, url: &str) -> Result<(), String> {
        let sid = self.sid.clone();
        let r = self.cdp.call(Some(&sid), "Page.navigate", json!({ "url": url }))?;
        if let Some(err) = r["errorText"].as_str() {
            return Err(format!("Não foi possível abrir {} ({err}). Está conectado à rede da empresa?", host_of(url)));
        }
        Ok(())
    }

    pub fn bring_to_front(&mut self) {
        let sid = self.sid.clone();
        let _ = self.cdp.call(Some(&sid), "Page.bringToFront", json!({}));
    }

    /// Lets time pass while still reading the browser's events.
    pub fn pause(&mut self, ms: u64) -> Result<(), String> {
        self.cdp.pump(Duration::from_millis(ms))
    }

    /// Polls `body` (JS returning true/false) until true.
    pub fn wait_js(&mut self, body: &str, timeout: Duration, what: &str) -> Result<(), String> {
        let start = Instant::now();
        loop {
            if self.js_bool(body) {
                return Ok(());
            }
            if start.elapsed() > timeout {
                return Err(format!("Tempo esgotado esperando {what}."));
            }
            self.pause(300)?;
        }
    }

    /// A real pointer: move (fires hover), press, release.
    pub fn mouse_click(&mut self, x: f64, y: f64) -> Result<(), String> {
        let sid = self.sid.clone();
        let ev = |t: &str| json!({ "type": t, "x": x, "y": y, "button": "left", "buttons": if t == "mousePressed" { 1 } else { 0 }, "clickCount": 1 });
        self.cdp.call(Some(&sid), "Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }))?;
        self.pause(120)?;
        self.cdp.call(Some(&sid), "Input.dispatchMouseEvent", ev("mousePressed"))?;
        self.cdp.call(Some(&sid), "Input.dispatchMouseEvent", ev("mouseReleased"))?;
        Ok(())
    }

    /// Clicks the element `expr` evaluates to. `what` names it in errors.
    /// The point is hit-tested first: when something covers it (a site announcement
    /// popped up over the page), that notice is closed before clicking.
    pub fn click(&mut self, expr: &str, what: &str) -> Result<(), String> {
        let mut tries = 0;
        loop {
            let v = self
                .js(&format!(
                    "const e = {expr}; if (!e) return null; e.scrollIntoView({{block:'center', inline:'center'}}); \
                     const b = e.getBoundingClientRect(); if (b.width === 0 || b.height === 0) return null; \
                     const x = b.left + b.width / 2, y = b.top + b.height / 2; const t = document.elementFromPoint(x, y); \
                     return [x, y, !t || t === e || e.contains(t) || t.contains(e)];"
                ))
                .ok();
            let (x, y, free) = match v.as_ref().and_then(|v| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?, v.get(2)?.as_bool()?))) {
                Some(p) => p,
                None => return Err(format!("Não encontrei {what} na página.")),
            };
            if free || tries >= 4 {
                trace(&format!("clique: {what}{}", if free { "" } else { " (ponto coberto)" }));
                return self.mouse_click(x, y);
            }
            tries += 1;
            if self.dismiss_notices() == 0 {
                self.pause(500)?;
            }
        }
    }

    /// Closes site notices (release announcements and reminders) that cover the page:
    /// ticks their "Do not show again" and presses Close (or ×). Only boxes that read
    /// like a notice are touched. Returns how many were closed.
    pub fn dismiss_notices(&mut self) -> usize {
        let mut closed = 0;
        let mut ticked = false;
        for _ in 0..4 {
            let Ok(v) = self.js(NOTICE_JS) else { break };
            if v.is_null() {
                break;
            }
            let title = v["title"].as_str().unwrap_or("aviso").to_string();
            if let Some((x, y)) = v["check"].as_array().and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))) {
                if !ticked {
                    ticked = true;
                    let _ = self.mouse_click(x, y);
                    let _ = self.pause(250);
                }
            }
            let Some((x, y)) = v["close"].as_array().and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))) else { break };
            trace(&format!("fechando aviso do ISDP: {title}"));
            if self.mouse_click(x, y).is_err() {
                break;
            }
            let _ = self.pause(700);
            closed += 1;
            self.notices.push(title);
        }
        closed
    }

    /// Gives notices that pop up shortly after the page loads a moment to show, then closes them.
    pub fn clear_notices(&mut self, wait: Duration) {
        let start = Instant::now();
        while start.elapsed() < wait {
            if self.dismiss_notices() > 0 {
                return;
            }
            if self.pause(400).is_err() {
                return;
            }
        }
    }

    fn key(&mut self, key: &str, code: &str, vk: u32, modifiers: u32, text: Option<&str>) -> Result<(), String> {
        let sid = self.sid.clone();
        let mut down = json!({ "type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers });
        if let Some(t) = text {
            down["text"] = json!(t);
            down["unmodifiedText"] = json!(t);
        }
        self.cdp.call(Some(&sid), "Input.dispatchKeyEvent", down)?;
        self.cdp.call(
            Some(&sid),
            "Input.dispatchKeyEvent",
            json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers }),
        )?;
        Ok(())
    }

    /// Ctrl+A, Backspace in the focused field.
    pub fn clear_field(&mut self) -> Result<(), String> {
        self.key("a", "KeyA", 65, 2, None)?;
        self.key("Backspace", "Backspace", 8, 0, None)
    }

    /// Tab: leaves the focused field (closes its suggestion list).
    pub fn tab_out(&mut self) -> Result<(), String> {
        self.key("Tab", "Tab", 9, 0, None)
    }

    /// Types like a person, key by key (fires the key handlers autocompletes listen to).
    pub fn type_keys(&mut self, text: &str) -> Result<(), String> {
        for ch in text.chars() {
            let s = ch.to_string();
            let vk = match ch {
                c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u32,
                ',' => 188,
                '-' => 189,
                '.' => 190,
                _ => 32,
            };
            self.key(&s, "", vk, 0, Some(&s))?;
            self.pause(40)?;
        }
        Ok(())
    }

    // ---------- network ----------

    /// Forget old events; the next `wait_response` only sees what happens after this.
    pub fn mark(&mut self) {
        let _ = self.cdp.pump(Duration::from_millis(50));
        self.cdp.events.clear();
    }

    /// Waits for a request whose URL contains `part` to finish; returns its body.
    pub fn wait_response(&mut self, part: &str, timeout: Duration) -> Result<String, String> {
        self.wait_response_within(part, timeout, timeout)?
            .ok_or_else(|| format!("O ISDP não respondeu a tempo ({}).", part.rsplit('/').next().unwrap_or(part)))
    }

    /// Like `wait_response`, but gives up with `Ok(None)` when no matching request
    /// has even started within `start_within` (the click did not take).
    pub fn wait_response_within(&mut self, part: &str, start_within: Duration, timeout: Duration) -> Result<Option<String>, String> {
        let sid = self.sid.clone();
        let start = Instant::now();
        let mut rid: Option<String> = None;
        while start.elapsed() < timeout {
            if rid.is_none() && start.elapsed() >= start_within {
                return Ok(None);
            }
            self.cdp.pump(Duration::from_millis(150))?;
            while let Some(ev) = self.cdp.events.pop_front() {
                if ev["sessionId"] != sid.as_str() {
                    continue;
                }
                let p = &ev["params"];
                let id = p["requestId"].as_str().unwrap_or_default();
                match ev["method"].as_str().unwrap_or_default() {
                    "Network.requestWillBeSent" if rid.is_none() => {
                        if p["request"]["url"].as_str().is_some_and(|u| u.contains(part)) {
                            rid = Some(id.to_string());
                        }
                    }
                    "Network.loadingFinished" if rid.as_deref() == Some(id) => {
                        let body = self
                            .cdp
                            .call(Some(&sid), "Network.getResponseBody", json!({ "requestId": id }))
                            .map(|b| b["body"].as_str().unwrap_or_default().to_string())
                            .unwrap_or_default();
                        return Ok(Some(body));
                    }
                    "Network.loadingFailed" if rid.as_deref() == Some(id) => {
                        return Err(format!("A consulta ao ISDP falhou: {}", p["errorText"].as_str().unwrap_or("?")));
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }

    /// Waits until no request matching `part` is running and none started for `quiet`.
    pub fn settle(&mut self, part: &str, quiet: Duration, max: Duration) -> Result<(), String> {
        let sid = self.sid.clone();
        let start = Instant::now();
        let mut inflight: std::collections::HashSet<String> = Default::default();
        let mut last = Instant::now();
        while start.elapsed() < max {
            self.cdp.pump(Duration::from_millis(150))?;
            while let Some(ev) = self.cdp.events.pop_front() {
                if ev["sessionId"] != sid.as_str() {
                    continue;
                }
                let p = &ev["params"];
                let id = p["requestId"].as_str().unwrap_or_default().to_string();
                match ev["method"].as_str().unwrap_or_default() {
                    "Network.requestWillBeSent" => {
                        if p["request"]["url"].as_str().is_some_and(|u| u.contains(part)) {
                            inflight.insert(id);
                            last = Instant::now();
                        }
                    }
                    "Network.loadingFinished" | "Network.loadingFailed" => {
                        if inflight.remove(&id) {
                            last = Instant::now();
                        }
                    }
                    _ => {}
                }
            }
            if inflight.is_empty() && last.elapsed() >= quiet {
                return Ok(());
            }
        }
        Ok(())
    }

    // ---------- downloads ----------

    pub fn allow_downloads(&mut self, dir: &Path) -> Result<(), String> {
        self.cdp.call(
            None,
            "Browser.setDownloadBehavior",
            json!({ "behavior": "allowAndName", "downloadPath": dir.to_string_lossy(), "eventsEnabled": true }),
        )?;
        Ok(())
    }

    /// Waits for a download whose URL contains `part`; returns the saved file (named by its guid).
    pub fn wait_download(&mut self, dir: &Path, part: &str, timeout: Duration) -> Result<PathBuf, String> {
        let start = Instant::now();
        let mut guid: Option<String> = None;
        while start.elapsed() < timeout {
            self.cdp.pump(Duration::from_millis(200))?;
            while let Some(ev) = self.cdp.events.pop_front() {
                let p = &ev["params"];
                match ev["method"].as_str().unwrap_or_default() {
                    "Browser.downloadWillBegin" if guid.is_none() => {
                        if p["url"].as_str().is_some_and(|u| u.contains(part)) {
                            guid = p["guid"].as_str().map(String::from);
                        }
                    }
                    "Browser.downloadProgress" if guid.is_some() && p["guid"].as_str() == guid.as_deref() => {
                        match p["state"].as_str() {
                            Some("completed") => {
                                let path = p["filePath"]
                                    .as_str()
                                    .map(PathBuf::from)
                                    .unwrap_or_else(|| dir.join(guid.clone().unwrap_or_default()));
                                return Ok(path);
                            }
                            Some("canceled") => return Err("O download foi cancelado pelo navegador.".into()),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        Err("O download do export não terminou a tempo.".into())
    }

    // ---------- diagnostics ----------

    /// Saves a screenshot and the visible text for diagnosis. Returns " Diagnóstico: <path>" or "".
    pub fn capture_debug(&mut self, tag: &str) -> String {
        let base = diag_dir().join(format!("{tag}_{}", sys::stamp(sys::unix_now())));
        let sid = self.sid.clone();
        let mut saved = false;
        if let Ok(r) = self.cdp.call(Some(&sid), "Page.captureScreenshot", json!({ "format": "png" })) {
            if let Some(b64) = r["data"].as_str() {
                if let Ok(bytes) = data_encoding::BASE64.decode(b64.as_bytes()) {
                    saved = std::fs::write(base.with_extension("png"), bytes).is_ok();
                }
            }
        }
        if let Ok(v) = self.eval("location.href + '\\n\\n' + (document.body ? document.body.innerText.slice(0, 4000) : '')") {
            let _ = std::fs::write(base.with_extension("txt"), v.as_str().unwrap_or(""));
        }
        prune_diagnostics();
        if saved {
            format!(" Diagnóstico: {}.png", base.display())
        } else {
            String::new()
        }
    }

    pub fn close(mut self) {
        let _ = self.cdp.call_t(None, "Browser.close", json!({}), Duration::from_secs(5));
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.child.try_wait() {
                BROWSER_PID.store(0, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        BROWSER_PID.store(0, Ordering::SeqCst);
    }
}

/// Keeps the 30 newest diagnostic captures.
fn prune_diagnostics() {
    let Ok(rd) = std::fs::read_dir(diag_dir()) else { return };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    while files.len() > 60 {
        let _ = std::fs::remove_file(files.remove(0));
    }
}

/// Finds the first visible site notice: a fixed/dialog-like box whose own text reads
/// "Do not show again" or "Announcement". Returns its title and the points to click
/// ("Do not show again" when still unticked, then Close / ×), or null.
const NOTICE_JS: &str = r#"
const words = /do not show (it )?again|don'?t show (it )?again|não (mostrar|exibir) novamente|announcement|不再提示|公告/i;
const shut = /^(close|fechar|i know|i see|got it|ok|know|关闭|我知道了|知道了)$/i;
const own = e => [...e.childNodes].filter(c => c.nodeType === 3).map(c => c.textContent).join(' ').trim();
const boxy = n => { const s = getComputedStyle(n); const c = String(n.className);
  return s.position === 'fixed' || /dialog|modal|notice|notify|popup|message-?box|announce|drawer/i.test(c) || n.getAttribute('role') === 'dialog'; };
const pt = e => { const b = e.getBoundingClientRect(); return [b.left + b.width / 2, b.top + b.height / 2]; };
const hits = [...document.querySelectorAll('body *')].filter(e => __vis(e) && words.test(own(e)));
for (const h of hits) {
  let box = h, depth = 0;
  while (box && box !== document.body && !boxy(box) && depth < 12) { box = box.parentElement; depth++; }
  if (!box || box === document.body || !boxy(box)) continue;
  const b = box.getBoundingClientRect(); if (b.width < 120 || b.height < 40) continue;
  const els = [...box.querySelectorAll('*')].filter(__vis);
  let close = els.find(e => e.children.length <= 1 && shut.test((e.innerText || '').trim()) && (e.tagName === 'BUTTON' || e.closest('button') || /btn|button/i.test(String(e.className))))
    || els.find(e => e.children.length === 0 && shut.test((e.innerText || '').trim()))
    || els.find(e => /(^|[\s_-])close|headerbtn|icon-close|ico-close/i.test(String(e.className)) || /^(×|✕|x)$/i.test((e.innerText || '').trim()) || /close/i.test(e.getAttribute('aria-label') || ''));
  const dns = els.find(e => /do not show|don'?t show|não (mostrar|exibir)|不再提示/i.test(own(e)));
  let check = null;
  if (dns) {
    const wrap = dns.closest('label') || dns.parentElement;
    const inp = wrap && wrap.querySelector('input[type=checkbox]');
    const ticked = inp ? inp.checked : /is-checked|checked/.test(String((wrap && wrap.className) || '') + ' ' + String(wrap && wrap.querySelector('[class*=checkbox]') ? wrap.querySelector('[class*=checkbox]').className : ''));
    const looksBtn = dns.tagName === 'BUTTON' || dns.closest('button') || /btn|button/i.test(String(dns.className));
    if (looksBtn && !close) close = dns;
    else if (!looksBtn && !ticked) check = pt(dns);
  }
  if (!close) continue;
  const t = box.querySelector('[class*=title], [class*=header], h1, h2, h3');
  const title = ((t && t.innerText) || own(h) || 'aviso').trim().replace(/\s+/g, ' ').slice(0, 70);
  return { title, check, close: pt(close) };
}
return null;
"#;

/// Page helpers shared by every script the robot runs on the ISDP.
pub const HELPERS: &str = r#"
const __vis = e => { if (!e) return false; const b = e.getBoundingClientRect(); const s = getComputedStyle(e);
  return b.width > 0 && b.height > 0 && s.visibility !== 'hidden' && s.display !== 'none'; };
const __tab = t => [...document.querySelectorAll('.hae-tabs__item')].find(e => __vis(e) && e.innerText.trim().startsWith(t)) || null;
const __pane = t => { const tab = __tab(t); if (!tab || !tab.id) return null;
  return [...document.querySelectorAll('#' + tab.id.replace('tab-', 'pane-'))].find(__vis) || null; };
const __btn = (root, label) => root ? [...root.querySelectorAll('button')].find(b => __vis(b) && b.innerText.trim() === label) || null : null;
const __total = p => { const e = p && p.querySelector('.total-allpage'); return e ? parseInt(e.innerText.trim(), 10) : -1; };
const __rows = p => p ? [...p.querySelectorAll('table.grid-tbody tr.grid-rows')] : [];
const __field = (p, label) => { if (!p) return null; const lab = [...p.querySelectorAll('.form-item-label')].find(l => l.innerText.trim().replace(/\s+/g, ' ') === label);
  let n = lab, inp = null; while (n && !inp) { n = n.parentElement; inp = n && n.querySelector('input[type=text]'); } return inp; };
"#;
