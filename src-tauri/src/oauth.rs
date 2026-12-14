//! OAuth 授权登录与令牌刷新（Antigravity / Codex）。

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::{codex, util};

const GOOGLE_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
const GOOGLE_CLIENT_SECRET: &str = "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";
const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const GOOGLE_SCOPES: &str = concat!(
    "https://www.googleapis.com/auth/cloud-platform ",
    "https://www.googleapis.com/auth/userinfo.email ",
    "https://www.googleapis.com/auth/userinfo.profile ",
    "https://www.googleapis.com/auth/cclog ",
    "https://www.googleapis.com/auth/experimentsandconfigs ",
    "https://www.googleapis.com/auth/aicode",
);

const OPENAI_AUTH_URL: &str = "https://auth.openai.com/oauth/authorize";
const OPENAI_CALLBACK_V4: &str = "127.0.0.1:1455";
const OPENAI_CALLBACK_V6: &str = "[::1]:1455";
const OPENAI_REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const OPENAI_SCOPES: &str = "openid profile email offline_access";

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct RefreshResponse {
    pub access_token: String,
    #[serde(default)]
    pub expires_in: i64,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Debug)]
pub enum GoogleRefreshError {
    Rejected(String),
    Network(String),
}

pub async fn refresh(
    client: &reqwest::Client,
    refresh_token: &str,
) -> Result<RefreshResponse, GoogleRefreshError> {
    let params = [
        ("client_id", GOOGLE_CLIENT_ID),
        ("client_secret", GOOGLE_CLIENT_SECRET),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];

    let res = client
        .post(GOOGLE_TOKEN_URL)
        .form(&params)
        .send()
        .await
        .map_err(|e| GoogleRefreshError::Network(format!("刷新令牌请求失败: {e}")))?;

    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let reason = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error_description")
                    .and_then(Value::as_str)
                    .or_else(|| v.get("error").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| body.trim().chars().take(240).collect());
        let msg = format!("刷新令牌被拒绝（{status}）: {reason}");
        return if status == reqwest::StatusCode::BAD_REQUEST
            || status == reqwest::StatusCode::UNAUTHORIZED
        {
            Err(GoogleRefreshError::Rejected(msg))
        } else {
            Err(GoogleRefreshError::Network(msg))
        };
    }

    serde_json::from_str::<RefreshResponse>(&body)
        .map_err(|e| GoogleRefreshError::Network(format!("令牌响应解析失败: {e}")))
}

pub(crate) async fn parse_google_token_response(
    res: reqwest::Response,
    err_prefix: &str,
) -> Result<RefreshResponse, String> {
    let status = res.status();
    let body = res.text().await.unwrap_or_default();

    if !status.is_success() {
        let reason = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error_description")
                    .and_then(Value::as_str)
                    .or_else(|| v.get("error").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| body.trim().chars().take(240).collect());
        return Err(format!("{err_prefix}（{status}）: {reason}"));
    }

    serde_json::from_str::<RefreshResponse>(&body)
        .map_err(|e| format!("令牌响应解析失败: {e}"))
}

/// 把刷新结果写回原凭据 JSON：只动 token 里的字段，其余原样保留。
pub fn apply_refresh(credential: &mut Value, refreshed: &RefreshResponse) -> Result<(), String> {
    if let Some(id_token) = refreshed.id_token.as_deref() {
        if !id_token.trim().is_empty() {
            if let Some(obj) = credential.as_object_mut() {
                obj.insert("id_token".to_string(), Value::String(id_token.to_string()));
                if let Some(email) = email_from_id_token(id_token) {
                    obj.insert("id_token_email".to_string(), Value::String(email));
                }
            }
        }
    }

    let token = credential
        .get_mut("token")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "凭据缺少 token 对象".to_string())?;

    token.insert(
        "access_token".to_string(),
        Value::String(refreshed.access_token.clone()),
    );
    token.insert(
        "token_type".to_string(),
        Value::String("Bearer".to_string()),
    );
    if refreshed.expires_in > 0 {
        let expiry = chrono::Local::now() + chrono::Duration::seconds(refreshed.expires_in);
        token.insert(
            "expiry".to_string(),
            Value::String(expiry.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)),
        );
        token.insert(
            "expires_in".to_string(),
            Value::Number(refreshed.expires_in.into()),
        );
    }
    if let Some(refresh_token) = refreshed.refresh_token.as_deref() {
        if !refresh_token.trim().is_empty() {
            token.insert(
                "refresh_token".to_string(),
                Value::String(refresh_token.to_string()),
            );
        }
    }
    if let Some(scope) = refreshed.scope.as_deref() {
        if !scope.trim().is_empty() {
            token.insert("scope".to_string(), Value::String(scope.to_string()));
        }
    }

    Ok(())
}

