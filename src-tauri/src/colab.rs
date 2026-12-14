//! Google Colab CLI 凭据读写（Windows 凭据管理器 / ~/.config/colab-cli/token.json）、
//! OAuth 登录、Refresh Token 批量导入、令牌刷新与 Compute Units 额度查询。

use reqwest::StatusCode;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::TcpListener;
use url::Url;

use crate::model::{now_ms, ColabAssignResult, ColabKeepaliveResult, ColabRuntime, QuotaWindow};
use crate::oauth;
use crate::quota::ApiError;

pub const CLIENT_ID: &str =
    "764086051850-6qr4p6gpi6hn506pt8ejuq83di341hur.apps.googleusercontent.com";
pub const CLIENT_SECRET: &str = "d-FL95Q19q7MQmFpd7hHD0Ty";

const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const COLAB_CCU_INFO_URL: &str = "https://colab.research.google.com/tun/m/ccu-info?authuser=0";
const COLAB_SUBSCRIPTION_URL: &str = "https://colaboratory.googleapis.com/v1beta/subscription";

const SCOPES: &str = concat!(
    "openid ",
    "https://www.googleapis.com/auth/userinfo.profile ",
    "https://www.googleapis.com/auth/userinfo.email ",
    "https://www.googleapis.com/auth/cloud-platform ",
    "https://www.googleapis.com/auth/colaboratory ",
    "https://www.googleapis.com/auth/drive.file"
);

const DEFAULT_SCOPES: &[&str] = &[
    "openid",
    "https://www.googleapis.com/auth/userinfo.profile",
    "https://www.googleapis.com/auth/userinfo.email",
    "https://www.googleapis.com/auth/cloud-platform",
    "https://www.googleapis.com/auth/colaboratory",
    "https://www.googleapis.com/auth/drive.file",
];

// ---------------------------------------------------------------------------
// 本机 colab-cli 凭据读写（Windows Credential Manager + legacy token.json）
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win_cred {
    use core::ffi::c_void;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: u64,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn decode_blob(bytes: &[u8]) -> Result<String, String> {
        if bytes.len() >= 2 && bytes.len() % 2 == 0 {
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            if let Ok(s) = String::from_utf16(&u16s) {
                if s.trim_start().starts_with('{') {
                    return Ok(s);
                }
            }
        }
        String::from_utf8(bytes.to_vec())
            .map_err(|e| format!("解析 Windows 凭据内容失败: {e}"))
    }

    pub fn read_target(target: &str) -> Result<Option<String>, String> {
        let wide = to_wide(target);
        let mut ptr: *mut CredentialW = core::ptr::null_mut();
        let ok = unsafe { CredReadW(wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(None);
            }
            return Err(format!("读取 Windows 凭据 ({target}) 失败: {err}"));
        }
        let result = unsafe {
            let cred = &*ptr;
            let slice = if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize)
            };
            decode_blob(slice)
        };
        unsafe { CredFree(ptr as *mut c_void) };
        result.map(Some)
    }

    pub fn write_target(target: &str, username: &str, secret: &str) -> Result<(), String> {
        let mut target_w = to_wide(target);
        let mut user_w = to_wide(username);
        let mut comment_w = to_wide("Stored by Switcher (compatible with python-keyring)");
        // python-keyring / win32ctypes stores CredentialBlob as UTF-16LE bytes.
        let mut blob: Vec<u8> = secret
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();

        let cred = CredentialW {
            flags: 0,
            cred_type: CRED_TYPE_GENERIC,
            target_name: target_w.as_mut_ptr(),
            comment: comment_w.as_mut_ptr(),
            last_written: 0,
            credential_blob_size: blob.len() as u32,
            credential_blob: blob.as_mut_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: core::ptr::null_mut(),
            target_alias: core::ptr::null_mut(),
            user_name: user_w.as_mut_ptr(),
        };

        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!("写入 Windows 凭据 ({target}) 失败: {err}"));
        }
        Ok(())
    }
}

