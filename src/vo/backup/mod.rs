//! The spreadsheet backup, formerly the separate "Backup Robot" app: copies the Excel workbooks
//! (unsaved edits included) and uploads them to the OneBox. It keeps that app's files, so nothing
//! has to be set up again: settings in %APPDATA%\BackupRobot; browser profile (OneBox session),
//! queue and state in %LOCALAPPDATA%\BackupRobot.
//!
//! The old app and this one must never back up at the same time, so the backup only starts
//! here once it holds the old app's single-instance lock (that is, once the old app is closed).

pub mod config;
pub mod engine;
pub mod snapshot;
pub mod ui;
pub mod uploader;

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, HKEY_CURRENT_USER};
use windows::Win32::System::Threading::CreateMutexW;

/// PID of the browser the backup is driving (its own, apart from the VO robot's).
pub static BROWSER_PID: AtomicU32 = AtomicU32::new(0);
/// The app window, so launching the old BackupRobot.exe brings this one to the front.
static HWND: AtomicIsize = AtomicIsize::new(0);
/// This process holds the old app's lock: the backup runs here.
static OWNED: AtomicBool = AtomicBool::new(false);

pub fn kill_browser() {
    crate::vo::sys::kill_pid(BROWSER_PID.swap(0, Ordering::SeqCst));
}

/// Takes the old Backup Robot's single-instance lock. False while that app is still open.
fn take_lock() -> bool {
    unsafe {
        match CreateMutexW(None, true, w!("Local\\BackupRobot.SingleInstance")) {
            Ok(h) if GetLastError() == ERROR_ALREADY_EXISTS => {
                // Not ours: let go of it, or it would outlive the old app.
                let _ = CloseHandle(h);
                false
            }
            // Kept for the whole process on purpose.
            Ok(_) => true,
            Err(_) => false,
        }
    }
}

fn write_hwnd() {
    let h = HWND.load(Ordering::SeqCst);
    if h != 0 && OWNED.load(Ordering::SeqCst) && !crate::vo::is_preview() {
        let _ = std::fs::write(config::data_dir().join("window.hwnd"), h.to_string());
    }
}

/// The app window, known once eframe created it.
pub fn remember_hwnd(hwnd: isize) {
    HWND.store(hwnd, Ordering::SeqCst);
    write_hwnd();
}

/// Called once the lock is ours. Returns true when the old app's autostart was removed.
fn claim() -> bool {
    OWNED.store(true, Ordering::SeqCst);
    write_hwnd();
    if crate::vo::is_preview() {
        return false;
    }
    // The old app no longer starts with Windows: this one does the backup now.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), w!("BackupRobot")).is_ok() }
}
