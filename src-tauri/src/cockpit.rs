//! 从本机 Cockpit Tools (`~/.antigravity_cockpit`) 读取并解密账号，自动去重。

use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::model::{self, AccountMeta, Platform};
use crate::{codex, oauth, qoder, store, util, workbuddy};

const COCKPIT_DIR: &str = ".antigravity_cockpit";
const KEY_FILE: &str = "secure-account-storage.key";

#[derive(Debug, Clone)]
pub struct ImportedEntry {
    pub platform: Platform,
    pub email: String,
    pub alias: Option<String>,
    pub avatar: Option<String>,
    pub credential: Value,
    pub sort_ts: i64,
}

fn cockpit_root() -> Result<PathBuf, String> {
    Ok(dirs::home_dir()
        .ok_or_else(|| "无法获取用户主目录".to_string())?
        .join(COCKPIT_DIR))
}

fn load_storage_key(root: &Path) -> Result<Option<LessSafeKey>, String> {
    let key_path = root.join(KEY_FILE);
    if !key_path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&key_path)
        .map_err(|e| format!("读取 Cockpit Tools 密钥失败: {e}"))?;
    let key_bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|e| format!("解析 Cockpit Tools 密钥失败: {e}"))?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| "Cockpit Tools 密钥长度无效".to_string())?;
    Ok(Some(LessSafeKey::new(unbound)))
}

pub fn decrypt_payload(raw: &Value, key: Option<&LessSafeKey>) -> Result<Value, String> {
    let Some(ciphertext_b64) = raw.get("ciphertext").and_then(Value::as_str) else {
        return Ok(raw.clone());
    };
    let nonce_b64 = raw
        .get("nonce")
        .and_then(Value::as_str)
        .ok_or_else(|| "加密账号缺少 nonce".to_string())?;
    let key = key.ok_or_else(|| "缺少 Cockpit Tools 密钥文件 secure-account-storage.key".to_string())?;

    let nonce_bytes = base64::engine::general_purpose::STANDARD
        .decode(nonce_b64.trim())
        .map_err(|e| format!("解码 nonce 失败: {e}"))?;
    let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
        .map_err(|_| "nonce 长度无效".to_string())?;

    let mut buffer = base64::engine::general_purpose::STANDARD
        .decode(ciphertext_b64.trim())
        .map_err(|e| format!("解码 ciphertext 失败: {e}"))?;

    let plaintext = key
        .open_in_place(nonce, Aad::empty(), &mut buffer)
        .map_err(|_| "解密 Cockpit Tools 账号失败".to_string())?;

    serde_json::from_slice::<Value>(plaintext)
        .map_err(|e| format!("解析解密后的账号 JSON 失败: {e}"))
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_antigravity_entry(entry: &Value, fallback_ts: i64) -> Option<ImportedEntry> {
    if entry.get("pending_oauth").and_then(Value::as_bool) == Some(true) {
        return None;
    }

    let token_obj = entry.get("token")?.as_object()?;
    let access_token = non_empty_str(token_obj.get("access_token")).unwrap_or_default();
    let refresh_token = non_empty_str(token_obj.get("refresh_token")).unwrap_or_default();
    if access_token.is_empty() && refresh_token.is_empty() {
        return None;
    }

    let id_token = non_empty_str(token_obj.get("id_token"));
    let email = non_empty_str(entry.get("email"))
        .or_else(|| non_empty_str(token_obj.get("email")))
        .or_else(|| id_token.as_deref().and_then(oauth::email_from_id_token))?;

    let mut token = serde_json::Map::new();
    token.insert("access_token".to_string(), Value::String(access_token));
    token.insert(
        "token_type".to_string(),
        Value::String(
            non_empty_str(token_obj.get("token_type")).unwrap_or_else(|| "Bearer".to_string()),
        ),
    );
    if !refresh_token.is_empty() {
        token.insert("refresh_token".to_string(), Value::String(refresh_token));
    }
    if let Some(expires_in) = token_obj.get("expires_in").and_then(Value::as_i64) {
        token.insert("expires_in".to_string(), Value::Number(expires_in.into()));
    }
    if let Some(ts) = token_obj.get("expiry_timestamp").and_then(Value::as_i64) {
        if let Some(dt) = chrono::DateTime::from_timestamp(ts, 0) {
            let local_dt: chrono::DateTime<chrono::Local> = dt.into();
            token.insert(
                "expiry".to_string(),
                Value::String(local_dt.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)),
            );
        }
    }
    if let Some(scope) = non_empty_str(token_obj.get("granted_scopes")) {
        token.insert("scope".to_string(), Value::String(scope));
    }

    let mut credential = json!({
        "auth_method": "consumer",
        "id_token_email": email,
        "token": Value::Object(token),
    });
    if let Some(id_tok) = &id_token {
        credential["id_token"] = Value::String(id_tok.clone());
    }

    let alias = non_empty_str(entry.get("notes"));
    let avatar = id_token.as_deref().and_then(oauth::picture_from_id_token);
    let sort_ts = entry
        .get("last_used")
        .and_then(Value::as_i64)
        .unwrap_or(fallback_ts);

    Some(ImportedEntry {
        platform: Platform::Antigravity,
        email,
        alias,
        avatar,
        credential,
        sort_ts,
    })
}

