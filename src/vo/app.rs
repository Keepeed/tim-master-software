//! Telas do Controle de VOs dentro do TIM Master Software, no visual "Modelo G"
//! (`gui::theme`): a aba "Controle de VOs" (Painel, Análises, Ajustes) e a aba
//! "Backup" (Painel do backup, Ajustes). As duas têm a mesma barra secundária:
//! à esquerda as páginas, à direita a situação do robô e a ação principal dele.
//!
//! A janela, a barra superior e o rodapé são do `gui::app`; aqui só o conteúdo.
//! Números derivados do histórico (contagens do fluxo, `insight::compute`) ficam
//! em cache, recalculados quando muda a lista publicada pelo robô, os SLAs ou o minuto.

use crate::gui::theme::{
    self as t, ACCENT, ACCENT_TEXT, BG_CARD, BG_CARD_SUB, BG_LOG, BG_TRACK, BORDER_CARD, BORDER_ROW,
    BORDER_STEP, ERROR, FIELD_H, Icon, Kind, LINE_STEP, ROW_HOVER, SELECTED_BG, SUCCESS, Segment, TEXT_BODY, TEXT_HINT, TEXT_LABEL,
    TEXT_MUTED, TEXT_PRIMARY, WARNING, bold, font, medium, mono, mono_medium, semibold,
};
use crate::vo::backup::ui::BackupTab;
use crate::vo::charts::{self, Go};
use crate::vo::config::*;
use crate::vo::engine::{self, Cmd, Level, Phase, Shared};
use crate::vo::insight::{self, FLOW, Insight, Period, Stage};
use crate::vo::store::{self, Me, Op, SlaState, Vo};
use crate::vo::sys;
use crate::vo::theme::mix;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Galley, Id, Key, Label, Layout, Order, Pos2, Rect, Response,
    RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use std::collections::{BTreeSet, HashSet};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CREDIT: &str = "Criado por Gabriel Vicente Bonatto | g50055554";
const GAP: f32 = 16.0;
/// Barra secundária (páginas | situação do robô e ação principal) e o espaço abaixo dela.
pub const SUBBAR_H: f32 = 32.0;
const SUBBAR_GAP: f32 = 14.0;
const ROW_H: f32 = 40.0;
/// Uma etapa do quadro do fluxo e o card inteiro.
const NODE_H: f32 = 86.0;
const FLOW_CARD_H: f32 = 14.0 + 14.0 + 8.0 + NODE_H + 14.0;
const BANNER_H: f32 = 36.0;
const DAY: i64 = 86_400;

// ---------------- what the pages are made of ----------------

/// Aba da barra superior que mostra estas telas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Vos,
    Backup,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Board,
    Analytics,
    Backup,
    Settings,
}

/// Página pedida pelo `VOCONTROL_PREVIEW_PAGE` (só no `--preview`): "mos", "pr", ou a aba e página daqui.
pub enum PreviewPage {
    Mos,
    Pr,
    Vo(Section, Page),
}

pub fn preview_page() -> Option<PreviewPage> {
    match std::env::var("VOCONTROL_PREVIEW_PAGE").ok()?.trim().to_lowercase().as_str() {
        "mos" => Some(PreviewPage::Mos),
        "pr" => Some(PreviewPage::Pr),
        "painel" => Some(PreviewPage::Vo(Section::Vos, Page::Board)),
        "analises" | "análises" => Some(PreviewPage::Vo(Section::Vos, Page::Analytics)),
        "ajustes" => Some(PreviewPage::Vo(Section::Vos, Page::Settings)),
        "backup" => Some(PreviewPage::Vo(Section::Backup, Page::Backup)),
        "backup-ajustes" => Some(PreviewPage::Vo(Section::Backup, Page::Settings)),
        _ => None,
    }
}

/// What a step of the flow is, for its tooltip. `row` is what the history says about it.
fn stage_hint(st: Stage, row: Option<&insight::StepRow>) -> String {
    let base = match st {
        Stage::Level(1) => "Primeira aprovação, onde você aprova.".to_string(),
        Stage::Level(n) => format!("Aprovação de nível {n} no ISDP."),
        Stage::Pr => "Emissão da PR, automática ou manual (PR Specialist).".to_string(),
        Stage::Po => "Geração da PO no iBuy.".to_string(),
        Stage::Done => "Concluídas com PO gerada nos últimos 30 dias.".to_string(),
        Stage::Submission => "Com a subcontratada: rascunho, reenvio ou devolvida para ajuste.".to_string(),
        Stage::Closed => "Canceladas ou encerradas sem PO.".to_string(),
    };
    let Some(r) = row else { return base };
    let mut lines = vec![base];
    if !r.role.is_empty() {
        lines.push(format!("Papel: {}", r.role));
    }
    if !r.approver.is_empty() {
        lines.push(format!("Quem mais aprova: {}", r.approver));
    }
    if let Some(m) = r.median {
        lines.push(format!("Tempo mediano até a decisão: {}", charts::dur(m)));
    }
    lines.push("Clique para filtrar a lista.".to_string());
    lines.join("\n")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Filter {
    WithMe,
    Open,
    Late,
    Done,
    Stage(Stage),
}

#[derive(Default, Clone, Copy)]
struct StageStat {
    n: usize,
    late: usize,
}

#[derive(Default)]
struct Stats {
    with_me: usize,
    open: usize,
    /// Open VOs past the stage SLA or the total SLA.
    late: usize,
    /// Open VOs past the total SLA: (number, days since the first submission).
    over: Vec<(String, i64)>,
    finals: usize,
    done_30: usize,
    /// Per step of FLOW.
    stages: [StageStat; FLOW.len()],
}

/// One operation of the ISDP log, told for the timeline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ev {
    Mine,
    Approve,
    Back,
    Cancel,
    Submit,
    Done,
    System,
}

fn ev_color(k: Ev) -> Color32 {
    match k {
        Ev::Mine => ACCENT,
        Ev::Approve | Ev::Done => SUCCESS,
        Ev::Back => WARNING,
        Ev::Cancel => ERROR,
        Ev::Submit => ACCENT_TEXT,
        Ev::System => TEXT_HINT,
    }
}

/// Text, kind, and whether it is routine system noise (left out of the timeline).
fn describe(op: &Op, me: &Me) -> (String, Ev, bool) {
    let mine = me.is(&op.operator);
    let who = if mine {
        "Você".to_string()
    } else {
        match op.operator.trim() {
            "" | "System" | "WBS" => "Sistema".to_string(),
            o => store::person_name(o),
        }
    };
    let r = op.result.trim().to_lowercase();
    let o = op.op.trim();
    let (text, kind, noise) = if o.eq_ignore_ascii_case("Submit") {
        (format!("{who} submeteu a VO"), Ev::Submit, false)
    } else if let Some(n) = o.strip_prefix("Level-").and_then(|x| x.strip_suffix("Approval")) {
        if r.starts_with("agree") {
            (format!("{who} aprovou o nível {n}"), Ev::Approve, false)
        } else if r.contains("previous") {
            (format!("{who} devolveu ao nível anterior (nível {n})"), Ev::Back, false)
        } else if r.contains("submitter") {
            (format!("{who} devolveu à subcontratada (nível {n})"), Ev::Back, false)
        } else if r.contains("specified") {
            (format!("{who} devolveu a um nível anterior (nível {n})"), Ev::Back, false)
        } else if r.contains("invalid") {
            (format!("{who} cancelou a VO (nível {n})"), Ev::Cancel, false)
        } else if r.contains("withdraw") {
            (format!("{who} retirou a VO"), Ev::Cancel, false)
        } else if r.contains("submit") {
            (format!("{who} reenviou a VO (nível {n})"), Ev::Submit, false)
        } else {
            (format!("{who}: {} (nível {n})", op.result.trim()), Ev::System, false)
        }
    } else if o.starts_with("Automatic PR issuance succeeded") {
        ("PR emitida automaticamente".to_string(), Ev::Done, false)
    } else if o.starts_with("Mannul PR issuance succeeded") || o.starts_with("Manual PR issuance succeeded") {
        ("PR emitida manualmente".to_string(), Ev::Done, false)
    } else if o.starts_with("Mannul PR issuing") || o.starts_with("Manual PR issuing") {
        ("A PR automática falhou; seguiu para emissão manual".to_string(), Ev::Back, false)
    } else if o.eq_ignore_ascii_case("Completed") {
        ("Concluída: PO gerada".to_string(), Ev::Done, false)
    } else if o.starts_with("Automatic PR issuing") {
        ("Emissão automática de PR iniciada".to_string(), Ev::System, true)
    } else if o.starts_with("WBS") {
        (format!("{o} ({})", op.result.trim()), Ev::System, true)
    } else if r.contains("withdraw") {
        (format!("{who} retirou a VO"), Ev::Cancel, false)
    } else {
        (format!("{o} · {who}"), Ev::System, false)
    };
    (text, if mine { Ev::Mine } else { kind }, noise)
}

/// Comments worth showing (skips "ok", "agree", "Success"...).
fn worth(comment: &str) -> bool {
    let c = comment.trim().to_lowercase();
    !c.is_empty() && !matches!(c.as_str(), "ok" | "ok." | "agree" | "agreed" | "ok, agree" | "ok,agree" | "success" | "ok agree")
}

/// O que o robô publicou, lido uma vez por quadro.
struct View {
    paused: bool,
    phase: Phase,
    /// O `VOControl.exe` antigo está aberto: o robô daqui espera.
    blocked: bool,
    needs_login: bool,
    last_ok: i64,
    last_error: Option<String>,
    next_due: Option<Instant>,
    vos: Arc<Vec<Vo>>,
    me: Me,
}

/// Números derivados do histórico, guardados até a lista, os SLAs ou o minuto mudarem.
struct Derived {
    key: (usize, u64, (u32, u32, u32), i64),
    /// O histórico sem as VOs que o usuário acabou de excluir.
    vos: Arc<Vec<Vo>>,
    stats: Arc<Stats>,
    /// Todo o histórico: quem trabalha em cada nível e quanto tempo cada etapa leva.
    roster: Arc<Insight>,
}

/// Lista da tabela (índices em `Derived::vos`) para o filtro e a busca atuais.
struct ListCache {
    key: (usize, u64, Filter, String, (u32, u32, u32), i64),
    rows: Arc<Vec<usize>>,
}

/// Avisos para as abas da barra superior.
pub struct Badges {
    /// VOs abertas com você.
    pub with_me: usize,
    /// Algo do robô de VOs pede atenção: (cor, dica).
    pub vos: Option<(Color32, String)>,
    /// Algo do backup pede atenção: (cor, dica).
    pub backup: Option<(Color32, String)>,
}

pub struct VoUi {
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Cmd>,
    url_draft: String,
    /// Página aberta em cada aba.
    vo_page: Page,
    backup_page: Page,
    filter: Filter,
    query: String,
    selected: Option<String>,
    preview: bool,
    /// Frames drawn so far; scroll areas are pinned to the top while the window settles.
    frames: u32,
    /// VOs marked with Ctrl+click, for a bulk action.
    marked: BTreeSet<String>,
    /// VOs waiting for the user to confirm their exclusion.
    confirm: Option<Vec<String>>,
    /// VOs already excluded but still in the last published list (the engine may be busy).
    hidden: HashSet<String>,
    hidden_gen: u64,
    hidden_src: usize,
    /// Period of the Análises tab.
    period: Period,
    /// The spreadsheet backup (formerly the separate Backup Robot).
    backup: BackupTab,
    view: View,
    derived: Option<Derived>,
    list: Option<ListCache>,
    period_cache: Option<((usize, u64, Period, (u32, u32, u32), i64), Arc<Insight>)>,
}

// ---------------- small helpers ----------------

/// "47 min", "1 h 05 min".
fn until(d: Duration) -> String {
    let m = d.as_secs().div_ceil(60);
    if m <= 1 {
        "menos de 1 min".to_string()
    } else if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

/// "18 h" under a day, "12 d" from there on.
fn days(secs: i64) -> String {
    if secs < 3600 {
        "< 1 h".to_string()
    } else if secs < DAY {
        format!("{} h", secs / 3600)
    } else {
        format!("{} d", secs / DAY)
    }
}

/// Vertical scroll area that starts at the top (some widgets nudge it on the first frames).
pub(crate) fn scroll_area(id: &str, frames: u32) -> ScrollArea {
    let a = ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
    if frames < 15 {
        // Prévia (capturas de tela): `VOCONTROL_PREVIEW_SCROLL` desce as áreas que rolam.
        let y = if crate::vo::is_preview() { std::env::var("VOCONTROL_PREVIEW_SCROLL").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0) } else { 0.0 };
        a.vertical_scroll_offset(y)
    } else {
        a
    }
}

