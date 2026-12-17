//! Emissão de PR sobre arquivos reais (tests/fixtures/pr/, fora do git).
//! Sem as fixtures, cada teste avisa e passa, como o golden.rs.
//!
//! - BOM Codes no PR Report real com o MACRO_BOQ (contagens conferidas à mão
//!   e com o Python corrigido), macros preservadas;
//! - tratamento do PR Report igual ao da macro ProcessarWSD rodando no Excel
//!   (tools/gen_macro_golden.py: pr_report_fb.xlsm → pr_report_fb_macro.xlsm);
//! - Template WSD igual ao do Python (tools/gen_pr_golden.py);
//! - histórico: acréscimo e importação dos dois históricos do Python;
//! - emissão completa em modo arquivo (sem navegador), comparada com o
//!   template que o Python gerou na execução real de 29/10 (menos a DU da OC
//!   que a macro exclui).
//!
//! OCs, DUs e códigos dos arquivos reais ficam em `expected.json`, junto com
//! as fixtures (fora do git).

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

use calamine::Data;
use serde_json::Value;
use tms_tool::e2e::{DownloadMode, ExportOptions};
use tms_tool::excel::{Workbook, clean_str};
use tms_tool::log::Logger;
use tms_tool::pr::base::RolloutBase;
use tms_tool::pr::dus::{SupplierInput, validate};
use tms_tool::pr::report::{self, Boq, RemovedGroup};
use tms_tool::pr::{self, PrOptions, Project, Source, history, template};

fn fixture(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("pr").join(name);
    if p.is_file() {
        Some(p)
    } else {
        eprintln!("fixture {name} ausente — teste ignorado.");
        None
    }
}

macro_rules! fixtures {
    ($($name:ident = $file:expr),+ $(,)?) => {
        $(let Some($name) = fixture($file) else { return };)+
    };
}

/// Valores dos arquivos reais conferidos pelos testes (tests/fixtures/pr/expected.json).
#[derive(serde::Deserialize)]
struct Expected {
    /// Trocas OLD→NEW conferidas no PR Report.
    bom_fixes: Vec<(String, String)>,
    /// Activity Code fora do BOQ (o da OC que a macro exclui).
    bom_outside: String,
    /// OCs que têm de estar no PR Item.
    report_ocs: Vec<String>,
    /// OC que a macro exclui e a DU dela.
    removed_oc: String,
    removed_du: String,
    /// Uma linha do export do Rollout.
    rollout_du: String,
    rollout_oc: String,
    rollout_site: String,
    rollout_uf: String,
    rollout_contract: String,
    /// Requester com que o Python gerou o template_python.xlsx.
    requester: String,
}

fn expected() -> Option<Expected> {
    let path = fixture("expected.json")?;
    Some(serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap())
}

macro_rules! expected {
    ($name:ident) => {
        let Some($name) = expected() else { return };
    };
}

/// Todas as células (texto limpo) de uma aba, sem as vazias.
fn cells(path: &Path, sheet: &str) -> BTreeMap<(u32, u32), String> {
    let mut wb = Workbook::open(path).unwrap();
    let ws = wb.sheet(sheet).unwrap();
    let mut out = BTreeMap::new();
    for r in 0..ws.rows_end() {
        for c in 0..ws.cols_end() {
            let v = clean_str(ws.cell(r, c));
            if !v.is_empty() {
                out.insert((r, c), v);
            }
        }
    }
    out
}

/// Compara duas abas mostrando só as células diferentes.
#[track_caller]
fn assert_same_cells(ours: &BTreeMap<(u32, u32), String>, theirs: &BTreeMap<(u32, u32), String>) {
    let keys: std::collections::BTreeSet<_> = ours.keys().chain(theirs.keys()).collect();
    let diff: Vec<String> = keys
        .into_iter()
        .filter(|k| ours.get(k) != theirs.get(k))
        .take(20)
        .map(|k| format!("{}{}: nosso {:?} · esperado {:?}", tms_tool::pr::xlsx::col_letter(k.1), k.0 + 1, ours.get(k), theirs.get(k)))
        .collect();
    assert!(diff.is_empty(), "células diferentes:\n{}", diff.join("\n"));
}

