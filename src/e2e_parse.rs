//! Leitura do xlsx exportado do E2E (porte de `_parse_e2e` do tms_tool_gui.py).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::excel::{Sheet, Workbook, clean_num, clean_str, is_falsy, py_str, py_strip};

/// Cabeçalho no export → campo. A ordem é a do Python (usada na mensagem de erro).
pub const E2E_COLUMNS: [&str; 7] =
    ["DU ID", "State", "Site ID", "DN No.", "CES Invoice NO.", "DELIVERY CITY", "DU Name"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eRow {
    pub du_id: String,
    pub state: String,
    pub site_id: String,
    pub dn: String,
    pub invoice: String,
    pub city: String,
    pub du_name: String,
}

fn header_map(ws: &Sheet) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for c in 0..ws.cols_end() {
        let v = ws.cell(0, c);
        if is_falsy(v) {
            continue;
        }
        if let Some(s) = py_str(v) {
            map.insert(py_strip(&s).to_string(), c);
        }
    }
    map
}

fn missing_columns(map: &HashMap<String, u32>) -> Vec<&'static str> {
    E2E_COLUMNS.iter().copied().filter(|h| !map.contains_key(*h)).collect()
}

/// Lê o export. O openpyxl usava a aba ativa; aqui usamos a primeira aba cujo
/// cabeçalho tenha todas as colunas necessárias.
pub fn parse_e2e(path: &Path) -> Result<Vec<E2eRow>> {
    let mut wb = Workbook::open(path)?;
    let mut first_missing: Option<Vec<&str>> = None;

    for name in wb.sheet_names() {
        let ws = wb.sheet(&name)?;
        let map = header_map(&ws);
        let missing = missing_columns(&map);
        if !missing.is_empty() {
            first_missing.get_or_insert(missing);
            continue;
        }

        let col = |h: &str| map[h];
        let mut rows = Vec::new();
        for r in 1..ws.rows_end() {
            if is_falsy(ws.cell(r, col("DU ID"))) {
                continue;
            }
            rows.push(E2eRow {
                du_id: clean_num(ws.cell(r, col("DU ID"))),
                state: clean_str(ws.cell(r, col("State"))),
                site_id: clean_str(ws.cell(r, col("Site ID"))),
                dn: clean_str(ws.cell(r, col("DN No."))),
                invoice: clean_num(ws.cell(r, col("CES Invoice NO."))),
                city: clean_str(ws.cell(r, col("DELIVERY CITY"))),
                du_name: clean_str(ws.cell(r, col("DU Name"))),
            });
        }
        return Ok(rows);
    }

    bail!(
        "Colunas ausentes no export E2E: {:?}",
        first_missing.unwrap_or_else(|| E2E_COLUMNS.to_vec())
    )
}
