//! Usuário/senha do W3 criptografados com DPAPI (chave do usuário Windows).
//! Mesmo arquivo e formato da versão Python: %APPDATA%\TMS_tool_credentials.bin,
//! payload JSON {"username": ..., "password": ...}.

use std::path::PathBuf;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData};
use windows::core::w;

pub fn appdata_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn cred_file() -> PathBuf {
    appdata_dir().join("TMS_tool_credentials.bin")
}

fn take_blob(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let bytes = unsafe { std::slice::from_raw_parts(blob.pbData, blob.cbData as usize) }.to_vec();
    unsafe { LocalFree(Some(HLOCAL(blob.pbData as _))) };
    bytes
}

pub fn save(username: &str, password: &str) -> Result<()> {
    let payload = serde_json::json!({ "username": username, "password": password }).to_string();
    let mut data = payload.into_bytes();
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_mut_ptr() };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptProtectData(&input, w!("TMS_tool E2E credentials"), None, None, None, 0, &mut out) }
        .context("DPAPI: falha ao criptografar")?;
    let bytes = take_blob(out);
    std::fs::write(cred_file(), bytes).context("Falha ao gravar credenciais")?;
    Ok(())
}

/// Retorna (usuário, senha); vazio se não houver arquivo ou se falhar.
pub fn load() -> (String, String) {
    let Ok(mut blob) = std::fs::read(cred_file()) else {
        return (String::new(), String::new());
    };
    let input = CRYPT_INTEGER_BLOB { cbData: blob.len() as u32, pbData: blob.as_mut_ptr() };
    let mut out = CRYPT_INTEGER_BLOB::default();
    if unsafe { CryptUnprotectData(&input, None, None, None, None, 0, &mut out) }.is_err() {
        return (String::new(), String::new());
    }
    let bytes = take_blob(out);
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return (String::new(), String::new());
    };
    let get = |k: &str| v.get(k).and_then(|s| s.as_str()).unwrap_or("").to_string();
    (get("username"), get("password"))
}

pub fn clear() {
    let _ = std::fs::remove_file(cred_file());
}
