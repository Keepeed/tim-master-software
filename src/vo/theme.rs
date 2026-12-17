//! Cores próprias do Controle de VOs, já no visual do TIM Master Software
//! ("Modelo G", `gui::theme`). Tudo o mais (fundo, cards, textos, botões,
//! ícones) vem de `gui::theme`: as telas de VOs e de Backup usam os mesmos
//! tokens e componentes das abas de MOS e PR.
//!
//! Azul marca ação, seleção e trabalho em andamento; amarelo é "perto do SLA";
//! vermelho é "atrasada" ou falha. Cor de situação sempre com ícone e rótulo.

use crate::gui::theme as g;
use eframe::egui::Color32;

pub use crate::gui::theme::ACCENT_DEEP;

// Nomes antigos que a bandeja (`tray.rs`) usa para o ícone: mesmos tons do programa.
pub const ACCENT: Color32 = g::ACCENT;
/// Tinta escura sobre o azul ou o amarelo (ícone da bandeja).
pub const ACCENT_INK: Color32 = Color32::from_rgb(0x03, 0x10, 0x1F);
pub const PENDING: Color32 = g::WARNING;
pub const OK: Color32 = g::SUCCESS;
pub const ERR: Color32 = g::ERROR;

// Séries dos gráficos: como as VOs terminaram. Validadas com o validador de
// paleta do dataviz no fundo do card do TMS (#0F1626, modo escuro, todos os
// pares): faixa de luminosidade, croma, daltonismo e contraste passam.
// node validate_palette.js "#00A888,#2F81F7,#E76624" --mode dark --surface "#0F1626" --pairs all
pub const S_DONE: Color32 = Color32::from_rgb(0x00, 0xA8, 0x88);
pub const S_OPEN: Color32 = g::ACCENT;
pub const S_CANCEL: Color32 = Color32::from_rgb(0xE7, 0x66, 0x24);

/// Mistura de `a` para `b` em `t` (tons translúcidos já resolvidos sobre o fundo).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}
