//! System tray icon of the whole program (TIM Master Software), its menu, and a 1 s Win32 timer
//! that keeps icon/tooltip in sync with the two robots even while the window is hidden (egui
//! does not repaint hidden windows). One icon for both jobs: the VO checks and the spreadsheet
//! backup.

use crate::vo::backup::engine as bk;
use crate::vo::engine::{Cmd, Phase, Shared};
use crate::vo::store::SlaState;
use crate::vo::sys;
use eframe::egui;
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Normal,
    Busy,
    Attention,
    Paused,
}

impl Look {
    /// Colour of the status badge over the TIM logo (none when all is well).
    fn badge(self) -> Option<[u8; 3]> {
        match self {
            Look::Normal => None,
            Look::Busy => Some([0x2F, 0x81, 0xF7]),      // TMS accent blue
            Look::Attention => Some([0xFA, 0xB9, 0x32]), // TIM yellow
            Look::Paused => Some([0x69, 0x69, 0x69]),    // TIM grey
        }
    }
}

/// The TIM logo scaled into a `size`×`size` square (RGBA). The source is decoded once.
fn logo(size: u32) -> Vec<u8> {
    static LOGO: OnceLock<Option<image::RgbaImage>> = OnceLock::new();
    let src = LOGO.get_or_init(|| {
        image::load_from_memory_with_format(include_bytes!("../../assets/tim-icon.png"), image::ImageFormat::Png)
            .ok()
            .map(|i| i.to_rgba8())
    });
    let mut out = vec![0u8; (size * size * 4) as usize];
    let Some(src) = src else { return out };
    // Fit the (wider than tall) logo into the square, centred, with a 1 px margin.
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let inner = size as f32 - 2.0;
    let scale = (inner / sw).min(inner / sh);
    let (w, h) = (sw * scale, sh * scale);
    let (ox, oy) = ((size as f32 - w) / 2.0, (size as f32 - h) / 2.0);
    for py in 0..size {
        for px in 0..size {
            // Box filter: average the source pixels under this output pixel.
            let x0 = ((px as f32 - ox) / scale).max(0.0);
            let x1 = ((px as f32 + 1.0 - ox) / scale).min(sw);
            let y0 = ((py as f32 - oy) / scale).max(0.0);
            let y1 = ((py as f32 + 1.0 - oy) / scale).min(sh);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let (mut acc, mut n) = ([0f32; 4], 0f32);
            for sy in y0 as u32..(y1.ceil() as u32).min(src.height()) {
                for sx in x0 as u32..(x1.ceil() as u32).min(src.width()) {
                    let p = src.get_pixel(sx, sy).0;
                    let a = p[3] as f32;
                    for c in 0..3 {
                        acc[c] += p[c] as f32 * a;
                    }
                    acc[3] += a;
                    n += 1.0;
                }
            }
            if n == 0.0 || acc[3] == 0.0 {
                continue;
            }
            let i = ((py * size + px) * 4) as usize;
            for c in 0..3 {
                out[i + c] = (acc[c] / acc[3]).round() as u8;
            }
            out[i + 3] = (acc[3] / n).round() as u8;
        }
    }
    out
}

