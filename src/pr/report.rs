//! PR Report do WSD (aba "PR Item"): OCs do arquivo (conferência de que é o
//! relatório pedido) e o tratamento antes da emissão (`treat`):
//!
//! 1. troca OLD→NEW dos BOM Codes pela aba Summary/Sumary do BOQ (porte de
//!    `_validar_bom_codes` do automation-tool, corrigido: códigos comparados
//!    como texto inteiro, sem o '.0' do pandas, e aba "Sumary" do MACRO_BOQ);
//! 2. regras da macro `ProcessarWSD` (Module1 da MACRO_BOQ):
//!    - OC (coluna A) com algum Activity Code fora do BOQ, exceto 10001, sai
//!      inteira do relatório;
//!    - coluna A fica só com a OC (a macro guarda os 7 últimos caracteres,
//!      o que tira o prefixo FB2026);
//!    - Service Product Code (coluna J) 9222155 vira 9999900.
//!
//! Diferenças intencionais em relação à macro: a troca OLD→NEW vem antes (a
//! macro excluiria OCs com código antigo que tem equivalente novo); espaços e
//! tabulações em volta dos códigos são ignorados (o `Trim` do VBA só tira
//! espaços); o prefixo FB2026 é tirado pelo nome, então uma OC de 8 dígitos
//! não seria cortada. O arquivo é alterado sem regravar o pacote: as macros
//! e as demais abas ficam intactas.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::{Result, anyhow, bail};

use super::xlsx::{col_index, col_letter, delete_rows, rewrite_sheet, set_cells};
use crate::excel::{Sheet, Workbook, clean_str};

pub const PR_ITEM: &str = "PR Item";
/// Código que a macro aceita mesmo fora do BOQ.
pub const EXEMPT_CODE: &str = "10001";
/// Service Product Code (coluna J) que a macro troca.
pub const SERVICE_CODE_FROM: &str = "9222155";
pub const SERVICE_CODE_TO: &str = "9999900";
/// Prefixo da busca FB2026 no WSD, que volta na coluna A ("Site Name").
pub const WSD_PREFIX: &str = "FB2026";
/// A macro guarda os 7 últimos caracteres da coluna A.
const SITE_CHARS: usize = 7;

/// OC da coluna A do PR Item. Devolve também se a regra dos 7 últimos
/// caracteres da macro cortou um valor sem o prefixo FB2026 (vale conferir).
pub fn site_oc(value: &str) -> (String, bool) {
    let v = value.trim();
    if v.len() > WSD_PREFIX.len() && v[..WSD_PREFIX.len()].eq_ignore_ascii_case(WSD_PREFIX) && v.is_char_boundary(WSD_PREFIX.len()) {
        return (v[WSD_PREFIX.len()..].trim().to_string(), false);
    }
    let n = v.chars().count();
    if n > SITE_CHARS { (v.chars().skip(n - SITE_CHARS).collect(), true) } else { (v.to_string(), false) }
}

fn header_index(ws: &Sheet, names: &[&str], fallback: u32) -> u32 {
    (0..ws.cols_end())
        .find(|&c| {
            let h = clean_str(ws.cell(0, c)).to_lowercase();
            names.iter().any(|n| h == *n)
        })
        .unwrap_or(fallback)
}

/// OCs (só dígitos) da coluna "Site Name" do PR Item, sem repetição e sem o
/// prefixo FB2026 (com ele, "FB20261000004" virava a OC "20261000004").
pub fn pr_item_ocs(path: &Path) -> Result<Vec<String>> {
    let mut wb = Workbook::open(path)?;
    let ws = wb.sheet(PR_ITEM)?;
    let col = header_index(&ws, &["site name"], 0);
    let values: Vec<String> = (1..ws.rows_end())
        .map(|r| site_oc(&clean_str(ws.cell(r, col))).0.chars().filter(char::is_ascii_digit).collect::<String>())
        .collect();
    Ok(super::dus::unique(&values))
}

