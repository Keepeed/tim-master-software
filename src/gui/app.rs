//! Tela principal do TIM Master Software (visual "Modelo G", ver `theme`):
//! barra superior com as abas, a área da aba e o rodapé com o estado da execução.
//! - Agendamento de MOS (porte da GUI Tkinter de tms_tool_gui.py): três colunas
//!   (configuração | gráfico "MOS Plan" e blocos de supplier | log);
//! - Emissão de PR (porte do automation-tool): mesmas colunas, ver `pr_tab`;
//! - Controle de VOs e Backup (antes o VOControl.exe): largura inteira, com a
//!   barra secundária de páginas, situação do robô e ação principal (`crate::vo::app`).
//!
//! Só uma execução de MOS/PR por vez; os robôs de VOs e de backup rodam à parte.
//! O X esconde a janela na bandeja (os robôs continuam); "Sair" da bandeja encerra.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui,
    ViewportCommand, pos2, vec2,
};

use super::pr_tab::{self, ACTIONS_H, KPI_W, PrTab};
use super::theme::{
    self, ACCENT, ACCENT_DEEP, ACCENT_TEXT, BG_APP, BG_BAR, BG_CARD_SUB, BG_LOG, BORDER_BUTTON, BORDER_CARD, Bar, ERROR, FIELD_H, Icon, KPI_H,
    Kind, SUCCESS, StepState, TEXT_BODY, TEXT_HINT, TEXT_LABEL, TEXT_MUTED, TEXT_PRIMARY, Theme, WARNING, font, medium, mono,
    mono_medium, modal_body, modal_button, modal_frame, modal_title, semibold,
};
use crate::config::{Paths, default_base_dir, default_chrome_path};
use crate::contacts::{Contacts, Resolved};
use crate::e2e::{DownloadMode, E2E, ExportOptions, LoginStatus, login_test_blocking};
use crate::log::Logger;
use crate::pipeline::{RunOptions, Task, run_pipeline};
use crate::pr::dus::Plan;
use crate::pr::{PrOptions, PrResult};
use crate::state::{AppState, SupplierState};
use crate::table::parse_br_date;
use crate::vo::app::{CREDIT, PreviewPage, Section, VoUi};

/// Espera pelo login manual no "Testar Login" (o export usa 120 s, como o Python).
const LOGIN_TEST_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_LOG_LINES: usize = 5000;
/// Linhas do log desenhadas (as últimas); "Copiar" leva todas.
const LOG_SHOWN: usize = 1500;
const MAX_CHART_BARS: usize = 8;
/// Largura mínima de cada barra do MOS Plan (rótulos "SEM DATA", "+4 datas").
const CHART_SLOT: f32 = 46.0;
const TOPBAR_H: f32 = 52.0;
const FOOTER_H: f32 = 28.0;
/// Margem da área principal e espaço entre colunas e cards.
const GAP: f32 = 16.0;
/// Largura da coluna central no modelo (janela de 1440): as laterais encolhem
/// primeiro, até 300 cada, para o fluxo de 6 etapas caber sem cortar rótulos.
const CENTER_PREF: f32 = 656.0;
/// Altura do card "MOS Plan".
const MOS_TOP_H: f32 = 160.0;

/// Larguras das colunas da esquerda e da direita para a largura útil `w`:
/// 340 | flex | 380 quando cabe; senão as laterais encolhem (até 300 | 300)
/// antes da central, que só fica abaixo de 656 em janela estreita.
fn column_widths(w: f32) -> (f32, f32) {
    let sides = (w - 2.0 * GAP - CENTER_PREF).clamp(600.0, 720.0);
    let t = (sides - 600.0) / 120.0;
    ((300.0 + 40.0 * t).floor(), (300.0 + 80.0 * t).floor())
}

struct SupplierBlock {
    id: u64,
    supplier: String,
    mw_wl: String,
    du_text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Pipeline,
    LoginTest,
    Pr,
}

enum Msg {
    Log(String),
    /// Resultado da emissão de PR (chega antes do `Done`).
    PrResult(Box<PrResult>),
    Done(Job, Result<String, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Mos,
    Pr,
    /// Controle de VOs (Painel, Análises, Ajustes).
    Vo,
    /// Backup das planilhas no OneBox (e os mesmos Ajustes).
    Backup,
}

impl Tab {
    fn from_state(s: &str) -> Self {
        match s {
            "pr" => Tab::Pr,
            "vo" => Tab::Vo,
            "backup" => Tab::Backup,
            _ => Tab::Mos,
        }
    }

    fn state(self) -> &'static str {
        match self {
            Tab::Mos => "mos",
            Tab::Pr => "pr",
            Tab::Vo => "vo",
            Tab::Backup => "backup",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Idle,
    Running,
    Ok,
    Failed,
}

#[derive(Default)]
struct Status {
    contacts: Option<usize>,
    spazio: Option<String>,
    chrome_ok: bool,
    creds_saved: bool,
}

struct Modal {
    title: String,
    body: String,
    /// Cor do título (vermelho nos erros).
    color: Color32,
}

/// Execução esperando a confirmação do passo ISDP.
struct PendingRun {
    tasks: Vec<Task>,
    paths: Paths,
    e2e_file: Option<PathBuf>,
    summary: String,
}

/// Emissão de PR esperando a confirmação.
struct PendingPr {
    plan: Plan,
    opts: PrOptions,
    warnings: Vec<String>,
    /// Pasta AAAAMMDD[.n] que a execução vai criar.
    folder: PathBuf,
}

/// Etapas do pipeline de MOS ("[k/7]" no log); a emissão de PR tem `pr::STEPS`.
const STEPS: u8 = 7;

/// Números do painel de indicadores, calculados das caixas de DUs.
struct Stats {
    suppliers: usize,
    recognized: usize,
    dus: usize,
    dated: usize,
    bars: Vec<Bar>,
}

pub struct TmsApp {
    theme: Theme,
    tab: Tab,
    pr: PrTab,
    pending_pr: Option<PendingPr>,
    show_pr_result: bool,
    base_dir: String,
    chrome_path: String,
    username: String,
    password: String,
    remember: bool,
    auto_export: bool,
    headless: bool,
    isdp: bool,
    pending_run: Option<PendingRun>,
    suppliers: Vec<SupplierBlock>,
    next_id: u64,
    contacts: Option<Contacts>,
    status: Status,
    log: Vec<String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    running: Option<(Job, Instant)>,
    last_job: Option<Job>,
    last_duration: Duration,
    step: u8,
    step_label: String,
    outcome: Outcome,
    modal: Option<Modal>,
    /// "Limpar" pedido nesta aba, esperando confirmação.
    confirm_clear: Option<Tab>,
    confirm_close: bool,
    force_close: bool,
    /// Telas do Controle de VOs e do Backup (None só nos testes de layout de MOS/PR).
    vo: Option<VoUi>,
    /// Janela nativa (0 fora do Windows), para esconder na bandeja.
    hwnd: isize,
    /// `--preview`: só a interface; nada é executado nem gravado.
    preview: bool,
    /// "Sair" confirmado: o próximo pedido de fechar fecha de verdade.
    quitting: bool,
}

impl TmsApp {
    pub fn new(cc: &eframe::CreationContext<'_>, base_override: Option<PathBuf>, vo: VoUi, hwnd: isize) -> Self {
        theme::setup_fonts(&cc.egui_ctx);
        theme::setup_style(&cc.egui_ctx);
        let mut app = Self::with_state(&cc.egui_ctx, AppState::load(), base_override, crate::credentials::load());
        app.vo = Some(vo);
        app.hwnd = hwnd;
        app.preview = crate::vo::is_preview();
        if app.preview {
            match crate::vo::app::preview_page() {
                Some(PreviewPage::Mos) => app.tab = Tab::Mos,
                Some(PreviewPage::Pr) => app.tab = Tab::Pr,
                Some(PreviewPage::Vo(Section::Vos, _)) => app.tab = Tab::Vo,
                Some(PreviewPage::Vo(Section::Backup, _)) => app.tab = Tab::Backup,
                None => {}
            }
        }
        app
    }

    /// App a partir de um estado já lido (os testes de layout montam o seu).
    fn with_state(ctx: &Context, state: AppState, base_override: Option<PathBuf>, (username, password): (String, String)) -> Self {
        let base_dir = base_override
            .map(|p| p.display().to_string())
            .or_else(|| (!state.base_dir.trim().is_empty()).then(|| state.base_dir.clone()))
            .unwrap_or_else(|| default_base_dir().display().to_string());
        let chrome_path = if state.chrome_path.trim().is_empty() { default_chrome_path() } else { state.chrome_path.clone() };
        let (tx, rx) = channel();

        let pr = PrTab::new(&state.pr, &username);
        let mut app = Self {
            theme: Theme::new(ctx),
            tab: Tab::from_state(&state.tab),
            pr,
            pending_pr: None,
            show_pr_result: false,
            base_dir,
            chrome_path,
            remember: !username.is_empty(),
            username,
            password,
            auto_export: state.auto_export,
            headless: state.headless,
            isdp: state.isdp,
            pending_run: None,
            suppliers: Vec::new(),
            next_id: 0,
            contacts: None,
            status: Status::default(),
            log: Vec::new(),
            tx,
            rx,
            running: None,
            last_job: None,
            last_duration: Duration::ZERO,
            step: 0,
            step_label: String::new(),
            outcome: Outcome::Idle,
            modal: None,
            confirm_clear: None,
            confirm_close: false,
            force_close: false,
            vo: None,
            hwnd: 0,
            preview: false,
            quitting: false,
        };
        for s in &state.suppliers {
            let text = s.du_lines.iter().map(|(du, dt)| format!("{du} {dt}").trim().to_string()).collect::<Vec<_>>().join("\n");
            let mw = if s.mw_wl.is_empty() { "WL" } else { s.mw_wl.as_str() };
            app.push_supplier(s.supplier.clone(), mw, text);
        }
        if app.suppliers.is_empty() {
            app.push_supplier(String::new(), "WL", String::new());
        }
        app.reload_contacts(false);
        app.refresh_status();
        app
    }

    fn push_supplier(&mut self, supplier: String, mw_wl: &str, du_text: String) {
        self.suppliers.push(SupplierBlock { id: self.next_id, supplier, mw_wl: mw_wl.to_string(), du_text });
        self.next_id += 1;
    }

    fn paths(&self) -> Paths {
        Paths::new(PathBuf::from(self.base_dir.trim()))
    }

    fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// A aba que aparece: sem as telas de VOs (testes), as abas delas viram a de MOS.
    fn shown_tab(&self) -> Tab {
        match self.tab {
            Tab::Vo | Tab::Backup if self.vo.is_none() => Tab::Mos,
            t => t,
        }
    }

    /// No `--preview` nada é executado: avisa e devolve true.
    fn preview_blocked(&mut self) -> bool {
        if self.preview {
            let body = "Prévia: nada é executado nesta janela (sem e-mails, ISDP, WSD, E2E nem login).";
            self.modal = Some(Modal { title: "Prévia".into(), body: body.into(), color: ACCENT_TEXT });
        }
        self.preview
    }

    /// Total de etapas da execução atual (ou da última).
    fn step_total(&self) -> u8 {
        if self.last_job == Some(Job::Pr) { crate::pr::STEPS } else { STEPS }
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        let total = self.step_total();
        for line in msg.split('\n') {
            if let Some((k, label)) = parse_step(line, total) {
                self.step = k;
                self.step_label = label;
            }
            self.log.push(line.trim_end().to_string());
        }
        if self.log.len() > MAX_LOG_LINES {
            let excess = self.log.len() - MAX_LOG_LINES;
            self.log.drain(..excess);
        }
    }

    // ── Contatos, planilhas e status ──

    fn reload_contacts(&mut self, verbose: bool) {
        let path = self.paths().contacts();
        match Contacts::load(&path) {
            Ok(c) => {
                if verbose {
                    self.push_log(format!("✓ Contatos carregados: {} suppliers na aba Subcon_Dictionary", c.subcon.len()));
                    self.push_log(format!(
                        "  Lista atualizada: {} suppliers ({})",
                        c.supplier_options.len(),
                        c.supplier_options.join(", ")
                    ));
                }
                self.contacts = Some(c);
            }
            Err(e) => {
                self.contacts = None;
                if verbose {
                    if path.exists() {
                        self.push_log(format!("⚠️ Erro ao ler contatos: {e:#}"));
                    } else {
                        self.push_log(format!("⚠️ Contatos_MOS.xlsx não encontrado em {}", self.base_dir.trim()));
                    }
                }
            }
        }
    }

    fn refresh_status(&mut self) {
        let paths = self.paths();
        self.status = Status {
            contacts: self.contacts.as_ref().map(|c| c.subcon.len()),
            spazio: paths.find_spazio().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())),
            chrome_ok: Path::new(self.chrome_path.trim()).is_file(),
            creds_saved: crate::credentials::cred_file().exists(),
        };
    }

    fn validate_sheets(&mut self) {
        self.reload_contacts(false);
        self.refresh_status();
        self.push_log(format!("Validando planilhas em {}...", self.base_dir.trim()));
        match self.status.contacts {
            Some(n) => self.push_log(format!("  ✓ Contatos_MOS.xlsx: {n} suppliers")),
            None => self.push_log("  ⚠️ Contatos_MOS.xlsx não encontrado ou ilegível"),
        }
        match self.status.spazio.clone() {
            Some(name) => self.push_log(format!("  ✓ Spazio: {name}")),
            None => self.push_log("  ⚠️ Spazio*.xlsx não encontrado"),
        }
        if self.status.chrome_ok {
            self.push_log("  ✓ Chrome encontrado");
        } else {
            self.push_log(format!("  ⚠️ Chrome não encontrado em {}", self.chrome_path.trim()));
        }
    }

    /// `max_bars`: quantas barras cabem no gráfico (as datas que sobram viram "+N datas").
    fn stats(&self, max_bars: usize) -> Stats {
        let mut by_date: BTreeMap<NaiveDate, usize> = BTreeMap::new();
        let (mut dus, mut dated, mut no_date, mut invalid, mut recognized) = (0, 0, 0, 0, 0);
        for b in &self.suppliers {
            if let Some(c) = &self.contacts
                && !b.supplier.trim().is_empty()
                && matches!(c.resolve(&b.supplier), Resolved::Found(_))
            {
                recognized += 1;
            }
            for (_, date) in Task::parse_du_text(&b.du_text) {
                dus += 1;
                if date.is_empty() {
                    no_date += 1;
                } else if let Some(d) = parse_br_date(&date) {
                    dated += 1;
                    *by_date.entry(d).or_default() += 1;
                } else {
                    invalid += 1;
                }
            }
        }

        let same_year = by_date.keys().map(|d| d.year()).collect::<std::collections::HashSet<_>>().len() <= 1;
        let fmt = |d: &NaiveDate| {
            let date = if same_year { d.format("%d/%m").to_string() } else { d.format("%d/%m/%y").to_string() };
            format!("{date}\nW{}", d.iso_week().week())
        };
        let dates: Vec<(&NaiveDate, &usize)> = by_date.iter().collect();
        let reserved = usize::from(no_date > 0) + usize::from(invalid > 0);
        let room = max_bars.min(MAX_CHART_BARS).saturating_sub(reserved).max(1);
        let mut bars: Vec<Bar> = Vec::new();
        if dates.len() <= room {
            bars.extend(dates.iter().map(|(d, n)| Bar { label: fmt(d), value: **n, color: ACCENT }));
        } else {
            bars.extend(dates[..room - 1].iter().map(|(d, n)| Bar { label: fmt(d), value: **n, color: ACCENT }));
            let rest: usize = dates[room - 1..].iter().map(|(_, n)| **n).sum();
            bars.push(Bar { label: format!("+{} datas\n", dates.len() - room + 1), value: rest, color: ACCENT });
        }
        if no_date > 0 {
            bars.push(Bar { label: "SEM DATA\n".into(), value: no_date, color: WARNING });
        }
        if invalid > 0 {
            bars.push(Bar { label: "INVÁLIDA\n".into(), value: invalid, color: ERROR });
        }
        Stats { suppliers: self.suppliers.len(), recognized, dus, dated, bars }
    }

    // ── Execução em segundo plano ──

