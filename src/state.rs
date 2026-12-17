//! Estado da tela (pasta, Chrome, suppliers) salvo ao fechar e restaurado ao abrir.
//! Mesmo arquivo e formato da versão Python: %APPDATA%\TMS_tool_state.json.
//! A aba Emissão de PR fica em `pr` (a versão Python ignora o campo).

use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::credentials::appdata_dir;
use crate::pr::{Project, default_boq};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplierState {
    #[serde(default)]
    pub supplier: String,
    #[serde(default)]
    pub mw_wl: String,
    /// Pares [DU, data] (data pode ser vazia).
    #[serde(default)]
    pub du_lines: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppState {
    #[serde(default)]
    pub base_dir: String,
    #[serde(default)]
    pub chrome_path: String,
    #[serde(default)]
    pub suppliers: Vec<SupplierState>,
    /// Novos (a versão Python ignora): opções da tela.
    #[serde(default = "yes")]
    pub auto_export: bool,
    #[serde(default = "yes")]
    pub headless: bool,
    /// Passo ISDP (preencher, salvar e disparar os milestones).
    #[serde(default)]
    pub isdp: bool,
    /// Aba aberta por último ("mos" ou "pr").
    #[serde(default)]
    pub tab: String,
    #[serde(default)]
    pub pr: PrState,
}

/// Um bloco supplier → DUs da Emissão de PR.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrBlockState {
    pub supplier: String,
    pub du_text: String,
}

/// Opções da aba Emissão de PR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrState {
    /// Raiz das execuções e do histórico (sem padrão: o usuário escolhe).
    pub output_dir: String,
    pub boq: String,
    pub requester: String,
    pub project: Project,
    pub fb2026: bool,
    pub isdp_template: String,
    pub wsd_url: String,
    /// false = usar `rollout_file` / `report_file`.
    pub download_rollout: bool,
    pub download_report: bool,
    pub rollout_file: String,
    pub report_file: String,
    pub blocks: Vec<PrBlockState>,
}

impl Default for PrState {
    fn default() -> Self {
        Self {
            output_dir: String::new(),
            boq: default_boq().display().to_string(),
            requester: String::new(),
            project: Project::Wl,
            fb2026: false,
            isdp_template: String::new(),
            wsd_url: crate::pr::wsd::DEFAULT_URL.to_string(),
            download_rollout: true,
            download_report: true,
            rollout_file: String::new(),
            report_file: String::new(),
            blocks: Vec::new(),
        }
    }
}

fn yes() -> bool {
    true
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            base_dir: String::new(),
            chrome_path: String::new(),
            suppliers: Vec::new(),
            auto_export: true,
            headless: true,
            isdp: false,
            tab: String::new(),
            pr: PrState::default(),
        }
    }
}

pub fn state_file() -> PathBuf {
    appdata_dir().join("TMS_tool_state.json")
}

impl AppState {
    pub fn load() -> Self {
        std::fs::read(state_file())
            .ok()
            // BOM: o arquivo pode ter sido editado no Notepad/PowerShell.
            .and_then(|b| serde_json::from_slice(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b)).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        std::fs::write(state_file(), serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_o_formato_do_python() {
        let json = r#"{
          "base_dir": "C:\\TMS",
          "chrome_path": "C:\\Chrome\\chrome.exe",
          "suppliers": [{"supplier": "Calltercon", "mw_wl": "WL", "du_lines": [["20260101000001", "01/09/2026"], ["20260101000004", ""]]}]
        }"#;
        let s: AppState = serde_json::from_str(json).unwrap();
        assert_eq!(s.suppliers[0].du_lines[1], ("20260101000004".into(), String::new()));
        assert!(s.auto_export && s.headless); // ausentes no arquivo do Python
        let partial: AppState = serde_json::from_str(r#"{"base_dir": "X", "headless": false}"#).unwrap();
        assert!(partial.suppliers.is_empty());
        assert!(!partial.headless);
        assert_eq!(partial.pr, PrState::default()); // arquivo antigo, sem a aba PR
        assert!(partial.pr.download_rollout && !partial.pr.wsd_url.is_empty());
    }

    #[test]
    fn estado_da_pr_parcial() {
        let s: AppState = serde_json::from_str(r#"{"pr": {"output_dir": "D:\\PR", "project": "Mw", "blocks": [{"supplier": "X"}]}}"#).unwrap();
        assert_eq!(s.pr.output_dir, "D:\\PR");
        assert_eq!(s.pr.project, Project::Mw);
        assert_eq!(s.pr.blocks[0].du_text, "");
        assert!(s.pr.download_report);
        let back: AppState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
