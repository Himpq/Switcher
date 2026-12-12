//! 轻量级本地 Token 用量统计（按需扫描，不做后台轮询）：
//! - Codex：按日期目录扫描 `~/.codex/sessions/YYYY/MM/DD/*.jsonl` 里的 `token_count` 事件。
//! - Antigravity：通过 Windows 自带 `winsqlite3.dll` 只读扫描近 N 天修改过的
//!   `~/.gemini/antigravity/conversations/*.db`，提取 `steps.metadata` / `gen_metadata` protobuf 用量。
//! - 本地维护增量文件缓存 `~/.switcher/token_cache_v1.json`，未变动文件直接命中缓存。

use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

const CACHE_VERSION: u32 = 2;
const CACHE_RETENTION_DAYS: i64 = 35;
const MAX_POSITIVE_INT64: u64 = 0x7fff_ffff_ffff_ffff;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub cache_savings_usd: f64,
    pub turns: u64,
}

impl TokenTotals {
    fn add_bucket(&mut self, b: &FileBucket) {
        self.input_tokens = self.input_tokens.saturating_add(b.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(b.output_tokens);
        self.thinking_tokens = self.thinking_tokens.saturating_add(b.thinking_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(b.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(b.cache_write_tokens);
        self.total_tokens = self.total_tokens.saturating_add(b.total_tokens);
        self.turns = self.turns.saturating_add(b.turns);
        let (cost, save) = estimate_cost_usd(&b.platform, &b.model_id, b);
        self.cost_usd += cost;
        self.cache_savings_usd += save;
    }

    fn round_costs(&mut self) {
        self.cost_usd = round2(self.cost_usd);
        self.cache_savings_usd = round2(self.cache_savings_usd);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformStats {
    pub platform: String,
    pub label: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub cache_savings_usd: f64,
    pub turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyStats {
    pub date: String,
    pub codex_tokens: u64,
    pub antigravity_tokens: u64,
    pub total_tokens: u64,
    pub codex_cost_usd: f64,
    pub antigravity_cost_usd: f64,
    pub cost_usd: f64,
    pub codex_turns: u64,
    pub antigravity_turns: u64,
    pub turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStats {
    pub platform: String,
    pub model_id: String,
    pub model_name: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenStatsResponse {
    pub days: u32,
    pub totals: TokenTotals,
    pub by_platform: Vec<PlatformStats>,
    pub daily: Vec<DailyStats>,
    pub by_model: Vec<ModelStats>,
    pub scanned_at: i64,
    pub cache_hits: usize,
    pub parsed_files: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileFingerprint {
    size: u64,
    mtime_ms: i64,
    wal_size: u64,
    wal_mtime_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileBucket {
    date: String,
    platform: String,
    model_id: String,
    input_tokens: u64,
    output_tokens: u64,
    thinking_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    total_tokens: u64,
    turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedFileEntry {
    fp: FileFingerprint,
    max_date: String,
    buckets: Vec<FileBucket>,
    #[serde(default)]
    msg_hashes: Vec<(u64, u64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenCacheFile {
    version: u32,
    files: HashMap<String, CachedFileEntry>,
}

impl Default for TokenCacheFile {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            files: HashMap::new(),
        }
    }
}

#[inline]
fn round2(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        0.0
    } else {
        (v * 100.0).round() / 100.0
    }
}

fn cache_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "无法定位用户主目录".to_string())?;
    Ok(home.join(".switcher").join("token_cache_v2.json"))
}

fn load_cache() -> TokenCacheFile {
    let Ok(path) = cache_path() else {
        return TokenCacheFile::default();
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return TokenCacheFile::default();
    };
    let Ok(parsed) = serde_json::from_str::<TokenCacheFile>(&raw) else {
        return TokenCacheFile::default();
    };
    if parsed.version != CACHE_VERSION {
        return TokenCacheFile::default();
    }
    parsed
}

fn save_cache(cache: &TokenCacheFile) {
    let Ok(path) = cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(cache) {
        let _ = fs::write(path, bytes);
    }
}

fn mtime_ms(meta: &Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn fingerprint_for(path: &Path, include_wal: bool) -> Option<FileFingerprint> {
    let meta = fs::metadata(path).ok()?;
    let (wal_size, wal_mtime_ms) = if include_wal {
        let mut wal_os = path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_path = PathBuf::from(wal_os);
        fs::metadata(wal_path)
            .ok()
            .map(|m| (m.len(), mtime_ms(&m)))
            .unwrap_or((0, 0))
    } else {
        (0, 0)
    };
    Some(FileFingerprint {
        size: meta.len(),
        mtime_ms: mtime_ms(&meta),
        wal_size,
        wal_mtime_ms,
    })
}

fn local_date_from_rfc3339(raw: &str) -> Option<String> {
    let dt = DateTime::parse_from_rfc3339(raw.trim()).ok()?;
    Some(dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
}

fn local_date_from_ms(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    let dt = DateTime::<Utc>::from_timestamp_millis(ms)?;
    Some(dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
}

// ============================================================================
// 参考单价与模型显示名
// ============================================================================

struct Rate {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

impl Rate {
    const fn new(input: f64, output: f64, cache_read: f64, cache_write: f64) -> Self {
        Self {
            input,
            output,
            cache_read,
            cache_write,
        }
    }
}

fn rate_for(platform: &str, model_id: &str) -> Rate {
    let m = model_id.trim().to_ascii_lowercase();
    if platform == "codex" {
        if m.contains("mini") || m.contains("nano") || m.contains("spark") {
            return Rate::new(0.25, 2.00, 0.025, 0.0);
        }
        if m.contains("pro") {
            return Rate::new(15.00, 60.00, 1.50, 0.0);
        }
        // GPT-5.x / GPT-6.x Codex 默认参考价
        return Rate::new(1.75, 14.00, 0.175, 0.0);
    }

    if m.starts_with("claude-opus-5-5") {
        Rate::new(4.00, 20.00, 0.20, 5.00)
    } else if m.starts_with("claude-opus-4-5") || m.starts_with("claude-opus-4-6") {
        Rate::new(5.00, 25.00, 0.50, 6.25)
    } else if m.starts_with("claude-opus-") {
        Rate::new(4.00, 20.00, 0.20, 5.00)
    } else if m.starts_with("claude-sonnet-5-5") {
        Rate::new(2.00, 10.00, 0.10, 2.50)
    } else if m.starts_with("claude-sonnet-") {
        Rate::new(3.00, 15.00, 0.30, 3.75)
    } else if m.starts_with("claude-haiku-") {
        Rate::new(1.00, 5.00, 0.10, 1.25)
    } else if m.contains("argon") || m.contains("carbon") || m.contains("pro-orchestrator") {
        Rate::new(4.00, 20.00, 0.20, 0.0)
    } else if m.contains("neon") {
        Rate::new(3.00, 15.00, 0.15, 0.0)
    } else if m.contains("hydrogen") || m.contains("flash-worker") {
        Rate::new(1.50, 7.50, 0.075, 0.0)
    } else if m.contains("3.1-pro") || m.contains("3-pro") {
        Rate::new(2.00, 12.00, 0.20, 2.00)
    } else if m.contains("2.5-pro") {
        Rate::new(1.25, 10.00, 0.125, 1.25)
    } else if m.contains("3.8-flash") {
        Rate::new(0.75, 3.75, 0.075, 0.0)
    } else if m.contains("3.1-flash") || m.contains("3-flash") {
        Rate::new(0.50, 3.00, 0.05, 0.50)
    } else if m.starts_with("gpt-oss-120b") {
        Rate::new(0.15, 0.60, 0.075, 0.15)
    } else {
        Rate::new(0.30, 2.50, 0.03, 0.30)
    }
}

fn estimate_cost_usd(platform: &str, model_id: &str, b: &FileBucket) -> (f64, f64) {
    let r = rate_for(platform, model_id);
    let out = b.output_tokens.saturating_add(b.thinking_tokens) as f64;
    let cost = (b.input_tokens as f64) * r.input / 1_000_000.0
        + out * r.output / 1_000_000.0
        + (b.cache_read_tokens as f64) * r.cache_read / 1_000_000.0
        + (b.cache_write_tokens as f64) * r.cache_write / 1_000_000.0;
    let savings = (b.cache_read_tokens as f64) * (r.input - r.cache_read).max(0.0) / 1_000_000.0;
    (cost, savings)
}

/// 合并同一模型的思考程度 / 层级后缀（-high / -medium / -low / -xhigh / -thinking / -tiered）。
fn canonical_model_id(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return "unknown".to_string();
    }
    loop {
        let trimmed = s
            .strip_suffix("-xhigh")
            .or_else(|| s.strip_suffix("-high"))
            .or_else(|| s.strip_suffix("-medium"))
            .or_else(|| s.strip_suffix("-low"))
            .or_else(|| s.strip_suffix("-thinking"))
            .or_else(|| s.strip_suffix("-tiered"));
        match trimmed {
            Some(next) if !next.is_empty() => s = next.to_string(),
            _ => break,
        }
    }
    s
}

fn format_model_name(model_id: &str) -> String {
    let canonical = canonical_model_id(model_id);
    if canonical == "unknown" {
        return "未知模型".to_string();
    }
    let parts: Vec<String> = canonical
        .split('-')
        .map(|part| match part {
            "gpt" => "GPT".to_string(),
            "oss" => "OSS".to_string(),
            "codex" => "Codex".to_string(),
            "claude" => "Claude".to_string(),
            "gemini" => "Gemini".to_string(),
            other => {
                let mut ch = other.chars();
                match ch.next() {
                    Some(first) if first.is_ascii_alphabetic() => {
                        first.to_ascii_uppercase().to_string() + ch.as_str()
                    }
                    _ => part.to_string(),
                }
            }
        })
        .collect();

    let mut out = String::new();
    for (idx, p) in parts.iter().enumerate() {
        if idx > 0 {
            let prev_digit = parts[idx - 1].chars().all(|c| c.is_ascii_digit());
            let cur_digit = p.chars().all(|c| c.is_ascii_digit());
            out.push(if prev_digit && cur_digit { '.' } else { ' ' });
        }
        out.push_str(p);
    }
    out
}

// ============================================================================
// Codex JSONL 扫描
// ============================================================================

#[derive(Default, Clone, PartialEq, Eq)]
struct CodexCounters {
    input: u64,
    cached: u64,
    output: u64,
    reasoning: u64,
    total: u64,
}

fn parse_codex_counters(v: Option<&Value>) -> Option<CodexCounters> {
    let obj = v?.as_object()?;
    let input = obj.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cached = obj
        .get("cached_input_tokens")
        .or_else(|| obj.get("cache_read_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = obj.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
    let reasoning = obj
        .get("reasoning_output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total = obj.get("total_tokens").and_then(Value::as_u64).unwrap_or(0);
    if input == 0 && cached == 0 && output == 0 && reasoning == 0 && total == 0 {
        return None;
    }
    Some(CodexCounters {
        input,
        cached,
        output,
        reasoning,
        total,
    })
}

fn parse_codex_jsonl_file(path: &Path) -> Result<Vec<FileBucket>, String> {
    let file = File::open(path).map_err(|e| format!("打开 Codex 日志失败: {e}"))?;
    let is_zst = path.extension().and_then(|s| s.to_str()) == Some("zst");
    let reader: Box<dyn BufRead> = if is_zst {
        let dec = ruzstd::StreamingDecoder::new(file)
            .map_err(|e| format!("解压 Codex .zst 日志失败: {e:?}"))?;
        Box::new(BufReader::new(dec))
    } else {
        Box::new(BufReader::new(file))
    };

    let mut current_model = String::from("codex");
    let mut prev_total: Option<CodexCounters> = None;
    let mut prev_sig: Option<(Option<CodexCounters>, Option<CodexCounters>)> = None;
    let mut agg: HashMap<(String, String), FileBucket> = HashMap::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 先快速过滤，避免反序列化无关的大消息体。
        if !trimmed.contains("\"token_count\"")
            && !trimmed.contains("\"turn_context\"")
            && !trimmed.contains("\"session_meta\"")
        {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = val.get("payload");

        if kind == "session_meta" || kind == "turn_context" {
            if let Some(m) = payload
                .and_then(|p| p.get("model"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                current_model = canonical_model_id(m);
            }
            continue;
        }

        if kind != "event_msg" {
            continue;
        }
        let Some(p) = payload else { continue };
        if p.get("type").and_then(Value::as_str) != Some("token_count") {
            continue;
        }
        let Some(info) = p.get("info") else {
            continue;
        };

        let total = parse_codex_counters(info.get("total_token_usage"));
        let last = parse_codex_counters(info.get("last_token_usage"));
        if total.is_none() && last.is_none() {
            continue;
        }

        let sig = (total.clone(), last.clone());
        if prev_sig.as_ref() == Some(&sig) {
            continue;
        }
        prev_sig = Some(sig);

        let delta = if let Some(l) = last {
            if let Some(t) = &total {
                prev_total = Some(t.clone());
            }
            l
        } else if let Some(t) = total {
            let d = if let Some(prev) = &prev_total {
                CodexCounters {
                    input: t.input.saturating_sub(prev.input),
                    cached: t.cached.saturating_sub(prev.cached),
                    output: t.output.saturating_sub(prev.output),
                    reasoning: t.reasoning.saturating_sub(prev.reasoning),
                    total: t.total.saturating_sub(prev.total),
                }
            } else {
                t.clone()
            };
            prev_total = Some(t);
            d
        } else {
            continue;
        };

        let date = val
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(local_date_from_rfc3339)
            .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());

        let uncached_in = delta.input.saturating_sub(delta.cached);
        let cache_read = delta.cached.min(delta.input);
        let pure_out = delta.output.saturating_sub(delta.reasoning);
        let thinking = delta.reasoning.min(delta.output);
        let turn_total = uncached_in
            .saturating_add(cache_read)
            .saturating_add(pure_out)
            .saturating_add(thinking);
        if turn_total == 0 {
            continue;
        }

        let key = (date.clone(), current_model.clone());
        let entry = agg.entry(key).or_insert_with(|| FileBucket {
            date,
            platform: "codex".to_string(),
            model_id: current_model.clone(),
            input_tokens: 0,
            output_tokens: 0,
            thinking_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 0,
            turns: 0,
        });
        entry.input_tokens = entry.input_tokens.saturating_add(uncached_in);
        entry.cache_read_tokens = entry.cache_read_tokens.saturating_add(cache_read);
        entry.output_tokens = entry.output_tokens.saturating_add(pure_out);
        entry.thinking_tokens = entry.thinking_tokens.saturating_add(thinking);
        entry.total_tokens = entry.total_tokens.saturating_add(turn_total);
        entry.turns = entry.turns.saturating_add(1);
    }

    Ok(agg.into_values().collect())
}

fn is_rollout_file(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")
}

fn collect_codex_files(cutoff_date: NaiveDate) -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let codex_root = home.join(".codex");
    let lookback = cutoff_date - ChronoDuration::days(1);
    let today = Local::now().date_naive();
    let mut files = Vec::new();

    let sessions_root = codex_root.join("sessions");
    if sessions_root.is_dir() {
        let mut day = lookback;
        while day <= today {
            let dir = sessions_root
                .join(day.format("%Y").to_string())
                .join(day.format("%m").to_string())
                .join(day.format("%d").to_string());
            if let Ok(entries) = fs::read_dir(dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if is_rollout_file(&p) {
                        files.push(p);
                    }
                }
            }
            day += ChronoDuration::days(1);
        }
    }

    let archived_root = codex_root.join("archived_sessions");
    if let Ok(entries) = fs::read_dir(archived_root) {
        let min_prefix = lookback.format("%Y-%m-%d").to_string();
        for e in entries.flatten() {
            let p = e.path();
            if !is_rollout_file(&p) {
                continue;
            }
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            // 文件名形如 rollout-2026-12-04T15-18-29-...
            let file_date = name.strip_prefix("rollout-").and_then(|rest| rest.get(..10));
            if file_date.is_some_and(|d| d >= min_prefix.as_str()) {
                files.push(p);
            }
        }
    }

    files
}

// ============================================================================
// Antigravity Protobuf 解码 + Windows winsqlite3.dll 只读读取
// ============================================================================

enum Wire<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Other,
}

fn read_varint(buf: &[u8], offset: usize) -> Option<(u64, usize)> {
    let mut result = 0u64;
    for i in 0..10 {
        let byte = *buf.get(offset + i)?;
        if i == 9 {
            if byte > 0x01 {
                return None;
            }
            result |= (byte as u64) << 63;
            return Some((result, offset + i + 1));
        }
        result |= ((byte & 0x7f) as u64) << (i * 7);
        if (byte & 0x80) == 0 {
            return Some((result, offset + i + 1));
        }
    }
    None
}

fn visit_proto<'a>(buf: &'a [u8], mut f: impl FnMut(u32, Wire<'a>)) {
    let mut offset = 0;
    while offset < buf.len() {
        let Some((tag, after_tag)) = read_varint(buf, offset) else {
            break;
        };
        let field_u64 = tag >> 3;
        let wire_type = (tag & 0x07) as u8;
        if field_u64 == 0 || field_u64 > u32::MAX as u64 {
            break;
        }
        let field = field_u64 as u32;
        match wire_type {
            0 => {
                let Some((v, next)) = read_varint(buf, after_tag) else { break };
                f(field, Wire::Varint(v));
                offset = next;
            }
            1 => {
                let Some(end) = after_tag.checked_add(8) else { break };
                if end > buf.len() { break }
                f(field, Wire::Other);
                offset = end;
            }
            2 => {
                let Some((len, after_len)) = read_varint(buf, after_tag) else { break };
                let Ok(len) = usize::try_from(len) else { break };
                let Some(end) = after_len.checked_add(len) else { break };
                if end > buf.len() { break }
                f(field, Wire::Bytes(&buf[after_len..end]));
                offset = end;
            }
            5 => {
                let Some(end) = after_tag.checked_add(4) else { break };
                if end > buf.len() { break }
                f(field, Wire::Other);
                offset = end;
            }
            _ => break,
        }
    }
}

#[inline]
fn tok(v: u64) -> u64 {
    if v > MAX_POSITIVE_INT64 { 0 } else { v }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn hash_msg_id(id: &str) -> Option<(u64, u64)> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut h1 = 0xcbf2_9ce4_8422_2325u64 ^ (bytes.len() as u64);
    let mut h2 = 0x517c_c1b7_2722_0a95u64 ^ ((bytes.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    for (idx, &b) in bytes.iter().enumerate() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 = h2.wrapping_add((b as u64).wrapping_mul((idx as u64) + 1));
        h2 = h2.rotate_left(13).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    Some((splitmix64(h1), splitmix64(h2)))
}

#[derive(Default, Clone)]
struct AgUsage {
    model_enum: Option<u64>,
    input: u64,
    output: u64,
    thinking: u64,
    cache_read: u64,
    cache_write: u64,
    total: u64,
    msg_hash: Option<(u64, u64)>,
}

fn parse_ag_usage(buf: &[u8]) -> Option<AgUsage> {
    if buf.is_empty() {
        return None;
    }
    let mut saw = false;
    let mut model_enum = None;
    let mut input = 0u64;
    let mut combined_out = None;
    let mut cache_write = 0u64;
    let mut cache_read = 0u64;
    let mut thinking = 0u64;
    let mut resp_out = None;
    let mut msg_hash = None;

    visit_proto(buf, |num, val| match (num, val) {
        (1, Wire::Varint(v)) => {
            saw = true;
            if v > 0 && v <= MAX_POSITIVE_INT64 {
                model_enum = Some(v);
            }
        }
        (2, Wire::Varint(v)) => {
            saw = true;
            input = tok(v);
        }
        (3, Wire::Varint(v)) => {
            saw = true;
            combined_out = Some(tok(v));
        }
        (4, Wire::Varint(v)) => {
            saw = true;
            cache_write = tok(v);
        }
        (5, Wire::Varint(v)) => {
            saw = true;
            cache_read = tok(v);
        }
        (7, Wire::Bytes(b)) => {
            saw = true;
            if let Ok(s) = std::str::from_utf8(b) {
                msg_hash = hash_msg_id(s);
            }
        }
        (9, Wire::Varint(v)) => {
            saw = true;
            thinking = tok(v);
        }
        (10, Wire::Varint(v)) => {
            saw = true;
            resp_out = Some(tok(v));
        }
        _ => {}
    });
    if !saw {
        return None;
    }
    let output = resp_out.unwrap_or_else(|| combined_out.unwrap_or(0).saturating_sub(thinking));
    let total = input
        .saturating_add(output)
        .saturating_add(thinking)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    Some(AgUsage {
        model_enum,
        input,
        output,
        thinking,
        cache_read,
        cache_write,
        total,
        msg_hash,
    })
}

fn parse_ts_ms(buf: &[u8]) -> Option<i64> {
    let mut secs: Option<u64> = None;
    let mut nanos: u64 = 0;
    visit_proto(buf, |num, val| match (num, val) {
        (1, Wire::Varint(v)) if v <= MAX_POSITIVE_INT64 => secs = Some(v),
        (2, Wire::Varint(v)) if v <= MAX_POSITIVE_INT64 => nanos = v,
        _ => {}
    });
    let s = i64::try_from(secs?).ok()?;
    if s <= 0 {
        return None;
    }
    let ms = i64::try_from(nanos / 1_000_000).ok()?;
    s.checked_mul(1000)?.checked_add(ms)
}

struct StepMeta {
    ts_ms: Option<i64>,
    usage: Option<AgUsage>,
    fallback_enum: Option<u64>,
}

fn parse_step_meta(buf: &[u8]) -> StepMeta {
    let mut ts_ms = None;
    let mut usage = None;
    let mut fallback_enum = None;
    visit_proto(buf, |num, val| match (num, val) {
        (1, Wire::Bytes(b)) => ts_ms = parse_ts_ms(b),
        (9, Wire::Bytes(b)) => usage = parse_ag_usage(b),
        (11, Wire::Varint(v)) if v > 0 && v <= MAX_POSITIVE_INT64 => fallback_enum = Some(v),
        _ => {}
    });
    StepMeta {
        ts_ms,
        usage,
        fallback_enum,
    }
}

struct GenMeta {
    step_indices: Vec<usize>,
    model_enum: Option<u64>,
    model_placeholder: Option<String>,
    response_model: Option<String>,
    usage: Option<AgUsage>,
}

fn parse_gen_meta(buf: &[u8]) -> GenMeta {
    let mut out = GenMeta {
        step_indices: Vec::new(),
        model_enum: None,
        model_placeholder: None,
        response_model: None,
        usage: None,
    };
    visit_proto(buf, |num, val| match (num, val) {
        (2, Wire::Bytes(b)) => {
            let mut off = 0;
            while let Some((v, next)) = read_varint(b, off) {
                if v <= MAX_POSITIVE_INT64 {
                    if let Ok(i) = usize::try_from(v) {
                        out.step_indices.push(i);
                    }
                }
                off = next;
            }
        }
        (2, Wire::Varint(v)) if v <= MAX_POSITIVE_INT64 => {
            if let Ok(i) = usize::try_from(v) {
                out.step_indices.push(i);
            }
        }
        (1, Wire::Bytes(inner)) => {
            visit_proto(inner, |inum, ival| match (inum, ival) {
                (3, Wire::Varint(v)) if v > 0 && v <= MAX_POSITIVE_INT64 => out.model_enum = Some(v),
                (4, Wire::Bytes(u)) if !u.is_empty() => out.usage = parse_ag_usage(u),
                (19, Wire::Bytes(rm)) => {
                    if let Ok(s) = std::str::from_utf8(rm) {
                        let t = s.trim();
                        if !t.is_empty() {
                            out.response_model = Some(t.to_string());
                        }
                    }
                }
                (20, Wire::Bytes(kv)) => {
                    let mut k: Option<&str> = None;
                    let mut v: Option<&str> = None;
                    visit_proto(kv, |knum, kval| match (knum, kval) {
                        (1, Wire::Bytes(kb)) => k = std::str::from_utf8(kb).ok(),
                        (2, Wire::Bytes(vb)) => v = std::str::from_utf8(vb).ok(),
                        _ => {}
                    });
                    if k == Some("model_enum") {
                        if let Some(val) = v.map(str::trim).filter(|s| !s.is_empty()) {
                            out.model_placeholder = Some(val.to_string());
                        }
                    }
                }
                _ => {}
            });
        }
        _ => {}
    });
    out
}

fn map_ag_enum(key: &str) -> Option<&'static str> {
    match key.trim() {
        "246" | "327" | "331" => Some("gemini-2.5-pro"),
        "281" | "282" => Some("claude-sonnet-4"),
        "290" | "291" => Some("claude-opus-4"),
        "312" | "313" | "329" | "332" => Some("gemini-2.5-flash"),
        "330" => Some("gemini-2.5-flash-lite"),
        "333" | "334" => Some("claude-sonnet-4-5-thinking"),
        "340" | "341" => Some("claude-haiku-4-5"),
        "342" | "MODEL_OPENAI_GPT_OSS_120B_MEDIUM" => Some("gpt-oss-120b-medium"),
        "1007" | "MODEL_PLACEHOLDER_M7" => Some("gemini-3-pro-high"),
        "1008" | "MODEL_PLACEHOLDER_M8" => Some("gemini-3-pro-low"),
        "1012" | "MODEL_PLACEHOLDER_M12" => Some("claude-opus-4-5-thinking"),
        "1018" | "MODEL_PLACEHOLDER_M18" => Some("gemini-3-flash"),
        "1026" | "MODEL_PLACEHOLDER_M26" => Some("claude-opus-4-6-thinking"),
        "1035" | "MODEL_PLACEHOLDER_M35" => Some("claude-sonnet-4-6-thinking"),
        "1036" | "MODEL_PLACEHOLDER_M36" => Some("gemini-3.1-pro-low"),
        "1037" | "MODEL_PLACEHOLDER_M37" => Some("gemini-3.1-pro-high"),
        "1318" | "1319" | "1320" | "MODEL_PLACEHOLDER_M318" | "MODEL_PLACEHOLDER_M319"
        | "MODEL_PLACEHOLDER_M320" => Some("gemini-3.8-flash-high"),
        "1322" | "MODEL_PLACEHOLDER_M322" => Some("gemini-3.8-flash-tiered"),
        "1400" | "MODEL_PLACEHOLDER_M400" => Some("claude-opus-5-5-low"),
        "1401" | "MODEL_PLACEHOLDER_M401" => Some("claude-opus-5-5-medium"),
        "1402" | "MODEL_PLACEHOLDER_M402" => Some("claude-opus-5-5-high"),
        "1403" | "MODEL_PLACEHOLDER_M403" => Some("claude-sonnet-5-5-low"),
        "1404" | "MODEL_PLACEHOLDER_M404" => Some("claude-sonnet-5-5-medium"),
        "1405" | "MODEL_PLACEHOLDER_M405" => Some("claude-sonnet-5-5-high"),
        "1417" | "MODEL_PLACEHOLDER_M417" => Some("gemini-4-argon-high"),
        "1418" | "MODEL_PLACEHOLDER_M418" => Some("gemini-4-argon-medium"),
        "1419" | "MODEL_PLACEHOLDER_M419" => Some("gemini-4-argon-low"),
        "1427" | "1670" | "MODEL_PLACEHOLDER_M427" | "MODEL_PLACEHOLDER_M670" => {
            Some("gemini-4-carbon-high")
        }
        "1437" | "MODEL_PLACEHOLDER_M437" => Some("gemini-4-neon-high"),
        "1438" | "MODEL_PLACEHOLDER_M438" => Some("gemini-4-neon-medium"),
        "1525" | "1530" | "MODEL_PLACEHOLDER_M525" | "MODEL_PLACEHOLDER_M530" => {
            Some("gemini-4-hydrogen-high")
        }
        "1526" | "MODEL_PLACEHOLDER_M526" => Some("gemini-4-hydrogen-medium"),
        "1527" | "MODEL_PLACEHOLDER_M527" => Some("gemini-4-hydrogen-low"),
        "1528" | "1578" | "MODEL_PLACEHOLDER_M528" | "MODEL_PLACEHOLDER_M578" => {
            Some("gemini-4-hydrogen")
        }
        "1531" | "MODEL_PLACEHOLDER_M531" => Some("gemini-4-hydrogen-xhigh"),
        "1532" | "1533" | "MODEL_PLACEHOLDER_M532" | "MODEL_PLACEHOLDER_M533" => {
            Some("gemini-4-neon")
        }
        "1667" | "MODEL_PLACEHOLDER_M667" => Some("gemini-pro-orchestrator"),
        "1668" | "1681" | "MODEL_PLACEHOLDER_M668" | "MODEL_PLACEHOLDER_M681" => {
            Some("gemini-argon-orchestrator")
        }
        "1669" | "MODEL_PLACEHOLDER_M669" => Some("gemini-flash-worker-agy"),
        _ => None,
    }
}

fn resolve_ag_model(
    enum_id: Option<u64>,
    placeholder: Option<&str>,
    response_model: Option<&str>,
) -> String {
    if let Some(id) = enum_id {
        if let Some(mapped) = map_ag_enum(&id.to_string()) {
            return canonical_model_id(mapped);
        }
    }
    if let Some(ph) = placeholder {
        if let Some(mapped) = map_ag_enum(ph) {
            return canonical_model_id(mapped);
        }
    }
    if let Some(rm) = response_model {
        let c = canonical_model_id(rm);
        if c != "unknown" {
            return c;
        }
    }
    if let Some(id) = enum_id {
        return format!("model-{id}");
    }
    "unknown".to_string()
}

#[cfg(windows)]
mod sqlite_ro {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::path::Path;
    use std::sync::OnceLock;

    const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
    const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;
    const SQLITE_ROW: c_int = 100;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    struct Api {
        open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
        busy_timeout: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
        prepare_v2: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
        step: unsafe extern "C" fn(*mut c_void) -> c_int,
        column_int64: unsafe extern "C" fn(*mut c_void, c_int) -> i64,
        column_blob: unsafe extern "C" fn(*mut c_void, c_int) -> *const u8,
        column_bytes: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
        finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
        close_v2: unsafe extern "C" fn(*mut c_void) -> c_int,
    }

    unsafe impl Send for Api {}
    unsafe impl Sync for Api {}

    fn api() -> Result<&'static Api, String> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let dll = CString::new("winsqlite3.dll").unwrap();
            let h = LoadLibraryA(dll.as_ptr());
            if h.is_null() {
                return Err("系统缺少 winsqlite3.dll".to_string());
            }
            macro_rules! load {
                ($sym:expr, $ty:ty) => {{
                    let name = CString::new($sym).unwrap();
                    let ptr = GetProcAddress(h, name.as_ptr());
                    if ptr.is_null() {
                        return Err(format!("winsqlite3.dll 缺少 {}", $sym));
                    }
                    std::mem::transmute::<*mut c_void, $ty>(ptr)
                }};
            }
            Ok(Api {
                open_v2: load!("sqlite3_open_v2", _),
                busy_timeout: load!("sqlite3_busy_timeout", _),
                prepare_v2: load!("sqlite3_prepare_v2", _),
                step: load!("sqlite3_step", _),
                column_int64: load!("sqlite3_column_int64", _),
                column_blob: load!("sqlite3_column_blob", _),
                column_bytes: load!("sqlite3_column_bytes", _),
                finalize: load!("sqlite3_finalize", _),
                close_v2: load!("sqlite3_close_v2", _),
            })
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    pub struct Db {
        api: &'static Api,
        raw: *mut c_void,
    }

    struct Stmt {
        api: &'static Api,
        raw: *mut c_void,
    }

    impl Drop for Stmt {
        fn drop(&mut self) {
            unsafe { (self.api.finalize)(self.raw) };
        }
    }

    impl Drop for Db {
        fn drop(&mut self) {
            unsafe { (self.api.close_v2)(self.raw) };
        }
    }

    impl Db {
        pub fn open_readonly(path: &Path) -> Result<Self, String> {
            let api = api()?;
            let s = path.to_string_lossy();
            let c_path = CString::new(s.as_ref()).map_err(|_| "路径含非法字符".to_string())?;
            let mut raw: *mut c_void = std::ptr::null_mut();
            let rc = unsafe {
                (api.open_v2)(
                    c_path.as_ptr(),
                    &mut raw,
                    SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX,
                    std::ptr::null(),
                )
            };
            if rc != 0 || raw.is_null() {
                if !raw.is_null() {
                    unsafe { (api.close_v2)(raw) };
                }
                return Err(format!("只读打开 SQLite 失败（code {rc}）"));
            }
            unsafe { (api.busy_timeout)(raw, 200) };
            Ok(Self { api, raw })
        }

        pub fn query_blobs<F>(&self, sql: &str, mut on_row: F) -> Result<(), String>
        where
            F: FnMut(&StmtReader<'_>),
        {
            let c_sql = CString::new(sql).map_err(|_| "SQL 无效".to_string())?;
            let mut raw_stmt: *mut c_void = std::ptr::null_mut();
            let rc = unsafe {
                (self.api.prepare_v2)(self.raw, c_sql.as_ptr(), -1, &mut raw_stmt, std::ptr::null_mut())
            };
            if rc != 0 || raw_stmt.is_null() {
                return Err(format!("SQL 预处理失败（code {rc}）"));
            }
            let stmt = Stmt { api: self.api, raw: raw_stmt };
            let reader = StmtReader { api: self.api, raw: stmt.raw };
            loop {
                let step = unsafe { (self.api.step)(stmt.raw) };
                if step == SQLITE_ROW {
                    on_row(&reader);
                } else {
                    break;
                }
            }
            Ok(())
        }
    }

    pub struct StmtReader<'a> {
        api: &'a Api,
        raw: *mut c_void,
    }

    impl StmtReader<'_> {
        pub fn i64_at(&self, col: i32) -> i64 {
            unsafe { (self.api.column_int64)(self.raw, col) }
        }

        pub fn blob_at(&self, col: i32) -> &[u8] {
            unsafe {
                let len = (self.api.column_bytes)(self.raw, col).max(0) as usize;
                let ptr = (self.api.column_blob)(self.raw, col);
                if ptr.is_null() || len == 0 {
                    &[]
                } else {
                    std::slice::from_raw_parts(ptr, len)
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod sqlite_ro {
    use std::path::Path;
    pub struct Db;
    pub struct StmtReader<'a>(std::marker::PhantomData<&'a ()>);
    impl Db {
        pub fn open_readonly(_: &Path) -> Result<Self, String> {
            Err("非 Windows 暂未启用 Antigravity SQLite 扫描".into())
        }
        pub fn query_blobs<F>(&self, _: &str, _: F) -> Result<(), String>
        where
            F: FnMut(&StmtReader<'_>),
        {
            Ok(())
        }
    }
    impl StmtReader<'_> {
        pub fn i64_at(&self, _: i32) -> i64 { 0 }
        pub fn blob_at(&self, _: i32) -> &[u8] { &[] }
    }
}

fn parse_antigravity_db(path: &Path) -> Result<(Vec<FileBucket>, Vec<(u64, u64)>), String> {
    let db = sqlite_ro::Db::open_readonly(path)?;

    let mut steps: Vec<(usize, StepMeta)> = Vec::new();
    let mut need_gen = false;
    db.query_blobs("SELECT idx, metadata FROM steps WHERE step_type = 15", |r| {
        let idx = r.i64_at(0).max(0) as usize;
        let blob = r.blob_at(1);
        if !blob.is_empty() {
            let meta = parse_step_meta(blob);
            let known_model = meta
                .usage
                .as_ref()
                .and_then(|u| u.model_enum)
                .or(meta.fallback_enum)
                .and_then(|id| map_ag_enum(&id.to_string()))
                .is_some();
            if meta.usage.is_none() || !known_model {
                need_gen = true;
            }
            steps.push((idx, meta));
        }
    })?;

    let mut gen_by_step: HashMap<usize, GenMeta> = HashMap::new();
    if need_gen {
        let _ = db.query_blobs("SELECT data FROM gen_metadata", |r| {
            let blob = r.blob_at(0);
            if !blob.is_empty() {
                let g = parse_gen_meta(blob);
                let single = g.step_indices.len() == 1;
                for &s_idx in &g.step_indices {
                    gen_by_step.entry(s_idx).or_insert_with(|| GenMeta {
                        step_indices: Vec::new(),
                        model_enum: g.model_enum,
                        model_placeholder: g.model_placeholder.clone(),
                        response_model: g.response_model.clone(),
                        usage: if single { g.usage.clone() } else { None },
                    });
                }
            }
        });
    }

    let mut msg_hashes = Vec::new();
    let mut seen_local = HashSet::new();
    let mut agg: HashMap<(String, String), FileBucket> = HashMap::new();

    for (idx, meta) in steps {
        let g = gen_by_step.get(&idx);
        let usage = meta
            .usage
            .as_ref()
            .or_else(|| g.and_then(|gm| gm.usage.as_ref()));
        let Some(u) = usage else {
            continue;
        };
        if u.total == 0 {
            continue;
        }
        if let Some(h) = u.msg_hash {
            if !seen_local.insert(h) {
                continue;
            }
            msg_hashes.push(h);
        }
        let enum_id = u
            .model_enum
            .or(meta.fallback_enum)
            .or_else(|| g.and_then(|gm| gm.model_enum));
        let model_id = resolve_ag_model(
            enum_id,
            g.and_then(|gm| gm.model_placeholder.as_deref()),
            g.and_then(|gm| gm.response_model.as_deref()),
        );
        let date = meta
            .ts_ms
            .and_then(local_date_from_ms)
            .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());

        let key = (date.clone(), model_id.clone());
        let entry = agg.entry(key).or_insert_with(|| FileBucket {
            date,
            platform: "antigravity".to_string(),
            model_id,
            input_tokens: 0,
            output_tokens: 0,
            thinking_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 0,
            turns: 0,
        });
        entry.input_tokens = entry.input_tokens.saturating_add(u.input);
        entry.output_tokens = entry.output_tokens.saturating_add(u.output);
        entry.thinking_tokens = entry.thinking_tokens.saturating_add(u.thinking);
        entry.cache_read_tokens = entry.cache_read_tokens.saturating_add(u.cache_read);
        entry.cache_write_tokens = entry.cache_write_tokens.saturating_add(u.cache_write);
        entry.total_tokens = entry.total_tokens.saturating_add(u.total);
        entry.turns = entry.turns.saturating_add(1);
    }

    Ok((agg.into_values().collect(), msg_hashes))
}

fn collect_antigravity_dbs(cutoff_ms: i64) -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let dir = home.join(".gemini").join("antigravity").join("conversations");
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("db") {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        // 排除非对话 UUID 库
        if stem == "conversation_summaries" {
            continue;
        }
        let Some(fp) = fingerprint_for(&p, true) else {
            continue;
        };
        if fp.mtime_ms.max(fp.wal_mtime_ms) >= cutoff_date_lookback(cutoff_ms) {
            out.push(p);
        }
    }
    out
}

#[inline]
fn cutoff_date_lookback(cutoff_ms: i64) -> i64 {
    cutoff_ms - 86_400_000
}

// ============================================================================
// 汇总入口
// ============================================================================

pub fn collect_token_stats(days: u32, force_refresh: bool) -> Result<TokenStatsResponse, String> {
    let started = Instant::now();
    let days = match days {
        1 => 1,
        7 => 7,
        _ => 30,
    };

    let today = Local::now().date_naive();
    let start_date = today - ChronoDuration::days((days as i64) - 1);
    let start_str = start_date.format("%Y-%m-%d").to_string();
    let today_str = today.format("%Y-%m-%d").to_string();
    let prune_cutoff = (today - ChronoDuration::days(CACHE_RETENTION_DAYS))
        .format("%Y-%m-%d")
        .to_string();

    let cutoff_ms = Local
        .from_local_datetime(&start_date.and_hms_opt(0, 0, 0).unwrap())
        .single()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(|| Utc::now().timestamp_millis() - (days as i64) * 86_400_000);

    let mut cache = if force_refresh {
        TokenCacheFile::default()
    } else {
        load_cache()
    };

    let mut cache_hits = 0usize;
    let mut parsed_files = 0usize;
    let mut all_buckets: Vec<FileBucket> = Vec::new();

    // 1. Codex JSONL
    for path in collect_codex_files(start_date) {
        let Some(fp) = fingerprint_for(&path, false) else {
            continue;
        };
        let key = path.to_string_lossy().to_string();
        if let Some(hit) = cache.files.get(&key).filter(|e| e.fp == fp) {
            cache_hits += 1;
            all_buckets.extend(hit.buckets.iter().cloned());
            continue;
        }
        if let Ok(buckets) = parse_codex_jsonl_file(&path) {
            parsed_files += 1;
            let max_date = buckets
                .iter()
                .map(|b| b.date.clone())
                .max()
                .unwrap_or_else(|| today_str.clone());
            all_buckets.extend(buckets.iter().cloned());
            cache.files.insert(
                key,
                CachedFileEntry {
                    fp,
                    max_date,
                    buckets,
                    msg_hashes: Vec::new(),
                },
            );
        }
    }

    // 2. Antigravity SQLite (按文件 mtime 只读近 N 天)
    // 注意：同一条消息若在多个分叉对话库里重复出现，优先在扫描层去重。
    let mut ag_entries: Vec<(PathBuf, Vec<FileBucket>, Vec<(u64, u64)>)> = Vec::new();
    for path in collect_antigravity_dbs(cutoff_ms) {
        let Some(fp) = fingerprint_for(&path, true) else {
            continue;
        };
        let key = path.to_string_lossy().to_string();
        if let Some(hit) = cache.files.get(&key).filter(|e| e.fp == fp) {
            cache_hits += 1;
            ag_entries.push((path, hit.buckets.clone(), hit.msg_hashes.clone()));
            continue;
        }
        if let Ok((buckets, msg_hashes)) = parse_antigravity_db(&path) {
            parsed_files += 1;
            let max_date = buckets
                .iter()
                .map(|b| b.date.clone())
                .max()
                .unwrap_or_else(|| today_str.clone());
            ag_entries.push((path, buckets.clone(), msg_hashes.clone()));
            cache.files.insert(
                key,
                CachedFileEntry {
                    fp,
                    max_date,
                    buckets,
                    msg_hashes,
                },
            );
        }
    }

    // Antigravity 分叉会话跨文件粗粒度去重：若一个文件内的 msg_hash 与已计入文件完全重叠，视为分叉副本跳过。
    ag_entries.sort_by_key(|(p, _, _)| p.file_name().map(|n| n.to_os_string()));
    let mut seen_global_hashes: HashSet<(u64, u64)> = HashSet::new();
    for (_, buckets, hashes) in ag_entries {
        if !hashes.is_empty() && hashes.iter().all(|h| seen_global_hashes.contains(h)) {
            continue;
        }
        seen_global_hashes.extend(hashes);
        all_buckets.extend(buckets);
    }

    cache
        .files
        .retain(|_, entry| entry.max_date >= prune_cutoff || entry.buckets.is_empty());
    save_cache(&cache);

    // 3. 过滤日期窗口 & 聚合
    let mut totals = TokenTotals::default();
    let mut plat_map: HashMap<&'static str, TokenTotals> = HashMap::from([
        ("codex", TokenTotals::default()),
        ("antigravity", TokenTotals::default()),
    ]);
    let mut daily_map: BTreeMap<String, DailyStats> = BTreeMap::new();
    let mut d = start_date;
    while d <= today {
        let ds = d.format("%Y-%m-%d").to_string();
        daily_map.insert(
            ds.clone(),
            DailyStats {
                date: ds,
                codex_tokens: 0,
                antigravity_tokens: 0,
                total_tokens: 0,
                codex_cost_usd: 0.0,
                antigravity_cost_usd: 0.0,
                cost_usd: 0.0,
                codex_turns: 0,
                antigravity_turns: 0,
                turns: 0,
            },
        );
        d += ChronoDuration::days(1);
    }

    let mut model_map: HashMap<(String, String), TokenTotals> = HashMap::new();

    for b in all_buckets
        .into_iter()
        .filter(|b| b.date >= start_str && b.date <= today_str)
    {
        totals.add_bucket(&b);
        if let Some(p) = plat_map.get_mut(b.platform.as_str()) {
            p.add_bucket(&b);
        }
        if let Some(day) = daily_map.get_mut(&b.date) {
            let (cost, _) = estimate_cost_usd(&b.platform, &b.model_id, &b);
            if b.platform == "codex" {
                day.codex_tokens = day.codex_tokens.saturating_add(b.total_tokens);
                day.codex_cost_usd += cost;
                day.codex_turns = day.codex_turns.saturating_add(b.turns);
            } else {
                day.antigravity_tokens = day.antigravity_tokens.saturating_add(b.total_tokens);
                day.antigravity_cost_usd += cost;
                day.antigravity_turns = day.antigravity_turns.saturating_add(b.turns);
            }
            day.total_tokens = day.total_tokens.saturating_add(b.total_tokens);
            day.cost_usd += cost;
            day.turns = day.turns.saturating_add(b.turns);
        }
        model_map
            .entry((b.platform.clone(), b.model_id.clone()))
            .or_default()
            .add_bucket(&b);
    }

    totals.round_costs();

    let by_platform = [("codex", "Codex"), ("antigravity", "Antigravity")]
        .into_iter()
        .map(|(id, label)| {
            let mut t = plat_map.remove(id).unwrap_or_default();
            t.round_costs();
            PlatformStats {
                platform: id.to_string(),
                label: label.to_string(),
                input_tokens: t.input_tokens,
                output_tokens: t.output_tokens,
                thinking_tokens: t.thinking_tokens,
                cache_read_tokens: t.cache_read_tokens,
                cache_write_tokens: t.cache_write_tokens,
                total_tokens: t.total_tokens,
                cost_usd: t.cost_usd,
                cache_savings_usd: t.cache_savings_usd,
                turns: t.turns,
            }
        })
        .collect();

    let daily = daily_map
        .into_values()
        .map(|mut d| {
            d.codex_cost_usd = round2(d.codex_cost_usd);
            d.antigravity_cost_usd = round2(d.antigravity_cost_usd);
            d.cost_usd = round2(d.cost_usd);
            d
        })
        .collect();

    let mut by_model: Vec<ModelStats> = model_map
        .into_iter()
        .map(|((platform, model_id), mut t)| {
            t.round_costs();
            ModelStats {
                platform,
                model_name: format_model_name(&model_id),
                model_id,
                input_tokens: t.input_tokens,
                output_tokens: t.output_tokens,
                thinking_tokens: t.thinking_tokens,
                cache_read_tokens: t.cache_read_tokens,
                cache_write_tokens: t.cache_write_tokens,
                total_tokens: t.total_tokens,
                cost_usd: t.cost_usd,
                turns: t.turns,
            }
        })
        .collect();
    by_model.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));

    Ok(TokenStatsResponse {
        days,
        totals,
        by_platform,
        daily,
        by_model,
        scanned_at: crate::model::now_ms(),
        cache_hits,
        parsed_files,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ag_usage_without_double_counting_thinking() {
        // f1=1528 (hydrogen), f2=1000 (input), f3=500 (combined output), f5=4000 (cache_read),
        // f9=200 (thinking), f10=300 (response output)
        let blob: &[u8] = &[
            0x08, 0xf8, 0x0b, // f1 = 1528
            0x10, 0xe8, 0x07, // f2 = 1000
            0x18, 0xf4, 0x03, // f3 = 500
            0x28, 0xa0, 0x1f, // f5 = 4000
            0x48, 0xc8, 0x01, // f9 = 200
            0x50, 0xac, 0x02, // f10 = 300
        ];
        let u = parse_ag_usage(blob).expect("usage");
        assert_eq!(u.model_enum, Some(1528));
        assert_eq!(u.input, 1000);
        assert_eq!(u.thinking, 200);
        assert_eq!(u.output, 300);
        assert_eq!(u.cache_read, 4000);
        assert_eq!(u.total, 1000 + 300 + 200 + 4000);
    }

    #[test]
    fn codex_jsonl_dedups_snapshots_and_splits_cached_and_reasoning() {
        let mut p = std::env::temp_dir();
        p.push(format!("switcher_codex_test_{}.jsonl", crate::model::now_ms()));
        let sample = concat!(
            r#"{"timestamp":"2026-12-12T02:22:15.000Z","type":"turn_context","payload":{"model":"gpt-6.3-astra"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-12T02:22:20.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":150,"reasoning_output_tokens":50,"total_tokens":1150},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":150,"reasoning_output_tokens":50,"total_tokens":1150}}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-12T02:22:21.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":150,"reasoning_output_tokens":50,"total_tokens":1150},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":150,"reasoning_output_tokens":50,"total_tokens":1150}}}}"#,
            "\n"
        );
        fs::write(&p, sample).unwrap();
        let buckets = parse_codex_jsonl_file(&p).unwrap();
        let _ = fs::remove_file(&p);

        assert_eq!(buckets.len(), 1);
        let b = &buckets[0];
        assert_eq!(b.model_id, "gpt-6.3-astra");
        assert_eq!(b.input_tokens, 200);
        assert_eq!(b.cache_read_tokens, 800);
        assert_eq!(b.output_tokens, 100);
        assert_eq!(b.thinking_tokens, 50);
        assert_eq!(b.total_tokens, 1150);
        assert_eq!(b.turns, 1);
    }

    #[test]
    fn canonicalizes_effort_suffixes_and_neon_ids() {
        assert_eq!(map_ag_enum("1532"), Some("gemini-4-neon"));
        assert_eq!(map_ag_enum("1533"), Some("gemini-4-neon"));
        assert_eq!(canonical_model_id("gemini-4-hydrogen-tiered-xhigh"), "gemini-4-hydrogen");
        assert_eq!(canonical_model_id("claude-opus-5-5-medium"), "claude-opus-5-5");
        assert_eq!(canonical_model_id("gemini-2.5-flash-lite"), "gemini-2.5-flash-lite");
        assert_eq!(format_model_name("claude-opus-5-5-high"), "Claude Opus 5.5");
        assert_eq!(format_model_name("gpt-6.3-astra"), "GPT 6.3 Astra");
    }

    #[test]
    fn live_probe_stats() {
        if std::env::var("SWITCHER_LIVE_PROBE").as_deref() != Ok("1") {
            return;
        }
        let res = collect_token_stats(30, false).expect("collect_token_stats");
        println!(
            "30d scan: {}ms cacheHits={} parsed={} total={} cost=${:.2} turns={}",
            res.duration_ms,
            res.cache_hits,
            res.parsed_files,
            res.totals.total_tokens,
            res.totals.cost_usd,
            res.totals.turns
        );
        for p in &res.by_platform {
            println!("  platform {}: total={} cost=${:.2} turns={}", p.label, p.total_tokens, p.cost_usd, p.turns);
        }
        for m in res.by_model.iter().take(8) {
            println!("  model [{}] {} ({}): total={} cost=${:.2}", m.platform, m.model_name, m.model_id, m.total_tokens, m.cost_usd);
        }
    }
}
