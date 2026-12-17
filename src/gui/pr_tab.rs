//! Aba "Emissão de PR" (modelo G): opções na coluna da esquerda e, no centro,
//! o quadro do fluxo com os indicadores, os blocos supplier → DUs (caixa
//! "Importar DUs" + tabela com lixeira) e a linha de ações.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder, pos2,
    vec2,
};

use super::theme::{
    self, ACCENT_TEXT, BG_CARD_SUB, BORDER_CARD, BORDER_ROW, ERROR, FIELD_H, Icon, KPI_H, Kind, STEPPER_H, SUCCESS, StepState, TEXT_HINT,
    TEXT_BODY, TEXT_INPUT, TEXT_MUTED, TEXT_PRIMARY, WARNING, font, medium, mono, semibold,
};
use crate::e2e::ExportOptions;
use crate::pr::dus::{self, Plan, SupplierInput, Validation};
use crate::pr::{PrOptions, PrResult, Project, STEPS, Source, history};
use crate::state::{PrBlockState, PrState};

/// Altura do quadro do fluxo, da linha de ações e o espaço entre as partes.
pub const FLOW_H: f32 = 120.0;
pub const ACTIONS_H: f32 = 40.0;
pub const GAP: f32 = 16.0;
/// Largura da área dos indicadores à direita do fluxo.
pub const KPI_W: f32 = 170.0;
const ROW_H: f32 = 30.0;

pub struct PrBlock {
    id: u64,
    supplier: String,
    /// Texto da caixa "Importar DUs", ainda não importado.
    import_buffer: String,
    /// DUs importadas (14 dígitos, sem repetir), na ordem.
    dus: Vec<String>,
}

/// Resultado do botão "Importar".
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    /// Já estavam na lista (ou repetidas no texto colado).
    pub repeated: usize,
    /// Trechos que não são DU de 14 dígitos.
    pub rejected: Vec<String>,
}

impl PrBlock {
    fn new(id: u64, supplier: String, du_text: &str) -> Self {
        // Texto salvo (ou de versões antigas, com a caixa livre): as DUs vão
        // para a tabela e o que não é DU volta para a caixa, à vista.
        let c = dus::check_block(du_text);
        Self { id, supplier, import_buffer: c.ignored.join("\n"), dus: c.dus }
    }

    /// Passa as DUs da caixa para a tabela e esvazia a caixa.
    fn import(&mut self) -> Imported {
        let c = dus::check_block(&self.import_buffer);
        let mut r = Imported { repeated: c.repeated, rejected: c.ignored, ..Default::default() };
        for du in c.dus {
            if self.dus.contains(&du) {
                r.repeated += 1;
            } else {
                self.dus.push(du);
                r.added += 1;
            }
        }
        self.import_buffer.clear();
        r
    }

    /// DUs válidas coladas na caixa e ainda não importadas.
    fn pending(&self) -> usize {
        if self.import_buffer.trim().is_empty() {
            return 0;
        }
        dus::check_block(&self.import_buffer).dus.iter().filter(|d| !self.dus.contains(d)).count()
    }
}

/// O que a tela principal pediu neste quadro.
#[derive(Default)]
pub struct MainAction {
    pub run: bool,
    pub show_last: bool,
    /// "Limpar" (a tela pede confirmação).
    pub clear: bool,
    /// Linhas para o log (resultado do "Importar").
    pub logs: Vec<String>,
}

/// O que um bloco pediu.
#[derive(Default)]
struct BlockAction {
    remove: bool,
    import: bool,
    remove_du: Option<usize>,
}

pub struct PrTab {
    blocks: Vec<PrBlock>,
    next_id: u64,
    pub output_dir: String,
    pub boq: String,
    pub requester: String,
    pub project: Project,
    pub fb2026: bool,
    pub isdp_template: String,
    pub wsd_url: String,
    /// Vazio = baixar do ISDP.
    pub rollout_file: String,
    /// Vazio = baixar do WSD.
    pub report_file: String,
    /// Resultado da última emissão concluída nesta sessão.
    pub last: Option<PrResult>,
}

impl PrTab {
    pub fn new(state: &PrState, w3_user: &str) -> Self {
        let mut tab = Self {
            blocks: Vec::new(),
            next_id: 0,
            output_dir: state.output_dir.clone(),
            boq: state.boq.clone(),
            requester: if state.requester.trim().is_empty() { w3_user.trim().to_string() } else { state.requester.clone() },
            project: state.project,
            fb2026: state.fb2026,
            isdp_template: state.isdp_template.clone(),
            wsd_url: state.wsd_url.clone(),
            // Campo vazio = baixar: o arquivo antigo de quem baixava não vale mais.
            rollout_file: if state.download_rollout { String::new() } else { state.rollout_file.clone() },
            report_file: if state.download_report { String::new() } else { state.report_file.clone() },
            last: None,
        };
        for b in &state.blocks {
            tab.push_block(b.supplier.clone(), &b.du_text);
        }
        if tab.blocks.is_empty() {
            tab.push_block(String::new(), "");
        }
        tab
    }

