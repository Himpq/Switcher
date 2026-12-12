//! Codex 凭据读写、令牌刷新与配额拉取。
//!
//! 凭据位置：`$CODEX_HOME/auth.json`（默认 `~/.codex/auth.json`）
//! 配额接口：`GET https://chatgpt.com/backend-api/wham/usage`
//! 令牌刷新：`POST https://auth.openai.com/oauth/token`

use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;

use crate::model::{self, QuotaWindow};
use crate::quota::ApiError;
use crate::util;

pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

fn codex_home() -> Result<PathBuf, String> {
    if let Some(custom) = std::env::var_os("CODEX_HOME") {
        let path = PathBuf::from(custom);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }
    Ok(dirs::home_dir()
        .ok_or_else(|| "无法获取用户主目录".to_string())?
        .join(".codex"))
}

pub fn auth_path() -> Result<PathBuf, String> {
    Ok(codex_home()?.join("auth.json"))
}

pub fn read_current() -> Result<Option<Value>, String> {
    let path = auth_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析 {} 失败: {e}", path.display()))?;
    Ok(Some(value))
}

pub fn write_current(value: &Value) -> Result<(), String> {
    util::write_json_atomic(&auth_path()?, value)
}

pub fn token_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get("tokens")?
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn extract_email(value: &Value) -> Option<String> {
    for key in ["id_token", "access_token"] {
        if let Some(jwt) = token_field(value, key) {
            if let Some(payload) = util::decode_jwt_payload(jwt) {
                if let Some(email) = payload
                    .get("email")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        payload
                            .get("https://api.openai.com/profile")
                            .and_then(|p| p.get("email"))
                            .and_then(Value::as_str)
                    })
                {
                    let email = email.trim();
                    if !email.is_empty() {
                        return Some(email.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn extract_account_id(value: &Value) -> Option<String> {
    if let Some(id) = token_field(value, "account_id") {
        return Some(id.to_string());
    }
    for key in ["id_token", "access_token"] {
        if let Some(jwt) = token_field(value, key) {
            if let Some(payload) = util::decode_jwt_payload(jwt) {
                if let Some(id) = payload
                    .get("https://api.openai.com/auth")
                    .and_then(|a| a.get("chatgpt_account_id"))
                    .and_then(Value::as_str)
                {
                    let id = id.trim();
                    if !id.is_empty() {
                        return Some(id.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn format_plan(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "plus" => "Plus".to_string(),
        "pro" => "Pro".to_string(),
        "team" => "Team".to_string(),
        "enterprise" => "Enterprise".to_string(),
        "edu" => "Edu".to_string(),
        "free" => "Free".to_string(),
        "" => String::new(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

pub fn extract_plan(value: &Value) -> Option<String> {
    for key in ["id_token", "access_token"] {
        if let Some(jwt) = token_field(value, key) {
            if let Some(payload) = util::decode_jwt_payload(jwt) {
                if let Some(raw) = payload
                    .get("https://api.openai.com/auth")
                    .and_then(|a| a.get("chatgpt_plan_type"))
                    .and_then(Value::as_str)
                {
                    let plan = format_plan(raw);
                    if !plan.is_empty() {
                        return Some(plan);
                    }
                }
            }
        }
    }
    None
}

pub fn is_expired(credential: &Value) -> bool {
    let Some(jwt) = token_field(credential, "access_token") else {
        return true;
    };
    let Some(payload) = util::decode_jwt_payload(jwt) else {
        return false;
    };
    let Some(exp) = payload.get("exp").and_then(Value::as_i64) else {
        return false;
    };
    let remaining_ms = exp * 1000 - chrono::Utc::now().timestamp_millis();
    remaining_ms < 60_000
}

#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
}

#[derive(Debug)]
pub enum CodexRefreshError {
    Rejected(String),
    Network(String),
}

pub async fn refresh(
    client: &reqwest::Client,
    refresh_token: &str,
) -> Result<TokenResponse, CodexRefreshError> {
    let params = [
        ("client_id", CLIENT_ID),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("scope", "openid profile email"),
    ];

    let res = client
        .post(TOKEN_URL)
        .form(&params)
        .send()
        .await
        .map_err(|e| CodexRefreshError::Network(format!("刷新 Codex 令牌失败: {e}")))?;

    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let reason = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error_description")
                    .and_then(Value::as_str)
                    .or_else(|| v.get("error").and_then(|e| e.get("message")).and_then(Value::as_str))
                    .or_else(|| v.get("error").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| body.trim().chars().take(240).collect());
        let msg = format!("Codex 令牌刷新被拒绝（{status}）: {reason}");
        return if status == StatusCode::UNAUTHORIZED || status == StatusCode::BAD_REQUEST {
            Err(CodexRefreshError::Rejected(msg))
        } else {
            Err(CodexRefreshError::Network(msg))
        };
    }

    serde_json::from_str::<TokenResponse>(&body)
        .map_err(|e| CodexRefreshError::Network(format!("解析 Codex 令牌响应失败: {e}")))
}

pub fn apply_refresh(credential: &mut Value, refreshed: &TokenResponse) -> Result<(), String> {
    let tokens = credential
        .get_mut("tokens")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "Codex 凭据缺少 tokens 对象".to_string())?;

    tokens.insert(
        "access_token".to_string(),
        Value::String(refreshed.access_token.clone()),
    );
    if let Some(rt) = refreshed.refresh_token.as_deref() {
        if !rt.trim().is_empty() {
            tokens.insert("refresh_token".to_string(), Value::String(rt.to_string()));
        }
    }
    if let Some(id_token) = refreshed.id_token.as_deref() {
        if !id_token.trim().is_empty() {
            tokens.insert("id_token".to_string(), Value::String(id_token.to_string()));
        }
    }

    if let Some(obj) = credential.as_object_mut() {
        obj.insert(
            "last_refresh".to_string(),
            Value::String(
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            ),
        );
    }

    Ok(())
}

pub fn build_credential(resp: &TokenResponse) -> Value {
    let mut cred = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": Value::Null,
        "tokens": {
            "id_token": resp.id_token.clone().unwrap_or_default(),
            "access_token": resp.access_token.clone(),
            "refresh_token": resp.refresh_token.clone().unwrap_or_default(),
            "account_id": Value::Null,
        },
        "last_refresh": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    });

    if let Some(account_id) = extract_account_id(&cred) {
        if let Some(tokens) = cred.get_mut("tokens").and_then(Value::as_object_mut) {
            tokens.insert("account_id".to_string(), Value::String(account_id));
        }
    } else if let Some(tokens) = cred.get_mut("tokens").and_then(Value::as_object_mut) {
        tokens.remove("account_id");
    }

    cred
}

pub struct CodexSnapshot {
    pub plan: String,
    pub quotas: Vec<QuotaWindow>,
    pub no_plan: bool,
}

fn parse_reset_ms(win: &Value, now: i64) -> Option<i64> {
    if let Some(ts) = win.get("reset_at") {
        if let Some(sec) = ts.as_i64() {
            return Some(if sec > 10_000_000_000 { sec } else { sec * 1000 });
        }
        if let Some(sec) = ts.as_f64() {
            let ms = if sec > 10_000_000_000.0 { sec } else { sec * 1000.0 };
            return Some(ms.round() as i64);
        }
        if let Some(text) = ts.as_str() {
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text.trim()) {
                return Some(dt.timestamp_millis());
            }
        }
    }
    if let Some(after) = win.get("reset_after_seconds").and_then(Value::as_i64) {
        return Some(now + after.max(0) * 1000);
    }
    None
}

fn parse_window(id: &str, label: &str, win: Option<&Value>, now: i64) -> QuotaWindow {
    let Some(win) = win.filter(|v| !v.is_null()) else {
        return QuotaWindow {
            id: id.to_string(),
            label: label.to_string(),
            remaining: None,
            reset_at: None,
            value_text: None,
        };
    };

    let remaining = win
        .get("used_percent")
        .and_then(Value::as_f64)
        .map(|used| (100.0 - used).clamp(0.0, 100.0).round() as i64);
    let reset_at = parse_reset_ms(win, now);

    QuotaWindow {
        id: id.to_string(),
        label: label.to_string(),
        remaining,
        reset_at,
        value_text: None,
    }
}

pub async fn fetch_usage(
    client: &reqwest::Client,
    token: &str,
    account_id: Option<&str>,
    fallback_plan: Option<String>,
) -> Result<CodexSnapshot, ApiError> {
    let mut req = client
        .get(USAGE_URL)
        .bearer_auth(token)
        .header(reqwest::header::USER_AGENT, "codex_cli_rs/0.1.0")
        .header(reqwest::header::ACCEPT, "application/json");

    if let Some(id) = account_id.filter(|s| !s.trim().is_empty()) {
        req = req.header("ChatGPT-Account-Id", id);
    }

    let res = req
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("Codex 配额请求失败: {e}")))?;

    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let msg = format!("{} {}", status, body.chars().take(240).collect::<String>());
        return match status {
            StatusCode::UNAUTHORIZED => Err(ApiError::Unauthorized(msg)),
            StatusCode::PAYMENT_REQUIRED | StatusCode::FORBIDDEN => Ok(CodexSnapshot {
                plan: fallback_plan.unwrap_or_else(|| "Free".to_string()),
                quotas: Vec::new(),
                no_plan: true,
            }),
            _ => Err(ApiError::Other(msg)),
        };
    }

    let value: Value = serde_json::from_str(&body)
        .map_err(|e| ApiError::Other(format!("Codex 配额响应解析失败: {e}")))?;

    let plan = value
        .get("plan_type")
        .and_then(Value::as_str)
        .map(format_plan)
        .filter(|s| !s.is_empty())
        .or(fallback_plan)
        .unwrap_or_else(|| "ChatGPT".to_string());

    let rate = value.get("rate_limit");
    let primary = parse_window(
        "q5h",
        "5 小时额度",
        rate.and_then(|r| r.get("primary_window")),
        model::now_ms(),
    );
    let secondary = parse_window(
        "qwk",
        "周额度",
        rate.and_then(|r| r.get("secondary_window")),
        model::now_ms(),
    );
    let has_any = primary.remaining.is_some() || secondary.remaining.is_some();
    let is_free = plan.eq_ignore_ascii_case("free") && !has_any;

    Ok(CodexSnapshot {
        plan,
        quotas: if is_free { Vec::new() } else { vec![primary, secondary] },
        no_plan: is_free,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn make_jwt(payload: Value) -> String {
        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"{\"alg\":\"none\"}");
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).unwrap());
        format!("{header}.{body}.sig")
    }

    #[test]
    fn extract_claims_and_windows() {
        let id_token = make_jwt(json!({
            "email": "dev@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct_123",
                "chatgpt_plan_type": "plus"
            }
        }));
        let access_token = make_jwt(json!({
            "exp": chrono::Utc::now().timestamp() + 3600
        }));

        let cred = build_credential(&TokenResponse {
            access_token,
            refresh_token: Some("rt_abc".to_string()),
            id_token: Some(id_token),
        });

        assert_eq!(extract_email(&cred).as_deref(), Some("dev@example.com"));
        assert_eq!(extract_account_id(&cred).as_deref(), Some("acct_123"));
        assert_eq!(extract_plan(&cred).as_deref(), Some("Plus"));
        assert!(!is_expired(&cred));

        let win = json!({
            "used_percent": 32.4,
            "reset_at": 1765550000
        });
        let q = parse_window("q5h", "5 小时额度", Some(&win), 0);
        assert_eq!(q.remaining, Some(68));
        assert_eq!(q.reset_at, Some(1765550000 * 1000));
    }
}
