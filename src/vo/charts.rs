//! A aba Análises: números e gráficos do histórico de VOs, desenhados com o egui no
//! visual do TMS (cards com borda de 1 px, Inter, números em JetBrains Mono).
//! Regras mantidas: um eixo por gráfico, marcas finas com 2 px de espaço, legenda sempre
//! que há duas séries ou mais, cor de situação sempre com ícone e rótulo, dica ao passar o mouse.
//! Séries (Concluídas / Em andamento / Canceladas) validadas no fundo do card: ver `vo::theme`.

use crate::gui::theme::{
    self as t, BG_CARD_SUB, BG_TRACK, BORDER_INPUT, BORDER_ROW, ERROR, Icon, ROW_HOVER, SUCCESS, Segment, TEXT_BODY, TEXT_HINT,
    TEXT_LABEL, TEXT_MUTED, TEXT_PRIMARY, WARNING, bold, font, medium, mono, mono_medium, semibold,
};
use crate::vo::app::{draw_mid, f_label, galley, icon_mid, menu_copy, scroll_area};
use crate::vo::insight::{Bucket, DAY, FLOW, HistBin, Insight, OPEN_STEPS, OUTCOMES, Outcome, Period, Sla, Stage, StepRow, SupplierRow};
use crate::vo::theme::{S_CANCEL, S_DONE, S_OPEN, mix};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Id, Layout, PopupAnchor, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2,
    pos2, vec2,
};

const GAP: f32 = 16.0;
const ROW: f32 = 30.0;

/// What a click in the charts asks the board to show.
pub enum Go {
    Stage(Stage),
    Late,
    Query(String),
}

pub fn series(o: Outcome) -> Color32 {
    match o {
        Outcome::Done => S_DONE,
        Outcome::Open => S_OPEN,
        Outcome::Cancelled => S_CANCEL,
    }
}

/// "< 1 min", "35 min", "18 h", "4,7 d".
pub fn dur(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        "< 1 min".to_string()
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else if s < 2 * DAY {
        format!("{} h", (s + 1800) / 3600)
    } else {
        format!("{:.1} d", s as f64 / DAY as f64).replace('.', ",")
    }
}

fn pct(a: usize, b: usize) -> String {
    if b == 0 { "—".to_string() } else { format!("{}%", (a as f64 * 100.0 / b as f64).round() as i64) }
}

/// Axis top and step: 1, 2 or 5 times a power of ten, at most 5 steps.
fn nice(max: usize) -> (usize, usize) {
    let max = max.max(1);
    let mut mag = 1;
    loop {
        for m in [1, 2, 5] {
            let step = m * mag;
            if max.div_ceil(step) <= 5 {
                return (max.div_ceil(step) * step, step);
            }
        }
        mag *= 10;
    }
}

/// A tooltip that follows the pointer, shown at once (charts should not wait).
fn tip(ui: &Ui, id: Id, title: &str, lines: &[(Option<Color32>, String)]) {
    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), id, PopupAnchor::Pointer).gap(12.0).show(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.label(RichText::new(title).font(semibold(12.5)).color(TEXT_PRIMARY));
        for (c, l) in lines {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(c) = c {
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(2), *c);
                }
                ui.label(RichText::new(l).font(font(12.0)).color(TEXT_BODY));
            });
        }
    });
}

/// Small coloured squares with their names, laid right to left (pass them in reading order).
fn legend(ui: &mut Ui, items: &[(Color32, &str)]) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, (c, name)) in items.iter().enumerate().rev() {
            ui.label(RichText::new(*name).font(font(12.0)).color(TEXT_BODY));
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(2), *c);
            if i > 0 {
                ui.add_space(10.0);
            }
        }
    });
}

/// A chart card of a fixed size: title, a note, an optional legend, then the content.
fn card<R>(ui: &mut Ui, size: Vec2, title: &str, note: &str, keys: &[(Color32, &str)], add: impl FnOnce(&mut Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    t::card_ui(ui, rect, vec2(16.0, 14.0), |ui| {
        ui.horizontal(|ui| {
            ui.set_height(20.0);
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(t::card_title(title));
            if !note.is_empty() {
                ui.label(RichText::new(note).font(font(12.0)).color(TEXT_HINT));
            }
            if !keys.is_empty() {
                legend(ui, keys);
            }
        });
        ui.add_space(10.0);
        add(ui)
    })
}

/// Places cards side by side: widths as fractions of the row.
fn row(ui: &mut Ui, h: f32, parts: &[f32], mut add: impl FnMut(&mut Ui, usize, Vec2)) {
    let w = ui.available_width();
    let free = w - GAP * (parts.len() as f32 - 1.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let mut used = 0.0;
        for (i, f) in parts.iter().enumerate() {
            // The last card takes what is left, so the row ends flush with the others.
            let cw = if i + 1 == parts.len() { free - used } else { (free * f).floor() };
            used += cw;
            add(ui, i, vec2(cw, h));
        }
    });
    ui.add_space(GAP);
}