/// Nome → (crc32, tamanho) de cada entrada do pacote.
fn zip_entries(path: &Path) -> HashMap<String, (u32, u64)> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..z.len())
        .map(|i| {
            let f = z.by_index(i).unwrap();
            (f.name().unwrap().to_string(), (f.crc32(), f.size()))
        })
        .collect()
}

fn zip_text(path: &Path, entry: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(entry).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn browser_opts() -> ExportOptions {
    ExportOptions {
        chrome_path: PathBuf::new(),
        profile_dir: PathBuf::new(),
        headless: true,
        username: String::new(),
        password: String::new(),
        download_mode: DownloadMode::default(),
    }
}

#[test]
fn bom_codes_no_pr_report_real() {
    fixtures!(src = "pr_report.xlsm", boq_path = "boq.xlsm");
    expected!(e);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Target PR Report.xlsm");
    std::fs::copy(&src, &file).unwrap();

    let boq = Boq::load(&boq_path).unwrap();
    assert_eq!(boq.sheet, "Sumary"); // o MACRO_BOQ tem a aba com esse nome
    assert_eq!((boq.new_count(), boq.old_count()), (598, 503));

    let mut check = report::check_bom(&file, &boq).unwrap();
    assert_eq!(check.checked, 74);
    assert_eq!(check.already_new, 56);
    assert_eq!(check.fixes.len(), 13);
    assert_eq!(check.not_found.len(), 5);
    let fix = |old: &str| check.fixes.iter().find(|f| f.old == old).map(|f| f.new.clone());
    for (old, new) in &e.bom_fixes {
        assert_eq!(fix(old).as_deref(), Some(new.as_str()), "{old}");
    }
    assert!(check.not_found.iter().any(|(_, c)| *c == e.bom_outside));
    assert!(check.not_found.iter().any(|(_, c)| c == "10001"));

    let before = cells(&file, report::PR_ITEM);
    report::apply_bom(&file, &mut check).unwrap();
    assert!(check.skipped.is_empty());
    assert_eq!(check.fixes.len(), 13);

    // Releitura: tudo o que foi corrigido agora é código novo, sem ".0".
    let again = report::check_bom(&file, &boq).unwrap();
    assert_eq!((again.checked, again.already_new, again.fixes.len(), again.not_found.len()), (74, 69, 0, 5));
    let after = cells(&file, report::PR_ITEM);
    let fixed: HashMap<String, String> = check.fixes.iter().map(|f| (f.cell.clone(), f.new.clone())).collect();
    assert_eq!(before.len(), after.len());
    for ((r, c), v) in &after {
        let cell = format!("{}{}", tms_tool::pr::xlsx::col_letter(*c), r + 1);
        match fixed.get(&cell) {
            Some(new) => assert_eq!(v, new, "{cell}"),
            None => assert_eq!(Some(v), before.get(&(*r, *c)), "{cell} mudou sem ser correção"),
        }
    }

    // O pacote continua o mesmo: macros e demais abas byte a byte.
    let (orig, new) = (zip_entries(&src), zip_entries(&file));
    assert!(new.contains_key("xl/vbaProject.bin"), "macros removidas");
    assert_eq!(orig.keys().collect::<std::collections::BTreeSet<_>>(), new.keys().collect());
    let changed: Vec<&String> = orig.iter().filter(|(k, v)| new[*k] != **v).map(|(k, _)| k).collect();
    assert_eq!(changed, vec!["xl/worksheets/sheet4.xml"]);
    // As outras abas continuam abrindo.
    let mut wb = Workbook::open(&file).unwrap();
    for name in wb.sheet_names() {
        wb.sheet(&name).unwrap();
    }
}

#[test]
fn ocs_do_pr_item() {
    fixtures!(src = "pr_report.xlsm", fb = "pr_report_fb.xlsm");
    expected!(e);
    let ocs = report::pr_item_ocs(&src).unwrap();
    assert_eq!(ocs.len(), 15);
    assert!(e.report_ocs.iter().all(|o| ocs.contains(o)), "{ocs:?}");
    // Busca FB2026: coluna A "FB2026<OC>" — antes virava "2026<OC>".
    assert_eq!(report::pr_item_ocs(&fb).unwrap(), ocs);

    // Busca Fuzzy: Site Names fora dos termos buscados.
    let plain = pr::wsd::search_terms(&ocs, None);
    let fb2026 = pr::wsd::search_terms(&ocs, Some(report::WSD_PREFIX));
    assert!(report::pr_item_unsearched(&src, &plain).unwrap().is_empty());
    assert!(report::pr_item_unsearched(&fb, &fb2026).unwrap().is_empty());
    // Buscou sem o prefixo e vieram as linhas FB2026 (parecidas): todas fora.
    let fora = report::pr_item_unsearched(&fb, &plain).unwrap();
    assert_eq!(fora.len(), 15);
    assert!(fora.contains(&format!("FB2026{}", e.report_ocs[0])), "{fora:?}");
    // Uma OC a menos na busca: só ela fica de fora.
    assert_eq!(report::pr_item_unsearched(&src, &plain[1..]).unwrap(), vec![plain[0].clone()]);
}

/// Pacote igual ao original, menos a aba PR Item; macros presentes.
fn only_pr_item_changed(orig: &Path, new: &Path) {
    let (orig, new) = (zip_entries(orig), zip_entries(new));
    assert!(new.contains_key("xl/vbaProject.bin"), "macros removidas");
    assert_eq!(orig.keys().collect::<std::collections::BTreeSet<_>>(), new.keys().collect());
    let changed: Vec<&String> = orig.iter().filter(|(k, v)| new[*k] != **v).map(|(k, _)| k).collect();
    assert_eq!(changed, vec!["xl/worksheets/sheet4.xml"]);
}

#[test]
fn tratamento_igual_a_macro_no_excel() {
    // Golden: OLD→NEW (openpyxl) e depois a macro ProcessarWSD de verdade no Excel.
    fixtures!(src = "pr_report_fb.xlsm", golden = "pr_report_fb_macro.xlsm", boq_path = "boq.xlsm");
    expected!(e);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Target PR Report.xlsm");
    std::fs::copy(&src, &file).unwrap();
    let boq = Boq::load(&boq_path).unwrap();

    let dry = report::treat(&file, Some(&boq), false).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), std::fs::read(&src).unwrap(), "simulação alterou o arquivo");
    let t = report::treat(&file, Some(&boq), true).unwrap();
    assert_eq!(dry, t);
    assert_eq!(t.removed_ocs(), vec![e.removed_oc.as_str()]);
    assert_eq!((t.rows_before, t.rows_left, t.sites_trimmed, t.service_replaced), (74, 68, 68, 9));
    assert!(t.odd_sites.is_empty(), "{:?}", t.odd_sites);

    assert_same_cells(&cells(&file, report::PR_ITEM), &cells(&golden, report::PR_ITEM));
    only_pr_item_changed(&src, &file);
    // A aba continua legível e sem buracos (dimensão e linhas renumeradas).
    let xml = zip_text(&file, "xl/worksheets/sheet4.xml");
    // (o WSD grava a dimensão começando em A2; só o fim muda)
    let dim = xml.split("<dimension ref=\"").nth(1).and_then(|s| s.split('"').next()).unwrap();
    assert_eq!(dim, "A2:K69");
    let mut wb = Workbook::open(&file).unwrap();
    assert_eq!(wb.sheet(report::PR_ITEM).unwrap().rows_end(), 69);
}

