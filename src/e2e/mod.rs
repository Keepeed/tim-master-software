//! Export automático do E2E navegando a página no Chrome
//! (porte de `e2e_export_with_login` do tms_tool_gui.py, L339-586).
//!
//! Mesma sequência, tentativas e tempos de espera do Python. Diferenças:
//! - o arquivo é baixado direto na pasta datada do export;
//! - download pelo Chrome, com curl.exe de reserva;
//! - se o login falhar em modo headless, reabre o Chrome visível para login
//!   manual (o Python parava e pedia para desmarcar "Headless").

pub mod browser;
pub mod download;
pub mod scripts;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::config::{E2E_EXPORT_FILENAME, E2E_URL, USERCENTER_URL};
use crate::log::Logger;
use browser::{LaunchOptions, is_ok, sleep_ms};
pub use browser::{Session, Target};
pub use download::DownloadMode;

/// Relatório E2E (o `**/brazile2eReport*` do Python).
pub const E2E: Target =
    Target { name: "E2E", url: E2E_URL, url_mark: "brazile2eReport", ready_js: scripts::E2E_PAGE_READY };

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub chrome_path: PathBuf,
    pub profile_dir: PathBuf,
    pub headless: bool,
    pub username: String,
    pub password: String,
    pub download_mode: DownloadMode,
}

/// Espera pelo login manual no export (mesmo valor do Python).
pub const MANUAL_LOGIN_TIMEOUT: Duration = Duration::from_secs(120);

/// Como o login foi obtido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStatus {
    /// Já logado ao abrir o E2E: sessão do navegador ainda ativa ou SSO
    /// automático da VPN.
    SessionValid,
    /// Login automático com as credenciais salvas/informadas.
    AutoLogin,
    /// Login feito pelo usuário na janela do Chrome.
    ManualLogin,
}

impl LoginStatus {
    pub fn describe(self) -> &'static str {
        match self {
            Self::SessionValid => "já logado: sessão ativa ou login automático da VPN",
            Self::AutoLogin => "login automático com as credenciais",
            Self::ManualLogin => "login manual na janela do Chrome",
        }
    }
}

pub fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?)
}

pub fn launch_options(opts: &ExportOptions, headless: bool) -> LaunchOptions {
    LaunchOptions { chrome_path: opts.chrome_path.clone(), profile_dir: opts.profile_dir.clone(), headless }
}

/// Versão bloqueante (cria um runtime tokio próprio), para chamar da thread do pipeline.
pub fn export_blocking(du_list: &[String], dest_dir: &Path, opts: &ExportOptions, log: &Logger) -> Result<PathBuf> {
    runtime()?.block_on(async {
        let mut session = launch(opts, log).await?;
        let result = export(&mut session, du_list, dest_dir, opts, log).await;
        session.close().await;
        result
    })
}

/// Abre o Chrome com o perfil persistente (headless conforme as opções).
pub async fn launch(opts: &ExportOptions, log: &Logger) -> Result<Session> {
    log.log(format!("  Modo headless: {}", if opts.headless { "ATIVADO" } else { "DESATIVADO" }));
    Session::launch(&launch_options(opts, opts.headless)).await
}

/// Export numa sessão já aberta (a sessão continua aberta para os passos seguintes).
pub async fn export(session: &mut Session, du_list: &[String], dest_dir: &Path, opts: &ExportOptions, log: &Logger) -> Result<PathBuf> {
    log.log(format!("Iniciando export para {} DU(s)...", du_list.len()));
    run(session, du_list, dest_dir, opts, log).await
}

/// Teste de login: abre a página do alvo com o perfil do navegador, faz o login
/// (automático ou manual) e confere que a página abriu. Não altera nada.
pub fn login_test_blocking(opts: &ExportOptions, target: &Target, manual_timeout: Duration, log: &Logger) -> Result<LoginStatus> {
    runtime()?.block_on(login_test(opts, target, manual_timeout, log))
}

