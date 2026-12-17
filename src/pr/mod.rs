//! Emissão de PR (porte do automation-tool em Python), em 6 etapas:
//!
//! 1. base do Rollout (export do ISDP, ou um arquivo já baixado);
//! 2. conferência da base e OCs (Delivery Key de cada DU);
//! 3. PR Report do WSD (download, ou um arquivo já baixado);
//! 4. tratamento do PR Report: BOM Codes OLD→NEW pelo BOQ e as regras da
//!    macro ProcessarWSD da MACRO_BOQ (OC com código fora do BOQ sai do
//!    relatório; coluna A só com a OC; Service Product Code 9222155→9999900);
//! 5. Template WSD (sem as DUs das OCs excluídas no passo 4);
//! 6. histórico e `Resumo.txt` na pasta da execução.
//!
//! Tudo o que pode ser conferido antes de abrir o navegador é conferido
//! (`dus::validate`, arquivos, pasta de saída), e cada arquivo baixado é
//! conferido contra o que foi pedido (DUs no Rollout, OCs no PR Report).

pub mod base;
pub mod dus;
pub mod history;
pub mod report;
pub mod rollout;
pub mod scripts;
pub mod template;
pub mod web;
pub mod wsd;
pub mod xlsx;

use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::e2e::{ExportOptions, Session};
use crate::log::Logger;
use base::RolloutBase;
use dus::Plan;
use report::{BomCheck, Boq, Treatment};

pub const STEPS: u8 = 6;

/// Suppliers da emissão de PR (core/mos_suppliers.py). A interface junta a
/// estes os nomes da planilha de contatos.
pub const SUPPLIERS: [&str; 7] = [
    "CALLTERCON SERVICOS EM TELECOMUNICACAO LTDA - ME",
    "SIMPROTEL TELECOMUNICACOES LTDA",
    "PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA.",
    "ZOPONE ENGENHARIA E COMERCIO LTDA.",
    "DELFIA SA",
    "Alliance Services Plus do Brasil Servicos de Informatica LTDA",
    "BRASIL SERVICE TELECOM LTDA",
];

/// BOQ padrão (decisão do usuário: o MACRO_BOQ mais novo).
pub fn default_boq() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    home.join("Documents")
        .join("TIM")
        .join("Item BOQ")
        .join("MACRO_BOQ_Brazil 2026-2029 MBB FBB frame biddingV1 with new bom codeV1.xlsm")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
pub enum Project {
    #[default]
    Wl,
    Mw,
}

impl Project {
    pub fn code(self) -> &'static str {
        match self {
            Project::Wl => crate::isdp::PROJECT_WL,
            Project::Mw => crate::isdp::PROJECT_MW,
        }
    }

    /// Nome como aparece no ISDP (core/projects.py).
    pub fn name(self) -> &'static str {
        match self {
            Project::Wl => "56A0NSV TIM Brazil Wireless 2025-2027",
            Project::Mw => "56A0R8B BRAZIL TIM MW 2025~2027",
        }
    }
}

/// De onde vem cada arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Baixar pelo navegador.
    Download,
    /// Usar um arquivo já baixado (o original não é alterado).
    File(PathBuf),
}

#[derive(Debug, Clone)]
pub struct PrOptions {
    /// Raiz das execuções (pastas AAAAMMDD[.n]) e do histórico.
    pub output_dir: PathBuf,
    /// BOQ para os BOM Codes (None = pular a validação).
    pub boq: Option<PathBuf>,
    pub requester: String,
    pub project: Project,
    pub fb2026: bool,
    /// Template pessoal de colunas do ISDP para o export (vazio = o atual).
    pub isdp_template: String,
    pub wsd_url: String,
    pub rollout: Source,
    pub pr_report: Source,
    pub browser: ExportOptions,
}

#[derive(Debug, Clone, Default)]
pub struct PrResult {
    pub folder: PathBuf,
    pub template: PathBuf,
    pub pr_report: PathBuf,
    pub history: PathBuf,
    pub summary_file: PathBuf,
    pub dus: usize,
    pub missing_dus: Vec<String>,
    pub ocs: Vec<String>,
    pub ocs_missing_in_report: Vec<String>,
    /// Site Names do PR Report fora dos termos buscados (a busca Fuzzy pode
    /// trazer sites parecidos).
    pub report_unsearched: Vec<String>,
    pub bom: Option<BomCheck>,
    /// Tratamento do PR Report (troca OLD→NEW + macro ProcessarWSD).
    pub treatment: Treatment,
    /// DUs fora do Template porque a OC saiu do PR Report.
    pub excluded_dus: Vec<String>,
    pub warnings: Vec<String>,
}