#[test]
fn tratamento_do_pr_report_real() {
    fixtures!(src = "pr_report.xlsm", boq_path = "boq.xlsm");
    expected!(e);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Target PR Report.xlsm");
    std::fs::copy(&src, &file).unwrap();
    let boq = Boq::load(&boq_path).unwrap();
    let before = cells(&file, report::PR_ITEM);

    let t = report::treat(&file, Some(&boq), true).unwrap();
    assert_eq!(t.removed, vec![RemovedGroup { oc: e.removed_oc.clone(), rows: 6, codes: vec![e.bom_outside.clone()] }]);
    assert_eq!((t.rows_before, t.rows_left, t.exempt, t.service_replaced, t.sites_trimmed), (74, 68, 4, 9, 0));
    let bom = t.bom.as_ref().unwrap();
    // 13 trocas no arquivo todo, 3 delas na OC excluída.
    assert_eq!((bom.checked, bom.already_new, bom.fixes.len(), bom.not_found.len()), (74, 56, 10, 0));
    assert!(bom.skipped.is_empty());

    let after = cells(&file, report::PR_ITEM);
    let at = |cell: &str| {
        let split = cell.find(|c: char| c.is_ascii_digit()).unwrap();
        let col = tms_tool::pr::xlsx::col_index(&cell[..split]).unwrap();
        after.get(&(cell[split..].parse::<u32>().unwrap() - 1, col)).cloned().unwrap_or_default()
    };
    for f in &bom.fixes {
        assert_eq!(at(&f.cell), f.new, "{f:?}");
    }
    // Nenhuma linha da OC excluída e nenhum 9222155 sobrou; o resto não mudou.
    assert!(after.iter().all(|((_, c), v)| !(*c == 0 && *v == e.removed_oc)));
    assert!(after.iter().all(|((_, c), v)| !(*c == 9 && v == report::SERVICE_CODE_FROM)));
    let kept: Vec<String> = (0..75).filter_map(|r| before.get(&(r, 3)).filter(|_| before.get(&(r, 0)).is_none_or(|g| *g != e.removed_oc)).cloned()).collect();
    let now: Vec<String> = (0..69).filter_map(|r| after.get(&(r, 3)).cloned()).collect();
    assert_eq!(kept, now, "coluna D (Activity Name) fora de ordem");
    assert_eq!(report::pr_item_ocs(&file).unwrap().len(), 14);
    only_pr_item_changed(&src, &file);

    // Rodar de novo não muda mais nada.
    let again = report::treat(&file, Some(&boq), true).unwrap();
    assert!(again.removed.is_empty() && again.service_replaced == 0, "{again:?}");
    let b = again.bom.as_ref().unwrap();
    assert!(b.fixes.is_empty() && b.not_found.is_empty(), "{b:?}");
    assert_eq!((again.rows_before, again.rows_left), (68, 68));
    assert_eq!(b.already_new + again.exempt, 68);
    assert_eq!(cells(&file, report::PR_ITEM), after);

    // Sem BOQ: só a coluna J (e A) da macro; nenhuma OC sai.
    let plain = dir.path().join("sem_boq.xlsm");
    std::fs::copy(&src, &plain).unwrap();
    let t = report::treat(&plain, None, true).unwrap();
    assert!(t.bom.is_none() && t.removed.is_empty());
    assert_eq!((t.rows_before, t.rows_left, t.service_replaced), (74, 74, 9));
}

