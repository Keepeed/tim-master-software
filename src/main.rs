//! TMS_tool — interface gráfica. Com subcomando, roda a linha de comando
//! (a saída vai para o console de onde foi chamado; para uso interativo,
//! como `credentials set`, use o `tms_tool_cli.exe`).
//!
//! `--hidden` (autostart do Windows) abre só na bandeja; `--preview` abre só a
//! interface, sem robôs, bandeja, autostart, registro nem trava de instância.

#![windows_subsystem = "windows"]

use clap::Parser;
use tms_tool::cli::{Cli, attach_parent_console, run};
use tms_tool::vo;

fn main() -> anyhow::Result<()> {
    // O Windows às vezes inicia o programa com `__COMPAT_LAYER` (ex.: "DetectorsAppHealth");
    // um navegador que o herda se fecha e reabre sozinho, e o robô perde o processo que abriu.
    // Vale para o Chrome do TMS e para os navegadores dos robôs (ver `vo::browser::COMPAT_ENV`).
    // SAFETY: primeira coisa do main, antes de existir qualquer outra thread.
    unsafe { std::env::remove_var(vo::browser::COMPAT_ENV) };
    if std::env::args_os().len() > 1 {
        attach_parent_console();
    }
    let cli = Cli::parse();
    match cli.command {
        None => {
            // Uma instância só: abrir de novo traz a janela que já está aberta.
            if !cli.preview && !vo::single_instance_or_focus() {
                return Ok(());
            }
            // Na primeira vez (sem usuário do ISDP ainda) a janela abre mesmo com --hidden.
            let hidden = cli.hidden && !cli.preview && !vo::config::Config::load().me_name.is_empty();
            tms_tool::gui::run(cli.base_dir, cli.preview, hidden)
        }
        Some(command) => run(cli.base_dir, command),
    }
}
