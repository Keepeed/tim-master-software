//! Background worker: checks the ISDP on a timer, folds the exports into the VO history,
//! and raises the toasts (new VOs with the user, VOs past their SLA, login needed).

use crate::vo::config::*;
use crate::vo::isdp::{self, Export, Isdp, IsdpErr};
use crate::vo::store::{Me, SlaState, Source, Store, Vo};
use crate::vo::{sys, xlsx};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub static LOGIN_CANCEL: AtomicBool = AtomicBool::new(false);
const LOG_CAP: usize = 300;
/// VO numbers per Change Query search, and searches per check.
const NUMBERS_PER_QUERY: usize = 50;
const MAX_NUMBER_QUERIES: usize = 4;
/// On the very first check, read this many pages of "passed through me" (100 each).
const BACKFILL_PAGES: u32 = 5;

pub enum Cmd {
    Reload(Config),
    CheckNow,
    SetPaused(bool),
    Login,
    /// Remove these VOs from the control (the user confirmed it).
    Exclude(Vec<String>),
    Quit,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Checking(String),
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

pub struct Shared {
    pub paused: bool,
    pub phase: Phase,
    pub log: VecDeque<LogLine>,
    /// Goes up on every change to `log` (new line, clear): the UI rebuilds its log view only then.
    pub log_rev: u64,
    pub needs_login: bool,
    pub last_ok: i64,
    pub last_error: Option<String>,
    pub next_due: Option<Instant>,
    pub vos: Arc<Vec<Vo>>,
    pub me: String,
    pub me_w3: String,
    /// The old VOControl.exe is still open: the checks wait for it to close (the history shown
    /// is the one it keeps on disk, read-only).
    pub blocked: bool,
    pub ctx: Option<eframe::egui::Context>,
}

impl Shared {
    pub fn new(paused: bool) -> Self {
        Self {
            paused,
            phase: Phase::Idle,
            log: VecDeque::new(),
            log_rev: 0,
            needs_login: false,
            last_ok: 0,
            last_error: None,
            next_due: None,
            vos: Arc::new(Vec::new()),
            me: String::new(),
            me_w3: String::new(),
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

    fn repaint(&self) {
        if let Some(c) = &self.ctx {
            c.request_repaint();
        }
    }
}

pub struct Engine {
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    store: Store,
    /// `store.vos` changed since the UI last got a copy (copying the whole history and having
    /// the UI recompute its numbers only when something changed).
    vos_dirty: bool,
    next_due: Instant,
    error_toasted: bool,
}

/// The history as the panel shows it: only VOs that were with the user, read-only.
fn show_history(cfg: &Config, shared: &Arc<Mutex<Shared>>) {
    let mut st = Store::load();
    st.prune_unrelated();
    let vos: Vec<Vo> = std::mem::take(&mut st.vos).into_values().collect();
    let mut s = shared.lock().unwrap();
    s.vos = Arc::new(vos);
    s.last_ok = st.last_check;
    s.me = cfg.me_name.clone();
    s.me_w3 = cfg.me_w3.clone();
    s.repaint();
}

/// `--preview`: the real history, without the robot.
pub fn preview(cfg: &Config, shared: &Arc<Mutex<Shared>>) {
    show_history(cfg, shared);
    let mut s = shared.lock().unwrap();
    s.push_log(Level::Info, "Prévia: as verificações não rodam nesta janela.".into());
    // For screenshots of the state while the old VOControl.exe is still open.
    s.blocked = std::env::var_os("VOCONTROL_PREVIEW_BLOCKED").is_some();
}

const BLOCKED_MSG: &str = "O Controle de VOs antigo (VOControl.exe) ainda está aberto: as verificações ficam em espera \
                           até ele ser fechado (ícone dele na bandeja → Sair).";

/// Modification time of the history file, to reload it only when the old app saved it.
fn history_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(history_path()).and_then(|m| m.modified()).ok()
}

pub fn spawn(mut cfg: Config, shared: Arc<Mutex<Shared>>, rx: Receiver<Cmd>) {
    std::thread::Builder::new()
        .name("vo-engine".into())
        .spawn(move || {
            // Never two VO robots at once: wait while the old VOControl.exe is open. Meanwhile
            // show the history it keeps (read-only) and refresh it when it saves.
            let mut waited = false;
            let mut seen_mtime = None;
            while !sys::take_vo_lock() {
                if !waited {
                    waited = true;
                    let mut s = shared.lock().unwrap();
                    s.blocked = true;
                    s.push_log(Level::Warn, BLOCKED_MSG.into());
                    s.repaint();
                }
                let mtime = history_mtime();
                if mtime != seen_mtime {
                    seen_mtime = mtime;
                    show_history(&cfg, &shared);
                }
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Cmd::Reload(mut c)) => {
                        if c.me_name.is_empty() {
                            c.me_name = std::mem::take(&mut cfg.me_name);
                            c.me_w3 = std::mem::take(&mut cfg.me_w3);
                        }
                        cfg = c;
                    }
                    Ok(Cmd::SetPaused(p)) => {
                        cfg.paused = p;
                        let mut c = Config::load();
                        c.paused = p;
                        c.save();
                        let mut s = shared.lock().unwrap();
                        s.paused = p;
                        s.repaint();
                    }
                    Ok(Cmd::CheckNow | Cmd::Login | Cmd::Exclude(_)) => {
                        let mut s = shared.lock().unwrap();
                        s.push_log(Level::Warn, "Feche o Controle de VOs antigo primeiro: enquanto ele estiver aberto, é ele quem verifica e grava o histórico.".into());
                        s.repaint();
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
            let retired = sys::claim_vo();
            {
                let mut s = shared.lock().unwrap();
                s.blocked = false;
                s.repaint();
            }
            let mut e = Engine::new(cfg, shared);
            if waited {
                e.log(Level::Ok, "O Controle de VOs antigo foi fechado: as verificações passaram a rodar aqui.");
            }
            if retired {
                e.log(Level::Info, "O Controle de VOs antigo não abre mais com o Windows; este app faz as verificações.");
            }
            e.run(rx);
        })
        .expect("engine thread");
}

impl Engine {
    pub fn new(cfg: Config, shared: Arc<Mutex<Shared>>) -> Self {
        let mut e = Engine { store: Store::load(), vos_dirty: true, next_due: Instant::now() + Duration::from_secs(20), error_toasted: false, cfg, shared };
        e.with(|s| {
            s.me = e.cfg.me_name.clone();
            s.me_w3 = e.cfg.me_w3.clone();
        });
        e.prune();
        e.publish();
        e
    }

    /// Keeps only VOs that were with the user (see `Store::prune_unrelated`).
    fn prune(&mut self) {
        let n = self.store.prune_unrelated();
        if n > 0 {
            self.vos_dirty = true;
            self.store.save();
            self.log(Level::Warn, format!("Removidas do controle {n} VOs que nunca passaram por você (vieram de uma consulta do ISDP sem filtro)."));
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> R {
        let mut s = self.shared.lock().unwrap();
        let r = f(&mut s);
        s.repaint();
        r
    }

    fn log(&self, level: Level, text: impl Into<String>) {
        let text = text.into();
        if crate::vo::browser::tracing() {
            crate::vo::browser::trace(&format!("LOG {text}"));
        }
        self.with(|s| s.push_log(level, text));
    }

    fn phase(&self, p: Phase) {
        self.with(|s| s.phase = p);
    }

    fn step(&self, text: impl Into<String>) {
        self.phase(Phase::Checking(text.into()));
    }

    fn paused(&self) -> bool {
        self.shared.lock().unwrap().paused
    }

    fn publish(&mut self) {
        let vos = std::mem::take(&mut self.vos_dirty).then(|| Arc::new(self.store.vos.values().cloned().collect::<Vec<Vo>>()));
        let (due, last) = (self.next_due, self.store.last_check);
        self.with(|s| {
            if let Some(vos) = vos {
                s.vos = vos;
            }
            s.next_due = Some(due);
            s.last_ok = last;
        });
    }

    fn interval(&self) -> Duration {
        Duration::from_secs(self.cfg.interval_min.max(5) as u64 * 60)
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        self.log(Level::Info, "Controle de VOs iniciado.");
        loop {
            self.publish();
            let wait = if self.paused() {
                Duration::from_secs(300)
            } else {
                self.next_due.saturating_duration_since(Instant::now()).min(Duration::from_secs(300))
            };
            match rx.recv_timeout(wait) {
                Ok(Cmd::Reload(mut c)) => {
                    if c.me_name.is_empty() {
                        c.me_name = self.cfg.me_name.clone();
                        c.me_w3 = self.cfg.me_w3.clone();
                    }
                    let shorter = c.interval_min < self.cfg.interval_min;
                    self.cfg = c;
                    if shorter {
                        self.next_due = self.next_due.min(Instant::now() + self.interval());
                    }
                }
                Ok(Cmd::CheckNow) => self.cycle(true),
                Ok(Cmd::SetPaused(p)) => {
                    self.with(|s| s.paused = p);
                    let mut c = Config::load();
                    c.paused = p;
                    c.save();
                    self.cfg.paused = p;
                    self.log(Level::Info, if p { "Verificações pausadas." } else { "Verificações retomadas." });
                }
                Ok(Cmd::Login) => {
                    if self.login() {
                        self.cycle(false);
                    }
                }
                Ok(Cmd::Exclude(nos)) => {
                    // Start from the disk copy, like a check does, so nothing newer is lost.
                    if let Some(st) = Store::try_load() {
                        self.store = st;
                    }
                    self.vos_dirty = true;
                    let n = self.store.exclude(&nos);
                    if self.store.save() {
                        let list = if nos.len() <= 8 { nos.join(", ") } else { format!("{} e mais {}", nos[..8].join(", "), nos.len() - 8) };
                        self.log(Level::Info, format!("Excluídas do controle por você ({n}): {list}."));
                    } else {
                        self.log(Level::Err, "Não consegui gravar o histórico ao excluir VOs.");
                    }
                    self.publish();
                }
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.alerts();
            if !self.paused() && Instant::now() >= self.next_due {
                self.cycle(false);
            }
        }
    }

    /// One check, with logging, toasts and the next schedule.
    fn cycle(&mut self, interactive: bool) {
        let started = Instant::now();
        let r = self.check(interactive);
        let mut retry = self.interval();
        match r {
            Ok(summary) => {
                self.log(Level::Ok, summary);
                self.error_toasted = false;
                self.with(|s| {
                    s.last_error = None;
                    s.needs_login = false;
                });
            }
            Err(IsdpErr::Login(why)) => {
                self.log(Level::Warn, why.clone());
                self.with(|s| {
                    s.needs_login = true;
                    s.last_error = Some(why);
                });
                if !self.error_toasted {
                    self.error_toasted = true;
                    sys::toast("Controle de VOs · login necessário", "A sessão do ISDP expirou. Abra o app e clique em \"Entrar no ISDP\".");
                }
            }
            Err(IsdpErr::Other(e)) => {
                self.log(Level::Err, format!("A verificação falhou: {e}"));
                self.with(|s| s.last_error = Some(e.clone()));
                if !self.error_toasted {
                    self.error_toasted = true;
                    sys::toast("Controle de VOs · verificação falhou", &e);
                }
                retry = retry.min(Duration::from_secs(15 * 60));
            }
        }
        crate::vo::browser::trace(&format!("ciclo em {:.0}s", started.elapsed().as_secs_f32()));
        self.next_due = Instant::now() + retry;
        self.alerts();
        self.phase(Phase::Idle);
        self.publish();
    }

    /// Opens a visible window for the user to sign in (second factor included).
    fn login(&mut self) -> bool {
        self.phase(Phase::Login);
        self.log(Level::Info, "Navegador aberto. Faça login no ISDP; a janela fecha sozinha quando terminar.");
        LOGIN_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        let ok = match isdp::login(self.cfg.browser, &self.cfg.portal(), &LOGIN_CANCEL) {
            Ok(true) => {
                self.log(Level::Ok, "Login no ISDP confirmado. Sessão salva para as próximas verificações.");
                self.with(|s| {
                    s.needs_login = false;
                    s.last_error = None;
                });
                self.error_toasted = false;
                true
            }
            Ok(false) => {
                self.log(Level::Warn, "Login não concluído (janela fechada).");
                false
            }
            Err(e) => {
                self.log(Level::Err, format!("Login: {e}"));
                false
            }
        };
        self.phase(Phase::Idle);
        ok
    }

    /// Reads the ISDP the way the user does by hand and updates the history.
    pub fn check(&mut self, interactive: bool) -> Result<String, IsdpErr> {
        // Start from the history on disk: another copy of the app (or a test run)
        // may have saved since this one loaded it.
        if let Some(st) = Store::try_load() {
            self.store = st;
        }
        // A check reloads and merges: the UI gets the new history when it ends.
        self.vos_dirty = true;
        self.prune();
        let first_run = self.store.vos.is_empty();
        self.step("Abrindo o ISDP");
        let url = self.cfg.portal();
        let headless = !self.cfg.visible_browser;
        let mut s = match Isdp::start(self.cfg.browser, headless, &url) {
            Ok(s) => s,
            Err(IsdpErr::Login(why)) if interactive => {
                self.log(Level::Warn, format!("{why} Abrindo a janela de login."));
                if !self.login() {
                    return Err(IsdpErr::Login(why));
                }
                self.step("Abrindo o ISDP");
                Isdp::start(self.cfg.browser, headless, &url)?
            }
            Err(e) => return Err(e),
        };
        s.b.save_session();

        if let Some((name, w3)) = s.user() {
            if name != self.cfg.me_name || w3 != self.cfg.me_w3 {
                self.cfg.me_name = name.clone();
                self.cfg.me_w3 = w3.clone();
                let mut c = Config::load();
                c.me_name = name.clone();
                c.me_w3 = w3.clone();
                c.save();
                self.with(|sh| {
                    sh.me = name;
                    sh.me_w3 = w3;
                });
            }
        }
        if self.cfg.me_name.is_empty() || self.cfg.me_w3.is_empty() {
            s.finish();
            return Err(IsdpErr::Other("Não consegui identificar seu usuário no ISDP.".into()));
        }
        let me = Me::new(&self.cfg.me_name);
        let r = self.read_all(&mut s, &me, first_run);
        for t in std::mem::take(&mut s.b.notices) {
            self.log(Level::Info, format!("Aviso do ISDP fechado automaticamente (não mostrar novamente): {t}"));
        }
        let r = match r {
            Err(e) if s.off_network() => Err(format!(
                "{e} · O ISDP está recusando o acesso de fora da rede da Huawei: conecte a VPN e tente de novo."
            )),
            r => r,
        };
        s.finish();
        r.map_err(IsdpErr::Other)
    }

    fn read_all(&mut self, s: &mut Isdp, me: &Me, first_run: bool) -> Result<String, String> {
        let dir = downloads_dir();
        clear_dir(&dir);
        let now = sys::unix_now();
        let mut problems: Vec<String> = Vec::new();
        let mut exports: Vec<(Source, Export)> = Vec::new();

        // 1) Change Approval: what is with the user now.
        self.step("Change Approval · exportando as VOs com você");
        let mut queue_empty = false;
        let mut approval_exported = false;
        match s.export_approval() {
            Ok(Some(e)) => {
                exports.push((Source::Approval, e));
                approval_exported = true;
            }
            Ok(None) => queue_empty = true,
            Err(e) => problems.push(format!("Change Approval: {e}{}", s.b.capture_debug("approval"))),
        }

        // 2) Change Query, History Approvers = user: what already passed through them.
        self.step("Change Query · VOs que passaram por você");
        let mut history_pages_ok = true;
        let mut history_total = 0;
        match s.export_history(&me.name, &self.cfg.me_w3, 1) {
            Ok((e, total)) => {
                history_total = total;
                exports.extend(e.map(|e| (Source::History, e)));
                if !self.store.backfilled && total > 100 {
                    let pages = ((total + 99) / 100).min(BACKFILL_PAGES as i64) as u32;
                    for page in 2..=pages {
                        self.step(format!("Change Query · histórico completo, página {page} de {pages}"));
                        match s.export_history(&me.name, &self.cfg.me_w3, page) {
                            Ok((e, _)) => exports.extend(e.map(|e| (Source::History, e))),
                            Err(e) => {
                                history_pages_ok = false;
                                problems.push(format!("Histórico, página {page}: {e}"));
                                break;
                            }
                        }
                    }
                }
            }
            Err(e) => {
                history_pages_ok = false;
                problems.push(format!("Change Query (History Approvers): {e}{}", s.b.capture_debug("history")));
            }
        }

        // 3) Export list: wait, download, delete.
        let mut seen: HashSet<String> = HashSet::new();
        let mut arrived: Vec<String> = Vec::new();
        let (mut added, mut changed, mut skipped) = (0usize, 0usize, 0usize);
        let mut queue: HashSet<String> = HashSet::new();
        let mut approval_read = queue_empty;
        if !exports.is_empty() {
            self.step("Baixando os exports");
            let only: Vec<Export> = exports.iter().map(|(_, e)| e.clone()).collect();
            let src_of: HashMap<String, Source> = exports.iter().map(|(src, e)| (e.id.clone(), *src)).collect();
            match s.collect(&only, &dir, self.cfg.delete_exports) {
                Ok(c) => {
                    if let Some(w) = c.warning {
                        self.log(Level::Warn, w);
                    }
                    self.store.stale_exports.extend(c.undeleted);
                    for (e, path) in c.files {
                        let src = src_of.get(&e.id).copied().unwrap_or(Source::Query);
                        let rows = xlsx::read(&path);
                        let _ = std::fs::remove_file(&path); // the download is not kept
                        match rows {
                            Ok(rows) => {
                                let m = self.store.merge(&rows, src, now, me);
                                skipped += m.skipped;
                                added += m.added.len();
                                changed += m.changed.len();
                                arrived.extend(m.arrived);
                                if src == Source::Approval {
                                    queue.extend(m.seen.iter().cloned());
                                    approval_read = true;
                                }
                                seen.extend(m.seen);
                            }
                            Err(err) => problems.push(format!("{}: {err}", e.what)),
                        }
                    }
                    if history_pages_ok && history_total > 0 {
                        self.store.backfilled = true;
                    }
                }
                Err(e) => {
                    if self.cfg.delete_exports {
                        self.store.stale_exports.extend(only.iter().map(|e| e.id.clone()));
                    }
                    problems.push(e)
                }
            }
        }
        if approval_read {
            self.store.close_queue(&queue);
        } else if approval_exported {
            problems.push("O export do Change Approval não foi lido; a fila não foi atualizada.".into());
        }

        // 4) Change Query by VO number: open VOs nobody refreshed (approved by a colleague, older ones...).
        let stale = self.store.stale_open(&seen);
        if !stale.is_empty() {
            let take: Vec<String> = stale.iter().take(NUMBERS_PER_QUERY * MAX_NUMBER_QUERIES).cloned().collect();
            let mut ex2: Vec<Export> = Vec::new();
            for (i, chunk) in take.chunks(NUMBERS_PER_QUERY).enumerate() {
                self.step(format!("Change Query · atualizando {} VOs pelo número ({}/{})", take.len(), i + 1, take.len().div_ceil(NUMBERS_PER_QUERY)));
                match s.export_numbers(chunk) {
                    Ok(Some(e)) => ex2.push(e),
                    Ok(None) => {}
                    Err(e) => {
                        problems.push(format!("Change Query (por número): {e}{}", s.b.capture_debug("numbers")));
                        break;
                    }
                }
            }
            if !ex2.is_empty() {
                self.step("Baixando os exports");
                match s.collect(&ex2, &dir, self.cfg.delete_exports) {
                    Ok(c) => {
                        if let Some(w) = c.warning {
                            self.log(Level::Warn, w);
                        }
                        self.store.stale_exports.extend(c.undeleted);
                        for (e, path) in c.files {
                            let rows = xlsx::read(&path);
                            let _ = std::fs::remove_file(&path);
                            match rows {
                                Ok(rows) if rows.len() > NUMBERS_PER_QUERY * 3 => {
                                    problems.push(format!("{}: o export veio com {} linhas, sem o filtro por número; foi descartado.", e.what, rows.len()));
                                }
                                Ok(rows) => {
                                    let m = self.store.merge(&rows, Source::Query, now, me);
                                    skipped += m.skipped;
                                    changed += m.changed.len();
                                    seen.extend(m.seen);
                                }
                                Err(err) => problems.push(format!("{}: {err}", e.what)),
                            }
                        }
                    }
                    Err(e) => {
                        if self.cfg.delete_exports {
                            self.store.stale_exports.extend(ex2.iter().map(|e| e.id.clone()));
                        }
                        problems.push(e)
                    }
                }
            }
        }
        clear_dir(&dir);
        if skipped > 0 {
            self.log(Level::Info, format!("{skipped} linhas dos exports ficaram de fora: VOs que não passaram por você ou que você excluiu do controle."));
        }

        // 5) The robot's exports an earlier check could not delete from the list.
        if self.cfg.delete_exports && !self.store.stale_exports.is_empty() {
            let mut ids = std::mem::take(&mut self.store.stale_exports);
            ids.sort();
            ids.dedup();
            self.step("Limpando exports antigos do robô");
            let left = s.delete_leftovers(&ids);
            if left.len() < ids.len() {
                crate::vo::browser::trace(&format!("exports antigos do robô apagados: {}", ids.len() - left.len()));
            }
            self.store.stale_exports = left;
        }

        if seen.is_empty() && !problems.is_empty() {
            self.store.save();
            return Err(problems.join(" · "));
        }
        self.store.last_check = sys::unix_now();
        if !self.store.save() {
            problems.push("Não consegui gravar o histórico em disco.".into());
        }

        if self.cfg.notify && !first_run && !arrived.is_empty() {
            let list: Vec<String> = arrived
                .iter()
                .filter_map(|n| self.store.vos.get(n))
                .map(|v| if v.site_id.is_empty() { v.no.clone() } else { format!("{} · {}", v.no, v.site_id) })
                .collect();
            let title = if arrived.len() == 1 { "1 VO nova com você".to_string() } else { format!("{} VOs novas com você", arrived.len()) };
            sys::toast(&format!("Controle de VOs · {title}"), &list.join("\n"));
        }
        for p in &problems {
            self.log(Level::Warn, p.clone());
        }

        let with_me = self.store.vos.values().filter(|v| v.with_me).count();
        let mut summary = format!("Verificado: {} VOs no histórico, {with_me} com você", self.store.vos.len());
        if added > 0 {
            summary.push_str(&format!(", {added} novas"));
        }
        if changed > 0 {
            summary.push_str(&format!(", {changed} mudaram de status"));
        }
        summary.push('.');
        if !problems.is_empty() {
            summary.push_str(" Algumas etapas falharam (veja abaixo).");
        }
        Ok(summary)
    }

    /// Toasts VOs with the user that just went past their SLA (once per stage), and
    /// open VOs that reached the total SLA since their first submission (once per VO).
    fn alerts(&mut self) {
        let now = sys::unix_now();
        let (me_h, st_h, total_d) = (self.cfg.sla_me_h, self.cfg.sla_stage_h, self.cfg.sla_total_d);
        let over: Vec<String> = self
            .store
            .vos
            .values()
            .filter(|v| v.counts() && !v.total_alerted && v.total(now, total_d).state == SlaState::Late)
            .map(|v| v.no.clone())
            .collect();
        let late: Vec<String> = self
            .store
            .vos
            .values()
            .filter(|v| v.with_me && !v.late_alerted && v.sla(now, me_h, st_h).state == SlaState::Late)
            .map(|v| v.no.clone())
            .collect();
        if late.is_empty() && over.is_empty() {
            return;
        }
        for n in &late {
            if let Some(v) = self.store.vos.get_mut(n) {
                v.late_alerted = true;
            }
        }
        for n in &over {
            if let Some(v) = self.store.vos.get_mut(n) {
                v.total_alerted = true;
            }
        }
        self.vos_dirty = true;
        self.store.save();
        self.publish();
        if !over.is_empty() {
            let list: Vec<String> = over
                .iter()
                .filter_map(|n| self.store.vos.get(n))
                .map(|v| format!("{} · {} · {} dias", v.no, if v.site_id.is_empty() { &v.du_name } else { &v.site_id }, v.total(now, total_d).elapsed / 86_400))
                .collect();
            self.log(Level::Warn, format!("Passaram de {total_d} dias desde a submissão: {}", list.join("; ")));
            if self.cfg.notify {
                let title = if over.len() == 1 {
                    format!("VO {} passou de {total_d} dias", over[0])
                } else {
                    format!("{} VOs passaram de {total_d} dias", over.len())
                };
                sys::toast(&format!("Controle de VOs · {title}"), &format!("Desde a submissão:\n{}", list.join("\n")));
            }
        }
        if late.is_empty() {
            return;
        }
        if self.cfg.notify {
            let title = if late.len() == 1 {
                format!("VO {} passou do SLA", late[0])
            } else {
                format!("{} VOs com você passaram do SLA", late.len())
            };
            let body = late
                .iter()
                .filter_map(|n| self.store.vos.get(n))
                .map(|v| format!("{} · com você há {}", v.no, sys::span(now - v.stage_start())))
                .collect::<Vec<_>>()
                .join("\n");
            sys::toast(&format!("Controle de VOs · {title}"), &body);
        }
    }
}

fn clear_dir(dir: &std::path::Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