#[test]
fn export_com_outro_template_de_colunas_e_erro() {
    // Coluna C = "DU Real ID": o Python tirava as "OCs" dela sem avisar.
    fixtures!(grande = "rollout_grande.xlsx");
    let err = RolloutBase::load(&grande).unwrap_err().to_string();
    assert!(err.contains("Delivery Key"), "{err}");
    assert!(err.contains("template de colunas"), "{err}");
}

#[test]
fn export_do_isdp_le_as_colunas_pelo_cabecalho() {
    fixtures!(src = "rollout_0f354811.xlsx", reuso = "rollout_ac403ab6.xlsx");
    expected!(e);
    let base = RolloutBase::load(&src).unwrap();
    assert!(base.missing.is_empty(), "{:?}", base.missing);
    let r = base.get(&e.rollout_du).expect("DU do export");
    assert_eq!(r.oc, e.rollout_oc);
    assert_eq!(r.site_name, e.rollout_site);
    assert_eq!(r.uf, e.rollout_uf);
    assert_eq!(r.contract, e.rollout_contract);
    // Delivery Key vazio (DUs de Survey/Reuso): sem OC, sem inventar uma.
    let reuso = RolloutBase::load(&reuso).unwrap();
    assert!(!reuso.rows.is_empty() && reuso.rows.iter().all(|r| r.oc.is_empty()));
}

