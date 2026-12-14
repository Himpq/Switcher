//! WorkBuddy 凭据读写、$wbEncrypted 加解密、令牌刷新、OAuth 登录与积分额度拉取。
//!
//! 本机凭据：`%LOCALAPPDATA%/CodeBuddyExtension/Data/Public/auth/workbuddy-desktop.info`
//! 接口端点：`https://copilot.tencent.com`
//!   - `POST /v2/plugin/auth/token/refresh`
//!   - `POST /v2/billing/meter/get-payment-type`
//!   - `POST /v2/billing/meter/get-user-resource`
//!   - `POST /v2/billing/meter/get-enterprise-user-usage`

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use reqwest::StatusCode;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::model::{now_ms, ModelQuota, QuotaWindow};
use crate::quota::ApiError;
use crate::{store, util};

const ENDPOINT: &str = "https://copilot.tencent.com";
const PREFIX: &str = "/v2/plugin";
// WorkBuddy 网关要求浏览器 User-Agent，缺少会返回 403 / code=10085。
const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const KEY_SCRIPT: &str = r#"
let storage;
try {
  if (typeof process._linkedBinding !== 'function') process.exit(3);
  storage = process._linkedBinding('electron_browser_workbuddy_storage');
} catch (_) { process.exit(3); }
try {
  const c = require('crypto');
  const p = JSON.parse(storage.loggerGet());
  if (p.version !== 1 || typeof p.atRestSecretKey !== 'string') process.exit(2);
  const b = Buffer.from(p.atRestSecretKey, 'base64');
  if (b.length !== 32 || b.toString('base64') !== p.atRestSecretKey || b.every(x => x === 0)) process.exit(2);
  const key = c.createHash('sha256').update(p.atRestSecretKey, 'utf8').digest();
  process.stdout.write(key.toString('base64'));
  key.fill(0); b.fill(0);
} catch (_) { process.exit(2); }
"#;

static KEY_CACHE: OnceLock<Mutex<Option<OfficialKey>>> = OnceLock::new();

#[derive(Clone)]
struct OfficialKey {
    bytes: [u8; 32],
    id: String,
}

impl OfficialKey {
    fn new(bytes: [u8; 32]) -> Self {
        let digest = Sha256::digest(bytes);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Self {
            bytes,
            id: hex[..16].to_string(),
        }
    }

    fn aad(&self) -> Vec<u8> {
        let mut bytes = b"WB-AAD\0\x01".to_vec();
        for value in ["WBEV1", "sym-v1"] {
            bytes.extend_from_slice(&(value.len() as u32).to_be_bytes());
            bytes.extend_from_slice(value.as_bytes());
        }
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&(self.id.len() as u32).to_be_bytes());
        bytes.extend_from_slice(self.id.as_bytes());
        bytes.extend_from_slice(&[2, 0, 0]);
        bytes
    }

    fn open(&self, wrapper: &Value) -> Result<String, String> {
        let obj = wrapper
            .as_object()
            .ok_or_else(|| "WorkBuddy 加密字段格式无效".to_string())?;
        if obj.get("$wbEncrypted") != Some(&json!(1)) {
            return Err("不支持的 WorkBuddy 加密格式".to_string());
        }
        let encoded = obj
            .get("envelope")
            .and_then(Value::as_str)
            .ok_or_else(|| "WorkBuddy 加密字段缺少 envelope".to_string())?;
        let env_bytes = STANDARD
            .decode(encoded)
            .map_err(|_| "WorkBuddy envelope 解码失败".to_string())?;
        let env: Envelope = serde_json::from_slice(&env_bytes)
            .map_err(|_| "WorkBuddy envelope JSON 解析失败".to_string())?;
        if env.suite != 1 || env.key_id != self.id {
            return Err("WorkBuddy 加密密钥不匹配，请重启 WorkBuddy 后重试".to_string());
        }
        let nonce_bytes = STANDARD
            .decode(&env.nonce)
            .map_err(|_| "WorkBuddy nonce 无效".to_string())?;
        let tag_bytes = STANDARD
            .decode(&env.auth_tag)
            .map_err(|_| "WorkBuddy authTag 无效".to_string())?;
        let mut ciphertext = STANDARD
            .decode(&env.ciphertext)
            .map_err(|_| "WorkBuddy ciphertext 无效".to_string())?;
        ciphertext.extend_from_slice(&tag_bytes);

        let unbound = UnboundKey::new(&AES_256_GCM, &self.bytes)
            .map_err(|_| "WorkBuddy 密钥初始化失败".to_string())?;
        let key = LessSafeKey::new(unbound);
        let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
            .map_err(|_| "WorkBuddy nonce 长度无效".to_string())?;
        let plaintext = key
            .open_in_place(nonce, Aad::from(self.aad()), &mut ciphertext)
            .map_err(|_| "WorkBuddy 字段解密失败".to_string())?;
        String::from_utf8(plaintext.to_vec())
            .map_err(|_| "WorkBuddy 解密结果非 UTF-8".to_string())
    }

    fn seal(&self, plaintext: &str) -> Result<Value, String> {
        let mut nonce_bytes = [0u8; 12];
        getrandom::fill(&mut nonce_bytes).map_err(|e| format!("生成随机数失败: {e}"))?;
        let unbound = UnboundKey::new(&AES_256_GCM, &self.bytes)
            .map_err(|_| "WorkBuddy 密钥初始化失败".to_string())?;
        let key = LessSafeKey::new(unbound);
        let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
            .map_err(|_| "WorkBuddy nonce 无效".to_string())?;
        let mut buf = plaintext.as_bytes().to_vec();
        let tag = key
            .seal_in_place_separate_tag(nonce, Aad::from(self.aad()), &mut buf)
            .map_err(|_| "WorkBuddy 字段加密失败".to_string())?;
        let env = Envelope {
            suite: 1,
            key_id: self.id.clone(),
            nonce: STANDARD.encode(nonce_bytes),
            auth_tag: STANDARD.encode(tag.as_ref()),
            ciphertext: STANDARD.encode(&buf),
        };
        let env_json = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
        Ok(json!({
            "$wbEncrypted": 1,
            "envelope": STANDARD.encode(env_json)
        }))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    suite: u32,
    key_id: String,
    nonce: String,
    auth_tag: String,
    ciphertext: String,
}

