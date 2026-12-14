//! 前后端共享的数据契约（camelCase，与 src/types.ts 一一对应）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Antigravity,
    Codex,
    Qoder,
    Workbuddy,
    Colab,
}

impl Platform {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "antigravity" => Ok(Platform::Antigravity),
            "codex" => Ok(Platform::Codex),
            "qoder" => Ok(Platform::Qoder),
            "workbuddy" | "wb" => Ok(Platform::Workbuddy),
            "colab" | "google-colab" => Ok(Platform::Colab),
            other => Err(format!("不支持的平台: {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Antigravity => "antigravity",
            Platform::Codex => "codex",
            Platform::Qoder => "qoder",
            Platform::Workbuddy => "workbuddy",
            Platform::Colab => "colab",
        }
    }

    pub fn default_plan(self) -> &'static str {
        match self {
            Platform::Antigravity => "Antigravity",
            Platform::Codex => "ChatGPT",
            Platform::Qoder => "Free",
            Platform::Workbuddy => "Free",
            Platform::Colab => "Free",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColabRuntime {
    pub account_id: String,
    pub email: String,
    pub endpoint: String,
    pub accelerator: String,
    pub variant: String,
    pub shape: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColabAssignResult {
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<ColabRuntime>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColabKeepaliveResult {
    pub alive: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<ColabRuntime>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckinResult {
    pub accounts: Vec<Account>,
    pub already_checked_in: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streak_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reward_points: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    pub id: String,
    pub label: String,
    pub remaining: Option<i64>,
    pub reset_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelQuota {
    pub id: String,
    pub name: String,
    pub remaining: Option<i64>,
    pub reset_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub platform: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    pub plan: String,
    pub status: String,
    pub is_current: bool,
    pub quotas: Vec<QuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelQuota>>,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchResult {
    pub accounts: Vec<Account>,
    pub launched: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CockpitImportResult {
    pub accounts: Vec<Account>,
    pub imported: usize,
    pub skipped: usize,
}

/// accounts/<platform>/<email>/meta.json
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeta {
    pub email: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub proxy: Option<String>,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformLaunchConfig {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub args: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub global_proxy: String,
    #[serde(default)]
    pub tray_enabled: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub antigravity: PlatformLaunchConfig,
    #[serde(default)]
    pub codex: PlatformLaunchConfig,
    #[serde(default)]
    pub qoder: PlatformLaunchConfig,
    #[serde(default)]
    pub workbuddy: PlatformLaunchConfig,
    #[serde(default)]
    pub colab: PlatformLaunchConfig,
}

pub const MIN_WINDOW_WIDTH: f64 = 340.0;
pub const MIN_WINDOW_HEIGHT: f64 = 420.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub maximized: bool,
}

impl WindowState {
    pub fn normalized(&self) -> Option<Self> {
        if !self.width.is_finite() || !self.height.is_finite() {
            return None;
        }
        if self.width < MIN_WINDOW_WIDTH || self.height < MIN_WINDOW_HEIGHT {
            return None;
        }
        Some(Self {
            width: self.width.round(),
            height: self.height.round(),
            maximized: self.maximized,
        })
    }
}

/// accounts/<platform>/<email>/quota.json
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaState {
    #[serde(default)]
    pub plan: String,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub quotas: Vec<QuotaWindow>,
    #[serde(default)]
    pub models: Option<Vec<ModelQuota>>,
    #[serde(default)]
    pub synced_at: i64,
}

impl Default for QuotaState {
    fn default() -> Self {
        Self {
            plan: String::new(),
            status: default_status(),
            quotas: Vec::new(),
            models: None,
            synced_at: 0,
        }
    }
}

fn default_status() -> String {
    "ok".to_string()
}

pub fn account_id(platform: Platform, email: &str) -> String {
    format!("{}:{email}", platform.as_str())
}

pub fn parse_account_id(id: &str) -> Result<(Platform, String), String> {
    let Some((prefix, email)) = id.split_once(':') else {
        return Err(format!("无效的账号 ID: {id}"));
    };
    let platform = Platform::parse(prefix)?;
    let email = email.trim();
    if email.is_empty() {
        return Err(format!("无效的账号 ID: {id}"));
    }
    Ok((platform, email.to_string()))
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_account_ids() {
        assert_eq!(
            parse_account_id("codex:user@example.com").unwrap(),
            (Platform::Codex, "user@example.com".to_string())
        );
        assert_eq!(
            parse_account_id("antigravity:a@b.com").unwrap(),
            (Platform::Antigravity, "a@b.com".to_string())
        );
        assert_eq!(
            parse_account_id("qoder:q@b.com").unwrap(),
            (Platform::Qoder, "q@b.com".to_string())
        );
        assert_eq!(
            parse_account_id("workbuddy:wb-user").unwrap(),
            (Platform::Workbuddy, "wb-user".to_string())
        );
        assert!(parse_account_id("unknown:a@b.com").is_err());
        assert!(parse_account_id("codex:").is_err());
        assert!(parse_account_id("no-prefix").is_err());
    }

    #[test]
    fn normalize_window_state() {
        assert!(WindowState {
            width: 0.0,
            height: 0.0,
            maximized: false,
        }
        .normalized()
        .is_none());
        assert!(WindowState {
            width: 200.0,
            height: 500.0,
            maximized: false,
        }
        .normalized()
        .is_none());
        assert_eq!(
            WindowState {
                width: 812.4,
                height: 540.6,
                maximized: true,
            }
            .normalized(),
            Some(WindowState {
                width: 812.0,
                height: 541.0,
                maximized: true,
            })
        );
    }
}
