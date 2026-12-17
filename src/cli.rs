//! Subcomandos de linha de comando (para testes e uso avançado).
//! Usados pelos dois executáveis: `tms_tool.exe` (interface; sem subcomando
//! abre a janela) e `tms_tool_cli.exe` (console).

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::config::{Paths, default_base_dir, default_chrome_path};
use crate::contacts::Contacts;
use crate::e2e::{DownloadMode, E2E, ExportOptions, Target, export_blocking, login_test_blocking};
use crate::e2e_parse::parse_e2e;
use crate::isdp::probe::{ProbeActions, launch_debug_chrome, probe_blocking};
use crate::isdp::{ISDP, Mode as IsdpMode};
use crate::log::Logger;
use crate::pipeline::{RunOptions, Task, TaskOutcome, assemble, isdp_jobs, resolve_tasks, run_pipeline, validate_tasks};
use crate::pr::base::RolloutBase;
use crate::pr::dus::{Plan, SupplierInput, validate};
use crate::pr::report::Boq;
use crate::pr::{PrOptions, Project, Source, default_boq};
use crate::spazio::load_spazio;
use crate::state::AppState;

#[derive(Parser)]
#[command(
    name = "tms_tool",
    version,
    about = "TIM Master Software — agendamento de MOS por email, emissão de PR e Controle de VOs. Sem subcomando, abre a interface."
)]
pub struct Cli {
    /// Pasta do projeto (padrão: TMS_BASE_DIR ou a pasta do .exe)
    #[arg(long, global = true)]
    pub base_dir: Option<PathBuf>,

    /// Só a interface, para prints: sem robôs, bandeja, autostart, registro nem trava de instância
    #[arg(long)]
    pub preview: bool,

    /// Abrir só na bandeja (é assim que o Windows inicia o programa)
    #[arg(long)]
    pub hidden: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args, Clone)]
pub struct BrowserArgs {
    /// Rodar o Chrome sem janela
    #[arg(long)]
    headless: bool,
    /// Caminho do Chrome (padrão: TMS_CHROME_PATH ou o caminho padrão)
    #[arg(long)]
    chrome: Option<PathBuf>,
    /// Como baixar o arquivo exportado
    #[arg(long, value_enum, default_value_t = DownloadMode::Auto)]
    download_mode: DownloadMode,
    /// Usuário W3 (padrão: o salvo pela interface)
    #[arg(long)]
    user: Option<String>,
    /// Senha W3 (padrão: a salva; prefira `credentials set`, que não deixa a senha no histórico)
    #[arg(long)]
    password: Option<String>,
}

