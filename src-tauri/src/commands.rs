//! Tauri 命令：多平台账号列表、刷新、切号、OAuth 登录、导入、代理与启动配置。

use serde_json::Value;
use tauri::Emitter;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::model::{
    self, Account, AccountMeta, AppConfig, CockpitImportResult, ModelQuota, Platform,
    QuotaWindow, SwitchResult,
};
use crate::quota::ApiError;
use crate::{cockpit, codex, colab, cred, oauth, qoder, quota, stats, store, workbuddy};

pub fn normalize_proxy(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    }
}

fn validate_proxy(raw: &str) -> Result<String, String> {
    let normalized = normalize_proxy(raw);
    if !normalized.is_empty() {
        reqwest::Proxy::all(&normalized)
            .map_err(|e| format!("代理地址无效（{normalized}）: {e}"))?;
    }
    Ok(normalized)
}

fn build_client(proxy_url: Option<&str>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10));

    if let Some(raw) = proxy_url {
        let normalized = normalize_proxy(raw);
        if !normalized.is_empty() {
            let proxy = reqwest::Proxy::all(&normalized)
                .map_err(|e| format!("代理配置无效（{normalized}）: {e}"))?;
            builder = builder.proxy(proxy);
        }
    }

    builder
        .build()
        .map_err(|e| format!("HTTP 客户端初始化失败: {e}"))
}

fn global_client() -> Result<reqwest::Client, String> {
    let cfg = store::load_config();
    build_client(Some(&cfg.global_proxy))
}

fn account_client(platform: Platform, email: &str) -> Result<reqwest::Client, String> {
    if let Some(meta) = store::load_meta(platform, email) {
        if let Some(proxy) = meta.proxy.as_deref() {
            if !proxy.trim().is_empty() {
                return build_client(Some(proxy));
            }
        }
    }
    global_client()
}

fn current_email(platform: Platform) -> Option<String> {
    match platform {
        Platform::Antigravity => cred::read_current()
            .ok()
            .flatten()
            .and_then(|value| cred::extract_email(&value)),
        Platform::Codex => codex::read_current()
            .ok()
            .flatten()
            .and_then(|value| codex::extract_email(&value)),
        Platform::Qoder => qoder::read_current()
            .ok()
            .flatten()
            .and_then(|value| qoder::extract_email(&value)),
        Platform::Workbuddy => workbuddy::read_current()
            .ok()
            .flatten()
            .and_then(|value| workbuddy::extract_email(&value)),
        Platform::Colab => {
            let cur = colab::read_current().ok().flatten()?;
            if let Some(email) = colab::extract_email(&cur) {
                return Some(email);
            }
            let cur_rt = colab::refresh_token(&cur)?;
            for email in store::list_emails(Platform::Colab) {
                if let Some(saved) = store::load_credential(Platform::Colab, &email) {
                    if colab::refresh_token(&saved).as_deref() == Some(cur_rt.as_str()) {
                        return Some(email);
                    }
                }
            }
            None
        }
    }
}

fn is_active_account(platform: Platform, email: &str) -> bool {
    current_email(platform)
        .map(|cur| cur.eq_ignore_ascii_case(email))
        .unwrap_or(false)
}

fn load_all_accounts() -> Vec<Account> {
    let ag = current_email(Platform::Antigravity);
    let cx = current_email(Platform::Codex);
    let qd = current_email(Platform::Qoder);
    let wb = current_email(Platform::Workbuddy);
    let cb = current_email(Platform::Colab);
    store::load_all(&[
        (Platform::Codex, cx.as_deref()),
        (Platform::Antigravity, ag.as_deref()),
        (Platform::Qoder, qd.as_deref()),
        (Platform::Workbuddy, wb.as_deref()),
        (Platform::Colab, cb.as_deref()),
    ])
}

fn upsert_account_meta(
    platform: Platform,
    email: &str,
    default_avatar: Option<String>,
) -> Result<(), String> {
    let mut meta = store::load_meta(platform, email).unwrap_or(AccountMeta {
        email: email.to_string(),
        alias: None,
        avatar: None,
        proxy: None,
        created_at: model::now_ms(),
    });
    meta.email = email.to_string();
    if meta.avatar.as_deref().map(str::trim).unwrap_or("").is_empty() {
        if let Some(av) = default_avatar.filter(|s| !s.trim().is_empty()) {
            meta.avatar = Some(av);
        }
    }
    store::save_meta(platform, email, &meta)
}

const MAX_AVATAR_BYTES: usize = 4 * 1024 * 1024;

