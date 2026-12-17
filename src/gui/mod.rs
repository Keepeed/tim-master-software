//! Interface gráfica (egui/eframe) do TIM Master Software.

mod app;
mod pr_tab;
pub mod theme;

use std::path::PathBuf;

use anyhow::anyhow;
use eframe::egui;

/// Abre a janela. `base_dir` (de `--base-dir`) tem prioridade sobre a pasta salva.
/// `preview`: só a interface (sem robôs, bandeja, autostart nem execuções).
/// `hidden`: abre só na bandeja (o `main` já decidiu se pode, ex.: autostart do Windows).
pub fn run(base_dir: Option<PathBuf>, preview: bool, hidden: bool) -> anyhow::Result<()> {
    let rt = crate::vo::start(preview);
    let hidden = hidden && !preview;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("TIM Master Software")
        .with_inner_size([1440.0, 860.0])
        .with_min_inner_size([1240.0, 640.0])
        .with_maximized(true)
        .with_visible(!hidden);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/tim-icon.png")) {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    options.wgpu_options.wgpu_setup = wgpu_setup().into();
    let result = eframe::run_native(
        "TMS_tool",
        options,
        Box::new(move |cc| {
            let hwnd = crate::vo::hwnd_of(cc);
            if hwnd != 0 {
                // Barra de título no tom da barra do app (só aparência; vale também no preview).
                crate::vo::sys::caption_colors(hwnd, theme::BG_BAR, theme::TEXT_PRIMARY);
            }
            crate::vo::attach_window(&rt, &cc.egui_ctx, hwnd);
            let vo = crate::vo::app::VoUi::new(rt);
            Ok(Box::new(app::TmsApp::new(cc, base_dir, vo, hwnd)))
        }),
    )
    .map_err(|e| anyhow!("Falha ao abrir a interface: {e}"));
    crate::vo::shutdown();
    result
}

/// Desenho por DirectX 12, e não Vulkan (o padrão do wgpu): o driver Vulkan
/// da Intel comum nos notebooks (igvk64.dll) derruba o programa ao abrir. O
/// DX12 é o caminho nativo do Windows e tem reserva em software (WARP) em VM e
/// área de trabalho remota. `WGPU_BACKEND` / `WGPU_POWER_PREF` ainda valem.
fn wgpu_setup() -> eframe::egui_wgpu::WgpuSetupCreateNew {
    use eframe::wgpu::{Backends, PowerPreference};
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = Backends::from_env().unwrap_or(Backends::DX12);
    setup.power_preference = PowerPreference::from_env().unwrap_or(PowerPreference::LowPower);
    setup
}