impl BrowserArgs {
    fn export_options(&self, paths: &Paths) -> ExportOptions {
        let (saved_user, saved_pass) = crate::credentials::load();
        ExportOptions {
            chrome_path: self.chrome.clone().unwrap_or_else(|| default_chrome_path().into()),
            profile_dir: paths.browser_profile(),
            headless: self.headless,
            username: self.user.clone().unwrap_or(saved_user),
            password: self.password.clone().unwrap_or(saved_pass),
            download_mode: self.download_mode,
        }
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Site {
    E2e,
    Isdp,
}

impl Site {
    fn target(self) -> &'static Target {
        match self {
            Site::E2e => &E2E,
            Site::Isdp => &ISDP,
        }
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Pipeline completo: export E2E (ou arquivo existente) → emails no Outlook.
    Run {
        /// JSON com a lista de tasks: [{supplier, du_list, mw_wl, mos_desired}]
        #[arg(long)]
        tasks: PathBuf,
        /// Usar um export já baixado em vez de exportar pelo navegador
        #[arg(long)]
        e2e_file: Option<PathBuf>,
        /// Salvar os emails como .msg em vez de abrir no Outlook
        #[arg(long)]
        save_msg: bool,
        /// Passo ISDP: fill (sem salvar), save ou dispatch. Sem a opção, pula o ISDP.
        #[arg(long, value_enum)]
        isdp: Option<IsdpMode>,
        #[command(flatten)]
        browser: BrowserArgs,
    },
    /// Só o export do E2E pelo navegador.
    E2eExport {
        /// DUs separadas por vírgula
        #[arg(long)]
        dus: String,
        /// Pasta de destino (padrão: E2E Export/AAAA/MM/DD.N)
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[command(flatten)]
        browser: BrowserArgs,
    },
    /// Credenciais W3 para o login automático (DPAPI: só este usuário do Windows consegue ler).
    Credentials {
        #[command(subcommand)]
        action: CredAction,
    },
    /// Testa o login no W3/E2E (sessão ativa, VPN, login automático ou manual), sem exportar nada.
    LoginTest {
        /// Segundos de espera pelo login manual na janela do Chrome
        #[arg(long, default_value_t = 300)]
        timeout: u64,
        /// Página a abrir
        #[arg(long, value_enum, default_value_t = Site::E2e)]
        target: Site,
        #[command(flatten)]
        browser: BrowserArgs,
    },
    /// Só o passo ISDP (B2B_MOS e Material On Site) para as tasks do JSON.
    Isdp {
        /// JSON com a lista de tasks: [{supplier, du_list, mw_wl, mos_desired}]
        #[arg(long)]
        tasks: PathBuf,
        /// fill = preencher e tirar o print sem salvar; save = salvar; dispatch = salvar e disparar
        #[arg(long, value_enum, default_value_t = IsdpMode::Fill)]
        mode: IsdpMode,
        /// Usar um Chrome já aberto com depuração nesta porta (diagnóstico)
        #[arg(long)]
        port: Option<u16>,
        #[command(flatten)]
        browser: BrowserArgs,
    },
    /// Diagnóstico: inspeciona uma página num Chrome aberto com porta de depuração.
    #[command(hide = true)]
    Probe {
        #[arg(long, default_value_t = 9333)]
        port: u16,
        /// Abrir um Chrome com depuração (perfil da ferramenta) na página do alvo e sair
        #[arg(long)]
        launch: bool,
        #[arg(long, value_enum, default_value_t = Site::Isdp)]
        target: Site,
        /// Fazer login (credenciais salvas, senão manual) esperando até N segundos
        #[arg(long)]
        login: Option<u64>,
        /// Simular janela LARGURAxALTURA (CSS px) durante esta conexão
        #[arg(long)]
        viewport: Option<String>,
        /// Navegar para esta URL
        #[arg(long)]
        goto: Option<String>,
        /// Esperar a página do alvo ficar pronta (segundos)
        #[arg(long)]
        wait_ready: Option<u64>,
        /// Clicar (mouse) no elemento do seletor CSS
        #[arg(long)]
        click: Option<String>,
        /// Clicar e digitar (teclado) no elemento do seletor CSS
        #[arg(long)]
        type_into: Option<String>,
        #[arg(long)]
        text: Option<String>,
        /// Pressionar Enter depois de digitar
        #[arg(long)]
        enter: bool,
        /// Esperar (ms) antes do script e do print
        #[arg(long)]
        sleep: Option<u64>,
        /// Script JS (expressão de função) a executar; o resultado sai em JSON
        #[arg(long)]
        js: Option<PathBuf>,
        /// Argumento do script (JSON ou texto); repetir para vários
        #[arg(long = "arg")]
        args: Vec<String>,
        /// Gravar o HTML da página
        #[arg(long)]
        html: Option<PathBuf>,
        /// Gravar um print (PNG)
        #[arg(long)]
        shot: Option<PathBuf>,
        /// Print da página inteira
        #[arg(long)]
        full: bool,
        #[command(flatten)]
        browser: BrowserArgs,
    },
    /// Emissão de PR (Rollout → OCs → PR Report do WSD → BOM Codes → Template WSD → histórico).
    Pr {
        #[command(subcommand)]
        action: PrAction,
    },
    /// Diagnósticos do Controle de VOs e do backup de planilhas (antes `VOControl.exe --parse` etc.).
    Vo {
        #[command(subcommand)]
        action: VoAction,
    },
    /// Monta tabelas e emails a partir de um export já baixado e grava o HTML.
    BuildEmails {
        #[arg(long)]
        e2e_file: PathBuf,
        #[arg(long)]
        tasks: PathBuf,
        /// Pasta onde gravar um .html por supplier
        #[arg(long)]
        out: PathBuf,
    },
}

/// Diagnósticos do Controle de VOs (`tms_tool vo ...`). Só `parse` e `snapshot-test` ficam no
/// computador; os outros abrem o navegador do robô no ISDP/OneBox de verdade.
#[derive(Subcommand)]
pub enum VoAction {
    /// Lê exports do ISDP num histórico descartável e mostra o que o painel mostraria.
    Parse {
        /// Exports (.xlsx); o nome com "Approved" é lido como Change Approval
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Você no ISDP, "Nome 12345678" (padrão: o da config do Controle de VOs)
        #[arg(long)]
        me: Option<String>,
    },
    /// Uma verificação completa no ISDP, com rastro no stderr. Atualiza o histórico real.
    CheckTest {
        /// Mostrar a janela do navegador
        #[arg(long)]
        visible: bool,
    },
    /// Apaga da lista de exports do ISDP os exports do robô que ficaram para trás. Não cria nenhum.
    CleanupExports,
    /// Change Query só pelo número das VOs: exporta, baixa, mostra e apaga o export. Não mexe no histórico.
    NumbersTest {
        /// Números separados por vírgula, ex.: 262047,262046
        numbers: String,
    },
    /// Copia uma planilha como o backup faz (com as alterações não salvas do Excel aberto).
    SnapshotTest { workbook: PathBuf, dest: PathBuf },
    /// Envia um arquivo a uma pasta do OneBox com a sessão do backup.
    UploadTest {
        url: String,
        file: PathBuf,
        /// Mostrar a janela do navegador
        #[arg(long)]
        visible: bool,
    },
}

fn vo_command(action: VoAction) {
    use crate::vo::diag;
    match action {
        VoAction::Parse { files, me } => diag::parse(&files, me),
        VoAction::CheckTest { visible } => diag::check_test(visible),
        VoAction::CleanupExports => diag::cleanup_exports(),
        VoAction::NumbersTest { numbers } => {
            let nos: Vec<String> = numbers.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            diag::numbers_test(&nos)
        }
        VoAction::SnapshotTest { workbook, dest } => diag::snapshot_test(&workbook, &dest),
        VoAction::UploadTest { url, file, visible } => diag::upload_test(&url, &file, visible),
    }
}

/// Blocos supplier → DUs da Emissão de PR.
#[derive(Args, Clone)]
pub struct PrBlocks {
    /// Bloco "Supplier=DU DU DU" (DUs separadas por espaço, vírgula ou linha); repetir para vários
    #[arg(long = "block")]
    blocks: Vec<String>,
    /// JSON com os blocos: [{"supplier": "...", "dus": "texto" ou ["DU", ...]}]
    #[arg(long)]
    blocks_file: Option<PathBuf>,
}

impl PrBlocks {
    fn inputs(&self) -> Result<Vec<SupplierInput>> {
        let mut out = Vec::new();
        for b in &self.blocks {
            let (supplier, dus) = b.split_once('=').with_context(|| format!("Bloco sem '=': {b}"))?;
            out.push(SupplierInput { supplier: supplier.trim().to_string(), du_text: dus.to_string() });
        }
        if let Some(path) = &self.blocks_file {
            #[derive(serde::Deserialize)]
            #[serde(untagged)]
            enum Dus {
                Text(String),
                List(Vec<String>),
            }
            #[derive(serde::Deserialize)]
            struct Block {
                supplier: String,
                dus: Dus,
            }
            let bytes = std::fs::read(path).with_context(|| format!("Lendo {}", path.display()))?;
            let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
            let blocks: Vec<Block> =
                serde_json::from_slice(bytes).with_context(|| format!("JSON de blocos inválido em {}", path.display()))?;
            out.extend(blocks.into_iter().map(|b| SupplierInput {
                supplier: b.supplier,
                du_text: match b.dus {
                    Dus::Text(t) => t,
                    Dus::List(l) => l.join("\n"),
                },
            }));
        }
        Ok(out)
    }

    /// Valida os blocos (mesmas regras da interface) e mostra os avisos.
    fn plan(&self, log: &Logger) -> Result<Plan> {
        let v = validate(&self.inputs()?);
        for w in &v.warnings {
            log.log(format!("⚠️ {w}"));
        }
        match v.plan {
            Some(plan) => Ok(plan),
            None => anyhow::bail!("Blocos inválidos:\n  {}", v.errors.join("\n  ")),
        }
    }
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)] // lido uma vez pelo clap
pub enum PrAction {
    /// Emissão completa. Sem --rollout-file/--pr-report-file, baixa pelo navegador.
    Run {
        #[command(flatten)]
        blocks: PrBlocks,
        /// Pasta de saída (pastas AAAAMMDD[.n] e historico_submissoes.xlsx); padrão: a da interface
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Project::Wl)]
        project: Project,
        /// Busca no WSD com o prefixo FB2026
        #[arg(long)]
        fb2026: bool,
        /// Requester (padrão: o da interface, senão o usuário W3 salvo)
        #[arg(long)]
        requester: Option<String>,
        /// BOQ para os BOM Codes (padrão: o da interface, senão o MACRO_BOQ em Documentos)
        #[arg(long)]
        boq: Option<PathBuf>,
        /// Não validar os BOM Codes
        #[arg(long, conflicts_with = "boq")]
        no_boq: bool,
        /// Template de colunas do ISDP para o export (padrão: o que estiver selecionado)
        #[arg(long)]
        isdp_template: Option<String>,
        /// Endereço da página de tarefas do WSD
        #[arg(long)]
        wsd_url: Option<String>,
        /// Export do Rollout já baixado
        #[arg(long)]
        rollout_file: Option<PathBuf>,
        /// PR Report já baixado (.xlsm/.xlsx/.zip); é copiado para a pasta da execução
        #[arg(long)]
        pr_report_file: Option<PathBuf>,
        #[command(flatten)]
        browser: BrowserArgs,
    },
    /// Só confere os blocos supplier → DUs (nada é baixado ou gravado).
    Check {
        #[command(flatten)]
        blocks: PrBlocks,
    },
    /// Trata um PR Report no lugar (sem --dry-run): BOM Codes OLD→NEW e as regras da
    /// macro ProcessarWSD (OC com código fora do BOQ sai; coluna A; coluna J 9222155→9999900).
    Bom {
        #[arg(long)]
        pr_report: PathBuf,
        /// Padrão: o MACRO_BOQ em Documentos
        #[arg(long)]
        boq: Option<PathBuf>,
        /// Sem BOQ: só as regras das colunas A e J
        #[arg(long, conflicts_with = "boq")]
        no_boq: bool,
        /// Só mostra o que seria feito
        #[arg(long)]
        dry_run: bool,
    },
    /// Gera só o Template WSD a partir de um export do Rollout.
    Template {
        #[command(flatten)]
        blocks: PrBlocks,
        #[arg(long)]
        rollout_file: PathBuf,
        #[arg(long)]
        requester: String,
        /// Pasta onde gravar o "Template WSD.xlsx"
        #[arg(long)]
        out: PathBuf,
    },
    /// Junta históricos antigos (ex.: os da versão Python) no da pasta de saída, sem duplicar.
    ImportHistory {
        #[arg(long)]
        output: PathBuf,
        /// historico_submissoes.xlsx a importar
        #[arg(required = true)]
        sources: Vec<PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum CredAction {
    /// Pede usuário e senha (a senha não aparece na tela) e salva
    Set,
    /// Mostra o usuário salvo
    Show,
    /// Apaga as credenciais salvas
    Clear,
}

/// No executável da interface (subsistema "windows"), liga a saída ao console
/// de onde ele foi chamado. Se a saída já estiver redirecionada, não mexe.
pub fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    let has_stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
    if !has_stdout {
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

fn prompt_line(prompt: &str) -> Result<String> {
    use std::io::Write;
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    // BOM: o PowerShell o insere ao redirecionar texto para um .exe
    Ok(line.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']).to_string())
}

/// Lê uma linha sem eco no console (senha). Se a entrada não for um console, lê normalmente.
fn prompt_hidden(prompt: &str) -> Result<String> {
    use windows::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    };
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) }?;
    let mut mode = CONSOLE_MODE::default();
    let is_console = unsafe { GetConsoleMode(handle, &mut mode) }.is_ok();
    if is_console {
        unsafe { SetConsoleMode(handle, CONSOLE_MODE(mode.0 & !ENABLE_ECHO_INPUT.0)) }?;
    }
    let line = prompt_line(prompt);
    if is_console {
        let _ = unsafe { SetConsoleMode(handle, mode) };
        println!();
    }
    line
}

