//! Export do Rollout (ISDP), aba "Site Rollout Plan": dados de cada DU para o
//! Template WSD e a OC (Delivery Key) para a busca no WSD.
//! Porte de `_carregar_mapa_rollout` (core/template_wsd.py) e do passo 3/4 do
//! emitir_pr.py.
//!
//! Diferença intencional: as colunas são achadas só pelo cabeçalho. O Python
//! caía para letras fixas (CT, CS, C...) quando não achava o nome, e o export
//! depende do template de colunas escolhido no ISDP: com outro template a
//! coluna C é "DU Real ID" e as OCs saíam erradas sem aviso. Aqui a falta de
//! DU ID ou Delivery Key é erro; as demais viram aviso e ficam vazias.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};

use super::dus::oc_from_key;
use crate::excel::{Workbook, clean_num, clean_str};

pub const SHEET: &str = "Site Rollout Plan";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RolloutRow {
    pub du: String,
    pub uf: String,
    pub site_name: String,
    pub contract: String,
    pub delivery_key: String,
    /// Dígitos da OC tirados do Delivery Key (vazio se não houver).
    pub oc: String,
}

struct Column {
    label: &'static str,
    names: &'static [&'static str],
    required: bool,
}

const DU: Column = Column {
    label: "DU ID",
    names: &["du id", "du", "du number", "delivery unit id", "delivery unit"],
    required: true,
};
const UF: Column = Column { label: "Brazil State Name", names: &["brazil state name"], required: false };
const SITE: Column = Column { label: "Customer Site ID", names: &["customer site id"], required: false };
const CONTRACT: Column =
    Column { label: "HW Contract No(SERV)", names: &["hw contract no(serv)", "hw contract no (serv)"], required: false };
const KEY: Column = Column { label: "Delivery Key", names: &["delivery key"], required: true };

/// Cabeçalho igual a um dos nomes (na ordem dos nomes); senão, o primeiro
/// cabeçalho que começa com um deles (como o `_obter_indice_coluna`).
fn find_column(headers: &[String], names: &[&str]) -> Option<usize> {
    for n in names {
        if let Some(i) = headers.iter().position(|h| h == n) {
            return Some(i);
        }
    }
    headers.iter().position(|h| names.iter().any(|n| h.starts_with(n)))
}

#[derive(Debug, Default)]
pub struct RolloutBase {
    pub rows: Vec<RolloutRow>,
    by_du: HashMap<String, usize>,
    /// Colunas opcionais ausentes (os campos ficam vazios no template).
    pub missing: Vec<&'static str>,
}

impl RolloutBase {
    pub fn load(path: &Path) -> Result<Self> {
        let mut wb = Workbook::open(path)?;
        let ws = wb.sheet(SHEET)?;
        let headers: Vec<String> = (0..ws.cols_end()).map(|c| clean_str(ws.cell(0, c)).to_lowercase()).collect();

        let mut idx = HashMap::new();
        let mut missing_required = Vec::new();
        let mut base = RolloutBase::default();
        for col in [&DU, &UF, &SITE, &CONTRACT, &KEY] {
            match find_column(&headers, col.names) {
                Some(i) => {
                    idx.insert(col.label, i as u32);
                }
                None if col.required => missing_required.push(col.label),
                None => base.missing.push(col.label),
            }
        }
        if !missing_required.is_empty() {
            bail!(
                "O export do Rollout não tem a(s) coluna(s) {} na aba '{SHEET}'. \
                 O export segue o template de colunas selecionado no ISDP: escolha um template que inclua essas colunas.",
                missing_required.join(", ")
            );
        }

        let get = |r: u32, label: &str| idx.get(label).map(|&c| clean_str(ws.cell(r, c))).unwrap_or_default();
        for r in 1..ws.rows_end() {
            let du = clean_num(ws.cell(r, idx[DU.label]));
            if du.is_empty() || du.eq_ignore_ascii_case("nan") {
                continue;
            }
            let delivery_key = get(r, KEY.label);
            let row = RolloutRow {
                oc: oc_from_key(&delivery_key).unwrap_or_default(),
                du: du.clone(),
                uf: get(r, UF.label),
                site_name: get(r, SITE.label),
                contract: get(r, CONTRACT.label),
                delivery_key,
            };
            // DU repetida: vale a última linha (como o dict do Python).
            match base.by_du.get(&du) {
                Some(&i) => base.rows[i] = row,
                None => {
                    base.by_du.insert(du, base.rows.len());
                    base.rows.push(row);
                }
            }
        }
        Ok(base)
    }

    pub fn get(&self, du: &str) -> Option<&RolloutRow> {
        self.by_du.get(du).map(|&i| &self.rows[i])
    }

    pub fn contains(&self, du: &str) -> bool {
        self.by_du.contains_key(du)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colunas_pelo_cabecalho() {
        let h: Vec<String> = ["du id", "customer site id", "delivery key", "du real id"].map(String::from).into();
        assert_eq!(find_column(&h, DU.names), Some(0));
        assert_eq!(find_column(&h, KEY.names), Some(2));
        let h2: Vec<String> = ["du real id", "x"].map(String::from).into();
        assert_eq!(find_column(&h2, DU.names), Some(0)); // começa com "du"
        assert_eq!(find_column(&h2, KEY.names), None);
    }
}
