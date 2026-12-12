//! Qoder / Qoder CN 凭据读写、令牌刷新、OAuth 登录与 Credits 配额拉取。
//!
//! 本机凭据位置：
//!   - CLI (Global): `~/.qoder/.auth/user` + `machine_id`（AES-128-CBC + PKCS7）
//!   - CLI (CN):     `~/.qoder-cn/.auth/user` + `machine_id`
//!   - Desktop:      `%APPDATA%/com.qoder.app.stable/auth.v1.dat`（DPAPI + AES-256-GCM）
//! OpenAPI 端点：
//!   - Global: `https://openapi.qoder.sh`
//!   - CN:     `https://openapi.qoder.com.cn`

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use reqwest::StatusCode;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

use crate::model::{now_ms, QuotaWindow};
use crate::quota::ApiError;
use crate::util;

const GLOBAL_WEBSITE: &str = "https://qoder.com";
const GLOBAL_OPENAPI: &str = "https://openapi.qoder.sh";
const CN_OPENAPI: &str = "https://openapi.qoder.com.cn";
const GLOBAL_DESKTOP_DIR: &str = "com.qoder.app.stable";
const CN_DESKTOP_DIR: &str = "com.qodercn.app.stable";
const QODER_IDE_REDIRECT_URI: &str = "qoder-ide://aicoding.aicoding-agent/login-success";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Global,
    Cn,
}

impl Channel {
    pub fn from_credential(cred: &Value) -> Self {
        match cred.get("login_source").and_then(Value::as_str) {
            Some("qoder_cn") | Some("qodercn") | Some("dedicated_qodercn") => Self::Cn,
            _ => Self::Global,
        }
    }

    pub fn marker(self) -> &'static str {
        match self {
            Self::Global => "qoder",
            Self::Cn => "qoder_cn",
        }
    }

    pub fn openapi_base(self) -> &'static str {
        match self {
            Self::Global => GLOBAL_OPENAPI,
            Self::Cn => CN_OPENAPI,
        }
    }

    pub fn cli_dir_name(self) -> &'static str {
        match self {
            Self::Global => ".qoder",
            Self::Cn => ".qoder-cn",
        }
    }

    pub fn desktop_dir_name(self) -> &'static str {
        match self {
            Self::Global => GLOBAL_DESKTOP_DIR,
            Self::Cn => CN_DESKTOP_DIR,
        }
    }
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|val| match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn first_str(obj: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| non_empty_str(obj.get(*k)))
}

