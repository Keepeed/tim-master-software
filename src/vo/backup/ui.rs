//! A aba Backup e o card do backup nos Ajustes, no visual do TMS.
//! A ação principal ("Fazer backup agora" / "Entrar no OneBox") e a situação do backup
//! ficam na barra secundária da aba (`vo::app`), no mesmo lugar da do robô de VOs.

use super::config::*;
use super::engine::{self, Cmd, FileStatus, Phase, Shared};
use crate::gui::theme::{
    self as t, ACCENT, BORDER_CARD, ERROR, FIELD_H, Icon, Kind, SUCCESS, Segment, TEXT_BODY, TEXT_HINT, TEXT_MUTED, TEXT_PRIMARY, WARNING, bold,
    font, medium, semibold,
};
use crate::vo::app::{StatusLine, hairline, log_lines, opt_row, scroll_area, section, url_field};
use crate::vo::sys;
use crate::vo::theme::mix;
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, Label, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GAP: f32 = 16.0;

pub struct View {
    pub paused: bool,
    pub phase: Phase,
    pub files: HashMap<u64, FileStatus>,
    pub needs_login: bool,
    pub errors: usize,
    pub sent: u32,
    pub blocked: bool,
}

impl View {
    pub fn busy(&self) -> bool {
        self.phase != Phase::Idle
    }
}

pub struct BackupTab {
    pub cfg: Config,
    pub shared: Arc<Mutex<Shared>>,
    pub tx: Sender<Cmd>,
    url_draft: String,
    editing_url: Option<(u64, String)>,
    confirm_remove: Option<u64>,
    preview: bool,
}

/// "47:05", "1:02:09".
fn countdown(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

/// Share of the interval already elapsed, for the progress bars.
fn elapsed_frac(next_due: Option<Instant>, interval_min: u32) -> f32 {
    let Some(t) = next_due else { return 0.0 };
    let total = (interval_min.max(1) * 60) as f32;
    let left = t.saturating_duration_since(Instant::now()).as_secs_f32();
    1.0 - (left / total).clamp(0.0, 1.0)
}

/// A thin progress bar across the available width.
fn bar(ui: &mut Ui, frac: f32, height: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    t::paint_progress(ui.painter(), rect, frac, color);
}

/// An icon and a line of text, kept together.
fn meta(ui: &mut Ui, icon: Icon, icon_color: Color32, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        t::icon(ui, icon, 11.5, icon_color);
        ui.add(Label::new(RichText::new(text).font(font(12.5)).color(color)).truncate());
    });
}

impl BackupTab {
    pub fn new(cfg: Config, shared: Arc<Mutex<Shared>>, tx: Sender<Cmd>, preview: bool) -> Self {
        Self { url_draft: cfg.default_url.clone(), cfg, shared, tx, editing_url: None, confirm_remove: None, preview }
    }

    pub fn send(&self, c: Cmd) {
        if !self.preview {
            let _ = self.tx.send(c);
        }
    }

    fn commit(&mut self) {
        if self.preview {
            // Prévia: só a interface, nada é gravado.
            return;
        }
        self.cfg.save();
        self.send(Cmd::Reload(self.cfg.clone()));
    }

    pub fn view(&self) -> View {
        let s = self.shared.lock().unwrap();
        View {
            paused: s.paused,
            phase: s.phase.clone(),
            errors: s.files.values().filter(|f| f.last_error.is_some()).count(),
            files: s.files.clone(),
            needs_login: s.needs_login,
            sent: s.sent,
            blocked: s.blocked,
        }
    }

    /// Something can be backed up right now.
    pub fn can_run(&self, v: &View) -> bool {
        !self.preview && !v.blocked && !v.busy() && self.cfg.files.iter().any(|f| f.enabled)
    }

