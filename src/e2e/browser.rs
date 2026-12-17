//! Chrome via CDP (chromiumoxide): abertura com o perfil persistente
//! `_browser_profile` (mantém a sessão do W3 SSO entre execuções) e utilitários.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use chromiumoxide::{Browser, BrowserConfig, Page};
use futures::StreamExt;
use serde_json::Value;

/// Página web atrás do login W3 (E2E, ISDP...).
#[derive(Debug, Clone, Copy)]
pub struct Target {
    pub name: &'static str,
    pub url: &'static str,
    /// Trecho da URL da página já aberta (fora do login).
    pub url_mark: &'static str,
    /// Script `() => bool`: elementos da página presentes (logado).
    pub ready_js: &'static str,
}

#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub chrome_path: PathBuf,
    pub profile_dir: PathBuf,
    pub headless: bool,
}

pub struct Session {
    pub browser: Browser,
    pub page: Page,
    handler: tokio::task::JoinHandle<()>,
    /// Conectado a um Chrome já aberto (não fecha o Chrome ao sair).
    attached: bool,
}

impl Session {
    pub async fn launch(opts: &LaunchOptions) -> Result<Self> {
        if !opts.chrome_path.exists() {
            return Err(anyhow!("Chrome não encontrado em {}", opts.chrome_path.display()));
        }
        std::fs::create_dir_all(&opts.profile_dir)?;
        let mut builder = BrowserConfig::builder()
            .chrome_executable(&opts.chrome_path)
            .user_data_dir(&opts.profile_dir)
            .window_size(1440, 900)
            .viewport(None)
            .arg("ignore-certificate-errors")
            .arg(("disable-blink-features", "AutomationControlled"))
            .launch_timeout(Duration::from_secs(60))
            .request_timeout(Duration::from_secs(60));
        builder = if opts.headless { builder.new_headless_mode() } else { builder.with_head() };
        let config = builder.build().map_err(|e| anyhow!(e))?;

        let (browser, mut handler) = Browser::launch(config).await.with_context(|| {
            format!(
                "Não foi possível abrir o Chrome. Verifique o caminho e se não há outro Chrome usando o perfil {}",
                opts.profile_dir.display()
            )
        })?;
        // O handler precisa ser consumido o tempo todo; erros de mensagens isoladas são ignorados.
        let handler = tokio::spawn(async move { while handler.next().await.is_some() {} });
        let page = browser.new_page("about:blank").await.context("Chrome: falha ao abrir aba")?;
        Ok(Self { browser, page, handler, attached: false })
    }

    /// Conecta a um Chrome já aberto com `--remote-debugging-port` e usa a aba
    /// cuja URL contém `url_mark` (ou a primeira aba). Ferramenta de diagnóstico.
    pub async fn attach(port: u16, url_mark: &str) -> Result<Self> {
        let (mut browser, mut handler) = Browser::connect(format!("http://127.0.0.1:{port}"))
            .await
            .with_context(|| format!("Nenhum Chrome com depuração na porta {port}"))?;
        let handler = tokio::spawn(async move { while handler.next().await.is_some() {} });
        browser.fetch_targets().await.context("Chrome: falha ao listar abas")?;
        sleep_ms(500).await;
        let mut chosen = None;
        for p in browser.pages().await? {
            let href = p.url().await.ok().flatten().unwrap_or_default();
            if href.contains(url_mark) || (chosen.is_none() && href.starts_with("http")) {
                let exact = href.contains(url_mark);
                chosen = Some(p);
                if exact {
                    break;
                }
            }
        }
        let page = chosen.ok_or_else(|| anyhow!("Nenhuma aba aberta no Chrome"))?;
        Ok(Self { browser, page, handler, attached: true })
    }

    pub async fn close(mut self) {
        self.shutdown().await;
    }

