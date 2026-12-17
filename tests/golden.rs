//! Paridade com a versão Python: compara o que o Rust produz com
//! tests/golden/golden.json, gerado por tools/gen_golden.py a partir das
//! funções reais do tms_tool_gui.py e das planilhas em tests/fixtures/.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

use tms_tool::contacts::{Contacts, EmailContact, Resolved, SubconEntry};
use tms_tool::e2e_parse::{E2eRow, parse_e2e};
use tms_tool::email::Email;
use tms_tool::log::Logger;
use tms_tool::pipeline::{Task, TaskOutcome, assemble, resolve_tasks};
use tms_tool::spazio::{SpazioEntry, SpazioLookup, load_spazio};
use tms_tool::table::{TableRow, extract_oc_from_du_name, iso_week_from_date, mos_desired_fmt};

fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn golden() -> Option<&'static Value> {
    static G: OnceLock<Option<Value>> = OnceLock::new();
    G.get_or_init(|| {
        let path = tests_dir().join("golden").join("golden.json");
        match std::fs::read(&path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).expect("golden.json inválido")),
            Err(_) => {
                eprintln!("golden.json ausente — rode tools/gen_golden.py. Teste ignorado.");
                None
            }
        }
    })
    .as_ref()
}

fn contacts() -> &'static Contacts {
    static C: OnceLock<Contacts> = OnceLock::new();
    C.get_or_init(|| Contacts::load(&tests_dir().join("fixtures").join("Contatos_MOS.xlsx")).unwrap())
}

fn spazio() -> &'static SpazioLookup {
    static S: OnceLock<SpazioLookup> = OnceLock::new();
    S.get_or_init(|| {
        let name = golden().unwrap()["spazio_file"].as_str().unwrap();
        load_spazio(&tests_dir().join("fixtures").join(name)).unwrap()
    })
}

fn from<T: for<'de> Deserialize<'de>>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}

#[test]
fn contatos() {
    let Some(g) = golden() else { return };
    let c = contacts();
    let expected: HashMap<String, SubconEntry> = from(&g["contacts"]["subcon_dict"]);
    let got: HashMap<String, SubconEntry> = c.subcon.iter().cloned().collect();
    assert_eq!(got, expected);
    let expected: HashMap<String, EmailContact> = from(&g["contacts"]["email_contacts"]);
    assert_eq!(c.email_contacts, expected);
    let expected: HashMap<String, String> = from(&g["contacts"]["common_config"]);
    assert_eq!(c.common_config, expected);
}

#[test]
fn resolve_supplier() {
    let Some(g) = golden() else { return };
    let c = contacts();
    for case in g["resolve_supplier"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let got = c.resolve(input);
        if case["error"].as_bool().unwrap() {
            assert!(matches!(got, Resolved::Ambiguous(_)), "'{input}': esperado ambíguo, veio {got:?}");
        } else {
            match (case["result"].as_str(), got) {
                (Some(full), Resolved::Found(e)) => assert_eq!(e.supplier_full, full, "'{input}'"),
                (None, Resolved::NotFound) => {}
                (exp, got) => panic!("'{input}': esperado {exp:?}, veio {got:?}"),
            }
        }
    }
}

#[test]
fn datas() {
    let Some(g) = golden() else { return };
    for case in g["dates"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        if case.get("error").is_some() {
            assert!(iso_week_from_date(input).is_err(), "'{input}' deveria falhar");
        } else {
            assert_eq!(iso_week_from_date(input).unwrap(), case["week"].as_str().unwrap(), "'{input}'");
            assert_eq!(mos_desired_fmt(input).unwrap(), case["fmt"].as_str().unwrap(), "'{input}'");
        }
    }
}

#[test]
fn oc() {
    let Some(g) = golden() else { return };
    for case in g["oc"].as_array().unwrap() {
        let name = case["du_name"].as_str().unwrap();
        assert_eq!(extract_oc_from_du_name(name), case["oc"].as_str().unwrap(), "'{name}'");
    }
}

#[test]
fn spazio_lookup() {
    let Some(g) = golden() else { return };
    let s = spazio();
    assert_eq!(s.len() as u64, g["spazio"]["count"].as_u64().unwrap());
    for (site, entry) in g["spazio"]["entries"].as_object().unwrap() {
        let expected: Option<SpazioEntry> = from(entry);
        assert_eq!(s.get(site), expected.as_ref(), "site {site}");
    }
}

#[derive(Deserialize)]
struct GoldenResult {
    supplier: String,
    skipped: bool,
    table_rows: Option<Vec<TableRow>>,
    email: Option<Email>,
}

#[test]
fn exports_tabelas_e_emails() {
    let Some(g) = golden() else { return };
    let mut checked_emails = 0;
    for export in g["exports"].as_array().unwrap() {
        let file = export["file"].as_str().unwrap();
        let path = tests_dir().join("fixtures").join(file);
        let parsed = parse_e2e(&path);
        if export["error"].is_string() {
            assert!(parsed.is_err(), "{file}: esperado erro de parse");
            continue;
        }
        let rows = parsed.unwrap_or_else(|e| panic!("{file}: {e:#}"));
        let expected_rows: Vec<E2eRow> = from(&export["rows"]);
        assert_eq!(rows, expected_rows, "{file}: linhas do export");

        for scenario in export["scenarios"].as_array().unwrap() {
            let name = scenario["name"].as_str().unwrap();
            let tasks: Vec<Task> = from(&scenario["tasks"]);
            let expected: Vec<GoldenResult> = from(&scenario["results"]);
            let resolved = resolve_tasks(&tasks, contacts()).unwrap();
            let got = assemble(&resolved, contacts(), &rows, spazio(), &Logger::silent()).unwrap();
            assert_eq!(got.len(), expected.len());
            for (got, exp) in got.iter().zip(&expected) {
                let ctx = format!("{file} / {name} / {}", exp.supplier);
                match got {
                    TaskOutcome::Skipped { .. } => assert!(exp.skipped, "{ctx}: Rust pulou, Python não"),
                    TaskOutcome::Built { rows, email, .. } => {
                        assert!(!exp.skipped, "{ctx}: Python pulou, Rust não");
                        assert_eq!(rows, exp.table_rows.as_ref().unwrap(), "{ctx}: tabela");
                        let e = exp.email.as_ref().unwrap();
                        assert_eq!(email.subject, e.subject, "{ctx}: subject");
                        assert_eq!(email.to, e.to, "{ctx}: to");
                        assert_eq!(email.cc, e.cc, "{ctx}: cc");
                        assert_eq!(email.body, e.body, "{ctx}: body");
                        checked_emails += 1;
                    }
                }
            }
        }
    }
    assert!(checked_emails > 0, "nenhum email comparado");
    eprintln!("{checked_emails} emails idênticos ao Python");
}