    pub fn to_state(&self) -> PrState {
        PrState {
            output_dir: self.output_dir.trim().to_string(),
            boq: self.boq.trim().to_string(),
            requester: self.requester.trim().to_string(),
            project: self.project,
            fb2026: self.fb2026,
            isdp_template: self.isdp_template.trim().to_string(),
            wsd_url: self.wsd_url.trim().to_string(),
            download_rollout: self.download_rollout(),
            download_report: self.download_report(),
            rollout_file: self.rollout_file.trim().to_string(),
            report_file: self.report_file.trim().to_string(),
            blocks: self
                .blocks
                .iter()
                .map(|b| PrBlockState { supplier: b.supplier.trim().to_string(), du_text: b.dus.join("\n") })
                .collect(),
        }
    }

    fn push_block(&mut self, supplier: String, du_text: &str) {
        self.blocks.push(PrBlock::new(self.next_id, supplier, du_text));
        self.next_id += 1;
    }

    /// "Limpar": volta a um bloco vazio.
    pub fn clear_blocks(&mut self) {
        self.blocks.clear();
        self.push_block(String::new(), "");
    }

    fn download_rollout(&self) -> bool {
        self.rollout_file.trim().is_empty()
    }

    fn download_report(&self) -> bool {
        self.report_file.trim().is_empty()
    }

    fn inputs(&self) -> Vec<SupplierInput> {
        self.blocks.iter().map(|b| SupplierInput { supplier: b.supplier.clone(), du_text: b.dus.join("\n") }).collect()
    }

    pub fn validation(&self) -> Validation {
        let mut v = dus::validate(&self.inputs());
        for (i, b) in self.blocks.iter().enumerate() {
            let n = b.pending();
            if n > 0 {
                v.errors.push(format!("Bloco {}: {n} DU(s) colada(s) e não importada(s). Clique em Importar.", i + 1));
                v.plan = None;
            }
        }
        v
    }

    fn boq_path(&self) -> Option<PathBuf> {
        let b = self.boq.trim();
        (!b.is_empty()).then(|| PathBuf::from(b))
    }

    fn needs_browser(&self) -> bool {
        self.download_rollout() || self.download_report()
    }

    /// Opções da execução, ou o motivo para não começar.
    pub fn options(&self, browser: ExportOptions, chrome_ok: bool) -> Result<PrOptions, String> {
        let source = |path: &str| {
            let p = path.trim();
            if p.is_empty() { Source::Download } else { Source::File(PathBuf::from(p)) }
        };
        for (path, what, site) in [(&self.rollout_file, "Base do Rollout", "ISDP"), (&self.report_file, "PR Report", "WSD")] {
            let p = path.trim();
            if !p.is_empty() && !Path::new(p).is_file() {
                return Err(format!("{what} não encontrado:\n{p}\n\nEscolha o arquivo certo, ou deixe o campo vazio para baixar do {site}."));
            }
        }
        if let Some(b) = self.boq_path()
            && !b.is_file()
        {
            return Err(format!(
                "BOQ não encontrado:\n{}\n\nEscolha o arquivo certo, ou deixe o campo vazio para emitir sem validar os BOM Codes.",
                b.display()
            ));
        }
        if self.needs_browser() && !chrome_ok {
            return Err("Chrome não encontrado: confira o caminho na Configuração.".into());
        }
        let opts = PrOptions {
            output_dir: PathBuf::from(self.output_dir.trim()),
            boq: self.boq_path(),
            requester: self.requester.trim().to_string(),
            project: self.project,
            fb2026: self.fb2026,
            isdp_template: self.isdp_template.trim().to_string(),
            wsd_url: self.wsd_url.trim().to_string(),
            rollout: source(&self.rollout_file),
            pr_report: source(&self.report_file),
            browser,
        };
        crate::pr::preflight(&opts).map_err(|e| e.to_string())?;
        Ok(opts)
    }

    // ── Coluna da esquerda ──