pub fn parse_millis(raw: Option<&Value>) -> Option<i64> {
    let v = raw?;
    if let Some(n) = v.as_i64().or_else(|| v.as_str()?.trim().parse::<i64>().ok()) {
        return Some(if n > 100_000_000_000 {
            n
        } else {
            n.saturating_mul(1000)
        });
    }
    let s = v.as_str()?.trim();
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

pub fn access_token(cred: &Value) -> Option<String> {
    first_str(cred, &["token", "securityOauthToken", "accessToken", "access_token", "security_oauth_token"])
        .or_else(|| cred.get("result").and_then(|r| first_str(r, &["token", "accessToken"])))
        .or_else(|| cred.get("data").and_then(|d| first_str(d, &["token", "accessToken"])))
}

pub fn refresh_token(cred: &Value) -> Option<String> {
    first_str(cred, &["refreshToken", "refresh_token"])
}

pub fn extract_email(cred: &Value) -> Option<String> {
    first_str(cred, &["email", "name", "id", "uid", "user_id"])
}

pub fn extract_avatar(cred: &Value) -> Option<String> {
    first_str(cred, &["avatarUrl", "avatar_url"]).or_else(|| {
        cred.get("cockpit_native_user")
            .and_then(|u| first_str(u, &["avatarUrl", "avatar_url"]))
    })
}

pub fn is_expired(cred: &Value) -> bool {
    let Some(exp_ms) = parse_millis(cred.get("expireTime").or_else(|| cred.get("expire_time"))) else {
        return false;
    };
    exp_ms - now_ms() < 60_000
}

// ---------------------------------------------------------------------------
// 标准 AES-128-CBC + PKCS7（用于解析/写入 ~/.qoder/.auth/user）
// ---------------------------------------------------------------------------

mod aes128 {
    const SBOX: [u8; 256] = [
        0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
        0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
        0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
        0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
        0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
        0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
        0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
        0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
        0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
        0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
        0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
        0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
        0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
        0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
        0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
        0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
    ];

    const INV_SBOX: [u8; 256] = [
        0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
        0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
        0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
        0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
        0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
        0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
        0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
        0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
        0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
        0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
        0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
        0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
        0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
        0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
        0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
        0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
    ];

    const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

    #[inline]
    fn xtime(a: u8) -> u8 {
        (a << 1) ^ (((a >> 7) & 1) * 0x1b)
    }

    #[inline]
    fn mul(mut a: u8, mut b: u8) -> u8 {
        let mut p = 0u8;
        for _ in 0..8 {
            if b & 1 != 0 {
                p ^= a;
            }
            let hi = a & 0x80;
            a <<= 1;
            if hi != 0 {
                a ^= 0x1b;
            }
            b >>= 1;
        }
        p
    }

    fn key_expansion(key: &[u8; 16]) -> [[u8; 16]; 11] {
        let mut rk = [0u8; 176];
        rk[..16].copy_from_slice(key);
        let mut i = 16;
        let mut rcon_i = 0usize;
        while i < 176 {
            let mut tmp = [rk[i - 4], rk[i - 3], rk[i - 2], rk[i - 1]];
            if i % 16 == 0 {
                tmp.rotate_left(1);
                for b in &mut tmp {
                    *b = SBOX[*b as usize];
                }
                tmp[0] ^= RCON[rcon_i];
                rcon_i += 1;
            }
            for j in 0..4 {
                rk[i + j] = rk[i - 16 + j] ^ tmp[j];
            }
            i += 4;
        }
        let mut out = [[0u8; 16]; 11];
        for (r, chunk) in rk.chunks_exact(16).enumerate() {
            out[r].copy_from_slice(chunk);
        }
        out
    }

    fn add_round_key(state: &mut [u8; 16], key: &[u8; 16]) {
        for (s, k) in state.iter_mut().zip(key.iter()) {
            *s ^= *k;
        }
    }

    pub fn encrypt_block(key: &[u8; 16], input: &[u8; 16]) -> [u8; 16] {
        let rk = key_expansion(key);
        let mut s = *input;
        add_round_key(&mut s, &rk[0]);
        for round in 1..=10 {
            for b in &mut s {
                *b = SBOX[*b as usize];
            }
            // ShiftRows
            let t = s;
            s[1] = t[5]; s[5] = t[9]; s[9] = t[13]; s[13] = t[1];
            s[2] = t[10]; s[6] = t[14]; s[10] = t[2]; s[14] = t[6];
            s[3] = t[15]; s[7] = t[3]; s[11] = t[7]; s[15] = t[11];

            if round < 10 {
                for c in 0..4 {
                    let i = c * 4;
                    let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                    let all = a0 ^ a1 ^ a2 ^ a3;
                    s[i] ^= all ^ xtime(a0 ^ a1);
                    s[i + 1] ^= all ^ xtime(a1 ^ a2);
                    s[i + 2] ^= all ^ xtime(a2 ^ a3);
                    s[i + 3] ^= all ^ xtime(a3 ^ a0);
                }
            }
            add_round_key(&mut s, &rk[round]);
        }
        s
    }

    pub fn decrypt_block(key: &[u8; 16], input: &[u8; 16]) -> [u8; 16] {
        let rk = key_expansion(key);
        let mut s = *input;
        add_round_key(&mut s, &rk[10]);
        for round in (0..10).rev() {
            // InvShiftRows
            let t = s;
            s[1] = t[13]; s[5] = t[1]; s[9] = t[5]; s[13] = t[9];
            s[2] = t[10]; s[6] = t[14]; s[10] = t[2]; s[14] = t[6];
            s[3] = t[7]; s[7] = t[11]; s[11] = t[15]; s[15] = t[3];

            for b in &mut s {
                *b = INV_SBOX[*b as usize];
            }
            add_round_key(&mut s, &rk[round]);
            if round > 0 {
                for c in 0..4 {
                    let i = c * 4;
                    let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                    s[i] = mul(a0, 14) ^ mul(a1, 11) ^ mul(a2, 13) ^ mul(a3, 9);
                    s[i + 1] = mul(a0, 9) ^ mul(a1, 14) ^ mul(a2, 11) ^ mul(a3, 13);
                    s[i + 2] = mul(a0, 13) ^ mul(a1, 9) ^ mul(a2, 14) ^ mul(a3, 11);
                    s[i + 3] = mul(a0, 11) ^ mul(a1, 13) ^ mul(a2, 9) ^ mul(a3, 14);
                }
            }
        }
        s
    }

    pub fn cbc_encrypt_pkcs7(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        let pad_len = 16 - (plain.len() % 16);
        let mut padded = Vec::with_capacity(plain.len() + pad_len);
        padded.extend_from_slice(plain);
        padded.resize(plain.len() + pad_len, pad_len as u8);

        let mut prev = *iv;
        let mut out = Vec::with_capacity(padded.len());
        for chunk in padded.chunks_exact(16) {
            let mut block = [0u8; 16];
            for i in 0..16 {
                block[i] = chunk[i] ^ prev[i];
            }
            let enc = encrypt_block(key, &block);
            out.extend_from_slice(&enc);
            prev = enc;
        }
        out
    }

    pub fn cbc_decrypt_pkcs7(key: &[u8; 16], iv: &[u8; 16], cipher: &[u8]) -> Result<Vec<u8>, String> {
        if cipher.is_empty() || cipher.len() % 16 != 0 {
            return Err("Qoder 凭据密文长度无效".to_string());
        }
        let mut prev = *iv;
        let mut out = Vec::with_capacity(cipher.len());
        for chunk in cipher.chunks_exact(16) {
            let mut cblock = [0u8; 16];
            cblock.copy_from_slice(chunk);
            let dec = decrypt_block(key, &cblock);
            for i in 0..16 {
                out.push(dec[i] ^ prev[i]);
            }
            prev = cblock;
        }
        let pad = *out.last().ok_or_else(|| "Qoder 凭据密文为空".to_string())? as usize;
        if pad == 0 || pad > 16 || pad > out.len() {
            return Err("Qoder 凭据解密填充无效".to_string());
        }
        if !out[out.len() - pad..].iter().all(|&b| b as usize == pad) {
            return Err("Qoder 凭据解密校验失败".to_string());
        }
        out.truncate(out.len() - pad);
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// 本机凭据路径（CLI AES-128-CBC 与可选 Desktop auth.v1.dat DPAPI+AES-256-GCM）
// ---------------------------------------------------------------------------

fn cli_auth_dir(channel: Channel) -> Result<PathBuf, String> {
    Ok(dirs::home_dir()
        .ok_or_else(|| "无法获取用户主目录".to_string())?
        .join(channel.cli_dir_name())
        .join(".auth"))
}

fn desktop_auth_dir(channel: Channel) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join("AppData").join("Roaming")))?;
        return Some(base.join(channel.desktop_dir_name()));
    }
    #[cfg(not(windows))]
    {
        let _ = channel;
        None
    }
}

