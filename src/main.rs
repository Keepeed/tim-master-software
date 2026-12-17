//! TMS_tool — interface gráfica. Com subcomando, roda a linha de comando
//! (a saída vai para o console de onde foi chamado; para uso interativo,
//! como `credentials set`, use o `tms_tool_cli.exe`).

#![windows_subsystem = "windows"]

use clap::Parser;
use tms_tool::cli::{Cli, attach_parent_console, run};

fn main() -> anyhow::Result<()> {
    if std::env::args_os().len() > 1 {
        attach_parent_console();
    }
    let cli = Cli::parse();
    match cli.command {
        None => tms_tool::gui::run(cli.base_dir),
        Some(command) => run(cli.base_dir, command),
    }
}
