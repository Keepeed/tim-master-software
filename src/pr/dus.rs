//! DUs e OCs do Emitir PR (porte de core/du_utils.py e core/oc_utils.py) e a
//! validação dos blocos de supplier antes de abrir o navegador.
//!
//! Diferenças intencionais em relação ao Python:
//! - sequência de dígitos com tamanho diferente de 14 não vira DU (o Python
//!   pegava os 14 primeiros dígitos de uma sequência maior sem avisar) e
//!   aparece como aviso;
//! - o mesmo supplier em dois blocos soma as DUs (o Python ficava só com o
//!   último bloco);
//! - a mesma DU em dois suppliers é erro (o Python ficava com o último).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());
static SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s,;]+").unwrap());
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,2}/\d{1,2}/\d{2,4}$").unwrap());

pub const DU_LEN: usize = 14;
/// OCs têm pelo menos 6 dígitos (regra do emitir_pr.py).
pub const OC_MIN_LEN: usize = 6;

/// DUs do texto (14 dígitos), sem repetição, na ordem em que aparecem.
pub fn find_dus(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    DIGITS
        .find_iter(text)
        .map(|m| m.as_str())
        .filter(|d| d.len() == DU_LEN && seen.insert(*d))
        .map(String::from)
        .collect()
}

/// Análise de um bloco para a tela: quantas DUs, repetidas e trechos ignorados.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockCheck {
    pub dus: Vec<String>,
    pub repeated: usize,
    /// Trechos que não são DU (ex.: 13 dígitos, texto solto).
    pub ignored: Vec<String>,
}

pub fn check_block(text: &str) -> BlockCheck {
    let mut c = BlockCheck::default();
    let mut seen = HashSet::new();
    for token in SEP.split(text).filter(|t| !t.is_empty()) {
        if DATE.is_match(token) {
            continue; // data colada junto (ex.: da aba de MOS): só ignora
        }
        let runs: Vec<&str> = DIGITS.find_iter(token).map(|m| m.as_str()).collect();
        let mut any = false;
        for d in &runs {
            if d.len() == DU_LEN {
                any = true;
                if seen.insert(d.to_string()) {
                    c.dus.push(d.to_string());
                } else {
                    c.repeated += 1;
                }
            }
        }
        // Sem DU, ou com uma sequência longa que parece DU mal colada.
        if !any || runs.iter().any(|d| d.len() != DU_LEN && d.len() >= 10) {
            c.ignored.push(token.to_string());
        }
    }
    c
}

/// Um bloco da tela: supplier + texto colado com as DUs.
#[derive(Debug, Clone, Default)]
pub struct SupplierInput {
    pub supplier: String,
    pub du_text: String,
}