    fn spawn(&mut self, ctx: &Context, job: Job, work: impl FnOnce(&Logger) -> anyhow::Result<String> + Send + 'static) {
        if self.preview_blocked() {
            return;
        }
        let tx = self.tx.clone();
        let log_tx = self.tx.clone();
        let log_ctx = ctx.clone();
        let done_ctx = ctx.clone();
        let logger = Logger::new(move |line: String| {
            let _ = log_tx.send(Msg::Log(line));
            log_ctx.request_repaint();
        });
        self.running = Some((job, Instant::now()));
        self.last_job = Some(job);
        self.outcome = Outcome::Running;
        self.step = 0;
        self.step_label = String::new();
        let spawned = std::thread::Builder::new().name("tms-worker".into()).spawn(move || {
            let result = match std::panic::catch_unwind(AssertUnwindSafe(|| work(&logger))) {
                Ok(Ok(summary)) => Ok(summary),
                Ok(Err(e)) => Err(format!("{e:#}")),
                Err(_) => Err("Erro interno inesperado. Veja o log.".to_string()),
            };
            let _ = tx.send(Msg::Done(job, result));
            done_ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.running = None;
            self.outcome = Outcome::Failed;
            self.show_error("Não foi possível iniciar", &e.to_string());
        }
    }

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.push_log(line),
                Msg::PrResult(res) => self.pr.last = Some(*res),
                Msg::Done(job, result) => {
                    self.last_duration = self.running.map(|(_, t)| t.elapsed()).unwrap_or_default();
                    self.running = None;
                    match result {
                        Ok(summary) => {
                            self.outcome = Outcome::Ok;
                            if job == Job::LoginTest {
                                self.modal = Some(Modal { title: "Login OK".into(), body: summary, color: SUCCESS });
                            }
                            if job == Job::Pr {
                                self.show_pr_result = true;
                            }
                        }
                        Err(e) => {
                            self.outcome = Outcome::Failed;
                            self.push_log(format!("❌ ERRO: {e}"));
                            let title = match job {
                                Job::LoginTest => "Teste de login falhou",
                                Job::Pr => "Erro na emissão de PR",
                                Job::Pipeline => "Erro na execução",
                            };
                            self.show_error(title, &e);
                        }
                    }
                    self.refresh_status();
                }
            }
        }
    }

    fn show_error(&mut self, title: &str, body: &str) {
        self.modal = Some(Modal { title: title.into(), body: body.into(), color: ERROR });
    }

    fn export_options(&self, paths: &Paths) -> ExportOptions {
        ExportOptions {
            chrome_path: PathBuf::from(self.chrome_path.trim()),
            profile_dir: paths.browser_profile(),
            headless: self.headless,
            username: self.username.trim().to_string(),
            password: self.password.clone(),
            download_mode: DownloadMode::Auto,
        }
    }

    /// Mesma regra do Python ao executar: "Lembrar" marcado grava (ou apaga se vazio); desmarcado apaga.
    fn apply_remember(&mut self) {
        if self.remember {
            if !self.username.trim().is_empty() && !self.password.is_empty() {
                match crate::credentials::save(self.username.trim(), &self.password) {
                    Ok(()) => self.push_log("  🔒 Credenciais salvas (criptografadas DPAPI)"),
                    Err(e) => self.push_log(format!("  ⚠️ Falha ao salvar credenciais: {e:#}")),
                }
            } else {
                crate::credentials::clear();
                self.push_log("  🔓 Credenciais não preenchidas — arquivo de senha removido");
            }
        } else if crate::credentials::cred_file().exists() {
            crate::credentials::clear();
            self.push_log("  🔓 Lembrar desmarcado — credenciais salvas foram apagadas");
        }
    }

    fn start_pipeline(&mut self, ctx: &Context) {
        if self.preview_blocked() {
            return;
        }
        let base = PathBuf::from(self.base_dir.trim());
        if !base.is_dir() {
            self.show_error("Pasta do projeto não encontrada", &format!("Verifique a pasta: {}", base.display()));
            return;
        }
        if let Some(b) = self.suppliers.iter().find(|b| b.supplier.trim().is_empty()) {
            let _ = b;
            self.show_error("Supplier sem nome", "Preencha o nome do supplier em todos os blocos.");
            return;
        }
        if let Some(b) = self.suppliers.iter().find(|b| Task::parse_du_text(&b.du_text).is_empty()) {
            let msg = format!("Supplier '{}' sem DUs.", b.supplier.trim());
            self.show_error("Supplier sem DUs", &msg);
            return;
        }
        let e2e_file = if self.auto_export {
            None
        } else {
            match rfd::FileDialog::new()
                .set_title("Selecione o export do E2E (.xlsx)")
                .add_filter("Excel", &["xlsx"])
                .set_directory(&base)
                .pick_file()
            {
                Some(f) => Some(f),
                None => return,
            }
        };

        let tasks: Vec<Task> = self
            .suppliers
            .iter()
            .map(|b| Task::from_du_lines(&b.supplier, &b.mw_wl, &Task::parse_du_text(&b.du_text)))
            .collect();
        let paths = Paths::new(base);
        if self.isdp {
            // O ISDP grava e dispara milestones: confirmar antes de começar.
            let summary = self.isdp_summary(&tasks);
            self.pending_run = Some(PendingRun { tasks, paths, e2e_file, summary });
        } else {
            self.launch_pipeline(ctx, tasks, paths, e2e_file);
        }
    }

    /// Texto da confirmação do ISDP: o que vai ser gravado em cada DU.
    fn isdp_summary(&self, tasks: &[Task]) -> String {
        use crate::contacts::Resolved;
        use crate::isdp::{FINAL_MOS_END, FINAL_MOS_START, TEMPLATE, project_for};
        let first = chrono::Local::now().date_naive().format("01/%m/%Y");
        let mut s = format!(
            "Depois de montar os e-mails, a ferramenta vai abrir o ISDP (template {TEMPLATE}) e, \
             em cada DU que vier no export do E2E:\n\
             • B2B_MOS: Plan End Date = data do MOS · Owner = supplier\n\
             • Material On Site: Plan Start = {first} · Frozen Config = data do MOS · \
             Final MOS = data do MOS {FINAL_MOS_START}–{FINAL_MOS_END} · Owner = supplier\n\
             Salva, confere e só então faz o DISPATCH dos dois milestones. O print vai no corpo de cada e-mail.\n"
        );
        for t in tasks {
            let owner = match self.contacts.as_ref().map(|c| c.resolve(&t.supplier)) {
                Some(Resolved::Found(e)) => e.supplier_full.clone(),
                _ => format!("{} (não encontrado nos contatos)", t.supplier),
            };
            s.push_str(&format!(
                "\n{} — {} → projeto {}\n   Owner: {owner}\n",
                t.supplier,
                t.mw_wl,
                project_for(&t.mw_wl).unwrap_or("?")
            ));
            for du in &t.du_list {
                let d = t.mos_desired.for_du(du);
                s.push_str(&format!("   {du}   {}\n", if d.is_empty() { "sem data — fica fora do ISDP" } else { d }));
            }
        }
        s
    }

    fn launch_pipeline(&mut self, ctx: &Context, tasks: Vec<Task>, paths: Paths, e2e_file: Option<PathBuf>) {
        let total_dus: usize = tasks.iter().map(|t| t.du_list.len()).sum();
        self.push_log("=".repeat(50));
        self.apply_remember();
        self.save_state();
        self.push_log("Iniciando pipeline...");
        self.push_log(format!("Base: {}", paths.base.display()));
        self.push_log(format!("Tasks: {} suppliers, {total_dus} DUs", tasks.len()));

        let opts = RunOptions {
            auto_export: self.auto_export,
            e2e_file,
            export: self.export_options(&paths),
            save_msg: false,
            isdp: self.isdp.then_some(crate::isdp::Mode::Dispatch),
        };
        self.spawn(ctx, Job::Pipeline, move |log| {
            let emails = run_pipeline(&tasks, &paths, &opts, log)?;
            Ok(format!("{} email(s) gerado(s)", emails.len()))
        });
    }

    /// Confere tudo antes de abrir o navegador e pede confirmação.
    fn start_pr(&mut self) {
        if self.preview_blocked() {
            return;
        }
        let v = self.pr.validation();
        let Some(plan) = v.plan else {
            self.show_error("Confira os suppliers e DUs", &v.errors.join("\n"));
            return;
        };
        let base = PathBuf::from(self.base_dir.trim());
        let paths = Paths::new(base.clone());
        let chrome_ok = Path::new(self.chrome_path.trim()).is_file();
        let opts = match self.pr.options(self.export_options(&paths), chrome_ok) {
            Ok(o) => o,
            Err(e) => {
                self.show_error("Emissão de PR", &e);
                return;
            }
        };
        if (opts.rollout == crate::pr::Source::Download || opts.pr_report == crate::pr::Source::Download) && !base.is_dir() {
            // O perfil do Chrome (sessão do W3) fica na pasta do projeto.
            self.show_error("Pasta do projeto não encontrada", &format!("Verifique a pasta: {}", base.display()));
            return;
        }
        let folder = crate::pr::next_run_folder(&opts.output_dir);
        self.pending_pr = Some(PendingPr { plan, opts, warnings: v.warnings, folder });
    }

    fn launch_pr(&mut self, ctx: &Context, plan: Plan, opts: PrOptions) {
        self.push_log("=".repeat(50));
        self.apply_remember();
        self.save_state();
        let tx = self.tx.clone();
        self.spawn(ctx, Job::Pr, move |log| {
            let res = crate::pr::run_blocking(&plan, &opts, log)?;
            let headline = res.headline();
            let _ = tx.send(Msg::PrResult(Box::new(res)));
            Ok(headline)
        });
    }

    fn start_login_test(&mut self, ctx: &Context) {
        if self.preview_blocked() {
            return;
        }
        let base = PathBuf::from(self.base_dir.trim());
        if !base.is_dir() {
            self.show_error("Pasta do projeto não encontrada", &format!("Verifique a pasta: {}", base.display()));
            return;
        }
        self.push_log("=".repeat(50));
        let paths = Paths::new(base);
        let opts = self.export_options(&paths);
        self.spawn(ctx, Job::LoginTest, move |log| {
            let status = login_test_blocking(&opts, &E2E, LOGIN_TEST_TIMEOUT, log)?;
            Ok(match status {
                LoginStatus::SessionValid => {
                    "O E2E abriu já logado (sessão ativa ou login automático da VPN).".to_string()
                }
                LoginStatus::AutoLogin => {
                    "Usuário e senha aceitos pelo W3: o login automático vai funcionar nas próximas execuções.\n\n\
                     Para não precisar digitar de novo, deixe \"Lembrar usuário e senha\" marcado."
                        .to_string()
                }
                LoginStatus::ManualLogin => "Login manual concluído na janela do Chrome.\n\n\
                     O W3 não mantém a sessão depois que o Chrome fecha. Para não precisar logar a cada \
                     execução, preencha usuário e senha, marque \"Lembrar\" e teste de novo."
                    .to_string(),
            })
        });
    }

    // ── Estado salvo ──

    fn save_state(&self) {
        if self.preview {
            return;
        }
        let state = AppState {
            base_dir: self.base_dir.trim().to_string(),
            chrome_path: self.chrome_path.trim().to_string(),
            suppliers: self
                .suppliers
                .iter()
                .map(|b| SupplierState {
                    supplier: b.supplier.trim().to_string(),
                    mw_wl: b.mw_wl.clone(),
                    du_lines: Task::parse_du_text(&b.du_text),
                })
                .collect(),
            auto_export: self.auto_export,
            headless: self.headless,
            isdp: self.isdp,
            tab: self.tab.state().to_string(),
            pr: self.pr.to_state(),
        };
        let _ = state.save();
    }

    /// Ao fechar (como o `_on_close` do Python): credenciais conforme "Lembrar" e estado da tela.
    fn on_close(&mut self) {
        if self.preview {
            // Prévia: não mexe nas credenciais nem no estado salvos.
            return;
        }
        if self.remember {
            if !self.username.trim().is_empty() && !self.password.is_empty() {
                let _ = crate::credentials::save(self.username.trim(), &self.password);
            }
        } else {
            crate::credentials::clear();
        }
        self.save_state();
    }

    /// Fechar: o X esconde na bandeja (os robôs continuam); "Sair" da bandeja encerra,
    /// pedindo confirmação se houver execução de MOS/PR. No preview (sem bandeja) o X fecha.
    fn handle_close(&mut self, ctx: &Context) {
        if crate::vo::QUIT_REQUESTED.swap(false, Ordering::SeqCst) {
            if self.is_running() && !self.force_close {
                self.confirm_close = true;
            } else {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let to_tray = !self.preview && self.vo.is_some() && self.hwnd != 0;
        if to_tray && !self.quitting && !self.force_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.save_state();
            crate::vo::sys::hide_window(self.hwnd);
        } else if self.is_running() && !self.force_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.confirm_close = true;
        } else {
            self.on_close();
        }
    }

    // ── Desenho ──

    /// Barra superior: logo TIM │ MASTER SOFTWARE, abas e logo Huawei.
    fn topbar(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        theme::hline(&p, rect.left(), rect.right(), rect.bottom(), BORDER_CARD);
        let cy = rect.center().y;
        let mut x = rect.left() + 20.0;
        if let Some(l) = &self.theme.tim {
            l.paint(&p, pos2(x, cy - 12.0), 24.0);
            x += l.width(24.0) + 14.0;
        }
        p.vline(x.round() + 0.5, (cy - 11.0)..=(cy + 11.0), Stroke::new(1.0, BORDER_BUTTON));
        x += 15.0;
        let title = p.layout_job(theme::spaced("MASTER SOFTWARE", theme::title_font(17.0), Color32::WHITE, 0.17));
        let title_w = title.size().x;
        p.galley(pos2(x, cy - title.size().y / 2.0), title, Color32::WHITE);
        x += title_w + 28.0;

        let busy = self.running.map(|(job, _)| job);
        let badges = self.vo.as_ref().map(|v| v.badges());
        let mut tabs = vec![(Tab::Mos, "Agendamento de MOS"), (Tab::Pr, "Emissão de PR")];
        if self.vo.is_some() {
            tabs.extend([(Tab::Vo, "Controle de VOs"), (Tab::Backup, "Backup")]);
        }
        let shown = self.shown_tab();
        for (tab, label) in tabs {
            let on = shown == tab;
            let g = p.layout_no_wrap(label.to_owned(), if on { semibold(13.0) } else { medium(13.0) }, Color32::WHITE);
            // Ponto azul na aba que está executando, quando ela não é a aberta.
            let running_here = matches!((busy, tab), (Some(Job::Pipeline), Tab::Mos) | (Some(Job::Pr), Tab::Pr));
            let dot = running_here && !on;
            // Avisos da aba: VOs com você (número) e atenção (ícone com a cor da situação).
            let (count, warn) = match (tab, &badges) {
                (Tab::Vo, Some(b)) => (b.with_me, b.vos.clone()),
                (Tab::Backup, Some(b)) => (0, b.backup.clone()),
                _ => (0, None),
            };
            let count_g = (count > 0).then(|| p.layout_no_wrap(count.to_string(), mono_medium(11.0), TEXT_PRIMARY));
            let count_w = count_g.as_ref().map_or(0.0, |c| (c.size().x + 12.0).max(20.0));
            let mut extra = 0.0;
            if dot {
                extra += 12.0;
            }
            if count_g.is_some() {
                extra += 8.0 + count_w;
            }
            if warn.is_some() {
                extra += 8.0 + 14.0;
            }
            let r = Rect::from_min_max(pos2(x, rect.top()), pos2(x + g.size().x + 28.0 + extra, rect.bottom()));
            let resp = ui.interact(r, theme::id(("tab", label)), Sense::click());
            let color = if on {
                TEXT_PRIMARY
            } else if resp.hovered() {
                TEXT_BODY
            } else {
                TEXT_MUTED
            };
            let gw = g.size().x;
            p.galley_with_override_text_color(pos2(r.left() + 14.0, cy - g.size().y / 2.0), g, color);
            let mut bx = r.left() + 14.0 + gw;
            if dot {
                p.circle_filled(pos2(bx + 9.0, cy), 3.0, ACCENT);
                bx += 12.0;
            }
            let mut tip = Vec::new();
            if let Some(cg) = count_g {
                let pill = Rect::from_min_size(pos2(bx + 8.0, cy - 9.0), vec2(count_w, 18.0));
                p.rect_filled(pill, CornerRadius::same(9), ACCENT_DEEP);
                p.galley(pos2(pill.center().x - cg.size().x / 2.0, pill.center().y - cg.size().y / 2.0), cg, TEXT_PRIMARY);
                bx = pill.right();
                tip.push(if count == 1 { "1 VO aberta com você".to_string() } else { format!("{count} VOs abertas com você") });
            }
            if let Some((wc, wt)) = &warn {
                theme::paint_icon(&p, Icon::Warn, pos2(bx + 8.0 + 7.0, cy), 13.0, *wc);
                tip.push(wt.clone());
            }
            if on {
                p.rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 2.0), r.max), CornerRadius::ZERO, ACCENT);
            }
            let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip.join("\n")) };
            if resp.clicked() {
                self.tab = tab;
            }
            x = r.right();
        }
        if let Some(l) = &self.theme.huawei {
            l.paint(&p, pos2(rect.right() - 20.0 - l.width(26.0), cy - 13.0), 26.0);
        }
    }

    /// Rodapé: estado da execução à esquerda, versão à direita.
    fn footer(&self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let p = ui.painter();
        theme::hline(p, rect.left(), rect.right(), rect.top() + 1.0, BORDER_CARD);
        let cy = rect.center().y;
        let (dot, text) = self.footer_status();
        p.circle_filled(pos2(rect.left() + 23.5, cy), 3.5, dot);
        p.text(pos2(rect.left() + 35.0, cy), Align2::LEFT_CENTER, text, font(11.5), TEXT_MUTED);
        let version = format!("TIM Master Software v{} · {CREDIT}", env!("CARGO_PKG_VERSION"));
        p.text(pos2(rect.right() - 20.0, cy), Align2::RIGHT_CENTER, version, font(11.5), TEXT_MUTED);
    }

    /// Cor do ponto e texto do rodapé.
    fn footer_status(&self) -> (Color32, String) {
        let total = self.step_total();
        let name = |job: Job| match job {
            Job::Pipeline => "Agendamento de MOS",
            Job::Pr => "Emissão de PR",
            Job::LoginTest => "Teste de login",
        };
        match (self.running, self.outcome, self.last_job) {
            (Some((Job::LoginTest, _)), ..) => (ACCENT, "Executando · Testando login".into()),
            (Some((job, _)), ..) => {
                let step = if self.step == 0 { "Iniciando".to_string() } else { format!("Etapa {}/{total}", self.step) };
                // A execução é da outra aba: diz qual.
                let other = match self.shown_tab() {
                    Tab::Mos => job != Job::Pipeline,
                    Tab::Pr => job != Job::Pr,
                    Tab::Vo | Tab::Backup => true,
                };
                let suffix = if other { format!(" · {}", name(job)) } else { String::new() };
                (ACCENT, format!("Executando · {step}{suffix}"))
            }
            (None, Outcome::Ok, Some(Job::LoginTest)) => (SUCCESS, "Login OK".into()),
            (None, Outcome::Ok, Some(job)) => (SUCCESS, format!("{} concluído em {}s", name(job), self.last_duration.as_secs())),
            (None, Outcome::Failed, Some(Job::LoginTest)) => (ERROR, "Teste de login falhou".into()),
            (None, Outcome::Failed, Some(job)) => (ERROR, format!("{} falhou na etapa {}/{total}", name(job), self.step.max(1))),
            _ => (TEXT_MUTED, "Pronto".into()),
        }
    }

    /// Área principal: configuração | aba | log.
    fn body(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let (lw, rw) = column_widths(r.width());
        let left = Rect::from_min_size(r.min, vec2(lw, r.height()));
        let right = Rect::from_min_max(pos2(r.right() - rw, r.top()), r.max);
        let center = Rect::from_min_max(pos2(left.right() + GAP, r.top()), pos2(right.left() - GAP, r.bottom()));
        self.config_card(ui, left);
        match self.shown_tab() {
            Tab::Pr => self.pr_center(ui, center),
            _ => self.mos_center(ui, center),
        }
        self.log_card(ui, right);
    }

    /// Card da coluna da esquerda: Configuração e, abaixo do divisor, as opções da aba.
    fn config_card(&mut self, ui: &mut Ui, rect: Rect) {
        let idle = !self.is_running();
        let ctx = ui.ctx().clone();
        let (mut reload, mut status_dirty, mut test_login, mut validate) = (false, false, false, false);
        theme::paint_card(ui.painter(), rect);
        let mut c = theme::child_ui(ui, rect.shrink(1.0), Layout::top_down(Align::Min));
        ScrollArea::vertical().id_salt("cfg_scroll").auto_shrink(false).show(&mut c, |ui| {
            Frame::new().inner_margin(Margin::same(15)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(idle, |ui| {
                    ui.spacing_mut().item_spacing.y = 9.0;
                    theme::section_label(ui, "Configuração");
                    let hint = (!Path::new(self.base_dir.trim()).is_dir()).then_some(("não encontrada", ERROR));
                    theme::labeled(ui, "Pasta do projeto", hint, |ui| {
                        let (r, pick) = theme::path_field(ui, &mut self.base_dir, "Escolher a pasta do projeto", "");
                        reload |= r.lost_focus();
                        if pick
                            && let Some(d) =
                                rfd::FileDialog::new().set_title("Selecione a pasta do projeto").set_directory(self.base_dir.trim()).pick_folder()
                        {
                            self.base_dir = d.display().to_string();
                            reload = true;
                        }
                    });
                    let hint = (!self.status.chrome_ok).then_some(("não encontrado", ERROR));
                    theme::labeled(ui, "Chrome", hint, |ui| {
                        let (r, pick) = theme::path_field(ui, &mut self.chrome_path, "Escolher o chrome.exe", "");
                        status_dirty |= r.changed();
                        if pick
                            && let Some(f) =
                                rfd::FileDialog::new().set_title("Selecione o chrome.exe").add_filter("Chrome", &["exe"]).pick_file()
                        {
                            self.chrome_path = f.display().to_string();
                            status_dirty = true;
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Login E2E e ISDP (W3)").font(semibold(12.0)).color(TEXT_BODY));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            test_login = theme::button_fit(ui, "Testar Login", Kind::Outline, 26.0, 12.0)
                                .on_hover_text(
                                    "Abre o E2E com estas credenciais e confere o login, sem exportar nada.\n\
                                     Na VPN, o login pode acontecer sozinho.",
                                )
                                .clicked();
                        });
                    });
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.columns(2, |cols| {
                        let w = cols[0].available_width();
                        theme::labeled(&mut cols[0], "Usuário", None, |ui| theme::text_field(ui, &mut self.username, "", w));
                        let w = cols[1].available_width();
                        theme::labeled(&mut cols[1], "Senha", None, |ui| theme::password_field(ui, &mut self.password, w));
                    });
                    // Linha baixa: em coluna estreita os dois quebram sem abrir um buraco.
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
                            let tip = if self.status.creds_saved {
                                "Credenciais salvas (criptografadas pelo Windows): login automático"
                            } else {
                                "Credenciais não salvas"
                            };
                            theme::checkbox(ui, &mut self.remember, "Lembrar usuário e senha").on_hover_text(tip);
                            theme::checkbox(ui, &mut self.headless, "Headless")
                                .on_hover_text("Oculta o navegador. Se o login automático falhar, o Chrome aparece para o login manual.");
                        });
                    });
                    ui.columns(2, |cols| {
                        let w = cols[0].available_width();
                        reload |= theme::button(&mut cols[0], "Carregar Contatos", Kind::Default, vec2(w, FIELD_H), 13.0).clicked();
                        let w = cols[1].available_width();
                        validate = theme::button(&mut cols[1], "Validar Planilhas", Kind::Default, vec2(w, FIELD_H), 13.0).clicked();
                    });

                    ui.add_space(6.0);
                    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(line, CornerRadius::ZERO, BORDER_CARD);
                    ui.add_space(6.0);
                    match self.shown_tab() {
                        Tab::Pr => self.pr.config_ui(ui),
                        _ => self.mos_config(ui),
                    }
                });
            });
        });

        if reload {
            self.reload_contacts(true);
            self.refresh_status();
        } else if status_dirty {
            self.refresh_status();
        }
        if validate {
            self.validate_sheets();
        }
        if test_login && idle {
            self.start_login_test(&ctx);
        }
    }

    /// Seção "Agendamento de MOS" do card de configuração.
    fn mos_config(&mut self, ui: &mut Ui) {
        theme::section_label(ui, "Agendamento de MOS");
        theme::checkbox(ui, &mut self.auto_export, "Export automático do E2E")
            .on_hover_text("Desmarcado: ao executar, você escolhe um export já baixado.");
        theme::checkbox(ui, &mut self.isdp, "Atualizar ISDP (milestones + print)").on_hover_text(
            "Depois de montar os e-mails: preenche B2B_MOS e Material On Site no ISDP, salva, \
             faz o dispatch e coloca o print no corpo do e-mail. Pede confirmação antes.",
        );
        let (text, color) = match self.status.contacts {
            Some(n) => (format!("{n} suppliers"), TEXT_HINT),
            None => ("não encontrado".to_string(), ERROR),
        };
        theme::field_label(ui, "Contatos_MOS.xlsx", Some((&text, color)));
        let (text, color) = match &self.status.spazio {
            Some(name) => (name.clone(), TEXT_HINT),
            None => ("Spazio*.xlsx não encontrado".to_string(), ERROR),
        };
        theme::field_label(ui, "Spazio", Some((&text, color)));
    }

    /// Coluna central da aba MOS: MOS Plan, suppliers e ações.
    fn mos_center(&mut self, ui: &mut Ui, rect: Rect) {
        let idle = !self.is_running();
        let ctx = ui.ctx().clone();
        let top = Rect::from_min_size(rect.min, vec2(rect.width(), MOS_TOP_H));
        let actions = Rect::from_min_max(pos2(rect.left(), rect.bottom() - ACTIONS_H), rect.max);
        let card = Rect::from_min_max(pos2(rect.left(), top.bottom() + GAP), pos2(rect.right(), actions.top() - GAP));
        self.mos_plan_card(ui, top);
        self.mos_suppliers_card(ui, card, idle);

        let mut c = theme::child_ui(ui, actions, Layout::left_to_right(Align::Center));
        c.spacing_mut().item_spacing.x = 10.0;
        let add = c.add_enabled_ui(idle, |ui| theme::button_fit(ui, "+ Adicionar Supplier", Kind::Default, ACTIONS_H, 13.0).clicked()).inner;
        let clear = c.add_enabled_ui(idle, |ui| theme::button_fit(ui, "Limpar", Kind::Default, ACTIONS_H, 13.0).clicked()).inner;
        let run = c
            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                let w = ui.available_width().clamp(150.0, 260.0);
                theme::run_button(ui, idle, "Export E2E e Gerar E-mail(s)", vec2(w, ACTIONS_H))
            })
            .inner;
        if add {
            self.push_supplier(String::new(), "WL", String::new());
        }
        if clear {
            self.confirm_clear = Some(Tab::Mos);
        }
        if run && idle {
            self.start_pipeline(&ctx);
        }
    }

    /// Card "MOS Plan": DUs por data desejada e os indicadores à direita.
    fn mos_plan_card(&self, ui: &mut Ui, rect: Rect) {
        let p = ui.painter().clone();
        theme::paint_card(&p, rect);
        let div = rect.right() - KPI_W;
        p.vline(div - 0.5, (rect.top() + 1.0)..=(rect.bottom() - 1.0), Stroke::new(1.0, BORDER_CARD));
        let t = p.text(pos2(rect.left() + 20.0, rect.top() + 16.0), Align2::LEFT_TOP, "MOS Plan", semibold(13.0), TEXT_PRIMARY);
        let hint = theme::elide(&p, "DUs por data desejada", &font(12.0), div - 20.0 - (t.right() + 10.0));
        p.text(pos2(t.right() + 10.0, t.center().y), Align2::LEFT_CENTER, hint, font(12.0), TEXT_HINT);
        let chart = Rect::from_min_max(pos2(rect.left() + 20.0, rect.top() + 44.0), pos2(div - 20.0, rect.bottom() - 12.0));
        let stats = self.stats((chart.width() / CHART_SLOT).floor().max(1.0) as usize);
        theme::paint_bar_chart(&p, chart, &stats.bars, "Informe DUs com data (dd/mm/aaaa) para ver o plano");

        let sup = if self.contacts.is_some() {
            format!("Suppliers · {} ok", stats.recognized)
        } else {
            "Suppliers · sem contatos".to_string()
        };
        let du_color = if stats.dus > 0 && stats.dated == stats.dus { SUCCESS } else { TEXT_PRIMARY };
        let (x, max_w) = (div + 20.0, KPI_W - 40.0);
        let top = rect.center().y - (2.0 * KPI_H + 14.0) / 2.0;
        theme::paint_kpi(&p, x, top, max_w, &stats.suppliers.to_string(), &sup, TEXT_PRIMARY);
        theme::paint_kpi(&p, x, top + KPI_H + 14.0, max_w, &stats.dus.to_string(), &format!("DUs · {} com data", stats.dated), du_color);
    }

    fn mos_suppliers_card(&mut self, ui: &mut Ui, rect: Rect, idle: bool) {
        let p = ui.painter().clone();
        theme::paint_card(&p, rect);
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 46.0));
        let t = p.text(pos2(header.left() + 16.0, header.center().y), Align2::LEFT_CENTER, "Suppliers", semibold(13.0), TEXT_PRIMARY);
        let hint = theme::elide(&p, "Uma DU por linha: DU dd/mm/aaaa", &font(12.0), header.right() - 16.0 - (t.right() + 10.0));
        p.text(pos2(t.right() + 10.0, header.center().y), Align2::LEFT_CENTER, hint, font(12.0), TEXT_HINT);
        theme::hline(&p, rect.left(), rect.right(), header.bottom(), BORDER_CARD);

        let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        let mut c = theme::child_ui(ui, body, Layout::top_down(Align::Min));
        let mut remove: Option<usize> = None;
        ScrollArea::vertical().id_salt("sup_scroll").auto_shrink(false).show(&mut c, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let options: &[String] = self.contacts.as_ref().map(|c| c.supplier_options.as_slice()).unwrap_or(&[]);
            let can_remove = self.suppliers.len() > 1;
            for (i, b) in self.suppliers.iter_mut().enumerate() {
                if ui.add_enabled_ui(idle, |ui| supplier_block(ui, i + 1, b, options, self.contacts.as_ref(), can_remove)).inner {
                    remove = Some(i);
                }
            }
        });
        if let Some(i) = remove {
            self.suppliers.remove(i);
        }
    }

    fn pr_center(&mut self, ui: &mut Ui, rect: Rect) {
        let idle = !self.is_running();
        let options = pr_tab::supplier_options(self.contacts.as_ref().map(|c| c.supplier_options.as_slice()).unwrap_or(&[]));
        let flow = self.pr_flow();
        let mut c = theme::child_ui(ui, rect, Layout::top_down(Align::Min));
        let action = self.pr.main_ui(&mut c, idle, flow, &options);
        for line in action.logs {
            self.push_log(line);
        }
        if action.run && idle {
            self.start_pr();
        }
        if action.show_last {
            self.show_pr_result = true;
        }
        if action.clear {
            self.confirm_clear = Some(Tab::Pr);
        }
    }

    /// Situação das etapas da emissão de PR para o quadro do fluxo.
    fn pr_flow(&self) -> [StepState; crate::pr::STEPS as usize] {
        let mut flow = [StepState::Pending; crate::pr::STEPS as usize];
        if self.last_job != Some(Job::Pr) {
            return flow;
        }
        let k = self.step as usize; // etapa atual, 1..=6 (0 = começando)
        for (i, s) in flow.iter_mut().enumerate() {
            *s = match self.outcome {
                Outcome::Ok => StepState::Done,
                Outcome::Running if i + 1 < k => StepState::Done,
                Outcome::Running if i + 1 == k => StepState::Active,
                Outcome::Failed if i + 1 < k.max(1) => StepState::Done,
                Outcome::Failed if i + 1 == k.max(1) => StepState::Failed,
                _ => StepState::Pending,
            };
        }
        flow
    }

    /// Card do log: cabeçalho com Copiar/Limpar, progresso da etapa e as linhas.
    fn log_card(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.painter().clone();
        theme::paint_card(&p, rect);
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 52.0));
        p.text(pos2(header.left() + 16.0, header.center().y), Align2::LEFT_CENTER, "Log", semibold(13.0), TEXT_PRIMARY);
        let mut c = theme::child_ui(ui, header.shrink2(vec2(16.0, 12.0)), Layout::right_to_left(Align::Center));
        c.spacing_mut().item_spacing.x = 8.0;
        let clear = small_button(&mut c, "Limpar").on_hover_text("Apaga só o log").clicked();
        if small_button(&mut c, "Copiar").on_hover_text("Copia o log inteiro").clicked() {
            ui.ctx().copy_text(self.log.join("\n"));
        }
        theme::hline(&p, rect.left(), rect.right(), header.bottom(), BORDER_CARD);

        // Progresso: "Etapa N/6 — rótulo", tempo e barra.
        let prog = Rect::from_min_size(pos2(rect.left(), header.bottom()), vec2(rect.width(), 58.0));
        let (frac, color, text, secs) = self.progress();
        let secs = secs.map(|s| format!("{s}s"));
        let secs_w = secs.as_ref().map_or(0.0, |s| p.layout_no_wrap(s.clone(), mono(12.0), TEXT_MUTED).size().x + 12.0);
        let y = prog.top() + 14.0;
        let line = theme::elide(&p, &text, &medium(12.5), prog.width() - 32.0 - secs_w);
        p.text(pos2(prog.left() + 16.0, y), Align2::LEFT_TOP, line, medium(12.5), TEXT_PRIMARY);
        if let Some(s) = secs {
            p.text(pos2(prog.right() - 16.0, y + 1.0), Align2::RIGHT_TOP, s, mono(12.0), TEXT_MUTED);
        }
        theme::paint_progress(&p, Rect::from_min_size(pos2(prog.left() + 16.0, y + 24.0), vec2(prog.width() - 32.0, 6.0)), frac, color);
        theme::hline(&p, rect.left(), rect.right(), prog.bottom(), BORDER_CARD);

        // Corpo: fundo do log, rola sozinho para a última linha.
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, prog.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        let r = theme::RADIUS_CARD - 1;
        p.rect_filled(body, CornerRadius { nw: 0, ne: 0, sw: r, se: r }, BG_LOG);
        let mut c = theme::child_ui(ui, body, Layout::top_down(Align::Min));
        ScrollArea::vertical().id_salt("log_scroll").auto_shrink(false).stick_to_bottom(true).show(&mut c, |ui| {
            Frame::new().inner_margin(Margin::symmetric(15, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let start = self.log.len().saturating_sub(LOG_SHOWN);
                if start > 0 {
                    let more = format!("… {start} linha(s) anteriores: use Copiar para ver tudo");
                    ui.label(RichText::new(more).font(mono(12.0)).color(TEXT_HINT).line_height(Some(22.0)));
                }
                for line in &self.log[start..] {
                    let text = if line.is_empty() { " " } else { line.as_str() };
                    let rich = RichText::new(text).font(mono(12.0)).color(log_color(line)).line_height(Some(22.0));
                    ui.add(egui::Label::new(rich).wrap());
                }
            });
        });
        if clear {
            self.log.clear();
        }
    }

    /// Progresso da execução: fração, cor, texto e segundos (None quando ocioso).
    fn progress(&self) -> (f32, Color32, String, Option<u64>) {
        let total = self.step_total();
        let done = Some(self.last_duration.as_secs());
        match (self.outcome, self.running, self.last_job) {
            (Outcome::Running, Some((Job::Pipeline | Job::Pr, t)), _) => {
                let text = if self.step == 0 {
                    "Iniciando…".to_string()
                } else {
                    format!("Etapa {}/{total} — {}", self.step, self.step_label)
                };
                (self.step as f32 / total as f32, ACCENT, text, Some(t.elapsed().as_secs()))
            }
            (Outcome::Running, Some((Job::LoginTest, t)), _) => {
                let secs = t.elapsed().as_secs_f32();
                (0.15 + 0.7 * ((secs * 0.8).sin() * 0.5 + 0.5), ACCENT, "Testando login".into(), Some(secs as u64))
            }
            (Outcome::Ok, _, Some(Job::LoginTest)) => (1.0, SUCCESS, "Login OK".into(), done),
            (Outcome::Ok, _, _) => (1.0, SUCCESS, "Concluído".into(), done),
            (Outcome::Failed, _, Some(Job::Pipeline | Job::Pr)) => {
                let k = self.step.max(1);
                let label = if self.step_label.is_empty() { String::new() } else { format!(" — {}", self.step_label) };
                (k as f32 / total as f32, ERROR, format!("Falhou na etapa {k}/{total}{label}"), done)
            }
            (Outcome::Failed, ..) => (1.0, ERROR, "Teste de login falhou".into(), done),
            _ => (0.0, ACCENT, "Pronto".into(), None),
        }
    }

    fn modals(&mut self, ctx: &Context) {
        if let Some(m) = &self.modal {
            let mut close = false;
            let color = m.color;
            let resp = egui::Modal::new(egui::Id::unique("msg_modal")).frame(modal_frame()).show(ctx, |ui| {
                ui.set_max_width(520.0);
                modal_title(ui, &m.title, color);
                modal_body(ui, &m.body);
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = modal_button(ui, "OK", Kind::Primary).clicked();
                });
            });
            if close || resp.should_close() {
                self.modal = None;
            }
        }

        if let Some(p) = &self.pending_run {
            let (mut go, mut cancel) = (false, false);
            let resp = egui::Modal::new(egui::Id::unique("isdp_modal")).frame(modal_frame()).show(ctx, |ui| {
                ui.set_max_width(640.0);
                modal_title(ui, "Confirmar atualização no ISDP", WARNING);
                ScrollArea::vertical().max_height(380.0).show(ui, |ui| modal_body(ui, &p.summary));
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    go = modal_button(ui, "Confirmar e executar", Kind::Primary).clicked();
                    cancel = modal_button(ui, "Cancelar", Kind::Default).clicked();
                });
            });
            if cancel || resp.should_close() {
                self.pending_run = None;
            } else if go && let Some(p) = self.pending_run.take() {
                self.launch_pipeline(ctx, p.tasks, p.paths, p.e2e_file);
            }
        }

        if let Some(p) = &self.pending_pr {
            let (mut go, mut cancel) = (false, false);
            let screen = ctx.content_rect();
            let resp = egui::Modal::new(egui::Id::unique("pr_modal")).frame(modal_frame()).show(ctx, |ui| {
                ui.set_width((screen.width() - 80.0).min(640.0));
                modal_title(ui, "Confirmar emissão de PR", ACCENT_TEXT);
                let (n, k) = (p.plan.dus.len(), p.plan.suppliers.len());
                let sub = format!("{n} DU(s) de {k} supplier(s). Confira antes de começar.");
                ui.label(RichText::new(sub).font(font(12.5)).color(TEXT_MUTED));
                ui.add_space(8.0);
                // Só o corpo rola; título e botões ficam sempre à vista.
                ScrollArea::vertical()
                    .id_salt("pr_confirm_scroll")
                    .max_height((screen.height() - 230.0).max(160.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| pr_tab::confirm_ui(ui, &p.plan, &p.opts, &p.warnings, &p.folder));
                ui.add_space(16.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    go = modal_button(ui, "Emitir PR", Kind::Primary).clicked();
                    cancel = modal_button(ui, "Cancelar", Kind::Default).clicked();
                });
            });
            if cancel || resp.should_close() {
                self.pending_pr = None;
            } else if go && let Some(p) = self.pending_pr.take() {
                self.launch_pr(ctx, p.plan, p.opts);
            }
        }

        if self.show_pr_result {
            let mut close = false;
            let mut open: Option<PathBuf> = None;
            match &self.pr.last {
                None => close = true,
                Some(r) => {
                    let resp = egui::Modal::new(egui::Id::unique("pr_result")).frame(modal_frame()).show(ctx, |ui| {
                        ui.set_max_width(640.0);
                        modal_title(ui, "PR pronta", SUCCESS);
                        ui.label(RichText::new(r.headline()).font(semibold(13.5)).color(TEXT_PRIMARY));
                        ui.label(RichText::new(r.folder.display().to_string()).font(mono(12.0)).color(TEXT_MUTED));
                        if !r.warnings.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new("Conferir:").font(semibold(13.0)).color(WARNING));
                            ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                for w in &r.warnings {
                                    modal_body(ui, &format!("• {w}"));
                                }
                            });
                        }
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            for (label, path) in [("Abrir pasta", &r.folder), ("Template WSD", &r.template), ("PR Report", &r.pr_report)] {
                                if ui.add_enabled_ui(path.exists(), |ui| modal_button(ui, label, Kind::Default)).inner.clicked() {
                                    open = Some(path.clone());
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                close = modal_button(ui, "OK", Kind::Primary).clicked();
                            });
                        });
                    });
                    close |= resp.should_close();
                }
            }
            if let Some(p) = open
                && let Err(e) = pr_tab::open_path(&p)
            {
                self.push_log(format!("⚠️ Não foi possível abrir {}: {e}", p.display()));
            }
            if close {
                self.show_pr_result = false;
            }
        }

        if let Some(tab) = self.confirm_clear {
            let (mut yes, mut no) = (false, false);
            let resp = egui::Modal::new(egui::Id::unique("clear_modal")).frame(modal_frame()).show(ctx, |ui| {
                ui.set_max_width(460.0);
                modal_title(ui, "Limpar suppliers e DUs?", WARNING);
                modal_body(ui, "Remove todos os blocos de supplier e as DUs desta aba. A configuração e o log continuam.");
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    yes = modal_button(ui, "Limpar", Kind::Danger).clicked();
                    no = modal_button(ui, "Cancelar", Kind::Default).clicked();
                });
            });
            if yes {
                match tab {
                    Tab::Pr => self.pr.clear_blocks(),
                    Tab::Mos => {
                        self.suppliers.clear();
                        self.push_supplier(String::new(), "WL", String::new());
                    }
                    Tab::Vo | Tab::Backup => {}
                }
                self.confirm_clear = None;
            } else if no || resp.should_close() {
                self.confirm_clear = None;
            }
        }

        if self.confirm_close {
            let (mut keep, mut quit) = (false, false);
            egui::Modal::new(egui::Id::unique("close_modal")).frame(modal_frame()).show(ctx, |ui| {
                ui.set_max_width(480.0);
                modal_title(ui, "Execução em andamento", WARNING);
                modal_body(ui, "Sair agora interrompe a execução em andamento (downloads, e-mails ou PR). Sair mesmo assim?");
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    quit = modal_button(ui, "Sair mesmo assim", Kind::Danger).clicked();
                    keep = modal_button(ui, "Continuar executando", Kind::Default).clicked();
                });
            });
            if keep {
                self.confirm_close = false;
            }
            if quit {
                self.confirm_close = false;
                self.force_close = true;
                // Pode estar escondida na bandeja: mostra para o eframe fechar normalmente.
                if self.hwnd != 0 && !self.preview {
                    crate::vo::sys::show_window(self.hwnd);
                }
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for TmsApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl TmsApp {
    /// A janela inteira (sem o `eframe::Frame`, para rodar nos testes).
    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.drain_messages();
        if let Some(vo) = &mut self.vo {
            vo.refresh();
        }
        if self.is_running() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.handle_close(&ctx);

        egui::Panel::top("topbar")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(TOPBAR_H)
            .frame(Frame::new().fill(BG_BAR))
            .show(ui, |ui| self.topbar(ui));
        egui::Panel::bottom("footer")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(FOOTER_H)
            .frame(Frame::new().fill(BG_BAR))
            .show(ui, |ui| self.footer(ui));
        let shown = self.shown_tab();
        egui::CentralPanel::default().frame(Frame::new().fill(BG_APP).inner_margin(Margin::same(GAP as i8))).show(ui, |ui| {
            match (shown, self.vo.as_mut()) {
                (Tab::Vo, Some(vo)) => vo.show(ui, Section::Vos),
                (Tab::Backup, Some(vo)) => vo.show(ui, Section::Backup),
                _ => self.body(ui),
            }
        });

        self.modals(&ctx);
        if let Some(vo) = &mut self.vo {
            vo.overlays(&ctx);
        }
    }
}