fn read_cli_profile(channel: Channel) -> Result<Option<Value>, String> {
    let dir = cli_auth_dir(channel)?;
    let user_path = dir.join("user");
    if !user_path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read(&user_path).map_err(|e| format!("读取 Qoder CLI 凭据失败: {e}"))?;
    let trimmed = raw
        .iter()
        .copied()
        .collect::<Vec<_>>();
    let text = String::from_utf8_lossy(&trimmed);
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.starts_with('{') {
        let parsed: Value =
            serde_json::from_str(text).map_err(|e| format!("解析 Qoder CLI 凭据失败: {e}"))?;
        return Ok(Some(normalize_client_profile(&parsed, channel)?));
    }

    let machine_id_path = dir.join("machine_id");
    let machine_id = std::fs::read_to_string(&machine_id_path)
        .map_err(|e| format!("读取 {} 失败: {e}", machine_id_path.display()))?;
    let key_slice = machine_id
        .trim()
        .as_bytes()
        .get(..16)
        .ok_or_else(|| "Qoder machine_id 长度不足 16 字节".to_string())?;
    let mut key = [0u8; 16];
    key.copy_from_slice(key_slice);

    let cipher = STANDARD
        .decode(text)
        .map_err(|e| format!("解码 Qoder CLI 密文失败: {e}"))?;
    let plain = aes128::cbc_decrypt_pkcs7(&key, &key, &cipher)?;
    let parsed: Value =
        serde_json::from_slice(&plain).map_err(|e| format!("解析 Qoder CLI JSON 失败: {e}"))?;
    Ok(Some(normalize_client_profile(&parsed, channel)?))
}

#[cfg(windows)]
fn dpapi_unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    #[repr(C)]
    struct Blob {
        cb_data: u32,
        pb_data: *mut u8,
    }
    #[link(name = "crypt32")]
    extern "system" {
        fn CryptUnprotectData(
            data_in: *const Blob,
            data_descr: *mut *mut u16,
            optional_entropy: *const Blob,
            reserved: *mut core::ffi::c_void,
            prompt_struct: *const core::ffi::c_void,
            flags: u32,
            data_out: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    let input = Blob {
        cb_data: u32::try_from(bytes.len()).map_err(|_| "DPAPI 数据过大".to_string())?,
        pb_data: bytes.as_ptr() as *mut u8,
    };
    let mut output = Blob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    unsafe {
        if CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            1,
            &mut output,
        ) == 0
        {
            return Err(format!("DPAPI 解密失败: {}", std::io::Error::last_os_error()));
        }
        let plain = std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec();
        LocalFree(output.pb_data.cast());
        Ok(plain)
    }
}

#[cfg(windows)]
fn desktop_aes_key(root: &Path) -> Result<[u8; 32], String> {
    let state_path = root.join("Local State");
    let raw = std::fs::read(&state_path).map_err(|e| format!("读取 Qoder Local State 失败: {e}"))?;
    let state: Value = serde_json::from_slice(&raw).map_err(|e| format!("解析 Local State 失败: {e}"))?;
    let enc_b64 = state
        .pointer("/os_crypt/encrypted_key")
        .and_then(Value::as_str)
        .ok_or_else(|| "Local State 缺少 encrypted_key".to_string())?;
    let decoded = STANDARD
        .decode(enc_b64)
        .map_err(|e| format!("解码 encrypted_key 失败: {e}"))?;
    if !decoded.starts_with(b"DPAPI") {
        return Err("Local State 密钥格式不受支持".to_string());
    }
    let key = dpapi_unprotect(&decoded[5..])?;
    <[u8; 32]>::try_from(key.as_slice()).map_err(|_| "Qoder Desktop 密钥长度无效".to_string())
}