fn legacy_token_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config").join("colab-cli").join("token.json"))
}

pub fn read_current() -> Result<Option<Value>, String> {
    #[cfg(windows)]
    {
        for target in ["google-colab-cli", "oauth_token@google-colab-cli"] {
            if let Some(raw) = win_cred::read_target(target)? {
                let parsed: Value = serde_json::from_str(&raw)
                    .map_err(|e| format!("解析 colab-cli 凭据 JSON 失败: {e}"))?;
                return Ok(Some(parsed));
            }
        }
    }

    if let Some(path) = legacy_token_path() {
        if path.exists() {
            let raw = std::fs::read_to_string(&path)
                .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
            let parsed: Value = serde_json::from_str(&raw)
                .map_err(|e| format!("解析 {} 失败: {e}", path.display()))?;
            return Ok(Some(parsed));
        }
    }

    Ok(None)
}

/// 生成供 `google-colab-cli` (`google.oauth2.credentials.Credentials.from_authorized_user_info`) 读取的标准 JSON。
fn to_colab_cli_json(cred: &Value) -> Result<String, String> {
    let token = access_token(cred).unwrap_or_default();
    let rt = refresh_token(cred)
        .ok_or_else(|| "Colab 凭据缺少 refresh_token，无法写入 colab-cli".to_string())?;
    let cid = non_empty_str(cred.get("client_id")).unwrap_or_else(|| CLIENT_ID.to_string());
    let csec = non_empty_str(cred.get("client_secret")).unwrap_or_else(|| CLIENT_SECRET.to_string());
    let scopes = cred
        .get("scopes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| DEFAULT_SCOPES.iter().map(|s| json!(s)).collect());

    let mut out = json!({
        "token": token,
        "refresh_token": rt,
        "token_uri": GOOGLE_TOKEN_URL,
        "client_id": cid,
        "client_secret": csec,
        "scopes": scopes,
    });
    if let Some(exp) = non_empty_str(cred.get("expiry")) {
        out["expiry"] = Value::String(exp);
    }
    serde_json::to_string(&out).map_err(|e| format!("序列化 colab-cli 凭据失败: {e}"))
}

pub fn write_current(cred: &Value) -> Result<(), String> {
    let payload = to_colab_cli_json(cred)?;

    #[cfg(windows)]
    {
        win_cred::write_target("google-colab-cli", "oauth_token", &payload)?;
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let path = legacy_token_path()
            .ok_or_else(|| "无法定位 ~/.config/colab-cli/token.json".to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建 {} 失败: {e}", parent.display()))?;
        }
        std::fs::write(&path, payload)
            .map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 凭据字段解析与刷新
// ---------------------------------------------------------------------------

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn access_token(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("token")).or_else(|| non_empty_str(cred.get("access_token")))
}

pub fn refresh_token(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("refresh_token"))
}

pub fn extract_email(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("email")).or_else(|| non_empty_str(cred.get("id_token_email")))
}

pub fn extract_avatar(cred: &Value) -> Option<String> {
    non_empty_str(cred.get("avatar_url")).or_else(|| non_empty_str(cred.get("picture")))
}

pub fn is_expired(cred: &Value) -> bool {
    if access_token(cred).is_none() {
        return true;
    }
    if let Some(exp_ms) = cred.get("expires_at").and_then(Value::as_i64) {
        return exp_ms <= now_ms() + 60_000;
    }
    if let Some(expiry) = non_empty_str(cred.get("expiry")) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&expiry) {
            return dt.timestamp_millis() <= now_ms() + 60_000;
        }
    }
    false
}

#[derive(Debug)]
pub enum ColabRefreshError {
    Rejected(String),
    Network(String),
}