fn credentials_command(action: CredAction) -> Result<()> {
    let file = crate::credentials::cred_file();
    match action {
        CredAction::Set => {
            let (saved_user, _) = crate::credentials::load();
            let hint = if saved_user.is_empty() { String::new() } else { format!(" [{saved_user}]") };
            let mut user = prompt_line(&format!("Usuário W3{hint}: "))?.trim().to_string();
            if user.is_empty() {
                user = saved_user;
            }
            anyhow::ensure!(!user.is_empty(), "Usuário vazio; nada foi salvo.");
            let password = prompt_hidden("Senha W3 (não aparece ao digitar): ")?;
            anyhow::ensure!(!password.is_empty(), "Senha vazia; nada foi salvo.");
            crate::credentials::save(&user, &password)?;
            println!("✅ Credenciais de {user} salvas em {}", file.display());
            println!("   Para testar: tms_tool_cli.exe login-test --headless");
        }
        CredAction::Show => match crate::credentials::load() {
            (u, _) if !u.is_empty() => println!("Usuário salvo: {u} ({})", file.display()),
            _ => println!("Nenhuma credencial salva."),
        },
        CredAction::Clear => {
            crate::credentials::clear();
            println!("Credenciais apagadas.");
        }
    }
    Ok(())
}

fn read_tasks(path: &PathBuf) -> Result<Vec<Task>> {
    let bytes = std::fs::read(path).with_context(|| format!("Lendo {}", path.display()))?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes); // BOM do Notepad/PowerShell
    serde_json::from_slice(bytes).with_context(|| format!("JSON de tasks inválido em {}", path.display()))
}

