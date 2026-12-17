//! Visual do TIM Master Software ("Modelo G · Profissional", ver docs/EMITIR_PR_PLANO.md):
//! fundo azul-escuro liso, cards com borda fina de 1 px, Inter na interface,
//! JetBrains Mono nos dados e no log, Open Sans ExtraBold só no título. Sem
//! degradê, sombra nem brilho: o único efeito é o anel translúcido da etapa ativa.
//!
//! Botões, caixas de marcar, pílulas, etapas e ícones são desenhados aqui (os
//! do egui não têm as medidas do modelo); campos e listas usam os do egui com
//! as cores do modelo.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Id, InnerResponse, Layout, Margin, Painter, Pos2, Rect, Response, RichText, Sense, Shadow, Shape, Stroke, StrokeKind,
    TextEdit, TextStyle, TextWrapMode, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2, Visuals, WidgetText, pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

// ── Cores (tokens do modelo) ──
pub const BG_APP: Color32 = hex(0x0B1020);
pub const BG_BAR: Color32 = hex(0x0E1424);
pub const BG_CARD: Color32 = hex(0x0F1626);
pub const BG_CARD_SUB: Color32 = hex(0x0D1322);
pub const BG_INPUT: Color32 = hex(0x0B1120);
pub const BG_BUTTON: Color32 = hex(0x161F33);
pub const BG_LOG: Color32 = hex(0x080D18);
pub const BG_TRACK: Color32 = hex(0x1E2638);
pub const BORDER_CARD: Color32 = hex(0x232D42);
pub const BORDER_INPUT: Color32 = hex(0x2A3550);
pub const BORDER_BUTTON: Color32 = hex(0x2E3A55);
pub const BORDER_ROW: Color32 = hex(0x1A2336);
pub const BORDER_STEP: Color32 = hex(0x3A4560);
pub const LINE_STEP: Color32 = hex(0x2A3550);
pub const ACCENT: Color32 = hex(0x2F81F7);
pub const ACCENT_TEXT: Color32 = hex(0x58A6FF);
pub const SUCCESS: Color32 = hex(0x3FB950);
pub const SUCCESS_BG: Color32 = hex(0x12261A);
pub const SUCCESS_BORDER: Color32 = hex(0x23472F);
pub const TEXT_PRIMARY: Color32 = hex(0xE6EBF3);
pub const TEXT_INPUT: Color32 = hex(0xDCE3EE);
pub const TEXT_BODY: Color32 = hex(0xC4CCDA);
pub const TEXT_LABEL: Color32 = hex(0xA3ADBF);
pub const TEXT_MUTED: Color32 = hex(0x8B95A7);
pub const TEXT_HINT: Color32 = hex(0x7A8599);
/// Erro (sugestão do modelo para o log) e aviso (fora do modelo, mesma família de tons).
pub const ERROR: Color32 = hex(0xF85149);
pub const WARNING: Color32 = hex(0xD29922);
/// Borda de campo com o mouse em cima.
const BORDER_HOVER: Color32 = hex(0x3A4766);
/// Anel de 4 px em volta da etapa ativa: `accent` a 18%.
const FOCUS_RING: Color32 = Color32::from_rgba_unmultiplied_const(47, 129, 247, 46);

pub const RADIUS_CARD: u8 = 8;
pub const RADIUS: u8 = 6;
/// Altura padrão de campos e botões.
pub const FIELD_H: f32 = 32.0;

/// `c` clareado em `t` (hover dos botões: ~6%).
pub fn lighten(c: Color32, t: f32) -> Color32 {
    c.lerp_to_gamma(Color32::WHITE, t)
}

// ── Fontes (embutidas no executável; todas SIL OFL, licenças em assets/fonts) ──

const INTER_400: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
const INTER_500: &[u8] = include_bytes!("../../assets/fonts/Inter-Medium.ttf");
const INTER_600: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");
const INTER_700: &[u8] = include_bytes!("../../assets/fonts/Inter-Bold.ttf");
const MONO_400: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");
const MONO_500: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Medium.ttf");
const TITLE_800: &[u8] = include_bytes!("../../assets/fonts/OpenSans-ExtraBold.ttf");