/// Inter 400 13 (texto de tabela) e 12 (legenda).
pub(crate) fn f_label() -> FontId {
    font(13.0)
}
pub(crate) fn f_caption() -> FontId {
    font(12.0)
}

/// One line of text, cut with "…" past `max_w`.
pub(crate) fn galley(ui: &Ui, text: impl Into<String>, font: FontId, color: Color32, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_w.max(8.0));
    ui.painter().layout_job(job)
}

/// Paints one line at `pos` (top-left); returns its size.
pub(crate) fn draw(ui: &Ui, pos: Pos2, text: impl Into<String>, font: FontId, color: Color32, max_w: f32) -> Vec2 {
    let g = galley(ui, text, font, color, max_w);
    let size = g.size();
    ui.painter().galley(pos, g, color);
    size
}

/// Paints one line vertically centred on `y`; returns its size.
pub(crate) fn draw_mid(ui: &Ui, x: f32, y: f32, text: impl Into<String>, font: FontId, color: Color32, max_w: f32) -> Vec2 {
    let g = galley(ui, text, font, color, max_w);
    let size = g.size();
    ui.painter().galley(pos2(x, y - size.y / 2.0), g, color);
    size
}

/// Ícone centrado em (x + size/2, y); devolve a largura ocupada (com 5 px de folga).
pub(crate) fn icon_mid(ui: &Ui, icon: Icon, x: f32, y: f32, size: f32, color: Color32) -> f32 {
    t::paint_icon(ui.painter(), icon, pos2(x + size / 2.0, y), size, color);
    size + 5.0
}

fn sla_color(state: SlaState) -> Color32 {
    match state {
        SlaState::Ok => TEXT_BODY,
        SlaState::Near => WARNING,
        SlaState::Late => ERROR,
        SlaState::Done => TEXT_MUTED,
    }
}

/// Ícone que acompanha a cor de SLA (a cor nunca vem sozinha).
fn sla_icon(state: SlaState) -> Option<Icon> {
    match state {
        SlaState::Late => Some(Icon::Flag),
        SlaState::Near => Some(Icon::Clock),
        _ => None,
    }
}

/// Copies `text` to the clipboard and leaves a note for the "Copiado" notice.
pub(crate) fn copy(ctx: &Context, text: impl Into<String>) {
    let text = text.into();
    let now = ctx.input(|i| i.time);
    ctx.copy_text(text.clone());
    ctx.data_mut(|d| d.insert_temp(Id::unique("vo-copied"), (text, now)));
}

/// Rótulo de seção (maiúsculas, Inter 600 11, espaçado) com uma linha fina até a direita.
pub(crate) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    let r = ui.label(t::spaced(&title.to_uppercase(), semibold(11.0), TEXT_MUTED, 0.66)).rect;
    let right = ui.max_rect().right();
    if r.right() + 12.0 < right {
        t::hline(ui.painter(), r.right() + 10.0, right, r.center().y, BORDER_CARD);
    }
    ui.add_space(4.0);
}

pub(crate) fn hairline(ui: &mut Ui) {
    let r = ui.available_rect_before_wrap();
    t::hline(ui.painter(), r.left(), r.right(), ui.cursor().top() + 0.5, BORDER_CARD);
    ui.add_space(1.0);
}

/// Key on the left, wrapped value on the right. The value can be selected (drag or
/// double-click, then Ctrl+C), and a copy button shows on the right while the row is hovered.
fn kv(ui: &mut Ui, key: &str, value: impl Into<String>, color: Color32) {
    let value = value.into();
    if value.trim().is_empty() {
        return;
    }
    let row = ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.allocate_ui_with_layout(vec2(124.0, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(124.0);
            ui.label(RichText::new(key).font(medium(12.0)).color(TEXT_LABEL));
        });
        let w = (ui.available_width() - 32.0).max(80.0);
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            ui.add(Label::new(RichText::new(&value).font(font(13.0)).color(color)).wrap().selectable(true));
        });
        ui.allocate_exact_size(vec2(22.0, 18.0), Sense::click()).1
    });
    let slot = row.inner;
    if ui.rect_contains_pointer(row.response.rect) {
        let c = if slot.hovered() { TEXT_PRIMARY } else { TEXT_MUTED };
        t::paint_icon(ui.painter(), Icon::Copy, slot.rect.center(), 12.0, c);
    }
    let slot = slot.on_hover_text(format!("Copiar {}", key.to_lowercase())).on_hover_cursor(CursorIcon::PointingHand);
    if slot.clicked() {
        copy(ui.ctx(), value.trim());
    }
}

/// Item de menu que copia `text` (só aparece se houver o que copiar).
pub(crate) fn menu_copy(ui: &mut Ui, label: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    if ui.button(RichText::new(label).font(font(13.0)).color(TEXT_PRIMARY)).clicked() {
        copy(ui.ctx(), text.trim());
        ui.close();
    }
}

/// Right-click menu of a VO in the list: copy its fields, or the whole row for Excel.
fn row_menu(ui: &mut Ui, vo: &Vo, me: &Me, marked: &BTreeSet<String>) {
    ui.set_min_width(260.0);
    menu_copy(ui, "Copiar nº da VO", &vo.no);
    menu_copy(ui, "Copiar site", &vo.site_id);
    menu_copy(ui, "Copiar subcontratada", &vo.subcon);
    let item = [vo.item_code.as_str(), vo.item.as_str()].iter().filter(|s| !s.trim().is_empty()).cloned().collect::<Vec<_>>().join(" · ");
    menu_copy(ui, "Copiar item", &item);
    menu_copy(ui, "Copiar PR", &vo.pr_no);
    menu_copy(ui, "Copiar PO", &vo.po_no);
    ui.separator();
    let stage = Stage::of(vo);
    let etapa = if vo.role.is_empty() || vo.is_final() { stage.name().to_string() } else { format!("{} · {}", stage.name(), vo.role) };
    let who: Vec<String> = store::split_people(&vo.handler).iter().map(|p| if me.is(p) { "Você".to_string() } else { store::person_name(p) }).collect();
    let line = [vo.no.clone(), vo.site_id.clone(), vo.subcon.clone(), etapa, vo.status_label(), who.join(", "), sys::full_date(vo.started())].join("\t");
    menu_copy(ui, "Copiar linha (para colar no Excel)", &line);
    if marked.len() > 1 {
        let list = marked.iter().cloned().collect::<Vec<_>>().join("\n");
        menu_copy(ui, &format!("Copiar nºs das {} VOs marcadas", marked.len()), &list);
    }
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
}

/// The people who have the VO now: "Você e mais 5", "Ana Souza, Rui Lima +2".
fn people_short(vo: &Vo, me: &Me) -> String {
    let people = store::split_people(&vo.handler);
    let mine = people.iter().any(|p| me.is(p));
    let others: Vec<String> = people.iter().filter(|p| !me.is(p)).map(|p| store::person_name(p)).collect();
    if mine {
        if others.is_empty() { "Você".to_string() } else { format!("Você e mais {}", others.len()) }
    } else {
        let mut s = others.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
        if others.len() > 2 {
            s.push_str(&format!(" +{}", others.len() - 2));
        }
        s
    }
}

/// Counted (past the subcontractor) and past the stage SLA or the total SLA.
fn is_late(vo: &Vo, now: i64, (me_h, st_h, total_d): (u32, u32, u32)) -> bool {
    vo.counts() && (vo.sla(now, me_h, st_h).state == SlaState::Late || vo.total(now, total_d).state == SlaState::Late)
}

fn keep(f: Filter, vo: &Vo, now: i64, sla: (u32, u32, u32)) -> bool {
    match f {
        Filter::WithMe => vo.with_me && vo.counts(),
        Filter::Open => vo.counts(),
        Filter::Late => is_late(vo, now, sla),
        Filter::Done => vo.is_final(),
        Filter::Stage(s) => Stage::of(vo) == s,
    }
}

fn compute_stats(vos: &[Vo], now: i64, sla: (u32, u32, u32)) -> Stats {
    let mut s = Stats::default();
    for vo in vos {
        match Stage::of(vo) {
            Stage::Done => {
                s.finals += 1;
                if vo.done_at > 0 && now - vo.done_at <= 30 * DAY {
                    s.done_30 += 1;
                }
            }
            Stage::Closed => s.finals += 1,
            // Still with the subcontractor: not counted.
            Stage::Submission => {}
            st => {
                let late = is_late(vo, now, sla);
                if let Some(i) = st.pos() {
                    let g = &mut s.stages[i];
                    g.n += 1;
                    g.late += late as usize;
                }
                s.open += 1;
                s.with_me += vo.with_me as usize;
                s.late += late as usize;
                let tt = vo.total(now, sla.2);
                if tt.state == SlaState::Late {
                    s.over.push((vo.no.clone(), tt.elapsed / DAY));
                }
            }
        }
    }
    s.over.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    s
}

/// Botão principal ocupado: azul com o arco girando e o texto, sem clique.
fn busy_button(ui: &mut Ui, text: &str, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(t::RADIUS), ACCENT.gamma_multiply(0.85));
    let g = p.layout_no_wrap(text.to_owned(), medium(13.0), Color32::WHITE);
    let total = 14.0 + 8.0 + g.size().x;
    let x0 = rect.center().x - total / 2.0;
    t::paint_spinner(p, pos2(x0 + 7.0, rect.center().y), 6.0, ui.input(|i| i.time), Color32::WHITE);
    p.galley(pos2(x0 + 22.0, rect.center().y - g.size().y / 2.0), g, Color32::WHITE);
    ui.ctx().request_repaint_after(Duration::from_millis(60));
}

/// Situação de um robô numa linha: ícone (None = carregando), cor, texto e dica.
pub struct StatusLine {
    pub icon: Option<Icon>,
    pub color: Color32,
    pub text: String,
    pub tip: String,
}

