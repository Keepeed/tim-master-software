//! Linhas da tabela do email (colunas A-P), datas e OC
//! (porte de `_build_table_rows`, `iso_week_from_date`, `mos_desired_fmt` e
//! `extract_oc_from_du_name` do tms_tool_gui.py).

use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::{Result, anyhow};
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::contacts::SubconEntry;
use crate::e2e_parse::E2eRow;
use crate::excel::py_strip;
use crate::spazio::SpazioLookup;

pub const TABLE_COLUMNS: [&str; 16] = [
    "OC", "DU ID", "Invoice #", "DN", "Site ID", "State", "City", "WEEK", "MOS Desired",
    "Hour Desired", "Contact Name", "Phone", "Subcon Name", "Type Infra", "Holder", "Station_ID",
];

pub const HOUR_DESIRED: &str = "Alinhar com supplier";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRow {
    #[serde(rename = "OC")]
    pub oc: String,
    #[serde(rename = "DU ID")]
    pub du_id: String,
    #[serde(rename = "Invoice #")]
    pub invoice: String,
    #[serde(rename = "DN")]
    pub dn: String,
    #[serde(rename = "Site ID")]
    pub site_id: String,
    #[serde(rename = "State")]
    pub state: String,
    #[serde(rename = "City")]
    pub city: String,
    #[serde(rename = "WEEK")]
    pub week: String,
    #[serde(rename = "MOS Desired")]
    pub mos_desired: String,
    #[serde(rename = "Hour Desired")]
    pub hour_desired: String,
    #[serde(rename = "Contact Name")]
    pub contact_name: String,
    #[serde(rename = "Phone")]
    pub phone: String,
    #[serde(rename = "Subcon Name")]
    pub subcon_name: String,
    #[serde(rename = "Type Infra")]
    pub type_infra: String,
    #[serde(rename = "Holder")]
    pub holder: String,
    #[serde(rename = "Station_ID")]
    pub station_id: String,
}

impl TableRow {
    pub fn get(&self, col: &str) -> &str {
        match col {
            "OC" => &self.oc,
            "DU ID" => &self.du_id,
            "Invoice #" => &self.invoice,
            "DN" => &self.dn,
            "Site ID" => &self.site_id,
            "State" => &self.state,
            "City" => &self.city,
            "WEEK" => &self.week,
            "MOS Desired" => &self.mos_desired,
            "Hour Desired" => &self.hour_desired,
            "Contact Name" => &self.contact_name,
            "Phone" => &self.phone,
            "Subcon Name" => &self.subcon_name,
            "Type Infra" => &self.type_infra,
            "Holder" => &self.holder,
            "Station_ID" => &self.station_id,
            _ => "",
        }
    }
}

/// Data MOS desejada: uma para todas as DUs, ou uma por DU (DU ausente = sem data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MosDesired {
    Single(String),
    PerDu(HashMap<String, String>),
}

impl MosDesired {
    pub fn for_du(&self, du_id: &str) -> &str {
        match self {
            MosDesired::Single(d) => d,
            MosDesired::PerDu(m) => m.get(du_id).map(String::as_str).unwrap_or(""),
        }
    }
}

static DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    // Mesmo regex que o _strptime do Python gera para "%d/%m/%Y".
    Regex::new(r"^(3[01]|[12][0-9]|0[1-9]|[1-9]| [1-9])/(1[0-2]|0[1-9]|[1-9])/([0-9]{4})$").unwrap()
});

/// `datetime.strptime(s.strip(), "%d/%m/%Y")`.
pub fn parse_br_date(s: &str) -> Option<NaiveDate> {
    let caps = DATE_RE.captures(py_strip(s))?;
    let d: u32 = caps[1].trim().parse().ok()?;
    let m: u32 = caps[2].parse().ok()?;
    let y: i32 = caps[3].parse().ok()?;
    if y < 1 {
        return None;
    }
    NaiveDate::from_ymd_opt(y, m, d)
}

fn parse_or_err(s: &str) -> Result<NaiveDate> {
    parse_br_date(s).ok_or_else(|| anyhow!("Data inválida '{}' (use dd/mm/aaaa)", s))
}

/// '02/09/2026' → 'W36'.
pub fn iso_week_from_date(s: &str) -> Result<String> {
    Ok(format!("W{}", parse_or_err(s)?.iso_week().week()))
}

/// Normaliza para dd/mm/aaaa.
pub fn mos_desired_fmt(s: &str) -> Result<String> {
    Ok(parse_or_err(s)?.format("%d/%m/%Y").to_string())
}

static OC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@(\d+)").unwrap());

/// 'SR-ABCD01_KEY@1000006_MAIN_...' → '1000006'.
pub fn extract_oc_from_du_name(du_name: &str) -> String {
    OC_RE.captures(du_name).map(|c| c[1].to_string()).unwrap_or_default()
}

pub fn build_table_rows(
    e2e_rows: &[&E2eRow],
    spazio: &SpazioLookup,
    subcon: &SubconEntry,
    mos: &MosDesired,
) -> Result<Vec<TableRow>> {
    let mut rows = Vec::with_capacity(e2e_rows.len());
    for e2e in e2e_rows {
        let date = mos.for_du(&e2e.du_id);
        let (week, mos_fmt) = if date.is_empty() {
            (String::new(), String::new())
        } else {
            (iso_week_from_date(date)?, mos_desired_fmt(date)?)
        };
        let sp = spazio.get(&e2e.site_id).cloned().unwrap_or_default();
        rows.push(TableRow {
            oc: extract_oc_from_du_name(&e2e.du_name),
            du_id: e2e.du_id.clone(),
            invoice: e2e.invoice.clone(),
            dn: e2e.dn.clone(),
            site_id: e2e.site_id.clone(),
            state: e2e.state.clone(),
            city: e2e.city.clone(),
            week,
            mos_desired: mos_fmt,
            hour_desired: HOUR_DESIRED.to_string(),
            contact_name: subcon.contact_name.clone(),
            phone: subcon.phone.clone(),
            subcon_name: subcon.supplier_short.clone(),
            type_infra: sp.type_infra,
            holder: sp.holder,
            station_id: sp.station_id,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datas_como_strptime() {
        assert_eq!(mos_desired_fmt("1/9/2026").unwrap(), "01/09/2026");
        assert_eq!(mos_desired_fmt("  02/09/2026  ").unwrap(), "02/09/2026");
        assert!(parse_br_date("31-08-2026").is_none());
        assert!(parse_br_date("31/02/2026").is_none());
        assert!(parse_br_date("01/09/26").is_none());
        assert!(parse_br_date("001/09/2026").is_none());
        assert!(parse_br_date("").is_none());
    }

    #[test]
    fn semana_iso_nas_viradas_de_ano() {
        assert_eq!(iso_week_from_date("31/12/2024").unwrap(), "W1");
        assert_eq!(iso_week_from_date("01/01/2027").unwrap(), "W53");
        assert_eq!(iso_week_from_date("02/09/2026").unwrap(), "W36");
    }

    #[test]
    fn oc_do_du_name() {
        assert_eq!(extract_oc_from_du_name("SR-ABCD01_KEY@1000006_MAIN_00A0000000000G_PR"), "1000006");
        assert_eq!(extract_oc_from_du_name("A@1@2"), "1");
        assert_eq!(extract_oc_from_du_name("X@"), "");
        assert_eq!(extract_oc_from_du_name(""), "");
    }
}