fn is_remote_url(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 通过代理客户端拉取远程头像并转为 `data:` URL，避免 WebView2 绕过应用代理直连失败。
async fn fetch_avatar_as_data_url(client: &reqwest::Client, url: &str) -> Option<String> {
    let trimmed = url.trim();
    if !is_remote_url(trimmed) {
        return None;
    }

    let resp = client.get(trimmed).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default();

    if !content_type.is_empty() && !content_type.starts_with("image/") {
        return None;
    }

    if let Some(len) = resp.content_length() {
        if len as usize > MAX_AVATAR_BYTES {
            return None;
        }
    }

    let bytes = resp.bytes().await.ok()?;
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return None;
    }

    let mime = if content_type.starts_with("image/") {
        content_type
    } else {
        "image/jpeg".to_string()
    };

    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

async fn ensure_google_avatar(
    client: &reqwest::Client,
    platform: Platform,
    email: &str,
    credential: &Value,
) {
    if platform != Platform::Antigravity {
        return;
    }
    let Some(mut meta) = store::load_meta(platform, email) else {
        return;
    };
    if !meta.avatar.as_deref().map(str::trim).unwrap_or("").is_empty() {
        return;
    }

    let mut picture = credential
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(oauth::picture_from_id_token);

    if picture.is_none() {
        if let Some(token) = cred::token_field(credential, "access_token") {
            picture = oauth::fetch_google_userinfo(client, token)
                .await
                .and_then(|u| u.picture);
        }
    }

    if let Some(url) = picture.filter(|s| !s.trim().is_empty()) {
        let cached = fetch_avatar_as_data_url(client, &url).await.unwrap_or(url);
        meta.avatar = Some(cached);
        let _ = store::save_meta(platform, email, &meta);
    }
}

enum RefreshFailure {
    Auth(String),
    Network(String),
}

impl RefreshFailure {
    fn into_message(self) -> String {
        match self {
            RefreshFailure::Auth(m) | RefreshFailure::Network(m) => m,
        }
    }
}

/// 读账号凭据；过期就先用 refresh_token 换新的。
async fn ensure_fresh(
    client: &reqwest::Client,
    platform: Platform,
    email: &str,
    force: bool,
) -> Result<Value, RefreshFailure> {
    let mut credential = store::load_credential(platform, email)
        .ok_or_else(|| RefreshFailure::Auth(format!("{email} 的本地凭据不存在，请重新导入或登录")))?;

    match platform {
        Platform::Antigravity => {
            if force || oauth::is_expired(&credential) {
                let refresh_token = cred::token_field(&credential, "refresh_token")
                    .map(str::to_string)
                    .ok_or_else(|| RefreshFailure::Auth(format!("{email} 的凭据缺少 refresh_token")))?;
                let refreshed = oauth::refresh(client, &refresh_token).await.map_err(|err| match err {
                    oauth::GoogleRefreshError::Rejected(m) => RefreshFailure::Auth(m),
                    oauth::GoogleRefreshError::Network(m) => RefreshFailure::Network(m),
                })?;
                oauth::apply_refresh(&mut credential, &refreshed)
                    .map_err(RefreshFailure::Auth)?;
                store::save_credential(platform, email, &credential)
                    .map_err(RefreshFailure::Network)?;
                if is_active_account(platform, email) {
                    let _ = cred::write_current(&credential);
                }
            }
        }
        Platform::Codex => {
            if force || codex::is_expired(&credential) {
                let refresh_token = codex::token_field(&credential, "refresh_token")
                    .map(str::to_string)
                    .ok_or_else(|| RefreshFailure::Auth(format!("{email} 的凭据缺少 refresh_token")))?;
                let refreshed = codex::refresh(client, &refresh_token).await.map_err(|err| match err {
                    codex::CodexRefreshError::Rejected(m) => RefreshFailure::Auth(m),
                    codex::CodexRefreshError::Network(m) => RefreshFailure::Network(m),
                })?;
                codex::apply_refresh(&mut credential, &refreshed)
                    .map_err(RefreshFailure::Auth)?;
                store::save_credential(platform, email, &credential)
                    .map_err(RefreshFailure::Network)?;
                if is_active_account(platform, email) {
                    let _ = codex::write_current(&credential);
                }
            }
        }
        Platform::Qoder => {
            if force || qoder::is_expired(&credential) {
                qoder::refresh(client, &mut credential)
                    .await
                    .map_err(|err| match err {
                        qoder::QoderRefreshError::Rejected(m) => RefreshFailure::Auth(m),
                        qoder::QoderRefreshError::Network(m) => RefreshFailure::Network(m),
                    })?;
                store::save_credential(platform, email, &credential)
                    .map_err(RefreshFailure::Network)?;
                if is_active_account(platform, email) {
                    let _ = qoder::write_current(&credential);
                }
            }
        }
        Platform::Workbuddy => {
            if force || workbuddy::is_expired(&credential) {
                workbuddy::refresh(client, &mut credential)
                    .await
                    .map_err(|err| match err {
                        workbuddy::WorkbuddyRefreshError::Rejected(m) => RefreshFailure::Auth(m),
                        workbuddy::WorkbuddyRefreshError::Network(m) => RefreshFailure::Network(m),
                    })?;
                store::save_credential(platform, email, &credential)
                    .map_err(RefreshFailure::Network)?;
                if is_active_account(platform, email) {
                    let _ = workbuddy::write_current(&credential);
                }
            }
        }
        Platform::Colab => {
            if force || colab::is_expired(&credential) {
                colab::refresh(client, &mut credential)
                    .await
                    .map_err(|err| match err {
                        colab::ColabRefreshError::Rejected(m) => RefreshFailure::Auth(m),
                        colab::ColabRefreshError::Network(m) => RefreshFailure::Network(m),
                    })?;
                store::save_credential(platform, email, &credential)
                    .map_err(RefreshFailure::Network)?;
                if is_active_account(platform, email) {
                    let _ = colab::write_current(&credential);
                }
            }
        }
    }

    Ok(credential)
}

fn mark_expired(platform: Platform, email: &str) {
    let mut state = store::load_quota(platform, email).unwrap_or_default();
    state.status = "expired".to_string();
    for window in state.quotas.iter_mut() {
        window.remaining = None;
        window.reset_at = None;
    }
    if let Some(models) = state.models.as_mut() {
        for model in models.iter_mut() {
            model.remaining = None;
            model.reset_at = None;
        }
    }
    state.synced_at = model::now_ms();
    let _ = store::save_quota(platform, email, &state);
}

struct QuotaResult {
    plan: String,
    quotas: Vec<QuotaWindow>,
    models: Option<Vec<ModelQuota>>,
    avatar: Option<String>,
    no_plan: bool,
}

async fn fetch_platform_quota(
    client: &reqwest::Client,
    platform: Platform,
    credential: &mut Value,
) -> Result<QuotaResult, ApiError> {
    match platform {
        Platform::Antigravity => {
            let token = cred::token_field(credential, "access_token")
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| ApiError::Unauthorized("凭据缺少 access_token".to_string()))?;
            let snapshot = quota::fetch_all(client, token).await?;
            Ok(QuotaResult {
                plan: snapshot.plan,
                quotas: snapshot.quotas,
                models: snapshot.models,
                avatar: None,
                no_plan: snapshot.no_plan,
            })
        }
        Platform::Codex => {
            let token = codex::token_field(credential, "access_token")
                .ok_or_else(|| ApiError::Unauthorized("Codex 凭据缺少 access_token".to_string()))?;
            let account_id = codex::extract_account_id(credential);
            let fallback_plan = codex::extract_plan(credential);
            let snapshot =
                codex::fetch_usage(client, token, account_id.as_deref(), fallback_plan).await?;
            Ok(QuotaResult {
                plan: snapshot.plan,
                quotas: snapshot.quotas,
                models: None,
                avatar: None,
                no_plan: snapshot.no_plan,
            })
        }
        Platform::Qoder => {
            let snapshot = qoder::fetch_usage(client, credential).await?;
            Ok(QuotaResult {
                plan: snapshot.plan,
                quotas: snapshot.quotas,
                models: None,
                avatar: snapshot.avatar,
                no_plan: snapshot.no_plan,
            })
        }
        Platform::Workbuddy => {
            let snapshot = workbuddy::fetch_usage(client, credential).await?;
            Ok(QuotaResult {
                plan: snapshot.plan,
                quotas: snapshot.quotas,
                models: snapshot.models,
                avatar: snapshot.avatar,
                no_plan: snapshot.no_plan,
            })
        }
        Platform::Colab => {
            let snapshot = colab::fetch_usage(client, credential).await?;
            Ok(QuotaResult {
                plan: snapshot.plan,
                quotas: snapshot.quotas,
                models: None,
                avatar: snapshot.avatar,
                no_plan: false,
            })
        }
    }
}