/// DUs prontas para a execução.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Supplier → DUs, na ordem dos blocos (blocos do mesmo supplier somados).
    pub suppliers: Vec<(String, Vec<String>)>,
    /// Todas as DUs, sem repetição, na ordem dos blocos.
    pub dus: Vec<String>,
    pub du_supplier: HashMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct Validation {
    pub plan: Option<Plan>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn validate(inputs: &[SupplierInput]) -> Validation {
    let mut v = Validation::default();
    let mut plan = Plan::default();
    if inputs.is_empty() {
        v.errors.push("Nenhum bloco de supplier.".into());
    }
    for (i, b) in inputs.iter().enumerate() {
        let n = i + 1;
        let supplier = b.supplier.trim();
        let check = check_block(&b.du_text);
        if supplier.is_empty() {
            v.errors.push(format!("Bloco {n}: escolha o supplier."));
        }
        if check.dus.is_empty() {
            v.errors.push(format!("Bloco {n}: nenhuma DU válida (14 dígitos)."));
        }
        if check.repeated > 0 {
            v.warnings.push(format!("Bloco {n}: {} DU(s) repetida(s) — usadas uma vez só.", check.repeated));
        }
        if !check.ignored.is_empty() {
            v.warnings.push(format!("Bloco {n}: ignorado(s) por não ser DU: {}", preview(&check.ignored)));
        }
        if supplier.is_empty() {
            continue;
        }
        let slot = match plan.suppliers.iter().position(|(s, _)| s == supplier) {
            Some(p) => {
                v.warnings.push(format!("Bloco {n}: '{supplier}' já apareceu antes — as DUs foram somadas."));
                p
            }
            None => {
                plan.suppliers.push((supplier.to_string(), Vec::new()));
                plan.suppliers.len() - 1
            }
        };
        for du in check.dus {
            match plan.du_supplier.get(&du) {
                Some(other) if other != supplier => {
                    v.errors.push(format!("DU {du} está em dois suppliers: '{other}' e '{supplier}'."));
                }
                Some(_) => {}
                None => {
                    plan.du_supplier.insert(du.clone(), supplier.to_string());
                    plan.dus.push(du.clone());
                    plan.suppliers[slot].1.push(du);
                }
            }
        }
    }
    if v.errors.is_empty() {
        v.plan = Some(plan);
    }
    v
}

fn preview(items: &[String]) -> String {
    let shown: Vec<&str> = items.iter().take(5).map(String::as_str).collect();
    let more = items.len().saturating_sub(shown.len());
    if more > 0 { format!("{} … (+{more})", shown.join(", ")) } else { shown.join(", ") }
}

/// OC a partir do "Delivery Key" do Rollout ('KEY@1000001_MAIN' → '1000001').
/// Sem '@', vale a primeira sequência com 6 dígitos ou mais. O Python juntava
/// todos os dígitos da célula ('KEY@1000001_MAIN2' viraria '10000012').
pub fn oc_from_key(key: &str) -> Option<String> {
    let at = crate::table::extract_oc_from_du_name(key);
    if at.len() >= OC_MIN_LEN {
        return Some(at);
    }
    DIGITS.find_iter(key).map(|m| m.as_str()).find(|d| d.len() >= OC_MIN_LEN).map(String::from)
}

/// Lista sem repetição, na ordem.
pub fn unique<'a>(items: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items.into_iter().filter(|s| !s.is_empty() && seen.insert(s.as_str())).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inp(s: &str, t: &str) -> SupplierInput {
        SupplierInput { supplier: s.into(), du_text: t.into() }
    }

    #[test]
    fn dus_como_o_python() {
        // mesmo exemplo do core/du_utils.py
        let t = "12345678901234, 12345678901235\n12345678901234 12345678901236,12345678901235";
        assert_eq!(find_dus(t), ["12345678901234", "12345678901235", "12345678901236"]);
        assert!(find_dus("abc 123").is_empty());
    }

    #[test]
    fn sequencia_com_tamanho_errado_nao_vira_du() {
        let c = check_block("202601010000011\n2026010100000\n20260101000001 01/09/2026\nabc");
        assert_eq!(c.dus, ["20260101000001"]);
        assert_eq!(c.ignored, ["202601010000011", "2026010100000", "abc"]);
        assert_eq!(find_dus("202601010000011"), Vec::<String>::new());
    }

    #[test]
    fn repetidas_no_bloco() {
        let c = check_block("20260101000001 20260101000001;20260101000002");
        assert_eq!(c.dus.len(), 2);
        assert_eq!(c.repeated, 1);
    }

    #[test]
    fn mesmo_supplier_em_dois_blocos_soma() {
        let v = validate(&[inp("A", "20260101000001"), inp("B", "20260101000002"), inp("A", "20260101000003")]);
        let p = v.plan.unwrap();
        assert_eq!(p.suppliers, [
            ("A".to_string(), vec!["20260101000001".to_string(), "20260101000003".to_string()]),
            ("B".to_string(), vec!["20260101000002".to_string()]),
        ]);
        assert_eq!(p.dus, ["20260101000001", "20260101000002", "20260101000003"]);
        assert!(v.warnings.iter().any(|w| w.contains("somadas")));
    }

    #[test]
    fn du_em_dois_suppliers_e_erro() {
        let v = validate(&[inp("A", "20260101000001"), inp("B", "20260101000001")]);
        assert!(v.plan.is_none());
        assert!(v.errors[0].contains("dois suppliers"));
    }

    #[test]
    fn blocos_incompletos() {
        let v = validate(&[inp("", "20260101000001"), inp("B", "nada")]);
        assert_eq!(v.errors.len(), 2);
        assert!(validate(&[]).plan.is_none());
    }

    #[test]
    fn oc_do_delivery_key() {
        assert_eq!(oc_from_key("KEY@1000001_MAIN").as_deref(), Some("1000001"));
        assert_eq!(oc_from_key("KEY@1000001_MAIN2").as_deref(), Some("1000001"));
        assert_eq!(oc_from_key("1000002").as_deref(), Some("1000002"));
        assert_eq!(oc_from_key("FB2026-1000002").as_deref(), Some("1000002"));
        assert_eq!(oc_from_key("KEY@12_MAIN"), None);
        assert_eq!(oc_from_key(""), None);
    }
}
