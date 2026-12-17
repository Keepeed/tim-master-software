//! Export da base do Rollout no ISDP (porte de tasks/get_base_rollout.py e
//! core/rollout_utils.py), reaproveitando o login, a troca de projeto e a
//! busca de DUs do passo ISDP do agendamento de MOS.
//!
//! Novo em relação ao Python: cada arquivo baixado passa por `accept` (as DUs
//! pedidas precisam estar nele). Um export antigo que ainda esteja na linha 1
//! da página de exports é descartado e a espera continua por outro arquivo.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::{Value, json};

use super::scripts;
use super::web::{DownloadCapture, click_css, click_marked, click_text, click_text_wait, page_opened_by_click};
use crate::e2e::browser::{is_ok, sleep_ms};
use crate::e2e::{ExportOptions, MANUAL_LOGIN_TIMEOUT, Session, open_logged_in};
use crate::isdp::{ISDP, ensure_project, ensure_template_named, page_info, search};
use crate::log::Logger;

/// Tentativas de achar o arquivo na página de exports (cada uma ~5 s).
const MAX_ATTEMPTS: u32 = 30;
const BUTTONS: &str = r#"button, [role="button"], input[type="button"], .webix_button, a"#;

/// Linhas por página para `n` DUs (regras do `N_linhas_rollout`).
pub fn page_size_for(n: usize) -> Result<Option<&'static str>> {
    Ok(match n {
        0..=15 => None,
        16..=30 => Some("30"),
        31..=50 => Some("50"),
        51..=100 => Some("100"),
        101..=500 => Some("500"),
        _ => bail!("{n} DUs: o ISDP mostra no máximo 500 linhas por página. Divida a emissão em partes de até 500 DUs."),
    })
}

pub struct RolloutRequest<'a> {
    pub project: &'a str,
    /// Template pessoal de colunas a selecionar antes do export (None = o atual).
    pub template: Option<&'a str>,
    pub dus: &'a [String],
    pub dest: &'a Path,
}

pub async fn export(
    s: &mut Session,
    req: &RolloutRequest<'_>,
    accept: &dyn Fn(&Path) -> Result<()>,
    opts: &ExportOptions,
    log: &Logger,
) -> Result<PathBuf> {
    let size = page_size_for(req.dus.len())?;
    open_logged_in(s, &ISDP, opts, log, MANUAL_LOGIN_TIMEOUT).await?;
    ensure_project(s, req.project, log).await?;
    match req.template {
        Some(t) if !t.trim().is_empty() => ensure_template_named(s, t.trim(), log).await?,
        _ => {
            let info = page_info(s).await;
            log.log(format!("  Template de colunas atual: {}", info["template"].as_str().unwrap_or("?")));
        }
    }

    log.log(format!("  Pesquisando {} DU(s)...", req.dus.len()));
    let mut found = search(s, req.dus, log).await?;
    if let Some(size) = size {
        log.log(format!("  Ajustando a grade para {size} linhas por página..."));
        let r = s.eval(scripts::SET_PAGE_SIZE, &[json!(size)]).await?;
        if !is_ok(&r) {
            log.log(format!("  ⚠️ {}", r["error"].as_str().unwrap_or("paginação não alterada")));
        }
        sleep_ms(1500).await;
        found = search(s, req.dus, log).await?; // de novo, para carregar todas as linhas
    }
    if found.is_empty() {
        bail!("Nenhuma das {} DU(s) apareceu no ISDP (projeto {}).", req.dus.len(), req.project);
    }
    let missing: Vec<&String> = req.dus.iter().filter(|d| !found.contains(d)).collect();
    log.log(format!("  ✓ {}/{} DU(s) na grade", found.len(), req.dus.len()));
    if !missing.is_empty() {
        log.log(format!("  ⚠️ Não encontradas no ISDP: {}", join(&missing)));
    }

    select_all(s, log).await?;

    log.log("  Exportando...");
    click_css(s, "#btnExportExcel_", "Botão de export").await?;
    sleep_ms(1500).await;
    click_text_wait(s, BUTTONS, "Export", true, Some("#btnExportExcel_"), Duration::from_secs(15)).await?;
    sleep_ms(2000).await;

    let mut link = Value::Null;
    for _ in 0..30 {
        link = s.eval_or_null(scripts::EXPORT_QUERY_LINK, &[]).await;
        if is_ok(&link) {
            break;
        }
        sleep_ms(1000).await;
    }
    if !is_ok(&link) {
        bail!("O link \"Export Query\" não apareceu depois do export.");
    }
    let href = link["href"].as_str().unwrap_or("").to_string();
    let export_page = if href.starts_with("http") {
        s.browser.new_page(href.as_str()).await?
    } else {
        page_opened_by_click(s, scripts::CLICK_TARGET, Duration::from_secs(30)).await?
    };

    // A página de exports vira a página da sessão durante o download.
    let main = std::mem::replace(&mut s.page, export_page);
    let result = download_from_export_page(s, req.dest, accept, opts, log).await;
    let export_page = std::mem::replace(&mut s.page, main);
    let _ = export_page.close().await;
    result
}