    /// The backup in one line: icon (None = carregando), colour, text.
    pub fn status(&self, v: &View) -> StatusLine {
        let missing = self.cfg.files.iter().filter(|f| f.enabled && !f.path.exists()).count();
        let line = |icon, color, text: String| StatusLine { icon, color, text, tip: String::new() };
        match &v.phase {
            Phase::Copying(n) => line(None, ACCENT, format!("Copiando {n}")),
            Phase::Uploading(n) => line(None, ACCENT, format!("Enviando {n} ao OneBox")),
            Phase::Login => line(None, ACCENT, "Aguardando seu login no OneBox".to_string()),
            Phase::Idle if v.blocked => line(Some(Icon::Warn), WARNING, "Backup em espera".to_string()),
            Phase::Idle if v.paused => line(Some(Icon::Pause), TEXT_MUTED, "Backups pausados".to_string()),
            Phase::Idle if self.cfg.files.is_empty() => line(Some(Icon::Info), TEXT_MUTED, "Nenhuma planilha no backup".to_string()),
            Phase::Idle if v.needs_login => line(Some(Icon::Warn), ERROR, "Login no OneBox necessário".to_string()),
            Phase::Idle if missing > 0 => line(Some(Icon::Warn), ERROR, "Planilha não encontrada".to_string()),
            Phase::Idle if v.errors > 0 => line(Some(Icon::Warn), ERROR, "O último envio falhou".to_string()),
            Phase::Idle => line(Some(Icon::Check), SUCCESS, "Backup em dia".to_string()),
        }
    }

    fn add_files(&mut self) {
        let picked = rfd::FileDialog::new().set_title("Escolha as planilhas para backup").add_filter("Planilhas Excel", &["xlsx", "xlsm", "xlsb", "xls"]).pick_files();
        let Some(paths) = picked else { return };
        for p in paths {
            if self.cfg.files.iter().any(|f| f.path == p) {
                continue;
            }
            let id = self.cfg.next_id();
            self.cfg.files.push(FileEntry { id, path: p, interval_min: 15, url: None, enabled: true });
        }
        self.commit();
    }

    fn apply(&mut self, id: u64, a: &str) {
        let Some(i) = self.cfg.files.iter().position(|f| f.id == id) else { return };
        match a {
            "now" => self.send(Cmd::BackupNow(Some(id))),
            "reveal" => sys::reveal_in_explorer(&self.cfg.files[i].path),
            "toggle" => {
                self.cfg.files[i].enabled = !self.cfg.files[i].enabled;
                self.commit();
            }
            "remove" => {
                self.confirm_remove = None;
                if self.preview {
                    return;
                }
                self.cfg.files.remove(i);
                let _ = std::fs::remove_dir_all(staging_dir().join(id.to_string()));
                self.commit();
            }
            "commit" => self.commit(),
            _ => {}
        }
    }

    // ---------------- the tab ----------------

    /// A página inteira em `body`: situação, números e atividade à esquerda; planilhas à direita.
    pub fn page(&mut self, ui: &mut Ui, body: Rect, frames: u32) {
        let v = self.view();
        let mut top = body.top();
        if v.blocked {
            blocked_banner(ui, Rect::from_min_size(body.min, vec2(body.width(), 52.0)));
            top += 52.0 + 12.0;
        }
        let total = body.width();
        let left_w = (total * 0.32).clamp(340.0, 420.0).floor();
        let left = Rect::from_min_max(pos2(body.left(), top), pos2(body.left() + left_w, body.bottom()));
        let right = Rect::from_min_max(pos2(left.right() + GAP, top), body.max);
        let status = Rect::from_min_size(left.min, vec2(left.width(), 176.0));
        self.status_card(ui, status, &v);
        let tiles = Rect::from_min_size(pos2(left.left(), status.bottom() + 12.0), vec2(left.width(), 76.0));
        self.tiles(ui, tiles, &v);
        let act = Rect::from_min_max(pos2(left.left(), tiles.bottom() + 12.0), left.max);
        self.activity(ui, act, frames);
        self.files_card(ui, right, &v, frames);
    }