// ---------------- the page ----------------

pub struct Ctx<'a> {
    pub ins: &'a Insight,
    pub sla: Sla,
    pub frames: u32,
    /// VOs in the whole history.
    pub base: usize,
}

/// Draws the tab. Returns what a click asked the board to show.
pub fn page(ui: &mut Ui, c: &Ctx, period: &mut Period) -> Option<Go> {
    let mut go = None;
    let ins = c.ins;
    ui.horizontal(|ui| {
        ui.set_height(t::SEGMENTED_H);
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(RichText::new("Período").font(medium(12.5)).color(TEXT_LABEL));
        t::segmented(
            ui,
            period,
            &[Segment::new(Period::D30, "Últimos 30 dias"), Segment::new(Period::D90, "Últimos 90 dias"), Segment::new(Period::All, "Todo o histórico")],
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let of = if ins.n == c.base { format!("{} VOs", ins.n) } else { format!("{} de {} VOs", ins.n, c.base) };
            ui.label(RichText::new(format!("{of} que passaram por você · pela data da 1ª submissão")).font(font(12.0)).color(TEXT_HINT));
        });
    });
    ui.add_space(14.0);

    scroll_area("analytics", c.frames).show(ui, |ui| {
        ui.set_width(ui.available_width() - 12.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        tiles(ui, c);
        ui.add_space(GAP);
        row(ui, 292.0, &[0.6, 0.4], |ui, i, size| {
            if i == 0 {
                let note = if ins.weekly { "1ª submissão, por semana" } else { "1ª submissão, por mês" };
                card(ui, size, "Emissão de VOs", note, &legend_outcomes(), |ui| stacked_columns(ui, &ins.buckets, ins.weekly));
            } else if let Some(g) = card(ui, size, "SLA", "", &[], |ui| sla_card(ui, ins, c.sla)) {
                go = Some(g);
            }
        });
        let steps_h = 48.0 + 26.0 + ROW * OPEN_STEPS as f32 + 22.0;
        let sup_n = ins.suppliers.len().clamp(1, 8);
        let sup_h = (48.0 + 26.0 + ROW * sup_n as f32 + 30.0).max(steps_h);
        row(ui, sup_h, &[0.54, 0.46], |ui, i, size| {
            let g = if i == 0 {
                card(ui, size, "Etapas do fluxo", "tracejado = SLA da etapa", &[], |ui| steps_table(ui, ins, c.sla))
            } else {
                card(ui, size, "Por subcontratada", "", &legend_outcomes(), |ui| suppliers(ui, &ins.suppliers, c.sla))
            };
            if g.is_some() {
                go = g;
            }
        });
        let n_list = ins.reasons.len().max(ins.items.len().min(7)).clamp(1, 7);
        row(ui, 48.0 + ROW * n_list as f32 + 22.0, &[0.42, 0.58], |ui, i, size| {
            let g = if i == 0 {
                card(ui, size, "Motivo da mudança", "", &[], |ui| bars(ui, &ins.reasons, ins.n, 7, 190.0, "reason"))
            } else {
                card(ui, size, "Itens mais pedidos", "", &[], |ui| bars(ui, &ins.items, ins.n, 7, 330.0, "item"))
            };
            if g.is_some() {
                go = g;
            }
        });
    });
    go
}

fn legend_outcomes() -> Vec<(Color32, &'static str)> {
    OUTCOMES.iter().map(|&o| (series(o), o.label())).collect()
}

// ---------------- headline numbers ----------------