/// Botão pequeno do cabeçalho do log (altura 28, texto 12, 10 de cada lado).
fn small_button(ui: &mut Ui, text: &str) -> egui::Response {
    let w = ui.painter().layout_no_wrap(text.to_owned(), medium(12.0), Color32::WHITE).size().x + 20.0;
    theme::button(ui, text, Kind::Default, vec2(w.ceil(), 28.0), 12.0)
}

/// Cor da linha do log, pelas marcas do Python (✅/✓, ⏳, ⚠️, ❌, [k/6]).
fn log_color(line: &str) -> Color32 {
    let t = line.trim_start();
    if t.starts_with('❌') || t.starts_with('✗') || t.starts_with("Error") || t.contains("ERRO") {
        ERROR
    } else if t.starts_with('⚠') {
        WARNING
    } else if t.starts_with('✅') || t.starts_with('✓') || t.starts_with("🔒") {
        SUCCESS
    } else if t.starts_with('⏳')
        || t.starts_with('⧗')
        || parse_step(t, STEPS).or_else(|| parse_step(t, crate::pr::STEPS)).is_some()
    {
        ACCENT_TEXT
    } else if t.starts_with("===") {
        TEXT_HINT
    } else {
        TEXT_BODY
    }
}

/// "[3/7] Lendo export E2E..." → (3, "Lendo export E2E"), para `total` etapas.
fn parse_step(line: &str, total: u8) -> Option<(u8, String)> {
    let rest = line.trim_start().strip_prefix('[')?;
    let (k, rest) = rest.split_once(&format!("/{total}]"))?;
    let k: u8 = k.parse().ok()?;
    (1..=total).contains(&k).then(|| (k, rest.trim().trim_end_matches("...").trim().to_string()))
}