/// Desenha a situação à direita (layout da direita para a esquerda): texto e ícone.
/// Devolve a resposta do texto (clique leva aos Ajustes, onde fica a atividade).
pub(crate) fn status_ui(ui: &mut Ui, s: &StatusLine, max_w: f32) -> Response {
    let text_color = if s.color == ERROR { ERROR } else { TEXT_LABEL };
    let g = galley(ui, s.text.clone(), medium(12.5), text_color, max_w.max(60.0));
    let (rect, resp) = ui.allocate_exact_size(g.size(), Sense::click());
    ui.painter().galley(rect.min, g, text_color);
    let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    match s.icon {
        Some(i) => {
            t::paint_icon(ui.painter(), i, ir.center(), 13.0, s.color);
        }
        None => {
            t::paint_spinner(ui.painter(), ir.center(), 5.5, ui.input(|i| i.time), ACCENT);
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
    }
    if s.tip.is_empty() { resp } else { resp.on_hover_text(&s.tip).on_hover_cursor(CursorIcon::PointingHand) }
}

// ---------------- the component ----------------

impl VoUi {
    /// Telas do Controle de VOs com o que `vo::start` carregou (o `vo::attach_window` já foi chamado).
    pub fn new(rt: crate::vo::Runtime) -> Self {
        let crate::vo::Runtime { cfg, shared, tx, backup_cfg, backup_shared, backup_tx, preview, .. } = rt;
        let backup = BackupTab::new(backup_cfg, backup_shared, backup_tx, preview);
        let has_mine = shared.lock().map(|s| s.vos.iter().any(|v| v.with_me && !v.is_final())).unwrap_or(false);
        let (mut vo_page, mut backup_page) = (Page::Board, Page::Backup);
        if preview {
            match preview_page() {
                Some(PreviewPage::Vo(Section::Vos, p)) => vo_page = p,
                Some(PreviewPage::Vo(Section::Backup, p)) => backup_page = p,
                _ => {}
            }
        }
        let paused = cfg.paused;
        Self {
            url_draft: cfg.portal(),
            cfg,
            shared,
            tx,
            vo_page,
            backup_page,
            filter: if has_mine { Filter::WithMe } else { Filter::Open },
            query: String::new(),
            // Preview only: open a VO directly (for screenshots).
            selected: if preview { std::env::var("VOCONTROL_PREVIEW_VO").ok().filter(|s| !s.trim().is_empty()) } else { None },
            preview,
            frames: 0,
            marked: BTreeSet::new(),
            // Preview only: show the confirmation for these VOs (for screenshots).
            confirm: if preview { std::env::var("VOCONTROL_PREVIEW_CONFIRM").ok().map(|l| l.split(',').map(String::from).collect()) } else { None },
            hidden: HashSet::new(),
            hidden_gen: 0,
            hidden_src: 0,
            period: Period::All,
            backup,
            view: View {
                paused,
                phase: Phase::Idle,
                blocked: false,
                needs_login: false,
                last_ok: 0,
                last_error: None,
                next_due: None,
                vos: Arc::new(Vec::new()),
                me: Me::default(),
            },
            derived: None,
            list: None,
            period_cache: None,
        }
    }

    fn sla(&self) -> (u32, u32, u32) {
        (self.cfg.sla_me_h, self.cfg.sla_stage_h, self.cfg.sla_total_d)
    }

    fn sla_insight(&self) -> insight::Sla {
        insight::Sla { me_h: self.cfg.sla_me_h, stage_h: self.cfg.sla_stage_h, total_d: self.cfg.sla_total_d }
    }

    /// Uma vez por quadro, em qualquer aba: lê o que o robô publicou e atualiza os números em cache.
    pub fn refresh(&mut self) {
        self.frames = self.frames.saturating_add(1);
        {
            let s = self.shared.lock().unwrap();
            let v = &mut self.view;
            v.paused = s.paused;
            if v.phase != s.phase {
                v.phase = s.phase.clone();
            }
            v.needs_login = s.needs_login;
            v.blocked = s.blocked;
            v.last_ok = s.last_ok;
            if v.last_error != s.last_error {
                v.last_error = s.last_error.clone();
            }
            v.next_due = s.next_due;
            if !Arc::ptr_eq(&v.vos, &s.vos) {
                v.vos = s.vos.clone();
            }
            if v.me.name != s.me {
                v.me = Me::new(&s.me);
            }
            if !s.me.is_empty() && s.me != self.cfg.me_name {
                self.cfg.me_name = s.me.clone();
                self.cfg.me_w3 = s.me_w3.clone();
            }
        }
        self.cfg.paused = self.view.paused;
        self.derive(sys::unix_now());
    }

    fn derive(&mut self, now: i64) {
        let src = Arc::as_ptr(&self.view.vos) as usize;
        if !self.hidden.is_empty() && src != self.hidden_src {
            // Excluded VOs stay out of sight until the engine publishes the list without them.
            let present: HashSet<&str> = self.view.vos.iter().map(|x| x.no.as_str()).collect();
            let before = self.hidden.len();
            self.hidden.retain(|n| present.contains(n.as_str()));
            if self.hidden.len() != before {
                self.hidden_gen += 1;
            }
        }
        self.hidden_src = src;
        let key = (src, self.hidden_gen, self.sla(), now / 60);
        if self.derived.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        let vos = if self.hidden.is_empty() {
            self.view.vos.clone()
        } else {
            Arc::new(self.view.vos.iter().filter(|x| !self.hidden.contains(&x.no)).cloned().collect())
        };
        let stats = compute_stats(&vos, now, self.sla());
        let roster = insight::compute(&vos, Period::All, now, sys::local_offset(), &self.view.me, self.sla_insight());
        self.derived = Some(Derived { key, vos, stats: Arc::new(stats), roster: Arc::new(roster) });
    }

    fn data(&self) -> (Arc<Vec<Vo>>, Arc<Stats>, Arc<Insight>) {
        match &self.derived {
            Some(d) => (d.vos.clone(), d.stats.clone(), d.roster.clone()),
            None => (Arc::new(Vec::new()), Arc::new(Stats::default()), Arc::new(Insight::default())),
        }
    }

    /// Avisos para as abas da barra superior.
    pub fn badges(&self) -> Badges {
        let with_me = self.derived.as_ref().map_or(0, |d| d.stats.with_me);
        let v = &self.view;
        let vos = if v.blocked {
            Some((WARNING, "Controle de VOs em espera: feche o VOControl antigo (bandeja → Sair).".to_string()))
        } else if v.phase == Phase::Idle && v.needs_login {
            Some((ERROR, "Sessão do ISDP expirada: entre de novo para o robô voltar a verificar.".to_string()))
        } else if v.phase == Phase::Idle && v.last_error.is_some() {
            Some((ERROR, "A última verificação de VOs falhou.".to_string()))
        } else {
            None
        };
        let bv = self.backup.view();
        let bs = self.backup.status(&bv);
        let backup = if bv.blocked {
            Some((WARNING, "Backup em espera: feche o Backup Robot separado (bandeja → Sair).".to_string()))
        } else if bs.icon.is_some() && bs.color == ERROR {
            Some((ERROR, bs.text))
        } else {
            None
        };
        Badges { with_me, vos, backup }
    }

    pub fn page(&self, section: Section) -> Page {
        match section {
            Section::Vos => self.vo_page,
            Section::Backup => self.backup_page,
        }
    }

    /// O conteúdo de uma das duas abas na área central (`ui.max_rect()`, já com as margens).
    pub fn show(&mut self, ui: &mut Ui, section: Section) {
        ui.ctx().request_repaint_after(Duration::from_millis(1000));
        if self.confirm.is_none() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.selected = None;
            self.marked.clear();
        }
        let full = ui.max_rect();
        let bar = Rect::from_min_size(full.min, vec2(full.width(), SUBBAR_H));
        self.subbar(ui, bar, section);
        let body = Rect::from_min_max(pos2(full.left(), bar.bottom() + SUBBAR_GAP), full.max);
        match self.page(section) {
            Page::Board => self.board(ui, body),
            Page::Analytics => self.analytics(ui, body),
            Page::Backup => self.backup.page(ui, body, self.frames),
            Page::Settings => self.settings_page(ui, body),
        }
    }

    /// Diálogo de exclusão e o aviso "Copiado" (por cima de tudo, em qualquer aba).
    pub fn overlays(&mut self, ctx: &Context) {
        self.confirm_dialog(ctx);
        copied_notice(ctx);
    }

    /// Sends the confirmed exclusion to the engine and hides those VOs right away.
    fn exclude(&mut self, nos: Vec<String>) {
        if self.selected.as_ref().is_some_and(|s| nos.contains(s)) {
            self.selected = None;
        }
        for n in &nos {
            self.marked.remove(n);
        }
        self.hidden.extend(nos.iter().cloned());
        self.hidden_gen += 1;
        if !self.preview {
            let _ = self.tx.send(Cmd::Exclude(nos));
        }
    }

    /// "Excluir do controle?" no diálogo do programa. Cancelar, Esc ou Excluir.
    fn confirm_dialog(&mut self, ctx: &Context) {
        let Some(nos) = self.confirm.clone() else { return };
        let mut decision: Option<bool> = None;
        let resp = egui::Modal::new(Id::unique("vo-confirm-exclude")).frame(t::modal_frame()).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            let n = nos.len();
            let title = if n == 1 { format!("Excluir a VO {} do controle?", nos[0]) } else { format!("Excluir {n} VOs do controle?") };
            t::modal_title(ui, &title, WARNING);
            if n > 1 {
                let mut list = nos.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
                if n > 12 {
                    list.push_str(&format!(" e mais {}", n - 12));
                }
                ui.label(RichText::new(list).font(mono(12.5)).color(TEXT_BODY));
            }
            let it = if n == 1 { "Ela sai" } else { "Elas saem" };
            t::modal_body(
                ui,
                &format!("{it} do painel e do histórico deste computador, e o robô não traz de volta nas próximas verificações. Nada muda no ISDP."),
            );
            let back = if n == 1 {
                "Se ela voltar para a sua fila do Change Approval, reaparece."
            } else {
                "Se uma delas voltar para a sua fila do Change Approval, reaparece."
            };
            ui.label(RichText::new(back).font(font(12.5)).color(TEXT_MUTED));
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if t::modal_button(ui, if n == 1 { "Excluir" } else { "Excluir todas" }, Kind::Danger).clicked() {
                    decision = Some(true);
                }
                if t::modal_button(ui, "Cancelar", Kind::Default).clicked() {
                    decision = Some(false);
                }
            });
        });
        if decision.is_none() && resp.should_close() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                self.confirm = None;
                self.exclude(nos);
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    /// A click in the charts: show those VOs on the board.
    fn go(&mut self, go: Go) {
        self.vo_page = Page::Board;
        self.selected = None;
        match go {
            Go::Stage(st) => {
                self.filter = if st == Stage::Done { Filter::Done } else { Filter::Stage(st) };
                self.query.clear();
            }
            Go::Late => {
                self.filter = Filter::Late;
                self.query.clear();
            }
            // A search covers the whole history, whatever the tab.
            Go::Query(q) => self.query = q,
        }
    }

    fn commit(&mut self) {
        if self.preview {
            // Prévia: só a interface, nada é gravado.
            return;
        }
        self.cfg.save();
        crate::vo::tray::set_sla((self.cfg.sla_me_h, self.cfg.sla_stage_h));
        let _ = self.tx.send(Cmd::Reload(self.cfg.clone()));
    }

    fn send(&self, c: Cmd) {
        if !self.preview {
            let _ = self.tx.send(c);
        }
    }

    fn export_csv(&self) {
        let stamp = sys::stamp(sys::unix_now());
        let name = format!("Controle_VOs_{}.csv", stamp.split('_').next().unwrap_or("hoje"));
        let Some(path) = rfd::FileDialog::new().set_title("Salvar histórico de VOs").set_file_name(&name).add_filter("CSV (Excel)", &["csv"]).save_file()
        else {
            return;
        };
        let (vos, ..) = self.data();
        let mut vos: Vec<Vo> = vos.iter().cloned().collect();
        vos.sort_by(|a, b| b.no.cmp(&a.no));
        let csv = store::to_csv(&vos, sys::unix_now(), self.cfg.sla_me_h, self.cfg.sla_stage_h, self.cfg.sla_total_d, &self.view.me);
        if std::fs::write(&path, csv.as_bytes()).is_ok() {
            sys::reveal_in_explorer(&path);
        }
    }
}

/// "Copiado: 262073" for a moment at the bottom of the window, after any copy.
fn copied_notice(ctx: &Context) {
    let Some((text, at)) = ctx.data(|d| d.get_temp::<(String, f64)>(Id::unique("vo-copied"))) else { return };
    let age = ctx.input(|i| i.time) - at;
    if !(0.0..1.8).contains(&age) {
        return;
    }
    ctx.request_repaint();
    let lines = text.lines().count();
    let mut shown: String = text.lines().next().unwrap_or("").replace('\t', "  ").chars().take(60).collect();
    if lines > 1 {
        shown = format!("{lines} linhas");
    }
    egui::Area::new(Id::unique("vo-copied-toast"))
        .order(Order::Tooltip)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(t::BG_BUTTON)
                .stroke(Stroke::new(1.0, t::BORDER_BUTTON))
                .corner_radius(CornerRadius::same(t::RADIUS))
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        t::icon(ui, Icon::Check, 12.0, SUCCESS);
                        ui.label(RichText::new(format!("Copiado: {shown}")).font(medium(12.5)).color(TEXT_PRIMARY));
                    });
                });
        });
}

// ---------------- the secondary bar ----------------

impl VoUi {
    /// The robot's state in one line.
    fn status_line(&self) -> StatusLine {
        let v = &self.view;
        let last = if v.last_ok > 0 { format!("Atualizado {}", sys::when(v.last_ok)) } else { String::new() };
        let tip = "Clique para ver a atividade do robô (Ajustes).".to_string();
        let line = |icon, color, text: String, tip: String| StatusLine { icon, color, text, tip };
        match &v.phase {
            Phase::Checking(step) => line(None, ACCENT, step.clone(), tip),
            Phase::Login => line(None, ACCENT, "Aguardando seu login no ISDP".to_string(), tip),
            Phase::Idle if v.blocked => line(Some(Icon::Warn), WARNING, "Em espera: o VOControl antigo está aberto".to_string(), tip),
            Phase::Idle if v.needs_login => line(Some(Icon::Warn), ERROR, "Sessão do ISDP expirada".to_string(), tip),
            Phase::Idle if v.last_error.is_some() => line(
                Some(Icon::Warn),
                ERROR,
                "A última verificação falhou · ver detalhes".to_string(),
                format!("{}\n\n{tip}", v.last_error.clone().unwrap_or_default()),
            ),
            Phase::Idle if v.paused => {
                let text = if last.is_empty() { "Verificações pausadas".to_string() } else { format!("Pausado · {}", last.to_lowercase()) };
                line(Some(Icon::Pause), TEXT_MUTED, text, tip)
            }
            Phase::Idle if v.last_ok == 0 => line(Some(Icon::Info), TEXT_MUTED, "Ainda não verificado".to_string(), tip),
            Phase::Idle => {
                let next = v.next_due.map(|t| format!(" · próxima em {}", until(t.saturating_duration_since(Instant::now())))).unwrap_or_default();
                line(Some(Icon::Check), SUCCESS, format!("{last}{next}"), tip)
            }
        }
    }