    /// Seção "Emissão de PR" do card de configuração.
    pub fn config_ui(&mut self, ui: &mut Ui) {
        theme::section_label(ui, "Emissão de PR");

        let out = self.output_dir.trim();
        let out_hint = if out.is_empty() {
            ("escolha a pasta", ERROR)
        } else if !Path::new(out).is_dir() {
            ("será criada", WARNING)
        } else if history::path_in(Path::new(out)).is_file() {
            ("AAAAMMDD e histórico", TEXT_HINT)
        } else {
            ("AAAAMMDD; histórico novo", TEXT_HINT)
        };
        theme::labeled(ui, "Pasta de saída", Some(out_hint), |ui| {
            path_row(ui, &mut self.output_dir, "Escolher a pasta das PRs", "", |cur| {
                rfd::FileDialog::new().set_title("Pasta de saída das PRs").set_directory(dir_of(cur)).pick_folder()
            });
        });

        let w = ui.available_width();
        theme::labeled(ui, "Projeto", None, |ui| {
            let shown = RichText::new(self.project.name()).font(mono(12.5)).color(TEXT_INPUT);
            theme::select(ui, "pr_project", w, shown, |ui| {
                for p in [Project::Wl, Project::Mw] {
                    ui.selectable_value(&mut self.project, p, p.name());
                }
            });
        });

        // Requester | FB2026, alinhados embaixo.
        let cb_w = 24.0 + ui.painter().layout_no_wrap("FB2026".into(), font(12.5), Color32::WHITE).size().x;
        let field_w = (w - cb_w - 10.0).max(80.0);
        let left = Rect::from_min_size(ui.cursor().min, vec2(field_w, 200.0));
        let row = ui
            .scope_builder(UiBuilder::new().max_rect(left), |ui| {
                theme::labeled(ui, "Requester", None, |ui| theme::text_field(ui, &mut self.requester, "ex.: x00000000", field_w));
            })
            .response
            .rect;
        let cb = Rect::from_min_size(pos2(row.right() + 10.0, row.bottom() - FIELD_H), vec2(cb_w, FIELD_H));
        let mut c = theme::child_ui(ui, cb, Layout::left_to_right(Align::Center));
        theme::checkbox(&mut c, &mut self.fb2026, "FB2026").on_hover_text("Prefixo FB2026 na busca do WSD");

        let missing = |p: &str| !p.trim().is_empty() && !Path::new(p.trim()).is_file();
        let hint = |p: &str, empty: &'static str| if missing(p) { ("não encontrado", ERROR) } else { (empty, TEXT_HINT) };
        let h = hint(&self.boq, "vazio = não validar");
        theme::labeled(ui, "BOQ dos BOM Codes", Some(h), |ui| {
            path_row(ui, &mut self.boq, "Escolher o BOQ (aba Summary)", "", |cur| {
                rfd::FileDialog::new()
                    .set_title("BOQ (aba Summary/Sumary)")
                    .add_filter("Excel", &["xlsm", "xlsx"])
                    .set_directory(dir_of(cur))
                    .pick_file()
            });
        });
        let h = hint(&self.rollout_file, "vazio = baixar do ISDP");
        theme::labeled(ui, "Base do Rollout", Some(h), |ui| {
            path_row(ui, &mut self.rollout_file, "Usar um export do Rollout já baixado", "Selecionar arquivo…", |cur| {
                rfd::FileDialog::new().set_title("Base do Rollout").add_filter("Excel", &["xlsx"]).set_directory(dir_of(cur)).pick_file()
            });
        });
        let h = hint(&self.report_file, "vazio = baixar do WSD");
        theme::labeled(ui, "PR Report", Some(h), |ui| {
            path_row(ui, &mut self.report_file, "Usar um PR Report já baixado", "Selecionar arquivo…", |cur| {
                rfd::FileDialog::new()
                    .set_title("PR Report")
                    .add_filter("Excel", &["xlsm", "xlsx", "zip"])
                    .set_directory(dir_of(cur))
                    .pick_file()
            });
        });

        egui::CollapsingHeader::new(RichText::new("Avançado").font(medium(12.0)).color(TEXT_MUTED)).id_salt("pr_adv").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 9.0;
            let w = ui.available_width();
            theme::labeled(ui, "Template de colunas do ISDP", Some(("vazio = o selecionado", TEXT_HINT)), |ui| {
                theme::text_field(ui, &mut self.isdp_template, "", w)
                    .on_hover_text("O export do Rollout precisa das colunas DU ID e Delivery Key.");
            });
            theme::labeled(ui, "Endereço do WSD", None, |ui| theme::text_field(ui, &mut self.wsd_url, "", w));
            if theme::button_fit(ui, "Restaurar endereço padrão", Kind::Default, 26.0, 12.0).clicked() {
                self.wsd_url = crate::pr::wsd::DEFAULT_URL.to_string();
            }
        });
    }

    // ── Coluna central ──

    pub fn main_ui(&mut self, ui: &mut Ui, idle: bool, flow: [StepState; STEPS as usize], options: &[String]) -> MainAction {
        let mut action = MainAction::default();
        let v = self.validation();
        let full = ui.max_rect();
        let flow_rect = Rect::from_min_size(full.min, vec2(full.width(), FLOW_H));
        let actions = Rect::from_min_max(pos2(full.left(), full.bottom() - ACTIONS_H), full.max);
        let card = Rect::from_min_max(pos2(full.left(), flow_rect.bottom() + GAP), pos2(full.right(), actions.top() - GAP));
        self.flow_card(ui, flow_rect, flow, &v);
        self.suppliers_card(ui, card, idle, options, &v, &mut action);
        self.actions_row(ui, actions, idle, &mut action);
        action
    }

    /// Fluxo das 6 etapas (com a origem de cada arquivo) e, à direita, os indicadores.
    fn flow_card(&self, ui: &mut Ui, rect: Rect, flow: [StepState; STEPS as usize], v: &Validation) {
        let p = ui.painter().clone();
        theme::paint_card(&p, rect);
        let div = rect.right() - KPI_W;
        p.vline(div - 0.5, (rect.top() + 1.0)..=(rect.bottom() - 1.0), egui::Stroke::new(1.0, BORDER_CARD));
        p.text(pos2(rect.left() + 20.0, rect.top() + 16.0), Align2::LEFT_TOP, "Fluxo da emissão", semibold(13.0), TEXT_PRIMARY);

        let names = ["Rollout", "OCs", "PR Report", "BOM Codes", "Template", "Histórico"];
        let subs = [
            if self.download_rollout() { "ISDP" } else { "arquivo" },
            "Delivery Key",
            if self.download_report() { "WSD" } else { "arquivo" },
            if self.boq.trim().is_empty() { "sem BOQ" } else { "BOQ" },
            "WSD.xlsx",
            "+ Resumo.txt",
        ];
        let steps: Vec<(&str, &str, StepState)> = (0..names.len()).map(|i| (names[i], subs[i], flow[i])).collect();
        let area = Rect::from_min_size(pos2(rect.left() + 20.0, rect.top() + 44.0), vec2(div - rect.left() - 40.0, STEPPER_H));
        theme::paint_stepper(&p, area, &steps);
        let tip: Vec<String> = (0..names.len()).map(|i| format!("{}. {} — {}", i + 1, names[i], subs[i])).collect();
        ui.interact(area, theme::id("pr_flow"), Sense::hover()).on_hover_text(tip.join("\n"));

        // Indicadores: suppliers escolhidos e DUs (verde quando prontas).
        let chosen = dus::unique(self.blocks.iter().map(|b| &b.supplier)).len();
        let all = dus::unique(self.blocks.iter().flat_map(|b| b.dus.iter())).len();
        let blocks = self.blocks.len();
        let sup_caption = format!("{} · {blocks} bloco(s)", if chosen == 1 { "Supplier" } else { "Suppliers" });
        let (du_color, du_caption) = if all == 0 {
            (TEXT_PRIMARY, "DUs · importe abaixo".to_string())
        } else if !v.errors.is_empty() {
            (TEXT_PRIMARY, format!("DUs · {} erro(s)", v.errors.len()))
        } else {
            (SUCCESS, "DUs prontas".to_string())
        };
        let x = div + 20.0;
        let max_w = KPI_W - 40.0;
        let top = rect.center().y - (2.0 * KPI_H + 14.0) / 2.0;
        theme::paint_kpi(&p, x, top, max_w, &chosen.to_string(), &sup_caption, TEXT_PRIMARY);
        theme::paint_kpi(&p, x, top + KPI_H + 14.0, max_w, &all.to_string(), &du_caption, du_color);
    }

    fn suppliers_card(&mut self, ui: &mut Ui, rect: Rect, idle: bool, options: &[String], v: &Validation, action: &mut MainAction) {
        let p = ui.painter().clone();
        theme::paint_card(&p, rect);
        // Cabeçalho: título + dica.
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 46.0));
        let t = p.text(pos2(header.left() + 16.0, header.center().y), Align2::LEFT_CENTER, "Suppliers e DUs", semibold(13.0), TEXT_PRIMARY);
        let hint_w = header.right() - 16.0 - (t.right() + 10.0);
        let hint = theme::elide(&p, "DUs de 14 dígitos, uma por linha ou separadas por espaço", &font(12.0), hint_w);
        p.text(pos2(t.right() + 10.0, header.center().y), Align2::LEFT_CENTER, hint, font(12.0), TEXT_HINT);
        theme::hline(&p, rect.left(), rect.right(), header.bottom(), BORDER_CARD);

        // Rodapé: problemas entre blocos (os de cada bloco aparecem nele).
        let msgs: Vec<(Color32, String)> = v
            .errors
            .iter()
            .filter(|m| !m.starts_with("Bloco "))
            .map(|m| (ERROR, m.clone()))
            .chain(v.warnings.iter().filter(|m| m.contains("já apareceu")).map(|m| (WARNING, m.clone())))
            .take(4)
            .collect();
        let wrap = rect.width() - 32.0;
        let galleys: Vec<_> = msgs.iter().map(|(c, m)| p.layout(m.clone(), font(12.0), *c, wrap)).collect();
        let footer_h = if galleys.is_empty() { 0.0 } else { 20.0 + galleys.iter().map(|g| g.size().y + 4.0).sum::<f32>() - 4.0 };
        let mut y = rect.bottom() - footer_h + 10.0;
        if footer_h > 0.0 {
            theme::hline(&p, rect.left(), rect.right(), rect.bottom() - footer_h + 1.0, BORDER_CARD);
        }
        for g in galleys {
            let h = g.size().y;
            p.galley(pos2(rect.left() + 16.0, y), g, Color32::WHITE);
            y += h + 4.0;
        }

        // Blocos, com rolagem.
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom()), pos2(rect.right() - 1.0, rect.bottom() - footer_h.max(1.0)));
        let mut body_ui = theme::child_ui(ui, body, Layout::top_down(Align::Min));
        let mut acts: Vec<BlockAction> = Vec::new();
        ScrollArea::vertical().id_salt("pr_scroll").auto_shrink(false).show(&mut body_ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let can_remove = self.blocks.len() > 1;
            for (i, b) in self.blocks.iter_mut().enumerate() {
                acts.push(ui.add_enabled_ui(idle, |ui| block_ui(ui, i + 1, b, options, can_remove)).inner);
            }
        });
        let mut remove = None;
        for (i, a) in acts.into_iter().enumerate() {
            if a.import {
                let b = &mut self.blocks[i];
                let r = b.import();
                action.logs.push(import_log(i + 1, &b.supplier, &r));
            }
            if let Some(k) = a.remove_du {
                self.blocks[i].dus.remove(k);
            }
            if a.remove {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            self.blocks.remove(i);
        }
    }

    fn actions_row(&mut self, ui: &mut Ui, rect: Rect, idle: bool, action: &mut MainAction) {
        let mut c = theme::child_ui(ui, rect, Layout::left_to_right(Align::Center));
        c.spacing_mut().item_spacing.x = 10.0;
        let add = c.add_enabled_ui(idle, |ui| theme::button_fit(ui, "+ Adicionar Supplier", Kind::Default, ACTIONS_H, 13.0).clicked()).inner;
        action.clear = c.add_enabled_ui(idle, |ui| theme::button_fit(ui, "Limpar", Kind::Default, ACTIONS_H, 13.0).clicked()).inner;
        if self.last.is_some() {
            let label = if rect.width() >= 600.0 { "Última emissão" } else { "Última PR" };
            action.show_last = theme::button_fit(&mut c, label, Kind::Default, ACTIONS_H, 13.0)
                .on_hover_text("Pasta, Template e PR Report da última emissão")
                .clicked();
        }
        c.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let w = ui.available_width().clamp(130.0, 200.0);
            action.run = theme::run_button(ui, idle, "Emitir PR", vec2(w, ACTIONS_H));
        });
        if add {
            self.push_block(String::new(), "");
        }
    }
}