/// The program icon (RGBA, `size`×`size`): the TIM logo, with a status dot unless all is well.
pub fn render(size: u32, look: Look) -> Vec<u8> {
    let mut out = logo(size);
    let Some(rgb) = look.badge() else { return out };
    const SS: u32 = 4;
    let s = size as f32;
    let (cx, cy, r) = (s * 0.72, s * 0.72, s * 0.27);
    let ring = s * 0.07; // white ring so the dot reads over the red logo
    for py in 0..size {
        for px in 0..size {
            let (mut a_dot, mut a_ring) = (0u32, 0u32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                    if d <= r - ring {
                        a_dot += 1;
                    } else if d <= r {
                        a_ring += 1;
                    }
                }
            }
            if a_dot + a_ring == 0 {
                continue;
            }
            let n = (SS * SS) as f32;
            let (fd, fr) = (a_dot as f32 / n, a_ring as f32 / n);
            let cover = fd + fr;
            let i = ((py * size + px) * 4) as usize;
            let under = out[i + 3] as f32 / 255.0;
            // "over" compositing of the badge on the logo
            let a = cover + under * (1.0 - cover);
            for c in 0..3 {
                let top = (rgb[c] as f32 * fd + 255.0 * fr) / cover;
                out[i + c] = ((top * cover + out[i + c] as f32 * under * (1.0 - cover)) / a).round() as u8;
            }
            out[i + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

fn icon(look: Look) -> Option<Icon> {
    Icon::from_rgba(render(32, look), 32, 32).ok()
}

/// What the icon, tooltip and menu show now, to touch the shell only on changes.
#[derive(Default)]
struct Shown {
    look: Option<Look>,
    tip: String,
    paused: bool,
    bpaused: bool,
}

struct TrayState {
    tray: TrayIcon,
    pause: MenuItem,
    bpause: MenuItem,
    shared: Arc<Mutex<Shared>>,
    bshared: Arc<Mutex<bk::Shared>>,
    shown: Shown,
    sla: (u32, u32),
    timer: usize,
}

/// The backup's tray side: its commands and its state.
pub struct Backup {
    pub tx: Sender<bk::Cmd>,
    pub shared: Arc<Mutex<bk::Shared>>,
}

thread_local! {
    static TRAY: RefCell<Option<TrayState>> = const { RefCell::new(None) };
}

/// Shows the window and wakes egui up (a hidden window gets no frames).
fn reveal(hwnd: isize, ctx: &egui::Context) {
    sys::show_window(hwnd);
    ctx.request_repaint();
}

/// Installs the icon on the calling (window) thread. Does nothing if it is already there.
pub fn install(hwnd: isize, ctx: egui::Context, tx: Sender<Cmd>, shared: Arc<Mutex<Shared>>, backup: Backup, sla: (u32, u32)) {
    if TRAY.with(|t| t.borrow().is_some()) {
        return;
    }
    let open = MenuItem::with_id("open", "Abrir", true, None);
    let now = MenuItem::with_id("now", "Verificar VOs agora", true, None);
    let bnow = MenuItem::with_id("bnow", "Fazer backup agora", true, None);
    let pause = MenuItem::with_id("pause", "Pausar verificações", true, None);
    let bpause = MenuItem::with_id("bpause", "Pausar backups", true, None);
    let quit = MenuItem::with_id("quit", "Sair", true, None);
    let menu = Menu::new();
    let sep = PredefinedMenuItem::separator();
    let sep2 = PredefinedMenuItem::separator();
    let _ = menu.append_items(&[&open, &sep, &now, &bnow, &pause, &bpause, &sep2, &quit]);
    let Backup { tx: btx, shared: bshared } = backup;

    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(sys::APP_NAME);
    if let Some(i) = icon(Look::Normal) {
        builder = builder.with_icon(i);
    }
    let Ok(tray) = builder.build() else {
        return;
    };

    let ctx_click = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            reveal(hwnd, &ctx_click);
        }
    }));

    let shared_menu = shared.clone();
    let bshared_menu = bshared.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| match e.id.0.as_str() {
        "open" => reveal(hwnd, &ctx),
        "now" => {
            let _ = tx.send(Cmd::CheckNow);
        }
        "pause" => {
            let p = shared_menu.lock().map(|s| s.paused).unwrap_or(false);
            let _ = tx.send(Cmd::SetPaused(!p));
        }
        "bnow" => {
            let _ = btx.send(bk::Cmd::BackupNow(None));
        }
        "bpause" => {
            let p = bshared_menu.lock().map(|s| s.paused).unwrap_or(false);
            let _ = btx.send(bk::Cmd::SetPaused(!p));
        }
        "quit" => {
            // The window decides: it closes, or asks first while an MOS/PR run is going.
            crate::vo::QUIT_REQUESTED.store(true, Ordering::SeqCst);
            reveal(hwnd, &ctx);
        }
        _ => {}
    })));

    let timer = unsafe { SetTimer(None, 0, 1000, Some(tick)) };
    TRAY.with(|t| {
        *t.borrow_mut() = Some(TrayState {
            tray,
            pause,
            bpause,
            shared,
            bshared,
            shown: Shown { look: Some(Look::Normal), tip: sys::APP_NAME.to_string(), ..Shown::default() },
            sla,
            timer,
        })
    });
}

/// Removes the icon (otherwise it lingers in the tray until the mouse passes over it).
pub fn uninstall() {
    let st = TRAY.with(|t| t.try_borrow_mut().ok().and_then(|mut g| g.take()));
    if let Some(st) = st {
        if st.timer != 0 {
            unsafe {
                let _ = KillTimer(None, st.timer);
            }
        }
        drop(st);
    }
}

/// Keeps the tray's SLA thresholds in step with the settings.
pub fn set_sla(sla: (u32, u32)) {
    TRAY.with(|t| {
        if let Ok(mut g) = t.try_borrow_mut()
            && let Some(st) = g.as_mut()
        {
            st.sla = sla;
        }
    });
}

unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    TRAY.with(|t| {
        if let Ok(mut g) = t.try_borrow_mut()
            && let Some(st) = g.as_mut()
        {
            st.refresh();
        }
    });
}