/// Valores da coluna "Site Name" do PR Item que não são exatamente um dos
/// termos buscados no WSD (sem diferenciar maiúsculas). A busca Fuzzy pode
/// trazer sites parecidos: buscando "1000004", também "FB20261000004".
pub fn pr_item_unsearched(path: &Path, searched: &[String]) -> Result<Vec<String>> {
    let wanted: HashSet<String> = searched.iter().map(|s| s.trim().to_uppercase()).collect();
    let mut wb = Workbook::open(path)?;
    let ws = wb.sheet(PR_ITEM)?;
    let col = header_index(&ws, &["site name"], 0);
    let values: Vec<String> = (1..ws.rows_end())
        .map(|r| clean_str(ws.cell(r, col)).trim().to_string())
        .filter(|v| !wanted.contains(&v.to_uppercase()))
        .collect();
    Ok(super::dus::unique(&values))
}

/// Aba "Summary" do BOQ: C = New CODE, D = OLD BOM CODE.
#[derive(Debug, Default)]
pub struct Boq {
    pub sheet: String,
    new_codes: HashSet<String>,
    old_to_new: HashMap<String, String>,
}

impl Boq {
    pub fn load(path: &Path) -> Result<Self> {
        let mut wb = Workbook::open(path)?;
        let names = wb.sheet_names();
        let sheet = names
            .iter()
            .find(|n| matches!(n.trim().to_lowercase().as_str(), "summary" | "sumary"))
            .cloned()
            .ok_or_else(|| anyhow!("Aba 'Summary' não encontrada no BOQ (abas: {})", names.join(", ")))?;
        let ws = wb.sheet(&sheet)?;
        let c_new = header_index(&ws, &["new code"], 2);
        let c_old = header_index(&ws, &["old bom code"], 3);
        let mut boq = Boq { sheet, ..Default::default() };
        for r in 1..ws.rows_end() {
            let new = clean_str(ws.cell(r, c_new));
            let old = clean_str(ws.cell(r, c_old));
            if new.is_empty() {
                continue;
            }
            // Placeholders como "New BOM 3" não são códigos antigos.
            if !old.is_empty() && !old.starts_with("New BOM") {
                boq.old_to_new.insert(old, new.clone());
            }
            boq.new_codes.insert(new);
        }
        Ok(boq)
    }

    pub fn new_count(&self) -> usize {
        self.new_codes.len()
    }

    pub fn old_count(&self) -> usize {
        self.old_to_new.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomFix {
    /// Célula no PR Item (ex.: "C12").
    pub cell: String,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BomCheck {
    pub checked: usize,
    pub already_new: usize,
    pub fixes: Vec<BomFix>,
    /// (célula, código) fora das duas listas do BOQ.
    pub not_found: Vec<(String, String)>,
    /// Células com fórmula: não alteradas.
    pub skipped: Vec<String>,
}

enum Class<'a> {
    New,
    Fix(&'a String),
    Missing,
}

impl Boq {
    fn classify(&self, code: &str) -> Class<'_> {
        if self.new_codes.contains(code) {
            Class::New
        } else if let Some(new) = self.old_to_new.get(code) {
            Class::Fix(new)
        } else {
            Class::Missing
        }
    }
}

/// Confere a coluna de BOM Code ("Activity Code", coluna C) do PR Item.
pub fn check_bom(pr_report: &Path, boq: &Boq) -> Result<BomCheck> {
    let mut wb = Workbook::open(pr_report)?;
    let ws = wb.sheet(PR_ITEM)?;
    let col = header_index(&ws, &["activity code", "bom code"], 2);
    let mut check = BomCheck::default();
    for r in 1..ws.rows_end() {
        let code = clean_str(ws.cell(r, col));
        if code.is_empty() {
            continue;
        }
        check.checked += 1;
        let cell = format!("{}{}", col_letter(col), r + 1);
        match boq.classify(&code) {
            Class::New => check.already_new += 1,
            Class::Fix(new) => check.fixes.push(BomFix { cell, old: code, new: new.clone() }),
            Class::Missing => check.not_found.push((cell, code)),
        }
    }
    Ok(check)
}

/// Grava as correções no PR Report (só a aba PR Item é reescrita).
pub fn apply_bom(pr_report: &Path, check: &mut BomCheck) -> Result<()> {
    if check.fixes.is_empty() {
        return Ok(());
    }
    let edits: HashMap<String, String> = check.fixes.iter().map(|f| (f.cell.clone(), f.new.clone())).collect();
    let skipped = rewrite_sheet(pr_report, PR_ITEM, |xml| set_cells(xml, &edits))?;
    check.fixes.retain(|f| !skipped.contains(&f.cell));
    check.skipped = skipped;
    Ok(())
}

/// OC excluída do PR Report pela regra da macro.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovedGroup {
    /// OC (coluna A sem o prefixo).
    pub oc: String,
    pub rows: usize,
    /// Activity Codes fora do BOQ que reprovaram a OC ("(vazio)" se faltava o código).
    pub codes: Vec<String>,
}

/// Resultado de `treat`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Treatment {
    /// Troca OLD→NEW (None = sem BOQ: nada é trocado nem excluído). As células
    /// já estão nas posições depois da exclusão das linhas.
    pub bom: Option<BomCheck>,
    /// Linhas com 10001 (aceitas pela macro).
    pub exempt: usize,
    pub removed: Vec<RemovedGroup>,
    pub rows_before: usize,
    pub rows_left: usize,
    /// Células da coluna A reduzidas à OC.
    pub sites_trimmed: usize,
    /// Valores da coluna A cortados nos 7 últimos caracteres sem ter o prefixo FB2026.
    pub odd_sites: Vec<String>,
    /// Service Product Code 9222155 → 9999900.
    pub service_replaced: usize,
}