#[test]
fn subtotal_do_export_nao_vira_du() {
    // A linha 2 do export tem =SUBTOTAL(3,A4:A100001) na coluna A.
    fixtures!(src = "rollout_afa252c7.xlsx");
    let base = RolloutBase::load(&src).unwrap();
    let dus: Vec<&String> = base.rows.iter().map(|r| &r.du).collect();
    assert_eq!(dus.len(), 6, "{dus:?}");
    assert!(dus.iter().all(|d| d.len() == 14), "{dus:?}");
}

#[test]
fn template_igual_ao_python() {
    fixtures!(case_path = "template_case.json", golden = "template_python_case.xlsx");
    let case: Value = serde_json::from_slice(&std::fs::read(&case_path).unwrap()).unwrap();
    let Some(rollout) = fixture(case["rollout"].as_str().unwrap()) else { return };
    let inputs: Vec<SupplierInput> = case["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| SupplierInput {
            supplier: b["supplier"].as_str().unwrap().to_string(),
            du_text: b["dus"].as_array().unwrap().iter().map(|d| d.as_str().unwrap()).collect::<Vec<_>>().join("\n"),
        })
        .collect();
    let v = validate(&inputs);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let plan = v.plan.unwrap();
    let base = RolloutBase::load(&rollout).unwrap();
    let rows = template::build_rows(&plan, &base, case["requester"].as_str().unwrap());

    let dir = tempfile::tempdir().unwrap();
    let ours = template::write(dir.path(), &rows).unwrap();
    assert_eq!(cells(&ours, template::SHEET), cells(&golden, template::SHEET));
}

/// Export do Rollout montado a partir de um Template WSD (mesmas DUs/dados).
fn rollout_from_template(template_xlsx: &Path, out: &Path) -> Vec<SupplierInput> {
    let t = cells(template_xlsx, template::SHEET);
    let rows: Vec<Vec<String>> = (4..)
        .map_while(|r| t.get(&(r, 2)).map(|_| (0..8).map(|c| t.get(&(r, c)).cloned().unwrap_or_default()).collect()))
        .collect();
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Site Rollout Plan").unwrap();
    let header = ["DU ID", "Customer Site ID", "Delivery Key", "HW Contract No(SERV)", "Brazil State Name"];
    for (c, h) in header.iter().enumerate() {
        ws.write_string(0, c as u16, *h).unwrap();
    }
    for (i, row) in rows.iter().enumerate() {
        let r = 3 + i as u32; // como o ISDP: linhas 2 e 3 vazias
        let key = format!("KEY@{}_MAIN", row[6]);
        for (c, v) in [&row[2], &row[3], &key, &row[4], &row[1]].iter().enumerate() {
            ws.write_string(r, c as u16, v.as_str()).unwrap();
        }
    }
    wb.save(out).unwrap();

    let mut blocks: Vec<SupplierInput> = Vec::new();
    for row in &rows {
        match blocks.iter_mut().find(|b| b.supplier == row[5]) {
            Some(b) => b.du_text.push_str(&format!("\n{}", row[2])),
            None => blocks.push(SupplierInput { supplier: row[5].clone(), du_text: row[2].clone() }),
        }
    }
    blocks
}