#[cfg(windows)]
fn read_desktop_profile(channel: Channel) -> Result<Option<Value>, String> {
    let Some(root) = desktop_auth_dir(channel) else {
        return Ok(None);
    };
    let auth_path = root.join("auth.v1.dat");
    if !auth_path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&auth_path).map_err(|e| format!("读取 Qoder Desktop 凭据失败: {e}"))?;
    if !bytes.starts_with(b"v10") || bytes.len() < 31 {
        return Err("Qoder auth.v1.dat 格式不受支持".to_string());
    }
    let key_bytes = desktop_aes_key(&root)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes).map_err(|_| "无效密钥".to_string())?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::try_assume_unique_for_key(&bytes[3..15]).map_err(|_| "无效 nonce".to_string())?;
    let mut buf = bytes[15..].to_vec();
    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut buf)
        .map_err(|_| "解密 Qoder auth.v1.dat 失败".to_string())?;
    let parsed: Value =
        serde_json::from_slice(plain).map_err(|e| format!("解析 Qoder auth.v1.dat 失败: {e}"))?;
    Ok(Some(normalize_client_profile(&parsed, channel)?))
}

#[cfg(not(windows))]
fn read_desktop_profile(_channel: Channel) -> Result<Option<Value>, String> {
    Ok(None)
}

#[cfg(windows)]
fn write_desktop_profile(channel: Channel, profile: &Value) -> Result<(), String> {
    let Some(root) = desktop_auth_dir(channel) else {
        return Ok(());
    };
    if !root.join("Local State").is_file() {
        return Ok(());
    }
    let key_bytes = desktop_aes_key(&root)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes).map_err(|_| "无效密钥".to_string())?;
    let key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes).map_err(|e| format!("生成 nonce 失败: {e}"))?;
    let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes).map_err(|_| "无效 nonce".to_string())?;
    let mut buf = serde_json::to_vec(profile).map_err(|e| e.to_string())?;
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut buf)
        .map_err(|_| "加密 Qoder auth.v1.dat 失败".to_string())?;
    let mut out = Vec::with_capacity(3 + 12 + buf.len());
    out.extend_from_slice(b"v10");
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&buf);
    util::write_atomic(&root.join("auth.v1.dat"), &out)
        .map_err(|e| format!("写入 Qoder Desktop 凭据失败: {e}"))
}

#[cfg(not(windows))]
fn write_desktop_profile(_channel: Channel, _profile: &Value) -> Result<(), String> {
    Ok(())
}

/// 把 CLI / Desktop / Cockpit 导入格式统一成 Switcher 标准 Qoder 凭据对象。
pub fn normalize_client_profile(raw: &Value, channel: Channel) -> Result<Value, String> {
    let token = first_str(
        raw,
        &[
            "token",
            "securityOauthToken",
            "accessToken",
            "access_token",
            "security_oauth_token",
        ],
    )
    .ok_or_else(|| "Qoder 凭据缺少 access token".to_string())?;

    let mut user = raw
        .get("user")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !user.contains_key("id") {
        if let Some(uid) = first_str(raw, &["uid", "user_id", "id"]) {
            user.insert("id".to_string(), Value::String(uid));
        }
    }
    for (from, to) in [
        ("name", "name"),
        ("avatar_url", "avatarUrl"),
        ("avatarUrl", "avatarUrl"),
        ("email", "email"),
        ("data_policy_agreed", "data_policy_agreed"),
        ("is_data_policy_modifiable", "is_data_policy_modifiable"),
        ("user_type", "user_type"),
        ("is_personal_version", "is_personal_version"),
    ] {
        if let Some(v) = raw.get(from) {
            user.entry(to.to_string()).or_insert_with(|| v.clone());
        }
    }

    let mut info = user.clone();
    info.insert("token".to_string(), Value::String(token.clone()));
    info.insert("securityOauthToken".to_string(), Value::String(token));
    let resolved_channel = if raw.get("login_source").is_some() {
        Channel::from_credential(raw)
    } else {
        channel
    };
    info.insert(
        "login_source".to_string(),
        Value::String(resolved_channel.marker().to_string()),
    );
    info.insert("cockpit_native_user".to_string(), Value::Object(user));

    if let Some(refresh) = first_str(raw, &["refreshToken", "refresh_token"]) {
        info.insert("refreshToken".to_string(), Value::String(refresh));
    }
    if let Some(exp) = parse_millis(
        raw.get("expireTime")
            .or_else(|| raw.get("expire_time"))
            .or_else(|| raw.get("expiresAt"))
            .or_else(|| raw.get("expires_at")),
    ) {
        info.insert("expireTime".to_string(), Value::String(exp.to_string()));
    }
    if let Some(rexp) = parse_millis(
        raw.get("refreshTokenExpireTime")
            .or_else(|| raw.get("refresh_token_expire_time"))
            .or_else(|| raw.get("refreshTokenExpiresAt"))
            .or_else(|| raw.get("refresh_expires_at")),
    ) {
        info.insert(
            "refreshTokenExpireTime".to_string(),
            Value::String(rexp.to_string()),
        );
    }

    Ok(Value::Object(info))
}

