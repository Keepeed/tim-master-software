//! TMS_tool — versão de console (testes, `credentials set`, automação).

use clap::{CommandFactory, Parser};
use tms_tool::cli::{Cli, run};

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => {
            Cli::command().print_help()?;
            Ok(())
        }
        Some(command) => run(cli.base_dir, command),
    }
}
