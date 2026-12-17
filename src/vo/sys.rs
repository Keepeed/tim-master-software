//! Thin Win32 helpers: single instance, autostart, toasts, DPAPI, local time, window show/hide.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Name of the VO side (headers, toasts). The program itself is [`APP_NAME`].
pub const APP_TITLE: &str = "Controle de VOs";
/// The merged program: tray tooltip, toast sender, autostart.
pub const APP_NAME: &str = "TIM Master Software";
const AUMID: &str = "Gabriel.TIMMasterSoftware";
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// This program's autostart (`tms_tool.exe --hidden`).
const RUN_VALUE: PCWSTR = w!("TIMMasterSoftware");
/// The old VOControl.exe's autostart, retired once this program runs the VO robot.
const OLD_RUN_VALUE: PCWSTR = w!("VOControl");

/// PID of the browser the engine is driving, so we can kill it on exit.
pub static BROWSER_PID: AtomicU32 = AtomicU32::new(0);
/// The app window, so launching the old VOControl.exe brings this one to the front.
static HWND_SEEN: AtomicIsize = AtomicIsize::new(0);
/// This process holds the old VOControl.exe's lock: the VO robot runs here.
static VO_OWNED: AtomicBool = AtomicBool::new(false);

/// Returns false when another instance of this program already owns the mutex.
pub fn single_instance() -> bool {
    unsafe {
        let h = CreateMutexW(None, true, w!("Local\\TIMMasterSoftware.SingleInstance"));
        // Leak the handle on purpose: it lives for the whole process.
        h.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Takes the old VOControl.exe's single-instance lock. False while that app is still open.
/// Once taken it is kept for the whole process, so the old app cannot start a second robot.
pub fn take_vo_lock() -> bool {
    unsafe {
        match CreateMutexW(None, true, w!("Local\\VOControl.SingleInstance")) {
            Ok(h) if GetLastError() == ERROR_ALREADY_EXISTS => {
                // Not ours: let go of it, or it would outlive the old app.
                let _ = CloseHandle(h);
                false
            }
            Ok(_) => true,
            Err(_) => false,
        }
    }
}

/// Called once the VO lock is ours. Returns true when the old app's autostart was removed.
pub fn claim_vo() -> bool {
    VO_OWNED.store(true, Ordering::SeqCst);
    write_hwnd_files();
    if crate::vo::is_preview() {
        return false;
    }
    // The old app no longer starts with Windows: this one runs the VO robot now.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, OLD_RUN_VALUE).is_ok() }
}

/// This program's window handle, for a second launch to bring it forward.
fn hwnd_file() -> std::path::PathBuf {
    crate::vo::config::data_dir().join("tms_tool.hwnd")
}

/// The old VOControl.exe reads this one when it finds its lock taken.
fn old_hwnd_file() -> std::path::PathBuf {
    crate::vo::config::data_dir().join("window.hwnd")
}

fn write_hwnd_files() {
    let h = HWND_SEEN.load(Ordering::SeqCst);
    if h == 0 || crate::vo::is_preview() {
        return;
    }
    let _ = std::fs::write(hwnd_file(), h.to_string());
    if VO_OWNED.load(Ordering::SeqCst) {
        let _ = std::fs::write(old_hwnd_file(), h.to_string());
    }
}

pub fn remember_hwnd(hwnd: isize) {
    HWND_SEEN.store(hwnd, Ordering::SeqCst);
    write_hwnd_files();
}

fn hwnd(h: isize) -> HWND {
    HWND(h as _)
}

/// Brings the running instance's window to the front.
pub fn focus_existing() {
    let Some(h) = std::fs::read_to_string(hwnd_file()).ok().and_then(|s| s.trim().parse::<isize>().ok()) else {
        return;
    };
    if unsafe { IsWindow(Some(hwnd(h))) }.as_bool() {
        show_window(h);
    }
}

pub fn show_window(h: isize) {
    let h = hwnd(h);
    unsafe {
        let _ = ShowWindow(h, SW_SHOW);
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

pub fn hide_window(h: isize) {
    unsafe {
        let _ = ShowWindow(hwnd(h), SW_HIDE);
    }
}

/// The primary monitor's work area (screen minus taskbar) in logical pixels, the unit
/// egui sizes windows in. A DPI-unaware process gets scaled values and a 96 DPI answer,
/// an aware one gets real pixels and the real DPI: the ratio is right either way.
pub fn work_area() -> Option<(f32, f32)> {
    let mut r = RECT::default();
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()? };
    let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as f32 / 96.0;
    let (w, h) = ((r.right - r.left) as f32 / scale, (r.bottom - r.top) as f32 / scale);
    (w > 200.0 && h > 200.0).then_some((w, h))
}

/// Paints the Windows 11 title bar in the app's canvas colour so it reads as one surface.
pub fn caption_colors(h: isize, bg: eframe::egui::Color32, text: eframe::egui::Color32) {
    use windows::Win32::Graphics::Dwm::*;
    let cref = |c: eframe::egui::Color32| (c.r() as u32) | ((c.g() as u32) << 8) | ((c.b() as u32) << 16);
    let (bg, fg) = (cref(bg), cref(text));
    unsafe {
        let h = hwnd(h);
        let _ = DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, &bg as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(h, DWMWA_TEXT_COLOR, &fg as *const _ as _, 4);
    }
}

/// Starts this program (`tms_tool.exe --hidden`) with Windows, or stops doing so.
/// Never touches the registry in `--preview`.
pub fn set_autostart(enable: bool) {
    if crate::vo::is_preview() {
        return;
    }
    unsafe {
        if enable {
            let Ok(exe) = std::env::current_exe() else { return };
            let cmd = format!("\"{}\" --hidden", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain(Some(0)).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, Some(wide.as_ptr() as _), (wide.len() * 2) as u32);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}

/// Registers an AppUserModelID so toasts show the app's name as the sender.
pub fn register_aumid() {
    if crate::vo::is_preview() {
        return;
    }
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{AUMID}"));
    let name: Vec<u16> = APP_NAME.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &key, w!("DisplayName"), REG_SZ.0, Some(name.as_ptr() as _), (name.len() * 2) as u32);
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(AUMID));
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Fire-and-forget Windows toast.
pub fn toast(title: &str, body: &str) {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        xml_escape(title),
        xml_escape(body)
    );
    let _ = (|| -> windows::core::Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)
    })();
}

pub fn kill_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

pub fn kill_browser() {
    kill_pid(BROWSER_PID.swap(0, Ordering::SeqCst));
}

// ---------- DPAPI ----------

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if protect {
            CryptProtectData(&input, w!("VOControl"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok.is_err() || out.pbData.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(v)
    }
}

/// Encrypts for the current Windows user only.
pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
    dpapi(data, true)
}

pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    dpapi(data, false)
}