fn tiles(ui: &mut Ui, c: &Ctx) {
    let ins = c.ins;
    let d = c.sla.total_d;
    let done = ins.counts[Outcome::Done.idx()];
    let cancelled = ins.counts[Outcome::Cancelled.idx()];
    let open = ins.counts[Outcome::Open.idx()];
    let list: [(&str, String, String, String); 6] = [
        ("VOs no período", ins.n.to_string(), format!("{open} em andamento"), "VOs que estavam ou passaram por você, pela data da 1ª submissão.".into()),
        ("Concluídas", done.to_string(), format!("{} do total", pct(done, ins.n)), "Concluídas com PO gerada.".into()),
        ("Canceladas", cancelled.to_string(), format!("{} do total", pct(cancelled, ins.n)), "Canceladas ou encerradas sem PO.".into()),
        (
            "Da submissão à PO",
            ins.total_median.map(dur).unwrap_or_else(|| "—".into()),
            "mediana das concluídas".into(),
            "Tempo da 1ª submissão até a PO gerada. Metade das VOs concluídas levou menos que isso.".into(),
        ),
        (
            "Concluídas no SLA",
            pct(ins.within.0, ins.within.1),
            format!("{} de {} em até {d} dias", ins.within.0, ins.within.1),
            format!("Concluídas em até {d} dias desde a 1ª submissão (SLA total)."),
        ),
        (
            "Sua resposta",
            ins.my_median.map(dur).unwrap_or_else(|| "—".into()),
            format!("mediana · {} decisões", ins.my_n),
            "Tempo entre a VO chegar no seu nível e a sua decisão (aprovar ou devolver).".into(),
        ),
    ];
    let w = ui.available_width();
    let n = list.len() as f32;
    let tw = ((w - 12.0 * (n - 1.0)) / n).floor();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        for (label, value, sub, help) in list {
            let (rect, resp) = ui.allocate_exact_size(vec2(tw, 84.0), Sense::hover());
            t::paint_card(ui.painter(), rect);
            let inner = rect.shrink2(vec2(16.0, 13.0));
            let p = ui.painter();
            let cap = t::elide(p, label, &medium(12.0), inner.width());
            p.text(inner.left_top(), Align2::LEFT_TOP, cap, medium(12.0), TEXT_MUTED);
            p.text(pos2(inner.left(), inner.center().y + 1.0), Align2::LEFT_CENTER, value, bold(24.0), TEXT_PRIMARY);
            let sub = t::elide(p, &sub, &font(12.0), inner.width());
            p.text(inner.left_bottom(), Align2::LEFT_BOTTOM, sub, font(12.0), TEXT_HINT);
            resp.on_hover_text(help);
        }
    });
}

// ---------------- emission per week ----------------

fn stacked_columns(ui: &mut Ui, buckets: &[Bucket], weekly: bool) {
    let size = ui.available_size();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if buckets.is_empty() {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Nenhuma VO no período.", f_label(), TEXT_MUTED);
        return;
    }
    let totals: Vec<usize> = buckets.iter().map(|b| b.counts.iter().sum()).collect();
    let max = *totals.iter().max().unwrap_or(&0);
    let (top, step) = nice(max);
    let plot = Rect::from_min_max(pos2(rect.left() + 30.0, rect.top() + 16.0), pos2(rect.right() - 4.0, rect.bottom() - 22.0));
    let y_of = |v: f32| plot.bottom() - v / top as f32 * plot.height();
    let p = ui.painter().clone();
    let mut v = 0;
    while v <= top {
        let y = y_of(v as f32);
        t::hline(&p, plot.left(), plot.right(), y, if v == 0 { BORDER_INPUT } else { BORDER_ROW });
        p.text(pos2(plot.left() - 8.0, y), Align2::RIGHT_CENTER, v.to_string(), mono(11.0), TEXT_HINT);
        v += step;
    }
    let n = buckets.len();
    let slot = plot.width() / n as f32;
    let bw = (slot * 0.62).clamp(4.0, 46.0);
    let every = if n > 14 { 2 } else { 1 };
    let peak = totals.iter().enumerate().max_by_key(|(i, t)| (**t, *i)).map(|(i, _)| i).unwrap_or(0);
    let mut hovered = None;
    for (i, b) in buckets.iter().enumerate() {
        let cx = plot.left() + slot * (i as f32 + 0.5);
        let hit = Rect::from_min_max(pos2(cx - slot / 2.0, plot.top()), pos2(cx + slot / 2.0, plot.bottom() + 20.0));
        let resp = ui.interact(hit, ui.scope_id().with(("col", i)), Sense::hover());
        if resp.hovered() {
            p.rect_filled(Rect::from_min_max(hit.min, pos2(hit.right(), plot.bottom())), CornerRadius::same(4), ROW_HOVER);
            hovered = Some(i);
        }
        let mut y = plot.bottom();
        let last = (0..3).rev().find(|&k| b.counts[k] > 0);
        for (k, o) in OUTCOMES.iter().enumerate() {
            let c = b.counts[k];
            if c == 0 {
                continue;
            }
            let h = c as f32 / top as f32 * plot.height();
            let gap = if y < plot.bottom() { 2.0 } else { 0.0 };
            let r = Rect::from_min_max(pos2(cx - bw / 2.0, y - h), pos2(cx + bw / 2.0, y - gap));
            let rad = if Some(k) == last { (bw / 2.0).min(3.0) as u8 } else { 0 };
            p.rect_filled(r, CornerRadius { nw: rad, ne: rad, sw: 0, se: 0 }, series(*o));
            y -= h;
        }
        // Totals on the peak and the latest bucket only.
        if (i == peak || i + 1 == n) && totals[i] > 0 {
            p.text(pos2(cx, y - 4.0), Align2::CENTER_BOTTOM, totals[i].to_string(), mono_medium(12.0), TEXT_BODY);
        }
        if i % every == 0 || i + 1 == n {
            p.text(pos2(cx, plot.bottom() + 6.0), Align2::CENTER_TOP, &b.label, mono(11.0), if resp.hovered() { TEXT_PRIMARY } else { TEXT_MUTED });
        }
    }
    if let Some(i) = hovered {
        let b = &buckets[i];
        let title = if weekly { format!("Semana de {}: {} VOs", b.label, totals[i]) } else { format!("{}: {} VOs", b.label, totals[i]) };
        let lines: Vec<(Option<Color32>, String)> =
            OUTCOMES.iter().map(|&o| (Some(series(o)), format!("{} {}", b.counts[o.idx()], o.label().to_lowercase()))).collect();
        tip(ui, ui.scope_id().with("col-tip"), &title, &lines);
    }
}

