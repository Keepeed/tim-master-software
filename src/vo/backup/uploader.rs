//! Drives Edge/Chrome through CDP to upload files to the OneBox folder page.
//!
//! Flow per file (mirrors the manual steps):
//!   open folder URL → click `#fileUpload` → intercept the file chooser → hand it the copy
//!   → wait for the upload requests to finish and the file name to show up in the list.

use crate::vo::cdp::Cdp;
use super::config::{browser_profile_dir, file_name, BrowserKind};
use super::BROWSER_PID;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Step trace for `vo upload-test` (stderr; invisible in normal use).
/// On with [`set_trace`] or the `BACKUP_ROBOT_TRACE` environment variable.
static TRACE: AtomicBool = AtomicBool::new(false);

pub fn set_trace(on: bool) {
    TRACE.store(on, Ordering::Relaxed);
}

fn trace(msg: &str) {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if TRACE.load(Ordering::Relaxed) || *ENV.get_or_init(|| std::env::var_os("BACKUP_ROBOT_TRACE").is_some()) {
        eprintln!("[upload] {msg}");
    }
}

#[derive(Clone, Debug)]
pub enum UpErr {
    /// The page redirected to a login screen.
    Login(String),
    Other(String),
}

impl std::fmt::Display for UpErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpErr::Login(s) | UpErr::Other(s) => f.write_str(s),
        }
    }
}

impl From<String> for UpErr {
    fn from(s: String) -> Self {
        UpErr::Other(s)
    }
}

/// Where Edge/Chrome is installed (same search as the VO robot's).
pub fn find_browser(kind: BrowserKind) -> Option<PathBuf> {
    crate::vo::browser::find_browser(match kind {
        BrowserKind::Edge => crate::vo::config::BrowserKind::Edge,
        BrowserKind::Chrome => crate::vo::config::BrowserKind::Chrome,
    })
}

fn base_command(kind: BrowserKind) -> Result<Command, String> {
    let exe = find_browser(kind).ok_or_else(|| {
        format!("{} não encontrado neste computador.", match kind {
            BrowserKind::Edge => "Microsoft Edge",
            BrowserKind::Chrome => "Google Chrome",
        })
    })?;
    let profile = browser_profile_dir();
    let _ = std::fs::create_dir_all(&profile);
    crate::vo::browser::close_stale(&profile);
    let mut cmd = Command::new(exe);
    cmd.env_remove(crate::vo::browser::COMPAT_ENV);
    cmd.arg(format!("--user-data-dir={}", profile.display())).args([
        "--no-first-run",
        "--no-default-browser-check",
        "--hide-crash-restore-bubble",
        "--disable-features=Translate,msEdgeSidebarV2,msUndersideButton",
    ]);
    Ok(cmd)
}

use crate::vo::browser::{bind_to_app, host_of};

struct Browser {
    child: Child,
    cdp: Cdp,
    sid: String,
    /// Upload button candidates, CSS, XPath (starting with /) or text:Label.
    selectors: Vec<String>,
    /// Host of the destination folder (set by `open`).
    home_host: String,
}

impl Browser {
    fn launch(kind: BrowserKind, headless: bool) -> Result<Self, String> {
        let mut cmd = base_command(kind)?;
        let port_file = browser_profile_dir().join("DevToolsActivePort");
        let _ = std::fs::remove_file(&port_file);
        cmd.args([
            "--remote-debugging-port=0",
            "--disable-background-timer-throttling",
            "--disable-renderer-backgrounding",
            "--disable-backgrounding-occluded-windows",
            "--window-size=1366,900",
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
                return Err("O navegador fechou ao iniciar. Se a janela de login do robô estiver aberta, feche-a.".into());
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
        let sid = cdp.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true }))?
            ["sessionId"]
            .as_str()
            .ok_or("Não foi possível controlar a aba do navegador.")?
            .to_string();