/// 从 JWT 的 payload 段解析 `email`（旧版凭据只有 id_token 时用）。
pub fn email_from_id_token(id_token: &str) -> Option<String> {
    util::decode_jwt_payload(id_token)?
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 从 JWT 的 payload 段解析头像 URL（`picture`）。
pub fn picture_from_id_token(id_token: &str) -> Option<String> {
    util::decode_jwt_payload(id_token)?
        .get("picture")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 凭据里的 expiry 是否已过期（留 60 秒余量）。
pub fn is_expired(credential: &Value) -> bool {
    let Some(raw) = crate::cred::token_field(credential, "expiry") else {
        return false;
    };
    let Ok(expiry) = chrono::DateTime::parse_from_rfc3339(raw.trim()) else {
        return false;
    };
    let remaining = expiry.timestamp_millis() - chrono::Utc::now().timestamp_millis();
    remaining < 60_000
}

// ---------------------------------------------------------------------------
// 浏览器 PKCE OAuth 登录
// ---------------------------------------------------------------------------

fn random_b64(len: usize) -> Result<String, String> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| format!("生成随机数失败: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

pub(crate) fn pkce_pair() -> Result<(String, String, String), String> {
    let verifier = random_b64(32)?;
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    let state = random_b64(16)?;
    Ok((verifier, challenge, state))
}

pub struct PreparedOAuth {
    pub auth_url: String,
    pub wait: std::pin::Pin<Box<dyn std::future::Future<Output = Result<(String, Value), String>> + Send>>,
}

pub fn open_browser_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
        Ok(())
    }
}

/// 通过系统“打开方式”弹窗让用户选择浏览器打开验证链接（Windows 使用 SHOpenWithDialog）。
pub fn open_url_with_picker(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("仅支持 http/https 验证链接".to_string());
    }

    #[cfg(windows)]
    {
        let owned = url.to_string();
        std::thread::spawn(move || {
            const COINIT_APARTMENTTHREADED: u32 = 0x2;
            const OAIF_EXEC: u32 = 0x0000_0004;
            const OAIF_HIDE_REGISTRATION: u32 = 0x0000_0020;
            const OAIF_FILE_IS_URI: u32 = 0x0000_0080;
            const HR_ERROR_CANCELLED: i32 = -2147023673; // 0x800704C7

            #[repr(C)]
            struct OpenAsInfo {
                pcsz_file: *const u16,
                pcsz_class: *const u16,
                oaif_in_flags: u32,
            }

            #[link(name = "ole32")]
            extern "system" {
                fn CoInitializeEx(reserved: *const std::ffi::c_void, co_init: u32) -> i32;
                fn CoUninitialize();
            }

            #[link(name = "shell32")]
            extern "system" {
                fn SHOpenWithDialog(hwnd_parent: isize, info: *const OpenAsInfo) -> i32;
            }

            let wide: Vec<u16> = owned.encode_utf16().chain(std::iter::once(0)).collect();
            let info = OpenAsInfo {
                pcsz_file: wide.as_ptr(),
                pcsz_class: std::ptr::null(),
                oaif_in_flags: OAIF_FILE_IS_URI | OAIF_HIDE_REGISTRATION | OAIF_EXEC,
            };

            let hr = unsafe {
                let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED);
                let res = SHOpenWithDialog(0, &info);
                if com >= 0 {
                    CoUninitialize();
                }
                res
            };

            if hr < 0 && hr != HR_ERROR_CANCELLED {
                let _ = open_browser_url(&owned);
            }
        });
        Ok(())
    }

    #[cfg(not(windows))]
    {
        open_browser_url(url)
    }
}

