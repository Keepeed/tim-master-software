//! PR Report no WSD (mbbbr.huawei.com), porte de tasks/get_base_wsd.py:
//! idioma em inglês → filtro da coluna OC (colar OCs → Fuzzy → Confirm) →
//! selecionar tudo → Download Report → PR Report → esperar SUCCESS → baixar.
//!
//! A busca Fuzzy pode trazer sites parecidos com os pedidos; a etapa 3 do
//! `pr::run` avisa quando a coluna Site Name tem valor fora da busca.
//!
//! Download (corrigido em 15/12, o programa ficava esperando sem clicar): a
//! linha é a `rowIndex-0` da lista de tarefas que tem a célula com o usuário
//! W3, e não a primeira `rowIndex-0` da página (a tabela de sites também tem
//! uma); o clique é no `span.operate_download_abled` visível da linha.
//!
//! Com FB2026, o prefixo vai só na busca. (A docstring do Python dizia que o
//! prefixo era removido do arquivo baixado, mas isso não estava implementado
//! e o arquivo já vem como o WSD gera.)

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde_json::json;

use super::scripts;
use super::web::{DownloadCapture, click_css, click_marked, click_text, click_text_wait, wait_js};
use crate::e2e::browser::{is_ok, sleep_ms};
use crate::e2e::{ExportOptions, MANUAL_LOGIN_TIMEOUT, Session, Target, open_logged_in};
use crate::log::Logger;

/// Página de task do WSD usada pelo automation-tool (WSD_URL do .env).
pub const DEFAULT_URL: &str =
    "https://mbbbr.huawei.com/mbb/nepsd/v3/web/design_nav/program_design/task/5865989653/mbb_task/4410dcab-3bd1-4cbe-80db-cafc0ec3d437";
pub const URL_MARK: &str = "mbbbr.huawei.com";

/// Termos da busca: cada OC com o prefixo (FB2026) se houver.
pub fn search_terms(ocs: &[String], prefix: Option<&str>) -> Vec<String> {
    ocs.iter().map(|oc| format!("{}{oc}", prefix.unwrap_or(""))).collect()
}

/// Texto do filtro: um termo por linha.
pub fn search_text(ocs: &[String], prefix: Option<&str>) -> String {
    search_terms(ocs, prefix).join("\n")
}

pub struct WsdRequest<'a> {
    pub url: &'a str,
    pub ocs: &'a [String],
    pub prefix: Option<&'a str>,
    pub dest: &'a Path,
}

/// Cola o texto no campo do filtro visível.
async fn fill_filter(s: &Session, text: &str) -> Result<()> {
    let filled = s.eval(scripts::WSD_FILL_FILTER, &[json!(scripts::WSD_FILTER_INPUT), json!(text)]).await?;
    if !is_ok(&filled) {
        bail!("Não consegui preencher o filtro de OCs: {filled}");
    }
    Ok(())
}

/// Termos da busca que não estão no campo do filtro agora.
async fn filter_missing(s: &Session, terms: &[String]) -> Vec<String> {
    let r = s.eval_or_null(scripts::WSD_FILTER_VALUE, &[json!(scripts::WSD_FILTER_INPUT)]).await;
    crate::isdp::missing_terms(r["value"].as_str().unwrap_or(""), terms).into_iter().cloned().collect()
}

