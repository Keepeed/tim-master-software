//! Orquestração do pipeline (porte de `run_pipeline` do tms_tool_gui.py).
//!
//! Ordem: validar tudo → export E2E direto na pasta datada → ler export →
//! Spazio → tabelas e emails → ISDP (milestones + print) → Outlook. Erros de
//! digitação aparecem antes de abrir o navegador. O Chrome do export é o mesmo
//! do ISDP (os cookies do W3 não sobrevivem ao fechar o Chrome).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::{Paths, dated_folder};
use crate::contacts::{Contacts, EmailContact, Resolved, SubconEntry};
use crate::e2e::{ExportOptions, Session, download::check_xlsx};
use crate::e2e_parse::{E2eRow, parse_e2e};
use crate::email::{Email, compose_email};
use crate::log::Logger;
use crate::outlook::{ComApartment, Outlook};
use crate::spazio::{SpazioLookup, load_spazio};
use crate::table::{MosDesired, TableRow, build_table_rows, parse_br_date};

#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Baixar o export pelo navegador (ignorado se `e2e_file` for informado).
    pub auto_export: bool,
    /// Usar um export já baixado em vez de exportar.
    pub e2e_file: Option<PathBuf>,
    pub export: ExportOptions,
    /// Pular a exibição e salvar direto como .msg.
    pub save_msg: bool,
    /// Passo ISDP (None = pular).
    pub isdp: Option<crate::isdp::Mode>,
}

pub fn run_pipeline(tasks: &[Task], paths: &Paths, opts: &RunOptions, log: &Logger) -> Result<Vec<Email>> {
    let rt = crate::e2e::runtime()?;
    let mut browser: Option<Session> = None;
    let result = run_steps(&rt, &mut browser, tasks, paths, opts, log);
    if let Some(mut s) = browser.take() {
        rt.block_on(s.shutdown());
    }
    result
}