impl PrResult {
    /// Uma linha para a tela/CLI.
    pub fn headline(&self) -> String {
        let mut s = format!("{} DU(s) · {} OC(s)", self.dus, self.ocs.len());
        if !self.missing_dus.is_empty() {
            s.push_str(&format!(" · {} DU(s) sem dados no Rollout", self.missing_dus.len()));
        }
        if let Some(b) = &self.bom {
            s.push_str(&format!(" · BOM: {} corrigido(s)", b.fixes.len()));
        }
        if !self.treatment.removed.is_empty() {
            s.push_str(&format!(
                " · {} OC(s) excluída(s) do PR Report ({} DU(s) fora do Template)",
                self.treatment.removed.len(),
                self.excluded_dus.len()
            ));
        }
        s
    }
}

fn step(log: &Logger, k: u8, label: &str) {
    log.log(format!("[{k}/{STEPS}] {label}..."));
}

/// Pasta da execução: `AAAAMMDD`, e `AAAAMMDD.1`, `.2`... se já existir
/// (mesmo formato do core/folder_utils.py, para continuar a sequência).
pub fn create_run_folder(output_dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(output_dir).with_context(|| format!("Não foi possível criar {}", output_dir.display()))?;
    let folder = next_run_folder(output_dir);
    std::fs::create_dir(&folder).with_context(|| format!("Não foi possível criar {}", folder.display()))?;
    Ok(folder)
}

/// Pasta que a próxima execução vai criar: AAAAMMDD, ou AAAAMMDD.1, .2… se já existir.
pub fn next_run_folder(output_dir: &Path) -> PathBuf {
    let today = Local::now().format("%Y%m%d").to_string();
    let mut folder = output_dir.join(&today);
    let mut n = 1;
    while folder.exists() {
        folder = output_dir.join(format!("{today}.{n}"));
        n += 1;
    }
    folder
}

/// Confere o que dá para conferir antes de começar.
pub fn preflight(opts: &PrOptions) -> Result<()> {
    if opts.output_dir.as_os_str().is_empty() {
        bail!("Escolha a pasta de saída das PRs.");
    }
    if opts.requester.trim().is_empty() {
        bail!("Informe o requester.");
    }
    for (what, src) in [("export do Rollout", &opts.rollout), ("PR Report", &opts.pr_report)] {
        if let Source::File(p) = src
            && !p.is_file()
        {
            bail!("Arquivo do {what} não encontrado: {}", p.display());
        }
    }
    if opts.pr_report == Source::Download && opts.wsd_url.trim().is_empty() {
        bail!("Informe o endereço do WSD.");
    }
    Ok(())
}

pub fn run_blocking(plan: &Plan, opts: &PrOptions, log: &Logger) -> Result<PrResult> {
    crate::e2e::runtime()?.block_on(run(plan, opts, log))
}

pub async fn run(plan: &Plan, opts: &PrOptions, log: &Logger) -> Result<PrResult> {
    preflight(opts)?;
    let folder = create_run_folder(&opts.output_dir)?;
    log.log(format!("Emissão de PR · projeto {} · {} DU(s) · requester {}", opts.project.name(), plan.dus.len(), opts.requester.trim()));
    log.log(format!("📁 Pasta da execução: {}", folder.display()));
    let mut session: Option<Session> = None;
    let result = run_steps(plan, opts, &folder, &mut session, log).await;
    if let Some(s) = session {
        s.close().await;
    }
    if result.is_err() && std::fs::read_dir(&folder).is_ok_and(|mut d| d.next().is_none()) {
        let _ = std::fs::remove_dir(&folder);
    }
    result
}

async fn browser<'a>(slot: &'a mut Option<Session>, opts: &PrOptions, log: &Logger) -> Result<&'a mut Session> {
    if slot.is_none() {
        *slot = Some(crate::e2e::launch(&opts.browser, log).await?);
    }
    Ok(slot.as_mut().expect("sessão aberta"))
}