    /// Fecha o Chrome e espera o processo sair (libera o perfil para um novo Chrome).
    /// Numa sessão conectada (`attach`), só desconecta.
    pub async fn shutdown(&mut self) {
        if !self.attached {
            let _ = tokio::time::timeout(Duration::from_secs(10), self.browser.close()).await;
            let _ = tokio::time::timeout(Duration::from_secs(10), self.browser.wait()).await;
        }
        self.handler.abort();
    }

    /// Fecha este Chrome e abre outro no mesmo perfil (ex.: headless → visível).
    pub async fn relaunch(&mut self, opts: &LaunchOptions) -> Result<()> {
        self.shutdown().await;
        *self = Self::launch(opts).await?;
        Ok(())
    }

    /// URL atual lida da própria página (`location.href`). O `Page::url()` do
    /// chromiumoxide pode ficar desatualizado após redirecionamentos do SSO.
    pub async fn url(&self) -> String {
        if let Some(href) = self.eval_or_null("() => location.href", &[]).await.as_str() {
            return href.to_string();
        }
        self.page.url().await.ok().flatten().unwrap_or_default()
    }

    /// Página de login do W3: URL com "login" ou campo de senha visível.
    pub async fn is_login_page(&self) -> bool {
        self.url().await.to_lowercase().contains("login") || self.login_form_visible().await
    }

    /// Navega e espera o carregamento (até 60 s). Timeout não é fatal: o SPA do
    /// E2E e o ISDP às vezes demoram a disparar o "load" (o chromiumoxide desiste
    /// em 30 s com "Request timed out"), e as esperas seguintes cobrem isso.
    /// Se a aba já estiver nesse endereço, recarrega (ir para a mesma URL com
    /// "#" não recarrega a página e deixaria diálogos e filtros abertos).
    pub async fn goto(&self, url: &str) -> Result<()> {
        if self.url().await == url {
            // Sem o aviso "sair da página?" (ele travaria a recarga).
            self.eval_or_null("() => { window.onbeforeunload = null; return true; }", &[]).await;
            self.reload().await;
            return Ok(());
        }
        match tokio::time::timeout(Duration::from_secs(60), self.page.goto(url)).await {
            Ok(Ok(_)) | Err(_) => Ok(()),
            Ok(Err(chromiumoxide::error::CdpError::Timeout)) => Ok(()),
            Ok(Err(e)) => Err(e).with_context(|| format!("Falha ao abrir {url}")),
        }
    }