        let mut b = Browser { child, cdp, sid, selectors: Vec::new(), home_host: String::new() };
        let s = Some(b.sid.clone());
        b.cdp.call(s.as_deref(), "Page.enable", json!({}))?;
        b.cdp.call(s.as_deref(), "Network.enable", json!({}))?;
        b.cdp.call(s.as_deref(), "Page.setInterceptFileChooserDialog", json!({ "enabled": true }))?;
        // Behave as focused even behind other windows (the browser refuses file choosers otherwise).
        let _ = b.cdp.call(s.as_deref(), "Emulation.setFocusEmulationEnabled", json!({ "enabled": true }));
        if headless {
            // Some SSO pages refuse "HeadlessChrome" user agents.
            if let Ok(v) = b.cdp.call(None, "Browser.getVersion", json!({})) {
                if let Some(ua) = v["userAgent"].as_str() {
                    let ua = ua.replace("HeadlessChrome", "Chrome");
                    let _ = b.cdp.call(s.as_deref(), "Network.setUserAgentOverride", json!({ "userAgent": ua }));
                }
            }
        }
        Ok(b)
    }

    fn eval(&mut self, expr: &str, by_value: bool, gesture: bool) -> Result<Value, String> {
        let r = self.cdp.call(
            Some(&self.sid.clone()),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": by_value, "userGesture": gesture }),
        )?;
        if let Some(ex) = r.get("exceptionDetails") {
            return Err(format!("Erro de script na página: {}", ex["text"].as_str().unwrap_or("?")));
        }
        Ok(r["result"].clone())
    }

    fn eval_bool(&mut self, expr: &str) -> bool {
        self.eval(expr, true, false)
            .map(|v| v["value"].as_bool().unwrap_or(false))
            .unwrap_or(false)
    }

    fn href(&mut self) -> String {
        self.eval("location.href", true, false)
            .ok()
            .and_then(|v| v["value"].as_str().map(String::from))
            .unwrap_or_default()
    }

    /// The upload button (or a file field) is on the current page.
    /// The page left the OneBox (e.g. bounced to the login page).
    fn left_onebox(&mut self) -> bool {
        let href = self.href();
        !self.home_host.is_empty() && !href.starts_with("about:") && host_of(&href) != self.home_host
    }

    /// The upload button is visible on a fully loaded page (not the loading screen,
    /// not the hidden template the page has before it redirects to the login).
    fn ready_here(&mut self) -> bool {
        let js = format!(
            "(()=>{{{FIND_JS}; if (document.readyState !== 'complete') return false;             const vis = e => {{ if (!e) return false; const b = e.getBoundingClientRect(); const st = getComputedStyle(e);               return b.width > 0 && b.height > 0 && st.visibility !== 'hidden' && st.display !== 'none'; }};             return {}.some(s => vis(__find(s)));}})()",
            serde_json::to_string(&self.selectors).unwrap_or_else(|_| "[]".into())
        );
        self.eval_bool(&js)
    }

    /// The automatic login is stuck: show this (visible) window and wait for the user to sign in,
    /// then go to the folder. Gives up after 10 minutes or if the window is closed.
    fn user_login(&mut self, url: &str) -> Result<(), UpErr> {
        let sid = self.sid.clone();
        self.cdp.call(Some(&sid), "Page.navigate", json!({ "url": url }))?;
        let _ = self.cdp.call(Some(&sid), "Page.bringToFront", json!({}));
        crate::vo::sys::toast(
            "Backup · faça login no OneBox",
            "O login automático travou. Entre na janela que abriu; o envio continua sozinho depois.",
        );
        let want = host_of(url);
        let start = Instant::now();
        let mut on_since: Option<Instant> = None;
        while start.elapsed() < Duration::from_secs(600) {
            if let Ok(Some(_)) = self.child.try_wait() {
                return Err(UpErr::Login("A janela de login foi fechada antes de concluir.".into()));
            }
            if self.cdp.pump(Duration::from_millis(500)).is_err() {
                return Err(UpErr::Login("A janela de login foi fechada antes de concluir.".into()));
            }
            self.cdp.events.clear();
            let href = self.href();
            if host_of(&href) == want && self.ready_here() {
                // Signed in. Give cookies a moment, then open the right folder.
                if on_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2) {
                    trace("login manual concluido");
                    return self.open(url);
                }
            } else {
                on_since = None;
            }
        }
        Err(UpErr::Login("Tempo para login esgotado (10 min).".into()))
    }

    fn open(&mut self, url: &str) -> Result<(), UpErr> {
        let sid = self.sid.clone();
        let r = self.cdp.call(Some(&sid), "Page.navigate", json!({ "url": url }))?;
        if let Some(err) = r["errorText"].as_str() {
            return Err(UpErr::Other(format!("Não foi possível abrir o OneBox ({err}). Está conectado à VPN?")));
        }
        let want = host_of(url);
        self.home_host = want.clone();
        let mut ready_since: Option<(Instant, String)> = None;
        let start = Instant::now();
        // SSO: OneBox bounces to the login page, which signs in by itself in ~4 s and comes back.
        // While the URL keeps moving we wait; if it sits still on the login page, it is stuck.
        let mut off_host_since: Option<Instant> = None;
        let mut last_href = String::new();
        let mut last_change = Instant::now();
        let mut back_from_sso = false;
        while start.elapsed() < Duration::from_secs(90) {
            self.cdp.pump(Duration::from_millis(400))?;
            self.cdp.events.clear();
            let href = self.href();
            if href != last_href {
                trace(&format!("url: {href}"));
                last_href = href.clone();
                last_change = Instant::now();
            }
            let on_onebox = href.starts_with("about:") || host_of(&href) == want;
            if !on_onebox {
                let since = *off_host_since.get_or_insert_with(Instant::now);
                if last_change.elapsed() > Duration::from_secs(10) || since.elapsed() > Duration::from_secs(45) {
                    return Err(UpErr::Login(format!("O login automático do OneBox travou em {}.", host_of(&href))));
                }
                continue;
            }
            if off_host_since.take().is_some() && !back_from_sso {
                // Back from the login page: the folder in the URL is often lost, go to it again.
                back_from_sso = true;
                trace("login automatico concluido; voltando para a pasta");
                self.cdp.call(Some(&sid), "Page.navigate", json!({ "url": url }))?;
                continue;
            }
            if self.ready_here() {
                // Must stay ready, on the same URL, for ~2 s: the SSO bounce can still be on its way.
                match &ready_since {
                    Some((t, h)) if *h == href && t.elapsed() >= Duration::from_secs(2) => {
                        trace("pasta pronta");
                        self.cdp.events.clear();
                        return Ok(());
                    }
                    Some((_, h)) if *h == href => {}
                    _ => ready_since = Some((Instant::now(), href.clone())),
                }
            } else {
                ready_since = None;
            }
        }
        let shot = self.capture_debug("pagina");
        Err(UpErr::Other(format!(
            "O botão Upload não apareceu na página em 60 s. Confira a URL de destino.{shot}"
        )))
    }

    /// Where an element is and what it is, after scrolling it into view.
    fn locate(&mut self, sel: &str) -> Option<Value> {
        let js = format!(
            "(()=>{{{FIND_JS}; const e=__find({}); if(!e) return null; e.scrollIntoView({{block:'center',inline:'center'}});\
             const b=e.getBoundingClientRect(); const cls=(typeof e.className==='string'?e.className.trim().split(/\\s+/).slice(0,2).join('.'):'');\
             const o=__offset(e); return {{x:o[0]+b.left+b.width/2, y:o[1]+b.top+b.height/2, w:b.width, h:b.height, file:(e.tagName==='INPUT'&&e.type==='file'),\
             desc:e.tagName.toLowerCase()+(e.id?'#'+e.id:'')+(cls?'.'+cls:'')}};}})()",
            serde_json::to_string(sel).unwrap_or_default()
        );
        let v = self.eval(&js, true, false).ok()?;
        let v = v.get("value")?.clone();
        (!v.is_null()).then_some(v)
    }

    /// A real pointer: move (fires hover), pause, press, release.
    fn mouse_click(&mut self, x: f64, y: f64, hover_ms: u64) -> Result<(), String> {
        let sid = self.sid.clone();
        let ev = |t: &str| json!({ "type": t, "x": x, "y": y, "button": "left", "buttons": if t == "mousePressed" { 1 } else { 0 }, "clickCount": 1 });
        self.cdp.call(Some(&sid), "Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }))?;
        self.cdp.pump(Duration::from_millis(hover_ms))?;
        self.cdp.call(Some(&sid), "Input.dispatchMouseEvent", ev("mousePressed"))?;
        self.cdp.call(Some(&sid), "Input.dispatchMouseEvent", ev("mouseReleased"))?;
        Ok(())
    }

    /// Waits for the page to open a file chooser; returns its input's backend node id.
    fn wait_chooser(&mut self, dur: Duration) -> Result<Option<i64>, String> {
        let sid = self.sid.clone();
        let until = Instant::now() + dur;
        while Instant::now() < until {
            self.cdp.pump(Duration::from_millis(150))?;
            let hit = self
                .cdp
                .events
                .iter()
                .find(|e| e["method"] == "Page.fileChooserOpened" && e["sessionId"] == sid.as_str())
                .map(|e| e["params"]["backendNodeId"].as_i64());
            if let Some(node) = hit {
                self.cdp.events.retain(|e| e["method"] != "Page.fileChooserOpened");
                return Ok(Some(node.unwrap_or(-1)));
            }
        }
        Ok(None)
    }

    fn give_file_to_node(&mut self, node: i64, file: &str) -> Result<(), String> {
        trace(&format!("seletor de arquivo aberto (node {node})"));
        let sid = self.sid.clone();
        if node >= 0 {
            if self
                .cdp
                .call(Some(&sid), "DOM.setFileInputFiles", json!({ "files": [file], "backendNodeId": node }))
                .is_ok()
            {
                return Ok(());
            }
            let obj = self.cdp.call(Some(&sid), "DOM.resolveNode", json!({ "backendNodeId": node }))?;
            if let Some(id) = obj["object"]["objectId"].as_str() {
                self.cdp
                    .call(Some(&sid), "DOM.setFileInputFiles", json!({ "files": [file], "objectId": id }))?;
                return Ok(());
            }
        }
        Err("O seletor de arquivos abriu, mas sem campo associado.".into())
    }

    fn give_file_to_js(&mut self, expr: &str, file: &str) -> Result<bool, String> {
        let sid = self.sid.clone();
        let obj = self.eval(expr, false, false)?;
        let Some(id) = obj["objectId"].as_str().map(String::from) else { return Ok(false) };
        self.cdp
            .call(Some(&sid), "DOM.setFileInputFiles", json!({ "files": [file], "objectId": id }))?;
        Ok(true)
    }

    /// After a hover/click, the Upload button may open a menu ("Upload File" / "Upload Folder").
    fn find_menu_item(&mut self) -> Option<(f64, f64, String)> {
        let v = self.eval(&with_helpers(MENU_ITEM_JS), true, false).ok()?;
        let v = v.get("value")?;
        Some((v["x"].as_f64()?, v["y"].as_f64()?, v["text"].as_str().unwrap_or("").to_string()))
    }

    fn upload_one(&mut self, path: &Path, timeout: Duration) -> Result<(), UpErr> {
        let file = path.to_string_lossy().to_string();
        let name = file_name(path);
        let mut tried: Vec<String> = Vec::new();
        let selectors = self.selectors.clone();
        if self.left_onebox() {
            return Err(UpErr::Other("A página saiu do OneBox antes do envio.".into()));
        }

        for sel in &selectors {
            let Some(info) = self.locate(sel) else { continue };
            let desc = info["desc"].as_str().unwrap_or("?").to_string();
            let sel_js = serde_json::to_string(sel).unwrap_or_default();

            // The selector is the file field itself.
            if info["file"].as_bool().unwrap_or(false) {
                let expr = format!("(()=>{{{FIND_JS}; return __find({sel_js});}})()");
                if self.give_file_to_js(&expr, &file)? {
                    return self.wait_done(&name, timeout);
                }
            }

            self.cdp.events.clear();
            let (x, y) = (info["x"].as_f64().unwrap_or(0.0), info["y"].as_f64().unwrap_or(0.0));
            let visible = info["w"].as_f64().unwrap_or(0.0) > 0.0 && info["h"].as_f64().unwrap_or(0.0) > 0.0;

            // 1) Real mouse: hover then click.
            trace(&format!("alvo {sel} -> {desc} visivel={visible}"));
            if visible {
                self.mouse_click(x, y, 450)?;
                if let Some(node) = self.wait_chooser(Duration::from_millis(2500))? {
                    self.give_file_to_node(node, &file)?;
                    return self.wait_done(&name, timeout);
                }
                // 2) The click may have opened a menu: pick "Upload File".
                if let Some((mx, my, text)) = self.find_menu_item() {
                    trace(&format!("menu: {text}"));
                    tried.push(format!("{sel} ({desc}) → menu \"{text}\""));
                    self.cdp.events.clear();
                    self.mouse_click(mx, my, 200)?;
                    if let Some(node) = self.wait_chooser(Duration::from_millis(2500))? {
                        self.give_file_to_node(node, &file)?;
                        return self.wait_done(&name, timeout);
                    }
                }
            }
            // 3) Script click with a user gesture.
            self.cdp.events.clear();
            let _ = self.eval(&format!("(()=>{{{FIND_JS}; const e=__find({sel_js}); if(e) e.click();}})()"), true, true);
            if let Some(node) = self.wait_chooser(Duration::from_millis(2000))? {
                self.give_file_to_node(node, &file)?;
                return self.wait_done(&name, timeout);
            }
            tried.push(format!("{sel} ({desc}{})", if visible { "" } else { ", invisível" }));
        }

        // 4) No pointer needed: script-click the "Upload File" menu entry, even while hidden.
        //    Immune to the real mouse cursor sitting over a visible window.
        self.cdp.events.clear();
        let hit = self.eval(&with_helpers(MENU_ITEM_CLICK_JS), true, true).ok().and_then(|v| v["value"].as_str().map(String::from));
        if let Some(text) = hit {
            trace(&format!("menu por script: {text}"));
            if let Some(node) = self.wait_chooser(Duration::from_millis(2500))? {
                self.give_file_to_node(node, &file)?;
                return self.wait_done(&name, timeout);
            }
            tried.push(format!("menu \"{text}\" por script"));
        }

        // 5) Last resort: hand the file to the page's hidden file field directly.
        trace("recurso final: campo de arquivo direto");
        if self.give_file_to_js(&with_helpers(FIND_INPUT_JS), &file)? {
            return self.wait_done(&name, timeout);
        }

        let shot = self.capture_debug("upload");
        let list = if tried.is_empty() { "nenhum seletor encontrado na página".to_string() } else { tried.join("; ") };
        Err(UpErr::Other(format!("O botão Upload não abriu a escolha de arquivo. Tentativas: {list}.{shot}")))
    }

    /// Saves a screenshot and the HTML around the upload button for diagnosis.
    /// Returns " Diagnóstico: <path>" or "".
    fn capture_debug(&mut self, tag: &str) -> String {
        let dir = super::config::data_dir().join("diagnostico");
        let _ = std::fs::create_dir_all(&dir);
        let base = dir.join(format!("{tag}_{}", crate::vo::sys::stamp(crate::vo::sys::unix_now())));
        let sid = self.sid.clone();
        if let Ok(r) = self.cdp.call(Some(&sid), "Page.captureScreenshot", json!({ "format": "png" })) {
            if let Some(b64) = r["data"].as_str() {
                if let Ok(bytes) = data_encoding::BASE64.decode(b64.as_bytes()) {
                    let _ = std::fs::write(base.with_extension("png"), bytes);
                }
            }
        }
        let dump = format!(
            "(()=>{{{FIND_JS}; const out=['URL: '+location.href];\
             for (const s of {}) {{ const e=__find(s); out.push('== '+s+'\\n'+(e?e.outerHTML.slice(0,3000):'(não encontrado)')); }}\
             out.push('== input[type=file]'); for (const d of __docs()) for (const i of d.querySelectorAll('input[type=file]')) out.push(i.outerHTML.slice(0,500));\
             out.push('== iframes'); for (const f of document.querySelectorAll('iframe,frame')) out.push((f.id||'-')+' '+(f.src||'-'));\
             out.push('== elementos com upload no texto'); const up=[]; for (const d of __docs()) for (const e of d.querySelectorAll('*')) {{ const t=(e.innerText||'').trim(); if (t && t.length<40 && /upload|carregar|enviar|上传/i.test(t)) up.push(e); }}\
             up.sort((a,b)=>a.querySelectorAll('*').length-b.querySelectorAll('*').length); for (const e of up.slice(0,8)) out.push(e.outerHTML.slice(0,800));\
             out.push('== texto visivel'); out.push((document.body&&document.body.innerText||'').slice(0,2000));\
             return out.join('\\n\\n');}})()",
            serde_json::to_string(&self.selectors).unwrap_or_else(|_| "[]".into())
        );
        if let Ok(v) = self.eval(&dump, true, false) {
            let _ = std::fs::write(base.with_extension("txt"), v["value"].as_str().unwrap_or(""));
        }
        format!(" Diagnóstico salvo em {}.png", base.display())
    }

    /// Done when the upload requests finished, the network went quiet and the name is listed.
    fn wait_done(&mut self, name: &str, timeout: Duration) -> Result<(), UpErr> {
        let sid = self.sid.clone();
        let start = Instant::now();
        let mut inflight: HashSet<String> = HashSet::new();
        let mut seen = false;
        let mut failed: Option<String> = None;
        let mut last_activity = Instant::now();
        let mut next_check = Instant::now();
        let check = format!(
            "((n)=>{{if(document.body&&document.body.innerText.includes(n))return true;\
             return [...document.querySelectorAll('[title]')].some(e=>(e.title||'').includes(n));}})({})",
            serde_json::to_string(name).unwrap_or_default()
        );

        loop {
            self.cdp.pump(Duration::from_millis(250))?;
            while let Some(ev) = self.cdp.events.pop_front() {
                if ev["sessionId"] != sid.as_str() {
                    continue;
                }
                let p = &ev["params"];
                let rid = p["requestId"].as_str().unwrap_or_default().to_string();
                match ev["method"].as_str().unwrap_or_default() {
                    "Network.requestWillBeSent" => {
                        if matches!(p["request"]["method"].as_str(), Some("POST" | "PUT" | "PATCH")) {
                            inflight.insert(rid);
                            seen = true;
                            last_activity = Instant::now();
                        }
                    }
                    "Network.responseReceived" => {
                        let status = p["response"]["status"].as_i64().unwrap_or(0);
                        if inflight.contains(&rid) && status >= 400 {
                            failed = Some(format!("O servidor respondeu HTTP {status} durante o upload."));
                        }
                    }
                    "Network.loadingFinished" => {
                        if inflight.remove(&rid) {
                            last_activity = Instant::now();
                        }
                    }
                    "Network.loadingFailed" => {
                        if inflight.remove(&rid) {
                            last_activity = Instant::now();
                            if !p["canceled"].as_bool().unwrap_or(false) {
                                failed = Some(format!(
                                    "Falha de rede no upload: {}",
                                    p["errorText"].as_str().unwrap_or("?")
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }

            let quiet = seen && inflight.is_empty() && last_activity.elapsed() >= Duration::from_secs(4);
            if quiet && Instant::now() >= next_check {
                next_check = Instant::now() + Duration::from_secs(1);
                if self.eval_bool(&check) {
                    return Ok(());
                }
                if last_activity.elapsed() >= Duration::from_secs(12) {
                    return match failed {
                        Some(f) => Err(UpErr::Other(f)),
                        None => Ok(()), // finished cleanly; name may just be truncated in the list
                    };
                }
            }
            if !seen && start.elapsed() > Duration::from_secs(40) {
                return Err(UpErr::Other("O upload não começou depois de selecionar o arquivo.".into()));
            }
            if start.elapsed() > timeout {
                return Err(UpErr::Other("Tempo limite do upload esgotado.".into()));
            }
        }
    }

    fn close(mut self) {
        let _ = self
            .cdp
            .call_t(None, "Browser.close", json!({}), Duration::from_secs(5));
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

/// `__find(sel)`: CSS selector, XPath (starts with `/` or `(`), or `text:Label` (smallest visible element with exactly that text).
const FIND_JS: &str = r#"const __docs = () => {
  const out = [document];
  for (let i = 0; i < out.length; i++) {
    for (const f of out[i].querySelectorAll('iframe,frame')) { try { if (f.contentDocument) out.push(f.contentDocument); } catch (e) {} }
  }
  return out;
};
const __find1 = (d, s) => {
  try {
    if (s.startsWith('text:')) {
      const want = s.slice(5).trim().toLowerCase();
      const hits = [...d.querySelectorAll('button,a,span,div,li,label,p')].filter(e => {
        const b = e.getBoundingClientRect();
        return b.width > 0 && b.height > 0 && (e.innerText || '').trim().toLowerCase() === want;
      });
      hits.sort((a, b) => { const x = a.getBoundingClientRect(), y = b.getBoundingClientRect(); return x.width * x.height - y.width * y.height; });
      return hits[0] || null;
    }
    if (s.startsWith('/') || s.startsWith('(')) return d.evaluate(s, d, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null).singleNodeValue;
    return d.querySelector(s);
  } catch (e) { return null; }
};
const __find = (s) => { for (const d of __docs()) { const e = __find1(d, s); if (e) return e; } return null; };
const __offset = (e) => {
  let x = 0, y = 0, w = e.ownerDocument.defaultView;
  while (w && w !== window && w.frameElement) { const r = w.frameElement.getBoundingClientRect(); x += r.left; y += r.top; w = w.parent; }
  return [x, y];
}"#;

/// Wraps an expression so it can use `__find`, `__docs` and `__offset`.
fn with_helpers(expr: &str) -> String {
    format!("(()=>{{{FIND_JS}; return {expr};}})()")
}

/// A visible "Upload File" style menu entry (never "Upload Folder").
const MENU_ITEM_JS: &str = r#"(() => {
  const re = /^(upload|carregar|enviar|上传)\s*(a\s+)?(file|files|arquivo|arquivos|ficheiros?|文件)$/i;
  const hits = __docs().flatMap(d => [...d.querySelectorAll('li,a,span,div,button,label,p')]).filter(e => {
    const b = e.getBoundingClientRect(); const st = e.ownerDocument.defaultView.getComputedStyle(e);
    return b.width > 0 && b.height > 0 && st.visibility !== 'hidden' && re.test((e.innerText || '').trim());
  });
  hits.sort((a, b) => { const x = a.getBoundingClientRect(), y = b.getBoundingClientRect(); return x.width * x.height - y.width * y.height; });
  const e = hits[0]; if (!e) return null;
  const b = e.getBoundingClientRect(); const o = __offset(e);
  return { x: o[0] + b.left + b.width / 2, y: o[1] + b.top + b.height / 2, text: (e.innerText || '').trim() };
})()"#;

/// Clicks the "Upload File" menu entry by script (visible or not). Returns its text, or null.
const MENU_ITEM_CLICK_JS: &str = r#"(() => {
  const re = /^(upload|carregar|enviar|上传)\s*(a\s+)?(file|files|arquivo|arquivos|ficheiros?|文件)$/i;
  const hits = __docs().flatMap(d => [...d.querySelectorAll('li,a,span,div,button,label,p')]).filter(e => re.test((e.textContent || '').trim()));
  hits.sort((a, b) => a.querySelectorAll('*').length - b.querySelectorAll('*').length);
  const e = hits[0]; if (!e) return null;
  e.click();
  return (e.textContent || '').trim();
})()"#;

const FIND_INPUT_JS: &str = r#"(() => {
  const ok = e => e && e.tagName === 'INPUT' && e.type === 'file' &&
    !e.webkitdirectory && !e.hasAttribute('webkitdirectory') && !e.hasAttribute('directory');
  const root = __find('#fileUpload');
  if (ok(root)) return root;
  for (const scope of [root, root && root.parentElement, ...__docs()]) {
    if (!scope) continue;
    const hit = [...scope.querySelectorAll('input[type=file]')].find(ok);
    if (hit) return hit;
  }
  return null;
})()"#;

/// Uploads `files` to `url` in one browser session. `on_file` is called for each result.
/// Returns Err when the session itself could not start (browser, network, login).
pub fn upload_batch(
    kind: BrowserKind,
    visible: bool,
    url: &str,
    selectors: &[String],
    files: &[PathBuf],
    timeout: Duration,
    mut on_file: impl FnMut(&Path, Result<(), UpErr>),
) -> Result<(), UpErr> {
    let mut b = Browser::launch(kind, !visible)?;
    b.selectors = selectors.to_vec();
    match b.open(url) {
        Ok(()) => {}
        Err(UpErr::Login(why)) => {
            // Automatic login stuck: hand the user a visible window, even in headless mode.
            trace(&format!("{why} abrindo janela para login manual"));
            if !visible {
                b.close();
                b = Browser::launch(kind, false)?;
                b.selectors = selectors.to_vec();
            }
            if let Err(e) = b.user_login(url) {
                b.close();
                return Err(e);
            }
        }
        Err(e) => {
            b.close();
            return Err(e);
        }
    }
    let result = (|| {
        for (i, f) in files.iter().enumerate() {
            let mut r = b.upload_one(f, timeout);
            if r.is_err() && b.left_onebox() {
                trace("a pagina foi para o login no meio do envio; aguardando e tentando de novo");
                r = match b.open(url) {
                    Ok(()) => b.upload_one(f, timeout),
                    Err(UpErr::Login(_)) if !visible => Err(UpErr::Login("O login automático do OneBox travou.".into())),
                    Err(UpErr::Login(_)) => b.user_login(url).and_then(|_| b.upload_one(f, timeout)),
                    Err(e) => Err(e),
                };
            }
            let login = matches!(r, Err(UpErr::Login(_)));
            on_file(f, r);
            if login {
                break;
            }
            // Re-open the folder so the next upload starts from a clean page state.
            if i + 1 < files.len() {
                b.open(url)?;
            }
        }
        Ok(())
    })();
    b.close();
    result
}

/// Opens a visible window on the robot's profile so the user can sign in.
/// Closes it by itself (gracefully, so cookies are flushed) as soon as the upload button shows up.
/// Ok(true) = signed in, Ok(false) = user closed the window / cancelled.
pub fn login_session(kind: BrowserKind, url: &str, cancel: &AtomicBool) -> Result<bool, String> {
    let mut b = Browser::launch(kind, false)?;
    let sid = b.sid.clone();
    b.cdp.call(Some(&sid), "Page.navigate", json!({ "url": url }))?;
    let start = Instant::now();
    loop {
        if cancel.swap(false, Ordering::SeqCst) {
            b.close();
            return Ok(false);
        }
        if let Ok(Some(_)) = b.child.try_wait() {
            BROWSER_PID.store(0, Ordering::SeqCst);
            return Ok(false);
        }
        if b.cdp.pump(Duration::from_millis(500)).is_err() {
            // Window closed by the user.
            let _ = b.child.kill();
            BROWSER_PID.store(0, Ordering::SeqCst);
            return Ok(false);
        }
        b.cdp.events.clear();
        if b.eval_bool("!!document.querySelector('#fileUpload')") {
            std::thread::sleep(Duration::from_secs(2));
            b.close();
            return Ok(true);
        }
        if start.elapsed() > Duration::from_secs(15 * 60) {
            b.close();
            return Err("Tempo para login esgotado.".into());
        }
    }
}