async fn run_steps(
    plan: &Plan,
    opts: &PrOptions,
    folder: &Path,
    session: &mut Option<Session>,
    log: &Logger,
) -> Result<PrResult> {
    let mut res = PrResult { folder: folder.to_path_buf(), dus: plan.dus.len(), ..Default::default() };

    // ── 1. Base do Rollout ──
    step(log, 1, "Base do Rollout (ISDP)");
    let (base_path, downloaded_base) = match &opts.rollout {
        Source::File(p) => {
            log.log(format!("  Usando o arquivo: {}", p.display()));
            (p.clone(), false)
        }
        Source::Download => {
            let accept = |p: &Path| -> Result<()> {
                let b = RolloutBase::load(p)?;
                if plan.dus.iter().any(|d| b.contains(d)) {
                    Ok(())
                } else {
                    bail!("não contém nenhuma das DUs pedidas (export antigo?)")
                }
            };
            let req = rollout::RolloutRequest {
                project: opts.project.code(),
                template: Some(opts.isdp_template.as_str()),
                dus: &plan.dus,
                dest: folder,
            };
            let s = browser(session, opts, log).await?;
            (rollout::export(s, &req, &accept, &opts.browser, log).await?, true)
        }
    };

    // ── 2. Conferência da base e OCs ──
    step(log, 2, "Conferindo a base e extraindo as OCs");
    let base = RolloutBase::load(&base_path)?;
    for col in &base.missing {
        res.warnings.push(format!("Coluna '{col}' ausente no export do Rollout: o campo fica vazio no template."));
    }
    res.missing_dus = plan.dus.iter().filter(|d| !base.contains(d)).cloned().collect();
    let matched = plan.dus.len() - res.missing_dus.len();
    if matched == 0 {
        bail!("Nenhuma das {} DU(s) está no export do Rollout ({}).", plan.dus.len(), base_path.display());
    }
    log.log(format!("  ✓ {matched}/{} DU(s) na base", plan.dus.len()));
    if !res.missing_dus.is_empty() {
        res.warnings.push(format!("DU(s) sem correspondência na base do Rollout: {}", res.missing_dus.join(", ")));
    }
    let extra = base.rows.iter().filter(|r| !plan.du_supplier.contains_key(&r.du)).count();
    if extra > 0 {
        res.warnings.push(format!("O export tem {extra} DU(s) que não foram pedidas (ignoradas)."));
    }
    let no_oc: Vec<&String> = plan.dus.iter().filter(|d| base.get(d).is_some_and(|r| r.oc.is_empty())).collect();
    if !no_oc.is_empty() {
        res.warnings.push(format!("DU(s) sem OC no Delivery Key: {}", no_oc.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    res.ocs = dus::unique(plan.dus.iter().filter_map(|d| base.get(d)).map(|r| &r.oc));
    if res.ocs.is_empty() {
        bail!("Nenhuma OC válida (Delivery Key com 6+ dígitos) para as DUs pedidas.");
    }
    log.log(format!("  🔢 {} OC(s): {}", res.ocs.len(), res.ocs.join(", ")));
    flush_warnings(&res, log, 0);
    let shown = res.warnings.len();

    // ── 3. PR Report ──
    step(log, 3, "PR Report (WSD)");
    let prefix = opts.fb2026.then_some(report::WSD_PREFIX);
    let raw = match &opts.pr_report {
        Source::File(p) => {
            let dest = web::free_name(&folder.join(p.file_name().context("arquivo sem nome")?));
            std::fs::copy(p, &dest).with_context(|| format!("Copiando {}", p.display()))?;
            log.log(format!("  Usando cópia de: {}", p.display()));
            dest
        }
        Source::Download => {
            let req = wsd::WsdRequest {
                url: &opts.wsd_url,
                ocs: &res.ocs,
                prefix,
                dest: folder,
            };
            let s = browser(session, opts, log).await?;
            wsd::download_pr_report(s, &req, &opts.browser, log).await?
        }
    };
    res.pr_report = unpack_report(&raw, folder, log)?;
    let report_ocs = report::pr_item_ocs(&res.pr_report)?;
    res.ocs_missing_in_report = res.ocs.iter().filter(|o| !report_ocs.contains(o)).cloned().collect();
    if res.ocs_missing_in_report.len() == res.ocs.len() {
        bail!(
            "O PR Report ({}) não tem nenhuma das OCs pedidas — relatório antigo ou de outra busca.",
            res.pr_report.display()
        );
    }
    log.log(format!("  ✓ {}/{} OC(s) no PR Report", res.ocs.len() - res.ocs_missing_in_report.len(), res.ocs.len()));
    if !res.ocs_missing_in_report.is_empty() {
        res.warnings.push(format!("OC(s) que não vieram no PR Report: {}", res.ocs_missing_in_report.join(", ")));
    }
    res.report_unsearched = report::pr_item_unsearched(&res.pr_report, &wsd::search_terms(&res.ocs, prefix))?;
    if !res.report_unsearched.is_empty() {
        res.warnings.push(format!(
            "PR Report com {} Site Name(s) que não batem exatamente com a busca (a busca Fuzzy traz parecidos; conferir antes de emitir): {}",
            res.report_unsearched.len(),
            res.report_unsearched.join(", ")
        ));
    }
    flush_warnings(&res, log, shown);
    let shown = res.warnings.len();

    // ── 4. Tratamento do PR Report ──
    step(log, 4, "Tratando o PR Report (BOQ e macro ProcessarWSD)");
    let boq = match &opts.boq {
        None => {
            res.warnings.push("BOQ não configurado: BOM Codes não validados e nenhuma OC excluída.".into());
            None
        }
        Some(p) if !p.is_file() => {
            res.warnings.push(format!("BOQ não encontrado ({}): BOM Codes não validados e nenhuma OC excluída.", p.display()));
            None
        }
        Some(p) => {
            let boq = Boq::load(p)?;
            log.log(format!("  BOQ: {} (aba {}, {} New CODE, {} OLD→NEW)", file_name(p), boq.sheet, boq.new_count(), boq.old_count()));
            Some(boq)
        }
    };
    let t = report::treat(&res.pr_report, boq.as_ref(), true)?;
    if let Some(check) = &t.bom {
        log.log(format!(
            "  🔍 {} código(s) · ✅ {} já novo(s) · 🔄 {} trocado(s) OLD→NEW · {} com {} (aceito)",
            check.checked,
            check.already_new,
            check.fixes.len(),
            t.exempt,
            report::EXEMPT_CODE
        ));
        for f in &check.fixes {
            log.log(format!("     {}: {} → {}", f.cell, f.old, f.new));
        }
        if !check.not_found.is_empty() {
            let codes = dus::unique(check.not_found.iter().map(|(_, c)| c));
            res.warnings.push(format!("Activity Code fora do BOQ em linha sem OC (conferir à mão): {}", codes.join(", ")));
        }
        if !check.skipped.is_empty() {
            res.warnings.push(format!("Célula(s) com fórmula não alteradas: {}", check.skipped.join(", ")));
        }
    }
    for g in &t.removed {
        log.log(format!("  🗑️ OC {} excluída ({} linha(s)): fora do BOQ {}", g.oc, g.rows, g.codes.join(", ")));
    }
    log.log(format!(
        "  ✓ {}/{} linha(s) no PR Report · coluna A: {} OC(s) ajustada(s) · coluna J: {} {}→{}",
        t.rows_left,
        t.rows_before,
        t.sites_trimmed,
        t.service_replaced,
        report::SERVICE_CODE_FROM,
        report::SERVICE_CODE_TO
    ));
    if !t.odd_sites.is_empty() {
        res.warnings.push(format!(
            "Coluna A cortada nos 7 últimos caracteres (regra da macro) sem o prefixo {}: {}",
            report::WSD_PREFIX,
            t.odd_sites.join(", ")
        ));
    }
    if !t.removed.is_empty() {
        let removed = t.removed_ocs();
        res.excluded_dus = plan.dus.iter().filter(|d| base.get(d).is_some_and(|r| removed.contains(&r.oc))).cloned().collect();
        res.warnings.push(format!(
            "OC(s) excluída(s) do PR Report por Activity Code fora do BOQ: {}. DU(s) fora do Template: {}",
            t.removed.iter().map(|g| format!("{} ({})", g.oc, g.codes.join(", "))).collect::<Vec<_>>().join("; "),
            res.excluded_dus.join(", ")
        ));
    }
    res.bom = t.bom.clone();
    res.treatment = t;
    flush_warnings(&res, log, shown);
    let shown = res.warnings.len();

    // ── 5. Template WSD ──
    step(log, 5, "Gerando o Template WSD");
    let rows: Vec<_> = template::build_rows(plan, &base, opts.requester.trim())
        .into_iter()
        .filter(|row| !res.excluded_dus.contains(&row[2]))
        .collect();
    if rows.is_empty() {
        bail!("Nenhuma DU sobrou para o Template: todas as OCs pedidas foram excluídas do PR Report.");
    }
    res.template = template::write(folder, &rows)?;
    log.log(format!("  ✅ {} ({} linha(s))", res.template.display(), rows.len()));

    // ── 6. Histórico e resumo ──
    step(log, 6, "Histórico e resumo");
    let now = Local::now();
    let hist_rows = history::rows_for(&now.format("%Y-%m-%d %H:%M:%S").to_string(), opts.project.code(), &rows);
    res.history = history::append(&opts.output_dir, &hist_rows)?;
    log.log(format!("  🗂️ Histórico: {} (+{} linha(s))", res.history.display(), hist_rows.len()));
    if downloaded_base {
        // Como o Python: a base só serve para montar o template.
        let _ = std::fs::remove_file(&base_path);
    }
    res.summary_file = folder.join("Resumo.txt");
    std::fs::write(&res.summary_file, summary_text(plan, opts, &res, &now.format("%d/%m/%Y %H:%M").to_string()))
        .with_context(|| format!("Gravando {}", res.summary_file.display()))?;
    flush_warnings(&res, log, shown);
    log.log(format!("🏁 PR pronta: {}", res.headline()));
    Ok(res)
}

fn flush_warnings(res: &PrResult, log: &Logger, from: usize) {
    for w in &res.warnings[from..] {
        log.log(format!("  ⚠️ {w}"));
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// PR Report em .zip: extrai na pasta (sem subpastas, como o `_achatar_pasta`),
/// apaga o .zip e devolve a planilha (.xlsm, senão .xlsx). O Python só
/// aceitava .xlsx e pulava a validação quando vinha .xlsm dentro do zip.
pub fn unpack_report(path: &Path, folder: &Path, log: &Logger) -> Result<PathBuf> {
    let is_zip_ext = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if !is_zip_ext {
        return Ok(path.to_path_buf());
    }
    log.log(format!("  📦 Extraindo {}...", file_name(path)));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?).with_context(|| format!("{} não é um zip válido", path.display()))?;
    let mut sheets = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let Some(name) = f.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_os_string())) else {
            continue;
        };
        let dest = web::free_name(&folder.join(name));
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)?;
        std::fs::write(&dest, bytes)?;
        if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsm") || e.eq_ignore_ascii_case("xlsx")) {
            sheets.push(dest);
        }
    }
    drop(zip);
    let _ = std::fs::remove_file(path);
    sheets.sort_by_key(|p| !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsm")));
    sheets.into_iter().next().with_context(|| format!("Nenhuma planilha dentro de {}", file_name(path)))
}

