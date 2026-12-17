//! Passo ISDP: depois de montar os emails, preenche, salva e dispara os
//! milestones B2B_MOS e Material On Site das DUs agendadas e tira o print
//! que vai no corpo de cada email.
//!
//! Regras (definidas pelo usuário):
//! - projeto pelo tipo do email: WL → 56A0NSV, MW → 56A0R8B;
//! - template pessoal "TEMPLATE VICTOR KENJI" (B2B_MOS e Material On Site lado a lado);
//! - B2B_MOS: Plan End Date = data do MOS, Owner = supplier;
//! - Material On Site: Plan Start = 1º dia do mês atual, Frozen Config = data
//!   do MOS, Final MOS = mesma data das 08:00 às 18:00, Owner = supplier;
//! - Owner = nome completo do supplier (Supplier_Full da planilha de contatos),
//!   escolhido na aba Group Resources do "Select Owner";
//! - salvar antes de qualquer dispatch; só dispara DU cujo save foi conferido.

pub mod probe;
pub mod scripts;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{Datelike, Local, NaiveDate};
use serde_json::{Value, json};

use crate::config::ISDP_URL;
use crate::e2e::browser::sleep_ms;
use crate::e2e::{ExportOptions, MANUAL_LOGIN_TIMEOUT, Session, Target, open_logged_in};
use crate::log::Logger;

/// Portal ISDP (mesmo login W3 do E2E).
pub const ISDP: Target =
    Target { name: "ISDP", url: ISDP_URL, url_mark: "isdp-br.huawei.com/sdcloud", ready_js: scripts::PAGE_READY };

pub const PROJECT_WL: &str = "56A0NSV";
pub const PROJECT_MW: &str = "56A0R8B";
pub const TEMPLATE: &str = "TEMPLATE VICTOR KENJI";
pub const B2B: &str = "B2B_MOS";
pub const MOS: &str = "Material On Site";
pub const FINAL_MOS_START: &str = "08:00";
pub const FINAL_MOS_END: &str = "18:00";

/// Janela simulada: larga o bastante para a grade desenhar B2B_MOS e
/// Material On Site inteiros (para ler as células e para o print).
const VIEWPORT: (i64, i64) = (3800, 1000);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum Mode {
    /// Preenche e tira o print, sem salvar (as alterações são descartadas)
    Fill,
    /// Preenche, salva e confere
    Save,
    /// Preenche, salva, confere e faz o dispatch
    Dispatch,
}

impl Mode {
    pub fn describe(self) -> &'static str {
        match self {
            Mode::Fill => "só preencher (sem salvar)",
            Mode::Save => "preencher e salvar (sem dispatch)",
            Mode::Dispatch => "preencher, salvar e fazer o dispatch",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DuPlan {
    pub du: String,
    pub mos: NaiveDate,
}

/// Um email = um supplier e um tipo (MW/WL).
#[derive(Debug, Clone)]
pub struct EmailJob {
    /// Nome curto do supplier (log e nome do print).
    pub label: String,
    pub mw_wl: String,
    /// Nome completo do supplier = grupo Owner no ISDP.
    pub owner: String,
    pub dus: Vec<DuPlan>,
}

#[derive(Debug, Clone, Default)]
pub struct JobResult {
    pub print: Option<PathBuf>,
    /// DUs concluídas no modo pedido.
    pub done: Vec<String>,
    pub failed: Vec<(String, String)>,
}

/// Valores a gravar numa DU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Values {
    pub b2b_plan_end: String,
    pub mos_plan_start: String,
    pub mos_frozen: String,
    pub final_mos_date: String,
}

impl Values {
    pub fn new(mos: NaiveDate, today: NaiveDate) -> Self {
        let first = today.with_day(1).expect("dia 1 existe");
        let d = mos.format("%Y-%m-%d").to_string();
        Values {
            b2b_plan_end: d.clone(),
            mos_plan_start: first.format("%Y-%m-%d").to_string(),
            mos_frozen: d.clone(),
            final_mos_date: d,
        }
    }
}

pub fn project_for(mw_wl: &str) -> Option<&'static str> {
    match mw_wl {
        "WL" => Some(PROJECT_WL),
        "MW" => Some(PROJECT_MW),
        _ => None,
    }
}

/// Escolhe o grupo do Owner na lista do ISDP: nome idêntico ao da planilha;
/// senão, o único igual ignorando maiúsculas, espaços e pontuação.
pub fn choose_owner<'a>(wanted: &str, names: &'a [String]) -> Result<&'a str, String> {
    let w = wanted.trim();
    if let Some(n) = names.iter().find(|n| n.trim() == w) {
        return Ok(n);
    }
    let nw = norm_name(w);
    let similar: Vec<&String> = names.iter().filter(|n| norm_name(n) == nw).collect();
    match similar.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("nenhum grupo com o nome '{w}' (encontrados: {})", names.join("; "))),
        many => Err(format!("mais de um grupo parecido com '{w}': {}", many.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; "))),
    }
}

