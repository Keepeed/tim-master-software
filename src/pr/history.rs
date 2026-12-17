//! `historico_submissoes.xlsx`: uma linha por DU emitida, acumulada na raiz
//! da pasta de saída (porte de core/historico_utils.py, mesmas colunas).
//!
//! Arquivo existente recebe as linhas novas sem ser regravado (formatação e
//! filtros feitos no Excel continuam). `import` junta os históricos antigos
//! da versão Python, sem duplicar linhas.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rust_xlsxwriter::{Format, Workbook};

use super::template::TemplateRow;
use super::xlsx::{append_rows, rewrite_sheet};
use crate::excel::{Workbook as Reader, clean_str};

pub const FILE_NAME: &str = "historico_submissoes.xlsx";
pub const SHEET: &str = "Histórico";
pub const COLUMNS: [&str; 10] =
    ["Data/Hora", "Projeto", "Requestor", "UF", "DU", "Site Name", "Contract", "Supplier", "OC", "Remark"];

pub type HistoryRow = Vec<String>;

/// Linhas do histórico para uma execução: data/hora + projeto + template.
pub fn rows_for(timestamp: &str, project: &str, template: &[TemplateRow]) -> Vec<HistoryRow> {
    template
        .iter()
        .map(|t| {
            let mut row = vec![timestamp.to_string(), project.to_string()];
            row.extend(t.iter().cloned());
            row
        })
        .collect()
}

pub fn path_in(output_dir: &Path) -> PathBuf {
    output_dir.join(FILE_NAME)
}

/// Aba do histórico: "Histórico" se existir, senão a primeira (o Python usava a ativa).
fn sheet_name(path: &Path) -> Result<String> {
    let wb = Reader::open(path)?;
    let names = wb.sheet_names();
    Ok(names.iter().find(|n| *n == SHEET).or(names.first()).cloned().unwrap_or_else(|| SHEET.to_string()))
}

/// Linhas de dados (sem o cabeçalho) de um histórico.
pub fn read_rows(path: &Path) -> Result<Vec<HistoryRow>> {
    let mut wb = Reader::open(path)?;
    let name = sheet_name(path)?;
    let ws = wb.sheet(&name)?;
    let width = COLUMNS.len() as u32;
    Ok((1..ws.rows_end())
        .map(|r| (0..width).map(|c| clean_str(ws.cell(r, c))).collect::<Vec<_>>())
        .filter(|row| row.iter().any(|v| !v.is_empty()))
        .collect())
}

fn create(path: &Path, rows: &[HistoryRow]) -> Result<()> {
    let bold = Format::new().set_bold();
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(SHEET)?;
    for (c, title) in COLUMNS.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *title, &bold)?;
        ws.set_column_width(c as u16, if c == 0 { 19.0 } else { 16.0 })?;
    }
    for (i, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            if !v.is_empty() {
                ws.write_string(1 + i as u32, c as u16, v)?;
            }
        }
    }
    ws.set_freeze_panes(1, 0)?;
    wb.save(path).with_context(|| format!("Não foi possível gravar {}", path.display()))?;
    Ok(())
}

/// Acrescenta as linhas ao histórico da pasta de saída (cria se não existir).
pub fn append(output_dir: &Path, rows: &[HistoryRow]) -> Result<PathBuf> {
    let path = path_in(output_dir);
    if path.exists() {
        let sheet = sheet_name(&path)?;
        rewrite_sheet(&path, &sheet, |xml| append_rows(xml, rows))
            .with_context(|| format!("Atualizando o histórico {} (feche-o no Excel e tente de novo)", path.display()))?;
    } else {
        create(&path, rows)?;
    }
    Ok(path)
}

/// Junta históricos antigos no da pasta de saída: ignora linhas que já
/// existem e acrescenta as novas em ordem de data/hora. Devolve quantas entraram.
pub fn import(output_dir: &Path, sources: &[PathBuf]) -> Result<usize> {
    let target = path_in(output_dir);
    let mut seen: HashSet<HistoryRow> =
        if target.exists() { read_rows(&target)?.into_iter().collect() } else { HashSet::new() };
    let mut new_rows = Vec::new();
    for src in sources {
        if std::fs::canonicalize(src).ok() == std::fs::canonicalize(&target).ok() {
            continue;
        }
        for row in read_rows(src).with_context(|| format!("Lendo {}", src.display()))? {
            if seen.insert(row.clone()) {
                new_rows.push(row);
            }
        }
    }
    new_rows.sort_by(|a, b| a[0].cmp(&b[0])); // "AAAA-MM-DD HH:MM:SS" ordena como texto
    if !new_rows.is_empty() {
        append(output_dir, &new_rows)?;
    }
    Ok(new_rows.len())
}