pub async fn refresh(
    client: &reqwest::Client,
    cred: &mut Value,
) -> Result<(), ColabRefreshError> {
    let rt = refresh_token(cred)
        .ok_or_else(|| ColabRefreshError::Rejected("Colab 凭据缺少 refresh_token".to_string()))?;
    let cid = non_empty_str(cred.get("client_id")).unwrap_or_else(|| CLIENT_ID.to_string());
    let csec = non_empty_str(cred.get("client_secret")).unwrap_or_else(|| CLIENT_SECRET.to_string());

    let res = client
        .post(GOOGLE_TOKEN_URL)
        .form(&[
            ("client_id", cid.as_str()),
            ("client_secret", csec.as_str()),
            ("refresh_token", rt.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|e| ColabRefreshError::Network(format!("刷新 Colab 令牌请求失败: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            let err_code = v.get("error").and_then(Value::as_str).unwrap_or("");
            let err_desc = v
                .get("error_description")
                .and_then(Value::as_str)
                .unwrap_or(&text);
            if matches!(err_code, "invalid_grant" | "invalid_client" | "unauthorized_client") {
                return Err(ColabRefreshError::Rejected(format!(
                    "Colab 授权已失效 ({err_code}): {err_desc}"
                )));
            }
        }
        return Err(ColabRefreshError::Network(format!(
            "刷新 Colab 令牌失败 ({status}): {}",
            text.chars().take(200).collect::<String>()
        )));
    }

    let tokens: oauth::RefreshResponse = serde_json::from_str(&text)
        .map_err(|e| ColabRefreshError::Network(format!("解析 Colab 令牌响应失败: {e}")))?;

    apply_token_response(cred, &tokens, &cid, &csec);
    Ok(())
}

fn apply_token_response(
    cred: &mut Value,
    tokens: &oauth::RefreshResponse,
    cid: &str,
    csec: &str,
) {
    let expires_at = now_ms() + tokens.expires_in.max(0) * 1000;
    let expiry_iso = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(expires_at)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string());

    if let Some(obj) = cred.as_object_mut() {
        obj.insert("token".to_string(), Value::String(tokens.access_token.clone()));
        obj.insert("token_uri".to_string(), Value::String(GOOGLE_TOKEN_URL.to_string()));
        obj.insert("client_id".to_string(), Value::String(cid.to_string()));
        obj.insert("client_secret".to_string(), Value::String(csec.to_string()));
        obj.insert("expires_at".to_string(), json!(expires_at));
        if let Some(exp) = expiry_iso {
            obj.insert("expiry".to_string(), Value::String(exp));
        }
        if let Some(rt) = tokens.refresh_token.as_deref().filter(|s| !s.trim().is_empty()) {
            obj.insert("refresh_token".to_string(), Value::String(rt.to_string()));
        }
        if let Some(scope) = tokens.scope.as_deref().filter(|s| !s.trim().is_empty()) {
            let list: Vec<Value> = scope.split_whitespace().map(|s| json!(s)).collect();
            obj.insert("scopes".to_string(), Value::Array(list));
        } else if !obj.contains_key("scopes") {
            obj.insert(
                "scopes".to_string(),
                Value::Array(DEFAULT_SCOPES.iter().map(|s| json!(s)).collect()),
            );
        }
    }
}

/// 当从本机 keyring 导入但 JSON 里不含 email 时，通过 Google userinfo 补全邮箱和头像。
pub async fn hydrate_identity(client: &reqwest::Client, cred: &mut Value) -> Result<String, String> {
    if let Some(email) = extract_email(cred) {
        return Ok(email);
    }
    if is_expired(cred) {
        refresh(client, cred)
            .await
            .map_err(|e| match e {
                ColabRefreshError::Rejected(m) | ColabRefreshError::Network(m) => m,
            })?;
    }
    let tok = access_token(cred).ok_or_else(|| "Colab 凭据缺少 access_token".to_string())?;
    let info = oauth::fetch_google_userinfo(client, &tok)
        .await
        .ok_or_else(|| "无法从 Google userinfo 获取 Colab 账号邮箱".to_string())?;
    let email = info
        .email
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Google userinfo 未返回邮箱".to_string())?;
    if let Some(obj) = cred.as_object_mut() {
        obj.insert("email".to_string(), Value::String(email.clone()));
        if let Some(pic) = info.picture.filter(|s| !s.trim().is_empty()) {
            obj.insert("avatar_url".to_string(), Value::String(pic));
        }
    }
    Ok(email)
}

// ---------------------------------------------------------------------------
// OAuth 登录 & 批量 Refresh Token 导入
// ---------------------------------------------------------------------------

pub async fn prepare_oauth(client: &reqwest::Client) -> Result<oauth::PreparedOAuth, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("启动本地回调监听失败: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取本地监听端口失败: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth-callback");

    let (verifier, challenge, state) = oauth::pkce_pair()?;
    let auth_url = Url::parse_with_params(
        GOOGLE_AUTH_URL,
        &[
            ("client_id", CLIENT_ID),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
        ],
    )
    .map_err(|e| format!("构造 Colab 授权链接失败: {e}"))?;

    let client = client.clone();
    let wait = Box::pin(async move {
        let code = oauth::wait_oauth_callback(
            vec![listener],
            "/oauth-callback",
            &state,
            Duration::from_secs(120),
        )
        .await?;

        let params = [
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("code", code.as_str()),
            ("code_verifier", verifier.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("grant_type", "authorization_code"),
        ];
        let res = client
            .post(GOOGLE_TOKEN_URL)
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("换取 Colab 令牌请求失败: {e}"))?;
        let tokens = oauth::parse_google_token_response(res, "换取 Colab 令牌失败").await?;
        let userinfo = oauth::fetch_google_userinfo(&client, &tokens.access_token).await;
        let email = tokens
            .id_token
            .as_deref()
            .and_then(oauth::email_from_id_token)
            .or_else(|| userinfo.as_ref().and_then(|u| u.email.clone()))
            .ok_or_else(|| "无法获取 Colab 账号邮箱".to_string())?;

        let mut cred = json!({
            "email": email,
        });
        if let Some(pic) = userinfo.and_then(|u| u.picture).filter(|s| !s.trim().is_empty()) {
            cred["avatar_url"] = Value::String(pic);
        }
        apply_token_response(&mut cred, &tokens, CLIENT_ID, CLIENT_SECRET);
        Ok((email, cred))
    });

    Ok(oauth::PreparedOAuth {
        auth_url: auth_url.to_string(),
        wait,
    })
}

pub async fn import_refresh_token(
    client: &reqwest::Client,
    raw_token_or_json: &str,
) -> Result<(String, Value), String> {
    let trimmed = raw_token_or_json.trim();
    let mut cred = if trimmed.starts_with('{') {
        serde_json::from_str::<Value>(trimmed)
            .map_err(|e| format!("Colab JSON 格式无效: {e}"))?
    } else {
        json!({
            "refresh_token": trimmed,
            "client_id": CLIENT_ID,
            "client_secret": CLIENT_SECRET,
        })
    };

    refresh(client, &mut cred).await.map_err(|e| match e {
        ColabRefreshError::Rejected(m) | ColabRefreshError::Network(m) => m,
    })?;

    let email = hydrate_identity(client, &mut cred).await?;
    Ok((email, cred))
}

// ---------------------------------------------------------------------------
// 额度查询：Compute Units 余额 + 速率 + 活跃实例 + 订阅等级
// ---------------------------------------------------------------------------

pub struct Snapshot {
    pub plan: String,
    pub avatar: Option<String>,
    pub quotas: Vec<QuotaWindow>,
}

fn parse_subscription_tier(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "SUBSCRIPTION_TIER_PRO_PLUS" => Some("Pro+"),
        "SUBSCRIPTION_TIER_PRO" => Some("Pro"),
        "SUBSCRIPTION_TIER_FREE" => Some("Free"),
        _ => None,
    }
}

