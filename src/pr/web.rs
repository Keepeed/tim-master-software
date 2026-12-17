//! Utilitários de navegador do Emitir PR: clique real em elemento marcado,
//! espera por condição, aba aberta por um clique e captura de download.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use chromiumoxide::Page;
use chromiumoxide::cdp::browser_protocol::browser::{SetDownloadBehaviorBehavior, SetDownloadBehaviorParams};
use serde_json::{Value, json};

use super::scripts;
use crate::e2e::Session;
use crate::e2e::browser::sleep_ms;

/// Roda `mark_js(args)` e, se ele marcou um elemento, clica nele com o mouse.
pub async fn click_marked(s: &Session, mark_js: &str, args: &[Value]) -> Result<Value> {
    use chromiumoxide::error::CdpError;
    let r = s.eval(mark_js, args).await?;
    if r["ok"].as_bool() != Some(true) {
        return Ok(r);
    }
    let el = s.page.find_element(scripts::CLICK_TARGET).await.context("elemento marcado para o clique")?;
    match el.click().await {
        Ok(_) | Err(CdpError::Timeout) => Ok(r),
        Err(e) => Err(e).context("clique"),
    }
}

fn ensure_ok(r: Value, what: &str) -> Result<()> {
    if r["ok"].as_bool() == Some(true) {
        return Ok(());
    }
    bail!("{what}: {}", r["error"].as_str().unwrap_or("elemento não encontrado"))
}

/// Clica no primeiro elemento visível do seletor CSS.
pub async fn click_css(s: &Session, css: &str, what: &str) -> Result<()> {
    ensure_ok(click_marked(s, scripts::MARK_SELECTOR, &[json!(css)]).await?, what)
}

/// Clica no elemento visível (entre `sel`) com o texto exato.
pub async fn click_text(s: &Session, sel: &str, text: &str, last: bool, exclude: Option<&str>) -> Result<()> {
    let r = click_marked(s, scripts::MARK_BY_TEXT, &[json!(sel), json!(text), json!(last), json!(exclude)]).await?;
    ensure_ok(r, &format!("Botão/link \"{text}\""))
}

/// Tenta `click_text` até `timeout` (o elemento pode demorar a aparecer).
pub async fn click_text_wait(
    s: &Session,
    sel: &str,
    text: &str,
    last: bool,
    exclude: Option<&str>,
    timeout: Duration,
) -> Result<()> {
    let start = Instant::now();
    loop {
        match click_text(s, sel, text, last, exclude).await {
            Ok(()) => return Ok(()),
            Err(e) if start.elapsed() >= timeout => return Err(e),
            Err(_) => sleep_ms(500).await,
        }
    }
}

/// Espera `js(args)` devolver `true` (consulta a cada 500 ms).
pub async fn wait_js(s: &Session, js: &str, args: &[Value], timeout: Duration) -> bool {
    let args = args.iter().map(Value::to_string).collect::<Vec<_>>().join(", ");
    s.wait_until(&format!("() => ({})({args})", js.trim()), timeout).await
}

/// Clica (mouse) no elemento do seletor, que abre outra aba, e devolve a aba nova.
pub async fn page_opened_by_click(s: &mut Session, css: &str, timeout: Duration) -> Result<Page> {
    let _ = s.browser.fetch_targets().await;
    let before: HashSet<String> = s.browser.pages().await?.iter().map(|p| p.target_id().as_ref().to_string()).collect();
    s.page.find_element(css).await.context("elemento para abrir a aba")?.click().await.context("clique")?;
    let start = Instant::now();
    while start.elapsed() < timeout {
        sleep_ms(700).await;
        let _ = s.browser.fetch_targets().await;
        if let Some(p) = s.browser.pages().await?.into_iter().find(|p| !before.contains(p.target_id().as_ref())) {
            return Ok(p);
        }
    }
    bail!("Nenhuma aba nova abriu em {} s.", timeout.as_secs())
}

/// Pasta temporária de downloads: todo download do Chrome cai nela até `finish`.
pub struct DownloadCapture {
    dir: PathBuf,
}

impl DownloadCapture {
    pub async fn start(s: &Session, parent: &Path) -> Result<Self> {
        let dir = std::path::absolute(parent.join(format!(".download_{}", std::process::id())))?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let params = SetDownloadBehaviorParams::builder()
            .behavior(SetDownloadBehaviorBehavior::Allow)
            .download_path(dir.to_string_lossy().to_string())
            .events_enabled(true)
            .build()
            .map_err(|e| anyhow!(e))?;
        s.browser.execute(params).await.context("Chrome: setDownloadBehavior falhou")?;
        Ok(Self { dir })
    }

    fn partial(p: &Path) -> bool {
        p.extension().is_some_and(|e| e == "crdownload" || e == "tmp")
    }

    /// Espera um arquivo completo aparecer e o move para `dest_dir` (mesmo nome).
    pub async fn wait(&self, dest_dir: &Path, timeout: Duration) -> Result<PathBuf> {
        let start = Instant::now();
        let file = loop {
            let done = std::fs::read_dir(&self.dir)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .find(|p| !Self::partial(p) && std::fs::metadata(p).is_ok_and(|m| m.len() > 0));
            if let Some(f) = done {
                break f;
            }
            if start.elapsed() >= timeout {
                bail!("O download não terminou em {} s.", timeout.as_secs());
            }
            sleep_ms(500).await;
        };
        sleep_ms(300).await; // o Chrome renomeia e fecha o arquivo
        let name = file.file_name().context("download sem nome")?.to_os_string();
        let dest = free_name(&dest_dir.join(name));
        std::fs::rename(&file, &dest).or_else(|_| std::fs::copy(&file, &dest).map(|_| ()))
            .with_context(|| format!("Não foi possível mover o download para {}", dest.display()))?;
        Ok(dest)
    }

    /// Espera algum arquivo (mesmo parcial, .crdownload) aparecer: o download começou.
    pub async fn started(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            if std::fs::read_dir(&self.dir).into_iter().flatten().any(|e| e.is_ok()) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            sleep_ms(500).await;
        }
    }

    /// Esvazia a pasta (antes de uma nova tentativa).
    pub fn clear(&self) {
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

impl Drop for DownloadCapture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `arquivo.xlsx` → `arquivo (2).xlsx` se já existir.
pub fn free_name(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("sempre há um nome livre")
}