/// Um bloco de supplier (faixa + caixa de DUs). Devolve `true` se o ✕ foi clicado.
fn supplier_block(ui: &mut Ui, n: usize, b: &mut SupplierBlock, options: &[String], contacts: Option<&Contacts>, can_remove: bool) -> bool {
    let mut remove = false;
    let w = ui.available_width();
    let inner_w = w - 32.0;
    let lines = Task::parse_du_text(&b.du_text);
    let band = Frame::new()
        .fill(BG_CARD_SUB)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(RichText::new(format!("{n}. Supplier")).font(medium(13.0)).color(TEXT_PRIMARY));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if can_remove {
                        remove = theme::icon_button(ui, Icon::Close, FIELD_H, "Remover este supplier").clicked();
                    }
                    let k = lines.len();
                    theme::pill(ui, &format!("{k} DU{}", if k == 1 { "" } else { "s" }), k > 0);
                    let mw = RichText::new(b.mw_wl.clone()).font(mono(12.5));
                    theme::select(ui, ("mw", b.id), 68.0, mw, |ui| {
                        ui.selectable_value(&mut b.mw_wl, "MW".to_string(), "MW");
                        ui.selectable_value(&mut b.mw_wl, "WL".to_string(), "WL");
                    });
                    ui.label(RichText::new("MW/WL").font(medium(12.0)).color(TEXT_LABEL));
                    let sw = ui.available_width();
                    if options.is_empty() {
                        theme::text_field(ui, &mut b.supplier, "Nome do supplier", sw);
                    } else {
                        let shown = if b.supplier.is_empty() {
                            RichText::new("Selecione o supplier…").color(TEXT_HINT)
                        } else {
                            RichText::new(b.supplier.clone())
                        };
                        theme::select(ui, ("supplier", b.id), sw, shown, |ui| {
                            for o in options {
                                ui.selectable_value(&mut b.supplier, o.clone(), o.as_str());
                            }
                        });
                    }
                });
            });
        })
        .response
        .rect;
    if n > 1 {
        theme::hline(ui.painter(), band.left(), band.right(), band.top() + 1.0, BORDER_CARD);
    }
    theme::hline(ui.painter(), band.left(), band.right(), band.bottom(), BORDER_CARD);
    let body = Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.spacing_mut().item_spacing.y = 6.0;
            theme::text_area(ui, theme::id(("mos_dus", b.id)), &mut b.du_text, "20260101000001 01/09/2026", inner_w, 84.0);
            for (color, msg) in block_messages(b, &lines, contacts) {
                ui.label(RichText::new(msg).font(font(12.0)).color(color));
            }
        })
        .response
        .rect;
    theme::hline(ui.painter(), body.left(), body.right(), body.bottom(), BORDER_CARD);
    remove
}