/// Baixa o relatório para `req.dest` (pode vir .xlsm, .xlsx ou .zip).
pub async fn download_pr_report(s: &mut Session, req: &WsdRequest<'_>, opts: &ExportOptions, log: &Logger) -> Result<PathBuf> {
    // `Target` guarda &'static str; a URL vem da configuração (uma por execução).
    let url: &'static str = Box::leak(req.url.trim().to_string().into_boxed_str());
    let target = Target { name: "WSD", url, url_mark: URL_MARK, ready_js: scripts::WSD_READY };
    open_logged_in(s, &target, opts, log, MANUAL_LOGIN_TIMEOUT).await?;
    sleep_ms(1500).await;

    match s.eval_or_null(scripts::WSD_LANGUAGE, &[]).await.as_str() {
        Some("cn") => {
            log.log("  🌐 WSD em chinês — trocando para inglês...");
            click_text(s, "div", "中文(CN)", false, None).await?;
            sleep_ms(800).await;
            click_text_wait(s, "li, div, span, a", "English", true, None, Duration::from_secs(10)).await?;
            sleep_ms(3000).await;
            s.wait_ready(&target, Duration::from_secs(60)).await;
        }
        Some("en") => log.log("  🌐 WSD em inglês."),
        _ => log.log("  ⚠️ Idioma do WSD não identificado; seguindo."),
    }

    let text = search_text(req.ocs, req.prefix);
    log.log(format!(
        "  Filtrando {} OC(s){}...",
        req.ocs.len(),
        req.prefix.map(|p| format!(" com o prefixo {p}")).unwrap_or_default()
    ));
    click_css(s, scripts::WSD_FUNNEL, "Filtro da coluna OC").await?;
    if !wait_js(s, scripts::MARK_SELECTOR, &[json!(scripts::WSD_FILTER_INPUT)], Duration::from_secs(15)).await
        && !is_ok(&s.eval_or_null(scripts::MARK_SELECTOR, &[json!(scripts::WSD_FILTER_INPUT)]).await)
    {
        bail!("O campo do filtro (\"Multiple sites are separated\") não abriu.");
    }
    fill_filter(s, &text).await?;
    // Colar OCs → Fuzzy → Confirm (antes era o modo Exact).
    let fuzzy = click_marked(s, scripts::WSD_MARK_FUZZY, &[json!(scripts::WSD_FILTER_INPUT)]).await?;
    if !is_ok(&fuzzy) {
        bail!("Não achei a opção \"Fuzzy\" no filtro de OCs: {}", fuzzy["error"].as_str().unwrap_or("?"));
    }
    if wait_js(s, scripts::WSD_FUZZY_CHECKED, &[], Duration::from_secs(3)).await {
        log.log("  Busca em modo Fuzzy");
    } else {
        log.log("  ⚠️ Cliquei em \"Fuzzy\", mas não consegui confirmar que ficou selecionado; seguindo.");
    }
    sleep_ms(300).await;
    // Só confirma com todas as OCs no campo (o clique no Fuzzy vem no meio).
    let terms = search_terms(req.ocs, req.prefix);
    let missing = filter_missing(s, &terms).await;
    if !missing.is_empty() {
        log.log(format!("  ⚠️ O filtro perdeu {} OC(s); preenchendo de novo...", missing.len()));
        fill_filter(s, &text).await?;
        let missing = filter_missing(s, &terms).await;
        if !missing.is_empty() {
            bail!(
                "O filtro do WSD ficou com {}/{} OC(s); faltaram: {}. A pesquisa não foi feita.",
                terms.len() - missing.len(),
                terms.len(),
                missing.iter().take(10).map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            );
        }
    }
    log.log(format!("  ✓ {} OC(s) no filtro", terms.len()));
    click_text(s, "button", "Confirm", true, None).await?;

    let start = Instant::now();
    while s.eval_or_null(scripts::WSD_ROW_COUNT, &[]).await.as_u64().unwrap_or(0) == 0 {
        if start.elapsed() > Duration::from_secs(60) {
            bail!("Nenhuma das OCs apareceu no WSD em 60 s.");
        }
        sleep_ms(1000).await;
    }
    sleep_ms(1500).await;
    let rows = s.eval_or_null(scripts::WSD_ROW_COUNT, &[]).await.as_u64().unwrap_or(0);
    log.log(format!("  ✓ {rows} linha(s) no WSD"));

    click_css(s, scripts::WSD_SELECT_ALL, "Selecionar todas as linhas").await?;
    sleep_ms(800).await;

    let capture = DownloadCapture::start(s, req.dest).await?;
    log.log("  Download Report → PR Report...");
    click_css(s, r#"[title="Download Report"]"#, "Botão Download Report").await?;
    sleep_ms(800).await;
    let requested = chrono::Local::now().naive_local();
    click_text_wait(s, "li, span, div, a, button", "PR Report", true, None, Duration::from_secs(10)).await?;

    // Processando: o indicador "PAUSE" aparece e some quando termina.
    wait_js(s, scripts::WSD_PAUSE_VISIBLE, &[], Duration::from_secs(5)).await;
    log.log("  ⏳ Aguardando o WSD gerar o relatório...");
    if !s.wait_until(&format!("() => !({})()", scripts::WSD_PAUSE_VISIBLE.trim()), Duration::from_secs(600)).await {
        bail!("O WSD não terminou de gerar o relatório em 10 min.");
    }
    let row = wait_report_row(s, &opts.username, requested, log).await?;
    log.log(format!(
        "  Relatório pronto: {} · SUCCESS{}",
        row["time"].as_str().filter(|t| !t.is_empty()).unwrap_or("?"),
        row["file"].as_str().filter(|f| !f.is_empty()).map(|f| format!(" · {f}")).unwrap_or_default()
    ));
    click_download(s, &capture, &w3_id(&opts.username), log).await?;
    let path = capture.wait(req.dest, Duration::from_secs(180)).await?;
    log.log(format!("  ✅ PR Report baixado: {}", path.display()));
    Ok(path)
}

/// Usuário W3 como aparece na lista de tarefas do WSD (sem domínio/e-mail).
pub fn w3_id(username: &str) -> String {
    let u = username.trim();
    let u = u.rsplit('\\').next().unwrap_or(u);
    u.split('@').next().unwrap_or(u).trim().to_string()
}

/// O horário da linha ("2026-12-15 10:46:39") é de antes do pedido (com 5 min
/// de folga para diferença de relógio)? `None` se não deu para ler.
pub fn row_older_than(time: &str, requested: chrono::NaiveDateTime) -> Option<bool> {
    let t = time.trim();
    let parsed = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M"))
        .ok()?;
    Some(parsed < requested - chrono::Duration::minutes(5))
}

/// Espera a linha 0 da lista de tarefas com o usuário W3 ficar SUCCESS e com
/// download. Uma linha de antes do pedido (relatório anterior) não serve.
async fn wait_report_row(s: &Session, username: &str, requested: chrono::NaiveDateTime, log: &Logger) -> Result<serde_json::Value> {
    let user = w3_id(username);
    if user.is_empty() {
        log.log("  ⚠️ Usuário W3 não configurado: a linha do relatório é escolhida sem conferir o usuário.");
    }
    let start = Instant::now();
    let mut warned_old = String::new();
    loop {
        let row = s.eval_or_null(scripts::WSD_REPORT_ROW, &[json!(user), json!("")]).await;
        let time = row["time"].as_str().unwrap_or("");
        let old = row_older_than(time, requested) == Some(true);
        if old && warned_old != time {
            log.log(format!("  ⏳ A linha 1 é um relatório anterior ({time}); esperando o novo..."));
            warned_old = time.to_string();
        }
        if !old && row["success"].as_bool() == Some(true) && row["download"].as_bool() == Some(true) {
            return Ok(row);
        }
        if start.elapsed() > Duration::from_secs(180) {
            if row["row"].as_bool() != Some(true) {
                let seen = row["rows"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" / "));
                bail!(
                    "Não achei, em 3 min, a linha 1 da lista de relatórios com o usuário {}. Linhas 1 na página: {}",
                    if user.is_empty() { "(não configurado)" } else { user.as_str() },
                    seen.filter(|s| !s.is_empty()).unwrap_or_else(|| "nenhuma".into())
                );
            }
            if old {
                bail!("O relatório novo não apareceu em 3 min (a linha 1 ainda é o de {time}).");
            }
            bail!("O relatório não ficou SUCCESS em 3 min (linha 1: {}).", row["text"].as_str().unwrap_or("?"));
        }
        sleep_ms(1500).await;
    }
}