// ---------------- SLA ----------------

fn caption(ui: &mut Ui, text: &str) {
    ui.label(t::spaced(&text.to_uppercase(), semibold(11.0), TEXT_MUTED, 0.5));
    ui.add_space(6.0);
}

fn sla_card(ui: &mut Ui, ins: &Insight, sla: Sla) -> Option<Go> {
    let mut go = None;
    let open: usize = ins.open_sla.iter().sum();
    caption(ui, &format!("Abertas agora · {open} no fluxo"));
    let parts = [
        (ins.open_sla[0], SUCCESS, Icon::Check, "No prazo"),
        (ins.open_sla[1], WARNING, Icon::Clock, "Perto do limite"),
        (ins.open_sla[2], ERROR, Icon::Flag, "Atrasadas"),
    ];
    let w = ui.available_width();
    let (bar, _) = ui.allocate_exact_size(vec2(w, 10.0), Sense::hover());
    let p = ui.painter().clone();
    if open == 0 {
        p.rect_filled(bar, CornerRadius::same(5), BG_TRACK);
    } else {
        let shown: Vec<_> = parts.iter().filter(|x| x.0 > 0).collect();
        let gaps = 2.0 * (shown.len() as f32 - 1.0);
        let mut x = bar.left();
        for (j, (n, c, ..)) in shown.iter().enumerate() {
            let sw = (bar.width() - gaps) * *n as f32 / open as f32;
            let r = Rect::from_min_size(pos2(x, bar.top()), vec2(sw.max(2.0), bar.height()));
            let (first, last) = (j == 0, j + 1 == shown.len());
            let rr = |b: bool| if b { 5 } else { 0 };
            p.rect_filled(r, CornerRadius { nw: rr(first), sw: rr(first), ne: rr(last), se: rr(last) }, *c);
            x += sw + 2.0;
        }
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, (n, c, g, label)) in parts.iter().enumerate() {
            let r = ui
                .horizontal(|ui| {
                    t::icon(ui, *g, 12.0, *c);
                    ui.label(RichText::new(*label).font(font(12.5)).color(TEXT_BODY));
                    ui.label(RichText::new(n.to_string()).font(mono_medium(12.5)).color(TEXT_PRIMARY));
                })
                .response;
            if i == 2 && *n > 0 {
                let resp = ui.interact(r.rect, ui.scope_id().with("late-link"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Ver as atrasadas no painel");
                if resp.clicked() {
                    go = Some(Go::Late);
                }
            }
            ui.add_space(12.0);
        }
    });
    ui.add_space(16.0);
    let done: usize = ins.hist.iter().map(|b| b.n).sum();
    let over: usize = ins.hist.iter().filter(|b| b.over).map(|b| b.n).sum();
    caption(ui, "Duração total das concluídas · dias da 1ª submissão à PO");
    histogram(ui, &ins.hist, sla.total_d, done, over);
    go
}