fn callback_html(ok: bool, message: &str) -> String {
    let title = if ok { "授权成功" } else { "授权失败" };
    let border = if ok { "#000000" } else { "#e5484d" };
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
<title>Switcher · {title}</title>\
<style>body{{margin:0;height:100vh;display:grid;place-items:center;background:#fff;color:#000;\
font-family:'Segoe UI',system-ui,sans-serif;}}\
.box{{max-width:380px;padding:24px;border:1px solid {border};box-shadow:4px 4px 0 {border};}}\
h1{{margin:0 0 8px;font-size:15px;letter-spacing:.04em;}}\
p{{margin:0;font-size:13px;color:rgba(0,0,0,.68);line-height:1.6;}}</style></head>\
<body><div class=\"box\"><h1>SWITCHER · {title}</h1><p>{message}</p></div></body></html>"
    )
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    body: &str,
) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

pub(crate) async fn wait_oauth_callback(
    listeners: Vec<TcpListener>,
    expected_path: &str,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + timeout;

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("浏览器授权超时，请重试".to_string());
        }

        let accept = tokio::time::timeout(
            remaining,
            std::future::poll_fn(|cx| {
                for listener in &listeners {
                    if let std::task::Poll::Ready(res) = listener.poll_accept(cx) {
                        return std::task::Poll::Ready(res);
                    }
                }
                std::task::Poll::Pending
            }),
        )
        .await
        .map_err(|_| "浏览器授权超时，请重试".to_string())?
        .map_err(|e| format!("接收回调连接失败: {e}"))?;

        let (mut stream, _) = accept;
        let mut buf = [0u8; 8192];
        let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => continue,
        };

        let raw = String::from_utf8_lossy(&buf[..n]);
        let Some(first_line) = raw.lines().next() else {
            continue;
        };
        let Some(target) = first_line.split_whitespace().nth(1) else {
            continue;
        };
        let Ok(parsed) = Url::parse(&format!("http://127.0.0.1{target}")) else {
            continue;
        };

        if parsed.path() != expected_path {
            write_http_response(&mut stream, "404 Not Found", "").await;
            continue;
        }

        let mut code: Option<String> = None;
        let mut state: Option<String> = None;
        let mut err: Option<String> = None;
        let mut err_desc: Option<String> = None;

        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => err = Some(v.into_owned()),
                "error_description" => err_desc = Some(v.into_owned()),
                _ => {}
            }
        }

        if let Some(err) = err {
            let detail = err_desc.unwrap_or(err);
            let html = callback_html(false, &format!("授权未完成：{detail}"));
            write_http_response(&mut stream, "400 Bad Request", &html).await;
            return Err(format!("授权取消或失败: {detail}"));
        }

        if state.as_deref() != Some(expected_state) {
            let html = callback_html(false, "state 校验失败，请回到 Switcher 重新发起授权。");
            write_http_response(&mut stream, "400 Bad Request", &html).await;
            return Err("OAuth state 校验失败".to_string());
        }

        let Some(code) = code.filter(|c| !c.trim().is_empty()) else {
            let html = callback_html(false, "回调中缺少授权码，请重试。");
            write_http_response(&mut stream, "400 Bad Request", &html).await;
            return Err("OAuth 回调缺少 code".to_string());
        };

        let html = callback_html(true, "账号授权已完成，可以关闭此页面并返回 Switcher。");
        write_http_response(&mut stream, "200 OK", &html).await;
        return Ok(code);
    }
}