fn run_steps(
    rt: &tokio::runtime::Runtime,
    browser: &mut Option<Session>,
    tasks: &[Task],
    paths: &Paths,
    opts: &RunOptions,
    log: &Logger,
) -> Result<Vec<Email>> {
    let mut all_dus: Vec<String> = Vec::new();
    for du in tasks.iter().flat_map(|t| &t.du_list) {
        if !all_dus.contains(du) {
            all_dus.push(du.clone());
        }
    }
    log.log(format!("Total suppliers: {} | Total DUs: {}", tasks.len(), all_dus.len()));

    // ── 1. Contatos + validação (antes de abrir o navegador) ──
    log.log("[1/7] Carregando contatos...");
    let contacts_path = paths.contacts();
    if !contacts_path.exists() {
        bail!("Contatos_MOS.xlsx não encontrado em {}", paths.base.display());
    }
    let contacts = Contacts::load(&contacts_path)?;
    log.log(format!("  ✓ {} suppliers", contacts.subcon.len()));
    for w in validate_tasks(tasks, &contacts)? {
        log.log(w);
    }
    let resolved = resolve_tasks(tasks, &contacts)?;
    for rt in &resolved {
        log.log(format!("  ✓ {} → {}", rt.task.supplier, rt.subcon.supplier_short));
    }
    let spazio_path = paths
        .find_spazio()
        .with_context(|| format!("Planilha Spazio*.xlsx não encontrada em {}", paths.base.display()))?;

    // ── 2. Export E2E ──
    log.log("[2/7] Export E2E...");
    let e2e_file = if let Some(f) = &opts.e2e_file {
        log.log(format!("  Usando arquivo informado: {}", f.display()));
        f.clone()
    } else if opts.auto_export {
        let folder = dated_folder(&paths.e2e_export_dir())?;
        log.log(format!("  Pasta do export: {}", folder.display()));
        let result = rt.block_on(async {
            if browser.is_none() {
                *browser = Some(crate::e2e::launch(&opts.export, log).await?);
            }
            crate::e2e::export(browser.as_mut().expect("aberto acima"), &all_dus, &folder, &opts.export, log).await
        });
        if result.is_err() {
            let _ = std::fs::remove_dir(&folder); // só remove se ficou vazia
        }
        result.context("Export do E2E falhou")?
    } else {
        bail!("Export automático desativado e nenhum arquivo E2E informado.");
    };

    // ── 3. Ler export ──
    log.log("[3/7] Lendo export E2E...");
    check_xlsx(&e2e_file)?;
    let e2e_rows = parse_e2e(&e2e_file)?;
    log.log(format!("  ✓ {} linhas", e2e_rows.len()));

    // ── 4. Spazio ──
    log.log(format!("[4/7] Lookup Spazio ({})...", spazio_path.file_name().unwrap_or_default().to_string_lossy()));
    let spazio = load_spazio(&spazio_path)?;
    let targets: HashSet<&str> = e2e_rows.iter().map(|r| r.site_id.as_str()).collect();
    let found = targets.iter().filter(|s| spazio.contains_key(**s)).count();
    log.log(format!("  ✓ Spazio: {found} de {} sites encontrados", targets.len()));

    // ── 5. Tabelas e emails ──
    log.log("[5/7] Montando tabelas...");
    let mut emails: Vec<Email> = Vec::new();
    let mut jobs: Vec<crate::isdp::EmailJob> = Vec::new();
    for (i, outcome) in assemble(&resolved, &contacts, &e2e_rows, &spazio, log)?.into_iter().enumerate() {
        if let TaskOutcome::Built { rows, email, .. } = outcome {
            let in_email = |du: &str| rows.iter().any(|r| r.du_id == du);
            jobs.extend(isdp_jobs(std::slice::from_ref(&resolved[i]), in_email, log));
            emails.push(email);
        }
    }
    for e in &emails {
        log.log(format!("    Subject: {}\n    To: {}\n    CC: {}", e.subject, e.to, e.cc));
    }

    // ── 6. ISDP ──
    let mut prints: Vec<Option<PathBuf>> = vec![None; emails.len()];
    match opts.isdp {
        None => log.log("[6/7] ISDP: desativado"),
        Some(mode) => {
            log.log("[6/7] ISDP (milestones B2B_MOS e Material On Site)...");
            let todo: Vec<usize> = (0..jobs.len()).filter(|&i| !jobs[i].dus.is_empty()).collect();
            if todo.is_empty() {
                log.log("  ⚠️ Nenhuma DU com data de MOS para o ISDP.");
            } else {
                let selected: Vec<crate::isdp::EmailJob> = todo.iter().map(|&i| jobs[i].clone()).collect();
                let prints_dir = dated_folder(&paths.isdp_prints_dir())?;
                let result = rt.block_on(async {
                    if browser.is_none() {
                        *browser = Some(crate::e2e::launch(&opts.export, log).await?);
                    }
                    let s = browser.as_mut().expect("aberto acima");
                    crate::isdp::run(s, &selected, mode, &prints_dir, &opts.export, log).await
                });
                match result {
                    Ok(results) => {
                        for (&i, r) in todo.iter().zip(&results) {
                            prints[i] = r.print.clone();
                            for (du, why) in &r.failed {
                                log.log(format!("  ⚠️ ISDP {} DU {du}: {why}", jobs[i].label));
                            }
                        }
                        let ok: usize = results.iter().map(|r| r.done.len()).sum();
                        let bad: usize = results.iter().map(|r| r.failed.len()).sum();
                        log.log(format!("  {} ISDP: {ok} DU(s) concluída(s), {bad} com problema", if bad == 0 { "✅" } else { "⚠️" }));
                    }
                    Err(e) => log.log(format!("  ❌ ISDP não concluído: {e:#}. Os emails abrem sem o print.")),
                }
                let _ = std::fs::remove_dir(&prints_dir); // só remove se ficou vazia
            }
        }
    }
    if let Some(mut s) = browser.take() {
        rt.block_on(s.shutdown());
    }

    // ── 7. Outlook ──
    log.log(format!("[7/7] Abrindo {} email(s) no Outlook...", emails.len()));
    if emails.is_empty() {
        log.log("  ⚠️ Nenhum email gerado.");
        return Ok(emails);
    }
    let _com = ComApartment::init_sta()?;
    let outlook = Outlook::connect()?;
    outlook.open_emails(&emails, &prints, &paths.emails_dir(), opts.save_msg, log)?;
    log.log("✅ Pipeline concluído!");
    Ok(emails)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub supplier: String,
    pub du_list: Vec<String>,
    pub mw_wl: String,
    pub mos_desired: MosDesired,
}