/// 拉一次配额并落盘；只有授权真正失效时才标为 expired，无订阅套餐标为 no_plan，网络超时保留原状态。
async fn refresh_one(
    client: &reqwest::Client,
    platform: Platform,
    email: &str,
) -> Result<(), String> {
    let mut credential = match ensure_fresh(client, platform, email, false).await {
        Ok(cred) => cred,
        Err(RefreshFailure::Auth(err)) => {
            mark_expired(platform, email);
            return Err(err);
        }
        Err(RefreshFailure::Network(err)) => {
            return Err(err);
        }
    };

    let mut result = fetch_platform_quota(client, platform, &mut credential).await;
    if matches!(result, Err(ApiError::Unauthorized(_))) {
        // access_token 可能被吊销，强制刷新一次再试。
        match ensure_fresh(client, platform, email, true).await {
            Ok(fresh) => {
                credential = fresh;
                result = fetch_platform_quota(client, platform, &mut credential).await;
            }
            Err(RefreshFailure::Auth(err)) => {
                mark_expired(platform, email);
                return Err(err);
            }
            Err(RefreshFailure::Network(err)) => {
                return Err(err);
            }
        }
    }

    match result {
        Ok(snapshot) => {
            if platform == Platform::Qoder {
                let _ = store::save_credential(platform, email, &credential);
            }
            let mut state = store::load_quota(platform, email).unwrap_or_default();
            state.status = if snapshot.no_plan {
                "no_plan".to_string()
            } else {
                "ok".to_string()
            };
            if !snapshot.plan.trim().is_empty() {
                state.plan = snapshot.plan;
            }
            state.quotas = snapshot.quotas;
            if snapshot.models.is_some() {
                state.models = snapshot.models;
            }
            state.synced_at = model::now_ms();
            store::save_quota(platform, email, &state)?;
            if let Some(av) = snapshot.avatar.filter(|s| !s.trim().is_empty()) {
                let _ = upsert_account_meta(platform, email, Some(av));
            }
            ensure_google_avatar(client, platform, email, &credential).await;
            Ok(())
        }
        Err(ApiError::Unauthorized(err)) => {
            mark_expired(platform, email);
            Err(err)
        }
        Err(err) => Err(err.into_message()),
    }
}

fn jitter_ms(min_ms: u64, max_ms: u64) -> u64 {
    if max_ms <= min_ms {
        return min_ms;
    }
    let mut b = [0u8; 8];
    let rand = if getrandom::fill(&mut b).is_ok() {
        u64::from_le_bytes(b)
    } else {
        model::now_ms() as u64
    };
    min_ms + (rand % (max_ms - min_ms + 1))
}

/// 后台错峰自动同步：不受窗口隐藏/托盘节流影响。
/// 每批最多 3 个账号（如 7 个号分 3+3+1 三批），批内间隔 1.5-2.5s，批间错峰 30-40s，每轮间隔 ~5 分钟。
pub fn spawn_auto_sync(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;

        let platforms = [
            Platform::Codex,
            Platform::Antigravity,
            Platform::Qoder,
            Platform::Workbuddy,
            Platform::Colab,
        ];
        const BATCH_SIZE: usize = 3;

        loop {
            let mut targets: Vec<(Platform, String)> = Vec::new();
            for p in platforms {
                for email in store::list_emails(p) {
                    if let Some(q) = store::load_quota(p, &email) {
                        if q.status == "expired" {
                            continue;
                        }
                    }
                    targets.push((p, email));
                }
            }

            let total_batches = targets.chunks(BATCH_SIZE).len();
            for (batch_idx, chunk) in targets.chunks(BATCH_SIZE).enumerate() {
                for (i, (platform, email)) in chunk.iter().enumerate() {
                    if let Ok(http) = account_client(*platform, email) {
                        let _ = refresh_one(&http, *platform, email).await;
                    }
                    if i + 1 < chunk.len() {
                        tokio::time::sleep(Duration::from_millis(jitter_ms(1500, 2500))).await;
                    }
                }

                let _ = app.emit("accounts-updated", load_all_accounts());

                if batch_idx + 1 < total_batches {
                    tokio::time::sleep(Duration::from_millis(jitter_ms(30_000, 40_000))).await;
                }
            }

            tokio::time::sleep(Duration::from_millis(jitter_ms(285_000, 315_000))).await;
        }
    });
}

#[tauri::command]
pub fn list_accounts() -> Result<Vec<Account>, String> {
    Ok(load_all_accounts())
}

pub async fn import_current_platform(platform: Platform) -> Result<Vec<Account>, String> {
    if platform == Platform::Qoder {
        let found = qoder::read_all_local();
        if found.is_empty() {
            return Err("没有找到本机 Qoder 登录凭据（~/.qoder/.auth/user）".to_string());
        }
        let mut imported_any = Vec::new();
        for cred in found {
            if let Some(email) = qoder::extract_email(&cred) {
                store::save_credential(Platform::Qoder, &email, &cred)?;
                upsert_account_meta(Platform::Qoder, &email, qoder::extract_avatar(&cred))?;
                imported_any.push(email);
            }
        }
        if imported_any.is_empty() {
            return Err("无法从本机 Qoder 凭据中识别账号".to_string());
        }
        for email in imported_any {
            if let Ok(http) = account_client(Platform::Qoder, &email) {
                let _ = refresh_one(&http, Platform::Qoder, &email).await;
            }
        }
        return Ok(load_all_accounts());
    }

    let (email, credential) = match platform {
        Platform::Antigravity => {
            let credential = cred::read_current()?
                .ok_or_else(|| "没有找到本机 Antigravity 登录凭据".to_string())?;
            let email = cred::extract_email(&credential)
                .ok_or_else(|| "无法从凭据里识别账号邮箱".to_string())?;
            (email, credential)
        }
        Platform::Codex => {
            let credential = codex::read_current()?
                .ok_or_else(|| "没有找到本机 ~/.codex/auth.json 登录凭据".to_string())?;
            if credential.get("tokens").is_none() {
                return Err("本机 ~/.codex/auth.json 不是 ChatGPT 登录凭据".to_string());
            }
            let email = codex::extract_email(&credential)
                .ok_or_else(|| "无法从 ~/.codex/auth.json 中识别账号邮箱".to_string())?;
            (email, credential)
        }
        Platform::Qoder => unreachable!(),
        Platform::Workbuddy => {
            let credential = workbuddy::read_current()?
                .ok_or_else(|| "没有找到本机 WorkBuddy 登录凭据".to_string())?;
            let email = workbuddy::extract_email(&credential)
                .ok_or_else(|| "无法从 WorkBuddy 凭据中识别账号".to_string())?;
            (email, credential)
        }
        Platform::Colab => {
            let mut credential = colab::read_current()?
                .ok_or_else(|| "没有找到本机 colab-cli 登录凭据".to_string())?;
            let http = global_client()?;
            let email = colab::hydrate_identity(&http, &mut credential).await?;
            (email, credential)
        }
    };

    store::save_credential(platform, &email, &credential)?;
    let default_avatar = match platform {
        Platform::Antigravity => credential
            .get("id_token")
            .and_then(Value::as_str)
            .and_then(oauth::picture_from_id_token),
        Platform::Codex => {
            codex::token_field(&credential, "id_token").and_then(oauth::picture_from_id_token)
        }
        Platform::Qoder => qoder::extract_avatar(&credential),
        Platform::Workbuddy => workbuddy::extract_avatar(&credential),
        Platform::Colab => colab::extract_avatar(&credential),
    };
    upsert_account_meta(platform, &email, default_avatar)?;

    let http = account_client(platform, &email)?;
    let _ = refresh_one(&http, platform, &email).await;

    Ok(load_all_accounts())
}