#[derive(Debug, Default)]
pub struct GoogleUserInfo {
    pub email: Option<String>,
    pub picture: Option<String>,
}

pub async fn fetch_google_userinfo(
    client: &reqwest::Client,
    access_token: &str,
) -> Option<GoogleUserInfo> {
    let res = client
        .get(GOOGLE_USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let val: Value = res.json().await.ok()?;
    let pick = |key: &str| {
        val.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(GoogleUserInfo {
        email: pick("email"),
        picture: pick("picture"),
    })
}

pub async fn prepare_antigravity(client: &reqwest::Client) -> Result<PreparedOAuth, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("启动本地回调监听失败: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取本地监听端口失败: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth-callback");

    let (verifier, challenge, state) = pkce_pair()?;
    let auth_url = Url::parse_with_params(
        GOOGLE_AUTH_URL,
        &[
            ("client_id", GOOGLE_CLIENT_ID),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", GOOGLE_SCOPES),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
        ],
    )
    .map_err(|e| format!("构造授权链接失败: {e}"))?;

    let client = client.clone();
    let wait = Box::pin(async move {
        let code = wait_oauth_callback(
            vec![listener],
            "/oauth-callback",
            &state,
            Duration::from_secs(120),
        )
        .await?;

        let params = [
            ("client_id", GOOGLE_CLIENT_ID),
            ("client_secret", GOOGLE_CLIENT_SECRET),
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
            .map_err(|e| format!("换取令牌请求失败: {e}"))?;
        let tokens = parse_google_token_response(res, "换取令牌失败").await?;

        let userinfo = fetch_google_userinfo(&client, &tokens.access_token).await;
        let email = tokens
            .id_token
            .as_deref()
            .and_then(email_from_id_token)
            .or_else(|| userinfo.and_then(|u| u.email))
            .ok_or_else(|| "无法获取授权账号邮箱".to_string())?;

        let mut credential = json!({
            "auth_method": "consumer",
            "id_token_email": email,
            "token": {
                "access_token": "",
                "token_type": "Bearer",
            }
        });
        if let Some(id_token) = &tokens.id_token {
            credential["id_token"] = Value::String(id_token.clone());
        }
        apply_refresh(&mut credential, &tokens)?;

        Ok((email, credential))
    });

    Ok(PreparedOAuth {
        auth_url: auth_url.to_string(),
        wait,
    })
}

pub async fn login_antigravity(client: &reqwest::Client) -> Result<(String, Value), String> {
    let prep = prepare_antigravity(client).await?;
    open_url_with_picker(&prep.auth_url)?;
    prep.wait.await
}

pub async fn prepare_codex(client: &reqwest::Client) -> Result<PreparedOAuth, String> {
    let listener_v4 = TcpListener::bind(OPENAI_CALLBACK_V4).await.map_err(|e| {
        format!("无法监听 1455 端口（可能正在运行其他 codex login）: {e}")
    })?;
    let mut listeners = vec![listener_v4];
    if let Ok(listener_v6) = TcpListener::bind(OPENAI_CALLBACK_V6).await {
        listeners.push(listener_v6);
    }

    let (verifier, challenge, state) = pkce_pair()?;
    let auth_url = Url::parse_with_params(
        OPENAI_AUTH_URL,
        &[
            ("response_type", "code"),
            ("client_id", codex::CLIENT_ID),
            ("redirect_uri", OPENAI_REDIRECT_URI),
            ("scope", OPENAI_SCOPES),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("state", state.as_str()),
        ],
    )
    .map_err(|e| format!("构造 Codex 授权链接失败: {e}"))?;

    let client = client.clone();
    let wait = Box::pin(async move {
        let code = wait_oauth_callback(
            listeners,
            "/auth/callback",
            &state,
            Duration::from_secs(120),
        )
        .await?;

        let params = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", OPENAI_REDIRECT_URI),
            ("client_id", codex::CLIENT_ID),
            ("code_verifier", verifier.as_str()),
        ];
        let res = client
            .post(codex::TOKEN_URL)
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("换取 Codex 令牌请求失败: {e}"))?;

        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!(
                "换取 Codex 令牌失败（{status}）: {}",
                body.chars().take(240).collect::<String>()
            ));
        }

        let parsed: codex::TokenResponse = serde_json::from_str(&body)
            .map_err(|e| format!("解析 Codex 令牌响应失败: {e}"))?;
        let credential = codex::build_credential(&parsed);
        let email = codex::extract_email(&credential)
            .ok_or_else(|| "无法从 Codex 登录响应中识别邮箱".to_string())?;

        Ok((email, credential))
    });

    Ok(PreparedOAuth {
        auth_url: auth_url.to_string(),
        wait,
    })
}