pub async fn fetch_usage(
    client: &reqwest::Client,
    cred: &Value,
) -> Result<Snapshot, ApiError> {
    let tok = access_token(cred)
        .ok_or_else(|| ApiError::Unauthorized("Colab 缺少 access_token".to_string()))?;

    let res = client
        .get(COLAB_CCU_INFO_URL)
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .bearer_auth(&tok)
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("请求 Colab 额度失败: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {text}")));
    }
    if !status.is_success() {
        return Err(ApiError::Other(format!(
            "Colab 额度接口错误 ({status}): {}",
            text.chars().take(200).collect::<String>()
        )));
    }

    // Colab tunnel responses may prefix JSON with `)]}'\n` anti-XSSI guard.
    let clean = text.trim_start().strip_prefix(")]}'").unwrap_or(&text).trim();
    let body: Value = serde_json::from_str(clean)
        .map_err(|e| ApiError::Other(format!("解析 Colab 额度响应失败: {e}")))?;

    let balance = body
        .get("currentBalance")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let rate = body
        .get("consumptionRateHourly")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let assignments = body
        .get("assignmentsCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    let mut plan = String::new();
    if let Ok(sub_res) = client
        .get(COLAB_SUBSCRIPTION_URL)
        .bearer_auth(&tok)
        .send()
        .await
    {
        if sub_res.status().is_success() {
            if let Ok(sub_json) = sub_res.json::<Value>().await {
                if let Some(tier) = sub_json.get("tier").and_then(Value::as_str) {
                    if let Some(mapped) = parse_subscription_tier(tier) {
                        plan = mapped.to_string();
                    }
                }
            }
        }
    }
    if plan.is_empty() {
        plan = if balance >= 300.0 {
            "Pro+".to_string()
        } else if balance > 0.0 {
            "Pro".to_string()
        } else {
            "Free".to_string()
        };
    }

    let pct = if balance <= 0.0 {
        0
    } else if plan == "Pro+" {
        ((balance / 500.0) * 100.0).clamp(1.0, 100.0).round() as i64
    } else {
        ((balance / 100.0) * 100.0).clamp(1.0, 100.0).round() as i64
    };

    let summary = format!("{balance:.2} CU · {rate:.2}/hr · {assignments} 实例");
    let quotas = vec![QuotaWindow {
        id: "cu_balance".to_string(),
        label: "计算单元".to_string(),
        remaining: Some(pct),
        reset_at: None,
        value_text: Some(summary),
    }];

    Ok(Snapshot {
        plan,
        avatar: extract_avatar(cred),
        quotas,
    })
}