/// Validação ao vivo do bloco (mesmas regras do `validate_tasks`).
fn block_messages(b: &SupplierBlock, lines: &[(String, String)], contacts: Option<&Contacts>) -> Vec<(Color32, String)> {
    let mut out = Vec::new();
    if let Some(c) = contacts
        && !b.supplier.trim().is_empty()
    {
        match c.resolve(&b.supplier) {
            Resolved::Found(entry) => {
                if !b.supplier.trim().eq_ignore_ascii_case(&entry.supplier_full) {
                    out.push((SUCCESS, format!("✓ {}", entry.supplier_full)));
                }
            }
            Resolved::NotFound => out.push((ERROR, "Supplier não encontrado na planilha de contatos.".into())),
            Resolved::Ambiguous(names) => out.push((ERROR, format!("Nome ambíguo: {}. Escolha o nome completo.", names.join(" / ")))),
        }
    }
    let mut errors = Vec::new();
    let mut no_date = 0;
    for (i, (du, date)) in lines.iter().enumerate() {
        if !du.chars().all(|c| c.is_ascii_digit()) {
            errors.push(format!("Linha {}: DU '{du}' inválida (só números).", i + 1));
        }
        if date.is_empty() {
            no_date += 1;
        } else if parse_br_date(date).is_none() {
            errors.push(format!("Linha {}: data '{date}' inválida (use dd/mm/aaaa).", i + 1));
        }
    }
    let extra = errors.len().saturating_sub(3);
    out.extend(errors.into_iter().take(3).map(|e| (ERROR, e)));
    if extra > 0 {
        out.push((ERROR, format!("… e mais {extra} erro(s).")));
    }
    if no_date > 0 {
        out.push((WARNING, format!("{no_date} DU(s) sem data: WEEK e MOS Desired ficarão vazios.")));
    }
    out
}