#[tauri::command]
pub async fn import_current(platform: Option<String>) -> Result<Vec<Account>, String> {
    let platform = match platform {
        Some(raw) => Platform::parse(&raw)?,
        None => Platform::Antigravity,
    };
    import_current_platform(platform).await
}

#[tauri::command]
pub async fn list_colab_runtimes() -> Result<Vec<model::ColabRuntime>, String> {
    let emails = store::list_emails(Platform::Colab);
    let mut all = Vec::new();
    for email in emails {
        if let Some(q) = store::load_quota(Platform::Colab, &email) {
            if q.status == "expired" {
                continue;
            }
        }
        let Ok(http) = account_client(Platform::Colab, &email) else {
            continue;
        };
        let mut cred = match ensure_fresh(&http, Platform::Colab, &email, false).await {
            Ok(c) => c,
            Err(_) => continue,
        };
        let id = model::account_id(Platform::Colab, &email);
        let mut res = colab::list_assignments(&http, &cred, &id, &email).await;
        if matches!(res, Err(ApiError::Unauthorized(_))) {
            if let Ok(fresh) = ensure_fresh(&http, Platform::Colab, &email, true).await {
                cred = fresh;
                res = colab::list_assignments(&http, &cred, &id, &email).await;
            }
        }
        if let Ok(mut items) = res {
            all.append(&mut items);
        }
    }
    Ok(all)
}

#[tauri::command]
pub async fn assign_colab_runtime(
    id: String,
    accelerator: String,
    high_ram: bool,
) -> Result<model::ColabAssignResult, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    if platform != Platform::Colab {
        return Err("仅 Colab 账号支持 GPU/TPU 分配".to_string());
    }
    let http = account_client(platform, &email)?;
    let mut cred = match ensure_fresh(&http, platform, &email, false).await {
        Ok(c) => c,
        Err(RefreshFailure::Auth(err)) => {
            mark_expired(platform, &email);
            return Err(format!("{email}: {err}"));
        }
        Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
    };

    let mut res = colab::assign_runtime(&http, &cred, &id, &email, &accelerator, high_ram).await;
    if matches!(res, Err(ApiError::Unauthorized(_))) {
        match ensure_fresh(&http, platform, &email, true).await {
            Ok(fresh) => {
                cred = fresh;
                res = colab::assign_runtime(&http, &cred, &id, &email, &accelerator, high_ram).await;
            }
            Err(RefreshFailure::Auth(err)) => {
                mark_expired(platform, &email);
                return Err(format!("{email}: {err}"));
            }
            Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
        }
    }

    match res {
        Ok(outcome) => {
            if outcome.status == "assigned" {
                let _ = refresh_one(&http, platform, &email).await;
            }
            Ok(outcome)
        }
        Err(ApiError::Unauthorized(err)) => {
            mark_expired(platform, &email);
            Err(format!("{email}: {err}"))
        }
        Err(err) => Err(format!("{email}: {}", err.into_message())),
    }
}

#[tauri::command]
pub async fn unassign_colab_runtime(id: String, endpoint: String) -> Result<(), String> {
    let (platform, email) = model::parse_account_id(&id)?;
    if platform != Platform::Colab {
        return Err("仅 Colab 账号支持释放实例".to_string());
    }
    let http = account_client(platform, &email)?;
    let mut cred = match ensure_fresh(&http, platform, &email, false).await {
        Ok(c) => c,
        Err(RefreshFailure::Auth(err)) => {
            mark_expired(platform, &email);
            return Err(format!("{email}: {err}"));
        }
        Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
    };

    let mut res = colab::unassign_runtime(&http, &cred, &endpoint).await;
    if matches!(res, Err(ApiError::Unauthorized(_))) {
        match ensure_fresh(&http, platform, &email, true).await {
            Ok(fresh) => {
                cred = fresh;
                res = colab::unassign_runtime(&http, &cred, &endpoint).await;
            }
            Err(RefreshFailure::Auth(err)) => {
                mark_expired(platform, &email);
                return Err(format!("{email}: {err}"));
            }
            Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
        }
    }

    match res {
        Ok(()) => {
            let _ = refresh_one(&http, platform, &email).await;
            Ok(())
        }
        Err(ApiError::Unauthorized(err)) => {
            mark_expired(platform, &email);
            Err(format!("{email}: {err}"))
        }
        Err(err) => Err(format!("{email}: {}", err.into_message())),
    }
}

#[tauri::command]
pub async fn keepalive_colab_runtime(
    id: String,
    endpoint: String,
) -> Result<model::ColabKeepaliveResult, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    if platform != Platform::Colab {
        return Err("仅 Colab 账号支持实例保活".to_string());
    }
    let http = account_client(platform, &email)?;
    let mut cred = match ensure_fresh(&http, platform, &email, false).await {
        Ok(c) => c,
        Err(RefreshFailure::Auth(err)) => {
            mark_expired(platform, &email);
            return Err(format!("{email}: {err}"));
        }
        Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
    };

    let mut res = colab::keepalive_runtime(&http, &cred, &id, &email, &endpoint).await;
    if matches!(res, Err(ApiError::Unauthorized(_))) {
        match ensure_fresh(&http, platform, &email, true).await {
            Ok(fresh) => {
                cred = fresh;
                res = colab::keepalive_runtime(&http, &cred, &id, &email, &endpoint).await;
            }
            Err(RefreshFailure::Auth(err)) => {
                mark_expired(platform, &email);
                return Err(format!("{email}: {err}"));
            }
            Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
        }
    }

    match res {
        Ok(outcome) => Ok(outcome),
        Err(ApiError::Unauthorized(err)) => {
            mark_expired(platform, &email);
            Err(format!("{email}: {err}"))
        }
        Err(err) => Err(format!("{email}: {}", err.into_message())),
    }
}

#[tauri::command]
pub async fn checkin_workbuddy(id: String) -> Result<model::CheckinResult, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    if platform != Platform::Workbuddy {
        return Err("仅 WorkBuddy 账号支持每日签到".to_string());
    }
    let http = account_client(platform, &email)?;
    let mut credential = match ensure_fresh(&http, platform, &email, false).await {
        Ok(cred) => cred,
        Err(RefreshFailure::Auth(err)) => {
            mark_expired(platform, &email);
            return Err(format!("{email}: {err}"));
        }
        Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
    };

    let mut result = workbuddy::daily_checkin(&http, &credential).await;
    if matches!(result, Err(ApiError::Unauthorized(_))) {
        match ensure_fresh(&http, platform, &email, true).await {
            Ok(fresh) => {
                credential = fresh;
                result = workbuddy::daily_checkin(&http, &credential).await;
            }
            Err(RefreshFailure::Auth(err)) => {
                mark_expired(platform, &email);
                return Err(format!("{email}: {err}"));
            }
            Err(RefreshFailure::Network(err)) => return Err(format!("{email}: {err}")),
        }
    }

    let outcome = match result {
        Ok(outcome) => outcome,
        Err(ApiError::Unauthorized(err)) => {
            mark_expired(platform, &email);
            return Err(format!("{email}: {err}"));
        }
        Err(err) => return Err(format!("{email}: {}", err.into_message())),
    };

    if !outcome.already_checked_in {
        let _ = refresh_one(&http, platform, &email).await;
    }

    Ok(model::CheckinResult {
        accounts: load_all_accounts(),
        already_checked_in: outcome.already_checked_in,
        message: outcome.message,
        streak_days: outcome.streak_days,
        reward_points: outcome.reward_points,
    })
}