// ---------------------------------------------------------------------------
// 算力实例查询、抢卡（assign）与释放（unassign）
// ---------------------------------------------------------------------------

const COLAB_TUN_BASE: &str = "https://colab.research.google.com/tun/m";

fn strip_xssi(text: &str) -> &str {
    text.trim_start().strip_prefix(")]}'").unwrap_or(text).trim()
}

fn generate_nbh() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| format!("生成随机 UUID 失败: {e}"))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let uuid_underscore = format!(
        "{}_{}_{}_{}_{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    );
    Ok(format!("{uuid_underscore}........"))
}

fn normalize_shape(raw: Option<&Value>) -> String {
    match raw {
        Some(Value::Number(n)) if n.as_i64() == Some(1) => "high_ram".to_string(),
        Some(Value::String(s)) if s.to_ascii_uppercase().contains("HIGH") => "high_ram".to_string(),
        _ => "standard".to_string(),
    }
}

fn normalize_variant(raw: Option<&Value>, accelerator: &str) -> String {
    match raw {
        Some(Value::Number(n)) if n.as_i64() == Some(2) => "TPU".to_string(),
        Some(Value::Number(n)) if n.as_i64() == Some(1) => "GPU".to_string(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_ascii_uppercase(),
        _ if matches!(accelerator, "V5E1" | "V6E1") => "TPU".to_string(),
        _ => "GPU".to_string(),
    }
}

fn parse_runtime_item(account_id: &str, email: &str, item: &Value) -> Option<ColabRuntime> {
    let endpoint = item
        .get("endpoint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let accelerator = item
        .get("accelerator")
        .and_then(Value::as_str)
        .unwrap_or("GPU")
        .trim()
        .to_string();
    let variant = normalize_variant(item.get("variant"), &accelerator);
    let shape = normalize_shape(item.get("machineShape").or_else(|| item.get("shape")));
    let url = item
        .pointer("/runtimeProxyInfo/url")
        .and_then(Value::as_str)
        .map(str::to_string);
    let _proxy_tok = item
        .pointer("/runtimeProxyInfo/token")
        .and_then(Value::as_str);

    Some(ColabRuntime {
        account_id: account_id.to_string(),
        email: email.to_string(),
        endpoint,
        accelerator,
        variant,
        shape,
        url,
    })
}

pub async fn list_assignments(
    client: &reqwest::Client,
    cred: &Value,
    account_id: &str,
    email: &str,
) -> Result<Vec<ColabRuntime>, ApiError> {
    let tok = access_token(cred)
        .ok_or_else(|| ApiError::Unauthorized("Colab 缺少 access_token".to_string()))?;

    let res = client
        .get(format!("{COLAB_TUN_BASE}/assignments?authuser=0"))
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .bearer_auth(&tok)
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("查询 Colab 实例列表失败: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {text}")));
    }
    if !status.is_success() {
        return Err(ApiError::Other(format!(
            "查询 Colab 实例失败 ({status}): {}",
            text.chars().take(200).collect::<String>()
        )));
    }

    let body: Value = serde_json::from_str(strip_xssi(&text))
        .map_err(|e| ApiError::Other(format!("解析 Colab 实例列表失败: {e}")))?;
    let list = body
        .get("assignments")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| parse_runtime_item(account_id, email, item))
                .collect()
        })
        .unwrap_or_default();
    Ok(list)
}