impl Task {
    /// Monta a task a partir das linhas "DU dd/mm/aaaa" da tela, com a mesma
    /// regra do Python: datas por DU quando alguma linha tem data.
    pub fn from_du_lines(supplier: &str, mw_wl: &str, du_lines: &[(String, String)]) -> Self {
        let du_list = du_lines.iter().map(|(du, _)| du.clone()).collect();
        let per_du: HashMap<String, String> =
            du_lines.iter().filter(|(_, d)| !d.is_empty()).map(|(du, d)| (du.clone(), d.clone())).collect();
        let mos_desired = if per_du.is_empty() { MosDesired::Single(String::new()) } else { MosDesired::PerDu(per_du) };
        Task { supplier: supplier.trim().to_string(), du_list, mw_wl: mw_wl.to_string(), mos_desired }
    }

    /// Divide o texto da caixa de DUs em pares (DU, data), como o `split(None, 1)` do Python.
    pub fn parse_du_text(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| match l.split_once(char::is_whitespace) {
                Some((du, rest)) => (du.trim().to_string(), rest.trim().to_string()),
                None => (l.to_string(), String::new()),
            })
            .collect()
    }
}

pub struct ResolvedTask<'a> {
    pub task: &'a Task,
    pub subcon: &'a SubconEntry,
    pub extra: EmailContact,
}

pub fn resolve_tasks<'a>(tasks: &'a [Task], contacts: &'a Contacts) -> Result<Vec<ResolvedTask<'a>>> {
    tasks
        .iter()
        .map(|t| match contacts.resolve(&t.supplier) {
            Resolved::Found(subcon) => Ok(ResolvedTask { task: t, subcon, extra: contacts.email_contact_for(subcon) }),
            Resolved::NotFound => bail!("Supplier '{}' não encontrado!", t.supplier),
            Resolved::Ambiguous(names) => bail!("Supplier '{}' ambíguo: {:?}", t.supplier, names),
        })
        .collect()
}

/// Jobs do passo ISDP: um por email (supplier + MW/WL), só com as DUs que têm
/// data de MOS e que passam em `keep` (ex.: as que entraram no email).
pub fn isdp_jobs(resolved: &[ResolvedTask], keep: impl Fn(&str) -> bool, log: &Logger) -> Vec<crate::isdp::EmailJob> {
    use crate::isdp::{DuPlan, EmailJob};
    resolved
        .iter()
        .map(|rt| {
            let t = rt.task;
            let dus = t
                .du_list
                .iter()
                .filter(|du| keep(du))
                .filter_map(|du| match parse_br_date(t.mos_desired.for_du(du)) {
                    Some(mos) => Some(DuPlan { du: du.clone(), mos }),
                    None => {
                        log.log(format!("  ⚠️ DU {du} ({}) sem data de MOS: fica fora do ISDP.", t.supplier));
                        None
                    }
                })
                .collect();
            EmailJob {
                label: rt.subcon.supplier_short.clone(),
                mw_wl: t.mw_wl.clone(),
                owner: rt.subcon.supplier_full.clone(),
                dus,
            }
        })
        .collect()
}