fn family(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

/// Inter 400.
pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, family("inter-500"))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, family("inter-600"))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, family("inter-700"))
}
/// JetBrains Mono 400.
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
pub fn mono_medium(size: f32) -> FontId {
    FontId::new(size, family("mono-500"))
}
/// Open Sans 800 (só o título "MASTER SOFTWARE").
pub fn title_font(size: f32) -> FontId {
    FontId::new(size, family("title"))
}

/// Inter, JetBrains Mono e Open Sans; depois delas, os símbolos do Windows
/// (✓ → ⏳ do log) e as fontes do egui (emojis), que cobrem o que as três não têm.
pub fn setup_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let egui_prop = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let egui_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    for (name, bytes) in [
        ("inter-400", INTER_400),
        ("inter-500", INTER_500),
        ("inter-600", INTER_600),
        ("inter-700", INTER_700),
        ("mono-400", MONO_400),
        ("mono-500", MONO_500),
        ("title-800", TITLE_800),
    ] {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    let windir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    let symbols = match std::fs::read(windir.join("Fonts").join("seguisym.ttf")) {
        Ok(bytes) => {
            fonts.font_data.insert("seguisym".to_owned(), Arc::new(FontData::from_owned(bytes)));
            vec!["seguisym".to_owned()]
        }
        Err(_) => Vec::new(),
    };
    let chain = |first: &str, rest: &[String]| -> Vec<String> {
        std::iter::once(first.to_owned()).chain(symbols.iter().cloned()).chain(rest.iter().cloned()).collect()
    };
    fonts.families.insert(FontFamily::Proportional, chain("inter-400", &egui_prop));
    fonts.families.insert(FontFamily::Monospace, chain("mono-400", &egui_mono));
    fonts.families.insert(family("inter-500"), chain("inter-500", &egui_prop));
    fonts.families.insert(family("inter-600"), chain("inter-600", &egui_prop));
    fonts.families.insert(family("inter-700"), chain("inter-700", &egui_prop));
    fonts.families.insert(family("mono-500"), chain("mono-500", &egui_mono));
    fonts.families.insert(family("title"), chain("title-800", &egui_prop));
    ctx.set_fonts(fonts);
}

pub fn setup_style(ctx: &Context) {
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, semibold(15.0)),
            (TextStyle::Body, font(13.0)),
            (TextStyle::Button, medium(13.0)),
            (TextStyle::Small, font(11.5)),
            (TextStyle::Monospace, mono(12.5)),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(10.0, 6.0);
        style.spacing.interact_size.y = FIELD_H;
        style.spacing.icon_width = 16.0;
        style.spacing.icon_width_inner = 10.0;
        // Barra de rolagem fina sempre à vista quando há mais conteúdo.
        style.spacing.scroll = egui::style::ScrollStyle::thin();

        let mut v = Visuals::dark();
        v.panel_fill = BG_APP;
        v.window_fill = BG_CARD;
        v.window_stroke = Stroke::new(1.0, BORDER_CARD);
        v.window_corner_radius = CornerRadius::same(RADIUS_CARD);
        v.menu_corner_radius = CornerRadius::same(RADIUS);
        v.window_shadow = Shadow::NONE;
        v.popup_shadow = Shadow::NONE;
        v.extreme_bg_color = BG_INPUT;
        v.text_edit_bg_color = Some(BG_INPUT);
        v.faint_bg_color = BG_CARD_SUB;
        v.weak_text_color = Some(TEXT_HINT);
        v.hyperlink_color = ACCENT_TEXT;
        v.warn_fg_color = WARNING;
        v.error_fg_color = ERROR;
        // Item escolhido nas listas: fundo azul escuro e texto claro (a borda de
        // foco azul dos campos é desenhada em `text_field`).
        v.selection.bg_fill = hex(0x1F3B66);
        v.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BG_CARD;
        w.noninteractive.weak_bg_fill = BG_CARD;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_CARD);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_BODY);
        // bg_fill: puxador da barra de rolagem; weak_bg_fill: botões e listas.
        w.inactive.weak_bg_fill = BG_BUTTON;
        w.inactive.bg_fill = BORDER_BUTTON;
        w.inactive.bg_stroke = Stroke::new(1.0, BORDER_INPUT);
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT_INPUT);
        w.hovered.weak_bg_fill = lighten(BG_BUTTON, 0.06);
        w.hovered.bg_fill = BORDER_HOVER;
        w.hovered.bg_stroke = Stroke::new(1.0, BORDER_HOVER);
        w.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        w.active.weak_bg_fill = lighten(BG_BUTTON, 0.1);
        w.active.bg_fill = hex(0x4A5878);
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        w.open.weak_bg_fill = BG_INPUT;
        w.open.bg_fill = BG_INPUT;
        w.open.bg_stroke = Stroke::new(1.0, ACCENT);
        w.open.fg_stroke = Stroke::new(1.0, TEXT_INPUT);
        for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            wv.corner_radius = CornerRadius::same(RADIUS);
            wv.expansion = 0.0;
        }
        style.visuals = v;
    });
}