    /// Páginas à esquerda; situação do robô e a ação principal dele à direita.
    fn subbar(&mut self, ui: &mut Ui, rect: Rect, section: Section) {
        let mut c = t::child_ui(ui, rect, Layout::left_to_right(Align::Center));
        c.spacing_mut().item_spacing.x = 10.0;
        let page = match section {
            Section::Vos => &mut self.vo_page,
            Section::Backup => &mut self.backup_page,
        };
        let pages: Vec<Segment<'_, Page>> = match section {
            Section::Vos => vec![Segment::new(Page::Board, "Painel"), Segment::new(Page::Analytics, "Análises"), Segment::new(Page::Settings, "Ajustes")],
            Section::Backup => vec![Segment::new(Page::Backup, "Painel do backup"), Segment::new(Page::Settings, "Ajustes")],
        };
        t::segmented(&mut c, page, &pages);
        if *page == Page::Settings {
            let hint = "VOs e backup: ajustes e atividade dos dois robôs";
            c.label(RichText::new(hint).font(font(12.0)).color(TEXT_HINT));
        }
        let mut go_settings = false;
        c.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            match section {
                Section::Vos => go_settings = self.vo_action(ui),
                Section::Backup => go_settings = self.backup_action(ui),
            }
        });
        if go_settings {
            match section {
                Section::Vos => self.vo_page = Page::Settings,
                Section::Backup => self.backup_page = Page::Settings,
            }
        }
    }

    /// "Verificar agora" / "Entrar no ISDP" e a situação do robô. Devolve o clique na situação.
    fn vo_action(&mut self, ui: &mut Ui) -> bool {
        let v = &self.view;
        let busy = v.phase != Phase::Idle;
        let size = |ui: &Ui, text: &str| {
            let w = ui.painter().layout_no_wrap(text.to_owned(), medium(13.0), Color32::WHITE).size().x + 28.0;
            vec2(w.max(140.0).ceil(), FIELD_H)
        };
        if v.needs_login && !busy && !v.blocked {
            let s = size(ui, "Entrar no ISDP");
            let r = ui.add_enabled_ui(!self.preview, |ui| t::button(ui, "Entrar no ISDP", Kind::Primary, s, 13.0)).inner;
            if r.on_hover_text("Abre o ISDP numa janela para você entrar (2FA). A sessão fica salva neste computador.").clicked() {
                self.send(Cmd::Login);
            }
        } else if busy {
            let label = if v.phase == Phase::Login { "Aguardando login…" } else { "Verificando…" };
            busy_button(ui, label, size(ui, label));
        } else {
            let s = size(ui, "Verificar agora");
            let r = ui.add_enabled_ui(!self.preview && !v.blocked, |ui| t::button(ui, "Verificar agora", Kind::Primary, s, 13.0)).inner;
            if r.on_hover_text("Lê no ISDP as VOs com você e as que passaram por você.").clicked() {
                self.send(Cmd::CheckNow);
            }
        }
        ui.add_space(6.0);
        let max_w = (ui.available_width() - 30.0).clamp(120.0, 560.0);
        status_ui(ui, &self.status_line(), max_w).clicked()
    }

    /// "Fazer backup agora" / "Entrar no OneBox" e a situação do backup.
    fn backup_action(&mut self, ui: &mut Ui) -> bool {
        let bv = self.backup.view();
        let st = self.backup.status(&bv);
        let size = |ui: &Ui, text: &str| {
            let w = ui.painter().layout_no_wrap(text.to_owned(), medium(13.0), Color32::WHITE).size().x + 28.0;
            vec2(w.max(140.0).ceil(), FIELD_H)
        };
        if bv.needs_login && !bv.busy() && !bv.blocked {
            let s = size(ui, "Entrar no OneBox");
            let r = ui.add_enabled_ui(!self.preview, |ui| t::button(ui, "Entrar no OneBox", Kind::Primary, s, 13.0)).inner;
            if r.on_hover_text("Abre o OneBox numa janela para você entrar. A sessão fica no perfil do backup.").clicked() {
                self.backup.send(crate::vo::backup::engine::Cmd::Login);
            }
        } else if bv.busy() {
            let label = if bv.phase == crate::vo::backup::engine::Phase::Login { "Aguardando login…" } else { "Enviando…" };
            busy_button(ui, label, size(ui, label));
        } else {
            let s = size(ui, "Fazer backup agora");
            let can = self.backup.can_run(&bv);
            let r = ui.add_enabled_ui(can, |ui| t::button(ui, "Fazer backup agora", Kind::Primary, s, 13.0)).inner;
            if r.on_hover_text("Copia agora as planilhas ativas e envia ao OneBox.").clicked() {
                self.backup.send(crate::vo::backup::engine::Cmd::BackupNow(None));
            }
        }
        ui.add_space(6.0);
        let max_w = (ui.available_width() - 30.0).clamp(120.0, 560.0);
        let line = StatusLine { tip: "Clique para ver a atividade dos robôs (Ajustes).".into(), ..st };
        status_ui(ui, &line, max_w).clicked()
    }
}

/// Shown while the old VOControl.exe is still open (this robot waits for its lock).
fn blocked_banner(ui: &mut Ui, rect: Rect) {
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(t::RADIUS_CARD), mix(t::BG_APP, WARNING, 0.10), Stroke::new(1.0, mix(t::BG_APP, WARNING, 0.45)), StrokeKind::Inside);
    t::paint_icon(p, Icon::Warn, pos2(rect.left() + 21.0, rect.top() + 17.0), 14.0, WARNING);
    p.text(pos2(rect.left() + 38.0, rect.top() + 9.0), Align2::LEFT_TOP, "O Controle de VOs antigo (VOControl) ainda está aberto.", semibold(13.0), TEXT_PRIMARY);
    let msg = "Feche-o pela bandeja (clique direito no ícone dele → Sair): as verificações passam a rodar aqui. Até lá, o painel mostra o histórico salvo.";
    let msg = t::elide(p, msg, &font(12.5), rect.width() - 52.0);
    p.text(pos2(rect.left() + 38.0, rect.top() + 28.0), Align2::LEFT_TOP, msg, font(12.5), TEXT_BODY);
}

// ---------------- the board ----------------

impl VoUi {
    fn board(&mut self, ui: &mut Ui, body: Rect) {
        let (vos, stats, roster) = self.data();
        let now = sys::unix_now();
        let mut top = body.top();
        if self.view.blocked {
            blocked_banner(ui, Rect::from_min_size(body.min, vec2(body.width(), 52.0)));
            top += 52.0 + 12.0;
        }
        if !stats.over.is_empty() {
            self.over_banner(ui, Rect::from_min_size(pos2(body.left(), top), vec2(body.width(), BANNER_H)), &stats);
            top += BANNER_H + 12.0;
        }
        let flow = Rect::from_min_size(pos2(body.left(), top), vec2(body.width(), FLOW_CARD_H));
        self.flow_strip(ui, flow, &stats, &roster);
        let rest = Rect::from_min_max(pos2(body.left(), flow.bottom() + GAP), body.max);

        // A selected VO that left the history closes its details.
        let picked = self.selected.as_ref().and_then(|no| vos.iter().find(|x| &x.no == no));
        if self.selected.is_some() && picked.is_none() {
            self.selected = None;
        }
        let Some(vo) = picked else {
            self.table_card(ui, rest, &vos, &stats, now, true);
            return;
        };
        let side = (rest.width() * 0.40).clamp(420.0, 560.0);
        let main = Rect::from_min_max(rest.min, pos2(rest.right() - side - GAP, rest.bottom()));
        let detail = Rect::from_min_max(pos2(rest.right() - side, rest.top()), rest.max);
        self.table_card(ui, main, &vos, &stats, now, main.width() >= 1000.0);
        self.detail_card(ui, detail, vo, &roster, now);
    }