pub fn find_executables() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let cfg = store::load_config();
    let custom = cfg.workbuddy.path.trim();
    if !custom.is_empty() {
        paths.push(PathBuf::from(custom));
    }

    #[cfg(windows)]
    {
        for hive in [
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall",
            r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall",
            r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ] {
            if let Some(found) = reg_find_workbuddy(hive) {
                paths.push(found);
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            paths.push(local.join("Programs").join("WorkBuddy").join("WorkBuddy.exe"));
        }
        if let Some(pf) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            paths.push(pf.join("WorkBuddy").join("WorkBuddy.exe"));
            paths.push(pf.join("Tencent").join("WorkBuddy").join("WorkBuddy.exe"));
        }
        for drive in ["C:", "D:", "E:", "F:"] {
            paths.push(PathBuf::from(format!("{drive}\\Programs\\WorkBuddy\\WorkBuddy.exe")));
        }
    }
    paths
}

#[cfg(windows)]
fn reg_find_workbuddy(hive: &str) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("reg")
        .args(["query", hive, "/s", "/f", "WorkBuddy.exe", "/d"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.to_ascii_lowercase().find("workbuddy.exe") {
            let before = &trimmed[..idx + "WorkBuddy.exe".len()];
            // reg query line format: `ValueName    REG_SZ    C:\...\WorkBuddy.exe,0`
            let path_str = before
                .rsplit("REG_SZ")
                .next()
                .map(str::trim)
                .unwrap_or("")
                .trim_matches('"');
            if !path_str.is_empty() {
                let p = PathBuf::from(path_str);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn official_node_executable(launcher: &Path) -> PathBuf {
    let base = if launcher.is_dir() {
        launcher.join("WorkBuddy.exe")
    } else {
        launcher.to_path_buf()
    };
    let Some(parent) = base.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return base;
    };
    let Ok(entries) = std::fs::read_dir(parent.join("versions")) else {
        return base;
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let ver: Vec<u32> = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let app_exe = entry.path().join("WorkBuddy-app.exe");
            app_exe.is_file().then_some((ver, app_exe))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, exe)| exe)
        .unwrap_or(base)
}

fn get_official_key() -> Result<OfficialKey, String> {
    let cache = KEY_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some(k) = guard.as_ref() {
            return Ok(k.clone());
        }
    }

    let launcher = find_executables()
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 WorkBuddy.exe，请在设置 → WorkBuddy 中配置安装路径".to_string())?;
    let exe = official_node_executable(&launcher);

    let mut cmd = std::process::Command::new(&exe);
    cmd.env("ELECTRON_RUN_AS_NODE", "1")
        .env_remove("NODE_OPTIONS")
        .args(["-e", KEY_SCRIPT]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let out = cmd
        .output()
        .map_err(|e| format!("启动 WorkBuddy 密钥辅助进程失败: {e}"))?;
    if !out.status.success() || out.stdout.len() != 44 {
        return Err("获取 WorkBuddy 加密密钥失败，请检查 WorkBuddy 安装是否完整".to_string());
    }
    let encoded = std::str::from_utf8(&out.stdout)
        .map_err(|_| "WorkBuddy 密钥输出编码无效".to_string())?;
    let raw = STANDARD
        .decode(encoded.trim())
        .map_err(|_| "WorkBuddy 密钥解码失败".to_string())?;
    let bytes = <[u8; 32]>::try_from(raw.as_slice())
        .map_err(|_| "WorkBuddy 密钥长度无效".to_string())?;
    let key = OfficialKey::new(bytes);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(key.clone());
    }
    Ok(key)
}

fn contains_encrypted_wrapper(v: &Value) -> bool {
    match v {
        Value::Object(map) => {
            if map.get("$wbEncrypted") == Some(&json!(1)) {
                return true;
            }
            map.values().any(contains_encrypted_wrapper)
        }
        Value::Array(arr) => arr.iter().any(contains_encrypted_wrapper),
        _ => false,
    }
}

fn decode_value(v: &Value, key: Option<&OfficialKey>) -> Result<Value, String> {
    match v {
        Value::Object(map) => {
            if map.get("$wbEncrypted") == Some(&json!(1)) {
                let key = key.ok_or_else(|| "缺少 WorkBuddy 解密密钥".to_string())?;
                return Ok(Value::String(key.open(v)?));
            }
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, child) in map {
                out.insert(k.clone(), decode_value(child, key)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(decode_value(item, key)?);
            }
            Ok(Value::Array(out))
        }
        _ => Ok(v.clone()),
    }
}

fn encode_like_template(plain: &Value, template: Option<&Value>, key: &OfficialKey) -> Result<Value, String> {
    match plain {
        Value::String(s) => {
            if template.is_some_and(|t| t.get("$wbEncrypted") == Some(&json!(1))) {
                key.seal(s)
            } else {
                Ok(Value::String(s.clone()))
            }
        }
        Value::Object(map) => {
            let tpl_obj = template.and_then(Value::as_object);
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                let should_seal_sensitive = tpl_obj
                    .and_then(|t| t.get(k))
                    .is_some_and(|t| t.get("$wbEncrypted") == Some(&json!(1)))
                    || (val.is_string()
                        && matches!(
                            k.as_str(),
                            "accessToken" | "refreshToken" | "nickname" | "phoneNumber" | "email"
                        )
                        && template.is_some_and(contains_encrypted_wrapper));
                if should_seal_sensitive {
                    if let Some(s) = val.as_str() {
                        out.insert(k.clone(), key.seal(s)?);
                        continue;
                    }
                }
                let child_tpl = tpl_obj.and_then(|t| t.get(k));
                out.insert(k.clone(), encode_like_template(val, child_tpl, key)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(arr) => {
            let first_tpl = template.and_then(Value::as_array).and_then(|a| a.first());
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(encode_like_template(item, first_tpl, key)?);
            }
            Ok(Value::Array(out))
        }
        _ => Ok(plain.clone()),
    }
}

// ---------------------------------------------------------------------------
// 本地 workbuddy-desktop.info 路径与读写
// ---------------------------------------------------------------------------

pub fn local_auth_file_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join("AppData").join("Local")))
            .ok_or_else(|| "无法定位 LocalAppData".to_string())?;
        return Ok(local
            .join("CodeBuddyExtension")
            .join("Data")
            .join("Public")
            .join("auth")
            .join("workbuddy-desktop.info"));
    }
    #[cfg(not(windows))]
    {
        let home = dirs::home_dir().ok_or_else(|| "无法获取用户主目录".to_string())?;
        if cfg!(target_os = "macos") {
            Ok(home
                .join("Library/Application Support/CodeBuddyExtension/Data/Public/auth/workbuddy-desktop.info"))
        } else {
            Ok(home.join(".local/share/CodeBuddyExtension/Data/Public/auth/workbuddy-desktop.info"))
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

pub fn access_token(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("access_token"))
        .or_else(|| non_empty_str(cred.get("accessToken")))
        .or_else(|| cred.get("auth_raw").and_then(|a| non_empty_str(a.get("accessToken"))))
}

pub fn refresh_token(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("refresh_token"))
        .or_else(|| non_empty_str(cred.get("refreshToken")))
        .or_else(|| cred.get("auth_raw").and_then(|a| non_empty_str(a.get("refreshToken"))))
}