pub async fn login_codex(client: &reqwest::Client) -> Result<(String, Value), String> {
    let prep = prepare_codex(client).await?;
    open_url_with_picker(&prep.auth_url)?;
    prep.wait.await
}

// ---------------------------------------------------------------------------
// Antigravity Refresh Token 登录 / 批量导入（兼容 Cockpit Tools 格式）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtImportEntry {
    pub refresh_token: String,
    pub email: Option<String>,
}

fn non_empty_trimmed(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_rt_from_json_value(value: &Value, out: &mut Vec<RtImportEntry>) {
    match value {
        Value::Array(items) => {
            for item in items {
                extract_rt_from_json_value(item, out);
            }
        }
        Value::Object(obj) => {
            let token_obj = obj.get("token").and_then(Value::as_object);
            let rt = non_empty_trimmed(obj.get("refresh_token"))
                .or_else(|| non_empty_trimmed(obj.get("refreshToken")))
                .or_else(|| token_obj.and_then(|t| non_empty_trimmed(t.get("refresh_token"))))
                .or_else(|| token_obj.and_then(|t| non_empty_trimmed(t.get("refreshToken"))));

            if let Some(refresh_token) = rt {
                let email = non_empty_trimmed(obj.get("email"))
                    .or_else(|| token_obj.and_then(|t| non_empty_trimmed(t.get("email"))))
                    .filter(|s| s.contains('@'));
                out.push(RtImportEntry {
                    refresh_token,
                    email,
                });
            }
        }
        _ => {}
    }
}

fn is_rt_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn extract_google_rt_tokens(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut found = Vec::new();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        if &bytes[i..i + 3] == b"1//" && is_rt_char(bytes[i + 3]) {
            let mut end = i + 3;
            while end < bytes.len() && is_rt_char(bytes[end]) {
                end += 1;
            }
            found.push(line[i..end].to_string());
            i = end;
        } else {
            i += 1;
        }
    }
    found
}

fn extract_line_email(line: &str) -> Option<String> {
    for part in line.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|' | '"' | '\''))
    {
        for seg in part.split("----") {
            let cand = seg.trim();
            if let Some((local, domain)) = cand.split_once('@') {
                if !local.is_empty() && domain.contains('.') && !cand.starts_with("1//") {
                    return Some(cand.to_string());
                }
            }
        }
    }
    None
}

/// 解析用户输入的 Antigravity Refresh Token（单条/多行 `1//...`、`email----1//...` 或 JSON 对象/数组）。
pub fn parse_rt_import_input(input: &str) -> Result<Vec<RtImportEntry>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("请输入 Refresh Token 或 JSON 凭据".to_string());
    }

    let mut raw_entries = Vec::new();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("JSON 格式无效: {e}"))?;
        extract_rt_from_json_value(&parsed, &mut raw_entries);
    } else {
        for line in trimmed.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let line_email = extract_line_email(line);
            let google_tokens = extract_google_rt_tokens(line);
            if !google_tokens.is_empty() {
                for tok in google_tokens {
                    raw_entries.push(RtImportEntry {
                        refresh_token: tok,
                        email: line_email.clone(),
                    });
                }
            } else if !line.chars().any(char::is_whitespace) && !line.contains("----") {
                raw_entries.push(RtImportEntry {
                    refresh_token: line.to_string(),
                    email: None,
                });
            }
        }
    }

    let mut seen = std::collections::HashSet::new();
    let entries: Vec<RtImportEntry> = raw_entries
        .into_iter()
        .filter(|e| seen.insert(e.refresh_token.clone()))
        .collect();

    if entries.is_empty() {
        return Err("未识别到有效的 refresh_token（支持 1//... 文本或 JSON）".to_string());
    }
    Ok(entries)
}