    fn status_card(&mut self, ui: &mut Ui, rect: Rect, v: &View) {
        let st = self.status(v);
        let next = self
            .cfg
            .files
            .iter()
            .filter(|f| f.enabled)
            .filter_map(|f| v.files.get(&f.id).and_then(|s| s.next_due).map(|t| (t, f)))
            .min_by_key(|(t, _)| *t);
        let mut toggle_pause = false;
        let preview = self.preview;
        let files_empty = self.cfg.files.is_empty();
        t::card_ui(ui, rect, vec2(16.0, 14.0), |ui| {
            // Situação (ícone + título) à esquerda, pausar/retomar à direita.
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            let cy = row.center().y;
            match st.icon {
                Some(i) => {
                    t::paint_icon(ui.painter(), i, pos2(row.left() + 7.0, cy), 13.0, st.color);
                }
                None => t::paint_spinner(ui.painter(), pos2(row.left() + 7.0, cy), 5.5, ui.input(|i| i.time), ACCENT),
            }
            let mut c = t::child_ui(ui, row, Layout::right_to_left(Align::Center));
            let (icon, tip) = if v.paused { (Icon::Play, "Retomar backups") } else { (Icon::Pause, "Pausar backups") };
            if c.add_enabled_ui(!preview, |ui| t::icon_button(ui, icon, 28.0, tip)).inner.clicked() {
                toggle_pause = true;
            }
            let title_max = c.min_rect().left() - 10.0 - (row.left() + 22.0);
            let title = t::elide(ui.painter(), &st.text, &semibold(13.0), title_max);
            ui.painter().text(pos2(row.left() + 22.0, cy), Align2::LEFT_CENTER, title, semibold(13.0), TEXT_PRIMARY);
            let idle_reason = if files_empty {
                Some("Adicione uma planilha para começar")
            } else if v.blocked {
                Some("Feche o Backup Robot separado")
            } else if v.paused {
                Some("Retome para voltar a copiar e enviar")
            } else {
                None
            };
            let (figure, caption, frac, live) = match (idle_reason, next) {
                (Some(r), _) => ("—".to_string(), r.to_string(), 0.0, false),
                (None, Some((t, f))) => (countdown(t.saturating_duration_since(Instant::now())), file_name(&f.path), elapsed_frac(Some(t), f.interval_min), true),
                (None, None) => ("—".to_string(), "Nenhuma planilha ativa".to_string(), 0.0, false),
            };
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(t::spaced("PRÓXIMO BACKUP", semibold(11.0), TEXT_MUTED, 0.66));
                ui.label(RichText::new(figure).font(t::mono_medium(34.0)).color(if live { TEXT_PRIMARY } else { TEXT_HINT }));
                ui.add(Label::new(RichText::new(caption).font(font(12.5)).color(TEXT_BODY)).truncate());
            });
            ui.add_space(10.0);
            bar(ui, frac, 6.0, ACCENT);
        });
        if toggle_pause {
            self.send(Cmd::SetPaused(!v.paused));
        }
    }

    fn tiles(&mut self, ui: &mut Ui, rect: Rect, v: &View) {
        let pending: usize = v.files.values().map(|f| f.pending).sum();
        let tiles = [
            ("Planilhas", self.cfg.files.len(), TEXT_PRIMARY, "Planilhas no backup"),
            ("Na fila", pending, if pending > 0 { WARNING } else { TEXT_PRIMARY }, "Cópias aguardando envio ao OneBox"),
            ("Enviadas", v.sent as usize, TEXT_PRIMARY, "Envios confirmados desde que o programa abriu"),
        ];
        let tw = ((rect.width() - 2.0 * 12.0) / 3.0).floor();
        for (i, (label, n, color, tip)) in tiles.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (tw + 12.0), rect.top()), vec2(if i == 2 { rect.right() - (rect.left() + 2.0 * (tw + 12.0)) } else { tw }, rect.height()));
            t::paint_card(ui.painter(), r);
            let p = ui.painter();
            p.text(pos2(r.left() + 14.0, r.top() + 12.0), Align2::LEFT_TOP, label, medium(12.0), TEXT_MUTED);
            let value = p.text(pos2(r.left() + 14.0, r.bottom() - 10.0), Align2::LEFT_BOTTOM, n.to_string(), bold(24.0), color);
            if label == "Na fila" && pending > 0 {
                t::paint_icon(p, Icon::Upload, pos2(value.right() + 12.0, value.center().y), 13.0, WARNING);
            }
            ui.interact(r, ui.scope_id().with(("backup-tile", i)), Sense::hover()).on_hover_text(tip);
        }
    }

    fn activity(&mut self, ui: &mut Ui, rect: Rect, frames: u32) {
        let mut clear = false;
        let p = ui.painter().clone();
        t::paint_card(&p, rect);
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 48.0));
        p.text(pos2(header.left() + 16.0, header.center().y), Align2::LEFT_CENTER, "Atividade do backup", semibold(13.0), TEXT_PRIMARY);
        let mut c = t::child_ui(ui, header.shrink2(vec2(16.0, 10.0)), Layout::right_to_left(Align::Center));
        if t::button_fit(&mut c, "Limpar", Kind::Default, 28.0, 12.0).on_hover_text("Apaga a atividade desta sessão").clicked() {
            clear = true;
        }
        t::hline(&p, rect.left(), rect.right(), header.bottom(), BORDER_CARD);
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        let r = t::RADIUS_CARD - 1;
        p.rect_filled(body, CornerRadius { nw: 0, ne: 0, sw: r, se: r }, t::BG_LOG);
        let mut c = t::child_ui(ui, body, Layout::top_down(Align::Min));
        {
            let s = self.shared.lock().unwrap();
            let lines = s.log.iter().map(|l| (l.at, None, level_look(l.level), l.text.as_str(), l.level == engine::Level::Err));
            log_lines(&mut c, "backup-activity", frames, lines, "Cada cópia e cada envio aparecem aqui.");
        }
        if clear {
            self.shared.lock().unwrap().log.clear();
        }
    }

    fn files_card(&mut self, ui: &mut Ui, rect: Rect, v: &View, frames: u32) {
        let mut action: Option<(u64, &'static str)> = None;
        let mut add = false;
        let p = ui.painter().clone();
        t::paint_card(&p, rect);
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 52.0));
        let title = p.text(pos2(header.left() + 16.0, header.center().y), Align2::LEFT_CENTER, "Planilhas no backup", semibold(13.0), TEXT_PRIMARY);
        let mut c = t::child_ui(ui, header.shrink2(vec2(16.0, 10.0)), Layout::right_to_left(Align::Center));
        if !self.cfg.files.is_empty() {
            add = c.add_enabled_ui(!self.preview, |ui| t::button_fit(ui, "+ Adicionar planilha", Kind::Default, FIELD_H, 13.0)).inner.clicked();
        }
        let hint_right = c.min_rect().left() - 12.0;
        let hint = "cópia do Excel aberto (inclusive o que não foi salvo) enviada ao OneBox";
        let hint = t::elide(&p, hint, &font(12.0), hint_right - (title.right() + 10.0));
        p.text(pos2(title.right() + 10.0, header.center().y), Align2::LEFT_CENTER, hint, font(12.0), TEXT_HINT);
        t::hline(&p, rect.left(), rect.right(), header.bottom(), BORDER_CARD);
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom() + 1.0), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        let mut c = t::child_ui(ui, body, Layout::top_down(Align::Min));

        if self.cfg.files.is_empty() {
            c.add_space(60.0);
            c.vertical_centered(|ui| {
                t::icon(ui, Icon::Doc, 26.0, ACCENT);
                ui.add_space(8.0);
                ui.label(RichText::new("Nenhuma planilha no backup").font(semibold(15.0)).color(TEXT_PRIMARY));
                ui.add_space(2.0);
                let msg = "O robô copia o arquivo aberto, inclusive o que ainda não foi salvo, e envia ao OneBox.";
                ui.label(RichText::new(msg).font(font(13.0)).color(TEXT_BODY));
                ui.add_space(14.0);
                add = ui.add_enabled_ui(!self.preview, |ui| t::button_fit(ui, "+ Adicionar planilha", Kind::Primary, FIELD_H, 13.0)).inner.clicked();
            });
        } else {
            scroll_area("backup-files", frames).show(&mut c, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(15, 12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let entries = self.cfg.files.clone();
                    for (i, e) in entries.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(12.0);
                            hairline(ui);
                            ui.add_space(12.0);
                        }
                        let st = v.files.get(&e.id).cloned().unwrap_or_default();
                        if let Some(a) = self.file_row(ui, e, &st, v) {
                            action = Some((e.id, a));
                        }
                    }
                });
            });
        }
        if add {
            self.add_files();
        }
        if let Some((id, a)) = action {
            self.apply(id, a);
        }
    }

    fn file_row(&mut self, ui: &mut Ui, e: &FileEntry, st: &FileStatus, v: &View) -> Option<&'static str> {
        let mut action = None;
        let exists = e.path.exists();
        let stem = e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let busy_here = match &v.phase {
            Phase::Copying(n) => *n == file_name(&e.path),
            Phase::Uploading(n) => n.starts_with(&stem),
            _ => false,
        };

        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let mut c = t::child_ui(ui, row, Layout::right_to_left(Align::Center));
        c.spacing_mut().item_spacing.x = 8.0;
        let more = t::icon_button(&mut c, Icon::More, FIELD_H, "Mais ações");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(230.0);
            let item = |ui: &mut Ui, text: &str, color: Color32| ui.button(RichText::new(text).font(font(13.0)).color(color)).clicked();
            if item(ui, "Fazer backup agora", TEXT_PRIMARY) {
                action = Some("now");
                ui.close();
            }
            if item(ui, "Mostrar no Explorer", TEXT_PRIMARY) {
                action = Some("reveal");
                ui.close();
            }
            if item(ui, "Definir destino próprio", TEXT_PRIMARY) {
                self.editing_url = Some((e.id, e.url.clone().unwrap_or_default()));
                ui.close();
            }
            if item(ui, if e.enabled { "Pausar esta planilha" } else { "Retomar esta planilha" }, TEXT_PRIMARY) {
                action = Some("toggle");
                ui.close();
            }
            ui.separator();
            if item(ui, "Remover do backup", ERROR) {
                self.confirm_remove = Some(e.id);
                ui.close();
            }
        });
        let mut iv = e.interval_min;
        let shown = RichText::new(format!("A cada {}", interval_label(iv))).font(font(13.0));
        t::select(&mut c, ("backup-iv", e.id), 128.0, shown, |ui| {
            for &m in INTERVALS {
                ui.selectable_value(&mut iv, m, interval_label(m));
            }
        });
        if iv != e.interval_min {
            if let Some(f) = self.cfg.files.iter_mut().find(|f| f.id == e.id) {
                f.interval_min = iv;
            }
            action = Some("commit");
        }
        // Name and folder in the room left.
        let text_rect = Rect::from_min_max(row.min, pos2(c.min_rect().left() - 12.0, row.bottom()));
        let mut tc = t::child_ui(ui, text_rect, Layout::top_down(Align::Min));
        tc.spacing_mut().item_spacing.y = 2.0;
        let name_color = if e.enabled { TEXT_PRIMARY } else { TEXT_MUTED };
        tc.add(Label::new(RichText::new(file_name(&e.path)).font(semibold(13.5)).color(name_color)).truncate().selectable(true))
            .on_hover_text(e.path.display().to_string());
        let folder = e.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let folder = t::elide_start(tc.painter(), &folder, &font(12.0), text_rect.width());
        tc.label(RichText::new(folder).font(font(12.0)).color(TEXT_HINT));

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            if !exists {
                meta(ui, Icon::Error, ERROR, "Arquivo não encontrado no disco", ERROR);
                return;
            }
            if let Some(err) = &st.last_error {
                meta(ui, Icon::Warn, ERROR, err, ERROR);
                return;
            }
            if busy_here {
                meta(ui, Icon::Sync, ACCENT, "Em andamento", t::ACCENT_TEXT);
            } else if let Some(at) = st.last_ok {
                meta(ui, Icon::Check, SUCCESS, &format!("Enviada {}", sys::when(at)), TEXT_BODY);
            } else {
                meta(ui, Icon::Clock, TEXT_MUTED, "Ainda sem envios", TEXT_MUTED);
            }
            if !e.enabled {
                meta(ui, Icon::Pause, TEXT_MUTED, "Pausada", TEXT_MUTED);
            } else if !v.paused
                && !v.blocked
                && !busy_here
                && let Some(due) = st.next_due
            {
                meta(ui, Icon::Clock, TEXT_MUTED, &format!("Próxima em {}", countdown(due.saturating_duration_since(Instant::now()))), TEXT_BODY);
            }
            if let Some(n) = &st.note {
                meta(ui, Icon::Info, TEXT_MUTED, n, TEXT_MUTED);
            }
            if st.pending > 0 {
                let n = st.pending;
                let tx = if n == 1 { "1 cópia na fila".to_string() } else { format!("{n} cópias na fila") };
                meta(ui, Icon::Upload, WARNING, &tx, WARNING);
            }
            if let Some(u) = e.url.as_deref().filter(|u| !u.trim().is_empty()) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    t::icon(ui, Icon::Link, 11.5, TEXT_MUTED);
                    ui.label(RichText::new("Destino próprio").font(font(12.5)).color(TEXT_MUTED)).on_hover_text(u);
                });
            }
        });
        if exists && e.enabled {
            ui.add_space(8.0);
            let color = if st.last_error.is_some() { ERROR } else { ACCENT };
            bar(ui, if v.paused || v.blocked { 0.0 } else { elapsed_frac(st.next_due, e.interval_min) }, 4.0, color);
        }

        // Inline editors.
        let mut editing = self.editing_url.take();
        if let Some((id, draft)) = &mut editing
            && *id == e.id
        {
            ui.add_space(12.0);
            t::field_label(ui, "Pasta do OneBox só para esta planilha", Some(("vazio usa a pasta padrão (Ajustes)", TEXT_HINT)));
            ui.add_space(5.0);
            let w = ui.available_width();
            let r = t::text_field(ui, draft, "https://onebox.huawei.com/…", w);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(8.0);
            let (save, cancel) = ui
                .horizontal(|ui| {
                    let save = t::button_fit(ui, "Salvar destino", Kind::Primary, 30.0, 12.5).clicked();
                    let cancel = t::button_fit(ui, "Cancelar", Kind::Default, 30.0, 12.5).clicked();
                    (save, cancel)
                })
                .inner;
            if save || enter {
                let val = draft.trim().to_string();
                if let Some(f) = self.cfg.files.iter_mut().find(|f| f.id == e.id) {
                    f.url = if val.is_empty() { None } else { Some(val) };
                }
                editing = None;
                action = Some("commit");
            } else if cancel {
                editing = None;
            }
        }
        if editing.is_some() {
            self.editing_url = editing;
        }
        if self.confirm_remove == Some(e.id) {
            ui.add_space(12.0);
            ui.add(Label::new(RichText::new("Tirar esta planilha do backup? O arquivo não é apagado.").font(font(13.0)).color(TEXT_PRIMARY)).wrap());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if t::button_fit(ui, "Remover", Kind::Danger, 30.0, 12.5).clicked() {
                    action = Some("remove");
                }
                if t::button_fit(ui, "Manter", Kind::Default, 30.0, 12.5).clicked() {
                    self.confirm_remove = None;
                }
            });
        }
        action
    }

    // ---------------- the backup's card in Ajustes ----------------

    pub fn settings(&mut self, ui: &mut Ui) {
        let v = self.view();
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(t::card_title("Backup no OneBox"));
        ui.label(RichText::new("Cópia das planilhas abertas, enviada ao OneBox (antigo Backup Robot).").font(font(12.0)).color(TEXT_HINT));
        section(ui, "Envio");
        let mut paused = v.paused;
        let preview = self.preview;
        opt_row(ui, "Pausar backups", "Nada é copiado nem enviado até você retomar.", |ui| {
            if t::switch(ui, &mut paused).changed() && !preview {
                let _ = self.tx.send(Cmd::SetPaused(paused));
            }
        });
        let edge = super::uploader::find_browser(BrowserKind::Edge).is_some();
        let chrome = super::uploader::find_browser(BrowserKind::Chrome).is_some();
        let mut browser = self.cfg.browser;
        opt_row(ui, "Navegador do backup", "Perfil separado, só do backup (a sessão do OneBox fica nele). Trocar pede login de novo.", |ui| {
            t::segmented(ui, &mut browser, &[Segment::new(BrowserKind::Edge, "Edge").enabled(edge), Segment::new(BrowserKind::Chrome, "Chrome").enabled(chrome)]);
        });
        if browser != self.cfg.browser {
            self.cfg.browser = browser;
            self.commit();
        }
        let (mut visible, mut skip) = (self.cfg.visible_browser, self.cfg.skip_unchanged);
        opt_row(ui, "Mostrar o navegador", "Desligado, o envio roda sem janela.", |ui| {
            t::switch(ui, &mut visible);
        });
        opt_row(ui, "Ignorar se nada mudou", "Não envia uma cópia igual à anterior.", |ui| {
            t::switch(ui, &mut skip);
        });
        if (visible, skip) != (self.cfg.visible_browser, self.cfg.skip_unchanged) {
            self.cfg.visible_browser = visible;
            self.cfg.skip_unchanged = skip;
            self.commit();
        }

        section(ui, "Sessão do OneBox");
        let in_login = v.phase == Phase::Login;
        let session = if v.needs_login {
            "Expirada"
        } else if in_login {
            "Aguardando login no OneBox…"
        } else {
            "Sessão salva no perfil do backup"
        };
        let mut login = false;
        opt_row(ui, session, "Entre uma vez; a sessão fica salva no perfil do backup. Sem ela, as cópias esperam na fila.", |ui| {
            if in_login {
                if t::button_fit(ui, "Cancelar login", Kind::Default, 30.0, 12.5).clicked() {
                    engine::LOGIN_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            } else {
                let kind = if v.needs_login { Kind::Primary } else { Kind::Default };
                login = ui.add_enabled_ui(v.phase == Phase::Idle && !v.blocked && !preview, |ui| t::button_fit(ui, "Entrar no OneBox", kind, 30.0, 12.5)).inner.clicked();
            }
        });
        if login {
            self.send(Cmd::Login);
        }

        section(ui, "Destino");
        ui.add_space(2.0);
        t::field_label(ui, "Pasta do OneBox", None);
        ui.add_space(5.0);
        if url_field(ui, &mut self.url_draft, DEFAULT_URL) && self.url_draft.trim() != self.cfg.default_url {
            let u = self.url_draft.trim().to_string();
            self.cfg.default_url = if u.is_empty() { DEFAULT_URL.into() } else { u };
            self.url_draft = self.cfg.default_url.clone();
            self.commit();
        }
        ui.add_space(6.0);
        let note = "Cole o endereço da pasta. Uma planilha pode ter destino próprio pelo menu de três pontos dela, na aba Backup.";
        ui.add(Label::new(RichText::new(note).font(font(12.0)).color(TEXT_HINT)).wrap());
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(16.0, 6.0);
            if t::link(ui, Icon::FolderOpen, "Cópias na fila").clicked() {
                sys::open_in_explorer(&staging_dir());
            }
            if t::link(ui, Icon::FolderOpen, "Diagnósticos do upload").clicked() {
                let d = data_dir().join("diagnostico");
                let _ = std::fs::create_dir_all(&d);
                sys::open_in_explorer(&d);
            }
        });
        ui.add_space(6.0);
    }
}