/// Termos de busca do grupo no "Select Owner": o nome completo e, se nada
/// aparecer, a primeira palavra (ex.: "PREMCELL").
fn owner_search_terms(owner: &str) -> Vec<String> {
    let mut terms = vec![owner.trim().to_string()];
    if let Some(first) = owner.split(|c: char| !c.is_alphanumeric()).find(|w| w.len() >= 3) {
        if first != owner.trim() {
            terms.push(first.to_string());
        }
    }
    terms
}

/// Versão bloqueante: abre o Chrome, roda o passo e fecha.
pub fn run_blocking(jobs: &[EmailJob], mode: Mode, prints_dir: &Path, opts: &ExportOptions, log: &Logger) -> Result<Vec<JobResult>> {
    crate::e2e::runtime()?.block_on(async {
        let mut session = crate::e2e::launch(opts, log).await?;
        let r = run(&mut session, jobs, mode, prints_dir, opts, log).await;
        session.close().await;
        r
    })
}

/// Passo ISDP numa sessão aberta. Erros por DU vão para o resultado; erros
/// gerais (login, projeto, template) interrompem.
pub async fn run(
    session: &mut Session,
    jobs: &[EmailJob],
    mode: Mode,
    prints_dir: &Path,
    opts: &ExportOptions,
    log: &Logger,
) -> Result<Vec<JobResult>> {
    log.log(format!("ISDP: {} email(s), modo: {}", jobs.len(), mode.describe()));
    open_logged_in(session, &ISDP, opts, log, MANUAL_LOGIN_TIMEOUT).await?;
    let mut results = vec![JobResult::default(); jobs.len()];
    let today = Local::now().date_naive();

    for project in [PROJECT_WL, PROJECT_MW] {
        let idx: Vec<usize> = (0..jobs.len()).filter(|&i| project_for(&jobs[i].mw_wl) == Some(project)).collect();
        if idx.is_empty() {
            continue;
        }
        session.set_viewport(VIEWPORT.0, VIEWPORT.1).await?;
        ensure_project(session, project, log).await?;
        ensure_template(session, log).await?;
        for i in idx {
            let job = &jobs[i];
            log.log(format!("ISDP · {} ({}) — {} DU(s)", job.label, job.mw_wl, job.dus.len()));
            results[i] = process_job(session, job, mode, today, prints_dir, log).await;
        }
    }
    session.clear_viewport().await;
    Ok(results)
}

pub(crate) async fn page_info(s: &Session) -> Value {
    s.eval_or_null(scripts::PAGE_INFO, &[]).await
}

pub(crate) async fn wait_grid(s: &Session, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if page_info(s).await["grid"].as_bool() == Some(true) {
            return true;
        }
        sleep_ms(1000).await;
    }
    false
}

pub(crate) async fn ensure_project(s: &Session, code: &str, log: &Logger) -> Result<()> {
    wait_grid(s, Duration::from_secs(60)).await;
    let info = page_info(s).await;
    if info["project"].as_str().unwrap_or("").contains(code) {
        log.log(format!("  Projeto: {}", info["project"].as_str().unwrap_or(code)));
        return Ok(());
    }
    log.log(format!("  Trocando para o projeto {code}..."));
    let r = s.eval(scripts::SWITCH_PROJECT, &[json!(code)]).await?;
    if r["ok"].as_bool() != Some(true) {
        bail!("Não consegui selecionar o projeto {code} no ISDP: {r}");
    }
    sleep_ms(4000).await;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(90) {
        let info = page_info(s).await;
        if info["project"].as_str().unwrap_or("").contains(code) && info["grid"].as_bool() == Some(true) {
            log.log(format!("  Projeto: {}", info["project"].as_str().unwrap_or(code)));
            sleep_ms(2000).await;
            return Ok(());
        }
        sleep_ms(1000).await;
    }
    bail!("O ISDP não abriu o projeto {code} em 90 s.")
}

async fn ensure_template(s: &Session, log: &Logger) -> Result<()> {
    ensure_template_named(s, TEMPLATE, log).await
}

/// Seleciona um template pessoal pelo nome (o Emitir PR usa o template de colunas do export).
pub(crate) async fn ensure_template_named(s: &Session, name: &str, log: &Logger) -> Result<()> {
    let r = s.eval(scripts::SELECT_TEMPLATE, &[json!(name)]).await?;
    if r["ok"].as_bool() != Some(true) {
        bail!("Não consegui selecionar o template '{name}' no ISDP: {r}");
    }
    if r["already"].as_bool() != Some(true) {
        sleep_ms(3000).await;
        wait_grid(s, Duration::from_secs(60)).await;
    }
    log.log(format!("  Template: {name}"));
    Ok(())
}

/// Pesquisa as DUs (separadas por vírgula) e devolve as que apareceram na grade.
/// A busca valeu quando a grade só tem DUs pesquisadas (ou nenhuma). Logo
/// depois de abrir a página, a carga inicial da grade pode chegar depois e
/// apagar o resultado; nesse caso a busca é repetida.
pub(crate) async fn search(s: &Session, dus: &[String], log: &Logger) -> Result<Vec<String>> {
    let mut grid = Vec::new();
    for attempt in 0..3 {
        if attempt > 0 {
            sleep_ms(3000).await;
        }
        type_search(s, dus, log).await?;
        let (g, applied) = wait_search_result(s, dus).await;
        grid = g;
        if applied {
            break;
        }
    }
    Ok(grid.into_iter().filter(|d| dus.contains(d)).collect())
}

