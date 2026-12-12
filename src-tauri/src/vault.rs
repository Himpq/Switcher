//! 账号备注（账号 / 密码 / 2FA / 备注）。
//! 落盘前用 Windows DPAPI 加密（绑定当前 Windows 用户），拷走文件或同步到网盘也无法直接读取。

use crate::model::{self, Platform};
use crate::store;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountNote {
    pub login: String,
    pub password: String,
    pub totp: String,
    pub note: String,
}

#[cfg(windows)]
mod dpapi {
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            din: *const Blob,
            desc: *const u16,
            entropy: *const Blob,
            reserved: *const u8,
            prompt: *const u8,
            flags: u32,
            dout: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            din: *const Blob,
            desc: *mut *mut u16,
            entropy: *const Blob,
            reserved: *const u8,
            prompt: *const u8,
            flags: u32,
            dout: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(p: *mut u8) -> *mut u8;
    }

    unsafe fn take(out: Blob) -> Vec<u8> {
        let v = std::slice::from_raw_parts(out.data, out.len as usize).to_vec();
        LocalFree(out.data);
        v
    }

    pub fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        unsafe {
            let input = Blob { len: plain.len() as u32, data: plain.as_ptr() as *mut u8 };
            let mut out = Blob { len: 0, data: null_mut() };
            if CryptProtectData(&input, null(), null(), null(), null(), 0, &mut out) == 0 {
                return Err("DPAPI 加密失败".into());
            }
            Ok(take(out))
        }
    }

    pub fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
        unsafe {
            let input = Blob { len: cipher.len() as u32, data: cipher.as_ptr() as *mut u8 };
            let mut out = Blob { len: 0, data: null_mut() };
            if CryptUnprotectData(&input, null_mut(), null(), null(), null(), 0, &mut out) == 0 {
                return Err("DPAPI 解密失败（只能在原 Windows 用户下读取）".into());
            }
            Ok(take(out))
        }
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        Ok(plain.to_vec())
    }
    pub fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
        Ok(cipher.to_vec())
    }
}

fn note_path(platform: Platform, email: &str) -> Result<std::path::PathBuf, String> {
    Ok(store::account_dir(platform, email)?.join("note.bin"))
}

pub fn load(platform: Platform, email: &str) -> Result<AccountNote, String> {
    let path = note_path(platform, email)?;
    if !path.exists() {
        return Ok(AccountNote::default());
    }
    let raw = std::fs::read(&path).map_err(|e| format!("读取备注失败: {e}"))?;
    let plain = dpapi::unprotect(&raw)?;
    serde_json::from_slice(&plain).map_err(|e| format!("备注格式错误: {e}"))
}

pub fn save(platform: Platform, email: &str, note: &AccountNote) -> Result<(), String> {
    let path = note_path(platform, email)?;
    let empty = note.login.is_empty()
        && note.password.is_empty()
        && note.totp.is_empty()
        && note.note.is_empty();
    if empty {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let plain = serde_json::to_vec(note).map_err(|e| e.to_string())?;
    let cipher = dpapi::protect(&plain)?;
    std::fs::write(&path, cipher).map_err(|e| format!("保存备注失败: {e}"))
}

#[tauri::command]
pub fn get_account_note(id: String) -> Result<AccountNote, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    load(platform, &email)
}

#[tauri::command]
pub fn save_account_note(id: String, note: AccountNote) -> Result<(), String> {
    let (platform, email) = model::parse_account_id(&id)?;
    save(platform, &email, &note)
}