pub async fn login_test(opts: &ExportOptions, target: &Target, manual_timeout: Duration, log: &Logger) -> Result<LoginStatus> {
    log.log(format!("Teste de login no W3 / {}...", target.name));
    log.log(format!("  Perfil do navegador: {}", opts.profile_dir.display()));
    if opts.username.is_empty() || opts.password.is_empty() {
        log.log("  Credenciais: nenhuma salva — será pedido o login manual se a sessão tiver expirado");
    } else {
        log.log(format!("  Credenciais: usuário {}", opts.username));
    }

    let mut session = Session::launch(&launch_options(opts, opts.headless)).await?;
    let result = open_logged_in(&mut session, target, opts, log, manual_timeout).await;
    session.close().await;

    match &result {
        Ok(status) => log.log(format!("✅ Login OK ({}). A sessão fica salva para os próximos exports.", status.describe())),
        Err(e) => log.log(format!("❌ Teste de login falhou: {e}")),
    }
    result
}

/// Abre a página do alvo, faz o login se preciso e espera a página carregar.
pub async fn open_logged_in(
    session: &mut Session,
    target: &Target,
    opts: &ExportOptions,
    log: &Logger,
    manual_timeout: Duration,
) -> Result<LoginStatus> {
    log.log(format!("Abrindo {}...", target.name));
    session.goto(target.url).await?;
    sleep_ms(5000).await;
    let status = ensure_login(session, target, opts, log, manual_timeout).await?;
    if !session.wait_ready(target, Duration::from_secs(30)).await {
        bail!(
            "O login passou, mas a página do {} não abriu (página atual: {}). Verifique se o usuário tem acesso.",
            target.name,
            url_for_log(session).await
        );
    }
    Ok(status)
}

async fn is_login_page(s: &Session) -> bool {
    s.is_login_page().await
}

/// Login no W3 (L374-410 do Python): até 2 tentativas automáticas se houver
/// credenciais; depois, login manual na janela do Chrome (reabre visível se
/// estava headless) por até `manual_timeout`.
pub async fn ensure_login(
    session: &mut Session,
    target: &Target,
    opts: &ExportOptions,
    log: &Logger,
    manual_timeout: Duration,
) -> Result<LoginStatus> {
    if !session.settle_login_page(target, Duration::from_secs(15)).await {
        return Ok(LoginStatus::SessionValid);
    }
    log.log(format!("  Página de login: {}", url_for_log(session).await));

    if !opts.username.is_empty() && !opts.password.is_empty() {
        for attempt in 0..2 {
            log.log(if attempt == 0 { "Fazendo login automático no W3 SSO..." } else { "Tentando login novamente..." });
            w3_login(session, &opts.username, &opts.password, log).await;
            sleep_ms(5000).await;
            if !is_login_page(session).await {
                return Ok(LoginStatus::AutoLogin);
            }
        }
        log.log("⚠️ Login automático falhou (usuário/senha recusados ou verificação extra no W3).");
    } else {
        log.log("⚠️ Sessão expirada e nenhuma credencial salva.");
    }

    if opts.headless {
        log.log("  Abrindo o Chrome visível para login manual...");
        session.relaunch(&launch_options(opts, false)).await?;
        session.goto(target.url).await?;
    }
    log.log(format!(
        "Faça o login W3 na janela do Chrome. Aguardando login manual ({}s)...",
        manual_timeout.as_secs()
    ));
    if !session.wait_ready(target, manual_timeout).await {
        bail!("Timeout: login não concluído em {} s.", manual_timeout.as_secs());
    }
    log.log("Login detectado!");
    sleep_ms(3000).await;
    Ok(LoginStatus::ManualLogin)
}