/// Template do Python sem as linhas das DUs `drop` (as de baixo sobem).
fn template_without(golden: &Path, drop: &[&str]) -> BTreeMap<(u32, u32), String> {
    let g = cells(golden, template::SHEET);
    let last = g.keys().map(|k| k.0).max().unwrap_or(0);
    let mut out = BTreeMap::new();
    let mut shift = 0;
    for r in 0..=last {
        if r >= 4 && g.get(&(r, 2)).is_some_and(|du| drop.contains(&du.as_str())) {
            shift += 1;
            continue;
        }
        for ((_, c), v) in g.range((r, 0)..(r + 1, 0)) {
            out.insert((r - shift, *c), v.clone());
        }
    }
    out
}

fn file_mode_opts(out: &Path, boq: PathBuf, rollout: &Path, report: &Path, fb2026: bool, requester: &str) -> PrOptions {
    PrOptions {
        output_dir: out.to_path_buf(),
        boq: Some(boq),
        requester: requester.into(),
        project: Project::Wl,
        fb2026,
        isdp_template: String::new(),
        wsd_url: String::new(),
        rollout: Source::File(rollout.to_path_buf()),
        pr_report: Source::File(report.to_path_buf()),
        browser: browser_opts(),
    }
}

fn capture_log() -> (Logger, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    (Logger::new(move |m| sink.lock().unwrap().push(m)), lines)
}

#[test]
fn emissao_completa_em_modo_arquivo() {
    fixtures!(report_src = "pr_report.xlsm", boq = "boq.xlsm", golden = "template_python.xlsx");
    expected!(e);
    let du_excluida = e.removed_du.as_str();
    let dir = tempfile::tempdir().unwrap();
    let rollout = dir.path().join("export_rollout.xlsx");
    let blocks = rollout_from_template(&golden, &rollout);
    let plan = validate(&blocks).plan.expect("plano válido");
    assert_eq!(plan.dus.len(), 15);

    let out = dir.path().join("PR PO WSD");
    let opts = file_mode_opts(&out, boq, &rollout, &report_src, false, &e.requester);
    let (log, lines) = capture_log();

    let original = std::fs::read(&report_src).unwrap();
    let res = pr::run_blocking(&plan, &opts, &log).unwrap();
    let log_text = lines.lock().unwrap().join("\n");
    assert!(log_text.contains("[6/6]"), "{log_text}");
    let removed_line = format!("🗑️ OC {} excluída (6 linha(s)): fora do BOQ {}", e.removed_oc, e.bom_outside);
    assert!(log_text.contains(&removed_line), "{log_text}");
    assert!(res.missing_dus.is_empty() && res.ocs_missing_in_report.is_empty(), "{res:?}");
    assert!(res.report_unsearched.is_empty(), "{:?}", res.report_unsearched);
    assert_eq!(res.ocs.len(), 15);
    let bom = res.bom.as_ref().unwrap();
    assert_eq!((bom.already_new, bom.fixes.len(), bom.not_found.len()), (56, 10, 0));
    assert_eq!(res.treatment.removed_ocs(), vec![e.removed_oc.as_str()]);
    assert_eq!(res.excluded_dus, vec![du_excluida]);
    assert!(res.warnings.iter().any(|w| w.contains(&e.removed_oc) && w.contains(du_excluida)), "{:?}", res.warnings);

    // Template igual ao da execução real do Python, sem a DU da OC excluída.
    assert_eq!(cells(&res.template, template::SHEET), template_without(&golden, &[du_excluida]));
    // Arquivos de entrada intactos; o PR Report tratado é a cópia da pasta.
    assert_eq!(std::fs::read(&report_src).unwrap(), original);
    assert!(res.pr_report.starts_with(&res.folder));
    assert!(rollout.is_file(), "o export informado pelo usuário não pode ser apagado");
    only_pr_item_changed(&report_src, &res.pr_report);
    assert_eq!(report::pr_item_ocs(&res.pr_report).unwrap().len(), 14);
    // Histórico na raiz da saída: só as DUs do Template.
    assert_eq!(res.history, out.join(history::FILE_NAME));
    let hist = history::read_rows(&res.history).unwrap();
    assert_eq!(hist.len(), 14);
    assert!(hist.iter().all(|r| r[1] == "56A0NSV" && r[2] == e.requester));
    let resumo = std::fs::read_to_string(&res.summary_file).unwrap();
    let removed_part = format!("OC {} excluída (6 linhas)", e.removed_oc);
    for part in ["10 trocados OLD→NEW", "4 com 10001", "68/74 linhas", "9 9222155→9999900", &removed_part, du_excluida] {
        assert!(resumo.contains(part), "{part:?} fora do Resumo:\n{resumo}");
    }

    // Segunda execução no mesmo dia: pasta .1 e histórico acumulado.
    let res2 = pr::run_blocking(&plan, &opts, &log).unwrap();
    assert_ne!(res2.folder, res.folder);
    assert!(res2.folder.file_name().unwrap().to_string_lossy().ends_with(".1"));
    assert_eq!(history::read_rows(&res2.history).unwrap().len(), 28);
    // O histórico continua com a mesma aba/cabeçalho.
    let head = cells(&res2.history, history::SHEET);
    assert_eq!(head.get(&(0, 0)).map(String::as_str), Some("Data/Hora"));
}