impl Treatment {
    pub fn removed_ocs(&self) -> Vec<String> {
        self.removed.iter().map(|g| g.oc.clone()).collect()
    }
}

/// "C12" com as linhas `deleted` (números do Excel) já excluídas → "C10".
fn shift_cell(cell: &str, deleted: &BTreeSet<u32>) -> String {
    let split = cell.find(|c: char| c.is_ascii_digit()).unwrap_or(cell.len());
    let (col, row) = cell.split_at(split);
    match row.parse::<u32>() {
        Ok(r) if col_index(col).is_some() => format!("{col}{}", r - deleted.range(..r).count() as u32),
        _ => cell.to_string(),
    }
}

/// Tratamento do PR Report antes da emissão (troca OLD→NEW + macro
/// ProcessarWSD; ver o topo do módulo). Com `write = false` só calcula.
/// Sem BOQ, só as regras das colunas A e J valem.
pub fn treat(pr_report: &Path, boq: Option<&Boq>, write: bool) -> Result<Treatment> {
    let mut wb = Workbook::open(pr_report)?;
    let ws = wb.sheet(PR_ITEM)?;
    let c_site = header_index(&ws, &["site name"], 0);
    let c_code = header_index(&ws, &["activity code", "bom code"], 2);
    let c_service = header_index(&ws, &["service product code"], 9);
    let cell = |c: u32, r: u32| format!("{}{}", col_letter(c), r + 1);
    let mut t = Treatment { bom: boq.map(|_| BomCheck::default()), ..Default::default() };

    // Como a macro: só até a última linha com código na coluna C.
    let last = (1..ws.rows_end()).rev().find(|&r| !clean_str(ws.cell(r, c_code)).is_empty()).unwrap_or(0);
    let mut groups: Vec<(u32, String)> = Vec::new(); // (linha, coluna A)
    let mut invalid: Vec<(String, Vec<String>)> = Vec::new();
    for r in 1..=last {
        let group = clean_str(ws.cell(r, c_site));
        let code = clean_str(ws.cell(r, c_code));
        if group.is_empty() && code.is_empty() {
            continue;
        }
        groups.push((r, group.clone()));
        let mut accepted = true;
        if let (Some(boq), Some(check)) = (boq, t.bom.as_mut()) {
            if !code.is_empty() {
                check.checked += 1;
            }
            match boq.classify(&code) {
                Class::New => check.already_new += 1,
                Class::Fix(new) => check.fixes.push(BomFix { cell: cell(c_code, r), old: code.clone(), new: new.clone() }),
                Class::Missing if code == EXEMPT_CODE => t.exempt += 1,
                Class::Missing => {
                    accepted = false;
                    if group.is_empty() {
                        // A macro não exclui linha sem OC: fica para conferir à mão.
                        check.not_found.push((cell(c_code, r), code.clone()));
                    }
                }
            }
        }
        if !accepted && !group.is_empty() {
            let shown = if code.is_empty() { "(vazio)".to_string() } else { code };
            match invalid.iter_mut().find(|(g, _)| *g == group) {
                Some((_, codes)) => {
                    if !codes.contains(&shown) {
                        codes.push(shown);
                    }
                }
                None => invalid.push((group, vec![shown])),
            }
        }
    }
    t.rows_before = groups.len();

    let bad: HashSet<&String> = invalid.iter().map(|(g, _)| g).collect();
    let deleted: BTreeSet<u32> = groups.iter().filter(|(_, g)| bad.contains(g)).map(|(r, _)| r + 1).collect();
    t.rows_left = t.rows_before - deleted.len();
    if t.rows_before > 0 && t.rows_left == 0 {
        bail!(
            "Todas as OCs do PR Report têm Activity Code fora do BOQ ({}). Nada foi alterado.",
            invalid.iter().map(|(g, c)| format!("{}: {}", site_oc(g).0, c.join(", "))).collect::<Vec<_>>().join("; ")
        );
    }
    t.removed = invalid
        .iter()
        .map(|(g, codes)| RemovedGroup {
            oc: site_oc(g).0,
            rows: groups.iter().filter(|(_, x)| x == g).count(),
            codes: codes.clone(),
        })
        .collect();

    // Edições nas linhas que ficam.
    let mut edits: HashMap<String, String> = HashMap::new();
    if let Some(check) = t.bom.as_mut() {
        check.fixes.retain(|f| !deleted.contains(&cell_row(&f.cell)));
        for f in &check.fixes {
            edits.insert(f.cell.clone(), f.new.clone());
        }
    }
    for (r, group) in &groups {
        if group.is_empty() || deleted.contains(&(r + 1)) {
            continue;
        }
        let (oc, odd) = site_oc(group);
        if oc != *group {
            edits.insert(cell(c_site, *r), oc);
            t.sites_trimmed += 1;
            if odd {
                t.odd_sites.push(group.clone());
            }
        }
    }
    for r in 1..ws.rows_end() {
        if !deleted.contains(&(r + 1)) && clean_str(ws.cell(r, c_service)) == SERVICE_CODE_FROM {
            edits.insert(cell(c_service, r), SERVICE_CODE_TO.to_string());
            t.service_replaced += 1;
        }
    }
    drop(wb);

    if write && (!edits.is_empty() || !deleted.is_empty()) {
        let skipped = rewrite_sheet(pr_report, PR_ITEM, |xml| {
            let (xml, skipped) = set_cells(xml, &edits)?;
            Ok((delete_rows(&xml, &deleted)?, skipped))
        })?;
        if let Some(check) = t.bom.as_mut() {
            check.fixes.retain(|f| !skipped.contains(&f.cell));
            check.skipped = skipped.iter().map(|c| shift_cell(c, &deleted)).collect();
        }
    }
    // Posições finais (depois da exclusão), para o log e o Resumo.txt.
    if let Some(check) = t.bom.as_mut() {
        for f in &mut check.fixes {
            f.cell = shift_cell(&f.cell, &deleted);
        }
        for (c, _) in &mut check.not_found {
            *c = shift_cell(c, &deleted);
        }
    }
    Ok(t)
}

/// Número (Excel) da linha de uma célula ("C12" → 12).
fn cell_row(cell: &str) -> u32 {
    cell.trim_start_matches(|c: char| c.is_ascii_alphabetic()).parse().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oc_da_coluna_a() {
        assert_eq!(site_oc("1000004"), ("1000004".into(), false));
        assert_eq!(site_oc(" FB20261000004 "), ("1000004".into(), false));
        assert_eq!(site_oc("fb202610000040"), ("10000040".into(), false)); // OC de 8 dígitos inteira
        assert_eq!(site_oc("XX1000004"), ("1000004".into(), true)); // regra da macro, com aviso
        assert_eq!(site_oc("FB2026"), ("FB2026".into(), false));
        assert_eq!(site_oc(""), (String::new(), false));
    }

    #[test]
    fn celulas_depois_da_exclusao() {
        let deleted: BTreeSet<u32> = [3, 4, 9].into();
        assert_eq!(shift_cell("C2", &deleted), "C2");
        assert_eq!(shift_cell("C8", &deleted), "C6");
        assert_eq!(shift_cell("AA12", &deleted), "AA9");
        assert_eq!(cell_row("C12"), 12);
    }
}