// ── Logos ──

/// Logo (textura já reduzida) e sua proporção largura/altura.
#[derive(Clone)]
pub struct Logo {
    tex: TextureHandle,
    aspect: f32,
}

impl Logo {
    fn load(ctx: &Context, name: &str, png: &[u8], height_px: u32) -> Option<Self> {
        let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let th = height_px.min(h);
        let tw = ((w as f32) * (th as f32) / (h as f32)).round().max(1.0) as u32;
        let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle);
        let image = ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], small.as_raw());
        Some(Self { tex: ctx.load_texture(name, image, TextureOptions::LINEAR), aspect: w as f32 / h as f32 })
    }

    pub fn width(&self, height: f32) -> f32 {
        height * self.aspect
    }

    /// Desenha com o canto superior esquerdo em `min` e a altura dada (em pontos).
    pub fn paint(&self, painter: &Painter, min: Pos2, height: f32) {
        let rect = Rect::from_min_size(min, vec2(self.width(height), height));
        painter.image(self.tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
}

/// Logos da barra superior (versões com texto branco, recortadas nas bordas).
#[derive(Clone)]
pub struct Theme {
    pub tim: Option<Logo>,
    pub huawei: Option<Logo>,
}

impl Theme {
    pub fn new(ctx: &Context) -> Self {
        Self {
            tim: Logo::load(ctx, "logo_tim", include_bytes!("../../assets/tim-logo.png"), 96),
            huawei: Logo::load(ctx, "logo_huawei", include_bytes!("../../assets/huawei-logo.png"), 104),
        }
    }
}

// ── Cards, divisores e textos ──

/// Fundo e borda de card num retângulo já reservado.
pub fn paint_card(painter: &Painter, rect: Rect) {
    painter.rect(rect, CornerRadius::same(RADIUS_CARD), BG_CARD, Stroke::new(1.0, BORDER_CARD), StrokeKind::Inside);
}

/// Linha horizontal de 1 px.
pub fn hline(painter: &Painter, left: f32, right: f32, y: f32, color: Color32) {
    painter.hline(left..=right, y.round() - 0.5, Stroke::new(1.0, color));
}

/// Ui filha ocupando exatamente `rect` (recortada nele), sem mexer no cursor do pai.
pub fn child_ui(ui: &mut Ui, rect: Rect, layout: Layout) -> Ui {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

/// Texto com espaçamento extra entre as letras (rótulos em maiúsculas).
pub fn spaced(text: &str, font_id: FontId, color: Color32, spacing: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(text, 0.0, TextFormat { font_id, color, extra_letter_spacing: spacing, ..Default::default() });
    job
}

/// Rótulo de seção: Inter 600 11, maiúsculas, +0.06em.
pub fn section_label(ui: &mut Ui, text: &str) {
    ui.label(spaced(&text.to_uppercase(), semibold(11.0), TEXT_MUTED, 0.66));
}

/// Rótulo de campo (Inter 500 12) com dica opcional depois de " · ".
pub fn field_label(ui: &mut Ui, label: &str, hint: Option<(&str, Color32)>) -> Response {
    let mut job = LayoutJob::default();
    job.append(label, 0.0, TextFormat { font_id: medium(12.0), color: TEXT_LABEL, ..Default::default() });
    if let Some((h, color)) = hint {
        job.append(&format!(" · {h}"), 0.0, TextFormat { font_id: font(12.0), color, ..Default::default() });
    }
    job.wrap.max_width = ui.available_width();
    ui.add(egui::Label::new(job).wrap_mode(TextWrapMode::Truncate))
}

/// Título de card: Inter 600 13.
pub fn card_title(text: &str) -> RichText {
    RichText::new(text).font(semibold(13.0)).color(TEXT_PRIMARY)
}

/// Fonte de `size` até `min` (passos de 0.5) em que `text` cabe em `max_w`.
pub fn fitting_font(p: &Painter, text: &str, size: f32, min: f32, max_w: f32, make: fn(f32) -> FontId) -> FontId {
    let mut s = size;
    while s > min && p.layout_no_wrap(text.to_owned(), make(s), Color32::WHITE).size().x > max_w {
        s -= 0.5;
    }
    make(s.max(min))
}

/// `text` cortado com "…" para caber em `max_w`.
pub fn elide(painter: &Painter, text: &str, font_id: &FontId, max_w: f32) -> String {
    let width = |s: &str| painter.layout_no_wrap(s.to_owned(), font_id.clone(), Color32::WHITE).size().x;
    if width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let s: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&s) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_owned() + "…"
}

/// `text` cortado no começo ("…\pasta\arquivo") para caber em `max_w`: em caminhos o fim é o que importa.
pub fn elide_start(painter: &Painter, text: &str, font_id: &FontId, max_w: f32) -> String {
    let width = |s: &str| painter.layout_no_wrap(s.to_owned(), font_id.clone(), Color32::WHITE).size().x;
    if width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let s: String = std::iter::once('…').chain(chars[chars.len() - mid..].iter().copied()).collect();
        if width(&s) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    std::iter::once('…').chain(chars[chars.len() - lo..].iter().copied()).collect()
}

// ── Campos ──

/// Rótulo de campo e o campo logo abaixo, 5 px entre os dois.
pub fn labeled<R>(ui: &mut Ui, label: &str, hint: Option<(&str, Color32)>, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        field_label(ui, label, hint);
        add(ui)
    })
    .inner
}