/// Clica no ícone de download da linha (`span.operate_download_abled`) e
/// confere que o download começou; se não, tenta o item "Download" em volta
/// dele e depois o ícone de novo.
async fn click_download(s: &Session, capture: &DownloadCapture, user: &str, log: &Logger) -> Result<()> {
    let mut last_error = String::new();
    for (attempt, target) in [(1, "icon"), (2, "item"), (3, "icon")] {
        let r = click_marked(s, scripts::WSD_REPORT_ROW, &[json!(user), json!(target)]).await?;
        if !is_ok(&r) {
            last_error = r["error"].as_str().unwrap_or("?").to_string();
            log.log(format!("  ⚠️ {last_error} (tentativa {attempt}/3)"));
            sleep_ms(2000).await;
            continue;
        }
        if capture.started(Duration::from_secs(20)).await {
            return Ok(());
        }
        last_error = "o download não começou depois do clique".into();
        log.log(format!("  ⚠️ O download não começou (tentativa {attempt}/3); clicando de novo..."));
    }
    bail!("Não consegui baixar o PR Report: {last_error}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixo_so_na_busca() {
        let ocs = vec!["1000002".to_string(), "1000003".to_string()];
        assert_eq!(search_text(&ocs, None), "1000002\n1000003");
        assert_eq!(search_text(&ocs, Some("FB2026")), "FB20261000002\nFB20261000003");
        assert_eq!(search_terms(&ocs, Some("FB2026")), vec!["FB20261000002", "FB20261000003"]);
    }

    #[test]
    fn usuario_w3_da_lista_de_tarefas() {
        assert_eq!(w3_id(" x00000000 "), "x00000000");
        assert_eq!(w3_id("CHINA\\x00000000"), "x00000000");
        assert_eq!(w3_id("x00000000@empresa.com"), "x00000000");
        assert_eq!(w3_id(""), "");
    }

    #[test]
    fn relatorio_anterior_ao_pedido() {
        let pedido = chrono::NaiveDateTime::parse_from_str("2026-12-15 10:46:00", "%Y-%m-%d %H:%M:%S").unwrap();
        assert_eq!(row_older_than("2026-12-15 10:46:39", pedido), Some(false));
        // Folga de 5 min para relógios diferentes.
        assert_eq!(row_older_than("2026-12-15 10:42:00", pedido), Some(false));
        assert_eq!(row_older_than("2026-12-15 10:40:59", pedido), Some(true));
        assert_eq!(row_older_than("2026-12-14 18:00", pedido), Some(true));
        assert_eq!(row_older_than("", pedido), None);
    }

    /// Lista de tarefas falsa do WSD, no formato da linha real (15/12):
    /// - antes dela, a tabela de sites com outra linha `rowIndex-0` (que também
    ///   tem o usuário, numa coluna qualquer);
    /// - cada linha em duas cópias com o mesmo `rowid` (tabela principal com a
    ///   coluna de ações invisível + camada da coluna fixa com só ela visível);
    /// - no começo, a linha 0 é um relatório de ontem; depois de 2 s entra o
    ///   novo, RUNNING, que vira SUCCESS depois de 4 s;
    /// - o clique no item Download baixa `<data-auto-id>` (blob).
    const MOCK_TASKS: &str = r#"<!doctype html><meta charset="utf-8">
<style>.design_icon { display: inline-block; width: 16px; height: 16px; background: #888; } td { padding: 4px; }</style>
<div class="common-table vxe-table vxe-table--render-default"><table><tbody>
<tr rowid="row_5" class="vxe-body--row rowIndex-0"><td><div class="vxe-cell"><span class="vxe-cell--label">1000004</span></div></td>
<td><div class="vxe-cell"><span class="vxe-cell--label">x00000000</span></div></td></tr></tbody></table></div>
<div class="common-table vxe-table vxe-table--render-default">
<table><tbody id="main"></tbody></table><table><tbody id="fixed"></tbody></table></div>
<script>
window.clicks = [];
const pad = n => String(n).padStart(2, '0');
const fmt = d => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
const cells = (id, time, status, hideData) => {
  const h = hideData ? ' style="visibility:hidden"' : '', a = hideData ? '' : ' style="visibility:hidden"';
  return `<td${h}><div class="vxe-cell"><span class="vxe-cell--label">${time}</span></div></td>`
    + `<td${h}><div class="vxe-cell"><span class="vxe-cell--label">x00000000</span></div></td>`
    + `<td${h}><div class="vxe-cell"><div title="PR Report"><div>PR Report</div></div></div></td>`
    + `<td${h}><div class="vxe-cell"><span title="Result"><span><span class="site_list_icon ${status}"></span></span><a title="${status}">${status}</a></span></div></td>`
    + `<td${a}><div class="vxe-cell"><div title="ABORTED" class="operation_item"><span class="design_icon_all task_termination_disabled"></span></div>`
    + `<div title="Download" class="operation_item" data-auto-id="${id}.zip"><span class="design_icon operate_download_abled"></span></div></div></td>`;
};
const render = list => {
  const tr = (r, i, hideData) => `<tr rowid="${r.id}" class="vxe-body--row rowIndex-${i}">${cells(r.id, r.time, r.status, hideData)}</tr>`;
  document.getElementById('main').innerHTML = list.map((r, i) => tr(r, i, false)).join('');
  document.getElementById('fixed').innerHTML = list.map((r, i) => tr(r, i, true)).join('');
};
const old = { id: 'row_100', time: fmt(new Date(Date.now() - 86400000)), status: 'SUCCESS' };
const novo = { id: 'row_111', time: fmt(new Date()), status: 'RUNNING' };
render([old]);
setTimeout(() => render([novo, old]), 2000);
setTimeout(() => { novo.status = 'SUCCESS'; render([novo, old]); }, 4000);
document.addEventListener('click', e => {
  const item = e.target.closest('.operation_item[title="Download"]');
  if (!item) return;
  clicks.push(item.getAttribute('data-auto-id'));
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob(['PK-teste'])); a.download = item.getAttribute('data-auto-id');
  document.body.appendChild(a); a.click();
});
</script>"#;

    #[test]
    #[ignore = "abre o Chrome headless: cargo test lista_de_tarefas -- --ignored"]
    fn lista_de_tarefas_baixa_a_linha_do_usuario() {
        use crate::e2e::browser::LaunchOptions;
        let chrome = PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
        if !chrome.is_file() {
            eprintln!("Chrome não encontrado; teste pulado.");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let page = dir.path().join("wsd_tarefas.html");
        std::fs::write(&page, MOCK_TASKS).unwrap();
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let log = Logger::new(move |l| sink.lock().unwrap().push(l));
        crate::e2e::runtime().unwrap().block_on(async {
            let opts = LaunchOptions { chrome_path: chrome, profile_dir: dir.path().join("perfil"), headless: true };
            let mut s = Session::launch(&opts).await.unwrap();
            s.goto(&format!("file:///{}", page.display().to_string().replace('\\', "/"))).await.unwrap();
            let capture = DownloadCapture::start(&s, dir.path()).await.unwrap();
            let requested = chrono::Local::now().naive_local();

            // Usuário que não está na lista: nenhuma linha.
            let none = s.eval(scripts::WSD_REPORT_ROW, &[json!("y11111111"), json!("")]).await.unwrap();
            assert_eq!(none["row"], json!(false), "{none}");

            let row = wait_report_row(&s, "CHINA\\X00000000", requested, &log).await.unwrap();
            assert_eq!(row["file"], json!("row_111.zip"), "{row}");
            click_download(&s, &capture, "x00000000", &log).await.unwrap();
            let path = capture.wait(dir.path(), Duration::from_secs(30)).await.unwrap();
            assert_eq!(path.file_name().unwrap(), "row_111.zip");
            assert_eq!(s.eval("() => window.clicks", &[]).await.unwrap(), json!(["row_111.zip"]));
            let text = lines.lock().unwrap().join("\n");
            assert!(text.contains("relatório anterior"), "{text}");
            assert!(!text.contains("não começou"), "{text}");
            s.shutdown().await;
        });
    }
}