fn histogram(ui: &mut Ui, bins: &[HistBin], total_d: u32, done: usize, over: usize) {
    let size = ui.available_size();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter().clone();
    if done == 0 {
        p.text(rect.center(), Align2::CENTER_CENTER, "Nenhuma VO concluída no período.", f_label(), TEXT_MUTED);
        return;
    }
    let max = bins.iter().map(|b| b.n).max().unwrap_or(0);
    let (top, _) = nice(max);
    let plot = Rect::from_min_max(pos2(rect.left() + 4.0, rect.top() + 18.0), pos2(rect.right() - 4.0, rect.bottom() - 20.0));
    let n = bins.len();
    let slot = plot.width() / n as f32;
    let bw = slot - 2.0;
    t::hline(&p, plot.left(), plot.right(), plot.bottom(), BORDER_INPUT);
    let mut hovered = None;
    for (i, b) in bins.iter().enumerate() {
        let x0 = plot.left() + slot * i as f32 + 1.0;
        let hit = Rect::from_min_max(pos2(x0, plot.top()), pos2(x0 + bw, plot.bottom() + 18.0));
        let resp = ui.interact(hit, ui.scope_id().with(("bin", i)), Sense::hover());
        if resp.hovered() {
            p.rect_filled(Rect::from_min_max(hit.min, pos2(hit.right(), plot.bottom())), CornerRadius::same(4), ROW_HOVER);
            hovered = Some(i);
        }
        if b.n > 0 {
            let h = b.n as f32 / top as f32 * plot.height();
            let r = Rect::from_min_max(pos2(x0, plot.bottom() - h), pos2(x0 + bw, plot.bottom()));
            p.rect_filled(r, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, if b.over { ERROR } else { S_OPEN });
            p.text(pos2(r.center().x, r.top() - 3.0), Align2::CENTER_BOTTOM, b.n.to_string(), mono(11.5), TEXT_BODY);
        }
        p.text(pos2(x0 + bw / 2.0, plot.bottom() + 5.0), Align2::CENTER_TOP, &b.label, mono(11.0), TEXT_MUTED);
    }
    // The SLA line, between the last bin inside and the first one past it.
    if let Some(k) = bins.iter().position(|b| b.over) {
        let x = plot.left() + slot * k as f32;
        let pts = [pos2(x, plot.top() - 14.0), pos2(x, plot.bottom())];
        p.extend(Shape::dashed_line(&pts, Stroke::new(1.5, TEXT_BODY), 4.0, 3.0));
        let label = format!("SLA {total_d} d · {over} acima ({})", pct(over, done));
        let color = if over > 0 { ERROR } else { TEXT_BODY };
        let mut lx = x + 6.0;
        if over > 0 {
            t::paint_icon(&p, Icon::Flag, pos2(lx + 5.5, plot.top() - 7.0), 11.0, ERROR);
            lx += 16.0;
        }
        p.text(pos2(lx, plot.top() - 14.0), Align2::LEFT_TOP, label, semibold(12.0), color);
    }
    if let Some(i) = hovered {
        let b = &bins[i];
        let state = if b.over { format!("acima do SLA de {total_d} dias") } else { format!("dentro do SLA de {total_d} dias") };
        tip(ui, ui.scope_id().with("bin-tip"), &format!("{} dias: {} VOs", b.label, b.n), &[(None, format!("{} das concluídas · {state}", pct(b.n, done)))]);
    }
}

// ---------------- the steps ----------------

fn step_label(i: usize) -> (&'static str, &'static str) {
    let st = FLOW[i];
    (st.short(), st.name())
}

/// Cabeçalho de tabela do modelo: faixa clara e rótulos em maiúsculas espaçadas.
fn table_head(ui: &mut Ui, w: f32, heads: &[(f32, &str)]) {
    let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
    ui.painter().rect_filled(hr, CornerRadius::same(4), BG_CARD_SUB);
    for (x, h) in heads {
        if h.is_empty() {
            continue;
        }
        let g = ui.painter().layout_job(t::spaced(&h.to_uppercase(), semibold(10.5), TEXT_MUTED, 0.5));
        ui.painter().galley(pos2(hr.left() + x, hr.center().y - g.size().y / 2.0), g, TEXT_MUTED);
    }
    ui.add_space(2.0);
}

