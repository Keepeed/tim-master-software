//! Planilha Contatos_MOS.xlsx (abas Subcon_Dictionary, Email_Contacts,
//! Common_Config) e resolução do supplier pelo nome digitado.
//! Porte de `load_contacts` e `resolve_supplier` do tms_tool_gui.py.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::excel::{Workbook, clean_str, is_falsy};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubconEntry {
    pub supplier_full: String,
    pub supplier_short: String,
    pub contact_name: String,
    pub phone: String,
    pub supplier_email: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailContact {
    pub to: String,
    pub cc: String,
}

#[derive(Debug, Clone, Default)]
pub struct Contacts {
    /// Chave = supplier_full em minúsculas. Mantém a ordem de inserção de um
    /// dict do Python (chave repetida troca o valor e mantém a posição).
    pub subcon: Vec<(String, SubconEntry)>,
    pub email_contacts: HashMap<String, EmailContact>,
    pub common_config: HashMap<String, String>,
    /// Nomes da coluna A de Subcon_Dictionary, sem repetição, para o dropdown.
    pub supplier_options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved<'a> {
    Found(&'a SubconEntry),
    NotFound,
    /// Mais de um supplier casou por nome parcial (lista de supplier_short).
    Ambiguous(Vec<String>),
}

impl Contacts {
    pub fn load(path: &Path) -> Result<Self> {
        let mut wb = Workbook::open(path)?;
        let mut c = Contacts::default();

        let ws = wb.sheet("Subcon_Dictionary")?;
        for r in 1..ws.rows_end() {
            if is_falsy(ws.cell(r, 0)) {
                continue;
            }
            let full = clean_str(ws.cell(r, 0));
            let entry = SubconEntry {
                supplier_full: full.clone(),
                supplier_short: clean_str(ws.cell(r, 1)),
                contact_name: clean_str(ws.cell(r, 2)),
                phone: clean_str(ws.cell(r, 3)),
                supplier_email: clean_str(ws.cell(r, 4)),
            };
            let key = full.to_lowercase();
            match c.subcon.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = entry,
                None => c.subcon.push((key, entry)),
            }
            if !full.is_empty() && !c.supplier_options.contains(&full) {
                c.supplier_options.push(full);
            }
        }

        let ws = wb.sheet("Email_Contacts")?;
        for r in 1..ws.rows_end() {
            if is_falsy(ws.cell(r, 0)) {
                continue;
            }
            c.email_contacts.insert(
                clean_str(ws.cell(r, 0)).to_lowercase(),
                EmailContact { to: clean_str(ws.cell(r, 1)), cc: clean_str(ws.cell(r, 2)) },
            );
        }

        let ws = wb.sheet("Common_Config")?;
        for r in 1..ws.rows_end() {
            if is_falsy(ws.cell(r, 0)) {
                continue;
            }
            let value = if is_falsy(ws.cell(r, 1)) { String::new() } else { clean_str(ws.cell(r, 1)) };
            c.common_config.insert(clean_str(ws.cell(r, 0)), value);
        }

        Ok(c)
    }

    pub fn config(&self, key: &str) -> &str {
        self.common_config.get(key).map(String::as_str).unwrap_or("")
    }

    /// Ordem: chave exata → Supplier_Short exato → parcial único (contém / está contido).
    pub fn resolve(&self, supplier_name: &str) -> Resolved<'_> {
        let key = crate::excel::py_strip(supplier_name).to_lowercase();

        if let Some((_, v)) = self.subcon.iter().find(|(k, _)| *k == key) {
            return Resolved::Found(v);
        }
        if let Some((_, v)) =
            self.subcon.iter().find(|(_, v)| crate::excel::py_strip(&v.supplier_short).to_lowercase() == key)
        {
            return Resolved::Found(v);
        }
        let candidates: Vec<&(String, SubconEntry)> =
            self.subcon.iter().filter(|(k, _)| k.contains(&key) || key.contains(k.as_str())).collect();
        match candidates.len() {
            0 => Resolved::NotFound,
            1 => Resolved::Found(&candidates[0].1),
            _ => Resolved::Ambiguous(candidates.iter().map(|(_, v)| v.supplier_short.clone()).collect()),
        }
    }

    /// Destinatários extras da aba Email_Contacts, buscados pelo supplier já
    /// resolvido (o Python buscava pelo texto digitado e perdia o To/CC).
    pub fn email_contact_for(&self, entry: &SubconEntry) -> EmailContact {
        let key = crate::excel::py_strip(&entry.supplier_full).to_lowercase();
        self.email_contacts.get(&key).cloned().unwrap_or_default()
    }
}