fn parse_codex_entry(entry: &Value, fallback_ts: i64) -> Option<ImportedEntry> {
    let tokens_obj = entry.get("tokens")?.as_object()?;
    let access_token = non_empty_str(tokens_obj.get("access_token")).unwrap_or_default();
    let refresh_token = non_empty_str(tokens_obj.get("refresh_token")).unwrap_or_default();
    if access_token.is_empty() && refresh_token.is_empty() {
        return None;
    }

    let id_token = non_empty_str(tokens_obj.get("id_token"));
    let mut tokens = serde_json::Map::new();
    if let Some(id_tok) = &id_token {
        tokens.insert("id_token".to_string(), Value::String(id_tok.clone()));
    }
    tokens.insert("access_token".to_string(), Value::String(access_token));
    if !refresh_token.is_empty() {
        tokens.insert("refresh_token".to_string(), Value::String(refresh_token));
    }
    if let Some(acct_id) = non_empty_str(entry.get("account_id"))
        .or_else(|| non_empty_str(tokens_obj.get("account_id")))
    {
        tokens.insert("account_id".to_string(), Value::String(acct_id));
    }

    let mut credential = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": Value::Null,
        "tokens": Value::Object(tokens),
        "last_refresh": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    });

    let email = non_empty_str(entry.get("email")).or_else(|| codex::extract_email(&credential))?;
    if codex::extract_account_id(&credential).is_none() {
        if let Some(acct) = codex::extract_account_id(&credential) {
            credential["tokens"]["account_id"] = Value::String(acct);
        }
    }

    let avatar = id_token.as_deref().and_then(oauth::picture_from_id_token);
    let sort_ts = entry
        .get("last_used")
        .and_then(Value::as_i64)
        .unwrap_or(fallback_ts);

    Some(ImportedEntry {
        platform: Platform::Codex,
        email,
        alias: None,
        avatar,
        credential,
        sort_ts,
    })
}

fn parse_qoder_entry(
    entry: &Value,
    channel: qoder::Channel,
    fallback_ts: i64,
) -> Option<ImportedEntry> {
    let user_info = entry.get("auth_user_info_raw")?;
    let credential = qoder::normalize_client_profile(user_info, channel).ok()?;
    let email = non_empty_str(entry.get("email"))
        .or_else(|| qoder::extract_email(&credential))?;
    let avatar = qoder::extract_avatar(&credential);
    let sort_ts = entry
        .get("last_used")
        .and_then(Value::as_i64)
        .unwrap_or(fallback_ts);

    Some(ImportedEntry {
        platform: Platform::Qoder,
        email,
        alias: None,
        avatar,
        credential,
        sort_ts,
    })
}