/// Largura da coluna dos nomes no diálogo de confirmação.
const KEY_W: f32 = 132.0;

/// Corpo do diálogo "Confirmar emissão de PR": dados da emissão, origem de cada
/// arquivo, DUs por supplier e avisos, em seções.
pub fn confirm_ui(ui: &mut Ui, plan: &Plan, opts: &PrOptions, warnings: &[String], run_folder: &Path) {
    ui.spacing_mut().interact_size.y = 22.0;
    ui.spacing_mut().item_spacing.y = 10.0;

    section(ui, "Emissão", None, |ui| {
        kv(ui, "Projeto", |ui| value(ui, opts.project.name(), font(13.0), TEXT_PRIMARY, false));
        kv(ui, "Requester", |ui| value(ui, &opts.requester, mono(12.5), TEXT_PRIMARY, false));
        kv(ui, "FB2026", |ui| {
            if opts.fb2026 {
                ui.horizontal(|ui| {
                    theme::tag(ui, "Sim", ACCENT_TEXT);
                    value(ui, "prefixo na busca do WSD", font(12.0), TEXT_HINT, false);
                });
            } else {
                value(ui, "Não", font(13.0), TEXT_PRIMARY, false);
            }
        });
        kv(ui, "Pasta da execução", |ui| value(ui, &run_folder.display().to_string(), mono(12.5), TEXT_PRIMARY, true));
    });

    section(ui, "Origem dos arquivos", None, |ui| {
        let source = |ui: &mut Ui, src: &Source, site: &str| match src {
            Source::Download => {
                theme::tag(ui, &format!("Baixar do {site}"), ACCENT_TEXT);
            }
            Source::File(p) => {
                ui.horizontal(|ui| {
                    theme::tag(ui, "Arquivo", TEXT_MUTED);
                    value(ui, &p.display().to_string(), mono(12.5), TEXT_PRIMARY, true);
                });
            }
        };
        kv(ui, "Base do Rollout", |ui| source(ui, &opts.rollout, "ISDP"));
        kv(ui, "PR Report", |ui| source(ui, &opts.pr_report, "WSD"));
        kv(ui, "BOM Codes", |ui| match &opts.boq {
            Some(b) => {
                ui.horizontal(|ui| {
                    theme::tag(ui, "BOQ", SUCCESS);
                    value(ui, &b.display().to_string(), mono(12.5), TEXT_PRIMARY, true);
                });
                note(ui, "OLD→NEW e macro ProcessarWSD: OC com código fora do BOQ sai do PR Report e do Template.");
            }
            None => {
                theme::tag(ui, "Sem validação", WARNING);
                note(ui, "Só as colunas A e J da macro; nenhuma OC é excluída.");
            }
        });
    });

    let total = plan.dus.len();
    let total_pill = format!("{total} DU{}", if total == 1 { "" } else { "s" });
    section(ui, "Suppliers e DUs", Some(&total_pill), |ui| {
        let du_w = ui.painter().layout_no_wrap("00000000000000".into(), mono(12.5), Color32::WHITE).size().x;
        for (i, (sup, dus)) in plan.suppliers.iter().enumerate() {
            if i > 0 {
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(line, CornerRadius::ZERO, BORDER_CARD);
            }
            let k = dus.len();
            header_row(ui, sup, semibold(13.0), TEXT_PRIMARY, &format!("{k} DU{}", if k == 1 { "" } else { "s" }));
            let gap = 22.0;
            let cols = (((ui.available_width() + gap) / (du_w + gap)).floor() as usize).clamp(1, 6);
            egui::Grid::new(("pr_confirm_dus", i)).num_columns(cols).spacing([gap, 4.0]).show(ui, |ui| {
                for (j, du) in dus.iter().enumerate() {
                    ui.label(RichText::new(du).font(mono(12.5)).color(TEXT_INPUT));
                    if (j + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
        }
    });

    if !warnings.is_empty() {
        Frame::new()
            .fill(WARNING.gamma_multiply(0.08))
            .stroke(egui::Stroke::new(1.0, WARNING.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new(format!("Avisos ({})", warnings.len())).font(semibold(12.5)).color(WARNING));
                for w in warnings {
                    ui.add(egui::Label::new(RichText::new(format!("• {w}")).font(font(12.5)).color(TEXT_BODY)).wrap());
                }
            });
    }
}

/// Seção do diálogo: fundo de faixa, rótulo em maiúsculas e, à direita, uma pílula opcional.
fn section(ui: &mut Ui, title: &str, pill: Option<&str>, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(BG_CARD_SUB)
        .stroke(egui::Stroke::new(1.0, BORDER_CARD))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            match pill {
                Some(p) => {
                    // Rótulo da seção (como `section_label`) e a pílula do total à direita.
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    let mut c = theme::child_ui(ui, row, Layout::right_to_left(Align::Center));
                    theme::pill(&mut c, p, true);
                    let g = ui.painter().layout_job(theme::spaced(&title.to_uppercase(), semibold(11.0), TEXT_MUTED, 0.66));
                    ui.painter().galley(pos2(row.left(), row.center().y - g.size().y / 2.0), g, TEXT_MUTED);
                }
                None => theme::section_label(ui, title),
            }
            add(ui);
        });
}

/// Linha com texto à esquerda (cortado com "…" se preciso) e pílula verde à direita.
fn header_row(ui: &mut Ui, text: &str, font_id: egui::FontId, color: Color32, pill: &str) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let mut c = theme::child_ui(ui, row, Layout::right_to_left(Align::Center));
    let pr = theme::pill(&mut c, pill, true).rect;
    let p = ui.painter();
    let shown = theme::elide(p, text, &font_id, pr.left() - 10.0 - row.left());
    let r = p.text(row.left_center(), Align2::LEFT_CENTER, &shown, font_id, color);
    if shown != text {
        ui.interact(r, theme::id(("pr_confirm_name", text)), Sense::hover()).on_hover_text(text);
    }
}