fn pr_command(action: PrAction, paths: &Paths, log: &Logger) -> Result<()> {
    let saved = AppState::load().pr;
    let or_saved = |v: Option<PathBuf>, saved: &str| v.or_else(|| (!saved.is_empty()).then(|| PathBuf::from(saved)));
    match action {
        PrAction::Run {
            blocks,
            output,
            project,
            fb2026,
            requester,
            boq,
            no_boq,
            isdp_template,
            wsd_url,
            rollout_file,
            pr_report_file,
            browser,
        } => {
            let plan = blocks.plan(log)?;
            let output = or_saved(output, &saved.output_dir)
                .context("Informe --output (pasta de saída das PRs); a interface ainda não tem uma salva.")?;
            let browser = browser.export_options(paths);
            let requester = requester
                .or_else(|| (!saved.requester.trim().is_empty()).then(|| saved.requester.clone()))
                .unwrap_or_else(|| browser.username.clone());
            let opts = PrOptions {
                output_dir: output,
                boq: if no_boq { None } else { Some(or_saved(boq, &saved.boq).unwrap_or_else(default_boq)) },
                requester,
                project,
                fb2026,
                isdp_template: isdp_template.unwrap_or_default(),
                wsd_url: wsd_url.unwrap_or_else(|| crate::pr::wsd::DEFAULT_URL.to_string()),
                rollout: rollout_file.map_or(Source::Download, Source::File),
                pr_report: pr_report_file.map_or(Source::Download, Source::File),
                browser,
            };
            let res = crate::pr::run_blocking(&plan, &opts, log)?;
            log.log(format!("📁 {}\n📄 {}\n📄 {}", res.folder.display(), res.template.display(), res.pr_report.display()));
        }
        PrAction::Check { blocks } => {
            let plan = blocks.plan(log)?;
            for (sup, dus) in &plan.suppliers {
                log.log(format!("{sup}: {} DU(s)", dus.len()));
            }
            log.log(format!("✓ {} DU(s) em {} supplier(s)", plan.dus.len(), plan.suppliers.len()));
        }
        PrAction::Bom { pr_report, boq, no_boq, dry_run } => {
            let boq = if no_boq {
                None
            } else {
                let path = boq.unwrap_or_else(default_boq);
                Some(Boq::load(&path).with_context(|| format!("BOQ {}", path.display()))?)
            };
            let t = crate::pr::report::treat(&pr_report, boq.as_ref(), !dry_run)?;
            let verb = if dry_run { "seria excluída" } else { "excluída" };
            if let Some(check) = &t.bom {
                log.log(format!(
                    "{} código(s) · {} já novo(s) · {} trocado(s) OLD→NEW · {} com {}",
                    check.checked,
                    check.already_new,
                    check.fixes.len(),
                    t.exempt,
                    crate::pr::report::EXEMPT_CODE
                ));
                for f in &check.fixes {
                    log.log(format!("  {}: {} → {}", f.cell, f.old, f.new));
                }
                for (cell, code) in &check.not_found {
                    log.log(format!("  fora do BOQ, linha sem OC {cell}: {code}"));
                }
            }
            for g in &t.removed {
                log.log(format!("  OC {} {verb} ({} linha(s)): {}", g.oc, g.rows, g.codes.join(", ")));
            }
            log.log(format!(
                "{}/{} linha(s) ficam · coluna A: {} ajustada(s) · coluna J: {} troca(s)",
                t.rows_left, t.rows_before, t.sites_trimmed, t.service_replaced
            ));
            for v in &t.odd_sites {
                log.log(format!("  ⚠️ coluna A cortada sem o prefixo FB2026: {v}"));
            }
        }
        PrAction::Template { blocks, rollout_file, requester, out } => {
            let plan = blocks.plan(log)?;
            let base = RolloutBase::load(&rollout_file)?;
            for col in &base.missing {
                log.log(format!("⚠️ Coluna '{col}' ausente no export: o campo fica vazio."));
            }
            let missing: Vec<&String> = plan.dus.iter().filter(|d| !base.contains(d)).collect();
            if !missing.is_empty() {
                log.log(format!("⚠️ {} DU(s) fora do export: {:?}", missing.len(), missing));
            }
            std::fs::create_dir_all(&out)?;
            let rows = crate::pr::template::build_rows(&plan, &base, requester.trim());
            let file = crate::pr::template::write(&out, &rows)?;
            log.log(format!("✅ {} ({} linha(s))", file.display(), rows.len()));
        }
        PrAction::ImportHistory { output, sources } => {
            let n = crate::pr::history::import(&output, &sources)?;
            log.log(format!("✅ {n} linha(s) nova(s) em {}", crate::pr::history::path_in(&output).display()));
        }
    }
    Ok(())
}

