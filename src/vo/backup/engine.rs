//! Background worker of the backup: schedules each file, snapshots it, and uploads the staged copies.

use super::config::*;
use super::snapshot::{self, Source};
use crate::vo::sys;
use super::uploader::{self, UpErr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub static LOGIN_CANCEL: AtomicBool = AtomicBool::new(false);
const KEEP_PENDING: usize = 3;
const LOG_CAP: usize = 300;

pub enum Cmd {
    Reload(Config),
    BackupNow(Option<u64>),
    SetPaused(bool),
    Login,
    Quit,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Copying(String),
    Uploading(String),
    Login,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Err,
}

pub struct LogLine {
    pub at: i64,
    pub level: Level,
    pub text: String,
}

#[derive(Default, Clone)]
pub struct FileStatus {
    pub next_due: Option<Instant>,
    pub last_ok: Option<i64>,
    pub last_error: Option<String>,
    pub note: Option<String>,
    pub pending: usize,
}

pub struct Shared {
    pub paused: bool,
    pub phase: Phase,
    pub files: HashMap<u64, FileStatus>,
    pub log: VecDeque<LogLine>,
    /// Goes up on every change to `log` (new line, clear): the UI rebuilds its log view only then.
    pub log_rev: u64,
    pub needs_login: bool,
    /// Uploads confirmed since the app started.
    pub sent: u32,
    /// The separate Backup Robot app is still open: the backup waits for it to close.
    pub blocked: bool,
    pub ctx: Option<eframe::egui::Context>,
}

impl Shared {
    pub fn new(paused: bool) -> Self {
        Self {
            paused,
            phase: Phase::Idle,
            files: HashMap::new(),
            log: VecDeque::new(),
            log_rev: 0,
            needs_login: false,
            sent: 0,
            blocked: false,
            ctx: None,
        }
    }

    fn push_log(&mut self, level: Level, text: String) {
        self.log.push_front(LogLine { at: sys::unix_now(), level, text });
        self.log.truncate(LOG_CAP);
        self.log_rev += 1;
    }

    /// Empties the activity log ("Limpar").
    pub fn clear_log(&mut self) {
        self.log.clear();
        self.log_rev += 1;
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Persist {
    last_mtime: u64,
    last_hash: u64,
    last_ok: i64,
}

fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

struct Engine {
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    persist: HashMap<u64, Persist>,
    due: HashMap<u64, (Instant, u32)>,
    retry_at: Option<Instant>,
    error_toasted: bool,
}

fn set_blocked(shared: &Arc<Mutex<Shared>>, blocked: bool) {
    let mut s = shared.lock().unwrap();
    s.blocked = blocked;
    if let Some(c) = &s.ctx {
        c.request_repaint();
    }
}

pub fn spawn(mut cfg: Config, shared: Arc<Mutex<Shared>>, rx: Receiver<Cmd>) {
    std::thread::Builder::new()
        .name("backup".into())
        .spawn(move || {
            // Never two backups at once: wait while the separate Backup Robot is open.
            let mut waited = false;
            while !super::take_lock() {
                if !waited {
                    waited = true;
                    set_blocked(&shared, true);
                }
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Cmd::Reload(c)) => cfg = c,
                    Ok(Cmd::SetPaused(p)) => {
                        cfg.paused = p;
                        shared.lock().unwrap().paused = p;
                        let mut c = Config::load();
                        c.paused = p;
                        c.save();
                    }
                    _ => {}
                }
            }
            set_blocked(&shared, false);
            let retired = super::claim();
            snapshot::com_init();
            let persist = std::fs::read(state_path())
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let mut e = Engine {
                cfg,
                shared,
                persist,
                due: HashMap::new(),
                retry_at: Some(Instant::now() + Duration::from_secs(20)),
                error_toasted: false,
            };
            if waited {
                e.log(Level::Ok, "O Backup Robot separado foi fechado: o backup passou a rodar aqui.");
            }
            if retired {
                e.log(Level::Info, "O Backup Robot separado não abre mais com o Windows; este app faz o backup.");
            }
            e.run(rx);
        })
        .expect("engine thread");
}

/// `--preview`: what the tab shows from the saved state, without copying or uploading anything.
pub fn preview(cfg: &Config, shared: &Arc<Mutex<Shared>>) {
    let persist: HashMap<u64, Persist> =
        std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let pending: HashMap<u64, usize> = staged().into_iter().map(|(id, f)| (id, f.len())).collect();
    let now = sys::unix_now();
    let mut s = shared.lock().unwrap();
    for f in &cfg.files {
        let last = persist.get(&f.id).map(|p| p.last_ok).filter(|t| *t > 0);
        let every = (f.interval_min.max(1) as i64) * 60;
        let left = last.map(|t| every - (now - t).rem_euclid(every)).unwrap_or(every);
        let st = s.files.entry(f.id).or_default();
        st.last_ok = last;
        st.next_due = Some(Instant::now() + Duration::from_secs(left.max(0) as u64));
        st.pending = pending.get(&f.id).copied().unwrap_or(0);
    }
    s.push_log(Level::Info, "Prévia: o backup não roda nesta janela.".into());
    // For screenshots of the state while the separate Backup Robot is still open.
    s.blocked = std::env::var_os("VOCONTROL_PREVIEW_BLOCKED").is_some();
}

impl Engine {
    fn with<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> R {
        let mut s = self.shared.lock().unwrap();
        let r = f(&mut s);
        if let Some(c) = &s.ctx {
            c.request_repaint();
        }
        r
    }

    fn log(&self, level: Level, text: impl Into<String>) {
        let text = text.into();
        self.with(|s| s.push_log(level, text));
    }

    fn phase(&self, p: Phase) {
        self.with(|s| s.phase = p);
    }

    fn paused(&self) -> bool {
        self.shared.lock().unwrap().paused
    }

    fn save_persist(&self) {
        if let Ok(j) = serde_json::to_vec(&self.persist) {
            let _ = std::fs::write(state_path(), j);
        }
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        self.schedule(true);
        self.publish();
        self.log(Level::Info, "Backup iniciado.");
        loop {
            let now = Instant::now();
            let wait = if self.paused() {
                Duration::from_secs(3600)
            } else {
                self.due
                    .values()
                    .map(|(t, _)| *t)
                    .chain(self.retry_at)
                    .min()
                    .map(|t| t.saturating_duration_since(now))
                    .unwrap_or(Duration::from_secs(3600))
            };
            match rx.recv_timeout(wait) {
                Ok(Cmd::Reload(c)) => {
                    self.cfg = c;
                    self.schedule(false);
                    self.publish();
                }
                Ok(Cmd::BackupNow(id)) => {
                    let ids: Vec<u64> = match id {
                        Some(i) => vec![i],
                        None => self.cfg.files.iter().filter(|f| f.enabled).map(|f| f.id).collect(),
                    };
                    self.cycle(&ids, true);
                }
                Ok(Cmd::SetPaused(p)) => {
                    self.with(|s| s.paused = p);
                    let mut c = Config::load();
                    c.paused = p;
                    c.save();
                    self.cfg.paused = p;
                    self.log(Level::Info, if p { "Backups pausados." } else { "Backups retomados." });
                    if !p {
                        self.schedule(false);
                        self.publish();
                    }
                }
                Ok(Cmd::Login) => self.login(),
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.paused() {
                continue;
            }
            let now = Instant::now();
            let due: Vec<u64> = self.due.iter().filter(|(_, (t, _))| *t <= now).map(|(id, _)| *id).collect();
            let retry = self.retry_at.is_some_and(|t| t <= now);
            if !due.is_empty() || retry {
                self.retry_at = None;
                self.cycle(&due, false);
            }
        }
    }

    /// Keeps `due` in sync with the config. Interval changes restart that file's timer.
    fn schedule(&mut self, initial: bool) {
        let now = Instant::now();
        let mut next = HashMap::new();
        for f in self.cfg.files.iter().filter(|f| f.enabled) {
            let every = Duration::from_secs(f.interval_min as u64 * 60);
            let at = match self.due.get(&f.id) {
                Some((t, iv)) if *iv == f.interval_min => *t,
                _ if initial => {
                    let last = self.persist.get(&f.id).map(|p| p.last_ok).unwrap_or(0);
                    let since = Duration::from_secs(sys::unix_now().saturating_sub(last).max(0) as u64);
                    now + every.saturating_sub(since).max(Duration::from_secs(30))
                }
                _ => now + every,
            };
            next.insert(f.id, (at, f.interval_min));
        }
        self.due = next;
    }

    fn publish(&self) {
        let mut pending: HashMap<u64, usize> = HashMap::new();
        for (id, files) in staged() {
            pending.insert(id, files.len());
        }
        let due = self.due.clone();
        let persist = self.persist.clone();
        let ids: Vec<u64> = self.cfg.files.iter().map(|f| f.id).collect();
        self.with(|s| {
            s.files.retain(|id, _| ids.contains(id));
            for id in ids {
                let st = s.files.entry(id).or_default();
                st.next_due = due.get(&id).map(|(t, _)| *t);
                st.pending = pending.get(&id).copied().unwrap_or(0);
                if st.last_ok.is_none() {
                    st.last_ok = persist.get(&id).map(|p| p.last_ok).filter(|t| *t > 0);
                }
            }
        });
    }

    fn cycle(&mut self, ids: &[u64], forced: bool) {
        for id in ids {
            let Some(entry) = self.cfg.files.iter().find(|f| f.id == *id).cloned() else { continue };
            if let Some(d) = self.due.get_mut(id) {
                d.0 = Instant::now() + Duration::from_secs(entry.interval_min as u64 * 60);
            }
            self.snapshot_one(&entry, forced);
        }
        self.publish();
        self.upload_pending();
        self.phase(Phase::Idle);
        self.publish();
    }

    fn snapshot_one(&mut self, e: &FileEntry, forced: bool) {
        let name = file_name(&e.path);
        let meta = match std::fs::metadata(&e.path) {
            Ok(m) => m,
            Err(_) => {
                self.log(Level::Warn, format!("{name}: arquivo não encontrado."));
                self.with(|s| s.files.entry(e.id).or_default().last_error = Some("Arquivo não encontrado".into()));
                return;
            }
        };
        self.phase(Phase::Copying(name.clone()));
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let probe = snapshot::probe(&e.path);
        let prev = self.persist.get(&e.id).cloned().unwrap_or_default();
        if self.cfg.skip_unchanged && !forced && !probe.dirty && mtime == prev.last_mtime && prev.last_hash != 0 {
            self.with(|s| s.files.entry(e.id).or_default().note = Some("Sem alterações".into()));
            return;
        }

        let stem = e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = e.path.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
        let dest = staging_for(e.id).join(format!("{stem}_{}{ext}", sys::stamp(sys::unix_now())));

        match snapshot::take(&probe, &e.path, &dest) {
            Ok(source) => {
                let hash = snapshot::fingerprint(&dest).unwrap_or(1);
                if self.cfg.skip_unchanged && !forced && hash == prev.last_hash {
                    let _ = std::fs::remove_file(&dest);
                    self.persist.entry(e.id).or_default().last_mtime = mtime;
                    self.save_persist();
                    self.with(|s| s.files.entry(e.id).or_default().note = Some("Sem alterações".into()));
                    return;
                }
                let p = self.persist.entry(e.id).or_default();
                p.last_hash = hash;
                p.last_mtime = mtime;
                self.save_persist();
                let how = match (source, probe.dirty) {
                    (Source::Live, true) => "com alterações não salvas",
                    (Source::Live, false) => "do Excel aberto",
                    (Source::Disk, _) if probe.open => "da última versão salva",
                    (Source::Disk, _) => "do disco",
                };
                self.log(Level::Info, format!("{name}: cópia criada {how}."));
                self.with(|s| s.files.entry(e.id).or_default().note = None);
                prune(&staging_for(e.id));
            }
            Err(err) => {
                self.log(Level::Err, format!("{name}: {err}"));
                self.with(|s| s.files.entry(e.id).or_default().last_error = Some(err));
            }
        }
    }

    fn upload_pending(&mut self) {
        let staged = staged();
        if staged.is_empty() {
            return;
        }
        // Group by destination so each folder is opened once.
        let mut groups: BTreeMap<String, Vec<(u64, PathBuf)>> = BTreeMap::new();
        for (id, files) in staged {
            let url = match self.cfg.files.iter().find(|f| f.id == id) {
                Some(f) => self.cfg.url_for(f),
                None => self.cfg.default_url.clone(),
            };
            for f in files {
                groups.entry(url.clone()).or_default().push((id, f));
            }
        }

        let timeout = Duration::from_secs(self.cfg.upload_timeout_s.max(60));
        for (url, items) in groups {
            let paths: Vec<PathBuf> = items.iter().map(|(_, p)| p.clone()).collect();
            let id_of: HashMap<PathBuf, u64> = items.iter().map(|(i, p)| (p.clone(), *i)).collect();
            let n = paths.len();
            self.phase(Phase::Uploading(if n == 1 { file_name(&paths[0]) } else { format!("{n} arquivos") }));

            let mut results: Vec<(u64, PathBuf, Result<(), UpErr>)> = Vec::new();
            let shared = self.shared.clone();
            let selectors = self.cfg.upload_candidates();
            let session = uploader::upload_batch(self.cfg.browser, self.cfg.visible_browser, &url, &selectors, &paths, timeout, |p, r| {
                if let Ok(()) = &r {
                    let _ = std::fs::remove_file(p);
                }
                let mut s = shared.lock().unwrap();
                s.phase = Phase::Uploading(file_name(p));
                if let Some(c) = &s.ctx {
                    c.request_repaint();
                }
                drop(s);
                results.push((id_of.get(p).copied().unwrap_or(0), p.to_path_buf(), r));
            });

            for (id, path, r) in results {
                let name = file_name(&path);
                match r {
                    Ok(()) => {
                        let now = sys::unix_now();
                        self.persist.entry(id).or_default().last_ok = now;
                        self.log(Level::Ok, format!("{name} enviado ao OneBox. Cópia local removida."));
                        self.with(|s| {
                            let st = s.files.entry(id).or_default();
                            st.last_ok = Some(now);
                            st.last_error = None;
                            s.needs_login = false;
                            s.sent += 1;
                        });
                        self.error_toasted = false;
                    }
                    Err(e) => self.fail(&[id], &e),
                }
            }
            if let Err(e) = session {
                let ids: Vec<u64> = items.iter().map(|(i, _)| *i).collect();
                self.fail(&ids, &e);
            }
            self.save_persist();
        }
    }

    fn fail(&mut self, ids: &[u64], e: &UpErr) {
        let msg = e.to_string();
        self.log(Level::Err, format!("Upload falhou: {msg} A cópia fica guardada e será reenviada."));
        let login = matches!(e, UpErr::Login(_));
        self.with(|s| {
            for id in ids {
                s.files.entry(*id).or_default().last_error = Some(msg.clone());
            }
            if login {
                s.needs_login = true;
            }
        });
        if !self.error_toasted {
            self.error_toasted = true;
            if login {
                sys::toast("Backup · login necessário", "Abra o app e clique em \"Entrar no OneBox\" para retomar os envios.");
            } else {
                sys::toast("Backup · upload falhou", &msg);
            }
        }
        // Try again in 5 minutes even if the next scheduled backup is further away.
        self.retry_at = Some(Instant::now() + Duration::from_secs(300));
    }

    fn login(&mut self) {
        self.phase(Phase::Login);
        self.log(Level::Info, "Navegador aberto. Faça login no OneBox; a janela fecha sozinha quando terminar.");
        LOGIN_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        match uploader::login_session(self.cfg.browser, self.cfg.default_url.trim(), &LOGIN_CANCEL) {
            Ok(true) => {
                self.log(Level::Ok, "Login no OneBox confirmado. Sessão salva.");
                self.with(|s| s.needs_login = false);
                self.error_toasted = false;
                self.phase(Phase::Idle);
                self.upload_pending();
            }
            Ok(false) => self.log(Level::Warn, "Login não concluído (janela fechada)."),
            Err(e) => self.log(Level::Err, format!("Login: {e}")),
        }
        self.phase(Phase::Idle);
        self.publish();
    }
}

/// Staged copies waiting for upload, per file id, oldest first.
fn staged() -> Vec<(u64, Vec<PathBuf>)> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(staging_dir()) else { return out };
    for d in dirs.flatten() {
        let Some(id) = d.file_name().to_str().and_then(|s| s.parse::<u64>().ok()) else { continue };
        let mut files: Vec<PathBuf> = std::fs::read_dir(d.path())
            .map(|r| r.flatten().map(|f| f.path()).filter(|p| p.is_file()).collect())
            .unwrap_or_default();
        if files.is_empty() {
            continue;
        }
        files.sort();
        out.push((id, files));
    }
    out
}

/// Caps pending copies per file so a long outage does not fill the disk.
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd.flatten().map(|f| f.path()).filter(|p| p.is_file()).collect();
    files.sort();
    while files.len() > KEEP_PENDING {
        let _ = std::fs::remove_file(files.remove(0));
    }
}
