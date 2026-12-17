//! Caminhos, constantes e utilitários de pastas.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Local;

pub const E2E_URL: &str = "https://isc.huawei.com/iscp/app/#/sfc/ioa/brazile2eReport?isSubModule=1";
pub const USERCENTER_URL: &str = "https://isc.huawei.com/iscp/app-next/#/usercenter?tab=5&isSubModule=1";
pub const ISDP_URL: &str = "https://isdp-br.huawei.com/sdcloud/rpstatic/index.html#/";
pub const CHROME_PATH_DEFAULT: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
pub const E2E_EXPORT_FILENAME: &str = "GaussBrazilE2EData_fresh_export.xlsx";

/// Pasta padrão do projeto: variável TMS_BASE_DIR, senão a pasta do .exe
/// (o Python usava a pasta temporária do PyInstaller por engano).
pub fn default_base_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("TMS_BASE_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Caminho do Chrome: variável TMS_CHROME_PATH, senão o padrão.
pub fn default_chrome_path() -> String {
    std::env::var("TMS_CHROME_PATH")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| CHROME_PATH_DEFAULT.to_string())
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub base: PathBuf,
}

impl Paths {
    pub fn new(base: impl Into<PathBuf>) -> Self {
        Self { base: base.into() }
    }
    pub fn contacts(&self) -> PathBuf {
        self.base.join("Contatos_MOS.xlsx")
    }
    pub fn e2e_export_dir(&self) -> PathBuf {
        self.base.join("E2E Export")
    }
    pub fn emails_dir(&self) -> PathBuf {
        self.base.join("Emails")
    }
    pub fn browser_profile(&self) -> PathBuf {
        self.base.join("_browser_profile")
    }
    pub fn isdp_prints_dir(&self) -> PathBuf {
        self.base.join("ISDP Prints")
    }

    /// Planilha `Spazio*.xlsx` na pasta do projeto. Com mais de uma, fica a de
    /// maior nome (o nome traz a data, ex.: Spazio20260610.xlsx).
    pub fn find_spazio(&self) -> Option<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(&self.base)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("Spazio") && n.ends_with(".xlsx"))
            })
            .collect();
        found.sort();
        found.pop()
    }
}

/// Cria `base/AAAA/MM/DD`; se já existir, `DD.2`, `DD.3`…
pub fn dated_folder(base: &Path) -> Result<PathBuf> {
    let today = Local::now();
    let month_dir = base.join(today.format("%Y").to_string()).join(today.format("%m").to_string());
    let day = today.format("%d").to_string();
    let mut folder = month_dir.join(&day);
    let mut n = 2;
    while folder.exists() {
        folder = month_dir.join(format!("{day}.{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&folder).with_context(|| format!("Não foi possível criar {}", folder.display()))?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasta_datada_incrementa() {
        let tmp = tempfile::tempdir().unwrap();
        let a = dated_folder(tmp.path()).unwrap();
        let b = dated_folder(tmp.path()).unwrap();
        let c = dated_folder(tmp.path()).unwrap();
        let day = Local::now().format("%d").to_string();
        assert_eq!(a.file_name().unwrap().to_str().unwrap(), day);
        assert_eq!(b.file_name().unwrap().to_str().unwrap(), format!("{day}.2"));
        assert_eq!(c.file_name().unwrap().to_str().unwrap(), format!("{day}.3"));
    }

    #[test]
    fn spazio_maior_nome() {
        let tmp = tempfile::tempdir().unwrap();
        for n in ["Spazio20260101.xlsx", "Spazio20260610.xlsx", "Outro.xlsx", "~$Spazio20261231.xlsx"] {
            std::fs::write(tmp.path().join(n), b"x").unwrap();
        }
        let p = Paths::new(tmp.path()).find_spazio().unwrap();
        assert_eq!(p.file_name().unwrap(), "Spazio20260610.xlsx");
    }
}