/// Nome à esquerda (coluna fixa) e o valor à direita.
fn kv(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (r, _) = ui.allocate_exact_size(vec2(KEY_W, 22.0), Sense::hover());
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, key, medium(12.0), theme::TEXT_LABEL);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
            add(ui);
        });
    });
}

/// Valor numa linha de 22 px, cortado se não couber (caminhos pelo começo); o texto inteiro vai na dica.
fn value(ui: &mut Ui, text: &str, font_id: egui::FontId, color: Color32, path: bool) {
    let w = ui.available_width().max(40.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    let p = ui.painter();
    let shown = if path { theme::elide_start(p, text, &font_id, w) } else { theme::elide(p, text, &font_id, w) };
    p.text(r.left_center(), Align2::LEFT_CENTER, &shown, font_id, color);
    if shown != text {
        resp.on_hover_text(text);
    }
}

/// Explicação curta abaixo de um valor.
fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(font(12.0)).color(TEXT_HINT)).wrap());
}

/// Linha do log para o resultado do "Importar".
fn import_log(n: usize, supplier: &str, r: &Imported) -> String {
    let who = if supplier.trim().is_empty() { format!("Bloco {n}") } else { format!("Bloco {n} ({})", supplier.trim()) };
    let mut s = format!("{who}: {} DU(s) importada(s)", r.added);
    if r.repeated > 0 {
        s.push_str(&format!(", {} repetida(s) ignorada(s)", r.repeated));
    }
    if !r.rejected.is_empty() {
        let shown: Vec<&str> = r.rejected.iter().take(5).map(String::as_str).collect();
        let more = r.rejected.len().saturating_sub(shown.len());
        let tail = if more > 0 { format!(" … (+{more})") } else { String::new() };
        s.push_str(&format!(", {} rejeitada(s) (não é DU de 14 dígitos): {}{tail}", r.rejected.len(), shown.join(", ")));
    }
    if r.rejected.is_empty() && r.added > 0 { format!("✓ {s}") } else if r.added == 0 && r.repeated == 0 { format!("⚠️ {s}") } else { s }
}