// ---------- time ----------

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local calendar time for a unix timestamp: (year, month, day, hour, min, sec).
pub fn local_parts(unix: i64) -> (i32, u32, u32, u32, u32, u32) {
    use windows::Win32::System::Time::*;
    let ticks = (unix.max(0) as u64) * 10_000_000 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    unsafe {
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut utc).is_ok() && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok() {
            return (
                local.wYear as i32,
                local.wMonth as u32,
                local.wDay as u32,
                local.wHour as u32,
                local.wMinute as u32,
                local.wSecond as u32,
            );
        }
    }
    (1970, 1, 1, 0, 0, 0)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A wall-clock time read as if it were UTC.
pub fn naive_unix(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
    days_from_civil(y, mo, d) * 86_400 + (h * 3600 + mi * 60 + s) as i64
}

/// Seconds the local clock is ahead of UTC (negative in Brazil).
pub fn local_offset() -> i64 {
    let now = unix_now();
    let (y, mo, d, h, mi, s) = local_parts(now);
    let off = naive_unix(y, mo, d, h, mi, s) - now;
    (off as f64 / 900.0).round() as i64 * 900
}

pub fn hms(unix: i64) -> String {
    let (_, _, _, h, m, s) = local_parts(unix);
    format!("{h:02}:{m:02}:{s:02}")
}

/// "14:32" today, "11/11 14:32" otherwise.
pub fn when(unix: i64) -> String {
    let (y, mo, d, h, mi, _) = local_parts(unix);
    let (ty, tmo, td, ..) = local_parts(unix_now());
    if (y, mo, d) == (ty, tmo, td) {
        format!("{h:02}:{mi:02}")
    } else {
        format!("{d:02}/{mo:02} {h:02}:{mi:02}")
    }
}

/// "11/12/2026 14:32"
pub fn full_date(unix: i64) -> String {
    let (y, mo, d, h, mi, _) = local_parts(unix);
    format!("{d:02}/{mo:02}/{y} {h:02}:{mi:02}")
}

pub fn stamp(unix: i64) -> String {
    let (y, mo, d, h, mi, s) = local_parts(unix);
    format!("{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}")
}

/// "3 d 4 h", "5 h 20 min", "12 min".
pub fn span(secs: i64) -> String {
    let s = secs.max(0);
    let (d, h, m) = (s / 86_400, (s % 86_400) / 3600, (s % 3600) / 60);
    if d > 0 {
        if h > 0 { format!("{d} d {h} h") } else { format!("{d} d") }
    } else if h > 0 {
        if m > 0 && h < 10 { format!("{h} h {m} min") } else { format!("{h} h") }
    } else {
        format!("{m} min")
    }
}

pub fn open_in_explorer(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

pub fn reveal_in_explorer(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
}