/// Campo de uma linha: 32 px, JetBrains Mono 12.5, borda azul com foco.
/// `width` é a largura total (borda incluída).
pub fn text_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    edit(ui, None, TextEdit::singleline(value), hint, width, FIELD_H, Align::Center)
}

pub fn password_field(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    edit(ui, None, TextEdit::singleline(value).password(true), "", width, FIELD_H, Align::Center)
}

/// Caixa de texto de várias linhas (mono) com altura mínima `height`; cresce
/// com o texto. `id` fixo: o foco não pula quando os blocos mudam.
pub fn text_area(ui: &mut Ui, id: Id, value: &mut String, hint: &str, width: f32, height: f32) -> Response {
    edit(ui, Some(id), TextEdit::multiline(value).desired_rows(1), hint, width, height, Align::Min)
}

fn edit(ui: &mut Ui, id: Option<Id>, edit: TextEdit<'_>, hint: &str, width: f32, height: f32, valign: Align) -> Response {
    // O id vem antes do campo para a borda saber do foco/hover no quadro atual.
    let id = id.unwrap_or_else(|| {
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        id
    });
    let focused = ui.memory(|m| m.has_focus(id));
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let border = if focused {
        ACCENT
    } else if hovered && ui.is_enabled() {
        BORDER_HOVER
    } else {
        BORDER_INPUT
    };
    let frame = Frame::new()
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(9, 6));
    ui.add(
        edit.id(id)
            .frame(frame)
            .font(mono(12.5))
            .text_color(TEXT_INPUT)
            .hint_text(RichText::new(hint).font(mono(12.5)).color(TEXT_HINT))
            .desired_width(width)
            .min_size(vec2(0.0, height))
            .align(Align2([Align::Min, valign])),
    )
}

/// Campo de caminho + botão de pasta 32×32 à direita (gap 6), na largura exata
/// da coluna: o botão vai primeiro, da direita para a esquerda, e o campo fica
/// com o resto. O caminho inteiro aparece na dica. Devolve (campo, clique no botão).
pub fn path_field(ui: &mut Ui, value: &mut String, button_tip: &str, hint: &str) -> (Response, bool) {
    let size = vec2(ui.available_width(), FIELD_H);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let clicked = icon_button(ui, Icon::Folder, FIELD_H, button_tip).clicked();
        let w = ui.available_width();
        let field = text_field(ui, value, hint, w);
        let field = if value.trim().is_empty() { field } else { field.on_hover_text(value.as_str()) };
        (field, clicked)
    })
    .inner
}