/// Conteúdo do `Resumo.txt` da pasta da execução.
pub fn summary_text(plan: &Plan, opts: &PrOptions, res: &PrResult, when: &str) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Emissão de PR — {when}");
    let _ = writeln!(s, "Projeto:   {}", opts.project.name());
    let _ = writeln!(s, "Requester: {}", opts.requester.trim());
    let _ = writeln!(s, "FB2026:    {}", if opts.fb2026 { "sim (prefixo na busca do WSD)" } else { "não" });
    let _ = writeln!(s, "\nSuppliers:");
    for (sup, dus) in &plan.suppliers {
        let _ = writeln!(s, "  {sup} — {} DU(s)", dus.len());
    }
    let _ = writeln!(s, "\nDUs: {} ({} com dados na base do Rollout)", plan.dus.len(), plan.dus.len() - res.missing_dus.len());
    let _ = writeln!(s, "OCs pesquisadas no WSD ({}): {}", res.ocs.len(), res.ocs.join(", "));
    let t = &res.treatment;
    match &res.bom {
        Some(b) => {
            let _ = writeln!(
                s,
                "\nBOM Codes: {} verificados · {} já novos · {} trocados OLD→NEW · {} com {} (aceito)",
                b.checked,
                b.already_new,
                b.fixes.len(),
                t.exempt,
                report::EXEMPT_CODE
            );
            for f in &b.fixes {
                let _ = writeln!(s, "  trocado {}: {} → {}", f.cell, f.old, f.new);
            }
            for (cell, code) in &b.not_found {
                let _ = writeln!(s, "  fora do BOQ, linha sem OC {cell}: {code}");
            }
        }
        None => {
            let _ = writeln!(s, "\nBOM Codes: não validados (sem BOQ)");
        }
    }
    let _ = writeln!(
        s,
        "\nTratamento do PR Report (macro ProcessarWSD): {}/{} linhas ficaram · coluna A: {} ajustada(s) · coluna J: {} {}→{}",
        t.rows_left,
        t.rows_before,
        t.sites_trimmed,
        t.service_replaced,
        report::SERVICE_CODE_FROM,
        report::SERVICE_CODE_TO
    );
    for g in &t.removed {
        let _ = writeln!(s, "  OC {} excluída ({} linhas): fora do BOQ {}", g.oc, g.rows, g.codes.join(", "));
    }
    if !res.excluded_dus.is_empty() {
        let _ = writeln!(s, "  DUs fora do Template: {}", res.excluded_dus.join(", "));
    }
    if !res.warnings.is_empty() {
        let _ = writeln!(s, "\nAtenção:");
        for w in &res.warnings {
            let _ = writeln!(s, "  • {w}");
        }
    }
    let _ = writeln!(s, "\nArquivos:");
    for p in [&res.template, &res.pr_report] {
        let _ = writeln!(s, "  {}", file_name(p));
    }
    let _ = writeln!(s, "  Histórico: {}", res.history.display());
    s
}
