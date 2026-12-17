//! Diagnóstico (subcomando oculto `probe`): abre um Chrome com porta de
//! depuração e, em chamadas separadas, conecta nele para inspecionar a página
//! (scripts, HTML, prints, digitação). O login é feito uma vez só, na janela
//! aberta, e o Chrome continua aberto entre as chamadas.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::e2e::{ExportOptions, Session, Target, ensure_login, runtime};
use crate::log::Logger;

#[derive(Debug, Default)]
pub struct ProbeActions {
    /// Fazer login (automático com as credenciais salvas, senão manual) e
    /// esperar até N segundos pela página do alvo
    pub login: Option<u64>,
    /// "LARGURAxALTURA" (CSS px) durante esta conexão
    pub viewport: Option<String>,
    pub goto: Option<String>,
    pub wait_ready: Option<u64>,
    pub click: Option<String>,
    pub type_into: Option<String>,
    pub text: Option<String>,
    pub enter: bool,
    pub sleep_ms: Option<u64>,
    pub js: Option<PathBuf>,
    pub args: Vec<String>,
    pub html: Option<PathBuf>,
    pub shot: Option<PathBuf>,
    pub full: bool,
}

/// Abre um Chrome visível com o perfil da ferramenta e porta de depuração
/// (só em 127.0.0.1) e não espera ele fechar.
pub fn launch_debug_chrome(chrome: &Path, profile: &Path, port: u16, url: &str) -> Result<()> {
    std::fs::create_dir_all(profile)?;
    std::process::Command::new(chrome)
        .arg(format!("--remote-debugging-port={port}"))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--ignore-certificate-errors")
        .arg("--no-first-run")
        .arg("--window-size=1440,900")
        .arg(url)
        .spawn()
        .with_context(|| format!("Não foi possível abrir {}", chrome.display()))?;
    Ok(())
}

pub fn probe_blocking(port: u16, target: &Target, a: &ProbeActions, opts: &ExportOptions, log: &Logger) -> Result<()> {
    runtime()?.block_on(async {
        let mut s = Session::attach(port, target.url_mark).await?;
        let r = probe(&mut s, target, a, opts, log).await;
        s.shutdown().await;
        r
    })
}

async fn probe(s: &mut Session, target: &Target, a: &ProbeActions, opts: &ExportOptions, log: &Logger) -> Result<()> {
    log.log(format!("Aba: {}", s.url().await));
    if let Some(secs) = a.login {
        let st = ensure_login(s, target, opts, log, Duration::from_secs(secs)).await?;
        log.log(format!("Login: {st:?}"));
        let ok = s.wait_ready(target, Duration::from_secs(secs)).await;
        log.log(if ok { "  página pronta" } else { "  ⚠️ página não ficou pronta" });
    }
    if let Some(v) = &a.viewport {
        let (w, h) = v.split_once('x').context("--viewport no formato 3600x1000")?;
        s.set_viewport(w.trim().parse()?, h.trim().parse()?).await?;
        crate::e2e::browser::sleep_ms(1500).await;
    }
    if let Some(url) = &a.goto {
        s.goto(url).await?;
    }
    if let Some(secs) = a.wait_ready {
        log.log(format!("Esperando a página do {} (até {secs} s)...", target.name));
        let ok = s.wait_ready(target, Duration::from_secs(secs)).await;
        log.log(if ok { "  pronta" } else { "  ⚠️ não ficou pronta" });
    }
    if let Some(sel) = &a.click {
        s.page.find_element(sel.as_str()).await.with_context(|| format!("Elemento {sel}"))?.click().await?;
        log.log(format!("Clicou em {sel}"));
    }
    if let Some(sel) = &a.type_into {
        let el = s.page.find_element(sel.as_str()).await.with_context(|| format!("Elemento {sel}"))?;
        el.click().await?;
        if let Some(t) = &a.text {
            el.type_str(t).await?;
        }
        if a.enter {
            el.press_key("Enter").await?;
        }
        log.log(format!("Digitou em {sel}"));
    }
    if let Some(ms) = a.sleep_ms {
        crate::e2e::browser::sleep_ms(ms).await;
    }
    if let Some(js) = &a.js {
        let code = std::fs::read_to_string(js).with_context(|| format!("Lendo {}", js.display()))?;
        let args: Vec<Value> = a
            .args
            .iter()
            .map(|x| serde_json::from_str(x).unwrap_or_else(|_| Value::String(x.clone())))
            .collect();
        let v = s.eval(&code, &args).await?;
        println!("{}", serde_json::to_string_pretty(&v)?);
    }
    if let Some(path) = &a.html {
        let html = s.eval("() => document.documentElement.outerHTML", &[]).await?;
        std::fs::write(path, html.as_str().unwrap_or_default())?;
        log.log(format!("HTML: {}", path.display()));
    }
    if let Some(path) = &a.shot {
        std::fs::write(path, s.screenshot_png(a.full).await?)?;
        log.log(format!("Print: {}", path.display()));
    }
    Ok(())
}