    pub async fn reload(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(60), self.page.reload()).await;
    }

    /// Executa `(js)(args...)` na página e devolve o valor em JSON.
    pub async fn eval(&self, js_fn: &str, args: &[Value]) -> Result<Value> {
        let args = args.iter().map(Value::to_string).collect::<Vec<_>>().join(", ");
        let expr = format!("({})({})", js_fn.trim(), args);
        let r = self.page.evaluate_expression(expr).await.context("Erro ao executar script na página")?;
        Ok(r.value().cloned().unwrap_or(Value::Null))
    }

    /// Como `eval`, mas erro de script (ex.: página navegando) vira `Null`.
    pub async fn eval_or_null(&self, js_fn: &str, args: &[Value]) -> Value {
        self.eval(js_fn, args).await.unwrap_or(Value::Null)
    }

    /// Espera até `js` (sem argumentos) devolver `true`, consultando a cada 500 ms.
    pub async fn wait_until(&self, js: &str, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            if self.eval_or_null(js, &[]).await.as_bool() == Some(true) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            sleep_ms(500).await;
        }
    }

    /// Elementos da página do alvo presentes.
    pub async fn page_ready(&self, target: &Target) -> bool {
        self.eval_or_null(target.ready_js, &[]).await.as_bool() == Some(true)
    }

    /// Espera a página do alvo aberta e logada. A URL sozinha não basta: o SPA
    /// abre no endereço da página e só segundos depois redireciona para o login.
    /// Vale se os elementos da página aparecerem, ou se a URL do alvo, sem
    /// login, ficar estável por 10 s (caso o layout da página mude).
    pub async fn wait_ready(&self, target: &Target, timeout: Duration) -> bool {
        let start = Instant::now();
        let mut stable_since: Option<Instant> = None;
        loop {
            if self.url().await.contains(target.url_mark) && !self.is_login_page().await {
                if self.page_ready(target).await {
                    return true;
                }
                if stable_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(10) {
                    return true;
                }
            } else {
                stable_since = None;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            sleep_ms(500).await;
        }
    }

    /// Logo após abrir o alvo: espera a página se decidir entre o formulário de
    /// login e a tela do alvo (até `timeout`). `true` = precisa de login.
    /// Passar pela URL de login sem formulário não conta: na VPN o SSO pode
    /// logar sozinho e seguir para a página. Esgotado o tempo, vale a URL atual.
    pub async fn settle_login_page(&self, target: &Target, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            if self.page_ready(target).await {
                return false;
            }
            if self.login_form_visible().await {
                return true;
            }
            if start.elapsed() >= timeout {
                return self.is_login_page().await;
            }
            sleep_ms(500).await;
        }
    }

    pub async fn login_form_visible(&self) -> bool {
        self.eval_or_null(crate::e2e::scripts::LOGIN_FORM_VISIBLE, &[]).await.as_bool() == Some(true)
    }

    /// PNG da área visível (`full_page` = página inteira).
    pub async fn screenshot_png(&self, full_page: bool) -> Result<Vec<u8>> {
        let params = chromiumoxide::page::ScreenshotParams::builder().full_page(full_page).build();
        self.page.screenshot(params).await.context("Falha ao capturar a tela")
    }

    /// PNG de um retângulo da página (coordenadas CSS da área visível).
    /// `zoom` = zoom do navegador na página (`devicePixelRatio` com a escala
    /// do dispositivo em 1): o recorte do CDP é em pixels de tela, então as
    /// coordenadas são convertidas e a imagem sai na resolução CSS.
    pub async fn screenshot_clip(&self, x: f64, y: f64, width: f64, height: f64, zoom: f64) -> Result<Vec<u8>> {
        use chromiumoxide::cdp::browser_protocol::page::Viewport;
        let z = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        let clip = Viewport { x: x * z, y: y * z, width: width * z, height: height * z, scale: 1.0 / z };
        let params = chromiumoxide::page::ScreenshotParams::builder().clip(clip).build();
        self.page.screenshot(params).await.context("Falha ao capturar a tela")
    }

    /// Simula uma janela de `width`×`height` (CSS px) só para esta conexão:
    /// grades virtualizadas (Webix) passam a desenhar mais colunas.
    pub async fn set_viewport(&self, width: i64, height: i64) -> Result<()> {
        use chromiumoxide::cdp::browser_protocol::emulation::SetDeviceMetricsOverrideParams;
        self.page
            .execute(SetDeviceMetricsOverrideParams::new(width, height, 1.0, false))
            .await
            .context("Falha ao ajustar o tamanho da página")?;
        self.set_focus_emulation(true).await;
        Ok(())
    }

    pub async fn clear_viewport(&self) {
        use chromiumoxide::cdp::browser_protocol::emulation::ClearDeviceMetricsOverrideParams;
        let _ = self.page.execute(ClearDeviceMetricsOverrideParams::default()).await;
        self.set_focus_emulation(false).await;
    }

    /// Faz a página agir como se a janela estivesse em foco. Sem isso, com o
    /// Chrome atrás de outras janelas, `blur()` não dispara o `onblur` dos campos.
    pub async fn set_focus_emulation(&self, enabled: bool) {
        use chromiumoxide::cdp::browser_protocol::emulation::SetFocusEmulationEnabledParams;
        let _ = self.page.execute(SetFocusEmulationEnabledParams::new(enabled)).await;
    }
}

pub async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// `resultado.get("ok")` dos scripts.
pub fn is_ok(v: &Value) -> bool {
    v.get("ok").and_then(Value::as_bool).unwrap_or(false)
}