/// Executa um subcomando.
pub fn run(base_dir: Option<PathBuf>, command: Command) -> Result<()> {
    let paths = Paths::new(base_dir.unwrap_or_else(default_base_dir));
    let log = Logger::stdout();

    match command {
        Command::Run { tasks, e2e_file, save_msg, isdp, browser } => {
            let tasks = read_tasks(&tasks)?;
            let opts = RunOptions { auto_export: true, e2e_file, export: browser.export_options(&paths), save_msg, isdp };
            run_pipeline(&tasks, &paths, &opts, &log)?;
        }
        Command::E2eExport { dus, out_dir, browser } => {
            let du_list: Vec<String> = dus.split(',').map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).collect();
            let (dir, dated) = match out_dir {
                Some(d) => {
                    std::fs::create_dir_all(&d)?;
                    (d, false)
                }
                None => (crate::config::dated_folder(&paths.e2e_export_dir())?, true),
            };
            let result = export_blocking(&du_list, &dir, &browser.export_options(&paths), &log);
            if result.is_err() && dated {
                let _ = std::fs::remove_dir(&dir); // só remove se ficou vazia
            }
            let file = result?;
            let rows = parse_e2e(&file)?;
            log.log(format!("✓ {} linhas no export: {}", rows.len(), file.display()));
        }
        Command::Credentials { action } => credentials_command(action)?,
        Command::Vo { action } => vo_command(action),
        Command::LoginTest { timeout, target, browser } => {
            login_test_blocking(&browser.export_options(&paths), target.target(), Duration::from_secs(timeout), &log)?;
        }
        Command::Isdp { tasks, mode, port, browser } => {
            let tasks = read_tasks(&tasks)?;
            let contacts = Contacts::load(&paths.contacts())?;
            for w in validate_tasks(&tasks, &contacts)? {
                log.log(w);
            }
            let resolved = resolve_tasks(&tasks, &contacts)?;
            let jobs = isdp_jobs(&resolved, |_| true, &log);
            let prints = crate::config::dated_folder(&paths.isdp_prints_dir())?;
            let opts = browser.export_options(&paths);
            let results = match port {
                Some(port) => crate::e2e::runtime().and_then(|rt| {
                    rt.block_on(async {
                        let mut s = crate::e2e::Session::attach(port, ISDP.url_mark).await?;
                        let r = crate::isdp::run(&mut s, &jobs, mode, &prints, &opts, &log).await;
                        s.shutdown().await;
                        r
                    })
                }),
                None => crate::isdp::run_blocking(&jobs, mode, &prints, &opts, &log),
            };
            let _ = std::fs::remove_dir(&prints); // só remove se ficou vazia
            for (job, r) in jobs.iter().zip(&results?) {
                log.log(format!("{} ({}): ok {:?}, falhas {:?}", job.label, job.mw_wl, r.done, r.failed));
            }
        }
        Command::Probe {
            port,
            launch,
            target,
            login,
            viewport,
            goto,
            wait_ready,
            click,
            type_into,
            text,
            enter,
            sleep,
            js,
            args,
            html,
            shot,
            full,
            browser,
        } => {
            let target = target.target();
            let opts = browser.export_options(&paths);
            if launch {
                launch_debug_chrome(&opts.chrome_path, &opts.profile_dir, port, target.url)?;
                log.log(format!("Chrome aberto com depuração na porta {port}: {}", target.url));
            } else {
                let actions = ProbeActions {
                    login,
                    viewport,
                    goto,
                    wait_ready,
                    click,
                    type_into,
                    text,
                    enter,
                    sleep_ms: sleep,
                    js,
                    args,
                    html,
                    shot,
                    full,
                };
                probe_blocking(port, target, &actions, &opts, &log)?;
            }
        }
        Command::Pr { action } => pr_command(action, &paths, &log)?,
        Command::BuildEmails { e2e_file, tasks, out } => {
            let tasks = read_tasks(&tasks)?;
            let contacts = Contacts::load(&paths.contacts())?;
            for w in validate_tasks(&tasks, &contacts)? {
                log.log(w);
            }
            let resolved = resolve_tasks(&tasks, &contacts)?;
            let rows = parse_e2e(&e2e_file)?;
            log.log(format!("✓ {} linhas no export", rows.len()));
            let spazio_path = paths.find_spazio().context("Planilha Spazio*.xlsx não encontrada")?;
            let spazio = load_spazio(&spazio_path)?;
            log.log(format!("✓ Spazio {}: {} sites", spazio_path.display(), spazio.len()));

            std::fs::create_dir_all(&out)?;
            for outcome in assemble(&resolved, &contacts, &rows, &spazio, &log)? {
                if let TaskOutcome::Built { email, .. } = outcome {
                    let file = out.join(format!("{}.html", crate::email::safe_filename(&email.subject)));
                    std::fs::write(&file, &email.body)?;
                    log.log(format!("  Subject: {}\n  To: {}\n  CC: {}\n  → {}", email.subject, email.to, email.cc, file.display()));
                }
            }
        }
    }
    Ok(())
}