/// 用 Google `refresh_token` 换取 Antigravity 凭据与邮箱（并尽量附带头像）。
pub async fn credential_from_refresh_token(
    client: &reqwest::Client,
    refresh_token: &str,
    fallback_email: Option<&str>,
) -> Result<(String, Value, Option<String>), String> {
    let rt = refresh_token.trim();
    if rt.is_empty() {
        return Err("refresh_token 不能为空".to_string());
    }

    let tokens = refresh(client, rt).await.map_err(|e| match e {
        GoogleRefreshError::Rejected(msg) | GoogleRefreshError::Network(msg) => msg,
    })?;

    let userinfo = fetch_google_userinfo(client, &tokens.access_token).await;
    let picture = tokens
        .id_token
        .as_deref()
        .and_then(picture_from_id_token)
        .or_else(|| userinfo.as_ref().and_then(|u| u.picture.clone()));

    let email = userinfo
        .and_then(|u| u.email)
        .or_else(|| tokens.id_token.as_deref().and_then(email_from_id_token))
        .or_else(|| {
            fallback_email
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.contains('@'))
                .map(str::to_string)
        })
        .ok_or_else(|| "无法获取账号邮箱，请确认 Refresh Token 有效且包含邮箱授权".to_string())?;

    let mut credential = json!({
        "auth_method": "consumer",
        "id_token_email": email,
        "token": {
            "access_token": "",
            "token_type": "Bearer",
            "refresh_token": rt,
        }
    });
    apply_refresh(&mut credential, &tokens)?;

    Ok((email, credential, picture))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_generates_valid_s256_challenge() {
        let (verifier, challenge, state) = pkce_pair().unwrap();
        assert!(!verifier.is_empty());
        assert!(!state.is_empty());
        let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, expected);
    }

    #[test]
    fn parses_rt_single_batch_lines_and_json() {
        let single = parse_rt_import_input("1//0gAbCdEf_123-xyz").unwrap();
        assert_eq!(
            single,
            vec![RtImportEntry {
                refresh_token: "1//0gAbCdEf_123-xyz".to_string(),
                email: None,
            }]
        );

        let lines = parse_rt_import_input(
            "foo@gmail.com----1//0gFirst_111\nbar@gmail.com 1//0gSecond-222\n1//0gFirst_111\n",
        )
        .unwrap();
        assert_eq!(
            lines,
            vec![
                RtImportEntry {
                    refresh_token: "1//0gFirst_111".to_string(),
                    email: Some("foo@gmail.com".to_string()),
                },
                RtImportEntry {
                    refresh_token: "1//0gSecond-222".to_string(),
                    email: Some("bar@gmail.com".to_string()),
                },
            ]
        );

        let json_arr = parse_rt_import_input(
            r#"[
              {"email": "a@gmail.com", "refresh_token": "1//0gJsonA"},
              {"token": {"refreshToken": "1//0gJsonB", "email": "b@gmail.com"}}
            ]"#,
        )
        .unwrap();
        assert_eq!(
            json_arr,
            vec![
                RtImportEntry {
                    refresh_token: "1//0gJsonA".to_string(),
                    email: Some("a@gmail.com".to_string()),
                },
                RtImportEntry {
                    refresh_token: "1//0gJsonB".to_string(),
                    email: Some("b@gmail.com".to_string()),
                },
            ]
        );
    }
}