/// Validação feita antes de abrir o navegador. Erros impedem a execução;
/// avisos só vão para o log.
pub fn validate_tasks(tasks: &[Task], contacts: &Contacts) -> Result<Vec<String>> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    if tasks.is_empty() {
        errors.push("Nenhum supplier informado.".to_string());
    }
    for t in tasks {
        if t.supplier.is_empty() {
            errors.push("Preencha o nome do supplier em todos os blocos.".into());
            continue;
        }
        match contacts.resolve(&t.supplier) {
            Resolved::Found(_) => {}
            Resolved::NotFound => errors.push(format!("Supplier '{}' não encontrado na planilha de contatos.", t.supplier)),
            Resolved::Ambiguous(n) => errors.push(format!("Supplier '{}' ambíguo: {:?}. Use o nome completo.", t.supplier, n)),
        }
        if t.mw_wl != "MW" && t.mw_wl != "WL" {
            errors.push(format!("Supplier '{}': MW/WL inválido ('{}').", t.supplier, t.mw_wl));
        }
        if t.du_list.is_empty() {
            errors.push(format!("Supplier '{}' sem DUs.", t.supplier));
        }
        for du in &t.du_list {
            if du.is_empty() || !du.chars().all(|c| c.is_ascii_digit()) {
                errors.push(format!("Supplier '{}': DU '{}' inválida (só números).", t.supplier, du));
            }
            let date = t.mos_desired.for_du(du);
            if date.is_empty() {
                warnings.push(format!("⚠️ DU {du} ({}) sem data MOS: WEEK e MOS Desired ficarão vazios.", t.supplier));
            } else if parse_br_date(date).is_none() {
                errors.push(format!("Supplier '{}': data '{}' da DU {} inválida (use dd/mm/aaaa).", t.supplier, date, du));
            }
        }
    }
    if errors.is_empty() { Ok(warnings) } else { bail!("{}", errors.join("\n")) }
}

#[derive(Debug, Clone)]
pub enum TaskOutcome {
    /// Nenhuma DU do supplier veio no export.
    Skipped { supplier: String },
    Built { supplier: String, rows: Vec<TableRow>, email: Email },
}

/// Passo 5 do Python: filtra o export por supplier, monta a tabela e o email.
pub fn assemble(
    resolved: &[ResolvedTask],
    contacts: &Contacts,
    e2e_rows: &[E2eRow],
    spazio: &SpazioLookup,
    log: &Logger,
) -> Result<Vec<TaskOutcome>> {
    let exported: HashSet<&str> = e2e_rows.iter().map(|r| r.du_id.as_str()).collect();
    let mut out = Vec::new();
    for rt in resolved {
        let t = rt.task;
        let du_set: HashSet<&str> = t.du_list.iter().map(String::as_str).collect();
        let filtered: Vec<&E2eRow> = e2e_rows.iter().filter(|r| du_set.contains(r.du_id.as_str())).collect();
        log.log(format!("  {}: {} linhas", t.supplier, filtered.len()));

        for du in &t.du_list {
            if !exported.contains(du.as_str()) {
                log.log(format!("  ⚠️ DU {du} ({}) não veio no export do E2E.", t.supplier));
            }
        }
        if filtered.is_empty() {
            log.log(format!("  ⚠️ Nenhuma linha do E2E corresponde às DUs de {} — email não gerado.", t.supplier));
            out.push(TaskOutcome::Skipped { supplier: t.supplier.clone() });
            continue;
        }

        let rows = build_table_rows(&filtered, spazio, rt.subcon, &t.mos_desired)?;
        for r in &rows {
            if r.oc.is_empty() {
                log.log(format!("  ⚠️ OC não encontrado no DU Name da DU {}", r.du_id));
            }
            if !spazio.contains_key(&r.site_id) {
                log.log(format!("  ⚠️ Site ID {} não encontrado no Spazio", r.site_id));
            }
        }
        let email = compose_email(contacts, rt.subcon, &rt.extra, &t.mw_wl, &rows);
        out.push(TaskOutcome::Built { supplier: t.supplier.clone(), rows, email });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linhas_de_du() {
        let l = Task::parse_du_text("  20260101000001   01/09/2026 \n\n20260101000004\n20260101000003\t31/08/2026");
        assert_eq!(
            l,
            vec![
                ("20260101000001".into(), "01/09/2026".into()),
                ("20260101000004".into(), "".into()),
                ("20260101000003".into(), "31/08/2026".into()),
            ]
        );
        let t = Task::from_du_lines(" X ", "WL", &l);
        assert_eq!(t.supplier, "X");
        assert_eq!(t.mos_desired.for_du("20260101000004"), "");
        assert_eq!(t.mos_desired.for_du("20260101000003"), "31/08/2026");
    }
}
