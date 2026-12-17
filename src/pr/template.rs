//! "Template WSD.xlsx": uma linha por DU, com o mesmo layout do
//! core/template_wsd.py (aviso em H1:L1/H2:L2, cabeçalho vermelho na linha 4,
//! dados a partir da linha 5).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rust_xlsxwriter::{Color, Format, FormatAlign, Workbook};

use super::base::RolloutBase;
use super::dus::Plan;

pub const FILE_NAME: &str = "Template WSD.xlsx";
pub const SHEET: &str = "Template WSD";
pub const COLUMNS: [&str; 8] = ["Requestor", "UF", "DU", "Site Name", "Contract", "Supplier", "OC", "Remark"];
pub const REMARK: &str = "Extrair os dados pela OC.";
const WIDTHS: [f64; 8] = [14.0, 8.0, 16.0, 20.0, 30.0, 30.0, 12.0, 30.0];

/// Uma linha do template, na ordem de `COLUMNS`.
pub type TemplateRow = [String; 8];

/// Linhas na ordem das DUs do plano; DU sem correspondência no export sai com
/// UF, Site Name, Contract e OC vazios (como no Python).
pub fn build_rows(plan: &Plan, base: &RolloutBase, requester: &str) -> Vec<TemplateRow> {
    plan.dus
        .iter()
        .map(|du| {
            let row = base.get(du);
            let field = |f: fn(&super::base::RolloutRow) -> &String| row.map(|r| f(r).clone()).unwrap_or_default();
            [
                requester.to_string(),
                field(|r| &r.uf),
                du.clone(),
                field(|r| &r.site_name),
                field(|r| &r.contract),
                plan.du_supplier.get(du).cloned().unwrap_or_default(),
                field(|r| &r.oc),
                REMARK.to_string(),
            ]
        })
        .collect()
}

pub fn write(folder: &Path, rows: &[TemplateRow]) -> Result<PathBuf> {
    let center = || Format::new().set_align(FormatAlign::Center).set_align(FormatAlign::VerticalCenter);
    let warning = center().set_background_color(Color::RGB(0xFFC000)).set_font_color(Color::RGB(0xFF0000)).set_bold().set_font_size(14);
    let notice = center().set_font_color(Color::RGB(0x000000)).set_bold();
    let header = center().set_background_color(Color::RGB(0xC00000)).set_font_color(Color::RGB(0xFFFFFF)).set_bold();
    let data = center();

    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(SHEET)?;
    ws.merge_range(0, 7, 0, 11, "WARNING", &warning)?;
    ws.merge_range(1, 7, 1, 11, "ALWAYS ISSUE A PR DU BY DU", &notice)?;
    for (c, title) in COLUMNS.iter().enumerate() {
        ws.write_string_with_format(3, c as u16, *title, &header)?;
        ws.set_column_width(c as u16, WIDTHS[c])?;
    }
    for (i, row) in rows.iter().enumerate() {
        let r = 4 + i as u32;
        for (c, value) in row.iter().enumerate() {
            if value.is_empty() {
                ws.write_blank(r, c as u16, &data)?;
            } else {
                ws.write_string_with_format(r, c as u16, value, &data)?;
            }
        }
    }
    ws.autofilter(3, 0, 3 + rows.len() as u32, COLUMNS.len() as u16 - 1)?;

    let path = folder.join(FILE_NAME);
    wb.save(&path).with_context(|| format!("Não foi possível gravar {} (aberto no Excel?)", path.display()))?;
    Ok(path)
}