fn steps_table(ui: &mut Ui, ins: &Insight, sla: Sla) -> Option<Go> {
    let mut go = None;
    let w = ui.available_width();
    let (lab, val, dec, ret, now) = (150.0, 78.0, 74.0, 90.0, 70.0);
    let bar_w = (w - lab - val - dec - ret - now - 16.0).max(40.0);
    let mut xs = [0.0; 6];
    let mut at = 0.0;
    for (i, cw) in [lab, bar_w + 16.0, val, dec, ret, now].iter().enumerate() {
        xs[i] = at;
        at += cw;
    }
    let left = ui.cursor().left();
    table_head(ui, w, &[(xs[0] + 8.0, "Etapa"), (xs[1] + 8.0, "Tempo mediano até a decisão"), (xs[3] + 8.0, "Decisões"), (xs[4] + 8.0, "Devoluções"), (xs[5] + 8.0, "Abertas")]);
    let limit = |i: usize| (if i == 0 { sla.me_h } else { sla.stage_h }) as i64 * 3600;
    let max = ins.steps.iter().filter_map(|s| s.median).chain((0..OPEN_STEPS).map(limit)).max().unwrap_or(1).max(1) as f32 * 1.06;
    for (i, s) in ins.steps.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
        let p = ui.painter().clone();
        if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(4), ROW_HOVER);
        }
        t::hline(&p, rect.left(), rect.right(), rect.bottom(), BORDER_ROW);
        let y = rect.center().y;
        let (short, name) = step_label(i);
        // Tag + who.
        let tag = galley(ui, short, semibold(11.0), t::ACCENT_TEXT, 40.0);
        let tr = Rect::from_min_size(pos2(left + 8.0, y - 10.0), vec2(30.0, 20.0));
        p.rect_filled(tr, CornerRadius::same(4), mix(t::BG_CARD, t::ACCENT, 0.18));
        p.galley(tr.center() - tag.size() / 2.0, tag, t::ACCENT_TEXT);
        let who = if i < 6 {
            s.who()
        } else if i == 6 {
            "Emissão da PR".into()
        } else {
            "Geração da PO".into()
        };
        draw_mid(ui, tr.right() + 8.0, y, who, f_label(), TEXT_BODY, lab - 40.0);
        // Bar.
        let bx = left + xs[1] + 8.0;
        let bw = bar_w;
        let lim = limit(i);
        let over = s.median.is_some_and(|m| m > lim);
        if let Some(m) = s.median {
            let len = (m as f32 / max * bw).max(3.0);
            p.rect_filled(Rect::from_min_size(pos2(bx, y - 5.0), vec2(len, 10.0)), CornerRadius { nw: 0, sw: 0, ne: 3, se: 3 }, S_OPEN);
            let mut tx = left + xs[2] + 8.0;
            if over {
                tx += icon_mid(ui, Icon::Flag, tx, y, 11.0, ERROR);
            }
            draw_mid(ui, tx, y, dur(m), if over { mono_medium(12.5) } else { mono(12.5) }, if over { ERROR } else { TEXT_PRIMARY }, val - 8.0);
        } else {
            draw_mid(ui, left + xs[2] + 8.0, y, "—", f_label(), TEXT_HINT, val);
        }
        // The step's SLA, as a dashed tick across the row.
        let sx = bx + lim as f32 / max * bw;
        p.extend(Shape::dashed_line(&[pos2(sx, rect.top() + 4.0), pos2(sx, rect.bottom() - 4.0)], Stroke::new(1.0, TEXT_MUTED), 3.0, 2.0));
        // Numbers.
        let num = |x: f32, v: String, c: Color32| {
            draw_mid(ui, left + x + 8.0, y, v, mono(12.5), c, 60.0);
        };
        num(xs[3], if s.n > 0 { s.n.to_string() } else { "—".into() }, TEXT_BODY);
        num(xs[4], if i < 6 && s.returns > 0 { s.returns.to_string() } else { "—".into() }, if s.returns > 0 { TEXT_BODY } else { TEXT_HINT });
        let nx = left + xs[5] + 8.0;
        let nw = draw_mid(ui, nx, y, if s.now > 0 { s.now.to_string() } else { "—".into() }, mono_medium(12.5), if s.now > 0 { TEXT_PRIMARY } else { TEXT_HINT }, 30.0).x;
        if s.late_now > 0 {
            let fx = nx + nw + 8.0;
            let fw = icon_mid(ui, Icon::Flag, fx, y, 10.0, ERROR) - 2.0;
            draw_mid(ui, fx + fw, y, s.late_now.to_string(), mono(12.0), ERROR, 24.0);
        }
        if resp.hovered() {
            step_tip(ui, i, name, s, lim, over);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            go = Some(Go::Stage(FLOW[i]));
        }
    }
    go
}