#[tauri::command]
pub async fn refresh_account(id: String) -> Result<Vec<Account>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let http = account_client(platform, &email)?;
    let result = refresh_one(&http, platform, &email).await;
    let accounts = load_all_accounts();
    match result {
        Ok(()) => Ok(accounts),
        Err(error) => Err(format!("{email}: {error}")),
    }
}

#[tauri::command]
pub async fn refresh_platform(platform: Option<String>) -> Result<Vec<Account>, String> {
    let platform = match platform {
        Some(raw) => Platform::parse(&raw)?,
        None => Platform::Antigravity,
    };
    let emails = store::list_emails(platform);
    let mut last_error: Option<String> = None;

    for email in emails {
        let http = match account_client(platform, &email) {
            Ok(c) => c,
            Err(error) => {
                last_error = Some(format!("{email}: {error}"));
                continue;
            }
        };
        if let Err(error) = refresh_one(&http, platform, &email).await {
            last_error = Some(format!("{email}: {error}"));
        }
    }

    let accounts = load_all_accounts();
    let platform_accounts: Vec<&Account> = accounts
        .iter()
        .filter(|a| a.platform == platform.as_str())
        .collect();
    match last_error {
        Some(error)
            if !platform_accounts.is_empty()
                && platform_accounts.iter().all(|a| a.status == "expired") =>
        {
            Err(error)
        }
        _ => Ok(accounts),
    }
}

#[tauri::command]
pub async fn switch_account(id: String, auto_launch: Option<bool>) -> Result<SwitchResult, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let http = account_client(platform, &email)?;
    let credential = ensure_fresh(&http, platform, &email, false)
        .await
        .map_err(RefreshFailure::into_message)?;

    let should_launch = auto_launch.unwrap_or(true);
    let launch_plan = if should_launch {
        Some(prepare_launch(platform)?)
    } else {
        None
    };

    if should_launch {
        stop_running_client(platform);
    }

    match platform {
        Platform::Antigravity => cred::write_current(&credential)?,
        Platform::Codex => codex::write_current(&credential)?,
        Platform::Qoder => qoder::write_current(&credential)?,
        Platform::Workbuddy => workbuddy::write_current(&credential)?,
        Platform::Colab => colab::write_current(&credential)?,
    }

    let launched = match launch_plan {
        Some((Some(exe), args)) => {
            spawn_client(&exe, &args)?;
            true
        }
        _ => false,
    };

    Ok(SwitchResult {
        accounts: load_all_accounts(),
        launched,
    })
}

#[tauri::command]
pub fn launch_account(id: String) -> Result<bool, String> {
    let (platform, _email) = model::parse_account_id(&id)?;
    let (exe, args) = prepare_launch(platform)?;
    let Some(exe) = exe else {
        return Err(format!(
            "未找到 {} 可执行文件，请在设置中配置路径",
            platform.as_str()
        ));
    };
    spawn_client(&exe, &args)?;
    Ok(true)
}

#[tauri::command]
pub fn rename_account(id: String, alias: String) -> Result<Vec<Account>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let mut meta = store::load_meta(platform, &email).ok_or_else(|| format!("{email} 不存在"))?;
    let trimmed = alias.trim();
    meta.alias = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    };
    store::save_meta(platform, &email, &meta)?;
    Ok(load_all_accounts())
}

#[tauri::command]
pub fn set_avatar(id: String, avatar: String) -> Result<Vec<Account>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let mut meta = store::load_meta(platform, &email).ok_or_else(|| format!("{email} 不存在"))?;
    let trimmed = avatar.trim();
    meta.avatar = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    };
    store::save_meta(platform, &email, &meta)?;
    Ok(load_all_accounts())
}

#[tauri::command]
pub async fn cache_avatar(id: String) -> Result<Option<String>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let Some(meta) = store::load_meta(platform, &email) else {
        return Ok(None);
    };
    let Some(raw) = meta.avatar.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if !is_remote_url(raw) {
        return Ok(Some(raw.to_string()));
    }

    let client = account_client(platform, &email)?;
    let Some(data_url) = fetch_avatar_as_data_url(&client, raw).await else {
        return Ok(None);
    };

    if let Some(mut latest) = store::load_meta(platform, &email) {
        if latest.avatar.as_deref().map(str::trim) == Some(raw) {
            latest.avatar = Some(data_url.clone());
            let _ = store::save_meta(platform, &email, &latest);
        }
    }

    Ok(Some(data_url))
}

#[tauri::command]
pub fn set_account_proxy(id: String, proxy: String) -> Result<Vec<Account>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let mut meta = store::load_meta(platform, &email).ok_or_else(|| format!("{email} 不存在"))?;
    let normalized = validate_proxy(&proxy)?;
    meta.proxy = if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    };
    store::save_meta(platform, &email, &meta)?;
    Ok(load_all_accounts())
}

#[tauri::command]
pub fn remove_account(id: String) -> Result<Vec<Account>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    store::remove_account(platform, &email)?;
    Ok(load_all_accounts())
}

async fn save_logged_in_account(
    http: &reqwest::Client,
    platform: Platform,
    email: String,
    credential: Value,
) -> Result<Vec<Account>, String> {
    save_logged_in_account_with_avatar(http, platform, email, credential, None).await
}

