//! TMS_tool — versão de console (testes, `credentials set`, automação, `vo ...`).

use clap::{CommandFactory, Parser};
use tms_tool::cli::{Cli, run};

fn main() -> anyhow::Result<()> {
    // Mesmo motivo do `tms_tool.exe`: não passar `__COMPAT_LAYER` aos navegadores.
    // SAFETY: primeira coisa do main, antes de existir qualquer outra thread.
    unsafe { std::env::remove_var(tms_tool::vo::browser::COMPAT_ENV) };
    let cli = Cli::parse();
    match cli.command {
        None => {
            Cli::command().print_help()?;
            Ok(())
        }
        Some(command) => run(cli.base_dir, command),
    }
}
