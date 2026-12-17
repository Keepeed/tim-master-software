//! Download do arquivo exportado, a partir da página de downloads do User Center.
//!
//! 1. Pelo próprio Chrome: `Browser.setDownloadBehavior` aponta os downloads para
//!    uma pasta temporária, o link da linha 1 é clicado e esperamos o arquivo.
//! 2. Reserva: curl.exe com os cookies que o Chrome enviaria para o link (como o
//!    Python fazia), agora com `--fail` para detectar erro HTTP.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use chromiumoxide::cdp::browser_protocol::browser::{SetDownloadBehaviorBehavior, SetDownloadBehaviorParams};
use chromiumoxide::cdp::browser_protocol::network::GetCookiesParams;
use clap::ValueEnum;

use super::browser::{Session, is_ok, sleep_ms};
use super::scripts;
use crate::log::Logger;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum DownloadMode {
    /// Chrome primeiro; curl.exe se o Chrome falhar
    #[default]
    Auto,
    /// Só pelo Chrome
    Chrome,
    /// Só curl.exe
    Curl,
}

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Confere se o arquivo é um xlsx (zip) e não, por exemplo, uma página de erro.
pub fn check_xlsx(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path).with_context(|| format!("Não foi possível ler {}", path.display()))?;
    if bytes.len() < 4 || &bytes[..4] != b"PK\x03\x04" {
        let preview: String = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).chars().take(200).collect();
        bail!(
            "O arquivo baixado não é um xlsx válido ({} bytes). Início do conteúdo: {}",
            bytes.len(),
            preview.replace(['\r', '\n'], " ")
        );
    }
    Ok(())
}

pub async fn download(session: &Session, href: &str, dest: &Path, mode: DownloadMode, log: &Logger) -> Result<()> {
    match mode {
        DownloadMode::Chrome => via_chrome(session, href, dest, log).await,
        DownloadMode::Curl => via_curl(session, href, dest, log).await,
        DownloadMode::Auto => match via_chrome(session, href, dest, log).await {
            Ok(()) => Ok(()),
            Err(e) => {
                log.log(format!("  ⚠️ Download pelo Chrome falhou: {e:#}"));
                log.log("  Tentando pelo curl.exe...");
                via_curl(session, href, dest, log).await
            }
        },
    }
}

fn list_dir(dir: &Path) -> Vec<(PathBuf, u64)> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| Some((e.path(), e.metadata().ok()?.len())))
                .collect()
        })
        .unwrap_or_default()
}

async fn via_chrome(session: &Session, href: &str, dest: &Path, log: &Logger) -> Result<()> {
    log.log("  Baixando pelo Chrome...");
    let parent = dest.parent().context("destino sem pasta")?;
    let tmp = std::path::absolute(parent.join(format!(".download_{}", std::process::id())))?;
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;

    let params = SetDownloadBehaviorParams::builder()
        .behavior(SetDownloadBehaviorBehavior::Allow)
        .download_path(tmp.to_string_lossy().to_string())
        .events_enabled(true)
        .build()
        .map_err(|e| anyhow!(e))?;
    session.browser.execute(params).await.context("Chrome: setDownloadBehavior falhou")?;

    let clicked = session.eval_or_null(scripts::CLICK_DOWNLOAD_LINK, &[]).await;
    let mut opened_tab = false;
    if !is_ok(&clicked) {
        log.log("  Link não encontrado para clique; abrindo o endereço numa nova aba...");
        let _ = session.browser.new_page(href).await;
        opened_tab = true;
    }

    let start = Instant::now();
    let result = loop {
        let files = list_dir(&tmp);
        let in_progress = files.iter().any(|(p, _)| p.extension().is_some_and(|e| e == "crdownload" || e == "tmp"));
        if let Some((done, _)) = files
            .iter()
            .find(|(p, size)| *size > 0 && !p.extension().is_some_and(|e| e == "crdownload" || e == "tmp"))
        {
            break Ok(done.clone());
        }
        if !in_progress && !opened_tab && start.elapsed() > Duration::from_secs(20) {
            log.log("  O clique não iniciou download em 20 s; abrindo o endereço numa nova aba...");
            let _ = session.browser.new_page(href).await;
            opened_tab = true;
        }
        if start.elapsed() > Duration::from_secs(120) {
            break Err(anyhow!("o Chrome não concluiu o download em 120 s"));
        }
        sleep_ms(500).await;
    };

    let outcome = result.and_then(|file| {
        if dest.exists() {
            std::fs::remove_file(dest)?;
        }
        std::fs::rename(&file, dest).with_context(|| format!("Não foi possível mover {}", file.display()))?;
        check_xlsx(dest)
    });
    let _ = std::fs::remove_dir_all(&tmp);
    outcome
}

pub(crate) async fn via_curl(session: &Session, href: &str, dest: &Path, log: &Logger) -> Result<()> {
    log.log("  Baixando via curl.exe...");
    let cookies = session
        .page
        .execute(GetCookiesParams { urls: Some(vec![href.to_string()]) })
        .await
        .context("Chrome: não foi possível ler os cookies da sessão")?
        .result
        .cookies;
    let cookie_header = cookies.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ");

    // Cabeçalhos num arquivo temporário (`-H @arquivo`): a sessão não aparece na linha de comando.
    let parent = dest.parent().context("destino sem pasta")?;
    let headers = parent.join(format!(".curl_headers_{}.txt", std::process::id()));
    std::fs::write(&headers, format!("Cookie: {cookie_header}\r\nUser-Agent: {USER_AGENT}\r\n"))?;

    let (dest_s, headers_s, href_s) =
        (dest.to_string_lossy().to_string(), format!("@{}", headers.display()), href.to_string());
    let output = tokio::task::spawn_blocking(move || {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("curl.exe")
            .args(["-k", "-sS", "-L", "--fail", "--max-time", "120", "-o", &dest_s, "-H", &headers_s, &href_s])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    })
    .await?;
    let _ = std::fs::remove_file(&headers);

    let output = output.context("Não foi possível executar curl.exe")?;
    if !output.status.success() {
        let _ = std::fs::remove_file(dest);
        bail!(
            "curl.exe falhou (código {:?}): {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    check_xlsx(dest)
}
