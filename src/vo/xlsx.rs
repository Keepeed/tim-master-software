//! Reads an ISDP VO export (.xlsx) into rows keyed by column header.

use calamine::{open_workbook_auto, Data, Reader};
use std::collections::HashMap;
use std::path::Path;

pub type Row = HashMap<String, String>;

fn cell(d: &Data) -> String {
    match d {
        Data::String(s) => s.trim().to_string(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::Float(f) => f.to_string(),
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::DateTime(dt) => dt.as_f64().to_string(),
        Data::Error(_) | Data::Empty => String::new(),
    }
}

pub fn read(path: &Path) -> Result<Vec<Row>, String> {
    let mut wb = open_workbook_auto(path).map_err(|e| format!("Não consegui ler o export ({e})."))?;
    let sheet = wb.sheet_names().first().cloned().ok_or("O export veio sem planilhas.")?;
    let range = wb.worksheet_range(&sheet).map_err(|e| format!("Não consegui ler a planilha do export ({e})."))?;
    let mut rows = range.rows();
    let header: Vec<String> = rows.next().map(|r| r.iter().map(cell).collect()).unwrap_or_default();
    if !header.iter().any(|h| h == "VO Change No.") {
        return Err("O arquivo baixado não é um export de VO (falta a coluna VO Change No.).".into());
    }
    Ok(rows
        .map(|r| header.iter().zip(r.iter()).filter(|(h, _)| !h.is_empty()).map(|(h, c)| (h.clone(), cell(c))).collect::<Row>())
        .filter(|r: &Row| r.get("VO Change No.").is_some_and(|v| !v.is_empty()))
        .collect())
}
