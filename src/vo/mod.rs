//! Controle de VOs e backup de planilhas (antes o `VOControl.exe`, que já tinha absorvido o
//! "Backup Robot"), dentro do TIM Master Software.
//!
//! Dois robôs em threads próprias, cada um com seu `Shared` (estado para a interface) e seu
//! canal de `Cmd`:
//! - `engine`: verifica as VOs no ISDP de tempos em tempos e guarda o histórico;
//! - `backup::engine`: copia as planilhas (com as alterações não salvas) e envia ao OneBox.
//!
//! A interface (`crate::gui`) cria o `Runtime` com [`start`], chama [`attach_window`] quando a
//! janela existe e [`shutdown`] no fim. Os dados continuam nas pastas dos apps antigos
//! (`%APPDATA%\VOControl`, `%LOCALAPPDATA%\VOControl`, `%APPDATA%\BackupRobot`,
//! `%LOCALAPPDATA%\BackupRobot`).
//!
//! Convivência com os apps antigos: cada robô só começa quando pega a trava de instância do app
//! antigo correspondente (`Local\VOControl.SingleInstance`, `Local\BackupRobot.SingleInstance`).
//! Enquanto o antigo estiver aberto, o robô fica "em espera" (`Shared::blocked`).

pub mod app;
pub mod backup;
pub mod browser;
pub mod cdp;
pub mod charts;
pub mod config;
pub mod diag;
pub mod engine;
pub mod insight;
pub mod isdp;
pub mod store;
pub mod sys;
pub mod theme;
pub mod tray;
pub mod xlsx;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui;

/// A bandeja pediu "Sair": ela mostra a janela e pede repaint; a interface encerra
/// (ou mostra a confirmação, se houver execução de MOS/PR) e zera o pedido.
pub static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// `--preview`: nada de robôs, bandeja, autostart, registro ou trava de instância.
static PREVIEW: AtomicBool = AtomicBool::new(false);

/// True em `--preview` (vale para o processo todo, desde [`start`]).
pub fn is_preview() -> bool {
    PREVIEW.load(Ordering::Relaxed)
}

pub struct Runtime {
    pub cfg: config::Config,
    pub shared: Arc<Mutex<engine::Shared>>,
    pub tx: Sender<engine::Cmd>,
    pub backup_cfg: backup::config::Config,
    pub backup_shared: Arc<Mutex<backup::engine::Shared>>,
    pub backup_tx: Sender<backup::engine::Cmd>,
    pub preview: bool,
}

/// Carrega as configs e inicia os dois robôs (no preview, só carrega o histórico, como o main antigo).
pub fn start(preview: bool) -> Runtime {
    PREVIEW.store(preview, Ordering::Relaxed);
    let cfg = config::Config::load();
    let shared = Arc::new(Mutex::new(engine::Shared::new(cfg.paused)));
    let (tx, rx) = mpsc::channel();
    let backup_cfg = backup::config::Config::load();
    let backup_shared = Arc::new(Mutex::new(backup::engine::Shared::new(backup_cfg.paused)));
    let (backup_tx, backup_rx) = mpsc::channel();
    if preview {
        // Os receptores caem aqui: os comandos da interface viram no-op.
        engine::preview(&cfg, &shared);
        backup::engine::preview(&backup_cfg, &backup_shared);
    } else {
        sys::register_aumid();
        engine::spawn(cfg.clone(), shared.clone(), rx);
        backup::engine::spawn(backup_cfg.clone(), backup_shared.clone(), backup_rx);
    }
    Runtime { cfg, shared, tx, backup_cfg, backup_shared, backup_tx, preview }
}

/// Com a janela criada: guarda o ctx nos Shared, o hwnd, instala a bandeja e aplica o autostart
/// (nada disso no preview, além do ctx).
pub fn attach_window(rt: &Runtime, ctx: &egui::Context, hwnd: isize) {
    rt.shared.lock().unwrap().ctx = Some(ctx.clone());
    rt.backup_shared.lock().unwrap().ctx = Some(ctx.clone());
    if rt.preview {
        return;
    }
    sys::remember_hwnd(hwnd);
    backup::remember_hwnd(hwnd);
    let backup = tray::Backup { tx: rt.backup_tx.clone(), shared: rt.backup_shared.clone() };
    tray::install(hwnd, ctx.clone(), rt.tx.clone(), rt.shared.clone(), backup, (rt.cfg.sla_me_h, rt.cfg.sla_stage_h));
    sys::set_autostart(rt.cfg.autostart);
}

/// Ao sair: tira o ícone da bandeja e fecha os navegadores dos dois robôs.
/// Chamar na thread da janela (a bandeja vive nela).
pub fn shutdown() {
    tray::uninstall();
    sys::kill_browser();
    backup::kill_browser();
}

/// O hwnd da janela do eframe (0 se não for Win32), para [`attach_window`].
pub fn hwnd_of(cc: &eframe::CreationContext<'_>) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Uma instância só do app (fora do preview). False quando já há outra aberta: ela foi trazida
/// para a frente e esta deve sair sem abrir janela.
pub fn single_instance_or_focus() -> bool {
    if sys::single_instance() {
        return true;
    }
    sys::focus_existing();
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `APPDATA`/`LOCALAPPDATA` numa pasta temporária, uma vez por processo de teste
    /// (nunca as pastas reais).
    fn sandbox() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let root = std::env::temp_dir().join(format!("tms-vo-unit-{}", std::process::id()));
            // SAFETY: só nos testes; o std serializa o próprio acesso ao ambiente, e o resto do
            // processo de teste só passa a ver pastas temporárias no lugar das reais.
            unsafe {
                std::env::set_var("APPDATA", root.join("roaming"));
                std::env::set_var("LOCALAPPDATA", root.join("local"));
            }
        });
    }

    #[test]
    fn preview_starts_no_robot() {
        sandbox();
        let rt = start(true);
        assert!(rt.preview && is_preview());
        // Ninguém recebe os comandos: nenhum robô foi iniciado.
        assert!(rt.tx.send(engine::Cmd::CheckNow).is_err(), "robô de VOs não pode rodar no preview");
        assert!(rt.backup_tx.send(backup::engine::Cmd::BackupNow(None)).is_err(), "backup não pode rodar no preview");
        let s = rt.shared.lock().unwrap();
        assert_eq!(s.phase, engine::Phase::Idle);
        assert!(s.log.iter().any(|l| l.text.contains("Prévia")));
    }
}