fn step_tip(ui: &Ui, i: usize, name: &str, s: &StepRow, lim: i64, over: bool) {
    let mut lines = Vec::new();
    if i < 6 {
        if !s.role.is_empty() {
            lines.push((None, format!("Papel: {}", s.role)));
        }
        if !s.approver.is_empty() {
            lines.push((None, format!("Quem mais aprova: {}", s.approver)));
        }
    }
    match s.median {
        Some(m) => lines.push((None, format!("Tempo mediano: {} ({} medições) · SLA {}{}", dur(m), s.n, dur(lim), if over { ", acima" } else { "" }))),
        None => lines.push((None, "Sem medições no período".into())),
    }
    if i < 6 {
        lines.push((None, format!("Devoluções neste nível: {}", s.returns)));
    }
    lines.push((None, format!("Abertas agora: {}{}", s.now, if s.late_now > 0 { format!(" ({} atrasadas)", s.late_now) } else { String::new() })));
    lines.push((None, "Clique para ver no painel".into()));
    tip(ui, ui.scope_id().with(("step-tip", i)), name, &lines);
}

// ---------------- suppliers ----------------

/// "EMPRESA EXEMPLO TELECOMUNICACOES LTDA" → "EMPRESA EXEMPLO TELECOMUNICACOES".
fn supplier_short(name: &str) -> String {
    let mut s = name.split(" - ").next().unwrap_or(name).trim().to_string();
    for suffix in [" LTDA.", " LTDA", " Ltda", " ME", " S.A.", " SA", " EIRELI"] {
        if let Some(x) = s.strip_suffix(suffix) {
            s = x.trim().to_string();
        }
    }
    s
}

fn suppliers(ui: &mut Ui, rows: &[SupplierRow], sla: Sla) -> Option<Go> {
    let mut go = None;
    let w = ui.available_width();
    let (lab, med, within) = (200.0, 80.0, 76.0);
    let bar_w = w - lab - med - within - 24.0;
    let left = ui.cursor().left();
    let xs = [0.0, lab + 8.0, lab + 8.0 + bar_w + 8.0, lab + 8.0 + bar_w + 8.0 + med];
    let in_d = format!("Em {} d", sla.total_d);
    table_head(ui, w, &[(xs[0] + 8.0, "Subcontratada"), (xs[1] + 8.0, "VOs"), (xs[2] + 8.0, "Até a PO"), (xs[3] + 8.0, in_d.as_str())]);
    if rows.is_empty() {
        ui.add_space(20.0);
        ui.label(RichText::new("Nenhuma VO no período.").font(font(13.0)).color(TEXT_MUTED));
        return None;
    }
    let max = rows.iter().map(|r| r.total()).max().unwrap_or(1).max(1) as f32;
    let shown = rows.len().min(8);
    for (i, s) in rows.iter().take(shown).enumerate() {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
        let p = ui.painter().clone();
        if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(4), ROW_HOVER);
        }
        t::hline(&p, rect.left(), rect.right(), rect.bottom(), BORDER_ROW);
        let y = rect.center().y;
        draw_mid(ui, left + 8.0, y, supplier_short(&s.name), f_label(), TEXT_BODY, lab - 8.0);
        // Stacked bar: done, open, cancelled, with 2 px gaps.
        let bx = left + xs[1] + 8.0;
        let full = (bar_w - 44.0) * s.total() as f32 / max;
        let parts: Vec<(usize, Color32)> = OUTCOMES.iter().map(|&o| (s.counts[o.idx()], series(o))).filter(|x| x.0 > 0).collect();
        let gaps = 2.0 * (parts.len() as f32 - 1.0).max(0.0);
        let mut x = bx;
        for (j, (n, c)) in parts.iter().enumerate() {
            let sw = ((full - gaps) * *n as f32 / s.total().max(1) as f32).max(2.0);
            let last = j + 1 == parts.len();
            let rr = if last { 3 } else { 0 };
            p.rect_filled(Rect::from_min_size(pos2(x, y - 6.0), vec2(sw, 12.0)), CornerRadius { nw: 0, sw: 0, ne: rr, se: rr }, *c);
            x += sw + 2.0;
        }
        draw_mid(ui, x + 6.0, y, s.total().to_string(), mono_medium(12.5), TEXT_PRIMARY, 40.0);
        draw_mid(ui, left + xs[2] + 8.0, y, s.median.map(dur).unwrap_or_else(|| "—".into()), mono(12.5), if s.median.is_some() { TEXT_BODY } else { TEXT_HINT }, med);
        let wc = if s.within.1 == 0 {
            TEXT_HINT
        } else if s.within.0 < s.within.1 {
            TEXT_BODY
        } else {
            SUCCESS
        };
        let mut wx = left + xs[3] + 8.0;
        if s.within.1 > 0 && s.within.0 == s.within.1 {
            wx += icon_mid(ui, Icon::Check, wx, y, 11.0, SUCCESS);
        }
        draw_mid(ui, wx, y, pct(s.within.0, s.within.1), mono(12.5), wc, within);
        if resp.hovered() {
            let mut lines: Vec<(Option<Color32>, String)> =
                OUTCOMES.iter().map(|&o| (Some(series(o)), format!("{} {}", s.counts[o.idx()], o.label().to_lowercase()))).collect();
            if let Some(m) = s.median {
                lines.push((None, format!("Da 1ª submissão à PO: {} (mediana)", dur(m))));
            }
            if s.within.1 > 0 {
                lines.push((None, format!("Concluídas em até {} dias: {} de {}", sla.total_d, s.within.0, s.within.1)));
            }
            if s.late_now > 0 {
                lines.push((None, format!("Atrasadas agora: {}", s.late_now)));
            }
            lines.push((None, "Clique para ver as VOs no painel · clique direito para copiar o nome".into()));
            tip(ui, ui.scope_id().with(("sup-tip", i)), &s.name, &lines);
        }
        resp.context_menu(|ui| menu_copy(ui, "Copiar nome da subcontratada", &s.name));
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            go = Some(Go::Query(s.name.clone()));
        }
    }
    if rows.len() > shown {
        let rest: usize = rows[shown..].iter().map(|r| r.total()).sum();
        ui.add_space(6.0);
        ui.label(RichText::new(format!("+ {} subcontratadas com {rest} VOs", rows.len() - shown)).font(font(12.0)).color(TEXT_HINT));
    }
    go
}

