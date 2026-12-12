//! Antigravity 凭据读写。
//!
//! 三处位置（按读取优先级）：
//!   1. Windows Credential Manager  target = `gemini:antigravity`
//!   2. `~/.gemini/jetski-standalone-oauth-token`              （桌面端回退）
//!   3. `~/.gemini/antigravity-cli/antigravity-oauth-token`    （agy CLI，仅初始化后存在）
//!
//! 整个凭据以 `serde_json::Value` 原样保存与回写，只改 token 里的字段，
//! 这样 Agy 新旧两种格式（id_token / id_token_email + writer_id）都能兼容。

use base64::Engine as _;
use serde_json::Value;
use std::path::PathBuf;

use crate::util;

const CRED_TARGET: &str = "gemini:antigravity";
const CRED_USER: &str = "antigravity";
const DESKTOP_FALLBACK_FILE: &str = "jetski-standalone-oauth-token";

fn home() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "无法获取用户主目录".to_string())
}

fn desktop_fallback_path() -> Result<PathBuf, String> {
    Ok(home()?.join(".gemini").join(DESKTOP_FALLBACK_FILE))
}

/// agy CLI 的会话文件；目录不存在说明 CLI 未初始化，就不碰它。
fn cli_session_path() -> Option<PathBuf> {
    let dir = home().ok()?.join(".gemini").join("antigravity-cli");
    if dir.is_dir() {
        Some(dir.join("antigravity-oauth-token"))
    } else {
        None
    }
}

/// 读取当前登录账号的凭据（三处按优先级取第一个能解析的）。
pub fn read_current() -> Result<Option<Value>, String> {
    if let Some(secret) = read_system_secret()? {
        if let Ok(value) = serde_json::from_str::<Value>(&secret) {
            return Ok(Some(value));
        }
    }

    for path in [desktop_fallback_path()?, ] {
        if let Some(value) = util::read_json(&path) {
            return Ok(Some(value));
        }
    }

    if let Some(path) = cli_session_path() {
        if let Some(value) = util::read_json(&path) {
            return Ok(Some(value));
        }
    }

    Ok(None)
}

fn random_writer_id() -> String {
    let mut buf = [0u8; 32];
    if getrandom::fill(&mut buf).is_ok() {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
    } else {
        format!("{}", crate::model::now_ms())
    }
}

fn prepare_payload(value: &Value, existing_writer_id: Option<&str>) -> Value {
    let mut normalized = value.clone();
    if let Some(obj) = normalized.as_object_mut() {
        let missing_auth = obj
            .get("auth_method")
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if missing_auth {
            obj.insert("auth_method".to_string(), Value::String("consumer".to_string()));
        }

        let missing_writer = obj
            .get("writer_id")
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if missing_writer {
            let wid = existing_writer_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(random_writer_id);
            obj.insert("writer_id".to_string(), Value::String(wid));
        }
    }
    normalized
}