/// Marca todas as linhas pelo checkbox do cabeçalho e confere pela grade.
async fn select_all(s: &Session, log: &Logger) -> Result<()> {
    let before = s.eval_or_null(scripts::GRID_CHECKED, &[]).await;
    let total = before["total"].as_u64().unwrap_or(0);
    if before["col"].is_string() && total > 0 && before["checked"].as_u64() == Some(total) {
        return Ok(());
    }
    for _ in 0..2 {
        let r = click_marked(s, scripts::MARK_MASTER_CHECKBOX, &[]).await?;
        if !is_ok(&r) {
            bail!("Não consegui selecionar as linhas: {}", r["error"].as_str().unwrap_or("checkbox não encontrado"));
        }
        sleep_ms(800).await;
        let after = s.eval_or_null(scripts::GRID_CHECKED, &[]).await;
        if !after["col"].is_string() {
            log.log("  Linhas selecionadas (checkbox do cabeçalho).");
            return Ok(());
        }
        let (checked, total) = (after["checked"].as_u64().unwrap_or(0), after["total"].as_u64().unwrap_or(0));
        if checked == total && total > 0 {
            log.log(format!("  ✓ {checked} linha(s) selecionada(s)"));
            return Ok(());
        }
        // Algumas já estavam marcadas: o clique desmarcou tudo; clica de novo.
    }
    bail!("Não consegui selecionar todas as linhas da grade do ISDP.")
}

async fn download_from_export_page(
    s: &mut Session,
    dest: &Path,
    accept: &dyn Fn(&Path) -> Result<()>,
    _opts: &ExportOptions,
    log: &Logger,
) -> Result<PathBuf> {
    let capture = DownloadCapture::start(s, dest).await?;
    let mut rejected: HashSet<String> = HashSet::new();
    for attempt in 1..=MAX_ATTEMPTS {
        if click_text(s, BUTTONS, "Search", false, None).await.is_err() {
            log.log(format!("  Botão Search não encontrado (tentativa {attempt}/{MAX_ATTEMPTS})"));
        }
        sleep_ms(2000).await;
        let row = s.eval_or_null(scripts::EXPORT_ROW1_FILES, &[]).await;
        let file = row["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| Some((f["text"].as_str()?.to_string(), f["href"].as_str().unwrap_or("").to_string())))
            .find(|(name, _)| !rejected.contains(name));
        let Some((name, href)) = file else {
            log.log(format!("  ⏳ Arquivo ainda não disponível na linha 1 (tentativa {attempt}/{MAX_ATTEMPTS})..."));
            sleep_ms(3000).await;
            continue;
        };

        log.log(format!("  Arquivo na linha 1: {name}"));
        capture.clear();
        let pages_before: HashSet<String> =
            s.browser.pages().await?.iter().map(|p| p.target_id().as_ref().to_string()).collect();
        let r = click_marked(s, scripts::MARK_FILE_LINK, &[json!(name)]).await?;
        let downloaded = if is_ok(&r) { capture.wait(dest, Duration::from_secs(90)).await } else { Err(anyhow::anyhow!("link sumiu")) };
        // O clique no link pode abrir uma aba só para o download: fecha.
        for p in s.browser.pages().await.unwrap_or_default() {
            if !pages_before.contains(p.target_id().as_ref()) {
                let _ = p.close().await;
            }
        }
        let path = match downloaded {
            Ok(p) => p,
            Err(e) if href.starts_with("http") => {
                log.log(format!("  ⚠️ Download pelo Chrome falhou ({e:#}); tentando pelo curl.exe..."));
                let p = super::web::free_name(&dest.join(&name));
                crate::e2e::download::via_curl(s, &href, &p, log).await?;
                p
            }
            Err(e) => return Err(e),
        };
        match accept(&path) {
            Ok(()) => {
                log.log(format!("  ✅ Base do Rollout baixada: {}", path.display()));
                return Ok(path);
            }
            Err(e) => {
                log.log(format!("  ⚠️ {name} descartado: {e:#}. Esperando o export novo..."));
                let _ = std::fs::remove_file(&path);
                rejected.insert(name);
                sleep_ms(3000).await;
            }
        }
    }
    bail!("O arquivo do export não apareceu na página de exports após {MAX_ATTEMPTS} tentativas.")
}

fn join(items: &[&String]) -> String {
    let shown: Vec<&str> = items.iter().take(10).map(|s| s.as_str()).collect();
    let more = items.len().saturating_sub(shown.len());
    if more > 0 { format!("{} (+{more})", shown.join(", ")) } else { shown.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paginacao_como_o_python() {
        assert_eq!(page_size_for(15).unwrap(), None);
        assert_eq!(page_size_for(16).unwrap(), Some("30"));
        assert_eq!(page_size_for(50).unwrap(), Some("50"));
        assert_eq!(page_size_for(100).unwrap(), Some("100"));
        assert_eq!(page_size_for(500).unwrap(), Some("500"));
        assert!(page_size_for(501).is_err());
    }
}