fn build_cli_profile(info: &Value) -> Result<Value, String> {
    let uid = first_str(info, &["id", "uid", "user_id"])
        .ok_or_else(|| "Qoder 凭据缺少 user_id".to_string())?;
    let tok = access_token(info).ok_or_else(|| "Qoder 凭据缺少 token".to_string())?;
    let refresh = refresh_token(info).unwrap_or_default();
    let expiry_ms = parse_millis(info.get("expireTime").or_else(|| info.get("expire_time")))
        .unwrap_or_else(|| now_ms() + 7 * 86_400_000);
    let refresh_exp_ms =
        parse_millis(info.get("refreshTokenExpireTime").or_else(|| info.get("refresh_token_expire_time")));

    let mut profile = serde_json::Map::new();
    profile.insert("uid".to_string(), json!(uid));
    profile.insert("security_oauth_token".to_string(), json!(tok));
    profile.insert("access_token".to_string(), json!(tok));
    if !refresh.is_empty() {
        profile.insert("refresh_token".to_string(), json!(refresh));
    }
    profile.insert("expire_time".to_string(), json!(expiry_ms / 1000));
    if let Some(ms) = refresh_exp_ms {
        profile.insert("refresh_token_expire_time".to_string(), json!(ms / 1000));
    }
    for (from, to) in [
        ("name", "name"),
        ("email", "email"),
        ("avatarUrl", "avatar_url"),
        ("data_policy_agreed", "data_policy_agreed"),
        ("is_data_policy_modifiable", "is_data_policy_modifiable"),
        ("user_type", "user_type"),
        ("is_personal_version", "is_personal_version"),
    ] {
        if let Some(v) = info
            .get(from)
            .or_else(|| info.get("cockpit_native_user").and_then(|u| u.get(from)))
        {
            profile.insert(to.to_string(), v.clone());
        }
    }
    profile.insert("login_method".to_string(), json!("browser"));
    profile.insert("login_timestamp".to_string(), json!(now_ms() / 1000));
    profile.insert("encrypt_user_info".to_string(), json!(""));
    profile.insert("key".to_string(), json!(""));
    Ok(Value::Object(profile))
}

fn build_desktop_profile(info: &Value) -> Result<Value, String> {
    let uid = first_str(info, &["id", "uid", "user_id"])
        .ok_or_else(|| "Qoder 凭据缺少 user_id".to_string())?;
    let tok = access_token(info).ok_or_else(|| "Qoder 凭据缺少 token".to_string())?;
    let refresh = refresh_token(info).unwrap_or_default();
    let expiry_ms = parse_millis(info.get("expireTime").or_else(|| info.get("expire_time")))
        .unwrap_or_else(|| now_ms() + 7 * 86_400_000);
    let expiry_iso = chrono::DateTime::from_timestamp_millis(expiry_ms)
        .ok_or_else(|| "Qoder expireTime 无效".to_string())?
        .to_rfc3339();
    let mut user = info
        .get("cockpit_native_user")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    user.insert("id".to_string(), json!(uid));
    for key in ["name", "email", "avatarUrl"] {
        if let Some(v) = info.get(key) {
            user.insert(key.to_string(), v.clone());
        }
    }
    let mut profile = json!({
        "schemaVersion": 1,
        "token": tok,
        "refreshToken": refresh,
        "expiresAt": expiry_iso,
        "user": user,
    });
    if let Some(ms) =
        parse_millis(info.get("refreshTokenExpireTime").or_else(|| info.get("refresh_token_expire_time")))
    {
        if let Some(dt) = chrono::DateTime::from_timestamp_millis(ms) {
            profile["refreshTokenExpiresAt"] = json!(dt.to_rfc3339());
        }
    }
    Ok(profile)
}

fn new_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn read_current() -> Result<Option<Value>, String> {
    for channel in [Channel::Global, Channel::Cn] {
        if let Ok(Some(prof)) = read_desktop_profile(channel) {
            return Ok(Some(prof));
        }
        if let Ok(Some(prof)) = read_cli_profile(channel) {
            return Ok(Some(prof));
        }
    }
    Ok(None)
}

pub fn read_all_local() -> Vec<Value> {
    let mut out = Vec::new();
    for channel in [Channel::Global, Channel::Cn] {
        if let Ok(Some(prof)) = read_desktop_profile(channel) {
            out.push(prof);
        }
        if let Ok(Some(prof)) = read_cli_profile(channel) {
            out.push(prof);
        }
    }
    out
}