pub async fn assign_runtime(
    client: &reqwest::Client,
    cred: &Value,
    account_id: &str,
    email: &str,
    accelerator: &str,
    high_ram: bool,
) -> Result<ColabAssignResult, ApiError> {
    let tok = access_token(cred)
        .ok_or_else(|| ApiError::Unauthorized("Colab 缺少 access_token".to_string()))?;
    let acc_upper = accelerator.trim().to_ascii_uppercase();
    let variant = if matches!(acc_upper.as_str(), "V5E1" | "V6E1") {
        "TPU"
    } else {
        "GPU"
    };
    let nbh = generate_nbh().map_err(ApiError::Other)?;

    let mut url = Url::parse(&format!("{COLAB_TUN_BASE}/assign"))
        .map_err(|e| ApiError::Other(format!("构造 assign URL 失败: {e}")))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("nbh", &nbh);
        qp.append_pair("variant", variant);
        qp.append_pair("accelerator", &acc_upper);
        if high_ram && !matches!(acc_upper.as_str(), "L4" | "V5E1" | "V6E1") {
            qp.append_pair("shape", "hm");
        }
        qp.append_pair("authuser", "0");
    }

    let get_res = client
        .get(url.as_str())
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .bearer_auth(&tok)
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("请求 assign 失败: {e}")))?;

    let get_status = get_res.status();
    let get_text = get_res.text().await.unwrap_or_default();
    if get_status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {get_text}")));
    }
    if !get_status.is_success() {
        return Ok(ColabAssignResult {
            status: "error".to_string(),
            message: format!("GET assign 失败 ({get_status})"),
            runtime: None,
        });
    }

    let get_json: Value = serde_json::from_str(strip_xssi(&get_text))
        .map_err(|e| ApiError::Other(format!("解析 assign 响应失败: {e}")))?;

    if let Some(rt) = parse_runtime_item(account_id, email, &get_json) {
        return Ok(ColabAssignResult {
            status: "assigned".to_string(),
            message: format!("已复用已有实例 {}", rt.accelerator),
            runtime: Some(rt),
        });
    }

    let xsrf = get_json
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::Other("assign 响应缺少 XSRF token".to_string()))?;

    let post_res = client
        .post(url.as_str())
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .header("X-Goog-Colab-Token", xsrf)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .bearer_auth(&tok)
        .body("{}")
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                ApiError::Other("提交 assign 超时（120s），Colab 后端分配较慢".to_string())
            } else {
                ApiError::Other(format!("提交 assign 失败: {e}"))
            }
        })?;

    let post_status = post_res.status();
    let post_text = post_res.text().await.unwrap_or_default();
    if post_status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {post_text}")));
    }
    if post_status == StatusCode::PRECONDITION_FAILED {
        return Ok(ColabAssignResult {
            status: "limit".to_string(),
            message: "412 该账号活跃实例数已达上限".to_string(),
            runtime: None,
        });
    }
    if matches!(
        post_status,
        StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::BAD_GATEWAY
            | StatusCode::GATEWAY_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
    ) {
        return Ok(ColabAssignResult {
            status: "busy".to_string(),
            message: format!("{} 暂无可用 {acc_upper} 资源", post_status.as_u16()),
            runtime: None,
        });
    }
    if !post_status.is_success() {
        return Ok(ColabAssignResult {
            status: "error".to_string(),
            message: format!(
                "分配失败 ({post_status}): {}",
                post_text.chars().take(120).collect::<String>()
            ),
            runtime: None,
        });
    }

    let post_json: Value = serde_json::from_str(strip_xssi(&post_text))
        .map_err(|e| ApiError::Other(format!("解析分配结果失败: {e}")))?;

    if let Some(rt) = parse_runtime_item(account_id, email, &post_json) {
        return Ok(ColabAssignResult {
            status: "assigned".to_string(),
            message: format!("分配成功: {}", rt.accelerator),
            runtime: Some(rt),
        });
    }

    let outcome = post_json
        .get("outcome")
        .and_then(Value::as_i64)
        .map(|o| format!("outcome={o}"))
        .unwrap_or_else(|| "未返回实例".to_string());
    Ok(ColabAssignResult {
        status: "busy".to_string(),
        message: format!("未抢到 {acc_upper} ({outcome})"),
        runtime: None,
    })
}

