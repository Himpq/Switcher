//! 账号本地存储：`~/.switcher/accounts/<platform>/<email>/`
//!   credential.json  原样保存的凭据 JSON（全字段）
//!   meta.json        备注 / 头像
//!   quota.json       最近一次拉到的配额与档位

use serde_json::Value;
use std::path::PathBuf;

use crate::model::{
    self, Account, AccountMeta, AppConfig, Platform, QuotaState, WindowState,
};
use crate::util;

fn switcher_dir() -> Result<PathBuf, String> {
    Ok(dirs::home_dir()
        .ok_or_else(|| "无法获取用户主目录".to_string())?
        .join(".switcher"))
}

pub fn config_path() -> Result<PathBuf, String> {
    Ok(switcher_dir()?.join("config.json"))
}

pub fn window_path() -> Result<PathBuf, String> {
    Ok(switcher_dir()?.join("window.json"))
}

pub fn instance_path() -> Result<PathBuf, String> {
    Ok(switcher_dir()?.join("instance.json"))
}

pub fn load_config() -> AppConfig {
    let Ok(path) = config_path() else {
        return AppConfig::default();
    };
    let Some(value) = util::read_json(&path) else {
        return AppConfig::default();
    };
    serde_json::from_value(value).unwrap_or_default()
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let value = serde_json::to_value(cfg).map_err(|e| e.to_string())?;
    util::write_json_atomic(&config_path()?, &value)
}

pub fn load_window_state() -> Option<WindowState> {
    let path = window_path().ok()?;
    let value = util::read_json(&path)?;
    serde_json::from_value::<WindowState>(value).ok()?.normalized()
}

pub fn save_window_state(state: &WindowState) -> Result<(), String> {
    let Some(clean) = state.normalized() else {
        return Ok(());
    };
    let value = serde_json::to_value(&clean).map_err(|e| e.to_string())?;
    util::write_json_atomic(&window_path()?, &value)
}

pub fn root(platform: Platform) -> Result<PathBuf, String> {
    Ok(switcher_dir()?
        .join("accounts")
        .join(platform.as_str()))
}

pub fn account_dir(platform: Platform, email: &str) -> Result<PathBuf, String> {
    Ok(root(platform)?.join(sanitize(email)))
}

fn sanitize(email: &str) -> String {
    email
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect()
}

pub fn credential_path(platform: Platform, email: &str) -> Result<PathBuf, String> {
    Ok(account_dir(platform, email)?.join("credential.json"))
}

fn meta_path(platform: Platform, email: &str) -> Result<PathBuf, String> {
    Ok(account_dir(platform, email)?.join("meta.json"))
}

fn quota_path(platform: Platform, email: &str) -> Result<PathBuf, String> {
    Ok(account_dir(platform, email)?.join("quota.json"))
}

pub fn load_credential(platform: Platform, email: &str) -> Option<Value> {
    util::read_json(&credential_path(platform, email).ok()?)
}

pub fn save_credential(platform: Platform, email: &str, credential: &Value) -> Result<(), String> {
    util::write_json_atomic(&credential_path(platform, email)?, credential)
}

pub fn load_meta(platform: Platform, email: &str) -> Option<AccountMeta> {
    let value = util::read_json(&meta_path(platform, email).ok()?)?;
    serde_json::from_value(value).ok()
}

pub fn save_meta(platform: Platform, email: &str, meta: &AccountMeta) -> Result<(), String> {
    let value = serde_json::to_value(meta).map_err(|e| e.to_string())?;
    util::write_json_atomic(&meta_path(platform, email)?, &value)
}

pub fn load_quota(platform: Platform, email: &str) -> Option<QuotaState> {
    let value = util::read_json(&quota_path(platform, email).ok()?)?;
    serde_json::from_value(value).ok()
}

pub fn save_quota(platform: Platform, email: &str, quota: &QuotaState) -> Result<(), String> {
    let value = serde_json::to_value(quota).map_err(|e| e.to_string())?;
    util::write_json_atomic(&quota_path(platform, email)?, &value)
}

pub fn remove_account(platform: Platform, email: &str) -> Result<(), String> {
    let dir = account_dir(platform, email)?;
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删除账号目录失败: {e}"))?;
    }
    Ok(())
}

/// 目录里某个平台所有账号的邮箱。
pub fn list_emails(platform: Platform) -> Vec<String> {
    let Ok(root) = root(platform) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };

    let mut emails: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let meta = util::read_json(&entry.path().join("meta.json"))?;
            let meta: AccountMeta = serde_json::from_value(meta).ok()?;
            Some(meta.email)
        })
        .collect();
    emails.sort_by_key(|email| email.to_ascii_lowercase());
    emails
}

/// 组装成前端要的 Account。
pub fn build_account(
    platform: Platform,
    email: &str,
    current_email: Option<&str>,
) -> Option<Account> {
    let mut meta = load_meta(platform, email)?;
    if meta.email.trim().is_empty() {
        meta.email = email.to_string();
    }
    let quota = load_quota(platform, email).unwrap_or_default();

    Some(Account {
        id: model::account_id(platform, &meta.email),
        platform: platform.as_str().to_string(),
        email: meta.email.clone(),
        avatar: meta.avatar.filter(|s| !s.trim().is_empty()),
        alias: meta.alias.filter(|s| !s.trim().is_empty()),
        proxy: meta.proxy.filter(|s| !s.trim().is_empty()),
        plan: if quota.plan.trim().is_empty() {
            platform.default_plan().to_string()
        } else {
            quota.plan
        },
        status: if quota.status.trim().is_empty() {
            "ok".to_string()
        } else {
            quota.status
        },
        is_current: current_email
            .map(|cur| cur.eq_ignore_ascii_case(&meta.email))
            .unwrap_or(false),
        quotas: quota.quotas,
        models: quota.models,
        synced_at: quota.synced_at,
    })
}

pub fn load_platform(platform: Platform, current_email: Option<&str>) -> Vec<Account> {
    list_emails(platform)
        .iter()
        .filter_map(|email| build_account(platform, email, current_email))
        .collect()
}

pub fn load_all(currents: &[(Platform, Option<&str>)]) -> Vec<Account> {
    let mut all = Vec::new();
    for (platform, cur) in currents {
        all.extend(load_platform(*platform, *cur));
    }
    all
}
