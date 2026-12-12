//! Cloud Code 配额接口。
//!
//! base `https://cloudcode-pa.googleapis.com`
//!   POST v1internal:loadCodeAssist         → 订阅档位 / 项目
//!   POST v1internal:retrieveUserQuotaSummary → 5h / weekly 分桶
//!   POST v1internal:fetchAvailableModels   → 分模型额度
//!
//! UA 必须伪装成 Antigravity 客户端，否则网关不认。

use reqwest::StatusCode;
use serde_json::{json, Value};
use std::collections::BTreeMap;

use crate::model::{ModelQuota, QuotaWindow};

const BASE: &str = "https://cloudcode-pa.googleapis.com";
const USER_AGENT: &str =
    "antigravity/2.36.0 (aidev_client; os_type=windows; arch=amd64; cl=1003475615)";
const IDE_VERSION: &str = "2.36.0";

#[derive(Debug)]
pub enum ApiError {
    Unauthorized(String),
    Forbidden(String),
    Other(String),
}

impl ApiError {
    pub fn into_message(self) -> String {
        match self {
            ApiError::Unauthorized(m) | ApiError::Forbidden(m) | ApiError::Other(m) => m,
        }
    }
}

fn platform_name() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "WINDOWS_AMD64",
        ("windows", "aarch64") => "WINDOWS_ARM64",
        ("macos", "x86_64") => "DARWIN_AMD64",
        ("macos", "aarch64") => "DARWIN_ARM64",
        ("linux", "x86_64") => "LINUX_AMD64",
        ("linux", "aarch64") => "LINUX_ARM64",
        _ => "PLATFORM_UNSPECIFIED",
    }
}

fn metadata() -> Value {
    json!({
        "ideName": "antigravity",
        "ideType": "ANTIGRAVITY",
        "ideVersion": IDE_VERSION,
        "pluginVersion": IDE_VERSION,
        "platform": platform_name(),
        "updateChannel": "stable",
        "pluginType": "GEMINI",
    })
}

fn post(client: &reqwest::Client, token: &str, path: &str, body: &Value) -> reqwest::RequestBuilder {
    client
        .post(format!("{BASE}/{path}"))
        .bearer_auth(token)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header("x-goog-api-client", "gl-node/22.0.0")
        .header(reqwest::header::ACCEPT, "*/*")
        .json(body)
}

async fn send_json(res: reqwest::Response) -> Result<Value, ApiError> {
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let msg = format!("{} {}", status, text.chars().take(300).collect::<String>());
        return match status {
            StatusCode::UNAUTHORIZED => Err(ApiError::Unauthorized(msg)),
            StatusCode::FORBIDDEN | StatusCode::PAYMENT_REQUIRED => Err(ApiError::Forbidden(msg)),
            _ => Err(ApiError::Other(msg)),
        };
    }
    serde_json::from_str::<Value>(&text)
        .map_err(|e| ApiError::Other(format!("响应解析失败: {e}")))
}

struct PlanInfo {
    plan: String,
    is_free_tier: bool,
    project: Option<String>,
}