async fn save_logged_in_account_with_avatar(
    http: &reqwest::Client,
    platform: Platform,
    email: String,
    credential: Value,
    fallback_avatar: Option<String>,
) -> Result<Vec<Account>, String> {
    store::save_credential(platform, &email, &credential)?;
    let default_avatar = match platform {
        Platform::Antigravity => credential
            .get("id_token")
            .and_then(Value::as_str)
            .and_then(oauth::picture_from_id_token)
            .or(fallback_avatar),
        Platform::Codex => {
            codex::token_field(&credential, "id_token").and_then(oauth::picture_from_id_token)
        }
        Platform::Qoder => qoder::extract_avatar(&credential),
        Platform::Workbuddy => workbuddy::extract_avatar(&credential),
        Platform::Colab => colab::extract_avatar(&credential),
    };
    upsert_account_meta(platform, &email, default_avatar)?;
    if is_active_account(platform, &email) {
        match platform {
            Platform::Antigravity => {
                let _ = cred::write_current(&credential);
            }
            Platform::Codex => {
                let _ = codex::write_current(&credential);
            }
            Platform::Qoder => {
                let _ = qoder::write_current(&credential);
            }
            Platform::Workbuddy => {
                let _ = workbuddy::write_current(&credential);
            }
            Platform::Colab => {
                let _ = colab::write_current(&credential);
            }
        }
    }
    let account_http = account_client(platform, &email).unwrap_or_else(|_| http.clone());
    let _ = refresh_one(&account_http, platform, &email).await;

    Ok(load_all_accounts())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RtImportFailure {
    pub label: String,
    pub error: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RtImportResult {
    pub accounts: Vec<Account>,
    pub imported: Vec<String>,
    pub failed: Vec<RtImportFailure>,
}

/// 通过 Refresh Token 登录或批量导入 Antigravity 账号（支持单条/多行 `1//...` 或 JSON）。
#[tauri::command]
pub async fn add_antigravity_refresh_tokens(input: String) -> Result<RtImportResult, String> {
    let entries = oauth::parse_rt_import_input(&input)?;
    let global_http = global_client()?;

    let mut imported = Vec::new();
    let mut failed = Vec::new();

    for (idx, entry) in entries.into_iter().enumerate() {
        let http = entry
            .email
            .as_deref()
            .and_then(|email| account_client(Platform::Antigravity, email).ok())
            .unwrap_or_else(|| global_http.clone());

        let label = entry
            .email
            .clone()
            .unwrap_or_else(|| format!("Token #{}", idx + 1));

        match oauth::credential_from_refresh_token(
            &http,
            &entry.refresh_token,
            entry.email.as_deref(),
        )
        .await
        {
            Ok((email, credential, picture)) => {
                match save_logged_in_account_with_avatar(
                    &http,
                    Platform::Antigravity,
                    email.clone(),
                    credential,
                    picture,
                )
                .await
                {
                    Ok(_) => imported.push(email),
                    Err(error) => failed.push(RtImportFailure { label: email, error }),
                }
            }
            Err(error) => failed.push(RtImportFailure { label, error }),
        }
    }

    Ok(RtImportResult {
        accounts: load_all_accounts(),
        imported,
        failed,
    })
}

#[tauri::command]
pub async fn add_colab_refresh_tokens(input: String) -> Result<RtImportResult, String> {
    let entries = oauth::parse_rt_import_input(&input)?;
    let global_http = global_client()?;

    let mut imported = Vec::new();
    let mut failed = Vec::new();

    for (idx, entry) in entries.into_iter().enumerate() {
        let http = entry
            .email
            .as_deref()
            .and_then(|email| account_client(Platform::Colab, email).ok())
            .unwrap_or_else(|| global_http.clone());

        let label = entry
            .email
            .clone()
            .unwrap_or_else(|| format!("Token #{}", idx + 1));

        match colab::import_refresh_token(&http, &entry.refresh_token).await {
            Ok((email, credential)) => {
                let avatar = colab::extract_avatar(&credential);
                match save_logged_in_account_with_avatar(
                    &http,
                    Platform::Colab,
                    email.clone(),
                    credential,
                    avatar,
                )
                .await
                {
                    Ok(_) => imported.push(email),
                    Err(err) => failed.push(RtImportFailure { label: email, error: err }),
                }
            }
            Err(err) => failed.push(RtImportFailure { label, error: err }),
        }
    }

    Ok(RtImportResult {
        accounts: load_all_accounts(),
        imported,
        failed,
    })
}

async fn login_and_save(http: &reqwest::Client, platform: Platform) -> Result<Vec<Account>, String> {
    let (email, credential) = match platform {
        Platform::Antigravity => oauth::login_antigravity(http).await?,
        Platform::Codex => oauth::login_codex(http).await?,
        Platform::Qoder => qoder::login_oauth(http).await?,
        Platform::Workbuddy => workbuddy::login_oauth(http).await?,
        Platform::Colab => {
            let prep = colab::prepare_oauth(http).await?;
            open_oauth_url(prep.auth_url.clone())?;
            prep.wait.await?
        }
    };
    save_logged_in_account(http, platform, email, credential).await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthSessionInfo {
    pub session_id: String,
    pub auth_url: String,
}

enum OAuthSlot {
    Ready {
        platform: Platform,
        http: reqwest::Client,
        task: tokio::task::JoinHandle<Result<(String, Value), String>>,
    },
    Waiting {
        abort: tokio::task::AbortHandle,
    },
}

fn oauth_sessions() -> &'static Mutex<HashMap<String, OAuthSlot>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, OAuthSlot>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn abort_all_oauth_sessions() {
    if let Ok(mut map) = oauth_sessions().lock() {
        for (_, slot) in map.drain() {
            match slot {
                OAuthSlot::Ready { task, .. } => task.abort(),
                OAuthSlot::Waiting { abort } => abort.abort(),
            }
        }
    }
}

#[tauri::command]
pub async fn start_oauth_login(
    platform: Option<String>,
    open_picker: Option<bool>,
) -> Result<OAuthSessionInfo, String> {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let platform = match platform {
        Some(raw) => Platform::parse(&raw)?,
        None => Platform::Antigravity,
    };

    // 先清理尚未结束的旧监听，避免 Codex 1455 等固定回调端口被占用。
    abort_all_oauth_sessions();
    tokio::task::yield_now().await;

    let http = global_client()?;
    let prep = match platform {
        Platform::Antigravity => oauth::prepare_antigravity(&http).await?,
        Platform::Codex => oauth::prepare_codex(&http).await?,
        Platform::Qoder => qoder::prepare_oauth(&http).await?,
        Platform::Workbuddy => workbuddy::prepare_oauth(&http).await?,
        Platform::Colab => colab::prepare_oauth(&http).await?,
    };

    let auth_url = prep.auth_url;
    let session_id = format!("{}-{}", platform.as_str(), SEQ.fetch_add(1, Ordering::Relaxed));
    let task = tokio::spawn(prep.wait);

    if let Ok(mut map) = oauth_sessions().lock() {
        map.insert(
            session_id.clone(),
            OAuthSlot::Ready {
                platform,
                http,
                task,
            },
        );
    }

    if open_picker.unwrap_or(false) {
        oauth::open_url_with_picker(&auth_url)?;
    }

    Ok(OAuthSessionInfo {
        session_id,
        auth_url,
    })
}

#[tauri::command]
pub async fn finish_oauth_login(session_id: String) -> Result<Vec<Account>, String> {
    let (platform, http, task) = {
        let mut map = oauth_sessions()
            .lock()
            .map_err(|_| "OAuth 状态锁异常".to_string())?;
        match map.remove(&session_id) {
            Some(OAuthSlot::Ready {
                platform,
                http,
                task,
            }) => {
                map.insert(
                    session_id.clone(),
                    OAuthSlot::Waiting {
                        abort: task.abort_handle(),
                    },
                );
                (platform, http, task)
            }
            _ => return Err("授权会话已失效或已取消".to_string()),
        }
    };

    let joined = task.await;
    if let Ok(mut map) = oauth_sessions().lock() {
        map.remove(&session_id);
    }

    match joined {
        Err(e) if e.is_cancelled() => Err("已取消授权".to_string()),
        Err(e) => Err(format!("授权任务异常: {e}")),
        Ok(Err(e)) => Err(e),
        Ok(Ok((email, credential))) => save_logged_in_account(&http, platform, email, credential).await,
    }
}

#[tauri::command]
pub fn cancel_oauth_login(session_id: String) -> Result<(), String> {
    if let Ok(mut map) = oauth_sessions().lock() {
        if let Some(slot) = map.remove(&session_id) {
            match slot {
                OAuthSlot::Ready { task, .. } => task.abort(),
                OAuthSlot::Waiting { abort } => abort.abort(),
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub fn open_oauth_url(url: String) -> Result<(), String> {
    oauth::open_url_with_picker(&url)
}

#[tauri::command]
pub async fn reauth_account(id: String) -> Result<Vec<Account>, String> {
    let (platform, email) = model::parse_account_id(&id)?;
    let http = account_client(platform, &email)?;

    if ensure_fresh(&http, platform, &email, true).await.is_ok()
        && refresh_one(&http, platform, &email).await.is_ok()
    {
        return Ok(load_all_accounts());
    }

    login_and_save(&http, platform).await
}

#[tauri::command]
pub async fn add_account(platform: Option<String>, method: String) -> Result<Vec<Account>, String> {
    let platform = match platform {
        Some(raw) => Platform::parse(&raw)?,
        None => Platform::Antigravity,
    };

    if method.eq_ignore_ascii_case("import") {
        import_current_platform(platform).await
    } else if method.eq_ignore_ascii_case("oauth") {
        let http = global_client()?;
        login_and_save(&http, platform).await
    } else {
        Err(format!("不支持的添加方式: {method}"))
    }
}

/// 从本机 Cockpit Tools 一键导入所有账号（按平台+邮箱自动去重）。
#[tauri::command]
pub async fn import_cockpit_tools() -> Result<CockpitImportResult, String> {
    let (imported_list, skipped) = cockpit::import_deduped()?;

    for (platform, email) in &imported_list {
        if let Ok(http) = account_client(*platform, email) {
            let _ = refresh_one(&http, *platform, email).await;
        }
    }

    Ok(CockpitImportResult {
        accounts: load_all_accounts(),
        imported: imported_list.len(),
        skipped,
    })
}

#[tauri::command]
pub fn open_external_url(url: String) -> Result<(), String> {
    let parsed = url::Url::parse(url.trim()).map_err(|_| "链接格式无效".to_string())?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("仅支持打开 http/https 链接".to_string());
    }
    oauth::open_browser_url(parsed.as_str())
}

#[tauri::command]
pub fn get_app_config() -> Result<AppConfig, String> {
    let mut cfg = store::load_config();
    #[cfg(windows)]
    {
        cfg.autostart = crate::autostart::is_enabled();
    }
    Ok(cfg)
}

#[tauri::command]
pub fn save_app_config(app: tauri::AppHandle, mut config: AppConfig) -> Result<AppConfig, String> {
    config.global_proxy = validate_proxy(&config.global_proxy)?;
    config.antigravity.path = config.antigravity.path.trim().to_string();
    config.antigravity.args = config.antigravity.args.trim().to_string();
    config.codex.path = config.codex.path.trim().to_string();
    config.codex.args = config.codex.args.trim().to_string();
    config.qoder.path = config.qoder.path.trim().to_string();
    config.qoder.args = config.qoder.args.trim().to_string();
    config.workbuddy.path = config.workbuddy.path.trim().to_string();
    config.workbuddy.args = config.workbuddy.args.trim().to_string();
    config.colab.path = config.colab.path.trim().to_string();
    config.colab.args = config.colab.args.trim().to_string();
    crate::autostart::sync(config.autostart)?;
    crate::tray::sync(&app, config.tray_enabled)?;
    store::save_config(&config)?;
    Ok(config)
}

// ---------------------------------------------------------------------------
// 切号后启动 / 重启客户端
// ---------------------------------------------------------------------------

pub fn split_launch_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;

    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
            }
            Some(_) => {
                current.push(ch);
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_token = true;
            }
            None if ch.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            None => {
                current.push(ch);
                in_token = true;
            }
        }
    }
    if in_token {
        args.push(current);
    }
    args
}

fn parse_store_version(name: &str) -> Vec<u64> {
    // OpenAI.Codex_26.1209.2770.0_x64__... -> [26, 1209, 2770, 0]
    let after_prefix = name.split('_').nth(1).unwrap_or("");
    after_prefix
        .split('.')
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn find_windows_apps_codex() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let winapps = PathBuf::from(pf).join("WindowsApps");
        if let Ok(entries) = std::fs::read_dir(winapps) {
            let mut pkgs: Vec<(Vec<u64>, String, PathBuf)> = entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("OpenAI.Codex_") {
                        Some((parse_store_version(&name), name, entry.path()))
                    } else {
                        None
                    }
                })
                .collect();
            pkgs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            for (_, _, pkg_path) in pkgs {
                let app_dir = pkg_path.join("app");
                paths.push(app_dir.join("ChatGPT.exe"));
                paths.push(app_dir.join("Codex.exe"));
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            PathBuf::from(local)
                .join("Microsoft")
                .join("WindowsApps")
                .join("Codex.exe"),
        );
    }
    paths
}