/// Lista de opções com cara de campo (fundo e borda de campo, 32 px).
pub fn select<R>(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    width: f32,
    selected: impl Into<WidgetText>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<Option<R>> {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.weak_bg_fill = BG_INPUT;
        w.inactive.bg_stroke = Stroke::new(1.0, BORDER_INPUT);
        w.hovered.weak_bg_fill = BG_INPUT;
        w.hovered.bg_stroke = Stroke::new(1.0, BORDER_HOVER);
        w.active.weak_bg_fill = BG_INPUT;
        ui.spacing_mut().button_padding = vec2(10.0, 6.0);
        egui::ComboBox::from_id_salt(id_salt)
            .width(width)
            .wrap_mode(TextWrapMode::Truncate)
            .selected_text(selected)
            .show_ui(ui, contents)
    })
    .inner
}

// ── Botões ──

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Default,
    Primary,
    Outline,
    Danger,
}

/// Botão desenhado no tamanho exato (raio 6, Inter 500).
pub fn button(ui: &mut Ui, text: &str, kind: Kind, size: Vec2, font_size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hover = resp.hovered() && enabled;
        let (fill, stroke, fg) = match kind {
            Kind::Default => (BG_BUTTON, BORDER_BUTTON, TEXT_INPUT),
            Kind::Primary => (ACCENT, ACCENT, Color32::WHITE),
            Kind::Outline => (Color32::TRANSPARENT, ACCENT, ACCENT_TEXT),
            Kind::Danger => (ERROR, ERROR, Color32::WHITE),
        };
        let fill = match (kind, hover) {
            (Kind::Outline, true) => ACCENT.gamma_multiply(0.14),
            (_, true) => lighten(fill, 0.08),
            _ => fill,
        };
        let a = if enabled { 1.0 } else { 0.5 };
        let p = ui.painter();
        p.rect(rect, CornerRadius::same(RADIUS), fill.gamma_multiply(a), Stroke::new(1.0, stroke.gamma_multiply(a)), StrokeKind::Inside);
        let f = fitting_font(p, text, font_size, (font_size - 1.5).max(10.0), rect.width() - 12.0, medium);
        let label = elide(p, text, &f, rect.width() - 12.0);
        p.text(rect.center(), Align2::CENTER_CENTER, label, f, fg.gamma_multiply(a));
    }
    resp
}

/// Botão com a largura do texto + 14 de cada lado.
pub fn button_fit(ui: &mut Ui, text: &str, kind: Kind, height: f32, font_size: f32) -> Response {
    let w = ui.painter().layout_no_wrap(text.to_owned(), medium(font_size), Color32::WHITE).size().x;
    button(ui, text, kind, vec2((w + 28.0).ceil(), height), font_size)
}

/// Botão principal da linha de ações: `label` quando ocioso; durante a execução,
/// "Executando…" com o ícone girando, sem clique. Devolve o clique.
pub fn run_button(ui: &mut Ui, idle: bool, label: &str, size: Vec2) -> bool {
    if idle {
        return button(ui, label, Kind::Primary, size, 13.5).clicked();
    }
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(RADIUS), ACCENT);
    let text = "Executando…";
    let g = p.layout_no_wrap(text.to_owned(), medium(13.5), Color32::WHITE);
    let total = 14.0 + 8.0 + g.size().x;
    let x0 = rect.center().x - total / 2.0;
    paint_spinner(p, pos2(x0 + 7.0, rect.center().y), 6.0, ui.input(|i| i.time), Color32::WHITE);
    p.galley(pos2(x0 + 22.0, rect.center().y - g.size().y / 2.0), g, Color32::WHITE);
    ui.ctx().request_repaint();
    false
}

/// Arco de carregamento (3/4 de volta) girando com o tempo.
pub fn paint_spinner(p: &Painter, center: Pos2, radius: f32, time: f64, color: Color32) {
    let start = (time * 6.0) as f32;
    let n = 24;
    let points: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = start + i as f32 / n as f32 * std::f32::consts::PI * 1.5;
            center + radius * vec2(a.cos(), a.sin())
        })
        .collect();
    p.add(Shape::line(points, Stroke::new(2.0, color)));
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Folder,
    Trash,
    Close,
}