/// Termos pedidos que não estão em `value` (texto de um campo de busca, com
/// os termos separados por vírgula, ponto e vírgula, espaço ou quebra de linha).
pub fn missing_terms<'a>(value: &str, terms: &'a [String]) -> Vec<&'a String> {
    let typed: std::collections::HashSet<&str> =
        value.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|t| !t.is_empty()).collect();
    terms.iter().filter(|t| !typed.contains(t.trim())).collect()
}

/// Lista curta para mensagens: até 10 itens e "(+n)".
fn short_list(items: &[&String]) -> String {
    let shown: Vec<&str> = items.iter().take(10).map(|s| s.as_str()).collect();
    let more = items.len().saturating_sub(shown.len());
    if more > 0 { format!("{} (+{more})", shown.join(", ")) } else { shown.join(", ") }
}

/// Espera o campo de busca ter todas as DUs. Devolve o que faltou.
async fn wait_search_text<'a>(s: &Session, dus: &'a [String], timeout: Duration) -> (Vec<&'a String>, Value) {
    let start = Instant::now();
    loop {
        let r = s.eval_or_null(scripts::SEARCH_VALUE, &[]).await;
        let missing = missing_terms(r["value"].as_str().unwrap_or(""), dus);
        if (r["ok"].as_bool() == Some(true) && missing.is_empty()) || start.elapsed() >= timeout {
            return (missing, r);
        }
        sleep_ms(300).await;
    }
}

/// Cola as DUs na busca, confere que todas estão no campo e só então dá Enter.
///
/// Antes o texto era digitado tecla por tecla: com muitas DUs e a grade
/// grande, o Chrome demorava a responder, o timeout era ignorado e a busca
/// saía com parte das DUs. Agora o texto entra de uma vez (Input.insertText,
/// como o `fill` do Playwright no Python) e a busca não roda incompleta. Se o
/// campo tiver limite de caracteres menor que o texto, colar cortaria as DUs:
/// o texto vai direto no campo (setter), que não tem esse limite.
async fn type_search(s: &Session, dus: &[String], log: &Logger) -> Result<()> {
    use chromiumoxide::cdp::browser_protocol::input::InsertTextParams;
    use chromiumoxide::error::CdpError;
    let text = dus.join(",");
    s.eval(scripts::CLEAR_SEARCH, &[]).await?;
    let el = s.page.find_element(scripts::SEARCH_SELECTOR).await.context("Campo de busca do ISDP não encontrado")?;
    let max = s.eval_or_null(scripts::SEARCH_VALUE, &[]).await["max"].as_i64().unwrap_or(-1);
    let (mut missing, mut field) = if max > 0 && text.chars().count() as i64 > max {
        log.log(format!(
            "  Campo de busca do ISDP aceita até {max} caracteres e o texto tem {}: preenchendo direto.",
            text.chars().count()
        ));
        (dus.iter().collect(), Value::Null)
    } else {
        let pasted = async {
            el.click().await?;
            s.page.execute(InsertTextParams::new(text.as_str())).await?;
            Ok::<(), CdpError>(())
        };
        match pasted.await {
            // Com a grade grande, o Chrome pode demorar a responder; o texto é conferido abaixo.
            Ok(()) | Err(CdpError::Timeout) => {}
            Err(e) => return Err(e).context("Colando as DUs na busca do ISDP"),
        }
        wait_search_text(s, dus, Duration::from_secs(5)).await
    };
    if !missing.is_empty() {
        // Plano B (ou campo com limite): o texto direto no campo.
        s.eval(scripts::SET_SEARCH, &[json!(text)]).await?;
        (missing, field) = wait_search_text(s, dus, Duration::from_secs(3)).await;
    }
    if !missing.is_empty() {
        let limit = field["max"].as_i64().filter(|&m| m > 0).map(|m| format!(" (o campo aceita até {m} caracteres)")).unwrap_or_default();
        bail!(
            "A busca do ISDP ficou com {}/{} DU(s){limit}; faltaram: {}. A pesquisa não foi feita.",
            dus.len() - missing.len(),
            dus.len(),
            short_list(&missing)
        );
    }
    log.log(format!("  ✓ {} DU(s) no campo de busca", dus.len()));
    match el.press_key("Enter").await {
        Ok(_) | Err(CdpError::Timeout) => Ok(()),
        Err(e) => Err(e).context("Enter na busca do ISDP"),
    }
}