#[test]
fn emissao_fb2026_em_modo_arquivo() {
    // Coluna A com o prefixo da busca: as OCs têm de bater na conferência do
    // passo 3 e a coluna A sai só com a OC, como na macro.
    fixtures!(report_src = "pr_report_fb.xlsm", boq = "boq.xlsm", golden = "template_python.xlsx", by_excel = "pr_report_fb_macro.xlsm");
    expected!(e);
    let dir = tempfile::tempdir().unwrap();
    let rollout = dir.path().join("export_rollout.xlsx");
    let plan = validate(&rollout_from_template(&golden, &rollout)).plan.unwrap();
    let opts = file_mode_opts(&dir.path().join("saida"), boq, &rollout, &report_src, true, &e.requester);
    let (log, _) = capture_log();

    let res = pr::run_blocking(&plan, &opts, &log).unwrap();
    assert!(res.ocs_missing_in_report.is_empty(), "{:?}", res.ocs_missing_in_report);
    assert!(res.report_unsearched.is_empty(), "{:?}", res.report_unsearched);
    assert_eq!(res.excluded_dus, vec![e.removed_du.as_str()]);
    assert_eq!(res.treatment.sites_trimmed, 68);
    assert_same_cells(&cells(&res.pr_report, report::PR_ITEM), &cells(&by_excel, report::PR_ITEM));
    assert_eq!(cells(&res.template, template::SHEET), template_without(&golden, &[e.removed_du.as_str()]));
    let resumo = std::fs::read_to_string(&res.summary_file).unwrap();
    assert!(resumo.contains("FB2026:    sim"), "{resumo}");
}

#[test]
fn todas_as_ocs_excluidas_nao_gera_template() {
    // Só a DU da OC excluída: nada sobra, e a execução para com mensagem clara.
    fixtures!(report_src = "pr_report.xlsm", boq = "boq.xlsm", golden = "template_python.xlsx");
    expected!(e);
    let dir = tempfile::tempdir().unwrap();
    let rollout = dir.path().join("export_rollout.xlsx");
    let blocks = rollout_from_template(&golden, &rollout);
    let supplier = blocks.iter().find(|b| b.du_text.contains(&e.removed_du)).unwrap().supplier.clone();
    let plan = validate(&[SupplierInput { supplier, du_text: e.removed_du.clone() }]).plan.unwrap();
    let out = dir.path().join("saida");
    let opts = file_mode_opts(&out, boq, &rollout, &report_src, false, &e.requester);
    let (log, _) = capture_log();
    let err = pr::run_blocking(&plan, &opts, &log).unwrap_err().to_string();
    assert!(err.contains("Nenhuma DU sobrou"), "{err}");
    assert!(!out.join(history::FILE_NAME).exists(), "histórico gravado sem Template");
}