/// Ícone em traço simples, centrado em `c`, com `size` px de lado.
pub fn paint_icon(p: &Painter, icon: Icon, c: Pos2, size: f32, color: Color32) {
    let s = size / 15.0;
    let pt = |x: f32, y: f32| c + vec2(x * s, y * s);
    let stroke = Stroke::new(1.4, color);
    match icon {
        Icon::Folder => {
            let pts = vec![pt(-7.0, -5.0), pt(-2.5, -5.0), pt(-1.0, -3.2), pt(7.0, -3.2), pt(7.0, 5.0), pt(-7.0, 5.0)];
            p.add(Shape::closed_line(pts, stroke));
            p.line_segment([pt(-7.0, -1.2), pt(7.0, -1.2)], stroke);
        }
        Icon::Trash => {
            p.line_segment([pt(-6.5, -4.5), pt(6.5, -4.5)], stroke);
            p.add(Shape::line(vec![pt(-2.2, -4.5), pt(-2.2, -6.5), pt(2.2, -6.5), pt(2.2, -4.5)], stroke));
            p.add(Shape::line(vec![pt(-5.0, -4.5), pt(-4.2, 6.5), pt(4.2, 6.5), pt(5.0, -4.5)], stroke));
            p.line_segment([pt(-1.4, -1.8), pt(-1.4, 3.8)], stroke);
            p.line_segment([pt(1.4, -1.8), pt(1.4, 3.8)], stroke);
        }
        Icon::Close => {
            p.line_segment([pt(-4.5, -4.5), pt(4.5, 4.5)], stroke);
            p.line_segment([pt(4.5, -4.5), pt(-4.5, 4.5)], stroke);
        }
    }
}

/// Botão quadrado de ícone (fundo de botão padrão). A lixeira fica vermelha com o mouse em cima.
pub fn icon_button(ui: &mut Ui, icon: Icon, side: f32, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hover = resp.hovered() && enabled;
        let a = if enabled { 1.0 } else { 0.5 };
        let fill = if hover { lighten(BG_BUTTON, 0.08) } else { BG_BUTTON };
        let p = ui.painter();
        p.rect(rect, CornerRadius::same(RADIUS), fill.gamma_multiply(a), Stroke::new(1.0, BORDER_BUTTON.gamma_multiply(a)), StrokeKind::Inside);
        let color = match (icon, hover) {
            (Icon::Trash | Icon::Close, true) => ERROR,
            (_, true) => TEXT_PRIMARY,
            _ => TEXT_MUTED,
        };
        let size = if side <= 24.0 { 13.0 } else { 15.0 };
        paint_icon(p, icon, rect.center(), size, color.gamma_multiply(a));
    }
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

// ── Caixa de marcar, pílula, KPI, etapas, barras ──

/// Caixa de marcar 16×16 em azul quando marcada; rótulo Inter 12.5, gap 8.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: &str) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_owned(), font(12.5), TEXT_BODY);
    let size = vec2(16.0 + 8.0 + g.size().x, g.size().y.max(20.0));
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let a = if enabled { 1.0 } else { 0.5 };
        let hover = resp.hovered() && enabled;
        let p = ui.painter();
        let b = Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(16.0, 16.0));
        if *checked {
            p.rect_filled(b, CornerRadius::same(4), (if hover { lighten(ACCENT, 0.08) } else { ACCENT }).gamma_multiply(a));
            let c = b.center();
            let pts = vec![c + vec2(-4.0, 0.2), c + vec2(-1.3, 3.0), c + vec2(4.2, -2.8)];
            p.add(Shape::line(pts, Stroke::new(2.0, Color32::WHITE.gamma_multiply(a))));
        } else {
            let border = if hover { BORDER_HOVER } else { BORDER_INPUT };
            p.rect(b, CornerRadius::same(4), BG_INPUT, Stroke::new(1.0, border.gamma_multiply(a)), StrokeKind::Inside);
        }
        p.galley_with_override_text_color(pos2(rect.left() + 24.0, rect.center().y - g.size().y / 2.0), g, TEXT_BODY.gamma_multiply(a));
    }
    resp
}