/// DUs da grade depois da busca e se a busca valeu (grade toda carregada e só
/// com DUs pesquisadas). Espera a grade ficar igual por 3 leituras seguidas
/// (ou desiste após 6 leituras iguais).
async fn wait_search_result(s: &Session, dus: &[String]) -> (Vec<String>, bool) {
    sleep_ms(2500).await;
    let start = Instant::now();
    let mut last = String::new();
    let mut same = 0;
    let mut grid: Vec<String> = Vec::new();
    let mut applied = false;
    while start.elapsed() < Duration::from_secs(60) {
        let r = s.eval_or_null(scripts::GRID_DUS, &[]).await;
        if r["ok"].as_bool() == Some(true) && r["loading"].as_bool() != Some(true) {
            let now = format!("{}{}", r["dus"], r["count"]);
            same = if now == last { same + 1 } else { 0 };
            last = now;
            grid = r["dus"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
            applied = r["partial"].as_bool() != Some(true) && grid.iter().all(|d| dus.contains(d));
            if same >= 2 && ((applied && dus.iter().all(|d| grid.contains(d))) || same >= 5) {
                break;
            }
        }
        sleep_ms(1000).await;
    }
    (grid, applied)
}

async fn process_job(s: &Session, job: &EmailJob, mode: Mode, today: NaiveDate, prints_dir: &Path, log: &Logger) -> JobResult {
    let mut res = JobResult::default();
    let wanted: Vec<String> = job.dus.iter().map(|d| d.du.clone()).collect();
    let found = match search(s, &wanted, log).await {
        Ok(f) => f,
        Err(e) => {
            res.failed.extend(wanted.iter().map(|d| (d.clone(), format!("busca falhou: {e}"))));
            return res;
        }
    };
    for d in &wanted {
        if !found.contains(d) {
            log.log(format!("  ⚠️ DU {d} não encontrada no ISDP (projeto {})", project_for(&job.mw_wl).unwrap_or("?")));
            res.failed.push((d.clone(), "não encontrada no ISDP".into()));
        }
    }

    // ── Preencher ──
    let mut filled: Vec<&DuPlan> = Vec::new();
    for plan in job.dus.iter().filter(|p| found.contains(&p.du)) {
        let v = Values::new(plan.mos, today);
        match fill_du(s, &plan.du, &v, &job.owner, log).await {
            Ok(()) => filled.push(plan),
            Err(e) => {
                log.log(format!("  ❌ DU {}: {e}", plan.du));
                res.failed.push((plan.du.clone(), e.to_string()));
            }
        }
    }

    if mode == Mode::Fill {
        res.print = take_print(s, job, prints_dir, log).await;
        res.done = filled.iter().map(|p| p.du.clone()).collect();
        discard_changes(s, log).await;
        return res;
    }

    // ── Salvar e conferir ──
    let mut verified: Vec<&DuPlan> = Vec::new();
    if !filled.is_empty() {
        let r = save(s).await;
        for m in r["messages"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            log.log(format!("  ISDP: {}", m.replace('\n', " ")));
        }
        if r["ok"].as_bool() != Some(true) {
            log.log(format!("  ❌ Save não concluído: {r}"));
            for p in &filled {
                res.failed.push((p.du.clone(), "save não concluído".into()));
            }
            discard_changes(s, log).await;
        } else {
            log.log(format!("  ✓ Save ({} alteração(ões))", r["pending"]));
            sleep_ms(3000).await;
            let _ = search(s, &wanted, log).await;
            for plan in &filled {
                let v = Values::new(plan.mos, today);
                match verify_du(s, &plan.du, &v, &job.owner).await {
                    Ok(()) => verified.push(plan),
                    Err(e) => {
                        log.log(format!("  ❌ DU {}: conferência após o save: {e}", plan.du));
                        res.failed.push((plan.du.clone(), format!("conferência após o save: {e}")));
                    }
                }
            }
        }
    }

    // ── Dispatch ──
    if mode == Mode::Dispatch && !verified.is_empty() {
        for plan in &verified {
            let mut ok = true;
            for group in [B2B, MOS] {
                let r = dispatch(s, &plan.du, group).await;
                let msgs: Vec<&str> = r["messages"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if r["ok"].as_bool() == Some(true) {
                    log.log(format!("  ✓ DU {} {group}: dispatch {}", plan.du, if msgs.is_empty() { String::new() } else { format!("— {}", msgs.join(" | ").replace('\n', " ")) }));
                } else {
                    ok = false;
                    log.log(format!("  ❌ DU {} {group}: dispatch falhou: {}", plan.du, r));
                    res.failed.push((plan.du.clone(), format!("dispatch {group}: {}", r["error"].as_str().unwrap_or("falhou"))));
                }
            }
            if ok {
                res.done.push(plan.du.clone());
            }
        }
        sleep_ms(2000).await;
        let _ = search(s, &wanted, log).await;
        for plan in &verified {
            let st = s.eval_or_null(scripts::ROW_STATE, &[json!(plan.du), json!(B2B), json!(MOS)]).await;
            log.log(format!(
                "  Status DU {}: B2B_MOS '{}', Material On Site '{}'",
                plan.du,
                st["b2b"]["status"].as_str().unwrap_or("?"),
                st["mos"]["status"].as_str().unwrap_or("?")
            ));
        }
    } else if mode == Mode::Save {
        res.done = verified.iter().map(|p| p.du.clone()).collect();
    }

    res.print = take_print(s, job, prints_dir, log).await;
    res
}

/// Save da barra da grade (clique real) e espera a gravação. Devolve
/// `{ok, pending, left, messages}` ou `{ok: false, error}`.
async fn save(s: &Session) -> Value {
    match click_marked(s, scripts::MARK_SAVE, &[]).await {
        Ok(r) if r["ok"].as_bool() == Some(true) && r["nothing"].as_bool() != Some(true) => {
            s.eval_or_null(scripts::SAVE_WAIT, &[r["pending"].clone()]).await
        }
        Ok(r) => r,
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

/// Dispatch de um milestone: "More Actions" → "Dispatch" (cliques reais).
/// Devolve `{ok, messages}` ou `{ok: false, error, options?}`.
async fn dispatch(s: &Session, du: &str, group: &str) -> Value {
    let menu = match click_marked(s, scripts::MARK_DISPATCH_MENU, &[json!(du), json!(group)]).await {
        Ok(r) if r["ok"].as_bool() == Some(true) => r,
        Ok(r) => return r,
        Err(e) => return json!({ "ok": false, "error": e.to_string() }),
    };
    sleep_ms(700).await;
    match click_marked(s, scripts::MARK_DISPATCH_ITEM, &[menu["act"].clone(), menu["task"].clone()]).await {
        Ok(r) if r["ok"].as_bool() == Some(true) => s.eval_or_null(scripts::DISPATCH_WAIT, &[]).await,
        Ok(r) => r,
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

/// Preenche os 6 campos de uma DU (sem salvar).
async fn fill_du(s: &Session, du: &str, v: &Values, owner: &str, log: &Logger) -> Result<()> {
    let st = s.eval(scripts::ROW_STATE, &[json!(du), json!(B2B), json!(MOS)]).await?;
    if st["ok"].as_bool() != Some(true) {
        bail!("{}", st["error"].as_str().unwrap_or("linha não encontrada"));
    }
    log.log(format!(
        "  DU {du} ({}) antes: B2B_MOS plan '{}' owner '{}' [{}] | MOS start '{}' frozen '{}' owner '{}' [{}]",
        st["siteId"].as_str().unwrap_or(""),
        st["b2b"]["plan"].as_str().unwrap_or(""),
        st["b2b"]["owner"].as_str().unwrap_or(""),
        st["b2b"]["status"].as_str().unwrap_or(""),
        st["mos"]["planStart"].as_str().unwrap_or(""),
        st["mos"]["plan"].as_str().unwrap_or(""),
        st["mos"]["owner"].as_str().unwrap_or(""),
        st["mos"]["status"].as_str().unwrap_or(""),
    ));

    set_date(s, du, B2B, "plan", &v.b2b_plan_end).await?;
    set_owner(s, du, B2B, owner, st["b2b"]["owner"].as_str().unwrap_or("")).await?;
    set_date(s, du, MOS, "planStart", &v.mos_plan_start).await?;
    set_date(s, du, MOS, "plan", &v.mos_frozen).await?;
    let r = s
        .eval(scripts::SET_FINAL_MOS, &[json!(du), json!(MOS), json!(v.final_mos_date), json!(FINAL_MOS_START), json!(FINAL_MOS_END)])
        .await?;
    if r["ok"].as_bool() != Some(true) {
        bail!("Final MOS Time: {}", r["error"].as_str().map(String::from).unwrap_or_else(|| r.to_string()));
    }
    set_owner(s, du, MOS, owner, st["mos"]["owner"].as_str().unwrap_or("")).await?;
    log.log(format!(
        "  ✓ DU {du} preenchida: B2B_MOS {} | MOS {} · {} · {} {}-{} | Owner {}",
        v.b2b_plan_end, v.mos_plan_start, v.mos_frozen, v.final_mos_date, FINAL_MOS_START, FINAL_MOS_END, owner
    ));
    Ok(())
}

async fn set_date(s: &Session, du: &str, group: &str, field: &str, value: &str) -> Result<()> {
    let r = s.eval(scripts::SET_DATE, &[json!(du), json!(group), json!(field), json!(value)]).await?;
    if r["ok"].as_bool() != Some(true) {
        let why = r["error"].as_str().map(String::from).unwrap_or_else(|| {
            let now = r["value"].as_str().unwrap_or("");
            let warn = r["warn"].as_str().unwrap_or("").trim();
            if now != value {
                format!("o ISDP recusou {value} (o campo voltou para '{now}'; data no passado ou antes do Plan Start?) {warn}")
            } else {
                format!("o ISDP não registrou a alteração para {value} {warn}")
            }
        });
        bail!("{group} {field}: {why}");
    }
    Ok(())
}

/// Clique real (mouse do CDP) no elemento que o script `mark_js` marcar.
/// Devolve o resultado do script; se ele não achou o elemento, não clica.
async fn click_marked(s: &Session, mark_js: &str, args: &[Value]) -> Result<Value> {
    use chromiumoxide::error::CdpError;
    let r = s.eval(mark_js, args).await?;
    if r["ok"].as_bool() != Some(true) || r["nothing"].as_bool() == Some(true) {
        return Ok(r);
    }
    let el = s.page.find_element(scripts::CLICK_TARGET).await.context("elemento marcado para o clique")?;
    match el.click().await {
        Ok(_) | Err(CdpError::Timeout) => Ok(r),
        Err(e) => Err(e).context("clique"),
    }
}

/// Clica um botão do "Select Owner" pelo texto.
async fn owner_button(s: &Session, text: &str) -> Result<()> {
    let r = click_marked(s, scripts::MARK_DIALOG_BUTTON, &[json!(text)]).await?;
    if r["ok"].as_bool() != Some(true) {
        bail!("{}", r["error"].as_str().unwrap_or("botão não encontrado"));
    }
    Ok(())
}

async fn owner_rows(s: &Session) -> (Vec<String>, Vec<String>) {
    let r = s.eval_or_null(scripts::OWNER_ROWS, &[]).await;
    let list = |k: &str| r[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    (list("names"), list("selected"))
}

async fn owner_dialog_open(s: &Session) -> bool {
    s.eval_or_null(scripts::OWNER_DIALOG_OPEN, &[]).await.as_bool() == Some(true)
}

/// Fecha o "Select Owner" sem escolher.
async fn owner_cancel(s: &Session) {
    if owner_dialog_open(s).await && owner_button(s, "Cancel").await.is_ok() {
        sleep_ms(800).await;
    }
}

/// Letras e números em minúsculas (para comparar nomes de grupos).
fn norm_name(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// O filtro valeu se todos os grupos listados contêm o termo pesquisado.
fn filter_applied(term: &str, names: &[String]) -> bool {
    let t = norm_name(term);
    names.iter().all(|n| norm_name(n).contains(&t))
}

/// Clica Search e devolve os grupos listados, só depois de a lista refletir o
/// filtro (todos os nomes contêm o termo) e ficar igual em duas leituras.
/// Ler a lista antes do filtro levaria a escolher um grupo parecido errado.
async fn owner_search(s: &Session, term: &str) -> Result<Vec<String>> {
    for attempt in 0..2 {
        owner_button(s, "Search").await?;
        let start = Instant::now();
        let mut last: Option<Vec<String>> = None;
        while start.elapsed() < Duration::from_secs(15) {
            sleep_ms(600).await;
            let (now, _) = owner_rows(s).await;
            if filter_applied(term, &now) && last.as_ref() == Some(&now) {
                return Ok(now);
            }
            last = Some(now);
        }
        if attempt == 0 {
            sleep_ms(1000).await;
        }
    }
    bail!("a lista de grupos não aplicou o filtro '{term}'")
}

async fn set_owner(s: &Session, du: &str, group: &str, owner: &str, current: &str) -> Result<()> {
    if current.trim() == owner.trim() {
        return Ok(());
    }
    let mut last_err = String::new();
    for term in owner_search_terms(owner) {
        let r = s.eval(scripts::OPEN_OWNER, &[json!(du), json!(group)]).await?;
        if r["ok"].as_bool() != Some(true) {
            bail!("{group} Owner: {}", r["error"].as_str().unwrap_or("falhou"));
        }
        let el = s.page.find_element(scripts::OWNER_GROUP_INPUT).await.context("campo Group do Select Owner")?;
        el.click().await?;
        el.type_str(&term).await?;
        sleep_ms(300).await;
        let names = match owner_search(s, &term).await {
            Ok(n) => n,
            Err(e) => {
                owner_cancel(s).await;
                bail!("{group} Owner: {e}");
            }
        };
        let name = match choose_owner(owner, &names) {
            Ok(n) => n.to_string(),
            Err(e) => {
                last_err = e;
                owner_cancel(s).await;
                continue;
            }
        };
        // Seleciona a linha e confirma com OK (cliques reais).
        let picked = async {
            let r = click_marked(s, scripts::MARK_OWNER_ROW, &[json!(name)]).await?;
            if r["ok"].as_bool() != Some(true) {
                bail!("{}", r["error"].as_str().unwrap_or("linha do grupo não encontrada"));
            }
            sleep_ms(500).await;
            if !owner_rows(s).await.1.contains(&name) {
                bail!("a linha do grupo não ficou selecionada");
            }
            owner_button(s, "OK").await?;
            for _ in 0..30 {
                sleep_ms(300).await;
                if !owner_dialog_open(s).await {
                    return Ok(());
                }
            }
            bail!("diálogo não fechou após OK")
        };
        if let Err(e) = picked.await {
            owner_cancel(s).await;
            bail!("{group} Owner: {e}");
        }
        let c = s.eval(scripts::OWNER_CHECK, &[json!(du), json!(group)]).await?;
        if c["value"].as_str().map(str::trim) != Some(name.trim()) {
            bail!("{group} Owner: o campo ficou '{}'", c["value"].as_str().unwrap_or(""));
        }
        return Ok(());
    }
    bail!("{group} Owner: {last_err}")
}

/// Confere na grade (depois do save) os valores gravados.
async fn verify_du(s: &Session, du: &str, v: &Values, owner: &str) -> Result<()> {
    let st = s.eval(scripts::ROW_STATE, &[json!(du), json!(B2B), json!(MOS)]).await?;
    if st["ok"].as_bool() != Some(true) {
        bail!("{}", st["error"].as_str().unwrap_or("linha não encontrada"));
    }
    let mut diffs = Vec::new();
    let mut check = |what: &str, got: &Value, want: &str| {
        let g = got.as_str().unwrap_or("").trim();
        if g != want.trim() {
            diffs.push(format!("{what} = '{g}' (esperado '{want}')"));
        }
    };
    check("B2B_MOS Plan End", &st["b2b"]["plan"], &v.b2b_plan_end);
    check("B2B_MOS Owner", &st["b2b"]["owner"], owner);
    check("MOS Plan Start", &st["mos"]["planStart"], &v.mos_plan_start);
    check("MOS Frozen Config", &st["mos"]["plan"], &v.mos_frozen);
    check("MOS Final MOS (data)", &st["mos"]["finalMos"]["date"], &v.final_mos_date);
    check("MOS Final MOS (início)", &st["mos"]["finalMos"]["start"], FINAL_MOS_START);
    check("MOS Final MOS (fim)", &st["mos"]["finalMos"]["end"], FINAL_MOS_END);
    check("MOS Owner", &st["mos"]["owner"], owner);
    if diffs.is_empty() { Ok(()) } else { bail!("{}", diffs.join("; ")) }
}

/// Print da grade (DUs do email, B2B_MOS e Material On Site).
async fn take_print(s: &Session, job: &EmailJob, prints_dir: &Path, log: &Logger) -> Option<PathBuf> {
    let r = s.eval_or_null(scripts::PRINT_RECT, &[json!(B2B), json!(MOS)]).await;
    if r["ok"].as_bool() != Some(true) {
        log.log(format!("  ⚠️ Print do ISDP não gerado: {r}"));
        return None;
    }
    let f = |k: &str| r[k].as_f64().unwrap_or(0.0);
    let shot = async {
        let png = s.screenshot_clip(f("x"), f("y"), f("width"), f("height"), r["zoom"].as_f64().unwrap_or(1.0)).await?;
        std::fs::create_dir_all(prints_dir)?;
        let name = format!("ISDP_{}_{}.png", crate::email::safe_filename(&job.label).replace(' ', "_"), job.mw_wl);
        let path = prints_dir.join(name);
        std::fs::write(&path, png)?;
        anyhow::Ok(path)
    };
    match shot.await {
        Ok(p) => {
            log.log(format!("  ✓ Print: {}", p.display()));
            Some(p)
        }
        Err(e) => {
            log.log(format!("  ⚠️ Print do ISDP não gerado: {e}"));
            None
        }
    }
}

/// Descarta alterações não salvas recarregando a página.
async fn discard_changes(s: &Session, log: &Logger) {
    s.eval_or_null("() => { window.onbeforeunload = null; rpm.rpcloud.rolloutplanList.common.dataMap.clear(); return true; }", &[]).await;
    let _ = s.goto(ISDP_URL).await; // mesma URL → recarrega
    sleep_ms(3000).await;
    wait_grid(s, Duration::from_secs(60)).await;
    let pending = page_info(s).await["pending"].as_u64().unwrap_or(0);
    log.log(format!("  Alterações não salvas descartadas (página recarregada, {pending} pendente(s))."));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }

    #[test]
    fn valores_da_du() {
        let v = Values::new(d(2026, 12, 12), d(2026, 12, 11));
        assert_eq!(v.b2b_plan_end, "2026-12-12");
        assert_eq!(v.mos_plan_start, "2026-12-01");
        assert_eq!(v.mos_frozen, "2026-12-12");
        assert_eq!(v.final_mos_date, "2026-12-12");
        // MOS no mês seguinte: Plan Start continua sendo o 1º dia do mês atual.
        assert_eq!(Values::new(d(2027, 1, 15), d(2026, 12, 20)).mos_plan_start, "2026-12-01");
    }

    #[test]
    fn escolha_do_owner() {
        let names: Vec<String> = vec![
            "Premcell Consultoria em Telecomunicacoes LTDA".into(),
            "PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA.".into(),
        ];
        // Nome idêntico ao da planilha ganha.
        assert_eq!(choose_owner("PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA.", &names).unwrap(), names[1]);
        // Só parecido com dois → ambíguo.
        assert!(choose_owner("premcell consultoria em telecomunicacoes ltda", &names).is_err());
        let one = vec!["CGS - CALLTERCON GESTAO DE SERVICOS EM TELECOMUNICACAO LTDA".to_string()];
        assert_eq!(choose_owner("cgs calltercon gestao de servicos em telecomunicacao ltda", &one).unwrap(), one[0]);
        assert!(choose_owner("CALLTERCON SERVICOS EM TELECOMUNICACAO LTDA - ME", &one).is_err());
    }

    #[test]
    fn filtro_de_grupos() {
        let filtered = vec!["PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA.".to_string()];
        assert!(filter_applied("PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA.", &filtered));
        assert!(filter_applied("PREMCELL", &filtered));
        // Lista ainda sem filtro (primeira página com outros grupos): não vale.
        let unfiltered = vec!["P&DC Facens".to_string(), "Premcell Consultoria em Telecomunicacoes LTDA".to_string()];
        assert!(!filter_applied("PREMCELL", &unfiltered));
        // Nenhum resultado é uma busca aplicada (o grupo não existe).
        assert!(filter_applied("XYZ", &[]));
    }

    #[test]
    fn termos_de_busca() {
        assert_eq!(
            owner_search_terms("PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA."),
            vec!["PREMCELL - CONSULTORIA EM TELECOMUNICACOES LTDA.".to_string(), "PREMCELL".to_string()]
        );
        assert_eq!(owner_search_terms("DELFIA SA"), vec!["DELFIA SA".to_string(), "DELFIA".to_string()]);
    }

    #[test]
    fn projeto_por_tipo() {
        assert_eq!(project_for("WL"), Some(PROJECT_WL));
        assert_eq!(project_for("MW"), Some(PROJECT_MW));
        assert_eq!(project_for("X"), None);
    }

    #[test]
    fn termos_que_faltam_no_campo() {
        let dus: Vec<String> = ["20260101000021", "20260101000022", "X1"].iter().map(|s| s.to_string()).collect();
        assert!(missing_terms("20260101000021,20260101000022,X1", &dus).is_empty());
        assert!(missing_terms("20260101000021, 20260101000022\nX1;", &dus).is_empty());
        // Texto cortado no meio da segunda DU: a parcial não conta.
        assert_eq!(missing_terms("20260101000021,2026010100", &dus), vec![&dus[1], &dus[2]]);
        assert_eq!(missing_terms("", &dus).len(), 3);
    }

    /// Página falsa da busca do ISDP: cada tecla trava a página 25 ms (grade
    /// grande) e, como o webix, o campo pesquisa sozinho 150 ms depois da
    /// última mudança; o Enter pesquisa na hora. `window.searches` guarda o
    /// texto de cada pesquisa. TRUNC = o campo corta o texto em 100 caracteres.
    const MOCK_SEARCH: &str = r#"<!doctype html><meta charset="utf-8">
<input ATTRS placeholder="Search Customer Site ID and DU ID"><script>
window.searches = [];
const i = document.querySelector('input'); let t;
const later = () => { clearTimeout(t); t = setTimeout(() => searches.push(i.value), 150); };
i.addEventListener('keydown', e => { const end = Date.now() + 25; while (Date.now() < end); if (e.key === 'Enter') { clearTimeout(t); searches.push(i.value); } });
i.addEventListener('keyup', e => { if (e.key !== 'Enter') later(); });
i.addEventListener('input', () => { if (TRUNC && i.value.length > 100) i.value = i.value.slice(0, 100); later(); });
</script>"#;

    /// Roda `type_search` na página falsa e devolve o resultado, as pesquisas feitas e o log.
    async fn mock_search(s: &Session, dir: &Path, attrs: &str, trunc: bool, dus: &[String]) -> (Result<()>, Vec<String>, String) {
        let page = dir.join(format!("isdp_{}.html", s.eval_or_null("() => Date.now()", &[]).await));
        std::fs::write(&page, MOCK_SEARCH.replace("ATTRS", attrs).replace("TRUNC", if trunc { "true" } else { "false" })).unwrap();
        s.goto(&format!("file:///{}", page.display().to_string().replace('\\', "/"))).await.unwrap();
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let r = type_search(s, dus, &Logger::new(move |l| sink.lock().unwrap().push(l))).await;
        sleep_ms(500).await;
        let list = s.eval_or_null("() => window.searches", &[]).await;
        let log = lines.lock().unwrap().join("\n");
        (r, list.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect(), log)
    }

    #[test]
    #[ignore = "abre o Chrome headless: cargo test busca_do_isdp -- --ignored"]
    fn busca_do_isdp_so_pesquisa_com_todas_as_dus() {
        let chrome = PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
        if !chrome.is_file() {
            eprintln!("Chrome não encontrado; teste pulado.");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let dus: Vec<String> = (0..60).map(|n| format!("2026010100{n:04}")).collect();
        let full = dus.join(",");
        crate::e2e::runtime().unwrap().block_on(async {
            let opts = crate::e2e::browser::LaunchOptions { chrome_path: chrome, profile_dir: dir.path().join("perfil"), headless: true };
            let s = Session::launch(&opts).await.unwrap();
            // Campo normal e campo com maxlength (o plano B põe o texto inteiro).
            for attrs in ["", r#"maxlength="200""#] {
                let (r, searches, log) = mock_search(&s, dir.path(), attrs, false, &dus).await;
                r.unwrap();
                assert!(log.contains("60 DU(s) no campo de busca"), "{log}");
                assert_eq!(log.contains("aceita até 200 caracteres"), !attrs.is_empty(), "{log}");
                // A limpeza do campo antes de colar conta como uma pesquisa vazia.
                let searches: Vec<&String> = searches.iter().filter(|v| !v.is_empty()).collect();
                assert!(!searches.is_empty() && searches.iter().all(|v| **v == full), "{attrs}: {searches:?}");
            }
            // Campo que não aceita o texto todo: erro claro antes do Enter.
            let (r, _, _) = mock_search(&s, dir.path(), "", true, &dus).await;
            let msg = format!("{:#}", r.unwrap_err());
            assert!(msg.contains("ficou com 6/60 DU(s)") && msg.contains("não foi feita"), "{msg}");
            s.close().await;
        });
    }
}