fn extract_project(value: &Value) -> Option<String> {
    let raw = value.get("cloudaicompanionProject")?;
    raw.as_str()
        .or_else(|| raw.get("id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn project_body(project: Option<&str>) -> Value {
    match project {
        Some(p) if !p.trim().is_empty() => json!({ "project": p.trim() }),
        _ => json!({}),
    }
}

async fn load_plan(client: &reqwest::Client, token: &str) -> Result<PlanInfo, ApiError> {
    let body = json!({
        "metadata": metadata(),
        "mode": "FULL_ELIGIBILITY_CHECK",
    });
    let res = post(client, token, "v1internal:loadCodeAssist", &body)
        .send()
        .await
        .map_err(|e| ApiError::Other(format!("loadCodeAssist 请求失败: {e}")))?;
    let value = send_json(res).await?;
    let mut info = pick_plan(&value);
    info.project = extract_project(&value);
    Ok(info)
}

fn pick_plan(value: &Value) -> PlanInfo {
    let name_of = |tier: &Value| -> Option<(String, bool)> {
        let id = tier.get("id").and_then(Value::as_str).unwrap_or("").trim();
        if id.is_empty() {
            return None;
        }
        if id == "free-tier" {
            return Some(("Free".to_string(), true));
        }
        let name = tier
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        Some((name.unwrap_or(id).to_string(), false))
    };

    if let Some(tier) = value.get("paidTier") {
        if let Some((plan, is_free)) = name_of(tier) {
            if !is_free {
                return PlanInfo {
                    plan,
                    is_free_tier: false,
                    project: None,
                };
            }
        }
    }
    if let Some(tier) = value.get("currentTier") {
        if let Some((plan, is_free)) = name_of(tier) {
            return PlanInfo {
                plan,
                is_free_tier: is_free,
                project: None,
            };
        }
        if let Some(name) = tier.get("name").and_then(Value::as_str) {
            let name = name.trim();
            if !name.is_empty() {
                return PlanInfo {
                    plan: name.to_string(),
                    is_free_tier: false,
                    project: None,
                };
            }
        }
    }
    PlanInfo {
        plan: "Free".to_string(),
        is_free_tier: true,
        project: None,
    }
}

fn parse_time(raw: Option<&Value>) -> Option<i64> {
    let text = raw?.as_str()?.trim();
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// 两个窗口：5 小时 / 每周，优先取 Gemini 分组里的桶（Claude 有单独进度条）。
async fn fetch_windows(
    client: &reqwest::Client,
    token: &str,
    project: Option<&str>,
) -> Result<(Vec<QuotaWindow>, Vec<QuotaWindow>), ApiError> {
    let res = post(
        client,
        token,
        "v1internal:retrieveUserQuotaSummary",
        &project_body(project),
    )
    .send()
    .await
    .map_err(|e| ApiError::Other(format!("retrieveUserQuotaSummary 请求失败: {e}")))?;
    let value = send_json(res).await?;

    let mut five_hour: Option<(f64, Option<i64>)> = None;
    let mut weekly: Option<(f64, Option<i64>)> = None;
    let mut claude_5h: Option<(f64, Option<i64>)> = None;
    let mut claude_wk: Option<(f64, Option<i64>)> = None;

    let groups = value.get("groups").and_then(Value::as_array).cloned().unwrap_or_default();
    for group in groups {
        let group_name = group
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_non_gemini_group = group_name.contains("claude") || group_name.contains("gpt");

        for bucket in group.get("buckets").and_then(Value::as_array).cloned().unwrap_or_default() {
            let bucket_id = bucket
                .get("bucketId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if bucket_id.starts_with("3p-") {
                // Claude / GPT 分组：真实额度在这里（fetchAvailableModels 对它们永远返回 100%）。
                if let Some(f) = bucket.get("remainingFraction").and_then(Value::as_f64) {
                    if (0.0..=1.0).contains(&f) {
                        let r = parse_time(bucket.get("resetTime"));
                        if bucket_id.contains("5h") {
                            claude_5h = Some((f, r));
                        } else if bucket_id.contains("week") {
                            claude_wk = Some((f, r));
                        }
                    }
                }
                continue;
            }
            if is_non_gemini_group && !bucket_id.starts_with("gemini") {
                continue;
            }

            let Some(fraction) = bucket.get("remainingFraction").and_then(Value::as_f64) else {
                continue;
            };
            if !(0.0..=1.0).contains(&fraction) {
                continue;
            }
            let window = bucket
                .get("window")
                .and_then(Value::as_str)
                .or_else(|| bucket.get("bucketId").and_then(Value::as_str))
                .unwrap_or("");
            let reset = parse_time(bucket.get("resetTime"));

            let slot = if window.contains("5h") || window.contains("5 h") {
                &mut five_hour
            } else if window.contains("weekly") || window.contains("week") {
                &mut weekly
            } else {
                continue;
            };

            if let Some((best, best_reset)) = slot.as_mut() {
                if fraction < *best {
                    *best = fraction;
                    *best_reset = reset;
                }
            } else {
                *slot = Some((fraction, reset));
            }
        }
    }

    // 5h 窗口几乎没用过时，服务端会返回 “现在 + 5h” 的假重置时间（窗口尚未开始），不展示倒计时。
    let to_window = |id: &str, label: &str, slot: Option<(f64, Option<i64>)>| QuotaWindow {
        id: id.to_string(),
        label: label.to_string(),
        remaining: slot.map(|(fraction, _)| (fraction * 100.0).round() as i64),
        reset_at: slot.and_then(|(fraction, reset)| {
            if id.ends_with("5h") && fraction >= 0.995 { None } else { reset }
        }),
        value_text: None,
    };

    Ok((
        vec![
            to_window("q5h", "5 小时额度", five_hour),
            to_window("qwk", "周额度", weekly),
        ],
        vec![
            to_window("c5h", "5 小时额度", claude_5h),
            to_window("cwk", "周额度", claude_wk),
        ],
    ))
}

/// 分模型额度：按展示名合并（同一模型的 low/medium/high 变体合并成一行，取最小值）。
async fn fetch_models(
    client: &reqwest::Client,
    token: &str,
    project: Option<&str>,
) -> Result<Vec<ModelQuota>, ApiError> {
    let res = post(
        client,
        token,
        "v1internal:fetchAvailableModels",
        &project_body(project),
    )
    .send()
    .await
    .map_err(|e| ApiError::Other(format!("fetchAvailableModels 请求失败: {e}")))?;
    let value = send_json(res).await?;

    let mut merged: BTreeMap<String, ModelQuota> = BTreeMap::new();

    let Some(models) = value.get("models").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };

    for (id, entry) in models {
        let display = entry
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // 没有展示名的多半是内部别名（tiered / sonar），不进列表。
        let Some(display) = display else {
            continue;
        };
        let lower_id = id.to_ascii_lowercase();
        let lower_name = display.to_ascii_lowercase();

        let relevant = lower_id.contains("gemini")
            || lower_id.contains("claude")
            || lower_name.contains("gemini")
            || lower_name.contains("claude")
            || lower_name.contains("gpt");
        if !relevant {
            continue;
        }

        let Some(fraction) = entry
            .get("quotaInfo")
            .and_then(|q| q.get("remainingFraction"))
            .and_then(Value::as_f64)
        else {
            continue;
        };
        if !(0.0..=1.0).contains(&fraction) {
            continue;
        }

        let remaining = (fraction * 100.0).round() as i64;
        let reset_at = parse_time(entry.get("quotaInfo").and_then(|q| q.get("resetTime")));
        // "Claude Opus 5.5 (High)" → "Claude Opus 5.5"，同族变体合并成一行。
        let name = display
            .split('(')
            .next()
            .unwrap_or(display)
            .trim()
            .to_string();
        let key = name.to_ascii_lowercase();

        merged
            .entry(key)
            .and_modify(|existing| {
                if remaining < existing.remaining.unwrap_or(i64::MAX) {
                    existing.remaining = Some(remaining);
                    existing.id = id.clone();
                }
                if let (Some(new), Some(old)) = (reset_at, existing.reset_at) {
                    existing.reset_at = Some(old.min(new));
                } else if existing.reset_at.is_none() {
                    existing.reset_at = reset_at;
                }
            })
            .or_insert(ModelQuota {
                id: id.clone(),
                name,
                remaining: Some(remaining),
                reset_at,
            });
    }

    Ok(merged.into_values().collect())
}

pub struct Snapshot {
    pub plan: String,
    pub quotas: Vec<QuotaWindow>,
    pub models: Option<Vec<ModelQuota>>,
    pub no_plan: bool,
}

fn is_gemini_model(m: &ModelQuota) -> bool {
    let id = m.id.to_ascii_lowercase();
    let name = m.name.to_ascii_lowercase();
    id.contains("gemini") || name.contains("gemini") || name.contains("nano banana")
}

fn derive_windows_from_models(models: &[ModelQuota], now_ms: i64) -> Vec<QuotaWindow> {
    const DAY_MS: i64 = 24 * 3600 * 1000;
    let mut five_hour: Option<(i64, Option<i64>)> = None;
    let mut weekly: Option<(i64, Option<i64>)> = None;

    let update_slot = |slot: &mut Option<(i64, Option<i64>)>, rem: i64, reset_at: Option<i64>| {
        if let Some((best_rem, best_reset)) = slot.as_mut() {
            if rem < *best_rem {
                *best_rem = rem;
                *best_reset = reset_at;
            } else if rem == *best_rem {
                if let (Some(new_r), Some(old_r)) = (reset_at, *best_reset) {
                    *best_reset = Some(old_r.min(new_r));
                } else if best_reset.is_none() {
                    *best_reset = reset_at;
                }
            }
        } else {
            *slot = Some((rem, reset_at));
        }
    };

    for m in models.iter().filter(|m| is_gemini_model(m)) {
        let Some(rem) = m.remaining else {
            continue;
        };
        match m.reset_at {
            Some(reset) if reset - now_ms <= DAY_MS => update_slot(&mut five_hour, rem, Some(reset)),
            Some(reset) => update_slot(&mut weekly, rem, Some(reset)),
            None => {}
        }
    }

    let to_window = |id: &str, label: &str, slot: Option<(i64, Option<i64>)>| QuotaWindow {
        id: id.to_string(),
        label: label.to_string(),
        remaining: slot.map(|(rem, _)| rem),
        reset_at: slot.and_then(|(_, reset)| reset),
        value_text: None,
    };

    vec![
        to_window("q5h", "5 小时额度", five_hour),
        to_window("qwk", "周额度", weekly),
    ]
}

/// Claude/GPT 模型的真实额度取 3p 桶：5h 与周额度里更紧的那个。
fn apply_claude_windows(models: &mut [ModelQuota], claude: &[QuotaWindow]) {
    let tight = claude
        .iter()
        .filter_map(|w| w.remaining.map(|r| (r, w.reset_at)))
        .min_by_key(|(r, _)| *r);
    let Some((rem, reset)) = tight else { return };
    for m in models.iter_mut().filter(|m| !is_gemini_model(m)) {
        m.remaining = Some(rem);
        m.reset_at = reset;
    }
}

fn fill_missing_windows(mut primary: Vec<QuotaWindow>, fallback: &[QuotaWindow]) -> Vec<QuotaWindow> {
    for win in &mut primary {
        if win.remaining.is_none() {
            if let Some(fb) = fallback.iter().find(|f| f.id == win.id && f.remaining.is_some()) {
                win.remaining = fb.remaining;
                win.reset_at = fb.reset_at;
            }
        }
    }
    primary
}

fn finalize_windows(mut windows: Vec<QuotaWindow>, is_free_tier: bool) -> Vec<QuotaWindow> {
    if is_free_tier {
        windows.retain(|w| w.remaining.is_some());
    }
    windows
}

pub async fn fetch_all(client: &reqwest::Client, token: &str) -> Result<Snapshot, ApiError> {
    let plan_info = match load_plan(client, token).await {
        Ok(info) => info,
        Err(ApiError::Unauthorized(m)) => return Err(ApiError::Unauthorized(m)),
        Err(_) => PlanInfo {
            plan: String::new(),
            is_free_tier: false,
            project: None,
        },
    };
    let project = plan_info.project.as_deref();

    let mut models = fetch_models(client, token, project)
        .await
        .ok()
        .filter(|m| !m.is_empty());

    let fallback_quotas = models
        .as_deref()
        .map(|list| derive_windows_from_models(list, crate::model::now_ms()))
        .filter(|q| q.iter().any(|w| w.remaining.is_some()));

    let resolved_plan = if plan_info.plan.is_empty() {
        "Free".to_string()
    } else {
        plan_info.plan.clone()
    };

    match fetch_windows(client, token, project).await {
        Ok((quotas, claude)) => {
            if !plan_info.is_free_tier {
                if let Some(list) = models.as_mut() {
                    apply_claude_windows(list, &claude);
                }
            }
            let merged = match &fallback_quotas {
                Some(fb) => fill_missing_windows(quotas, fb),
                None => quotas,
            };
            let final_quotas = finalize_windows(merged, plan_info.is_free_tier);
            let has_windows = final_quotas.iter().any(|q| q.remaining.is_some());
            if !has_windows && plan_info.is_free_tier {
                return Ok(Snapshot {
                    plan: resolved_plan,
                    quotas: Vec::new(),
                    models,
                    no_plan: true,
                });
            }
            Ok(Snapshot {
                plan: resolved_plan,
                quotas: final_quotas,
                models,
                no_plan: false,
            })
        }
        Err(ApiError::Forbidden(_)) => {
            if let Some(quotas) = fallback_quotas {
                return Ok(Snapshot {
                    plan: resolved_plan,
                    quotas: finalize_windows(quotas, plan_info.is_free_tier),
                    models,
                    no_plan: false,
                });
            }
            Ok(Snapshot {
                plan: resolved_plan,
                quotas: Vec::new(),
                models,
                no_plan: true,
            })
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_free_tier_windows_from_models() {
        let now = 1_700_000_000_000i64;
        let models = vec![
            ModelQuota {
                id: "gemini-3-flash".into(),
                name: "Gemini 3 Flash".into(),
                remaining: Some(85),
                reset_at: Some(now + 5 * 3600 * 1000),
            },
            ModelQuota {
                id: "gemini-3.1-flash-lite".into(),
                name: "Gemini 3.1 Flash Lite".into(),
                remaining: Some(100),
                reset_at: Some(now + 5 * 3600 * 1000),
            },
            ModelQuota {
                id: "gemini-4-hydrogen".into(),
                name: "Gemini 4 Hydrogen".into(),
                remaining: Some(60),
                reset_at: Some(now + 7 * 24 * 3600 * 1000),
            },
        ];

        let windows = derive_windows_from_models(&models, now);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].id, "q5h");
        assert_eq!(windows[0].remaining, Some(85));
        assert_eq!(windows[0].reset_at, Some(now + 5 * 3600 * 1000));
        assert_eq!(windows[1].id, "qwk");
        assert_eq!(windows[1].remaining, Some(60));
        assert_eq!(windows[1].reset_at, Some(now + 7 * 24 * 3600 * 1000));
    }
}