pub fn extract_email(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("email"))
        .or_else(|| non_empty_str(cred.get("nickname")))
        .or_else(|| cred.get("profile_raw").and_then(|p| non_empty_str(p.get("email"))))
        .or_else(|| cred.get("profile_raw").and_then(|p| non_empty_str(p.get("nickname"))))
        .or_else(|| non_empty_str(cred.get("uid")))
}

pub fn extract_avatar(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("avatar_url")).or_else(|| {
        cred.get("profile_raw")
            .and_then(|p| non_empty_str(p.get("avatarUrl").or_else(|| p.get("avatar_url"))))
    })
}

pub fn is_expired(cred: &Value) -> bool {
    let Some(exp) = cred.get("expires_at").and_then(Value::as_i64) else {
        return false;
    };
    let ms = if exp < 100_000_000_000 { exp * 1000 } else { exp };
    ms - now_ms() < 60_000
}

pub fn read_current() -> Result<Option<Value>, String> {
    let path = local_auth_file_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let marker = PathBuf::from(format!("{}.logged-out", path.display()));
    if marker.is_file() {
        return Ok(None);
    }
    let Some(raw) = util::read_json(&path) else {
        return Ok(None);
    };
    let decoded = if contains_encrypted_wrapper(&raw) {
        let key = get_official_key()?;
        decode_value(&raw, Some(&key))?
    } else {
        raw
    };

    let auth = decoded.get("auth").cloned().unwrap_or(json!({}));
    let account = decoded.get("account").cloned().unwrap_or(json!({}));
    let tok = non_empty_str(auth.get("accessToken")).or_else(|| non_empty_str(decoded.get("accessToken")));
    let Some(access_tok) = tok else {
        return Ok(None);
    };
    let ref_tok = non_empty_str(auth.get("refreshToken"));
    let uid = non_empty_str(account.get("uid"));
    let nickname = non_empty_str(account.get("nickname"));
    let email = non_empty_str(account.get("email"))
        .or_else(|| nickname.clone())
        .or_else(|| uid.clone())
        .unwrap_or_default();
    if email.is_empty() {
        return Ok(None);
    }

    let mut out = json!({
        "access_token": access_tok,
        "token_type": non_empty_str(auth.get("tokenType")).unwrap_or_else(|| "Bearer".to_string()),
        "email": email,
        "auth_raw": auth,
        "profile_raw": account,
    });
    if let Some(rt) = ref_tok {
        out["refresh_token"] = Value::String(rt);
    }
    if let Some(exp) = auth.get("expiresAt").and_then(Value::as_i64) {
        out["expires_at"] = json!(exp);
    }
    if let Some(dom) = non_empty_str(auth.get("domain")) {
        out["domain"] = Value::String(dom);
    }
    if let Some(u) = uid {
        out["uid"] = Value::String(u);
    }
    if let Some(n) = nickname {
        out["nickname"] = Value::String(n);
    }
    if let Some(eid) = non_empty_str(account.get("enterpriseId")) {
        out["enterprise_id"] = Value::String(eid);
    }
    Ok(Some(out))
}