pub fn write_current(cred: &Value) -> Result<(), String> {
    let channel = Channel::from_credential(cred);

    // 1. CLI: ~/.qoder/.auth/user（或 ~/.qoder-cn/.auth/user）
    let dir = cli_auth_dir(channel)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 Qoder .auth 目录失败: {e}"))?;
    let mid_path = dir.join("machine_id");
    let machine_id = if mid_path.is_file() {
        std::fs::read_to_string(&mid_path).map_err(|e| format!("读取 machine_id 失败: {e}"))?
    } else {
        let id = new_uuid_v4();
        util::write_atomic(&mid_path, id.as_bytes())
            .map_err(|e| format!("写入 Qoder machine_id 失败: {e}"))?;
        id
    };
    let key_slice = machine_id
        .trim()
        .as_bytes()
        .get(..16)
        .ok_or_else(|| "Qoder machine_id 长度不足 16 字节".to_string())?;
    let mut key = [0u8; 16];
    key.copy_from_slice(key_slice);

    let cli_profile = build_cli_profile(cred)?;
    let plain = serde_json::to_vec(&cli_profile).map_err(|e| e.to_string())?;
    let encrypted = aes128::cbc_encrypt_pkcs7(&key, &key, &plain);
    let b64 = STANDARD.encode(encrypted);
    util::write_atomic(&dir.join("user"), b64.as_bytes())
        .map_err(|e| format!("写入 Qoder CLI 凭据失败: {e}"))?;

    // 2. Desktop（如已初始化则同步写入 auth.v1.dat）
    if let Ok(desk_profile) = build_desktop_profile(cred) {
        let _ = write_desktop_profile(channel, &desk_profile);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Qoder OpenAPI：刷新、套餐、Credits 额度、PKCE 设备登录
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum QoderRefreshError {
    Rejected(String),
    Network(String),
}

#[derive(Deserialize)]
struct RenewedDeviceToken {
    device_token: String,
    refresh_token: String,
    expires_at: String,
    #[serde(default)]
    refresh_token_expires_at: Option<String>,
}

pub async fn refresh(
    client: &reqwest::Client,
    credential: &mut Value,
) -> Result<(), QoderRefreshError> {
    let channel = Channel::from_credential(credential);
    let endpoint = channel.openapi_base();
    let tok = access_token(credential)
        .ok_or_else(|| QoderRefreshError::Rejected("Qoder 凭据缺少 access_token".to_string()))?;
    let rtok = refresh_token(credential)
        .ok_or_else(|| QoderRefreshError::Rejected("Qoder 凭据缺少 refresh_token，需重新登录".to_string()))?;

    if let Some(rexp) = parse_millis(
        credential
            .get("refreshTokenExpireTime")
            .or_else(|| credential.get("refresh_token_expire_time")),
    ) {
        if rexp <= now_ms() {
            return Err(QoderRefreshError::Rejected(
                "Qoder refresh_token 已过期，请重新登录".to_string(),
            ));
        }
    }

    let res = client
        .post(format!("{endpoint}/api/v1/deviceToken/refresh"))
        .bearer_auth(&tok)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&json!({ "refresh_token": rtok }))
        .send()
        .await
        .map_err(|e| QoderRefreshError::Network(format!("刷新 Qoder 令牌失败: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return Err(QoderRefreshError::Rejected(
            "Qoder 登录授权已失效，请重新登录".to_string(),
        ));
    }
    if status == StatusCode::BAD_REQUEST
        && (text.contains("invalid refresh_token") || text.contains("invalid_grant"))
    {
        return Err(QoderRefreshError::Rejected(
            "Qoder refresh_token 已失效，请重新登录".to_string(),
        ));
    }
    if !status.is_success() {
        return Err(QoderRefreshError::Network(format!(
            "刷新 Qoder 令牌失败: {status}"
        )));
    }

    let renewed: RenewedDeviceToken = serde_json::from_str(&text)
        .map_err(|e| QoderRefreshError::Network(format!("解析 Qoder 刷新响应失败: {e}")))?;
    let obj = credential
        .as_object_mut()
        .ok_or_else(|| QoderRefreshError::Rejected("Qoder 凭据格式无效".to_string()))?;
    obj.insert("token".to_string(), Value::String(renewed.device_token.clone()));
    obj.insert(
        "securityOauthToken".to_string(),
        Value::String(renewed.device_token),
    );
    obj.insert("refreshToken".to_string(), Value::String(renewed.refresh_token));
    if let Some(exp) = parse_millis(Some(&Value::String(renewed.expires_at))) {
        obj.insert("expireTime".to_string(), Value::String(exp.to_string()));
    }
    if let Some(rexp) = renewed
        .refresh_token_expires_at
        .as_deref()
        .and_then(|s| parse_millis(Some(&Value::String(s.to_string()))))
    {
        obj.insert(
            "refreshTokenExpireTime".to_string(),
            Value::String(rexp.to_string()),
        );
    }
    Ok(())
}

pub struct Snapshot {
    pub plan: String,
    pub avatar: Option<String>,
    pub quotas: Vec<QuotaWindow>,
    pub no_plan: bool,
}

async fn get_json(client: &reqwest::Client, url: &str, token: &str) -> Result<Value, ApiError> {
    let res = client
        .get(url)
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("请求 {url} 失败: {e}")))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!(
            "401 {}",
            text.chars().take(200).collect::<String>()
        )));
    }
    if !status.is_success() {
        return Err(ApiError::Other(format!(
            "{status} {}",
            text.chars().take(200).collect::<String>()
        )));
    }
    serde_json::from_str(&text).map_err(|e| ApiError::Other(format!("解析 Qoder 响应失败: {e}")))
}