    /// Shown only while some open VO is past the total SLA.
    fn over_banner(&mut self, ui: &mut Ui, rect: Rect, s: &Stats) {
        let d = self.cfg.sla_total_d;
        let n = s.over.len();
        let title = if n == 1 { format!("1 VO passou de {d} dias desde a submissão") } else { format!("{n} VOs passaram de {d} dias desde a submissão") };
        let mut list = s.over.iter().take(3).map(|(no, dd)| format!("{no} ({dd} d)")).collect::<Vec<_>>().join(",  ");
        if n > 3 {
            list.push_str(&format!("  e mais {}", n - 3));
        }
        let resp = ui.interact(rect, ui.scope_id().with("over-banner"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let p = ui.painter();
        let fill = if resp.hovered() { mix(t::BG_APP, ERROR, 0.16) } else { mix(t::BG_APP, ERROR, 0.10) };
        p.rect(rect, CornerRadius::same(t::RADIUS_CARD), fill, Stroke::new(1.0, mix(t::BG_APP, ERROR, 0.45)), StrokeKind::Inside);
        let y = rect.center().y;
        let mut x = rect.left() + 14.0;
        x += icon_mid(ui, Icon::Warn, x, y, 14.0, ERROR) + 4.0;
        let link = "Ver na lista";
        let lw = ui.painter().layout_no_wrap(link.to_owned(), semibold(12.5), ERROR).size().x;
        let right = rect.right() - 14.0 - lw - 16.0;
        x += draw_mid(ui, x, y, title, semibold(13.0), TEXT_PRIMARY, right - x).x + 14.0;
        if x < right {
            draw_mid(ui, x, y, list, mono(12.5), TEXT_BODY, right - x);
        }
        ui.painter().text(pos2(rect.right() - 14.0, y), Align2::RIGHT_CENTER, link, semibold(12.5), ERROR);
        if resp.clicked() {
            self.filter = Filter::Late;
            self.query.clear();
            self.selected = None;
        }
    }

    /// The flow in one strip, step by step: approvals 1 to 6, then PR and PO, then the result.
    /// Each step shows how many VOs are there, how many are late, and who works there.
    fn flow_strip(&mut self, ui: &mut Ui, rect: Rect, s: &Stats, roster: &Insight) {
        let mut pick = None;
        t::paint_card(ui.painter(), rect);
        let inner = rect.shrink2(vec2(16.0, 14.0));
        let w = inner.width();
        let arrow = 14.0;
        let n = FLOW.len();
        let node_w = (w - arrow * (n - 1) as f32) / n as f32;
        let x_of = |i: usize| inner.left() + i as f32 * (node_w + arrow);
        // Group captions: a small title and a hairline over their steps.
        for (a, b, title) in [(0usize, 5usize, "APROVAÇÕES NO ISDP"), (6, 7, "COMPRA"), (8, 8, "RESULTADO")] {
            let (l, r) = (x_of(a) + 1.0, x_of(b) + node_w - 1.0);
            let y = inner.top() + 7.0;
            let g = ui.painter().layout_job(t::spaced(title, semibold(11.0), TEXT_MUTED, 0.66));
            let gw = g.size().x;
            ui.painter().galley(pos2(l, y - g.size().y / 2.0), g, TEXT_MUTED);
            if l + gw + 10.0 < r {
                t::hline(ui.painter(), l + gw + 8.0, r, y, BORDER_CARD);
            }
        }
        let max_n = s.stages.iter().take(n - 1).map(|g| g.n).max().unwrap_or(0).max(1);
        let ny = inner.top() + 14.0 + 8.0;
        for (i, st) in FLOW.iter().copied().enumerate() {
            let r = Rect::from_min_size(pos2(x_of(i), ny), vec2(node_w, NODE_H));
            let row = roster.steps.get(i);
            let resp = ui.interact(r, ui.scope_id().with(("flow", i)), Sense::click()).on_hover_text(stage_hint(st, row)).on_hover_cursor(CursorIcon::PointingHand);
            let selected = match self.filter {
                Filter::Stage(x) => x == st,
                Filter::Done => st == Stage::Done,
                _ => false,
            };
            let done = st == Stage::Done;
            let g = s.stages[i];
            let count = if done { s.done_30 } else { g.n };
            let fill = if selected {
                SELECTED_BG
            } else if resp.hovered() {
                ROW_HOVER
            } else {
                BG_CARD_SUB
            };
            ui.painter().rect(r, CornerRadius::same(t::RADIUS), fill, Stroke::new(1.0, if selected { ACCENT } else { BORDER_CARD }), StrokeKind::Inside);
            let inn = r.shrink2(vec2(10.0, 9.0));
            // The late ones on the right (flag + number), then the name in the room left.
            let mut late_w = 0.0;
            if !done && g.late > 0 {
                let tg = galley(ui, g.late.to_string(), mono_medium(12.0), ERROR, 40.0);
                let tw = tg.size().x;
                let y = inn.top() + tg.size().y / 2.0;
                ui.painter().galley(pos2(inn.right() - tw, inn.top()), tg, ERROR);
                t::paint_icon(ui.painter(), Icon::Flag, pos2(inn.right() - tw - 9.0, y), 11.0, ERROR);
                late_w = tw + 20.0;
            }
            let name_color = if selected || count > 0 { TEXT_PRIMARY } else { TEXT_MUTED };
            draw(ui, inn.left_top(), st.name(), semibold(12.0), name_color, inn.width() - late_w);
            // The count.
            draw_mid(ui, inn.left(), inn.top() + 30.0, count.to_string(), bold(22.0), if count > 0 { TEXT_PRIMARY } else { TEXT_HINT }, inn.width());
            // Who works there (role, or the usual approver), or the window of the result.
            let who = if done {
                "últimos 30 dias".to_string()
            } else if i < 6 {
                row.map(|x| x.who()).unwrap_or_default()
            } else if st == Stage::Pr {
                "PR Specialist".to_string()
            } else {
                "iBuy".to_string()
            };
            draw(ui, pos2(inn.left(), inn.top() + 45.0), who, font(11.5), TEXT_MUTED, inn.width());
            // Load bar under the name of who works there: the late part in red, the rest in blue,
            // against the fullest step.
            let bar = Rect::from_min_max(pos2(inn.left(), inn.top() + 65.0), pos2(inn.right(), inn.top() + 68.0));
            let p = ui.painter();
            p.rect_filled(bar, CornerRadius::same(1), BG_TRACK);
            if !done && g.n > 0 {
                let full = bar.width() * g.n as f32 / max_n as f32;
                let lw = full * g.late as f32 / g.n as f32;
                if lw > 0.0 {
                    p.rect_filled(Rect::from_min_size(bar.min, vec2(lw.max(3.0), bar.height())), CornerRadius::same(1), ERROR);
                }
                if full - lw > 2.0 {
                    let x0 = if lw > 0.0 { bar.left() + lw.max(3.0) + 2.0 } else { bar.left() };
                    p.rect_filled(Rect::from_min_max(pos2(x0, bar.top()), pos2(bar.left() + full, bar.bottom())), CornerRadius::same(1), ACCENT);
                }
            } else if done && count > 0 {
                p.rect_filled(bar, CornerRadius::same(1), SUCCESS);
            }
            if i + 1 < n {
                t::paint_icon(p, Icon::ChevronRight, pos2(r.right() + arrow / 2.0, r.center().y), 9.0, BORDER_STEP);
            }
            if resp.clicked() {
                pick = Some(if done { Filter::Done } else { Filter::Stage(st) });
            }
        }
        if let Some(f) = pick {
            self.filter = if self.filter == f { Filter::Open } else { f };
            self.query.clear();
        }
    }

    // ---------------- the VO table ----------------

    fn list_rows(&mut self, vos: &Arc<Vec<Vo>>, now: i64) -> Arc<Vec<usize>> {
        let q = self.query.trim().to_string();
        let key = (Arc::as_ptr(vos) as usize, self.hidden_gen, self.filter, q.clone(), self.sla(), now / 60);
        if let Some(c) = &self.list
            && c.key == key
        {
            return c.rows.clone();
        }
        let sla = self.sla();
        let (me_h, st_h, total_d) = sla;
        let mut rows: Vec<usize> =
            (0..vos.len()).filter(|&i| (if q.is_empty() { keep(self.filter, &vos[i], now, sla) } else { true }) && vos[i].matches(&q)).collect();
        // With you first (by the stage SLA), then the rest by the total SLA; finished ones by date.
        rows.sort_by(|&a, &b| {
            let (a, b) = (&vos[a], &vos[b]);
            let rank = |vo: &Vo| if vo.is_final() { 3 } else if vo.in_submission() { 2 } else if vo.with_me { 0 } else { 1 };
            let k = |vo: &Vo| if vo.with_me { vo.sla(now, me_h, st_h).frac } else { vo.total(now, total_d).frac };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| if a.is_final() { b.done_at.cmp(&a.done_at) } else { k(b).partial_cmp(&k(a)).unwrap_or(std::cmp::Ordering::Equal) })
                .then_with(|| b.no.cmp(&a.no))
        });
        let rows = Arc::new(rows);
        self.list = Some(ListCache { key, rows: rows.clone() });
        rows
    }

    fn table_card(&mut self, ui: &mut Ui, rect: Rect, vos: &Arc<Vec<Vo>>, s: &Stats, now: i64, wide: bool) {
        let mut check_now = false;
        let mut pick: Option<String> = None;
        let mut toggle: Option<String> = None;
        let rows = self.list_rows(vos, now);
        let me = self.view.me.clone();
        let sla = self.sla();
        let idle = self.view.phase == Phase::Idle;
        let preview = self.preview;
        t::card_ui(ui, rect, vec2(16.0, 14.0), |ui| {
            ui.horizontal(|ui| {
                ui.set_height(t::SEGMENTED_H);
                if let Filter::Stage(st) = self.filter {
                    // A stage picked in the flow replaces the tabs until it is cleared.
                    let label = format!("Etapa: {}", st.name());
                    if t::icon_text_button(ui, Icon::Close, &label, Kind::Outline, t::SEGMENTED_H, 12.5).on_hover_text("Voltar para as VOs abertas").clicked() {
                        self.filter = Filter::Open;
                    }
                } else if t::segmented(
                    ui,
                    &mut self.filter,
                    &[
                        Segment::new(Filter::WithMe, "Com você").count(s.with_me),
                        Segment::new(Filter::Open, "Abertas").count(s.open),
                        Segment::new(Filter::Late, "Atrasadas").count(s.late),
                        Segment::new(Filter::Done, "Finalizadas").count(s.finals),
                    ],
                ) {
                    self.query.clear();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let w = (ui.available_width() - 8.0).clamp(140.0, 260.0);
                    t::text_field(ui, &mut self.query, "Buscar…", w)
                        .on_hover_text("Busca em todo o histórico: número, site, DU, subcontratada, item, pessoa, PR ou PO.");
                    if !self.query.is_empty() {
                        ui.label(RichText::new(format!("{} encontradas", rows.len())).font(font(12.0)).color(TEXT_HINT));
                    }
                });
            });
            ui.add_space(10.0);

            if vos.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Nenhuma VO no histórico ainda").font(semibold(15.0)).color(TEXT_PRIMARY));
                    ui.add_space(2.0);
                    ui.label(RichText::new("O robô lê no ISDP as VOs com você e as que já passaram por você.").font(font(13.0)).color(TEXT_MUTED));
                    ui.add_space(12.0);
                    let r = ui.add_enabled_ui(idle && !preview, |ui| t::button_fit(ui, "Verificar agora", Kind::Primary, FIELD_H, 13.0)).inner;
                    check_now = r.clicked();
                });
                return;
            }