pub fn write_current(cred: &Value) -> Result<(), String> {
    let path = local_auth_file_path()?;
    let existing_raw = util::read_json(&path);
    let encrypt = existing_raw.as_ref().is_some_and(contains_encrypted_wrapper);

    let key = if encrypt { Some(get_official_key()?) } else { None };
    let existing_plain = match (&existing_raw, key.as_ref()) {
        (Some(raw), Some(k)) => decode_value(raw, Some(k))?,
        (Some(raw), None) => raw.clone(),
        _ => json!({}),
    };

    let tok = access_token(cred).ok_or_else(|| "WorkBuddy 凭据缺少 access_token".to_string())?;
    let rtok = refresh_token(cred);
    let uid = non_empty_str(cred.get("uid"))
        .or_else(|| cred.get("profile_raw").and_then(|p| non_empty_str(p.get("uid"))))
        .unwrap_or_default();
    let nickname = non_empty_str(cred.get("nickname"))
        .or_else(|| non_empty_str(cred.get("email")))
        .unwrap_or_else(|| uid.clone());

    let mut auth = cred
        .get("auth_raw")
        .and_then(Value::as_object)
        .cloned()
        .or_else(|| existing_plain.get("auth").and_then(Value::as_object).cloned())
        .unwrap_or_default();
    auth.insert("accessToken".to_string(), Value::String(tok));
    if let Some(rt) = rtok {
        auth.insert("refreshToken".to_string(), Value::String(rt));
    }
    if let Some(dom) = non_empty_str(cred.get("domain")) {
        auth.insert("domain".to_string(), Value::String(dom));
    }
    if let Some(exp) = cred.get("expires_at").and_then(Value::as_i64) {
        auth.insert("expiresAt".to_string(), json!(exp));
    }
    auth.insert("lastRefreshTime".to_string(), json!(now_ms()));

    let mut account = cred
        .get("profile_raw")
        .and_then(Value::as_object)
        .cloned()
        .or_else(|| existing_plain.get("account").and_then(Value::as_object).cloned())
        .unwrap_or_default();
    if !uid.is_empty() {
        account.insert("uid".to_string(), Value::String(uid.clone()));
    }
    if !nickname.is_empty() {
        account.insert("nickname".to_string(), Value::String(nickname));
    }
    if let Some(email) = non_empty_str(cred.get("email")).filter(|e| e.contains('@')) {
        account.insert("email".to_string(), Value::String(email));
    }
    account.insert("lastLogin".to_string(), Value::Bool(true));

    let account_val = Value::Object(account);
    let accounts_arr = vec![account_val.clone()];
    let mut session = existing_plain.as_object().cloned().unwrap_or_default();
    session.insert("auth".to_string(), Value::Object(auth));
    session.insert("account".to_string(), account_val);
    session.insert("accounts".to_string(), Value::Array(accounts_arr.clone()));
    session.insert("allAccounts".to_string(), Value::Array(accounts_arr));

    let session_val = Value::Object(session);
    let final_val = match (&existing_raw, key.as_ref()) {
        (Some(tpl), Some(k)) => encode_like_template(&session_val, Some(tpl), k)?,
        _ => session_val,
    };

    util::write_json_atomic(&path, &final_val)?;
    let marker = PathBuf::from(format!("{}.logged-out", path.display()));
    if marker.is_file() {
        let _ = std::fs::remove_file(marker);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// WorkBuddy API：刷新、OAuth 登录、积分资源查询
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum WorkbuddyRefreshError {
    Rejected(String),
    Network(String),
}

pub async fn refresh(client: &reqwest::Client, cred: &mut Value) -> Result<(), WorkbuddyRefreshError> {
    let tok = access_token(cred)
        .ok_or_else(|| WorkbuddyRefreshError::Rejected("WorkBuddy 缺少 access_token".to_string()))?;
    let rtok = refresh_token(cred).ok_or_else(|| {
        WorkbuddyRefreshError::Rejected("WorkBuddy 缺少 refresh_token，需重新登录".to_string())
    })?;

    let mut req = client
        .post(format!("{ENDPOINT}{PREFIX}/auth/token/refresh"))
        .header(reqwest::header::USER_AGENT, BROWSER_UA)
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {tok}"))
        .header("X-Refresh-Token", &rtok)
        .header("X-Auth-Refresh-Source", "plugin")
        .json(&json!({}));
    if let Some(dom) = non_empty_str(cred.get("domain")) {
        req = req.header("X-Domain", dom);
    }

    let res = req
        .send()
        .await
        .map_err(|e| WorkbuddyRefreshError::Network(format!("刷新 WorkBuddy 令牌失败: {e}")))?;
    let status = res.status();
    let body: Value = res
        .json()
        .await
        .map_err(|e| WorkbuddyRefreshError::Network(format!("解析 WorkBuddy 刷新响应失败: {e}")))?;

    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(WorkbuddyRefreshError::Rejected(
            "WorkBuddy 登录授权已失效，请重新登录".to_string(),
        ));
    }
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 && code != 200 {
        let msg = body
            .get("message")
            .or_else(|| body.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        if msg.to_ascii_lowercase().contains("token") || code == 401 || code == 10004 {
            return Err(WorkbuddyRefreshError::Rejected(format!(
                "WorkBuddy 授权失效 (code={code}): {msg}"
            )));
        }
        return Err(WorkbuddyRefreshError::Network(format!(
            "刷新 WorkBuddy 令牌失败 (code={code}): {msg}"
        )));
    }

    let Some(data) = body.get("data") else {
        return Err(WorkbuddyRefreshError::Network("刷新响应缺少 data".to_string()));
    };
    if let Some(obj) = cred.as_object_mut() {
        if let Some(new_at) = non_empty_str(data.get("accessToken").or_else(|| data.get("access_token"))) {
            obj.insert("access_token".to_string(), Value::String(new_at));
        }
        if let Some(new_rt) = non_empty_str(data.get("refreshToken").or_else(|| data.get("refresh_token"))) {
            obj.insert("refresh_token".to_string(), Value::String(new_rt));
        }
        if let Some(exp) = parse_token_expiry(data) {
            obj.insert("expires_at".to_string(), json!(exp));
        }
        if let Some(dom) = non_empty_str(data.get("domain")) {
            obj.insert("domain".to_string(), Value::String(dom));
        }
        obj.insert("auth_raw".to_string(), data.clone());
    }
    Ok(())
}

fn parse_token_expiry(data: &Value) -> Option<i64> {
    if let Some(exp) = data.get("expiresAt").or_else(|| data.get("expires_at")).and_then(Value::as_i64) {
        return Some(if exp < 100_000_000_000 { exp * 1000 } else { exp });
    }
    data.get("expiresIn")
        .or_else(|| data.get("expires_in"))
        .and_then(Value::as_i64)
        .map(|sec| now_ms() + sec * 1000)
}

pub struct Snapshot {
    pub plan: String,
    pub avatar: Option<String>,
    pub quotas: Vec<QuotaWindow>,
    pub models: Option<Vec<ModelQuota>>,
    pub no_plan: bool,
}

fn parse_f64(v: Option<&Value>) -> Option<f64> {
    v.and_then(|val| val.as_f64().or_else(|| val.as_str()?.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

fn parse_cycle_end(v: Option<&Value>) -> Option<i64> {
    if let Some(n) = v.and_then(Value::as_i64) {
        return Some(if n < 100_000_000_000 { n * 1000 } else { n });
    }
    let s = v.and_then(Value::as_str)?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_millis());
    }
    // Format from Tencent billing: "2026-12-13 10:22:26" (UTC+8 / Beijing time)
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        let offset = chrono::FixedOffset::east_opt(8 * 3600)?;
        return offset
            .from_local_datetime(&naive)
            .single()
            .map(|dt| dt.timestamp_millis());
    }
    None
}

use chrono::TimeZone;

pub struct CheckinOutcome {
    pub already_checked_in: bool,
    pub message: String,
    pub streak_days: Option<i64>,
    pub reward_points: Option<i64>,
}

fn build_authed_post(
    client: &reqwest::Client,
    cred: &Value,
    url: String,
) -> Result<reqwest::RequestBuilder, ApiError> {
    let tok = access_token(cred)
        .ok_or_else(|| ApiError::Unauthorized("WorkBuddy 缺少 access_token".to_string()))?;
    let uid = non_empty_str(cred.get("uid"));
    let eid = non_empty_str(cred.get("enterprise_id"));
    let dom = non_empty_str(cred.get("domain"));

    let mut req = client
        .post(url)
        .header(reqwest::header::USER_AGENT, BROWSER_UA)
        .header(reqwest::header::ACCEPT, "application/json, text/plain, */*")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {tok}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    if let Some(u) = &uid {
        req = req.header("X-User-Id", u);
    }
    if let Some(e) = &eid {
        req = req.header("X-Enterprise-Id", e).header("X-Tenant-Id", e);
    }
    if let Some(d) = &dom {
        req = req.header("X-Domain", d);
    }
    Ok(req)
}

fn find_bool_field(body: &Value, keys: &[&str]) -> Option<bool> {
    let candidates = [
        body.get("data").and_then(|d| d.get("data")),
        body.get("data"),
        Some(body),
    ];
    for obj in candidates.into_iter().flatten() {
        for key in keys {
            if let Some(val) = obj.get(*key).and_then(Value::as_bool) {
                return Some(val);
            }
        }
    }
    None
}

fn find_i64_field(body: &Value, keys: &[&str]) -> Option<i64> {
    let candidates = [
        body.get("data").and_then(|d| d.get("data")),
        body.get("data"),
        Some(body),
    ];
    for obj in candidates.into_iter().flatten() {
        for key in keys {
            if let Some(v) = obj.get(*key) {
                if let Some(n) = v.as_i64() {
                    return Some(n);
                }
                if let Some(s) = v.as_str() {
                    if let Ok(n) = s.trim().parse::<i64>() {
                        return Some(n);
                    }
                }
            }
        }
    }
    None
}

fn extract_api_code_msg(body: &Value) -> (Option<i64>, String) {
    let code = body.get("code").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    });
    let msg = body
        .get("message")
        .or_else(|| body.get("msg"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    (code, msg)
}

fn check_http_status(status: StatusCode, text: &str, action: &str) -> Result<(), ApiError> {
    if status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {text}")));
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(ApiError::Other(format!("{action}请求过于频繁 (429)，请稍后再试")));
    }
    if status == StatusCode::FORBIDDEN {
        return Err(ApiError::Other(format!(
            "{action}被拒绝 (403)，可能触发风控或协议已变动"
        )));
    }
    if !status.is_success() {
        return Err(ApiError::Other(format!(
            "{action}失败 ({status}) {}",
            text.chars().take(200).collect::<String>()
        )));
    }
    Ok(())
}

/// 手动执行一次 WorkBuddy 每日签到：先查状态保持幂等，未签才调用签到接口。
pub async fn daily_checkin(
    client: &reqwest::Client,
    cred: &Value,
) -> Result<CheckinOutcome, ApiError> {
    // 1. 先查询当日签到状态，已签则直接返回，避免重复提交触发风控
    let status_res = build_authed_post(
        client,
        cred,
        format!("{ENDPOINT}/v2/billing/meter/checkin-activity-status"),
    )?
    .json(&json!({}))
    .send()
    .await
    .map_err(|e| ApiError::Other(format!("查询 WorkBuddy 签到状态失败: {e}")))?;

    let status_http = status_res.status();
    let status_text = status_res.text().await.unwrap_or_default();
    check_http_status(status_http, &status_text, "查询签到状态")?;

    let status_body: Value = serde_json::from_str(&status_text)
        .map_err(|e| ApiError::Other(format!("解析签到状态响应失败: {e}")))?;
    let (status_code, status_msg) = extract_api_code_msg(&status_body);
    if let Some(code) = status_code {
        if code == 401 || status_msg.to_ascii_lowercase().contains("unauthorized") {
            return Err(ApiError::Unauthorized(format!("code={code} {status_msg}")));
        }
        if code != 0 && code != 200 {
            return Err(ApiError::Other(format!(
                "查询签到状态失败 (code={code}): {status_msg}"
            )));
        }
    }

    let streak_days = find_i64_field(
        &status_body,
        &[
            "streakDays",
            "streak",
            "continuousDays",
            "consecutiveDays",
            "checkinDays",
        ],
    );
    let already_signed = find_bool_field(
        &status_body,
        &[
            "todayCheckedIn",
            "hasCheckedIn",
            "isCheckedIn",
            "checkedIn",
            "todaySigned",
            "signedIn",
        ],
    )
    .unwrap_or(false);

    if already_signed {
        let message = match streak_days {
            Some(days) if days > 0 => format!("今日已签到（连登 {days} 天）"),
            _ => "今日已签到".to_string(),
        };
        return Ok(CheckinOutcome {
            already_checked_in: true,
            message,
            streak_days,
            reward_points: None,
        });
    }

    // 2. 执行每日签到
    let checkin_res = build_authed_post(
        client,
        cred,
        format!("{ENDPOINT}/v2/billing/meter/daily-checkin"),
    )?
    .json(&json!({}))
    .send()
    .await
    .map_err(|e| ApiError::Other(format!("请求 WorkBuddy 签到接口失败: {e}")))?;

    let checkin_http = checkin_res.status();
    let checkin_text = checkin_res.text().await.unwrap_or_default();
    check_http_status(checkin_http, &checkin_text, "签到")?;

    let body: Value = serde_json::from_str(&checkin_text)
        .map_err(|e| ApiError::Other(format!("解析签到响应失败: {e}")))?;
    let (code, msg) = extract_api_code_msg(&body);
    let lower_msg = msg.to_ascii_lowercase();

    let is_duplicate = code == Some(10001)
        || msg.contains("已签到")
        || msg.contains("已经签到")
        || lower_msg.contains("already");

    if is_duplicate {
        let message = match streak_days {
            Some(days) if days > 0 => format!("今日已签到（连登 {days} 天）"),
            _ => "今日已签到".to_string(),
        };
        return Ok(CheckinOutcome {
            already_checked_in: true,
            message,
            streak_days,
            reward_points: None,
        });
    }

    if let Some(c) = code {
        if c == 401 || lower_msg.contains("unauthorized") {
            return Err(ApiError::Unauthorized(format!("code={c} {msg}")));
        }
        if c != 0 && c != 200 {
            return Err(ApiError::Other(format!("签到失败 (code={c}): {msg}")));
        }
    }

    let final_streak = find_i64_field(
        &body,
        &[
            "streakDays",
            "streak",
            "continuousDays",
            "consecutiveDays",
            "checkinDays",
        ],
    )
    .or(streak_days);
    let reward_points = find_i64_field(
        &body,
        &[
            "rewardPoints",
            "points",
            "credit",
            "credits",
            "reward",
            "amount",
        ],
    );

    let message = match (reward_points, final_streak) {
        (Some(pts), Some(days)) if pts > 0 && days > 0 => {
            format!("签到成功，+{pts} 积分（连登 {days} 天）")
        }
        (Some(pts), _) if pts > 0 => format!("签到成功，+{pts} 积分"),
        (_, Some(days)) if days > 0 => format!("签到成功（连登 {days} 天）"),
        _ => "签到成功".to_string(),
    };

    Ok(CheckinOutcome {
        already_checked_in: false,
        message,
        streak_days: final_streak,
        reward_points,
    })
}

pub async fn fetch_usage(
    client: &reqwest::Client,
    cred: &Value,
) -> Result<Snapshot, ApiError> {
    let build_post = |url: String| build_authed_post(client, cred, url);

    // 1. Payment type
    let mut plan = String::new();
    if let Ok(req) = build_post(format!("{ENDPOINT}/v2/billing/meter/get-payment-type")) {
        if let Ok(res) = req.json(&json!({})).send().await {
            if let Ok(v) = res.json::<Value>().await {
                let ptype = v
                    .get("data")
                    .and_then(|d| d.as_str().or_else(|| d.get("paymentType").and_then(Value::as_str)));
                if let Some(raw) = ptype.map(str::trim).filter(|s| !s.is_empty()) {
                    plan = match raw.to_ascii_lowercase().as_str() {
                        "free" => "Free".to_string(),
                        "pro" => "Pro".to_string(),
                        "enterprise" => "Enterprise".to_string(),
                        _ => raw.to_string(),
                    };
                }
            }
        }
    }

    // 2. User resource packages
    let res = build_post(format!("{ENDPOINT}/v2/billing/meter/get-user-resource"))?
        .json(&json!({
            "PageNumber": 1,
            "PageSize": 100,
            "ProductCode": "p_tcaca",
            "Status": [0, 3],
            "OnlyValidPeriod": true
        }))
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("请求 WorkBuddy 额度失败: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {text}")));
    }
    if !status.is_success() {
        return Err(ApiError::Other(format!(
            "{status} {}",
            text.chars().take(200).collect::<String>()
        )));
    }
    let body: Value = serde_json::from_str(&text)
        .map_err(|e| ApiError::Other(format!("解析 WorkBuddy 额度失败: {e}")))?;

    if let Some(code) = body.get("code").and_then(Value::as_i64) {
        if code != 0 && code != 200 {
            let msg = body
                .get("message")
                .or_else(|| body.get("msg"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            if code == 401 || msg.to_ascii_lowercase().contains("unauthorized") {
                return Err(ApiError::Unauthorized(format!("code={code} {msg}")));
            }
            return Err(ApiError::Other(format!("code={code} {msg}")));
        }
    }

    // Parse Accounts list (`data.Response.Data.Accounts` or `data.resources`)
    let items = [
        "/data/Response/Data/Accounts",
        "/data/data/Response/Data/Accounts",
        "/data/resources",
        "/data/data/resources",
    ]
    .into_iter()
    .find_map(|p| body.pointer(p).and_then(Value::as_array))
    .cloned()
    .unwrap_or_default();

    struct Bucket {
        remain: f64,
        total: f64,
        earliest_end: Option<i64>,
    }

    let mut total_remain = 0.0;
    let mut total_size = 0.0;
    let mut overall_end: Option<i64> = None;
    let mut by_pkg: BTreeMap<String, Bucket> = BTreeMap::new();

    for item in &items {
        let size = parse_f64(
            item.get("CycleCapacitySizePrecise")
                .or_else(|| item.get("CycleCapacitySize"))
                .or_else(|| item.get("CapacitySizePrecise"))
                .or_else(|| item.get("CapacitySize")),
        )
        .unwrap_or(0.0);
        let remain = parse_f64(
            item.get("CycleCapacityRemainPrecise")
                .or_else(|| item.get("CycleCapacityRemain"))
                .or_else(|| item.get("CapacityRemainPrecise"))
                .or_else(|| item.get("CapacityRemain")),
        )
        .unwrap_or(0.0);
        if size <= 0.0 {
            continue;
        }
        let end_ms = parse_cycle_end(item.get("DeductionEndTime"))
            .or_else(|| parse_cycle_end(item.get("CycleEndTime")));

        total_remain += remain;
        total_size += size;
        if remain > 0.0 {
            if let Some(t) = end_ms {
                overall_end = Some(overall_end.map_or(t, |cur| cur.min(t)));
            }
        }

        let pkg_name = non_empty_str(item.get("PackageName"))
            .or_else(|| non_empty_str(item.get("SubProductName")))
            .or_else(|| non_empty_str(item.get("PackageCode")))
            .unwrap_or_else(|| "积分包".to_string());
        let entry = by_pkg.entry(pkg_name).or_insert(Bucket {
            remain: 0.0,
            total: 0.0,
            earliest_end: None,
        });
        entry.remain += remain;
        entry.total += size;
        if remain > 0.0 {
            if let Some(t) = end_ms {
                entry.earliest_end = Some(entry.earliest_end.map_or(t, |cur| cur.min(t)));
            }
        }
    }

    let mut quotas = Vec::new();
    if total_size > 0.0 {
        let pct = ((total_remain / total_size) * 100.0).clamp(0.0, 100.0).round() as i64;
        quotas.push(QuotaWindow {
            id: "wb_total".to_string(),
            label: "积分额度".to_string(),
            remaining: Some(pct),
            reset_at: overall_end,
            value_text: Some(format!("{}/{}", total_remain.round() as i64, total_size.round() as i64)),
        });
    }

    let models: Vec<ModelQuota> = by_pkg
        .into_iter()
        .map(|(name, b)| {
            let pct = if b.total > 0.0 {
                Some(((b.remain / b.total) * 100.0).clamp(0.0, 100.0).round() as i64)
            } else {
                None
            };
            ModelQuota {
                id: name.clone(),
                name: format!("{} ({}/{})", name, b.remain.round() as i64, b.total.round() as i64),
                remaining: pct,
                reset_at: b.earliest_end,
            }
        })
        .collect();

    if plan.is_empty() {
        plan = "Free".to_string();
    }

    Ok(Snapshot {
        plan,
        avatar: extract_avatar(cred),
        no_plan: quotas.is_empty(),
        quotas,
        models: if models.is_empty() { None } else { Some(models) },
    })
}

pub async fn prepare_oauth(client: &reqwest::Client) -> Result<crate::oauth::PreparedOAuth, String> {
    let res = client
        .post(format!("{ENDPOINT}{PREFIX}/auth/state?platform=workbuddy"))
        .header(reqwest::header::USER_AGENT, BROWSER_UA)
        .header("X-No-Authorization", "true")
        .header("X-No-User-Id", "true")
        .header("X-No-Enterprise-Id", "true")
        .header("X-No-Department-Info", "true")
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| format!("请求 WorkBuddy auth/state 失败: {e}"))?;

    let body: Value = res
        .json()
        .await
        .map_err(|e| format!("解析 WorkBuddy auth/state 响应失败: {e}"))?;
    let data = body
        .get("data")
        .ok_or_else(|| "WorkBuddy auth/state 响应缺少 data".to_string())?;
    let state = data
        .get("state")
        .and_then(Value::as_str)
        .ok_or_else(|| "WorkBuddy auth/state 响应缺少 state".to_string())?
        .to_string();
    let auth_url = data
        .get("authUrl")
        .or_else(|| data.get("auth_url"))
        .or_else(|| data.get("url"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{ENDPOINT}/login?state={state}"));

    let client = client.clone();
    let wait = Box::pin(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        let token_data = loop {
            if tokio::time::Instant::now() >= deadline {
                return Err("WorkBuddy 浏览器授权超时，请重试".to_string());
            }
            if let Ok(resp) = client
                .get(format!("{ENDPOINT}{PREFIX}/auth/token?state={state}"))
                .header(reqwest::header::USER_AGENT, BROWSER_UA)
                .header("X-No-Authorization", "true")
                .header("X-No-User-Id", "true")
                .header("X-No-Enterprise-Id", "true")
                .header("X-No-Department-Info", "true")
                .send()
                .await
            {
                if let Ok(b) = resp.json::<Value>().await {
                    let code = b.get("code").and_then(Value::as_i64).unwrap_or(-1);
                    if matches!(code, 0 | 200) {
                        if let Some(d) = b.get("data") {
                            if non_empty_str(d.get("accessToken").or_else(|| d.get("access_token"))).is_some() {
                                break d.clone();
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
        };

        let access_tok = non_empty_str(token_data.get("accessToken").or_else(|| token_data.get("access_token")))
            .ok_or_else(|| "WorkBuddy OAuth 缺少 accessToken".to_string())?;
        let domain = non_empty_str(token_data.get("domain"));

        // 获取账号资料
        let mut profile = json!({});
        let mut acc_req = client
            .get(format!("{ENDPOINT}{PREFIX}/accounts"))
            .header(reqwest::header::USER_AGENT, BROWSER_UA)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {access_tok}"));
        if let Some(d) = &domain {
            acc_req = acc_req.header("X-Domain", d);
        }
        if let Ok(acc_res) = acc_req.send().await {
            if let Ok(acc_body) = acc_res.json::<Value>().await {
                if let Some(arr) = acc_body
                    .get("data")
                    .and_then(|d| d.get("accounts"))
                    .and_then(Value::as_array)
                {
                    if let Some(picked) = arr
                        .iter()
                        .find(|a| a.get("lastLogin").and_then(Value::as_bool) == Some(true))
                        .or_else(|| arr.first())
                    {
                        profile = picked.clone();
                    }
                }
            }
        }

        let uid = non_empty_str(profile.get("uid"));
        let nickname = non_empty_str(profile.get("nickname"));
        let email = non_empty_str(profile.get("email"))
            .or_else(|| nickname.clone())
            .or_else(|| uid.clone())
            .ok_or_else(|| "无法获取 WorkBuddy 账号标识".to_string())?;

        let mut cred = json!({
            "access_token": access_tok,
            "token_type": "Bearer",
            "email": email,
            "auth_raw": token_data,
            "profile_raw": profile,
        });
        if let Some(rt) = non_empty_str(token_data.get("refreshToken").or_else(|| token_data.get("refresh_token"))) {
            cred["refresh_token"] = Value::String(rt);
        }
        if let Some(exp) = parse_token_expiry(&token_data) {
            cred["expires_at"] = json!(exp);
        }
        if let Some(d) = domain {
            cred["domain"] = Value::String(d);
        }
        if let Some(u) = uid {
            cred["uid"] = Value::String(u);
        }
        if let Some(n) = nickname {
            cred["nickname"] = Value::String(n);
        }
        if let Some(eid) = non_empty_str(profile.get("enterpriseId")) {
            cred["enterprise_id"] = Value::String(eid);
        }

        Ok((email, cred))
    });

    Ok(crate::oauth::PreparedOAuth { auth_url, wait })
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
    fn official_key_seals_and_opens_round_trip() {
        let key = OfficialKey::new([7u8; 32]);
        let sealed = key.seal("secret-wb-token").unwrap();
        assert_eq!(sealed.get("$wbEncrypted"), Some(&json!(1)));
        let opened = key.open(&sealed).unwrap();
        assert_eq!(opened, "secret-wb-token");
    }

    #[test]
    fn encode_decode_preserves_template_shape() {
        let key = OfficialKey::new([9u8; 32]);
        let tpl = json!({
            "auth": { "accessToken": key.seal("old").unwrap(), "expiresIn": 100 },
            "account": { "uid": "u1", "nickname": key.seal("old-nick").unwrap() }
        });
        let plain = json!({
            "auth": { "accessToken": "new-tok", "expiresIn": 200 },
            "account": { "uid": "u1", "nickname": "new-nick" }
        });
        let encoded = encode_like_template(&plain, Some(&tpl), &key).unwrap();
        assert_eq!(encoded.pointer("/auth/accessToken/$wbEncrypted"), Some(&json!(1)));
        let decoded = decode_value(&encoded, Some(&key)).unwrap();
        assert_eq!(decoded, plain);
    }
}