/// Pílula de contagem (verde; cinza quando `active` é falso).
pub fn pill(ui: &mut Ui, text: &str, active: bool) -> Response {
    let (fg, bg, border) = if active { (SUCCESS, SUCCESS_BG, SUCCESS_BORDER) } else { (TEXT_MUTED, BG_BUTTON, BORDER_BUTTON) };
    let g = ui.painter().layout_no_wrap(text.to_owned(), semibold(12.0), fg);
    let (rect, resp) = ui.allocate_exact_size(g.size() + vec2(20.0, 8.0), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same((rect.height() / 2.0) as u8), bg, Stroke::new(1.0, border), StrokeKind::Inside);
    p.galley(rect.center() - g.size() / 2.0, g, fg);
    resp
}

/// Etiqueta: texto colorido sobre o mesmo tom translúcido (origem de arquivo, situação).
pub fn tag(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let g = ui.painter().layout_no_wrap(text.to_owned(), medium(12.0), color);
    let (rect, resp) = ui.allocate_exact_size(g.size() + vec2(16.0, 6.0), Sense::hover());
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(RADIUS), color.gamma_multiply(0.12), Stroke::new(1.0, color.gamma_multiply(0.45)), StrokeKind::Inside);
    p.galley(rect.center() - g.size() / 2.0, g, color);
    resp
}

/// Indicador: número (Inter 700 24) e legenda abaixo (Inter 500 12), alinhados à esquerda em `x`.
pub fn paint_kpi(p: &Painter, x: f32, top: f32, max_w: f32, value: &str, caption: &str, color: Color32) -> Rect {
    let r1 = p.text(pos2(x, top), Align2::LEFT_TOP, value, bold(24.0), color);
    let caption = elide(p, caption, &medium(12.0), max_w);
    let r2 = p.text(pos2(x, r1.bottom() + 2.0), Align2::LEFT_TOP, caption, medium(12.0), TEXT_MUTED);
    r1.union(r2)
}

/// Altura de um indicador (número + legenda).
pub const KPI_H: f32 = 45.0;

/// Situação de uma etapa no fluxo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StepState {
    Pending,
    Active,
    Done,
    Failed,
}

/// Etapas lado a lado em `rect`: círculo de 24 px, rótulo (Inter 600 12) e
/// sub-rótulo (mono 10.5), conectores de 2 px verdes até a etapa ativa. Os
/// textos que não cabem na largura da etapa ganham "…".
pub fn paint_stepper(p: &Painter, rect: Rect, steps: &[(&str, &str, StepState)]) {
    let n = steps.len().max(1) as f32;
    let slot = rect.width() / n;
    let r = 12.0;
    let cy = rect.top() + 16.0; // espaço para o anel de 4 px
    // Em janela estreita os rótulos diminuem um pouco antes de ganhar "…".
    let max_w = slot - 2.0;
    let fit = |make: fn(f32) -> FontId, size: f32, min: f32, texts: &[&str]| {
        let widest = |f: &FontId| texts.iter().map(|t| p.layout_no_wrap((*t).to_owned(), f.clone(), Color32::WHITE).size().x).fold(0.0, f32::max);
        let mut s = size;
        while s > min && widest(&make(s)) > max_w {
            s -= 0.25;
        }
        make(s.max(min))
    };
    let lf = fit(semibold, 12.0, 9.5, &steps.iter().map(|s| s.0).collect::<Vec<_>>());
    let sf = fit(mono, 10.5, 9.0, &steps.iter().map(|s| s.1).collect::<Vec<_>>());
    for (i, (label, sub, state)) in steps.iter().enumerate() {
        let cx = rect.left() + slot * (i as f32 + 0.5);
        if i + 1 < steps.len() {
            let color = if *state == StepState::Done { SUCCESS } else { LINE_STEP };
            p.line_segment([pos2(cx + r + 6.0, cy), pos2(cx + slot - r - 6.0, cy)], Stroke::new(2.0, color));
        }
        let c = pos2(cx, cy);
        match state {
            StepState::Pending => {
                p.circle(c, r, BG_CARD, Stroke::new(1.5, BORDER_STEP));
                p.text(c, Align2::CENTER_CENTER, (i + 1).to_string(), semibold(11.0), TEXT_MUTED);
            }
            StepState::Active => {
                p.circle_filled(c, r + 4.0, FOCUS_RING);
                p.circle(c, r, ACCENT, Stroke::new(1.5, ACCENT));
                p.text(c, Align2::CENTER_CENTER, (i + 1).to_string(), semibold(11.0), Color32::WHITE);
            }
            StepState::Done => {
                p.circle(c, r, SUCCESS, Stroke::new(1.5, SUCCESS));
                let pts = vec![c + vec2(-4.5, 0.2), c + vec2(-1.4, 3.3), c + vec2(4.6, -3.0)];
                p.add(Shape::line(pts, Stroke::new(2.0, BG_APP)));
            }
            StepState::Failed => {
                p.circle(c, r, ERROR, Stroke::new(1.5, ERROR));
                let s = Stroke::new(2.0, BG_APP);
                p.line_segment([c + vec2(-3.8, -3.8), c + vec2(3.8, 3.8)], s);
                p.line_segment([c + vec2(3.8, -3.8), c + vec2(-3.8, 3.8)], s);
            }
        }
        let lr = p.text(pos2(cx, cy + r + 6.0), Align2::CENTER_TOP, elide(p, label, &lf, max_w), lf.clone(), TEXT_PRIMARY);
        p.text(pos2(cx, lr.bottom() + 2.0), Align2::CENTER_TOP, elide(p, sub, &sf, max_w), sf.clone(), TEXT_MUTED);
    }
}