            // Marked rows (Ctrl+click): one bar with the bulk action.
            self.marked.retain(|n| vos.iter().any(|x| &x.no == n));
            if !self.marked.is_empty() {
                let n = self.marked.len();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let label = if n == 1 { "1 VO marcada".to_string() } else { format!("{n} VOs marcadas") };
                    ui.label(RichText::new(label).font(semibold(13.0)).color(TEXT_PRIMARY));
                    if t::icon_text_button(ui, Icon::Trash, "Excluir do controle…", Kind::Default, 28.0, 12.5).clicked() {
                        self.confirm = Some(self.marked.iter().cloned().collect());
                    }
                    if t::link(ui, Icon::Close, "Desmarcar").clicked() {
                        self.marked.clear();
                    }
                });
                ui.add_space(8.0);
            }

            let cols = Cols::new(ui.max_rect().left(), ui.available_width() - 10.0, wide);
            let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            ui.painter().rect_filled(hr, CornerRadius::same(4), BG_CARD_SUB);
            let total_head = if cols.w[3] > 0.0 { format!("Desde a submissão · SLA {} d", sla.2) } else { "Desde a submissão".to_string() };
            let heads = ["VO", "Site", "Etapa", "Com quem", "Na etapa", total_head.as_str()];
            for (i, head) in heads.iter().enumerate() {
                if cols.w[i] > 0.0 {
                    let g = ui.painter().layout_job(t::spaced(&head.to_uppercase(), semibold(10.5), TEXT_MUTED, 0.5));
                    let gy = hr.center().y - g.size().y / 2.0;
                    let clip = Rect::from_min_max(pos2(cols.x[i], hr.top()), pos2(cols.x[i] + cols.w[i], hr.bottom()));
                    ui.painter().with_clip_rect(clip).galley(pos2(cols.x[i], gy), g, TEXT_MUTED);
                }
            }
            ui.add_space(2.0);

            if rows.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    let q = self.query.trim();
                    let msg = if !q.is_empty() {
                        "Nada encontrado para essa busca.".to_string()
                    } else {
                        match self.filter {
                            Filter::WithMe => "Nenhuma VO com você agora.".to_string(),
                            Filter::Open => "Nenhuma VO aberta.".to_string(),
                            Filter::Late => "Nenhuma VO atrasada.".to_string(),
                            Filter::Done => "Nenhuma VO finalizada no histórico.".to_string(),
                            Filter::Stage(st) => format!("Nenhuma VO em {} agora.", st.name()),
                        }
                    };
                    t::icon(ui, Icon::Check, 20.0, SUCCESS);
                    ui.add_space(4.0);
                    ui.label(RichText::new(msg).font(font(13.0)).color(TEXT_MUTED));
                });
                return;
            }

            ui.spacing_mut().item_spacing.y = 0.0;
            scroll_area("vos", self.frames).show_rows(ui, ROW_H, rows.len(), |ui, range| {
                for i in range {
                    let vo = &vos[rows[i]];
                    let selected = self.selected.as_deref() == Some(vo.no.as_str());
                    let marked = self.marked.contains(&vo.no);
                    let resp = vo_row(ui, vo, now, &me, &cols, selected, marked, sla);
                    if resp.clicked() {
                        if ui.input(|i| i.modifiers.command || i.modifiers.ctrl) {
                            toggle = Some(vo.no.clone());
                        } else {
                            pick = Some(vo.no.clone());
                        }
                    }
                    resp.context_menu(|ui| row_menu(ui, vo, &me, &self.marked));
                }
            });
        });
        if let Some(no) = toggle
            && !self.marked.remove(&no)
        {
            self.marked.insert(no);
        }
        if let Some(no) = pick {
            self.selected = if self.selected.as_deref() == Some(no.as_str()) { None } else { Some(no) };
        }
        if check_now {
            self.send(Cmd::CheckNow);
        }
    }

    // ---------------- one VO ----------------

    fn detail_card(&mut self, ui: &mut Ui, rect: Rect, vo: &Vo, roster: &Insight, now: i64) {
        let mut close = false;
        let mut exclude = false;
        let me = self.view.me.clone();
        let sla = vo.sla(now, self.cfg.sla_me_h, self.cfg.sla_stage_h);
        let total_d = self.cfg.sla_total_d;
        let total = vo.total(now, total_d);
        let stage = Stage::of(vo);
        let (chip_icon, chip_text, chip_color) = chip_for(vo, stage);
        let portal = self.cfg.portal();
        let frames = self.frames;
        t::card_ui(ui, rect, vec2(16.0, 14.0), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.set_height(28.0);
                ui.add(Label::new(RichText::new(format!("VO {}", vo.no)).font(semibold(16.0)).color(TEXT_PRIMARY)).selectable(true));
                if t::icon_button(ui, Icon::Copy, 26.0, "Copiar o número da VO").clicked() {
                    copy(ui.ctx(), &vo.no);
                }
                t::tag_icon(ui, chip_icon, &chip_text, chip_color);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if t::icon_button(ui, Icon::Close, 28.0, "Fechar (Esc)").clicked() {
                        close = true;
                    }
                });
            });
            let place: Vec<&str> = [vo.site_id.as_str(), vo.subcon.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
            ui.add(Label::new(RichText::new(place.join("  ·  ")).font(font(12.5)).color(TEXT_MUTED)).truncate().selectable(true));
            ui.add_space(12.0);
            stepper(ui, vo, stage, &sla, roster);
            ui.add_space(4.0);
            hairline(ui);

            scroll_area(&format!("vo-{}", vo.no), frames).show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add_space(-6.0);
                section(ui, if vo.is_final() { "Resultado" } else { "Agora" });
                if stage == Stage::Submission {
                    kv(ui, "Etapa", "Com a subcontratada (Submissão)", TEXT_PRIMARY);
                    kv(ui, "Com", store::split_people(&vo.handler).iter().map(|p| store::person_name(p)).collect::<Vec<_>>().join(", "), TEXT_BODY);
                    kv(ui, "SLA", "Não conta enquanto a VO está com a subcontratada.", TEXT_MUTED);
                } else if !vo.is_final() {
                    let where_ = if vo.role.is_empty() { vo.level_label() } else { format!("{} · {}", vo.level_label(), vo.role) };
                    kv(ui, "Etapa", where_, TEXT_PRIMARY);
                    let people: Vec<String> =
                        store::split_people(&vo.handler).iter().map(|p| if me.is(p) { "Você".to_string() } else { store::person_name(p) }).collect();
                    kv(ui, "Com", people.join(", "), TEXT_BODY);
                    let limit_h = (sla.limit / 3600) as u32;
                    let stage_text = match sla.state {
                        SlaState::Late => format!("{} · passou do SLA de {}", sys::span(sla.elapsed), hours_label(limit_h)),
                        SlaState::Near => format!("{} · perto do SLA de {}", sys::span(sla.elapsed), hours_label(limit_h)),
                        _ => format!("{} · SLA de {}", sys::span(sla.elapsed), hours_label(limit_h)),
                    };
                    kv(ui, "Na etapa", stage_text, sla_color(sla.state));
                    let total_text = match total.state {
                        SlaState::Late => format!("{} · passou de {total_d} dias", days(total.elapsed)),
                        SlaState::Near => format!("{} de {total_d} dias · perto do limite", days(total.elapsed)),
                        _ => format!("{} de {total_d} dias", days(total.elapsed)),
                    };
                    kv(ui, "Desde a submissão", total_text, sla_color(total.state));
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                    let br = Rect::from_min_max(pos2(r.left() + 134.0, r.top()), pos2(r.right() - 32.0, r.bottom()));
                    t::paint_progress(ui.painter(), br, total.frac, if total.state == SlaState::Ok { ACCENT } else { sla_color(total.state) });
                } else {
                    let mut line = vo.status_label();
                    if vo.done_at > 0 {
                        line.push_str(&format!(" em {}", sys::full_date(vo.done_at)));
                    }
                    kv(ui, "Resultado", line, TEXT_PRIMARY);
                    let within = if total.frac <= 1.0 { format!("dentro dos {total_d} dias") } else { format!("acima dos {total_d} dias") };
                    kv(ui, "Duração total", format!("{} · {within}", sys::span(total.elapsed)), TEXT_BODY);
                }
                if let Some((op, took)) = vo.my_response(&me) {
                    let what = if op.result.is_empty() { op.op.clone() } else { op.result.clone() };
                    let mut txt = format!("{what} em {}", sys::full_date(op.at));
                    if took >= 0 {
                        txt.push_str(&format!(" (levou {})", sys::span(took)));
                    }
                    kv(ui, "Você", txt, SUCCESS);
                }

                section(ui, "Dados da VO");
                let join = |parts: &[&str]| parts.iter().filter(|s| !s.trim().is_empty()).cloned().collect::<Vec<_>>().join(" · ");
                kv(ui, "Nome", vo.name.clone(), TEXT_BODY);
                kv(ui, "Site", vo.site_id.clone(), TEXT_BODY);
                kv(ui, "DU", join(&[&vo.du_id, &vo.du_name]), TEXT_BODY);
                kv(ui, "Subcontratada", vo.subcon.clone(), TEXT_BODY);
                kv(ui, "Item", join(&[&vo.item_code, &vo.item]), TEXT_BODY);
                if !vo.qty.is_empty() {
                    kv(ui, "Quantidade", format!("{} {}", vo.qty, vo.unit).trim().to_string(), TEXT_BODY);
                }
                kv(ui, "Tipo de mudança", vo.change_type.clone(), TEXT_BODY);
                kv(ui, "Motivo", vo.reason.clone(), TEXT_BODY);
                kv(ui, "Descrição", vo.description.clone(), TEXT_BODY);
                kv(ui, "Submetida por", vo.submitted_by.clone(), TEXT_BODY);
                kv(ui, "1ª submissão", sys::full_date(vo.started()), TEXT_BODY);
                if vo.submitted_on > 0 && vo.submitted_on != vo.started() {
                    kv(ui, "Último envio", sys::full_date(vo.submitted_on), TEXT_BODY);
                }
                kv(ui, "Status no ISDP", vo.status.clone(), TEXT_BODY);
                kv(ui, "Nível atual", join(&[&vo.level_label(), &vo.role]), TEXT_BODY);
                if !vo.is_final() {
                    kv(ui, "Responsáveis", store::split_people(&vo.handler).join(", "), TEXT_BODY);
                }
                kv(ui, "PR nova", vo.pr_no.clone(), TEXT_BODY);
                kv(ui, "PO nova", vo.po_no.clone(), TEXT_BODY);
                if vo.done_at > 0 {
                    kv(ui, "Finalizada em", sys::full_date(vo.done_at), TEXT_BODY);
                }
                kv(ui, "No controle desde", sys::full_date(vo.first_seen), TEXT_MUTED);
                if vo.updated > 0 {
                    kv(ui, "Lida no ISDP em", sys::full_date(vo.updated), TEXT_MUTED);
                }

                if !vo.ops.is_empty() {
                    section(ui, "Histórico no ISDP");
                    let n = vo.ops.len();
                    for (i, op) in vo.ops.iter().rev().enumerate() {
                        let (text, kind, noise) = describe(op, &me);
                        let r = ui
                            .horizontal_top(|ui| {
                                ui.add_space(20.0);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    let color = if kind == Ev::Mine { TEXT_PRIMARY } else if noise { TEXT_MUTED } else { TEXT_BODY };
                                    ui.add(Label::new(RichText::new(&text).font(font(13.0)).color(color)).wrap().selectable(true));
                                    let who = op.operator.trim();
                                    let meta = if who.is_empty() || me.is(who) { sys::full_date(op.at) } else { format!("{} · {who}", sys::full_date(op.at)) };
                                    ui.add(Label::new(RichText::new(meta).font(font(11.5)).color(TEXT_HINT)).wrap());
                                    if worth(&op.comment) {
                                        let c = RichText::new(format!("“{}”", op.comment.trim())).font(font(12.0)).color(TEXT_BODY).italics();
                                        ui.add(Label::new(c).wrap().selectable(true));
                                    }
                                });
                            })
                            .response
                            .rect;
                        let x = r.left() + 6.0;
                        let p = ui.painter();
                        if i + 1 < n {
                            p.line_segment([pos2(x, r.top() + 14.0), pos2(x, r.bottom() + 8.0)], Stroke::new(1.0, LINE_STEP));
                        }
                        p.circle_filled(pos2(x, r.top() + 9.0), 4.0, ev_color(kind));
                        ui.add_space(4.0);
                    }
                }
                ui.add_space(14.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    if t::icon_text_button(ui, Icon::Open, "Abrir no ISDP", Kind::Default, 30.0, 12.5).clicked() {
                        open_url(&portal);
                    }
                    if t::icon_text_button(ui, Icon::Copy, "Copiar dados da VO", Kind::Default, 30.0, 12.5)
                        .on_hover_text("Número, site, subcontratada, item, etapa, PR e PO, um por linha.")
                        .clicked()
                    {
                        copy(ui.ctx(), summary(vo, stage, &me));
                    }
                    if t::icon_text_button(ui, Icon::Trash, "Excluir do controle…", Kind::Default, 30.0, 12.5)
                        .on_hover_text("Tira a VO do painel e do histórico. Pede confirmação.")
                        .clicked()
                    {
                        exclude = true;
                    }
                });
                ui.add_space(8.0);
            });
        });
        if close {
            self.selected = None;
        }
        if exclude {
            self.confirm = Some(vec![vo.no.clone()]);
        }
    }
}