/// VO side of the tray: (look, tooltip line, paused).
fn vo_view(s: &Shared, sla: (u32, u32)) -> (Look, String, bool) {
    let now = sys::unix_now();
    let (mut with_me, mut late) = (0usize, 0usize);
    for v in s.vos.iter().filter(|v| v.with_me) {
        with_me += 1;
        if v.sla(now, sla.0, sla.1).state == SlaState::Late {
            late += 1;
        }
    }
    let queue = match (with_me, late) {
        (0, _) => "nenhuma VO com você".to_string(),
        (1, 0) => "1 VO com você".to_string(),
        (n, 0) => format!("{n} VOs com você"),
        (n, l) => format!("{n} com você, {l} fora do SLA"),
    };
    let (look, tip) = match &s.phase {
        Phase::Checking(step) => (Look::Busy, format!("verificando… {step}")),
        Phase::Login => (Look::Busy, "aguardando login no ISDP".into()),
        Phase::Idle if s.blocked => (Look::Normal, "feche o Controle de VOs antigo".into()),
        Phase::Idle if s.paused => (Look::Paused, format!("pausado · {queue}")),
        Phase::Idle if s.needs_login => (Look::Attention, "login no ISDP necessário".into()),
        Phase::Idle if late > 0 || s.last_error.is_some() => (Look::Attention, queue),
        Phase::Idle => (Look::Normal, queue),
    };
    (look, tip, s.paused)
}

/// Backup side of the tray: (look, tooltip line, paused).
fn backup_view(b: &bk::Shared) -> (Look, &'static str, bool) {
    let (look, tip) = match &b.phase {
        bk::Phase::Copying(_) | bk::Phase::Uploading(_) => (Look::Busy, "enviando ao OneBox"),
        bk::Phase::Login => (Look::Busy, "aguardando login no OneBox"),
        bk::Phase::Idle if b.blocked => (Look::Normal, "feche o Backup Robot separado"),
        bk::Phase::Idle if b.paused => (Look::Paused, "pausado"),
        bk::Phase::Idle if b.needs_login => (Look::Attention, "login no OneBox necessário"),
        bk::Phase::Idle if b.files.values().any(|f| f.last_error.is_some()) => (Look::Attention, "último envio falhou"),
        bk::Phase::Idle => (Look::Normal, "em dia"),
    };
    (look, tip, b.paused)
}

/// Working beats needing attention, which beats paused; both paused shows paused.
fn combine(vo: Look, backup: Look) -> Look {
    let rank = |l: Look| match l {
        Look::Busy => 3,
        Look::Attention => 2,
        Look::Normal => 1,
        Look::Paused => 0,
    };
    if rank(backup) > rank(vo) && !(backup == Look::Normal && vo == Look::Paused) { backup } else { vo }
}

impl TrayState {
    fn refresh(&mut self) {
        // Never wait for a robot here: this runs on the window thread. Skip a beat instead.
        let Ok(s) = self.shared.try_lock() else { return };
        let (look, tip, paused) = vo_view(&s, self.sla);
        drop(s);
        let Ok(b) = self.bshared.try_lock() else { return };
        let (blook, btip, bpaused) = backup_view(&b);
        drop(b);

        let look = combine(look, blook);
        let tip: String = format!("{}\nVOs: {tip}\nBackup: {btip}", sys::APP_NAME).chars().take(120).collect();
        if Some(look) != self.shown.look {
            self.shown.look = Some(look);
            let _ = self.tray.set_icon(icon(look));
        }
        if tip != self.shown.tip {
            let _ = self.tray.set_tooltip(Some(&tip));
            self.shown.tip = tip;
        }
        if paused != self.shown.paused {
            self.shown.paused = paused;
            self.pause.set_text(if paused { "Retomar verificações" } else { "Pausar verificações" });
        }
        if bpaused != self.shown.bpaused {
            self.shown.bpaused = bpaused;
            self.bpause.set_text(if bpaused { "Retomar backups" } else { "Pausar backups" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_renders_logo_and_badges() {
        let normal = render(32, Look::Normal);
        assert_eq!(normal.len(), 32 * 32 * 4);
        assert!(normal.chunks(4).any(|p| p[3] > 200), "logo has opaque pixels");
        for look in [Look::Busy, Look::Attention, Look::Paused] {
            assert_ne!(render(32, look), normal, "{look:?} shows a badge");
        }
        assert!(icon(Look::Attention).is_some());
    }

    #[test]
    fn combine_prefers_work_then_attention() {
        assert_eq!(combine(Look::Normal, Look::Busy), Look::Busy);
        assert_eq!(combine(Look::Attention, Look::Normal), Look::Attention);
        assert_eq!(combine(Look::Paused, Look::Normal), Look::Paused);
        assert_eq!(combine(Look::Paused, Look::Paused), Look::Paused);
        assert_eq!(combine(Look::Paused, Look::Attention), Look::Attention);
    }
}