/// Altura do quadro de etapas (anel, círculo, rótulo e sub-rótulo).
pub const STEPPER_H: f32 = 72.0;

/// Barra de progresso: altura 6, raio 3, trilho `bg.track`.
pub fn paint_progress(p: &Painter, rect: Rect, frac: f32, color: Color32) {
    let r = CornerRadius::same(3);
    p.rect_filled(rect, r, BG_TRACK);
    let frac = frac.clamp(0.0, 1.0);
    if frac > 0.0 {
        let w = (rect.width() * frac).max(rect.height());
        p.rect_filled(Rect::from_min_size(rect.min, vec2(w, rect.height())), r, color);
    }
}

/// Uma coluna do gráfico do MOS Plan.
pub struct Bar {
    pub label: String,
    pub value: usize,
    pub color: Color32,
}

/// Gráfico de barras das DUs por data desejada, em `rect` (sem card).
pub fn paint_bar_chart(p: &Painter, rect: Rect, bars: &[Bar], empty_msg: &str) {
    let baseline = rect.bottom() - 30.0; // rótulos em 2 linhas (data e semana)
    hline(p, rect.left(), rect.right(), baseline, BORDER_INPUT);
    if bars.is_empty() {
        // Quebra a mensagem na largura do gráfico.
        let mut job = LayoutJob::simple(empty_msg.to_owned(), font(12.5), TEXT_HINT, rect.width());
        job.halign = Align::Center;
        let g = p.layout_job(job);
        let center = pos2(rect.center().x, (rect.top() + baseline) / 2.0);
        p.galley(center - g.rect.center().to_vec2(), g, TEXT_HINT);
        return;
    }
    let max = bars.iter().map(|b| b.value).max().unwrap_or(1).max(1) as f32;
    let slot = rect.width() / bars.len() as f32;
    // Rótulos menores se não couberem na largura de cada barra.
    let widest = bars.iter().map(|b| p.layout_no_wrap(b.label.clone(), mono(10.5), TEXT_MUTED).size().x).fold(0.0, f32::max);
    let label_font = mono((10.5 * ((slot - 4.0) / widest.max(1.0)).min(1.0)).max(8.0));
    let bar_w = (slot * 0.42).clamp(6.0, 30.0);
    let max_h = baseline - (rect.top() + 18.0);
    for (i, b) in bars.iter().enumerate() {
        let cx = rect.left() + slot * (i as f32 + 0.5);
        let h = if b.value == 0 { 0.0 } else { (b.value as f32 / max * max_h).max(3.0) };
        let bar = Rect::from_min_max(pos2(cx - bar_w / 2.0, baseline - h), pos2(cx + bar_w / 2.0, baseline));
        p.rect_filled(bar, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, b.color);
        p.text(pos2(cx, bar.top() - 3.0), Align2::CENTER_BOTTOM, b.value.to_string(), semibold(12.0), TEXT_PRIMARY);
        p.text(pos2(cx, baseline + 4.0), Align2::CENTER_TOP, &b.label, label_font.clone(), TEXT_MUTED);
    }
}

/// Id estável para widgets desenhados à mão que precisam de estado.
pub fn id(salt: impl egui::AsIdSalt) -> Id {
    Id::unique(("tms_theme", salt))
}