#[cfg(test)]
mod tests {
    //! Janela inteira sem tela, com as fontes de verdade: textos sobrepostos,
    //! botões cortados e o assert de malha do epaint, do tamanho mínimo ao grande.

    use super::*;
    use crate::state::{PrBlockState, PrState};
    use eframe::egui::{RawInput, epaint::Shape};

    #[derive(Debug)]
    struct Text {
        text: String,
        /// Tinta do texto, já recortada pelo clip.
        ink: Rect,
        /// Fração da tinta que aparece.
        shown: f32,
    }

    /// Fundo de painel (barra ou área principal) pintado por cima da borda de
    /// um card/campo desenhado antes: o painel seguinte invadiu o anterior.
    fn covered_borders(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &Shape, clip: Rect, out: &mut Vec<(bool, Rect)>) {
            match shape {
                Shape::Rect(r) if (r.fill == BG_APP || r.fill == BG_BAR) && r.stroke.width == 0.0 => out.push((true, r.rect.intersect(clip))),
                Shape::Rect(r) if r.stroke.width > 0.0 => out.push((false, r.rect.intersect(clip))),
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                _ => {}
            }
        }
        let mut rects = Vec::new();
        for s in shapes {
            walk(&s.shape, s.clip_rect, &mut rects);
        }
        let mut out = Vec::new();
        for (j, (bg, over)) in rects.iter().enumerate() {
            if !bg {
                continue;
            }
            for (bg2, under) in &rects[..j] {
                let x = over.intersect(*under);
                if !bg2 && under.is_positive() && x.width() > 1.0 && x.height() > 1.0 {
                    out.push(format!("fundo {over:?} cobre a borda {under:?}"));
                }
            }
        }
        out
    }

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<Text> {
        fn walk(shape: &Shape, clip: Rect, out: &mut Vec<Text>) {
            match shape {
                Shape::Text(t) => {
                    let text = t.galley.text().trim().to_string();
                    let ink = t.galley.mesh_bounds.translate(t.pos.to_vec2());
                    if text.is_empty() || ink.area() <= 0.0 {
                        return;
                    }
                    let vis = ink.intersect(clip);
                    let shown = if vis.is_positive() { vis.area() / ink.area() } else { 0.0 };
                    out.push(Text { text, ink: vis, shown });
                }
                Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in shapes {
            walk(&s.shape, s.clip_rect, &mut out);
        }
        out
    }

    fn app(ctx: &Context, tab: &str) -> TmsApp {
        app_with(ctx, tab, true)
    }

    fn app_with(ctx: &Context, tab: &str, with_dus: bool) -> TmsApp {
        let dated = (0..9).map(|i| (format!("2026010100010{i}"), format!("{:02}/09/2026", 1 + i * 3))).collect();
        let state = AppState {
            base_dir: std::env::temp_dir().join("tms_layout_sem_projeto").display().to_string(),
            chrome_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
            suppliers: vec![
                SupplierState { supplier: crate::pr::SUPPLIERS[2].into(), mw_wl: "WL".into(), du_lines: dated },
                SupplierState {
                    supplier: crate::pr::SUPPLIERS[6].into(),
                    mw_wl: "MW".into(),
                    du_lines: vec![("20260101000099".into(), String::new()), ("20260101000098".into(), "31/13/2026".into())],
                },
            ],
            isdp: true,
            tab: tab.into(),
            pr: PrState {
                output_dir: r"C:\Users\alguem\Documents\PRs com um nome de pasta bem comprido\saida".into(),
                boq: r"C:\Users\alguem\Documents\TIM\Item BOQ\MACRO_BOQ_Brazil 2026-2029 MBB FBB frame biddingV1 with new bom codeV1.xlsm".into(),
                download_report: false,
                report_file: r"C:\Users\alguem\Downloads\Target PR Report_1234567890.xlsm".into(),
                blocks: vec![
                    PrBlockState { supplier: crate::pr::SUPPLIERS[2].into(), du_text: "20260101000011\n20260101000012 20260101000011 123".into() },
                    PrBlockState { supplier: crate::pr::SUPPLIERS[6].into(), du_text: "20260101000012".into() },
                ],
                ..PrState::default()
            },
            ..AppState::default()
        };
        let state = if with_dus { state } else { AppState { suppliers: Vec::new(), ..state } };
        TmsApp::with_state(ctx, state, None, ("x00000000".into(), String::new()))
    }

    fn real_ctx() -> Context {
        let ctx = Context::default();
        theme::setup_fonts(&ctx);
        theme::setup_style(&ctx);
        ctx
    }

    /// Alguns quadros (o layout assenta no 2º); devolve os textos do último.
    fn render_app(ctx: &Context, app: &mut TmsApp, w: f32, h: f32) -> Vec<Text> {
        render_full(ctx, app, w, h).0
    }

    fn render_full(ctx: &Context, app: &mut TmsApp, w: f32, h: f32) -> (Vec<Text>, Vec<String>) {
        let input = || RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))), ..Default::default() };
        let mut last = (Vec::new(), Vec::new());
        for _ in 0..4 {
            let mut out = ctx.run_ui(input(), |ui| app.draw(ui));
            out.textures_delta.clear();
            last = (texts(&out.shapes), covered_borders(&out.shapes));
            let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        }
        last
    }

    /// Pares de textos visíveis que se sobrepõem (tinta com tinta).
    fn overlaps(t: &[Text]) -> Vec<String> {
        let mut out = Vec::new();
        for (i, a) in t.iter().enumerate() {
            for b in &t[i + 1..] {
                if a.shown == 0.0 || b.shown == 0.0 {
                    continue;
                }
                let x = a.ink.intersect(b.ink);
                if x.width() > 1.5 && x.height() > 1.5 {
                    out.push(format!("{:?} × {:?}", a.text, b.text));
                }
            }
        }
        out
    }

    /// (largura, altura, escala): mínimo, o modelo (1440×900), Full HD em 125%
    /// maximizada (o arredondamento muda nessa escala) e Full HD em 100%.
    const SIZES: [(f32, f32, f32); 4] = [(1240.0, 640.0, 1.0), (1440.0, 900.0, 1.0), (1536.0, 830.0, 1.25), (1920.0, 1000.0, 1.0)];

    /// Textos que faltam ou aparecem cortados.
    fn missing(t: &[Text], must_show: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        for m in must_show {
            match t.iter().find(|x| x.text.contains(m)) {
                None => out.push(format!("{m:?} não desenhado")),
                Some(x) if x.shown < 0.99 => out.push(format!("{m:?} cortado ({:.0}% visível)", x.shown * 100.0)),
                _ => {}
            }
        }
        out
    }

    /// Textos da área principal que atravessam a divisa entre as colunas.
    fn crossing(t: &[Text], w: f32, h: f32) -> Vec<String> {
        let (lw, rw) = column_widths(w - 2.0 * GAP);
        let borders = [GAP + lw, w - GAP - rw];
        t.iter()
            .filter(|x| x.shown > 0.0 && x.ink.top() > TOPBAR_H + 2.0 && x.ink.bottom() < h - FOOTER_H - 2.0)
            .flat_map(|x| borders.iter().filter(move |b| x.ink.left() < **b - 1.0 && x.ink.right() > **b + 1.0).map(move |b| (x, b)))
            .map(|(x, b)| format!("{:?} atravessa a divisa x={b}", x.text))
            .collect()
    }

    fn check(tab: &str, must_show: &[&str]) {
        check_app(tab, true, must_show);
    }

    fn check_app(tab: &str, with_dus: bool, must_show: &[&str]) {
        let mut problems = Vec::new();
        for (w, h, ppp) in SIZES {
            let ctx = real_ctx();
            ctx.set_pixels_per_point(ppp);
            let mut app = app_with(&ctx, tab, with_dus);
            let (t, covered) = render_full(&ctx, &mut app, w, h);
            for p in missing(&t, must_show).into_iter().chain(crossing(&t, w, h)).chain(covered) {
                problems.push(format!("{w}x{h}: {p}"));
            }
            for o in overlaps(&t) {
                problems.push(format!("{w}x{h}: sobreposição {o}"));
            }
        }
        assert!(problems.is_empty(), "aba {tab}:\n{}", problems.join("\n"));
    }

    #[test]
    fn colunas_do_modelo_e_encolhidas() {
        assert_eq!(column_widths(1440.0 - 32.0), (340.0, 380.0));
        // 1920×1080 em 150%: as laterais cedem e a central fica com a medida do modelo.
        let w = 1280.0 - 32.0;
        let (l, r) = column_widths(w);
        assert_eq!((l, r), (300.0, 300.0));
        assert!(w - l - r - 2.0 * GAP >= 610.0);
        // Janela mínima.
        let w = 1240.0 - 32.0;
        let (l, r) = column_widths(w);
        assert!(w - l - r - 2.0 * GAP >= 570.0, "{l} {r}");
    }

    #[test]
    fn aba_mos_sem_sobreposicao_nem_botao_cortado() {
        check("mos", &["Export E2E e Gerar E-mail(s)", "Adicionar Supplier", "Copiar", "Limpar", "Testar Login", "MOS Plan", "MASTER SOFTWARE"]);
    }

    #[test]
    fn aba_mos_vazia_mensagem_cabe_no_grafico() {
        check_app("mos", false, &["Informe DUs", "Export E2E e Gerar E-mail(s)", "MOS Plan"]);
    }

    #[test]
    fn aba_pr_sem_sobreposicao_nem_botao_cortado() {
        check(
            "pr",
            &[
                "Emitir PR",
                "Adicionar Supplier",
                "Copiar",
                "Limpar",
                "Fluxo da emissão",
                "Rollout",
                "BOM Codes",
                "Histórico",
                "Importar",
                "MASTER SOFTWARE",
                "Emissão de PR",
            ],
        );
    }

    #[test]
    fn janelas_de_confirmacao_e_resultado_cabem_na_janela_minima() {
        let (w, h, _) = SIZES[0];
        let ctx = real_ctx();
        let mut app = app(&ctx, "pr");
        // Confirmação com muitas DUs e avisos.
        let dus: Vec<String> = (0..60).map(|i| format!("2026092410{i:04}")).collect();
        let inputs: Vec<crate::pr::dus::SupplierInput> = crate::pr::SUPPLIERS[..3]
            .iter()
            .zip(dus.chunks(20))
            .map(|(s, d)| crate::pr::dus::SupplierInput { supplier: s.to_string(), du_text: d.join("\n") })
            .collect();
        let plan = crate::pr::dus::validate(&inputs).plan.expect("plano");
        let opts = PrOptions {
            output_dir: PathBuf::from(r"C:\Users\alguem\Documents\PRs com um nome de pasta bem comprido\saida"),
            boq: None,
            requester: "x00000000".into(),
            project: crate::pr::Project::Wl,
            fb2026: true,
            isdp_template: String::new(),
            wsd_url: String::new(),
            rollout: crate::pr::Source::Download,
            pr_report: crate::pr::Source::Download,
            browser: ExportOptions {
                chrome_path: PathBuf::new(),
                profile_dir: PathBuf::new(),
                headless: true,
                username: String::new(),
                password: String::new(),
                download_mode: DownloadMode::default(),
            },
        };
        let warnings = vec!["Bloco 2: 'X' já apareceu antes — as DUs foram somadas.".to_string(); 3];
        let folder = PathBuf::from(r"C:\Users\alguem\Documents\PRs com um nome de pasta bem comprido\saida\20261215.1");
        app.pending_pr = Some(PendingPr { plan, opts, warnings, folder });
        let t = render_app(&ctx, &mut app, w, h);
        let p = missing(
            &t,
            &["Confirmar emissão de PR", "60 DU(s) de 3 supplier(s)", "Emitir PR", "Cancelar", "Pasta da execução", "Baixar do ISDP", "Baixar do WSD", "Sem validação", "SUPPLIERS E DUS", "60 DUs"],
        );
        assert!(p.is_empty(), "confirmação: {p:?}");
        // Caminho comprido: cortado no começo, a pasta do dia fica à vista.
        assert!(t.iter().any(|x| x.text.starts_with('…') && x.text.ends_with("saida\\20261215.1")), "pasta da execução cortada pelo fim");
        app.pending_pr = None;

        // Resultado com pasta comprida e vários avisos.
        app.pr.last = Some(PrResult {
            folder: PathBuf::from(r"C:\Users\alguem\Documents\PRs com um nome de pasta bem comprido\saida\20261214.3"),
            warnings: (0..8).map(|i| format!("Aviso {i}: OC(s) excluída(s) do PR Report por Activity Code fora do BOQ: 1000005 (8800000005). DU(s) fora do Template: 20260101000021")).collect(),
            ..PrResult::default()
        });
        app.show_pr_result = true;
        let t = render_app(&ctx, &mut app, w, h);
        let p = missing(&t, &["PR pronta", "Abrir pasta", "Template WSD", "PR Report", "OK"]);
        assert!(p.is_empty(), "resultado: {p:?}");
        app.show_pr_result = false;

        // "Limpar" pede confirmação; confirmado, volta a um bloco vazio.
        app.confirm_clear = Some(Tab::Pr);
        let t = render_app(&ctx, &mut app, w, h);
        let p = missing(&t, &["Limpar suppliers e DUs?", "Cancelar"]);
        assert!(p.is_empty(), "limpar: {p:?}");
    }

    #[test]
    fn execucao_em_andamento_sem_sobreposicao() {
        for (w, h, ppp) in SIZES {
            let ctx = real_ctx();
            ctx.set_pixels_per_point(ppp);
            let mut app = app(&ctx, "pr");
            app.running = Some((Job::Pr, Instant::now()));
            app.last_job = Some(Job::Pr);
            app.outcome = Outcome::Running;
            for l in [
                "[1/6] Rollout (ISDP)...",
                "✓ 8 OC(s) encontrada(s)",
                "[2/6] OCs...",
                "[3/6] PR Report (WSD)...",
                "Filtrando 8 OC(s)...",
                "✓ 16 linha(s) no WSD",
                "Download Report → PR Report...",
                "⏳ Aguardando o WSD gerar o relatório...",
            ] {
                app.push_log(l);
            }
            let (t, covered) = render_full(&ctx, &mut app, w, h);
            let mut p = missing(&t, &["Executando…", "Executando · Etapa 3/6", "Etapa 3/6 — PR Report (WSD)", "Aguardando o WSD"]);
            p.extend(overlaps(&t));
            p.extend(covered);
            assert!(p.is_empty(), "{w}x{h}: {p:?}");
            assert_eq!(app.pr_flow()[1..4], [StepState::Done, StepState::Active, StepState::Pending]);
        }
    }

    #[test]
    fn cores_do_log() {
        assert_eq!(log_color("✓ 16 linha(s) no WSD"), SUCCESS);
        assert_eq!(log_color("⏳ Aguardando o WSD gerar o relatório..."), ACCENT_TEXT);
        assert_eq!(log_color("[3/6] PR Report (WSD)..."), ACCENT_TEXT);
        assert_eq!(log_color("❌ ERRO: falhou"), ERROR);
        assert_eq!(log_color("⚠️ aviso"), WARNING);
        assert_eq!(log_color("Filtrando 8 OC(s)..."), TEXT_BODY);
    }
}