/// 切号：优先写 Credential Manager，再写桌面回退文件；agy CLI 已初始化时同步。
pub fn write_current(value: &Value) -> Result<(), String> {
    let existing_writer = read_current()
        .ok()
        .flatten()
        .and_then(|cur| {
            cur.get("writer_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
    let normalized = prepare_payload(value, existing_writer.as_deref());
    let payload = serde_json::to_string(&normalized).map_err(|e| format!("序列化凭据失败: {e}"))?;

    write_system_secret(&payload)?;

    util::write_atomic(&desktop_fallback_path()?, payload.as_bytes())
        .map_err(|e| format!("系统凭据已写入，但桌面回退凭据写入失败: {e}"))?;

    if let Some(path) = cli_session_path() {
        util::write_atomic(&path, payload.as_bytes())
            .map_err(|e| format!("系统凭据已写入，但 agy CLI 凭据写入失败: {e}"))?;
    }

    Ok(())
}

/// 凭据里的邮箱：优先 `id_token_email`，否则解 `id_token` 的 JWT payload。
pub fn extract_email(value: &Value) -> Option<String> {
    if let Some(email) = value.get("id_token_email").and_then(Value::as_str) {
        let email = email.trim();
        if !email.is_empty() {
            return Some(email.to_string());
        }
    }
    let id_token = value.get("id_token").and_then(Value::as_str)?;
    crate::oauth::email_from_id_token(id_token)
}

pub fn token_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get("token")?.get(key)?.as_str()
}

// ---------------------------------------------------------------------------
// Windows Credential Manager
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    #[repr(C)]
    pub struct FileTime {
        pub dw_low_date_time: u32,
        pub dw_high_date_time: u32,
    }

    #[repr(C)]
    pub struct CredentialW {
        pub flags: u32,
        pub cred_type: u32,
        pub target_name: *const u16,
        pub comment: *const u16,
        pub last_written: FileTime,
        pub credential_blob_size: u32,
        pub credential_blob: *const u8,
        pub persist: u32,
        pub attribute_count: u32,
        pub attributes: *const std::ffi::c_void,
        pub target_alias: *const u16,
        pub user_name: *const u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        pub fn CredReadW(
            target_name: *const u16,
            type_: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        pub fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        pub fn CredFree(buffer: *mut std::ffi::c_void);
    }

    pub fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub const CRED_TYPE_GENERIC: u32 = 1;
    pub const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    pub const ERROR_NOT_FOUND: i32 = 1168;
    pub const CRED_MAX_BLOB_SIZE: usize = 5 * 512;

    pub fn null_c_void() -> *const std::ffi::c_void {
        ptr::null()
    }
}

#[cfg(windows)]
fn read_system_secret() -> Result<Option<String>, String> {
    use win::*;

    let target = wide(CRED_TARGET);
    let mut ptr: *mut CredentialW = std::ptr::null_mut();

    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(None);
            }
            return Err(format!("读取 Windows 凭据失败: {err}"));
        }
        if ptr.is_null() {
            return Ok(None);
        }

        let cred = &*ptr;
        let secret = if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
            String::new()
        } else {
            let bytes = std::slice::from_raw_parts(
                cred.credential_blob,
                cred.credential_blob_size as usize,
            );
            String::from_utf8_lossy(bytes).trim().to_string()
        };
        CredFree(ptr.cast());

        if secret.is_empty() {
            Ok(None)
        } else {
            Ok(Some(secret))
        }
    }
}

#[cfg(windows)]
fn write_system_secret(secret: &str) -> Result<(), String> {
    use win::*;

    let blob = secret.as_bytes();
    if blob.len() > CRED_MAX_BLOB_SIZE {
        return Err("凭据超过 Windows Credential Manager 单条大小上限".to_string());
    }

    let target = wide(CRED_TARGET);
    let user = wide(CRED_USER);

    let credential = CredentialW {
        flags: 0,
        cred_type: CRED_TYPE_GENERIC,
        target_name: target.as_ptr(),
        comment: null_c_void().cast(),
        last_written: FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        },
        credential_blob_size: blob.len() as u32,
        credential_blob: blob.as_ptr(),
        persist: CRED_PERSIST_LOCAL_MACHINE,
        attribute_count: 0,
        attributes: null_c_void(),
        target_alias: std::ptr::null(),
        user_name: user.as_ptr(),
    };

    unsafe {
        if CredWriteW(&credential, 0) == 0 {
            return Err(format!(
                "写入 Windows 凭据失败: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn read_system_secret() -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(windows))]
fn write_system_secret(_secret: &str) -> Result<(), String> {
    Err("当前平台尚未实现系统凭据写入".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prepare_payload_populates_auth_method_and_reuses_writer_id() {
        let raw = json!({
            "id_token_email": "user@example.com",
            "token": { "access_token": "tok" }
        });
        let out = prepare_payload(&raw, Some("existing-writer-id"));
        assert_eq!(out.get("auth_method").and_then(Value::as_str), Some("consumer"));
        assert_eq!(
            out.get("writer_id").and_then(Value::as_str),
            Some("existing-writer-id")
        );

        let generated = prepare_payload(&raw, None);
        let wid = generated.get("writer_id").and_then(Value::as_str).unwrap();
        assert!(!wid.is_empty());
    }
}