// ---------------- simple ranked bars ----------------

/// One bar per entry (ranked), the rest folded into "Outros". Click searches the board.
fn bars(ui: &mut Ui, list: &[(String, usize)], total: usize, max_rows: usize, lab: f32, key: &str) -> Option<Go> {
    let mut go = None;
    if list.is_empty() {
        ui.add_space(20.0);
        ui.label(RichText::new("Nenhuma VO no período.").font(font(13.0)).color(TEXT_MUTED));
        return None;
    }
    let mut rows: Vec<(String, usize, bool)> = list.iter().map(|(k, n)| (k.clone(), *n, false)).collect();
    if rows.len() > max_rows {
        let rest: usize = rows[max_rows - 1..].iter().map(|r| r.1).sum();
        rows.truncate(max_rows - 1);
        rows.push((format!("Outros ({})", list.len() - (max_rows - 1)), rest, true));
    }
    let w = ui.available_width();
    let lab = lab.min(w * 0.5);
    let left = ui.cursor().left();
    let bar_w = w - lab - 16.0 - 84.0;
    let max = rows.iter().map(|r| r.1).max().unwrap_or(1).max(1) as f32;
    for (i, (name, n, other)) in rows.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW), if *other { Sense::hover() } else { Sense::click() });
        let p = ui.painter().clone();
        if resp.hovered() && !other {
            p.rect_filled(rect, CornerRadius::same(4), ROW_HOVER);
        }
        let y = rect.center().y;
        draw_mid(ui, left + 8.0, y, name.clone(), f_label(), if *other { TEXT_MUTED } else { TEXT_BODY }, lab - 8.0);
        let bx = left + lab + 8.0;
        let len = (bar_w * *n as f32 / max).max(3.0);
        p.rect_filled(Rect::from_min_size(pos2(bx, y - 5.0), vec2(len, 10.0)), CornerRadius { nw: 0, sw: 0, ne: 3, se: 3 }, if *other { BG_TRACK } else { S_OPEN });
        let tw = draw_mid(ui, bx + len + 8.0, y, n.to_string(), mono_medium(12.5), TEXT_PRIMARY, 40.0).x;
        draw_mid(ui, bx + len + 8.0 + tw + 6.0, y, pct(*n, total), mono(11.5), TEXT_HINT, 44.0);
        if resp.hovered() && !other {
            tip(
                ui,
                ui.scope_id().with((key, i)),
                name,
                &[(None, format!("{n} VOs · {} do período", pct(*n, total))), (None, "Clique para ver no painel · clique direito para copiar".into())],
            );
        }
        if !other {
            resp.context_menu(|ui| menu_copy(ui, "Copiar texto", name));
        }
        if !other && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            go = Some(Go::Query(name.clone()));
        }
    }
    go
}