fn pick_plan_name(plan_val: Option<&Value>, status_val: Option<&Value>, channel: Channel) -> String {
    let raw = plan_val
        .and_then(|p| first_str(p, &["plan", "tier", "planName", "plan_type", "userLevel"]))
        .or_else(|| status_val.and_then(|s| first_str(s, &["userTag", "userType"])));
    let base = match raw.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "Free".to_string(),
    };
    if channel == Channel::Cn {
        format!("{base} · CN")
    } else {
        base
    }
}

fn percent_points(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (if v <= 1.0 { v * 100.0 } else { v }).clamp(0.0, 100.0)
}

fn parse_usage_bucket(id: &str, title: &str, bucket_root: &Value) -> Option<QuotaWindow> {
    let num = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|n| n.is_finite() && *n >= 0.0);
    let q = bucket_root.get("userQuota").unwrap_or(bucket_root);
    let used = num(q.get("used"));
    let total = num(q.get("total"));
    let remaining_raw = num(q.get("remaining")).or_else(|| match (used, total) {
        (Some(u), Some(t)) => Some((t - u).max(0.0)),
        _ => None,
    });

    let remaining_pct = match (remaining_raw, total) {
        (Some(r), Some(t)) if t > 0.0 => Some(((r / t) * 100.0).clamp(0.0, 100.0).round() as i64),
        _ => {
            let used_pct = match (used, total) {
                (Some(u), Some(t)) if t > 0.0 => Some(((u / t) * 100.0).clamp(0.0, 100.0)),
                _ => num(q.get("percentage"))
                    .or_else(|| num(bucket_root.get("totalUsagePercentage")))
                    .map(percent_points),
            };
            used_pct.map(|u| (100.0 - u).clamp(0.0, 100.0).round() as i64)
        }
    };

    let reset_at = parse_millis(
        q.get("nextResetAt")
            .or_else(|| q.get("resetAt"))
            .or_else(|| bucket_root.get("nextResetAt"))
            .or_else(|| bucket_root.get("resetAt")),
    );

    let value_text = match (remaining_raw, total) {
        (Some(r), Some(t)) if t > 0.0 => Some(format!("{}/{}", r.round() as i64, t.round() as i64)),
        _ => None,
    };

    Some(QuotaWindow {
        id: id.to_string(),
        label: title.to_string(),
        remaining: remaining_pct,
        reset_at,
        value_text,
    })
}

pub async fn fetch_usage(
    client: &reqwest::Client,
    credential: &mut Value,
) -> Result<Snapshot, ApiError> {
    let channel = Channel::from_credential(credential);
    let endpoint = channel.openapi_base();
    let token = access_token(credential)
        .ok_or_else(|| ApiError::Unauthorized("Qoder 凭据缺少 token".to_string()))?;

    let status_val = get_json(client, &format!("{endpoint}/api/v3/user/status"), &token).await?;
    let plan_val = get_json(client, &format!("{endpoint}/api/v2/user/plan"), &token)
        .await
        .ok();
    let usage_val = get_json(client, &format!("{endpoint}/sash/api/v2/me/usage"), &token).await?;

    let avatar = first_str(&status_val, &["avatarUrl", "avatar_url"]);
    if let Some(obj) = credential.as_object_mut() {
        for k in ["id", "name", "email", "avatarUrl"] {
            if let Some(v) = status_val.get(k) {
                obj.insert(k.to_string(), v.clone());
            }
        }
    }

    let mut quotas = Vec::new();
    let display_mode = usage_val
        .get("displayMode")
        .and_then(Value::as_str)
        .unwrap_or("");
    if display_mode != "enterprise" {
        let personal = usage_val
            .get("qoderUsage")
            .filter(|v| v.is_object())
            .unwrap_or(&usage_val);
        if let Some(w) = parse_usage_bucket("qoder_credits", "Credits 额度", personal) {
            quotas.push(w);
        }
    }
    if matches!(display_mode, "enterprise" | "hybrid") {
        if let Some(ent) = usage_val.get("enterpriseUsage").filter(|v| v.is_object()) {
            if let Some(w) = parse_usage_bucket("qoder_ent", "企业 Credits", ent) {
                quotas.push(w);
            }
        }
    }

    let plan = pick_plan_name(plan_val.as_ref(), Some(&status_val), channel);
    let no_plan = quotas.is_empty();

    Ok(Snapshot {
        plan,
        avatar,
        quotas,
        no_plan,
    })
}