/// Host + caminho da URL atual (sem query/fragmento, que podem levar tokens do SSO).
async fn url_for_log(s: &Session) -> String {
    let raw = s.url().await;
    match url::Url::parse(&raw) {
        Ok(u) => format!("{}{}", u.host_str().unwrap_or(""), u.path()),
        Err(_) => String::new(),
    }
}

async fn run(session: &mut Session, du_list: &[String], dest_dir: &Path, opts: &ExportOptions, log: &Logger) -> Result<PathBuf> {
    let du_ids = du_list.join(",");

    log.log("Abrindo E2E...");
    session.goto(E2E_URL).await?;
    sleep_ms(5000).await;

    ensure_login(session, &E2E, opts, log, MANUAL_LOGIN_TIMEOUT).await?;

    log.log("Fechando popups...");
    session.eval_or_null(scripts::DISMISS_POPUPS, &[]).await;
    sleep_ms(500).await;

    // ── Painel de busca (2 estágios) ──
    log.log("Expandindo painel de busca...");
    let adv_found = expand_search_flow(session, log).await;
    if !adv_found {
        log.log("⚠️ Painel de busca não expandido. Tentando continuar sem DU ID...");
    }
    sleep_ms(1000).await;

    // ── Campo DU ID ──
    if session.eval_or_null(scripts::HAS_DU_INPUT, &[]).await.as_bool() != Some(true) {
        log.log("⚠️ Campo DU ID não encontrado. Tentando fallback com input nativo...");
        let mut input_ok = false;
        for attempt in 1..=3 {
            session.wait_until("() => document.querySelectorAll('input').length > 0", Duration::from_secs(4)).await;
            let inputs = session.eval_or_null(scripts::VISIBLE_INPUTS, &[]).await;
            if inputs.as_array().is_some_and(|a| !a.is_empty()) {
                let first: Vec<Value> = inputs.as_array().unwrap().iter().take(5).cloned().collect();
                log.log(format!("  Inputs visíveis: {}", Value::Array(first)));
                input_ok = true;
                break;
            }
            log.log(format!("  Nenhum input visível (tentativa {attempt}/3)"));
            sleep_ms(2000).await;
        }
        if !input_ok {
            bail!("Nenhum input encontrado na página do E2E.");
        }
    }

    log.log(format!("Preenchendo DUs: {du_ids}"));
    let fill = session.eval_or_null(scripts::FILL_DU_ID, &[json!(du_ids)]).await;
    if !is_ok(&fill) {
        log.log(format!("⚠️ Erro ao preencher DU ID: {}", fill.get("error").cloned().unwrap_or(Value::Null)));
        let typed = async {
            let el = session.page.find_element(r#"input[placeholder="Please Input DU ID"]"#).await?;
            el.click().await?;
            el.type_str(&du_ids).await?;
            anyhow::Ok(())
        }
        .await;
        log.log(if typed.is_ok() { "  Fallback: digitou via teclado" } else { "  ❌ Falha no fallback de preenchimento" });
    }
    sleep_ms(1000).await;

    // ── Search / Export / Confirm ──
    log.log("Clicando Search...");
    if !click_with_retries(session, scripts::CLICK_SEARCH, 3, 2000, "Search", log).await {
        log.log("⚠️ Botão Search não encontrado, tentando continuar...");
    }
    sleep_ms(5000).await;

    log.log("Clicando Export...");
    if !click_with_retries(session, scripts::CLICK_EXPORT, 3, 2000, "Export", log).await {
        log.log("⚠️ Botão Export não encontrado, tentando continuar...");
    }
    sleep_ms(5000).await;

    log.log("Confirmando export...");
    for attempt in 1..=5 {
        if is_ok(&session.eval_or_null(scripts::CLICK_CONFIRM, &[]).await) {
            log.log(format!("  Confirm clicado (tentativa {attempt})"));
            break;
        }
        sleep_ms(2500).await;
    }
    sleep_ms(4000).await;

    // ── User Center ──
    log.log("Indo para página de downloads...");
    session.goto(USERCENTER_URL).await?;
    sleep_ms(5000).await;

    let mut info = Value::Null;
    for attempt in 0..10 {
        sleep_ms(2000).await;
        let r = session.eval_or_null(scripts::GET_DOWNLOAD_INFO, &[]).await;
        if is_ok(&r) {
            info = r;
            break;
        }
        if (attempt + 1) % 3 == 0 {
            session.reload().await;
            sleep_ms(5000).await;
        }
    }
    if !is_ok(&info) {
        bail!("Arquivo não encontrado no User Center.");
    }
    let href = info["href"].as_str().unwrap_or_default().to_string();
    log.log(format!("Arquivo: {}", info["text"].as_str().unwrap_or_default()));

    let dest = dest_dir.join(E2E_EXPORT_FILENAME);
    download::download(session, &href, &dest, opts.download_mode, log).await?;
    let size = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    log.log(format!("✅ Download OK ({size} bytes): {}", dest.display()));
    Ok(dest)
}

async fn click_with_retries(s: &Session, js: &str, tries: u32, wait_ms: u64, name: &str, log: &Logger) -> bool {
    for attempt in 1..=tries {
        if is_ok(&s.eval_or_null(js, &[]).await) {
            return true;
        }
        log.log(format!("  {name} tentativa {attempt}/{tries}..."));
        sleep_ms(wait_ms).await;
    }
    false
}

/// `expand_search_flow` do Python: até 10 tentativas de abrir o painel e ver o campo DU ID.
async fn expand_search_flow(s: &Session, log: &Logger) -> bool {
    for stage_attempt in 1..=10 {
        s.eval_or_null(scripts::DISMISS_POPUPS, &[]).await;
        sleep_ms(500).await;
        let r = s.eval_or_null(scripts::CLICK_ADVANCED_SEARCH, &[]).await;
        let stage = r.get("stage").and_then(Value::as_str).unwrap_or("").to_string();
        if is_ok(&r) {
            if s.wait_until(scripts::HAS_DU_INPUT, Duration::from_secs(6)).await {
                return true;
            }
        } else if stage == "search_condition_clicked" {
            sleep_ms(1500).await;
            for _ in 0..5 {
                if is_ok(&s.eval_or_null(scripts::CLICK_ADVANCED_SEARCH, &[]).await) {
                    if s.wait_until(scripts::HAS_DU_INPUT, Duration::from_secs(6)).await {
                        return true;
                    }
                    break;
                }
                sleep_ms(1000).await;
            }
        } else {
            log.log(format!("  Estágio '{stage}' — tentativa {stage_attempt}/10"));
            sleep_ms(3000).await;
        }
    }
    false
}

/// `_do_w3_login` do Python.
async fn w3_login(s: &Session, username: &str, password: &str, log: &Logger) {
    s.wait_until(
        r#"() => !!document.querySelector('input[name="userName"], input[name="username"], input[type="email"]')"#,
        Duration::from_secs(10),
    )
    .await;
    let r = s.eval_or_null(scripts::W3_FILL_FIELD, &[json!(scripts::W3_USER_SELECTORS), json!(username)]).await;
    if is_ok(&r) {
        log.log(format!("  Usuário preenchido ({})", r["selector"].as_str().unwrap_or("")));
    }
    sleep_ms(500).await;
    let r = s.eval_or_null(scripts::W3_FILL_FIELD, &[json!(scripts::W3_PASSWORD_SELECTORS), json!(password)]).await;
    if is_ok(&r) {
        log.log(format!("  Senha preenchida ({})", r["selector"].as_str().unwrap_or("")));
    }
    sleep_ms(500).await;
    let r = s.eval_or_null(scripts::W3_CLICK_SUBMIT, &[]).await;
    if is_ok(&r) {
        log.log(format!("  Botão de login clicado ({})", r["selector"].as_str().unwrap_or("")));
    }
    sleep_ms(3000).await;
}