fn client_executables(platform: Platform) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);

    match platform {
        Platform::Antigravity => {
            if let Some(local) = &local {
                paths.push(local.join("Programs").join("Antigravity").join("Antigravity.exe"));
                paths.push(
                    local
                        .join("Programs")
                        .join("Antigravity IDE")
                        .join("Antigravity IDE.exe"),
                );
            }
            if let Some(pf) = &pf {
                paths.push(pf.join("Antigravity").join("Antigravity.exe"));
            }
        }
        Platform::Codex => {
            paths.extend(find_windows_apps_codex());
            if let Some(local) = &local {
                paths.push(local.join("Programs").join("Codex").join("Codex.exe"));
                paths.push(local.join("Programs").join("OpenAI Codex").join("Codex.exe"));
            }
            if let Some(pf) = &pf {
                paths.push(pf.join("Codex").join("Codex.exe"));
            }
        }
        Platform::Qoder => {
            if let Some(local) = &local {
                paths.push(local.join("Programs").join("Qoder").join("Qoder.exe"));
                paths.push(local.join("Programs").join("Qoder CN").join("Qoder CN.exe"));
            }
            if let Some(pf) = &pf {
                paths.push(pf.join("Qoder").join("Qoder.exe"));
            }
        }
        Platform::Workbuddy => {
            paths.extend(workbuddy::find_executables());
        }
        Platform::Colab => {}
    }
    paths
}

fn client_images(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Antigravity => &["Antigravity.exe", "Antigravity IDE.exe"],
        Platform::Codex => &["Codex.exe"],
        Platform::Qoder => &["Qoder.exe", "Qoder CN.exe", "qodercli.exe", "qoderclicn.exe"],
        Platform::Workbuddy => &["WorkBuddy.exe", "WorkBuddy-app.exe"],
        Platform::Colab => &["colab.exe"],
    }
}

#[cfg(windows)]
fn hidden_cmd(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(windows)]
fn tasklist_contains(image: &str) -> bool {
    let Ok(output) = hidden_cmd("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH"])
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout)
        .to_ascii_lowercase()
        .contains(&image.to_ascii_lowercase())
}