/// The VO in a few lines, to paste in an e-mail or chat.
fn summary(vo: &Vo, stage: Stage, me: &Me) -> String {
    let mut out = vec![format!("VO Change No.: {}", vo.no)];
    let mut push = |k: &str, v: String| {
        if !v.trim().is_empty() {
            out.push(format!("{k}: {}", v.trim()));
        }
    };
    push("Site", vo.site_id.clone());
    push("Subcontratada", vo.subcon.clone());
    push("Item", [vo.item_code.as_str(), vo.item.as_str()].iter().filter(|s| !s.trim().is_empty()).cloned().collect::<Vec<_>>().join(" · "));
    push("Quantidade", format!("{} {}", vo.qty, vo.unit));
    let etapa = if vo.is_final() {
        vo.status_label()
    } else if vo.role.is_empty() {
        stage.name().to_string()
    } else {
        format!("{} · {}", stage.name(), vo.role)
    };
    push("Etapa", etapa);
    if !vo.is_final() {
        push(
            "Com",
            store::split_people(&vo.handler)
                .iter()
                .map(|p| if me.is(p) { store::person_name(&me.name) } else { store::person_name(p) })
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    push("1ª submissão", sys::full_date(vo.started()));
    push("PR", vo.pr_no.clone());
    push("PO", vo.po_no.clone());
    out.join("\n")
}

/// Situação da VO como etiqueta: ícone, texto e cor.
fn chip_for(vo: &Vo, stage: Stage) -> (Icon, String, Color32) {
    if vo.with_me && !vo.is_final() {
        return (Icon::Flag, "Com você".to_string(), ACCENT_TEXT);
    }
    match vo.status.to_ascii_uppercase().as_str() {
        "COMPLETED" => (Icon::Check, "Concluída".to_string(), SUCCESS),
        s if s.contains("CANCEL") => (Icon::Close, "Cancelada".to_string(), TEXT_MUTED),
        s if s.contains("FAIL") || s.contains("REJECT") || s.contains("INCOMPLETE") => (Icon::Error, vo.status_label(), ERROR),
        _ if vo.is_final() => (Icon::Info, vo.status_label(), TEXT_MUTED),
        _ if stage == Stage::Submission => (Icon::Sync, stage.name().to_string(), TEXT_LABEL),
        _ => (Icon::Clock, stage.name().to_string(), TEXT_LABEL),
    }
}

/// Column positions of the VO table. "Com quem" is left out when the table is narrow
/// (a VO is open beside it, and its details say who has it).
struct Cols {
    x: [f32; 6],
    w: [f32; 6],
}

impl Cols {
    fn new(left: f32, width: f32, wide: bool) -> Cols {
        let fixed = if wide { [76.0, 0.0, 156.0, 170.0, 104.0, 184.0] } else { [76.0, 0.0, 136.0, 0.0, 96.0, 150.0] };
        let gap = 16.0;
        let pad = 12.0;
        let shown = fixed.iter().enumerate().filter(|(i, w)| *i == 1 || **w > 0.0).count() as f32;
        let flex = (width - pad - fixed.iter().sum::<f32>() - gap * (shown - 1.0)).max(90.0);
        let mut w = fixed;
        w[1] = flex;
        let mut x = [0.0; 6];
        let mut at = left + pad;
        for i in 0..6 {
            x[i] = at;
            if w[i] > 0.0 {
                at += w[i] + gap;
            }
        }
        Cols { x, w }
    }
}

#[allow(clippy::too_many_arguments)]
fn vo_row(ui: &mut Ui, vo: &Vo, now: i64, me: &Me, c: &Cols, selected: bool, marked: bool, (me_h, st_h, total_d): (u32, u32, u32)) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let stage = Stage::of(vo);
    let final_ = vo.is_final();
    // Final, or still with the subcontractor: shown greyed, without SLA.
    let quiet = !vo.counts();
    {
        let p = ui.painter();
        let band = rect.shrink2(vec2(0.0, 1.0));
        if marked {
            p.rect_filled(band, CornerRadius::same(4), mix(BG_CARD, ERROR, 0.12));
            t::paint_icon(p, Icon::Check, pos2(rect.right() - 14.0, rect.center().y), 12.0, ERROR);
        } else if selected {
            p.rect(band, CornerRadius::same(4), SELECTED_BG, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        } else if resp.hovered() {
            p.rect_filled(band, CornerRadius::same(4), ROW_HOVER);
        }
        t::hline(p, rect.left(), rect.right(), rect.bottom(), BORDER_ROW);
        // SLA stripe on the left: red past an SLA, yellow close to one (the columns carry the icon and text).
        if !quiet {
            let stripe = match insight::sla_state(vo, now, insight::Sla { me_h, stage_h: st_h, total_d }) {
                SlaState::Late => Some(ERROR),
                SlaState::Near => Some(WARNING),
                _ => None,
            };
            if let Some(col) = stripe {
                p.rect_filled(Rect::from_min_size(rect.left_top() + vec2(1.0, 8.0), vec2(3.0, ROW_H - 16.0)), CornerRadius::same(1), col);
            }
        }
    }
    let y = rect.center().y;
    let dim = |col: Color32| if quiet { TEXT_MUTED } else { col };

    draw_mid(ui, c.x[0], y, vo.no.clone(), mono_medium(12.5), dim(TEXT_PRIMARY), c.w[0]);
    let site = if vo.site_id.is_empty() { vo.du_name.clone() } else { vo.site_id.clone() };
    let sw = draw_mid(ui, c.x[1], y, site, f_label(), dim(TEXT_BODY), c.w[1]).x;
    if !vo.subcon.is_empty() && c.w[1] - sw > 80.0 {
        draw_mid(ui, c.x[1] + sw + 12.0, y, vo.subcon.clone(), f_caption(), TEXT_HINT, c.w[1] - sw - 12.0);
    }

    if final_ || stage == Stage::Submission {
        let (ic, label, col) = if final_ {
            let (i, tx, col) = chip_for(vo, stage);
            let tx = if vo.done_at > 0 { format!("{tx} · {}", sys::when(vo.done_at)) } else { tx };
            (i, tx, col)
        } else {
            (Icon::Sync, "Com a subcontratada".to_string(), TEXT_MUTED)
        };
        let iw = icon_mid(ui, ic, c.x[2], y, 11.0, col);
        draw_mid(ui, c.x[2] + iw, y, label, f_label(), dim(TEXT_BODY), c.w[2] - iw);
    } else {
        // The step as a tag (N3, PR, PO; solid when it is with you), then the role.
        let (fill, ink) = if vo.with_me { (ACCENT, Color32::WHITE) } else { (mix(BG_CARD, ACCENT, 0.18), ACCENT_TEXT) };
        let g = galley(ui, stage.short(), semibold(11.0), ink, 40.0);
        let tr = Rect::from_min_size(pos2(c.x[2], y - 10.0), vec2(g.size().x.max(16.0) + 12.0, 20.0));
        ui.painter().rect_filled(tr, CornerRadius::same(4), fill);
        ui.painter().galley(tr.center() - g.size() / 2.0, g, ink);
        let rest = match stage {
            Stage::Level(_) => vo.role.clone(),
            Stage::Pr => "Emissão".to_string(),
            Stage::Po => "Geração".to_string(),
            _ => String::new(),
        };
        draw_mid(ui, tr.right() + 8.0, y, rest, f_label(), TEXT_BODY, c.x[2] + c.w[2] - tr.right() - 8.0);
    }

    if c.w[3] > 0.0 {
        let who = if final_ { "—".to_string() } else { people_short(vo, me) };
        let col = if final_ {
            TEXT_HINT
        } else if quiet {
            TEXT_MUTED
        } else if vo.with_me {
            ACCENT_TEXT
        } else {
            TEXT_BODY
        };
        draw_mid(ui, c.x[3], y, who, f_label(), col, c.w[3]);
    }

    let sla = vo.sla(now, me_h, st_h);
    let total = vo.total(now, total_d);
    let tip = if stage == Stage::Submission {
        "Com a subcontratada (Submissão): não conta no fluxo nem no SLA.".to_string()
    } else if final_ {
        format!("{} · {} da 1ª submissão ao fim (SLA total de {total_d} dias)", vo.status_label(), sys::span(total.elapsed))
    } else {
        let stage_state = match sla.state {
            SlaState::Late => format!("passou há {}", sys::span(sla.elapsed - sla.limit)),
            SlaState::Near => format!("perto do limite, vence em {}", sys::span(sla.limit - sla.elapsed)),
            _ => format!("vence em {}", sys::span(sla.limit - sla.elapsed)),
        };
        let total_state = match total.state {
            SlaState::Late => format!("passou de {total_d} dias"),
            SlaState::Near => format!("perto dos {total_d} dias"),
            _ => format!("de {total_d} dias"),
        };
        format!(
            "Na etapa há {} · SLA de {}: {stage_state}\nDesde a 1ª submissão ({}): {} {total_state}",
            sys::span(sla.elapsed),
            hours_label((sla.limit / 3600) as u32),
            sys::full_date(vo.started()),
            sys::span(total.elapsed)
        )
    };
    let hint = "\n\nClique direito: copiar nº, site, subcontratada… · Ctrl+clique: marcar várias.";

    // Time at the stage, coloured by the stage SLA (with its icon).
    if quiet {
        draw_mid(ui, c.x[4], y, "—", f_label(), TEXT_HINT, c.w[4]);
    } else {
        let col = sla_color(sla.state);
        let mut x = c.x[4];
        if let Some(i) = sla_icon(sla.state) {
            x += icon_mid(ui, i, x, y, 11.0, col);
        }
        let f = if sla.state == SlaState::Late { medium(13.0) } else { f_label() };
        draw_mid(ui, x, y, sys::span(sla.elapsed), f, col, c.x[4] + c.w[4] - x);
    }

    // Time since the first submission, against the total SLA.
    let col = if quiet { TEXT_MUTED } else { sla_color(total.state) };
    let mut x = c.x[5];
    if !quiet && let Some(i) = sla_icon(total.state) {
        x += icon_mid(ui, i, x, y, 11.0, col);
    }
    if quiet && !final_ {
        draw_mid(ui, x, y, "—", f_label(), TEXT_HINT, 60.0);
        return resp.on_hover_text(format!("{tip}{hint}")).on_hover_cursor(CursorIcon::PointingHand);
    }
    let f = if total.state == SlaState::Late && !quiet { medium(13.0) } else { f_label() };
    let tw = draw_mid(ui, x, y, days(total.elapsed), f, col, 60.0).x;
    if !final_ {
        let bx = (x + tw + 10.0).max(c.x[5] + 62.0);
        let bw = (c.x[5] + c.w[5] - bx).min(84.0);
        if bw > 16.0 {
            let br = Rect::from_min_size(pos2(bx, y - 2.0), vec2(bw, 4.0));
            t::paint_progress(ui.painter(), br, total.frac, if total.state == SlaState::Ok { ACCENT } else { col });
        }
    }
    resp.on_hover_text(format!("{tip}{hint}")).on_hover_cursor(CursorIcon::PointingHand)
}

fn short_date(ts: i64) -> String {
    let (_, m, d, ..) = sys::local_parts(ts);
    format!("{d:02}/{m:02}")
}

/// The VO's path through the flow, one dot per step: passed steps in green with their date,
/// the current one ringed with the time spent there. Hover a step for who did it and when.
fn stepper(ui: &mut Ui, vo: &Vo, stage: Stage, sla: &store::Sla, roster: &Insight) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
    let n = FLOW.len();
    let pad = 16.0;
    let step = (w - 2.0 * pad) / (n - 1) as f32;
    let y = rect.top() + 10.0;
    let cur = stage.pos();
    let passed = insight::passages(vo);
    let xs: Vec<f32> = (0..n).map(|i| rect.left() + pad + i as f32 * step).collect();
    let now_color = match stage {
        Stage::Done => SUCCESS,
        _ if sla.state == SlaState::Ok => ACCENT,
        _ => sla_color(sla.state),
    };
    for i in 0..n - 1 {
        let done = cur.is_some_and(|c| i < c);
        ui.painter().line_segment([pos2(xs[i] + 8.0, y), pos2(xs[i + 1] - 8.0, y)], Stroke::new(2.0, if done { SUCCESS } else { LINE_STEP }));
    }
    for (i, st) in FLOW.iter().copied().enumerate() {
        let c = pos2(xs[i], y);
        let is_cur = cur == Some(i);
        let was = cur.is_some_and(|k| i < k || (stage == Stage::Done && i == k));
        {
            let p = ui.painter();
            match cur {
                Some(k) if i < k || (stage == Stage::Done && i == k) => {
                    p.circle_filled(c, 6.5, SUCCESS);
                    let pts = vec![c + vec2(-3.0, 0.2), c + vec2(-0.9, 2.3), c + vec2(3.1, -2.0)];
                    p.add(Shape::line(pts, Stroke::new(1.6, t::BG_APP)));
                }
                Some(k) if i == k => {
                    p.circle_filled(c, 10.0, now_color.gamma_multiply(0.18));
                    p.circle_filled(c, 6.5, now_color);
                }
                _ => {
                    p.circle(c, 6.0, BG_CARD, Stroke::new(1.5, BORDER_STEP));
                }
            }
        }
        let label = if st == Stage::Done { "Fim" } else { st.short() };
        let f = if is_cur { semibold(11.5) } else { medium(11.5) };
        let g = galley(ui, label, f, if is_cur { TEXT_PRIMARY } else { TEXT_MUTED }, step + 6.0);
        ui.painter().galley(pos2(c.x - g.size().x / 2.0, y + 13.0), g, TEXT_MUTED);
        // Under the label: when it was passed, or how long it has been here.
        let sub = if is_cur && stage != Stage::Done {
            Some((days(sla.elapsed), now_color))
        } else if was {
            passed[i].as_ref().map(|p| (short_date(p.at), TEXT_HINT))
        } else {
            None
        };
        if let Some((tx, col)) = sub {
            let g = galley(ui, tx, mono(10.5), col, step + 6.0);
            ui.painter().galley(pos2(c.x - g.size().x / 2.0, y + 29.0), g, col);
        }
        // Hover: the step, who did it and when.
        let hit = Rect::from_center_size(pos2(c.x, rect.center().y), vec2(step.max(24.0), rect.height()));
        let resp = ui.interact(hit, ui.scope_id().with(("step", i)), Sense::hover());
        let mut title = st.name().to_string();
        if let Some(row) = roster.steps.get(i).filter(|_| i < 6) {
            let who = row.who();
            if !who.is_empty() {
                title.push_str(&format!(" · {who}"));
            }
        }
        let detail = if is_cur && stage != Stage::Done {
            format!("A VO está aqui há {}.", sys::span(sla.elapsed))
        } else if was {
            match (&passed[i], st) {
                (Some(p), Stage::Level(_)) if !p.by.is_empty() => format!("Aprovada por {} em {}.", p.by, sys::full_date(p.at)),
                (Some(p), Stage::Pr) if !p.by.is_empty() => format!("PR emitida ({}) em {}.", p.by.to_lowercase(), sys::full_date(p.at)),
                (Some(p), Stage::Pr) => format!("PR emitida até {}.", sys::full_date(p.at)),
                (Some(p), Stage::Po) => format!("PO gerada em {}.", sys::full_date(p.at)),
                (Some(p), Stage::Done) => format!("Concluída em {}.", sys::full_date(p.at)),
                (Some(p), _) => format!("Passou em {}.", sys::full_date(p.at)),
                (None, _) => "Etapa já passada (sem registro no log do ISDP).".to_string(),
            }
        } else if cur.is_none() {
            "Fora do fluxo.".to_string()
        } else {
            "Ainda não chegou aqui.".to_string()
        };
        resp.on_hover_text(format!("{title}\n{detail}"));
    }
    if cur.is_none() {
        let note = if stage == Stage::Submission { "Com a subcontratada: fora da contagem" } else { "Cancelada: saiu do fluxo" };
        let g = galley(ui, note, semibold(12.0), TEXT_MUTED, w);
        let r = Rect::from_center_size(pos2(rect.center().x, y), g.size() + vec2(16.0, 6.0));
        ui.painter().rect(r, CornerRadius::same(4), BG_CARD, Stroke::new(1.0, BORDER_CARD), StrokeKind::Inside);
        ui.painter().galley(r.center() - g.size() / 2.0, g, TEXT_MUTED);
    }
}

// ---------------- Análises ----------------

impl VoUi {
    fn analytics(&mut self, ui: &mut Ui, body: Rect) {
        let (vos, _, roster) = self.data();
        let now = sys::unix_now();
        let ins = if self.period == Period::All {
            roster
        } else {
            let key = (Arc::as_ptr(&vos) as usize, self.hidden_gen, self.period, self.sla(), now / 60);
            match &self.period_cache {
                Some((k, ins)) if *k == key => ins.clone(),
                _ => {
                    let ins = Arc::new(insight::compute(&vos, self.period, now, sys::local_offset(), &self.view.me, self.sla_insight()));
                    self.period_cache = Some((key, ins.clone()));
                    ins
                }
            }
        };
        let c = charts::Ctx { ins: &ins, sla: self.sla_insight(), frames: self.frames, base: vos.len() };
        let mut child = t::child_ui(ui, body, Layout::top_down(Align::Min));
        if let Some(go) = charts::page(&mut child, &c, &mut self.period) {
            self.go(go);
        }
    }
}

// ---------------- Ajustes ----------------

/// One setting: its name on the left, the control on the right; the explanation on hover.
pub(crate) fn opt_row(ui: &mut Ui, title: &str, tip: &str, control: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let mut c = t::child_ui(ui, rect, Layout::left_to_right(Align::Center));
    let r = c.add(Label::new(RichText::new(title).font(font(13.0)).color(TEXT_BODY)).truncate());
    if !tip.is_empty() {
        r.on_hover_text(tip);
    }
    c.with_layout(Layout::right_to_left(Align::Center), control);
    t::hline(ui.painter(), rect.left(), rect.right(), rect.bottom(), BORDER_ROW);
}

/// Lista de opções do modelo, com o rótulo de cada valor.
pub(crate) fn select_u32(ui: &mut Ui, id: &str, value: &mut u32, options: &[u32], label: impl Fn(u32) -> String, width: f32) {
    let shown = RichText::new(label(*value)).font(font(13.0));
    t::select(ui, id, width, shown, |ui| {
        for &x in options {
            ui.selectable_value(value, x, label(x));
        }
    });
}

/// Campo de endereço (mono) que grava ao sair do campo. Devolve true quando mudou.
pub(crate) fn url_field(ui: &mut Ui, draft: &mut String, hint: &str) -> bool {
    let w = ui.available_width();
    t::text_field(ui, draft, hint, w).lost_focus()
}

fn days_label(d: u32) -> String {
    format!("{d} dias")
}

impl VoUi {
    /// Três colunas: robô de VOs | backup no OneBox | atividade dos dois.
    fn settings_page(&mut self, ui: &mut Ui, body: Rect) {
        let w = (body.width() - 2.0 * GAP) / 3.0;
        let col = |i: usize| Rect::from_min_size(pos2(body.left() + i as f32 * (w + GAP), body.top()), vec2(w.floor(), body.height()));
        let mut export = false;
        let frames = self.frames;
        t::card_ui(ui, col(0), vec2(1.0, 1.0), |ui| {
            scroll_area("vo-settings", frames).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(15, 14)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    export = self.settings_list(ui);
                });
            });
        });
        t::card_ui(ui, col(1), vec2(1.0, 1.0), |ui| {
            scroll_area("backup-settings", frames).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(15, 14)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.backup.settings(ui);
                });
            });
        });
        self.activity_card(ui, col(2));
        if export {
            self.export_csv();
        }
    }

    /// Returns true when the CSV export was asked for.
    fn settings_list(&mut self, ui: &mut Ui) -> bool {
        let mut export = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(t::card_title("Controle de VOs"));
        ui.label(RichText::new("O robô lê o ISDP com o PC ligado e o programa na bandeja.").font(font(12.0)).color(TEXT_HINT));

        section(ui, "Verificação");
        let mut iv = self.cfg.interval_min;
        opt_row(ui, "Verificar a cada", "Com o PC ligado e o app na bandeja.", |ui| {
            select_u32(ui, "vo-interval", &mut iv, INTERVALS, interval_label, 110.0);
        });
        if iv != self.cfg.interval_min {
            self.cfg.interval_min = iv;
            self.commit();
        }
        let mut paused = self.view.paused;
        let preview = self.preview;
        opt_row(ui, "Pausar verificações", "O robô não abre o ISDP até você retomar.", |ui| {
            if t::switch(ui, &mut paused).changed() && !preview {
                let _ = self.tx.send(Cmd::SetPaused(paused));
            }
        });
        let edge = crate::vo::browser::find_browser(BrowserKind::Edge).is_some();
        let chrome = crate::vo::browser::find_browser(BrowserKind::Chrome).is_some();
        let mut browser = self.cfg.browser;
        opt_row(ui, "Navegador do robô", "Perfil separado, só do robô. Trocar pede login de novo.", |ui| {
            t::segmented(ui, &mut browser, &[Segment::new(BrowserKind::Edge, "Edge").enabled(edge), Segment::new(BrowserKind::Chrome, "Chrome").enabled(chrome)]);
        });
        if browser != self.cfg.browser {
            self.cfg.browser = browser;
            self.commit();
        }
        let mut visible = self.cfg.visible_browser;
        opt_row(ui, "Mostrar o navegador", "Desligado, a verificação roda sem janela.", |ui| {
            t::switch(ui, &mut visible);
        });
        if visible != self.cfg.visible_browser {
            self.cfg.visible_browser = visible;
            self.commit();
        }

        section(ui, "SLA");
        let (mut me_h, mut st_h, mut tot_d) = self.sla();
        opt_row(ui, "Com você", "Tempo máximo na sua fila de aprovação.", |ui| select_u32(ui, "sla_me", &mut me_h, SLA_ME_HOURS, hours_label, 110.0));
        opt_row(ui, "Demais etapas", "Tempo máximo em cada etapa com outras pessoas.", |ui| {
            select_u32(ui, "sla_stage", &mut st_h, SLA_STAGE_HOURS, hours_label, 110.0)
        });
        opt_row(ui, "Total, desde a submissão", "Da primeira submissão até a conclusão. Ao passar, a VO aparece em vermelho e chega um aviso.", |ui| {
            select_u32(ui, "sla_total", &mut tot_d, SLA_TOTAL_DAYS, days_label, 110.0)
        });
        if (me_h, st_h, tot_d) != self.sla() {
            self.cfg.sla_me_h = me_h;
            self.cfg.sla_stage_h = st_h;
            self.cfg.sla_total_d = tot_d;
            self.commit();
        }

        section(ui, "Geral");
        let (mut notify, mut autostart, mut delete) = (self.cfg.notify, self.cfg.autostart, self.cfg.delete_exports);
        opt_row(ui, "Avisos no Windows", "VOs novas com você e VOs que passam do SLA.", |ui| {
            t::switch(ui, &mut notify);
        });
        opt_row(ui, "Iniciar com o Windows", "Abre direto na bandeja (TIM Master Software com --hidden).", |ui| {
            t::switch(ui, &mut autostart);
        });
        opt_row(ui, "Limpar exports no ISDP", "Apaga da lista de exports os arquivos que o robô gerou.", |ui| {
            t::switch(ui, &mut delete);
        });
        if (notify, autostart, delete) != (self.cfg.notify, self.cfg.autostart, self.cfg.delete_exports) {
            let autostart_changed = autostart != self.cfg.autostart;
            self.cfg.notify = notify;
            self.cfg.autostart = autostart;
            self.cfg.delete_exports = delete;
            if autostart_changed && !self.preview {
                sys::set_autostart(self.cfg.autostart);
            }
            self.commit();
        }

        section(ui, "Sessão do ISDP");
        let in_login = self.view.phase == Phase::Login;
        let who = store::person_name(&self.view.me.name);
        let status = if self.view.needs_login {
            "Expirada".to_string()
        } else if in_login {
            "Aguardando login…".to_string()
        } else if !who.is_empty() {
            who
        } else {
            "Não conectado".to_string()
        };
        let idle = self.view.phase == Phase::Idle;
        let needs = self.view.needs_login;
        let mut login = false;
        opt_row(ui, &status, "A sessão fica salva, criptografada, só neste computador.", |ui| {
            if in_login {
                if t::button_fit(ui, "Cancelar login", Kind::Default, 30.0, 12.5).clicked() {
                    engine::LOGIN_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            } else {
                let kind = if needs { Kind::Primary } else { Kind::Default };
                login = ui.add_enabled_ui(idle && !preview, |ui| t::button_fit(ui, "Entrar no ISDP", kind, 30.0, 12.5)).inner.clicked();
            }
        });
        if login {
            self.send(Cmd::Login);
        }

        section(ui, "Dados");
        ui.add_space(2.0);
        t::field_label(ui, "Portal (VO Change Mgmt)", None);
        ui.add_space(5.0);
        if url_field(ui, &mut self.url_draft, PORTAL_URL) && self.url_draft.trim() != self.cfg.portal() {
            let u = self.url_draft.trim().to_string();
            self.cfg.portal_url = if u.is_empty() { PORTAL_URL.into() } else { u };
            self.url_draft = self.cfg.portal();
            self.commit();
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(16.0, 6.0);
            if t::link(ui, Icon::Download, "Exportar CSV").on_hover_text("Todo o histórico, para abrir no Excel.").clicked() {
                export = true;
            }
            if t::link(ui, Icon::FolderOpen, "Pasta do histórico").clicked() {
                sys::open_in_explorer(&config_dir());
            }
            if t::link(ui, Icon::FolderOpen, "Diagnósticos").clicked() {
                sys::open_in_explorer(&diag_dir());
            }
        });
        ui.add_space(6.0);
        export
    }

    /// What both robots did, newest first: the VO checks and the backup, each line tagged.
    fn activity_card(&mut self, ui: &mut Ui, rect: Rect) {
        let mut clear = false;
        let frames = self.frames;
        let p = ui.painter().clone();
        t::paint_card(&p, rect);
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 48.0));
        p.text(pos2(header.left() + 16.0, header.center().y), Align2::LEFT_CENTER, "Atividade", semibold(13.0), TEXT_PRIMARY);
        let tw = p.layout_no_wrap("Atividade".into(), semibold(13.0), TEXT_PRIMARY).size().x;
        p.text(pos2(header.left() + 16.0 + tw + 10.0, header.center().y), Align2::LEFT_CENTER, "VOs e backup, mais recente primeiro", font(12.0), TEXT_HINT);
        let mut c = t::child_ui(ui, header.shrink2(vec2(16.0, 10.0)), Layout::right_to_left(Align::Center));
        if t::button_fit(&mut c, "Limpar", Kind::Default, 28.0, 12.0).on_hover_text("Apaga a atividade desta sessão").clicked() {
            clear = true;
        }
        t::hline(&p, rect.left(), rect.right(), header.bottom(), BORDER_CARD);
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        let r = t::RADIUS_CARD - 1;
        p.rect_filled(body, CornerRadius { nw: 0, ne: 0, sw: r, se: r }, BG_LOG);
        let mut c = t::child_ui(ui, body, Layout::top_down(Align::Min));
        {
            let s = self.shared.lock().unwrap();
            let b = self.backup.shared.lock().unwrap();
            let mut lines: Vec<(i64, &str, (Icon, Color32), &str, bool)> = s
                .log
                .iter()
                .map(|l| (l.at, "VOs", level_look(l.level), l.text.as_str(), l.level == Level::Err))
                .chain(b.log.iter().map(|l| {
                    (l.at, "Backup", crate::vo::backup::ui::level_look(l.level), l.text.as_str(), l.level == crate::vo::backup::engine::Level::Err)
                }))
                .collect();
            // Stable: lines of the same second keep their order.
            lines.sort_by(|a, b| b.0.cmp(&a.0));
            log_lines(&mut c, "activity", frames, lines.iter().map(|(at, src, look, text, err)| (*at, Some(*src), *look, *text, *err)), "Nada ainda nesta sessão.");
        }
        if clear {
            self.shared.lock().unwrap().log.clear();
            self.backup.shared.lock().unwrap().log.clear();
        }
    }
}

