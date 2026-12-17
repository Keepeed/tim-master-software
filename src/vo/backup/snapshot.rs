//! Takes a copy of a workbook, including unsaved edits when it is open in Excel (or WPS).
//!
//! Strategy:
//! 1. Look the file up in the Running Object Table — every open workbook is registered there
//!    under its full path, across all Excel instances.
//! 2. Fallback: ask the running Excel / WPS application for its Workbooks and match FullName.
//! 3. If found, `Workbook.SaveCopyAs(dest)` writes the in-memory state to `dest` without
//!    touching the original file or its "unsaved" flag.
//! 4. Otherwise copy the file from disk with full sharing, so it works even while locked.

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Variant::*;

const LCID: u32 = 0x0400; // LOCALE_USER_DEFAULT
const RPC_E_CALL_REJECTED: HRESULT = HRESULT(0x8001_0001_u32 as i32);
const RPC_E_SERVERCALL_RETRYLATER: HRESULT = HRESULT(0x8001_010A_u32 as i32);

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// In-memory state from Excel, unsaved edits included.
    Live,
    /// Last saved version on disk.
    Disk,
}

pub struct Probe {
    workbook: Option<IDispatch>,
    /// Open in Excel/WPS (or locked by some other program).
    pub open: bool,
    /// Has edits that are not saved to disk yet.
    pub dirty: bool,
}

/// Canonical, case-folded form, so 8.3 short names, mapped casing and `/` all compare equal.
fn norm(p: &str) -> String {
    let raw = p.replace('/', "\\");
    let full = std::fs::canonicalize(&raw)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or(raw);
    let full = full.strip_prefix("\\\\?\\UNC\\").map(|s| format!("\\\\{s}")).unwrap_or(full);
    let full = full.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(full);
    full.trim_end_matches('\\').to_lowercase()
}

/// Cheap pre-filter before canonicalizing a candidate: same file name.
fn same_name(candidate: &str, target: &str) -> bool {
    let tail = |s: &str| s.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    tail(candidate) == tail(target) || candidate.contains('~') || target.contains('~')
}

pub fn probe(path: &Path) -> Probe {
    let target = norm(&path.to_string_lossy());
    let wb = find_in_rot(&target).or_else(|| find_in_apps(&target));
    match wb {
        Some(wb) => {
            let saved = get(&wb, "Saved")
                .ok()
                .and_then(|v| bool::try_from(&v).ok())
                .unwrap_or(false);
            Probe {
                workbook: Some(wb),
                open: true,
                dirty: !saved,
            }
        }
        None => Probe {
            workbook: None,
            open: is_locked(path) || lock_file_exists(path),
            dirty: false,
        },
    }
}

/// Writes the copy to `dest`. Prefers the live in-memory workbook.
pub fn take(probe: &Probe, src: &Path, dest: &Path) -> std::result::Result<Source, String> {
    if let Some(wb) = &probe.workbook {
        match save_copy_as(wb, dest) {
            Ok(()) if dest.exists() => return Ok(Source::Live),
            Ok(()) => {}
            Err(e) => {
                // Fall through to the disk copy, but keep the reason visible.
                let _ = std::fs::remove_file(dest);
                copy_shared(src, dest).map_err(|io| {
                    format!("Excel recusou a cópia ({}) e a cópia do disco falhou: {io}", e.message())
                })?;
                return Ok(Source::Disk);
            }
        }
    }
    copy_shared(src, dest).map_err(|e| format!("Não foi possível copiar o arquivo: {e}"))?;
    Ok(Source::Disk)
}