#[cfg(windows)]
fn find_store_codex_chatgpt_pids() -> Vec<String> {
    if !tasklist_contains("ChatGPT.exe") {
        return Vec::new();
    }
    let Ok(output) = hidden_cmd("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-CimInstance Win32_Process -Filter \"Name='ChatGPT.exe'\" | Where-Object { $_.ExecutablePath -like '*OpenAI.Codex*' } | ForEach-Object { $_.ProcessId }",
        ])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

#[cfg(windows)]
fn stop_running_client(platform: Platform) {
    let mut killed = false;
    for image in client_images(platform) {
        if tasklist_contains(image) {
            let _ = hidden_cmd("taskkill")
                .args(["/F", "/T", "/IM", image])
                .output();
            killed = true;
        }
    }
    if platform == Platform::Codex {
        for pid in find_store_codex_chatgpt_pids() {
            let _ = hidden_cmd("taskkill")
                .args(["/F", "/T", "/PID", &pid])
                .output();
            killed = true;
        }
    }
    if killed {
        std::thread::sleep(Duration::from_millis(900));
    }
}

#[cfg(not(windows))]
fn stop_running_client(_platform: Platform) {}

fn prepare_launch(platform: Platform) -> Result<(Option<PathBuf>, Vec<String>), String> {
    let cfg = store::load_config();
    let launch_cfg = match platform {
        Platform::Antigravity => &cfg.antigravity,
        Platform::Codex => &cfg.codex,
        Platform::Qoder => &cfg.qoder,
        Platform::Workbuddy => &cfg.workbuddy,
        Platform::Colab => &cfg.colab,
    };

    let custom_path = launch_cfg.path.trim();
    let exe = if !custom_path.is_empty() {
        let p = PathBuf::from(custom_path);
        if !p.is_file() {
            return Err(format!("配置的启动路径不存在: {custom_path}"));
        }
        Some(p)
    } else {
        client_executables(platform).into_iter().find(|p| p.is_file())
    };

    let args = resolve_launch_args(platform, &launch_cfg.args);
    Ok((exe, args))
}

fn spawn_client(exe: &std::path::Path, args: &[String]) -> Result<(), String> {
    let mut cmd = std::process::Command::new(exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    cmd.args(args)
        .spawn()
        .map_err(|e| format!("启动客户端失败: {e}"))?;
    Ok(())
}

fn has_remote_debugging_port(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "--remote-debugging-port" || a.starts_with("--remote-debugging-port="))
}

fn has_agy_capsule() -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let gemini = home.join(".gemini");
    [
        gemini.join("config").join("plugins").join("agy-capsule"),
        gemini.join("antigravity").join("plugin_data").join("agy-capsule"),
        gemini.join("config").join("agy-capsule"),
    ]
    .iter()
    .any(|p| p.exists())
}

#[cfg(windows)]
fn read_antigravity_shortcut_args() -> Vec<String> {
    let script = concat!(
        "$shell = New-Object -ComObject WScript.Shell; ",
        "$dirs = @(",
        "(Join-Path $env:APPDATA 'Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar'), ",
        "[Environment]::GetFolderPath('Desktop'), ",
        "[Environment]::GetFolderPath('CommonDesktopDirectory'), ",
        "[Environment]::GetFolderPath('StartMenu')",
        "); ",
        "foreach ($d in $dirs) { ",
        "if (-not $d -or -not (Test-Path -LiteralPath $d)) { continue }; ",
        "$arg = Get-ChildItem -LiteralPath $d -Recurse -Filter '*.lnk' -ErrorAction SilentlyContinue | ForEach-Object { ",
        "try { $l = $shell.CreateShortcut($_.FullName) } catch { $null }; ",
        "if ($l -and $l.TargetPath -and ((Split-Path -Leaf $l.TargetPath) -ieq 'Antigravity.exe' -or (Split-Path -Leaf $l.TargetPath) -ieq 'Antigravity IDE.exe') -and $l.Arguments.Trim()) { $l.Arguments.Trim() } ",
        "} | Select-Object -First 1; ",
        "if ($arg) { Write-Output $arg; break } ",
        "}"
    );
    let Ok(output) = hidden_cmd("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
    else {
        return Vec::new();
    };
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    split_launch_args(&raw)
}

#[cfg(not(windows))]
fn read_antigravity_shortcut_args() -> Vec<String> {
    Vec::new()
}

fn merge_default_antigravity_args(mut base: Vec<String>, agy_capsule_installed: bool) -> Vec<String> {
    if agy_capsule_installed && !has_remote_debugging_port(&base) {
        base.push("--remote-debugging-port=0".to_string());
    }
    base
}

fn resolve_launch_args(platform: Platform, raw: &str) -> Vec<String> {
    let args = split_launch_args(raw);
    if platform != Platform::Antigravity || !args.is_empty() {
        return args;
    }
    merge_default_antigravity_args(read_antigravity_shortcut_args(), has_agy_capsule())
}

#[tauri::command]
pub async fn get_token_stats(
    days: u32,
    force_refresh: Option<bool>,
) -> Result<stats::TokenStatsResponse, String> {
    let force = force_refresh.unwrap_or(false);
    tokio::task::spawn_blocking(move || stats::collect_token_stats(days, force))
        .await
        .map_err(|e| format!("统计任务异常: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_handles_quotes_and_spaces() {
        let parsed = split_launch_args(
            "--proxy-server=socks5://127.0.0.1:15555 --user-data-dir=\"C:\\My Path\\AG\" --remote-debugging-port=5960",
        );
        assert_eq!(
            parsed,
            vec![
                "--proxy-server=socks5://127.0.0.1:15555",
                "--user-data-dir=C:\\My Path\\AG",
                "--remote-debugging-port=5960",
            ]
        );
        assert!(split_launch_args("   ").is_empty());
    }

    #[test]
    fn normalize_proxy_adds_http_scheme_when_missing() {
        assert_eq!(normalize_proxy(""), "");
        assert_eq!(normalize_proxy("127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(
            normalize_proxy("socks5://127.0.0.1:15555"),
            "socks5://127.0.0.1:15555"
        );
    }

    #[test]
    fn default_antigravity_args_preserve_and_add_cdp_port_for_agy_capsule() {
        let with_proxy = vec!["--proxy-server=socks5://127.0.0.1:15555".to_string()];
        assert_eq!(
            merge_default_antigravity_args(with_proxy.clone(), true),
            vec![
                "--proxy-server=socks5://127.0.0.1:15555",
                "--remote-debugging-port=0"
            ]
        );
        let already_cdp = vec![
            "--proxy-server=socks5://127.0.0.1:15555".to_string(),
            "--remote-debugging-port=5960".to_string(),
        ];
        assert_eq!(
            merge_default_antigravity_args(already_cdp.clone(), true),
            already_cdp
        );
        assert_eq!(merge_default_antigravity_args(with_proxy.clone(), false), with_proxy);
    }
}