#[test]
fn pr_report_de_outra_busca_e_rejeitado() {
    fixtures!(report_src = "pr_report.xlsm", rollout = "rollout_afa252c7.xlsx");
    let base = RolloutBase::load(&rollout).unwrap();
    let dus: Vec<String> = base.rows.iter().map(|r| r.du.clone()).collect();
    let plan = validate(&[SupplierInput { supplier: "X".into(), du_text: dus.join(" ") }]).plan.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let opts = PrOptions {
        output_dir: dir.path().to_path_buf(),
        boq: None,
        requester: "x00000000".into(),
        project: Project::Wl,
        fb2026: false,
        isdp_template: String::new(),
        wsd_url: String::new(),
        rollout: Source::File(rollout),
        pr_report: Source::File(report_src),
        browser: browser_opts(),
    };
    let err = pr::run_blocking(&plan, &opts, &Logger::silent()).unwrap_err().to_string();
    assert!(err.contains("nenhuma das OCs"), "{err}");
    // Nada de histórico para uma emissão que falhou.
    assert!(!dir.path().join(history::FILE_NAME).exists());
}

#[test]
fn historico_importa_os_dois_do_python() {
    fixtures!(raiz = "historico_raiz.xlsx", dist = "historico_dist.xlsx");
    let dir = tempfile::tempdir().unwrap();
    let a = history::read_rows(&raiz).unwrap();
    let b = history::read_rows(&dist).unwrap();
    let mut all: Vec<Vec<String>> = a.iter().chain(&b).cloned().collect();
    all.sort();
    all.dedup();

    let n = history::import(dir.path(), &[raiz.clone(), dist.clone()]).unwrap();
    assert_eq!(n, all.len());
    let merged = history::read_rows(&history::path_in(dir.path())).unwrap();
    assert_eq!(merged.len(), all.len());
    assert!(merged.windows(2).all(|w| w[0][0] <= w[1][0]), "fora de ordem");
    // Importar de novo não duplica.
    assert_eq!(history::import(dir.path(), &[raiz, dist]).unwrap(), 0);

    // Acréscimo num histórico existente mantém o resto do arquivo.
    let path = history::path_in(dir.path());
    let before = zip_entries(&path);
    let extra = vec![vec!["2026-12-14 10:00:00".to_string(), "56A0R8B".into(), "x00000000".into()]];
    history::append(dir.path(), &extra).unwrap();
    let rows = history::read_rows(&path).unwrap();
    assert_eq!(rows.len(), all.len() + 1);
    assert_eq!(rows.last().unwrap()[1], "56A0R8B");
    let after = zip_entries(&path);
    let changed: Vec<&String> = before.iter().filter(|(k, v)| after[*k] != **v).map(|(k, _)| k).collect();
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert!(zip_text(&path, changed[0]).contains("2026-12-14 10:00:00"));
}

#[test]
fn celulas_numericas_continuam_numero() {
    // O PR Report guarda BOM Codes como texto (inlineStr); um arquivo com
    // número na célula continua com número depois da troca.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("n.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(report::PR_ITEM).unwrap();
    ws.write_string(0, 2, "Activity Code").unwrap();
    ws.write_number(1, 2, 8800000003.0).unwrap();
    wb.save(&path).unwrap();
    let edits = HashMap::from([("C2".to_string(), "8800000004".to_string())]);
    tms_tool::pr::xlsx::rewrite_sheet(&path, report::PR_ITEM, |xml| tms_tool::pr::xlsx::set_cells(xml, &edits)).unwrap();
    let mut wb = Workbook::open(&path).unwrap();
    let ws = wb.sheet(report::PR_ITEM).unwrap();
    assert!(matches!(ws.cell(1, 2), Data::Float(f) if *f == 8800000004.0), "{:?}", ws.cell(1, 2));
}