/// Ícone e cor de um nível do log do robô de VOs.
fn level_look(l: Level) -> (Icon, Color32) {
    match l {
        Level::Ok => (Icon::Check, SUCCESS),
        Level::Info => (Icon::Info, TEXT_MUTED),
        Level::Warn => (Icon::Warn, WARNING),
        Level::Err => (Icon::Error, ERROR),
    }
}

/// Linhas de log no fundo do log do TMS: hora (mono), ícone, origem opcional e texto.
pub(crate) fn log_lines<'a>(
    ui: &mut Ui,
    id: &str,
    frames: u32,
    lines: impl ExactSizeIterator<Item = (i64, Option<&'a str>, (Icon, Color32), &'a str, bool)>,
    empty: &str,
) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
        if lines.len() == 0 {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(empty).font(font(12.5)).color(TEXT_HINT));
        }
    });
    scroll_area(id, frames).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 14, top: 0, bottom: 10 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            for (at, source, (ic, col), text, err) in lines {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(sys::hms(at)).font(mono(11.5)).color(TEXT_HINT));
                    t::icon(ui, ic, 11.0, col);
                    if let Some(src) = source {
                        let (r, _) = ui.allocate_exact_size(vec2(44.0, 16.0), Sense::hover());
                        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, src, semibold(11.0), TEXT_MUTED);
                    }
                    ui.add(Label::new(RichText::new(text).font(font(12.5)).color(if err { ERROR } else { TEXT_BODY })).wrap());
                });
            }
        });
    });
}