/// Um bloco: faixa do supplier, caixa "Importar DUs" e tabela de DUs.
fn block_ui(ui: &mut Ui, n: usize, b: &mut PrBlock, options: &[String], can_remove: bool) -> BlockAction {
    let mut act = BlockAction::default();
    let w = ui.available_width();
    let inner_w = w - 32.0;

    // Faixa do supplier.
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
                        act.remove = theme::icon_button(ui, Icon::Close, FIELD_H, "Remover este bloco").clicked();
                    }
                    let k = b.dus.len();
                    theme::pill(ui, &format!("{k} DU{}", if k == 1 { "" } else { "s" }), k > 0);
                    let shown = if b.supplier.is_empty() {
                        RichText::new("Selecione o supplier…").color(TEXT_HINT)
                    } else {
                        RichText::new(b.supplier.clone()).color(TEXT_INPUT)
                    };
                    let sw = ui.available_width();
                    theme::select(ui, ("pr_supplier", b.id), sw, shown, |ui| {
                        for o in options {
                            ui.selectable_value(&mut b.supplier, o.clone(), o.as_str());
                        }
                    });
                });
            });
        })
        .response
        .rect;
    if n > 1 {
        theme::hline(ui.painter(), band.left(), band.right(), band.top() + 1.0, BORDER_CARD);
    }
    theme::hline(ui.painter(), band.left(), band.right(), band.bottom(), BORDER_CARD);

    // Importar DUs.
    let imp = Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.spacing_mut().item_spacing.y = 5.0;
            theme::field_label(ui, "Importar DUs", Some(("Ctrl+Enter", TEXT_HINT)));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let bw = 92.0;
                let tw = ui.available_width() - bw - 8.0;
                let hint = "Cole as DUs aqui, uma por linha ou separadas por espaço";
                let r = theme::text_area(ui, theme::id(("pr_import", b.id)), &mut b.import_buffer, hint, tw, 52.0);
                let ctrl_enter = r.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
                let click = theme::button(ui, "Importar", Kind::Outline, vec2(bw, 52.0), 13.0).clicked();
                act.import = click || ctrl_enter;
            });
            let mut msgs: Vec<(Color32, String)> = Vec::new();
            if b.supplier.trim().is_empty() && !b.dus.is_empty() {
                msgs.push((ERROR, "Escolha o supplier deste bloco.".into()));
            }
            let pending = b.pending();
            if pending > 0 {
                msgs.push((WARNING, format!("{pending} DU(s) na caixa ainda não importada(s): clique em Importar.")));
            }
            for (color, m) in msgs {
                ui.label(RichText::new(m).font(font(12.0)).color(color));
            }
        })
        .response
        .rect;
    theme::hline(ui.painter(), imp.left(), imp.right(), imp.bottom(), BORDER_CARD);

    // Tabela: # (60) · DU · Remover (90, à direita).
    let p = ui.painter().clone();
    let (hdr, _) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::hover());
    let head = |text: &str| p.layout_job(theme::spaced(text, semibold(11.0), TEXT_MUTED, 0.55));
    let cy = hdr.center().y;
    for (text, x, right) in [("#", hdr.left() + 14.0, false), ("DU", hdr.left() + 74.0, false), ("REMOVER", hdr.right() - 14.0, true)] {
        let g = head(text);
        let x = if right { x - g.size().x } else { x };
        p.galley(pos2(x, cy - g.size().y / 2.0), g, TEXT_MUTED);
    }
    theme::hline(&p, hdr.left(), hdr.right(), hdr.bottom(), BORDER_ROW);
    if b.dus.is_empty() {
        let (row, _) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::hover());
        p.text(pos2(row.left() + 74.0, row.center().y), Align2::LEFT_CENTER, "Nenhuma DU importada.", font(12.5), TEXT_HINT);
        theme::hline(&p, row.left(), row.right(), row.bottom(), BORDER_ROW);
    }
    for (i, du) in b.dus.iter().enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::hover());
        let bt = Rect::from_center_size(pos2(row.right() - 14.0 - 12.0, row.center().y), vec2(24.0, 24.0));
        let mut c = theme::child_ui(ui, bt, Layout::left_to_right(Align::Center));
        if theme::icon_button(&mut c, Icon::Trash, 24.0, "Remover DU").clicked() {
            act.remove_du = Some(i);
        }
        if ui.is_rect_visible(row) {
            p.text(pos2(row.left() + 14.0, row.center().y), Align2::LEFT_CENTER, format!("{:02}", i + 1), mono(12.5), TEXT_HINT);
            p.text(pos2(row.left() + 74.0, row.center().y), Align2::LEFT_CENTER, du, mono(12.5), TEXT_INPUT);
            theme::hline(&p, row.left(), row.right(), row.bottom(), BORDER_ROW);
        }
    }
    act
}