pub async fn unassign_runtime(
    client: &reqwest::Client,
    cred: &Value,
    endpoint: &str,
) -> Result<(), ApiError> {
    let tok = access_token(cred)
        .ok_or_else(|| ApiError::Unauthorized("Colab 缺少 access_token".to_string()))?;
    let url = format!("{COLAB_TUN_BASE}/unassign/{endpoint}?authuser=0");

    let get_res = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .bearer_auth(&tok)
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("请求 unassign 失败: {e}")))?;

    let get_status = get_res.status();
    let get_text = get_res.text().await.unwrap_or_default();
    if get_status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {get_text}")));
    }
    if !get_status.is_success() {
        return Err(ApiError::Other(format!("GET unassign 失败 ({get_status})")));
    }

    let get_json: Value = serde_json::from_str(strip_xssi(&get_text))
        .map_err(|e| ApiError::Other(format!("解析 unassign 响应失败: {e}")))?;
    let xsrf = get_json
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::Other("unassign 响应缺少 XSRF token".to_string()))?;

    let post_res = client
        .post(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .header("X-Goog-Colab-Token", xsrf)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .bearer_auth(&tok)
        .body("{}")
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("提交 unassign 失败: {e}")))?;

    let post_status = post_res.status();
    let post_text = post_res.text().await.unwrap_or_default();
    if post_status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {post_text}")));
    }
    if !post_status.is_success() {
        return Err(ApiError::Other(format!(
            "释放实例失败 ({post_status}): {}",
            post_text.chars().take(120).collect::<String>()
        )));
    }
    Ok(())
}