pub fn level_look(l: engine::Level) -> (Icon, Color32) {
    match l {
        engine::Level::Ok => (Icon::Check, SUCCESS),
        engine::Level::Info => (Icon::Info, TEXT_MUTED),
        engine::Level::Warn => (Icon::Warn, WARNING),
        engine::Level::Err => (Icon::Error, ERROR),
    }
}

/// Shown while the separate Backup Robot app is still open.
fn blocked_banner(ui: &mut Ui, rect: Rect) {
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(t::RADIUS_CARD), mix(t::BG_APP, WARNING, 0.10), Stroke::new(1.0, mix(t::BG_APP, WARNING, 0.45)), StrokeKind::Inside);
    t::paint_icon(p, Icon::Warn, pos2(rect.left() + 21.0, rect.top() + 17.0), 14.0, WARNING);
    p.text(pos2(rect.left() + 38.0, rect.top() + 9.0), Align2::LEFT_TOP, "O Backup Robot separado ainda está aberto.", semibold(13.0), TEXT_PRIMARY);
    let msg = "Feche-o pela bandeja (clique direito no ícone dele → Sair): o backup passa a rodar aqui sozinho, sem fazer nada duplicado.";
    let msg = t::elide(p, msg, &font(12.5), rect.width() - 52.0);
    p.text(pos2(rect.left() + 38.0, rect.top() + 28.0), Align2::LEFT_TOP, msg, font(12.5), TEXT_BODY);
}