/// Campo de caminho com botão de pasta (`theme::path_field`).
fn path_row(ui: &mut Ui, value: &mut String, tip: &str, hint: &str, pick: impl FnOnce(&str) -> Option<PathBuf>) {
    let (_, clicked) = theme::path_field(ui, value, tip, hint);
    if clicked && let Some(p) = pick(value.trim()) {
        *value = p.display().to_string();
    }
}

/// Pasta inicial do seletor: a do caminho atual, se existir.
fn dir_of(current: &str) -> PathBuf {
    let p = PathBuf::from(current);
    if p.is_dir() {
        return p;
    }
    p.parent().filter(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_default()
}

/// Lista do combo: suppliers da PR e os da planilha de contatos, sem repetir.
pub fn supplier_options(contacts: &[String]) -> Vec<String> {
    let mut out: Vec<String> = crate::pr::SUPPLIERS.iter().map(|s| s.to_string()).collect();
    for c in contacts {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(c.trim())) {
            out.push(c.trim().to_string());
        }
    }
    out
}

/// Abre uma pasta ou um arquivo no Windows (Explorer / programa padrão).
pub fn open_path(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer").arg(path).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, RawInput};

    fn tab() -> PrTab {
        let state = PrState {
            output_dir: r"C:\Users\alguem\Documents\PRs com um nome de pasta bem comprido\saida".into(),
            boq: r"C:\Users\alguem\Documents\TIM\Item BOQ\MACRO_BOQ_Brazil 2026-2029 MBB FBB frame biddingV1 with new bom codeV1.xlsm".into(),
            download_report: false,
            report_file: r"C:\Users\alguem\Downloads\Target PR Report_1234567890.xlsm".into(),
            blocks: vec![
                PrBlockState { supplier: crate::pr::SUPPLIERS[2].into(), du_text: "20260101000011\n20260101000012 20260101000011 123".into() },
                PrBlockState { supplier: crate::pr::SUPPLIERS[6].into(), du_text: "20260101000012".into() },
            ],
            ..PrState::default()
        };
        PrTab::new(&state, "x00000000")
    }

    fn input(w: f32, h: f32) -> RawInput {
        RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))), ..Default::default() }
    }

    /// Roda alguns quadros (o layout do egui assenta no 2º) e tessela o último:
    /// pega o debug_assert do epaint (borda em malha com textura).
    fn frames(ctx: &Context, w: f32, h: f32, mut f: impl FnMut(&mut Ui)) {
        for _ in 0..3 {
            let mut out = ctx.run_ui(input(w, h), &mut f);
            out.textures_delta.clear(); // sem renderizador para aplicar
            let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        }
    }

    /// Contexto com as fontes e o estilo da janela de verdade, em 125%.
    fn real_ctx() -> Context {
        let ctx = Context::default();
        theme::setup_fonts(&ctx);
        theme::setup_style(&ctx);
        ctx.set_pixels_per_point(1.25);
        ctx
    }

    #[test]
    fn opcoes_cabem_na_coluna_da_esquerda() {
        let ctx = real_ctx();
        let mut tab = tab();
        // Coluna mais estreita (300) − bordas, margens e barra de rolagem.
        let (mut used, mut avail) = (0.0, 0.0);
        frames(&ctx, 258.0, 3000.0, |ui| {
            avail = ui.available_width();
            used = ui.scope(|ui| tab.config_ui(ui)).response.rect.width();
        });
        assert!(used <= avail + 0.5, "opções com {used} px numa coluna de {avail} px");
    }

    #[test]
    fn area_principal_desenha_e_valida() {
        let ctx = real_ctx();
        let mut tab = tab();
        let flow = [StepState::Done, StepState::Done, StepState::Active, StepState::Pending, StepState::Pending, StepState::Failed];
        let mut action = MainAction::default();
        frames(&ctx, 660.0, 640.0, |ui| {
            action = tab.main_ui(ui, true, flow, &supplier_options(&[]));
        });
        assert!(!action.run && !action.show_last && !action.clear && action.logs.is_empty());
        let v = tab.validation();
        assert!(v.plan.is_none() && v.errors.iter().any(|e| e.contains("dois suppliers")), "{:?}", v.errors);
    }

    #[test]
    fn importar_aceita_so_dus_de_14_digitos() {
        let mut b = PrBlock::new(0, "X".into(), "20260101000011");
        b.import_buffer = "20260101000011 20260101000012\n123 abc 20260101000012\n2026010100001".into();
        assert_eq!(b.pending(), 1);
        let r = b.import();
        assert_eq!(r, Imported { added: 1, repeated: 2, rejected: vec!["123".into(), "abc".into(), "2026010100001".into()] });
        assert_eq!(b.dus, ["20260101000011", "20260101000012"]);
        assert!(b.import_buffer.is_empty() && b.pending() == 0);
        assert!(import_log(1, "X", &r).contains("1 DU(s) importada(s), 2 repetida(s) ignorada(s), 3 rejeitada(s)"));
    }

    #[test]
    fn du_colada_sem_importar_impede_a_emissao() {
        let mut t = PrTab::new(&PrState::default(), "j1");
        t.blocks[0].supplier = crate::pr::SUPPLIERS[0].into();
        t.blocks[0].import_buffer = "20260101000011".into();
        let v = t.validation();
        assert!(v.plan.is_none() && v.errors.iter().any(|e| e.contains("Importar")), "{:?}", v.errors);
        t.blocks[0].import();
        assert!(t.validation().plan.is_some());
    }

    #[test]
    fn estado_vai_e_volta() {
        let t = tab();
        // O texto salvo vira tabela; o que não é DU fica na caixa de importar.
        assert_eq!(t.blocks[0].dus, ["20260101000011", "20260101000012"]);
        assert_eq!(t.blocks[0].import_buffer, "123");
        let back = PrTab::new(&t.to_state(), "outro").to_state();
        assert_eq!(back, t.to_state());
        assert_eq!(PrTab::new(&PrState::default(), " j1 ").requester, "j1"); // requester padrão = usuário W3
        // Campo de arquivo vazio = baixar.
        let s = t.to_state();
        assert!(s.download_rollout && !s.download_report);
        let mut st = PrState { download_rollout: true, rollout_file: r"C:\velho.xlsx".into(), ..PrState::default() };
        assert!(PrTab::new(&st, "").rollout_file.is_empty());
        st.download_rollout = false;
        assert_eq!(PrTab::new(&st, "").rollout_file, r"C:\velho.xlsx");
    }

    #[test]
    fn lista_de_suppliers_sem_repetir() {
        let l = supplier_options(&["delfia sa".into(), "Nova Empresa LTDA".into()]);
        assert_eq!(l.len(), crate::pr::SUPPLIERS.len() + 1);
        assert_eq!(l.last().unwrap(), "Nova Empresa LTDA");
    }
}