pub async fn keepalive_runtime(
    client: &reqwest::Client,
    cred: &Value,
    account_id: &str,
    email: &str,
    endpoint: &str,
) -> Result<ColabKeepaliveResult, ApiError> {
    let tok = access_token(cred)
        .ok_or_else(|| ApiError::Unauthorized("Colab 缺少 access_token".to_string()))?;

    // 1. 拉取最新 assignments，同时确认实例存活并获取最新 runtimeProxyInfo (1h TTL)
    let res = client
        .get(format!("{COLAB_TUN_BASE}/assignments?authuser=0"))
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .bearer_auth(&tok)
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("保活检查实例失败: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::Unauthorized(format!("401 {text}")));
    }
    if !status.is_success() {
        return Err(ApiError::Other(format!("保活检查失败 ({status})")));
    }

    let body: Value = serde_json::from_str(strip_xssi(&text))
        .map_err(|e| ApiError::Other(format!("解析实例列表失败: {e}")))?;
    let matched = body
        .get("assignments")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter().find(|item| {
                item.get("endpoint")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    == Some(endpoint)
            })
        })
        .cloned();

    let Some(item) = matched else {
        return Ok(ColabKeepaliveResult {
            alive: false,
            message: format!("实例 {endpoint} 已断开或被回收"),
            balance: None,
            rate: None,
            runtime: None,
        });
    };

    let runtime = parse_runtime_item(account_id, email, &item);
    let proxy_url = item
        .pointer("/runtimeProxyInfo/url")
        .and_then(Value::as_str)
        .map(|s| s.trim_end_matches('/'));
    let proxy_tok = item
        .pointer("/runtimeProxyInfo/token")
        .and_then(Value::as_str);

    // 2. 通过实例代理刷新 Jupyter sessions 状态，保持代理通道与内核会话活跃
    let mut session_note = String::new();
    if let (Some(purl), Some(ptok)) = (proxy_url, proxy_tok) {
        if let Ok(s_res) = client
            .get(format!("{purl}/api/sessions"))
            .header(reqwest::header::ACCEPT, "application/json")
            .header("X-Colab-Client-Agent", "colab-cli")
            .header("X-Colab-Runtime-Proxy-Token", ptok)
            .send()
            .await
        {
            if s_res.status().is_success() {
                if let Ok(s_val) = s_res.json::<Value>().await {
                    let count = s_val.as_array().map(|a| a.len()).unwrap_or(0);
                    session_note = format!("，内核会话 {count} 个");
                }
            } else {
                session_note = format!("，代理状态 {}", s_res.status().as_u16());
            }
        }
    }

    // 3. 查询当前 Compute Units 余额与速率，用于低余额保护
    let mut balance = None;
    let mut rate = None;
    if let Ok(ccu_res) = client
        .get(COLAB_CCU_INFO_URL)
        .header(reqwest::header::ACCEPT, "application/json")
        .header("X-Colab-Client-Agent", "colab-cli")
        .bearer_auth(&tok)
        .send()
        .await
    {
        if ccu_res.status().is_success() {
            if let Ok(ccu_txt) = ccu_res.text().await {
                if let Ok(ccu_json) = serde_json::from_str::<Value>(strip_xssi(&ccu_txt)) {
                    balance = ccu_json.get("currentBalance").and_then(Value::as_f64);
                    rate = ccu_json.get("consumptionRateHourly").and_then(Value::as_f64);
                }
            }
        }
    }

    let cu_note = match (balance, rate) {
        (Some(b), Some(r)) => format!("，余额 {b:.2} CU ({r:.2}/hr)"),
        (Some(b), None) => format!("，余额 {b:.2} CU"),
        _ => String::new(),
    };

    Ok(ColabKeepaliveResult {
        alive: true,
        message: format!("心跳成功{session_note}{cu_note}"),
        balance,
        rate,
        runtime,
    })
}