pub async fn prepare_oauth(client: &reqwest::Client) -> Result<crate::oauth::PreparedOAuth, String> {
    let mut verifier_bytes = [0u8; 32];
    getrandom::fill(&mut verifier_bytes).map_err(|e| format!("生成随机数失败: {e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let nonce = new_uuid_v4().replace('-', "");

    let auth_url = Url::parse_with_params(
        &format!("{GLOBAL_WEBSITE}/device/selectAccounts"),
        &[
            ("nonce", nonce.as_str()),
            ("challenge", challenge.as_str()),
            ("challenge_method", "S256"),
            ("redirect_uri", QODER_IDE_REDIRECT_URI),
        ],
    )
    .map_err(|e| format!("构造 Qoder 登录链接失败: {e}"))?;

    let client = client.clone();
    let wait = Box::pin(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        #[derive(Deserialize)]
        struct PollRes {
            #[serde(default)]
            token: Option<String>,
            #[serde(default)]
            user_id: Option<String>,
            #[serde(default)]
            refresh_token: Option<String>,
            #[serde(default)]
            expires_at: Option<String>,
            #[serde(default)]
            refresh_token_expires_at: Option<String>,
        }

        let polled = loop {
            if tokio::time::Instant::now() >= deadline {
                return Err("Qoder 浏览器授权超时，请重试".to_string());
            }
            let poll_url = Url::parse_with_params(
                &format!("{GLOBAL_OPENAPI}/api/v1/deviceToken/poll"),
                &[
                    ("nonce", nonce.as_str()),
                    ("verifier", verifier.as_str()),
                    ("challenge_method", "S256"),
                ],
            )
            .map_err(|e| e.to_string())?;

            if let Ok(res) = client.get(poll_url).send().await {
                if res.status().is_success() {
                    if let Ok(data) = res.json::<PollRes>().await {
                        if data
                            .token
                            .as_deref()
                            .map(|s| !s.trim().is_empty())
                            .unwrap_or(false)
                        {
                            break data;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(1200)).await;
        };

        let token = polled.token.unwrap_or_default();
        let status_val = get_json(&client, &format!("{GLOBAL_OPENAPI}/api/v3/user/status"), &token)
            .await
            .map_err(|e| e.into_message())?;

        let mut raw = serde_json::Map::new();
        raw.insert("token".to_string(), Value::String(token.clone()));
        raw.insert("securityOauthToken".to_string(), Value::String(token));
        if let Some(rt) = polled.refresh_token {
            raw.insert("refreshToken".to_string(), Value::String(rt));
        }
        if let Some(uid) = polled
            .user_id
            .or_else(|| first_str(&status_val, &["id", "uid"]))
        {
            raw.insert("id".to_string(), Value::String(uid));
        }
        if let Some(exp) = polled
            .expires_at
            .as_deref()
            .and_then(|s| parse_millis(Some(&Value::String(s.to_string()))))
        {
            raw.insert("expireTime".to_string(), Value::String(exp.to_string()));
        }
        if let Some(rexp) = polled
            .refresh_token_expires_at
            .as_deref()
            .and_then(|s| parse_millis(Some(&Value::String(s.to_string()))))
        {
            raw.insert(
                "refreshTokenExpireTime".to_string(),
                Value::String(rexp.to_string()),
            );
        }
        for k in ["name", "email", "avatarUrl"] {
            if let Some(v) = status_val.get(k) {
                raw.insert(k.to_string(), v.clone());
            }
        }

        let normalized = normalize_client_profile(&Value::Object(raw), Channel::Global)?;
        let email = extract_email(&normalized).ok_or_else(|| "无法获取 Qoder 账号标识".to_string())?;
        Ok((email, normalized))
    });

    Ok(crate::oauth::PreparedOAuth {
        auth_url: auth_url.to_string(),
        wait,
    })
}

pub async fn login_oauth(client: &reqwest::Client) -> Result<(String, Value), String> {
    let prep = prepare_oauth(client).await?;
    crate::oauth::open_url_with_picker(&prep.auth_url)?;
    prep.wait.await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes128_cbc_matches_fips197_and_round_trips_cli_profile() {
        // FIPS-197 Appendix B test vector
        let key: [u8; 16] = [
            0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c,
        ];
        let pt: [u8; 16] = [
            0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d, 0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37, 0x07, 0x34,
        ];
        let expected: [u8; 16] = [
            0x39, 0x25, 0x84, 0x1d, 0x02, 0xdc, 0x09, 0xfb, 0xdc, 0x11, 0x85, 0x97, 0x19, 0x6a, 0x0b, 0x32,
        ];
        assert_eq!(aes128::encrypt_block(&key, &pt), expected);
        assert_eq!(aes128::decrypt_block(&key, &expected), pt);

        let payload = br#"{"uid":"u-1","email":"qoder@example.com","token":"tok"}"#;
        let enc = aes128::cbc_encrypt_pkcs7(&key, &key, payload);
        let dec = aes128::cbc_decrypt_pkcs7(&key, &key, &enc).unwrap();
        assert_eq!(dec, payload);
    }

    #[test]
    fn parses_qoder_usage_envelope() {
        let raw = json!({
            "displayMode": "hybrid",
            "qoderUsage": {
                "userQuota": { "used": 250, "total": 1000, "remaining": 750, "percentage": 0.25 }
            },
            "enterpriseUsage": {
                "userQuota": { "used": 100, "total": 500, "remaining": 400, "percentage": 0.2 }
            }
        });
        let p = parse_usage_bucket("q", "Credits 额度", raw.get("qoderUsage").unwrap()).unwrap();
        assert_eq!(p.remaining, Some(75));
        assert_eq!(p.label, "Credits 额度");
        assert_eq!(p.value_text.as_deref(), Some("750/1000"));
        let e = parse_usage_bucket("e", "企业 Credits", raw.get("enterpriseUsage").unwrap()).unwrap();
        assert_eq!(e.remaining, Some(80));
        assert_eq!(e.value_text.as_deref(), Some("400/500"));
    }
}