fn parse_workbuddy_entry(entry: &Value, fallback_ts: i64) -> Option<ImportedEntry> {
    let access_tok = non_empty_str(entry.get("access_token"))?;
    let email = non_empty_str(entry.get("email"))
        .or_else(|| non_empty_str(entry.get("nickname")))
        .or_else(|| non_empty_str(entry.get("uid")))?;

    let mut credential = json!({
        "access_token": access_tok,
        "token_type": non_empty_str(entry.get("token_type")).unwrap_or_else(|| "Bearer".to_string()),
        "email": email,
    });
    for field in [
        "refresh_token",
        "expires_at",
        "domain",
        "uid",
        "nickname",
        "enterprise_id",
        "enterprise_name",
        "auth_raw",
        "profile_raw",
    ] {
        if let Some(v) = entry.get(field) {
            if !v.is_null() {
                credential[field] = v.clone();
            }
        }
    }

    let avatar = workbuddy::extract_avatar(&credential);
    let sort_ts = entry
        .get("last_used")
        .and_then(Value::as_i64)
        .unwrap_or(fallback_ts);

    Some(ImportedEntry {
        platform: Platform::Workbuddy,
        email,
        alias: None,
        avatar,
        credential,
        sort_ts,
    })
}

enum SourceKind {
    Antigravity,
    Codex,
    QoderGlobal,
    QoderCn,
    Workbuddy,
}

fn read_dir_entries(
    dir: &Path,
    kind: SourceKind,
    key: Option<&LessSafeKey>,
) -> Vec<ImportedEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("json"))
            .unwrap_or(false);
        if !is_json {
            continue;
        }
        let Some(raw) = util::read_json(&path) else {
            continue;
        };
        let fallback_ts = raw.get("encrypted_at").and_then(Value::as_i64).unwrap_or(0);
        let Ok(decrypted) = decrypt_payload(&raw, key) else {
            continue;
        };
        let parsed = match kind {
            SourceKind::Antigravity => parse_antigravity_entry(&decrypted, fallback_ts),
            SourceKind::Codex => parse_codex_entry(&decrypted, fallback_ts),
            SourceKind::QoderGlobal => parse_qoder_entry(&decrypted, qoder::Channel::Global, fallback_ts),
            SourceKind::QoderCn => parse_qoder_entry(&decrypted, qoder::Channel::Cn, fallback_ts),
            SourceKind::Workbuddy => parse_workbuddy_entry(&decrypted, fallback_ts),
        };
        if let Some(item) = parsed {
            out.push(item);
        }
    }
    out
}

pub fn collect_from_dir(root: &Path) -> Result<Vec<ImportedEntry>, String> {
    if !root.is_dir() {
        return Err(format!("未找到本机 Cockpit Tools 目录（{}）", root.display()));
    }
    let key = load_storage_key(root)?;

    let mut combined = read_dir_entries(&root.join("accounts"), SourceKind::Antigravity, key.as_ref());
    combined.extend(read_dir_entries(
        &root.join("codex_accounts"),
        SourceKind::Codex,
        key.as_ref(),
    ));
    combined.extend(read_dir_entries(
        &root.join("qoder_accounts"),
        SourceKind::QoderGlobal,
        key.as_ref(),
    ));
    combined.extend(read_dir_entries(
        &root.join("qoder_cn_accounts"),
        SourceKind::QoderCn,
        key.as_ref(),
    ));
    combined.extend(read_dir_entries(
        &root.join("workbuddy_accounts"),
        SourceKind::Workbuddy,
        key.as_ref(),
    ));

    // 同平台同邮箱先在导入源内部去重，保留最近使用的那条。
    let mut deduped: BTreeMap<(u8, String), ImportedEntry> = BTreeMap::new();
    for item in combined {
        let p_key = match item.platform {
            Platform::Codex => 0,
            Platform::Antigravity => 1,
            Platform::Qoder => 2,
            Platform::Workbuddy => 3,
            Platform::Colab => 4,
        };
        let map_key = (p_key, item.email.to_ascii_lowercase());
        deduped
            .entry(map_key)
            .and_modify(|existing| {
                if item.sort_ts > existing.sort_ts {
                    *existing = item.clone();
                }
            })
            .or_insert(item);
    }

    Ok(deduped.into_values().collect())
}