fn save_copy_as(wb: &IDispatch, dest: &Path) -> Result<()> {
    let dest = dest.to_string_lossy().to_string();
    // Excel rejects calls while a cell is being edited or a dialog is open; retry for ~45 s.
    let mut last = Error::from(E_FAIL);
    for _ in 0..30 {
        match call(wb, "SaveCopyAs", DISPATCH_METHOD, vec![VARIANT::from(BSTR::from(dest.as_str()))]) {
            Ok(_) => return Ok(()),
            Err(e) if e.code() == RPC_E_CALL_REJECTED || e.code() == RPC_E_SERVERCALL_RETRYLATER => {
                last = e;
                std::thread::sleep(Duration::from_millis(1500));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

fn find_in_rot(target: &str) -> Option<IDispatch> {
    unsafe {
        let rot = GetRunningObjectTable(0).ok()?;
        let monikers = rot.EnumRunning().ok()?;
        let ctx = CreateBindCtx(0).ok()?;
        loop {
            let mut slot = [None];
            let mut fetched = 0u32;
            if monikers.Next(&mut slot, Some(&mut fetched)) != S_OK || fetched == 0 {
                return None;
            }
            let Some(m) = slot[0].take() else { continue };
            let Ok(name) = m.GetDisplayName(&ctx, None) else { continue };
            let display = name.to_string().unwrap_or_default();
            CoTaskMemFree(Some(name.0 as _));
            if !same_name(&display, target) || norm(&display) != target {
                continue;
            }
            if let Ok(unk) = rot.GetObject(&m) {
                if let Ok(d) = unk.cast::<IDispatch>() {
                    return Some(d);
                }
            }
        }
    }
}

fn find_in_apps(target: &str) -> Option<IDispatch> {
    for prog in [w!("Excel.Application"), w!("Ket.Application"), w!("ET.Application")] {
        unsafe {
            let Ok(clsid) = CLSIDFromProgID(prog) else { continue };
            let mut unk: Option<IUnknown> = None;
            if GetActiveObject(&clsid, None, &mut unk).is_err() {
                continue;
            }
            let Some(app) = unk.and_then(|u| u.cast::<IDispatch>().ok()) else { continue };
            let Some(books) = get(&app, "Workbooks").ok().and_then(|v| as_dispatch(&v)) else {
                continue;
            };
            let count = get(&books, "Count").ok().and_then(|v| i32::try_from(&v).ok()).unwrap_or(0);
            for i in 1..=count {
                let Some(wb) = call(&books, "Item", DISPATCH_PROPERTYGET | DISPATCH_METHOD, vec![VARIANT::from(i)])
                    .ok()
                    .and_then(|v| as_dispatch(&v))
                else {
                    continue;
                };
                let full = get(&wb, "FullName")
                    .ok()
                    .and_then(|v| BSTR::try_from(&v).ok())
                    .map(|b| String::from_utf16_lossy(&b))
                    .unwrap_or_default();
                if same_name(&full, target) && norm(&full) == target {
                    return Some(wb);
                }
            }
        }
    }
    None
}

// ---------- IDispatch late binding ----------

fn dispid(d: &IDispatch, name: &str) -> Result<i32> {
    let wide = HSTRING::from(name);
    let names = [PCWSTR(wide.as_ptr())];
    let mut id = 0i32;
    unsafe { d.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, LCID, &mut id)? };
    Ok(id)
}

fn call(d: &IDispatch, name: &str, flags: DISPATCH_FLAGS, mut args: Vec<VARIANT>) -> Result<VARIANT> {
    let id = dispid(d, name)?;
    args.reverse(); // IDispatch takes arguments right-to-left
    let params = DISPPARAMS {
        rgvarg: if args.is_empty() { std::ptr::null_mut() } else { args.as_mut_ptr() },
        rgdispidNamedArgs: std::ptr::null_mut(),
        cArgs: args.len() as u32,
        cNamedArgs: 0,
    };
    let mut result = VARIANT::default();
    unsafe { d.Invoke(id, &GUID::zeroed(), LCID, flags, &params, Some(&mut result), None, None)? };
    Ok(result)
}

fn get(d: &IDispatch, name: &str) -> Result<VARIANT> {
    call(d, name, DISPATCH_PROPERTYGET, Vec::new())
}

fn as_dispatch(v: &VARIANT) -> Option<IDispatch> {
    // SAFETY: the union is read as `pdispVal` only when the tag says it is a dispatch pointer.
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt != VT_DISPATCH {
            return None;
        }
        (*inner.Anonymous.pdispVal).clone()
    }
}

// ---------- disk helpers ----------

const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4; // read | write | delete

fn copy_shared(src: &Path, dest: &Path) -> std::io::Result<()> {
    let mut input = OpenOptions::new().read(true).share_mode(SHARE_ALL).open(src)?;
    let mut out = std::fs::File::create(dest)?;
    std::io::copy(&mut input, &mut out)?;
    out.sync_all()
}

/// True when another process holds the file open in a way that blocks exclusive access.
fn is_locked(path: &Path) -> bool {
    match OpenOptions::new().read(true).share_mode(0).open(path) {
        Ok(_) => false,
        Err(e) => e.raw_os_error() == Some(32), // ERROR_SHARING_VIOLATION
    }
}

/// Office creates "~$name.xlsx" next to an open workbook.
fn lock_file_exists(path: &Path) -> bool {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return false };
    let name = name.to_string_lossy();
    let mut owner = String::from("~$");
    // Office drops the first two characters for long names.
    owner.push_str(if name.chars().count() > 8 { &name[name.char_indices().nth(2).map(|(i, _)| i).unwrap_or(0)..] } else { &name });
    dir.join(&owner).exists() || dir.join(format!("~${name}")).exists()
}

/// Cheap content fingerprint, used to skip uploading identical copies.
pub fn fingerprint(path: &Path) -> Option<u64> {
    use std::hash::Hasher;
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.write(&buf[..n]);
    }
    Some(h.finish())
}
