//! Planilha Spazio: Site ID → Type Infra, Holder, Station_ID
//! (porte de `build_spazio_lookup_full` do tms_tool_gui.py, sem cache pickle).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::excel::{Workbook, clean_str, is_falsy, py_str, py_strip};

pub const SPAZIO_SHEET: &str = "site_id_base_full (5)";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpazioEntry {
    pub station_id: String,
    pub holder: String,
    pub type_infra: String,
}

pub type SpazioLookup = HashMap<String, SpazioEntry>;

fn norm(s: &str) -> String {
    py_strip(s).to_lowercase().replace(' ', "_")
}

/// Aba esperada; se o nome mudar numa planilha nova (ex.: "(6)"), usa a
/// primeira aba que comece com "site_id_base_full".
fn pick_sheet(names: &[String]) -> Option<String> {
    if names.iter().any(|n| n == SPAZIO_SHEET) {
        return Some(SPAZIO_SHEET.to_string());
    }
    names.iter().find(|n| n.starts_with("site_id_base_full")).cloned()
}

pub fn load_spazio(path: &Path) -> Result<SpazioLookup> {
    let mut wb = Workbook::open(path)?;
    let names = wb.sheet_names();
    let Some(sheet_name) = pick_sheet(&names) else {
        bail!("Aba '{}' não encontrada em {} (abas: {:?})", SPAZIO_SHEET, path.display(), names);
    };
    let ws = wb.sheet(&sheet_name)?;
    let mut lookup = SpazioLookup::new();
    if ws.rows_end() == 0 {
        return Ok(lookup);
    }

    // Índices pelo nome do cabeçalho; o primeiro que casar vence.
    let (mut holder, mut type_infra, mut station_id) = (None, None, None);
    for c in 0..ws.cols_end() {
        let h = norm(&py_str(ws.cell(0, c)).unwrap_or_default());
        match h.as_str() {
            "detentor_da_área" | "detentor_da_area" | "holder" => {
                holder.get_or_insert(c);
            }
            "tipo_de_infra" | "tipo_infra" | "type_infra" | "tipo_de_infraestrutura" => {
                type_infra.get_or_insert(c);
            }
            "station_id" | "stationid" | "id_estacao" => {
                station_id.get_or_insert(c);
            }
            _ => {}
        }
    }
    let width = ws.cols_end();
    let fallback = |found: Option<u32>, default: u32| found.or((default < width).then_some(default));
    let holder = fallback(holder, 1);
    let type_infra = fallback(type_infra, 2);
    let station_id = fallback(station_id, 3);

    let get = |r: u32, c: Option<u32>| c.map(|c| clean_str(ws.cell(r, c))).unwrap_or_default();
    for r in 1..ws.rows_end() {
        // Como no Python: o Site ID é sempre a coluna A.
        if is_falsy(ws.cell(r, 0)) {
            continue;
        }
        lookup.insert(
            clean_str(ws.cell(r, 0)),
            SpazioEntry {
                station_id: get(r, station_id),
                holder: get(r, holder),
                type_infra: get(r, type_infra),
            },
        );
    }
    Ok(lookup)
}