pub fn import_deduped() -> Result<(Vec<(Platform, String)>, usize), String> {
    let root = cockpit_root()?;
    let candidates = collect_from_dir(&root)?;

    let existing_set = |p: Platform| -> HashSet<String> {
        store::list_emails(p)
            .into_iter()
            .map(|e| e.to_ascii_lowercase())
            .collect()
    };
    let mut existing_ag = existing_set(Platform::Antigravity);
    let mut existing_cx = existing_set(Platform::Codex);
    let mut existing_qd = existing_set(Platform::Qoder);
    let mut existing_wb = existing_set(Platform::Workbuddy);
    let mut existing_cb = existing_set(Platform::Colab);

    let mut imported = Vec::new();
    let mut skipped = 0usize;

    for item in candidates {
        let email_lower = item.email.to_ascii_lowercase();
        let existing = match item.platform {
            Platform::Antigravity => &mut existing_ag,
            Platform::Codex => &mut existing_cx,
            Platform::Qoder => &mut existing_qd,
            Platform::Workbuddy => &mut existing_wb,
            Platform::Colab => &mut existing_cb,
        };

        if existing.contains(&email_lower) {
            skipped += 1;
            continue;
        }

        store::save_credential(item.platform, &item.email, &item.credential)?;
        let meta = AccountMeta {
            email: item.email.clone(),
            alias: item.alias,
            avatar: item.avatar,
            proxy: None,
            created_at: model::now_ms(),
        };
        store::save_meta(item.platform, &item.email, &meta)?;
        existing.insert(email_lower);
        imported.push((item.platform, item.email));
    }

    Ok((imported, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cred;

    #[test]
    fn decrypt_and_parse_cockpit_entries() {
        let key_bytes = [7u8; 32];
        let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes).unwrap();
        let less_safe = LessSafeKey::new(unbound);

        let payload = json!({
            "email": "test@gmail.com",
            "notes": "主力号",
            "last_used": 100,
            "token": {
                "access_token": "ya29.abc",
                "refresh_token": "1//xyz",
                "expires_in": 3600,
                "expiry_timestamp": 1800000000,
                "token_type": "Bearer"
            }
        });

        let nonce_bytes = [3u8; 12];
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);
        let mut buf = serde_json::to_vec(&payload).unwrap();
        let tag = less_safe
            .seal_in_place_separate_tag(nonce, Aad::empty(), &mut buf)
            .unwrap();
        buf.extend_from_slice(tag.as_ref());

        let encrypted = json!({
            "version": 1,
            "kind": "antigravity",
            "algorithm": "AES-256-GCM",
            "nonce": base64::engine::general_purpose::STANDARD.encode(nonce_bytes),
            "ciphertext": base64::engine::general_purpose::STANDARD.encode(buf),
        });

        let decrypted = decrypt_payload(&encrypted, Some(&less_safe)).unwrap();
        let parsed = parse_antigravity_entry(&decrypted, 0).unwrap();
        assert_eq!(parsed.platform, Platform::Antigravity);
        assert_eq!(parsed.email, "test@gmail.com");
        assert_eq!(parsed.alias.as_deref(), Some("主力号"));
        assert_eq!(cred::token_field(&parsed.credential, "refresh_token"), Some("1//xyz"));
    }
}
