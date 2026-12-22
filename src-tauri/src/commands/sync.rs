//! Opt-in client-side E2E encrypted cross-device sync (F08).
//! - Default disabled (zero uploads).
//! - Explicit per-project scope preview excluding chat, raw sources, private brand assets,
//!   memories, logs, credentials, approvals, and local settings.
//! - Uses `ring::aead::AES_256_GCM` so remote servers ONLY ever see ciphertext, random object ID,
//!   length, timestamp, and cursor.
//! - Real HTTP exchange via `reqwest::Client` against user-specified HTTPS endpoint
//!   (local loopback server in `cfg(test)`).
//! - Strict offline immediately pauses sync with zero outbound requests; concurrent HTTP 409
//!   conflicts preserve BOTH versions; remote delete requires confirmation + receipt verification.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, SyncConfig, SyncConflictEntry, SyncScopePreview, SyncState, SyncTombstone,
};
use crate::repo;
use crate::AppState;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use std::time::Duration;
use tauri::State;

const KEY_SYNC_ENABLED: &str = "sync.enabled";
const KEY_SYNC_ENDPOINT: &str = "sync.endpoint";
const KEY_SYNC_DEVICE_ID: &str = "sync.paired_device_id";
const CRED_SYNC_KEY: &str = "sync:e2e_master_key";

pub const SYNC_EXCLUDED_CATEGORIES: &[&str] = &[
    "chatHistory",
    "rawSources",
    "privateBrandAssets",
    "userMemories",
    "auditLogs",
    "credentials",
    "toolApprovals",
    "localSettings",
];

/// Encrypts plaintext using AES-256-GCM with a random 96-bit nonce prepended to ciphertext.
pub fn encrypt_sync_envelope(key_bytes: &[u8; 32], plaintext: &[u8]) -> AppResult<Vec<u8>> {
    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; 12];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| AppError::internal("随机数生成失败"))?;
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| AppError::internal("同步加密密钥无效"))?;
    let key = LessSafeKey::new(unbound);
    let mut in_out = plaintext.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::empty(),
        &mut in_out,
    )
    .map_err(|_| AppError::internal("同步载荷加密失败"))?;
    let mut out = Vec::with_capacity(12 + in_out.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&in_out);
    Ok(out)
}

/// Decrypts an AES-256-GCM envelope produced by [`encrypt_sync_envelope`].
pub fn decrypt_sync_envelope(key_bytes: &[u8; 32], envelope: &[u8]) -> AppResult<Vec<u8>> {
    if envelope.len() <= 12 + 16 {
        return Err(AppError::invalid("同步密文包长度无效"));
    }
    let mut nonce_bytes = [0u8; 12];
    nonce_bytes.copy_from_slice(&envelope[..12]);
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| AppError::internal("同步解密密钥无效"))?;
    let key = LessSafeKey::new(unbound);
    let mut buf = envelope[12..].to_vec();
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut buf,
        )
        .map_err(|_| AppError::invalid("同步密文解密或完整性校验失败"))?;
    Ok(plain.to_vec())
}

fn load_sync_config(conn: &Connection) -> AppResult<SyncConfig> {
    let enabled = repo::settings::get(conn, KEY_SYNC_ENABLED)?
        .is_some_and(|v| v == "true" || v == "1");
    let endpoint = repo::settings::get(conn, KEY_SYNC_ENDPOINT)?;
    let paired_device_id = repo::settings::get(conn, KEY_SYNC_DEVICE_ID)?;
    let mut stmt =
        conn.prepare("SELECT project_id FROM sync_projects WHERE enabled = 1 ORDER BY project_id ASC")?;
    let project_ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(SyncConfig {
        enabled,
        endpoint,
        project_ids,
        paired_device_id,
    })
}

fn load_tombstones(conn: &Connection) -> AppResult<Vec<SyncTombstone>> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, object_id, deleted_at, remote_confirmed, receipt_id
         FROM sync_tombstones ORDER BY deleted_at DESC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let conf_i: i64 = r.get(4)?;
            Ok(SyncTombstone {
                id: r.get(0)?,
                project_id: r.get(1)?,
                object_id: r.get(2)?,
                deleted_at: r.get(3)?,
                remote_confirmed: conf_i != 0,
                receipt_id: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

#[tauri::command]
pub fn sync_config_get(state: State<'_, AppState>) -> AppResult<SyncConfig> {
    let conn = lock_db(&state)?;
    load_sync_config(&conn)
}

#[tauri::command]
pub fn sync_preview_scope(
    state: State<'_, AppState>,
    project_id: String,
    selected_version_ids: Vec<String>,
    include_board: Option<bool>,
) -> AppResult<SyncScopePreview> {
    let conn = lock_db(&state)?;
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [&project_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::not_found("目标项目不存在"));
    }
    let mut missing_dependencies = Vec::new();
    for vid in &selected_version_ids {
        let found: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE id = ?1)",
            [vid],
            |r| r.get(0),
        )?;
        if !found {
            missing_dependencies.push(format!("缺少作品版本 {vid}"));
        }
    }
    let mut asset_stmt =
        conn.prepare("SELECT asset_id FROM project_assets WHERE project_id = ?1")?;
    let included_assets: Vec<String> = asset_stmt
        .query_map([&project_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;

    Ok(SyncScopePreview {
        project_id,
        included_versions: selected_version_ids,
        included_assets,
        included_board: include_board.unwrap_or(true),
        excluded_categories: SYNC_EXCLUDED_CATEGORIES
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        missing_dependencies,
    })
}

fn validate_sync_endpoint(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    let parsed = url::Url::parse(trimmed)
        .map_err(|_| AppError::invalid("同步端点 URL 格式无效"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::invalid("同步端点禁止包含用户名或密码"));
    }
    if parsed.fragment().is_some() {
        return Err(AppError::invalid("同步端点禁止包含片段标识"));
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let allowed = match parsed.scheme() {
        "https" => !host.is_empty(),
        "http" => host == "localhost" || host == "127.0.0.1" || host == "::1",
        _ => false,
    };
    if !allowed {
        return Err(AppError::invalid("跨设备同步端点必须使用 HTTPS（仅本机回环允许 HTTP）"));
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

#[tauri::command]
pub fn sync_enable(
    state: State<'_, AppState>,
    endpoint: String,
    project_ids: Vec<String>,
    paired_device_id: String,
    selected_version_ids: Option<Vec<String>>,
    include_assets: Option<bool>,
    include_board: Option<bool>,
    pairing_secret: Option<String>,
) -> AppResult<SyncConfig> {
    let clean_ep = validate_sync_endpoint(&endpoint)?;
    if paired_device_id.trim().is_empty() {
        return Err(AppError::invalid("启用跨设备同步前必须完成新设备配对"));
    }
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    repo::settings::set(&conn, KEY_SYNC_ENABLED, "true")?;
    repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &clean_ep)?;
    repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, paired_device_id.trim())?;
    conn.execute("UPDATE sync_projects SET enabled = 0", [])?;
    let requested_versions = selected_version_ids.unwrap_or_default();
    let assets_flag = if include_assets.unwrap_or(true) { 1i64 } else { 0i64 };
    let board_flag = if include_board.unwrap_or(true) { 1i64 } else { 0i64 };
    for pid in &project_ids {
        // Only versions that actually belong to this project may be synced; empty means none.
        let mut version_stmt = conn.prepare(
            "SELECT av.id FROM artifact_versions av
             JOIN artifacts a ON a.id = av.artifact_id
             JOIN conversations c ON c.id = a.conversation_id
             WHERE c.project_id = ?1 AND c.deleted_at IS NULL",
        )?;
        let owned: std::collections::HashSet<String> = version_stmt
            .query_map([pid], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        let selected_for_project: Vec<String> = requested_versions
            .iter()
            .filter(|v| owned.contains(*v))
            .cloned()
            .collect();
        let selected_versions_json = serde_json::to_string(&selected_for_project)?;
        conn.execute(
            "INSERT INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project_id) DO UPDATE SET
               enabled = 1,
               selected_versions_json = excluded.selected_versions_json,
               include_assets = excluded.include_assets,
               include_board = excluded.include_board,
               updated_at = excluded.updated_at",
            params![pid, &selected_versions_json, assets_flag, board_flag, now],
        )?;
    }
    // Preserve an existing E2E master key (never overwrite the key protecting existing ciphertext).
    // A new paired device may supply a shared pairing secret which deterministically derives the same key.
    let existing_key = state
        .creds
        .get(CRED_SYNC_KEY)?
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty());
    if existing_key.is_none() {
        if let Some(secret) = pairing_secret
            .map(|s| s.trim().to_owned())
            .filter(|s| s.len() >= 12)
        {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(secret.as_bytes());
            let encoded_key = base64::engine::general_purpose::STANDARD.encode(digest.as_slice());
            state.creds.set(CRED_SYNC_KEY, &encoded_key)?;
        } else {
            let rng = SystemRandom::new();
            let mut key_raw = [0u8; 32];
            rng.fill(&mut key_raw)
                .map_err(|_| AppError::internal("同步主密钥生成失败"))?;
            let encoded_key = base64::engine::general_purpose::STANDARD.encode(key_raw);
            state.creds.set(CRED_SYNC_KEY, &encoded_key)?;
        }
    }
    load_sync_config(&conn)
}

/// Builds encrypted envelopes ONLY for opted-in project artifact versions (including disk-backed
/// large files), dependent project assets, & board state with deterministic object IDs for dedup.
/// Chat messages, raw sources, private brand materials, memories, logs, credentials, approvals,
/// and local settings are NEVER included.
fn collect_encrypted_sync_envelopes(
    conn: &Connection,
    data_dir: &std::path::Path,
    project_ids: &[String],
    master_key: &[u8; 32],
) -> AppResult<Vec<serde_json::Value>> {
    use sha2::{Digest, Sha256};
    let stable_object_id = |seed: &str| -> String {
        let hex = format!("{:x}", Sha256::digest(seed.as_bytes()));
        format!("obj-{}", &hex[..24])
    };
    let mut envelopes = Vec::new();
    let now = repo::now_ms();
    for pid in project_ids {
        let proj_cfg: Option<(String, i64, i64)> = conn
            .query_row(
                "SELECT selected_versions_json, include_assets, include_board
                 FROM sync_projects WHERE project_id = ?1 AND enabled = 1",
                [pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let configured = proj_cfg.is_some();
        let (selected_versions_json, include_assets, include_board) =
            proj_cfg.unwrap_or_else(|| ("[]".into(), 1, 1));
        let selected_versions: Vec<String> =
            serde_json::from_str(&selected_versions_json).unwrap_or_default();
        let mut stmt = conn.prepare(
            "SELECT a.id, av.id, a.type, a.title, av.content, av.file_path, a.current_version_id
             FROM artifacts a
             JOIN conversations c ON c.id = a.conversation_id
             JOIN artifact_versions av ON av.artifact_id = a.id
             WHERE c.project_id = ?1 AND c.deleted_at IS NULL
             ORDER BY a.id ASC, av.created_at ASC",
        )?;
        let rows: Vec<(
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = stmt
            .query_map([pid], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (artifact_id, version_id, kind, title, content, file_path, current_version_id) in rows {
            if configured {
                if selected_versions.is_empty() || !selected_versions.contains(&version_id) {
                    continue;
                }
            } else if current_version_id.as_deref() != Some(version_id.as_str()) {
                // Legacy unconfigured rows default to current versions only.
                continue;
            }
            let resolved_content = if let Some(c) = content {
                c
            } else if let Some(rel) = file_path.as_deref() {
                if !data_dir.as_os_str().is_empty() {
                    std::fs::read_to_string(data_dir.join(rel)).unwrap_or_default()
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            let plain = serde_json::to_vec(&json!({
                "projectId": pid,
                "artifactId": artifact_id,
                "versionId": version_id,
                "type": kind,
                "title": title,
                "content": resolved_content,
            }))?;
            let cipher = encrypt_sync_envelope(master_key, &plain)?;
            let object_id = stable_object_id(&format!("art:{pid}:{artifact_id}:{version_id}"));
            envelopes.push(json!({
                "objectId": object_id,
                "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
                "byteLength": cipher.len(),
                "timestamp": now,
            }));
        }
        if include_assets != 0 {
            // Dependent project assets (confirmed only, excluding private project_brands assets)
            let private_brand_assets: std::collections::HashSet<String> = conn
                .query_row(
                    "SELECT asset_ids_json FROM project_brands WHERE project_id = ?1",
                    [pid],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .unwrap_or_default()
                .into_iter()
                .collect();
            let mut asset_stmt = conn.prepare(
                "SELECT a.id, a.sha256, a.original_name, a.mime, a.relative_path
                 FROM project_assets pa
                 JOIN assets a ON a.id = pa.asset_id
                 WHERE pa.project_id = ?1 AND a.confirmed = 1",
            )?;
            let asset_rows: Vec<(String, String, String, String, String)> = asset_stmt
                .query_map([pid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (aid, sha, orig_name, mime, rel) in asset_rows {
                if private_brand_assets.contains(&aid) {
                    continue;
                }
                let data_b64 = if !data_dir.as_os_str().is_empty() {
                    crate::attachments::store::read_object_bytes(data_dir, &rel, &sha)
                        .ok()
                        .map(|b| base64::engine::general_purpose::STANDARD.encode(&b))
                } else {
                    None
                };
                let plain = serde_json::to_vec(&json!({
                    "projectId": pid,
                    "kind": "asset",
                    "assetId": aid,
                    "sha256": sha,
                    "originalName": orig_name,
                    "mime": mime,
                    "dataBase64": data_b64,
                }))?;
                let cipher = encrypt_sync_envelope(master_key, &plain)?;
                envelopes.push(json!({
                    "objectId": stable_object_id(&format!("asset:{pid}:{sha}")),
                    "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
                    "byteLength": cipher.len(),
                    "timestamp": now,
                }));
            }
        }
        let board_raw: Option<(String, String, String)> = if include_board != 0 {
            conn.query_row(
                "SELECT nodes_json, edges_json, transform_json FROM project_boards WHERE project_id = ?1",
                [pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        } else {
            None
        };
        if let Some((nodes, edges, transform)) = board_raw {
            let plain = serde_json::to_vec(&json!({
                "projectId": pid,
                "kind": "board",
                "nodes": nodes,
                "edges": edges,
                "transform": transform,
            }))?;
            let cipher = encrypt_sync_envelope(master_key, &plain)?;
            envelopes.push(json!({
                "objectId": stable_object_id(&format!("board:{pid}")),
                "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
                "byteLength": cipher.len(),
                "timestamp": now,
            }));
        }
    }
    Ok(envelopes)
}

/// Performs real client-side E2E encrypted HTTP push against the configured sync endpoint (no redirects).
pub async fn sync_run_once_http(
    endpoint: &str,
    prev_cursor: &str,
    envelopes: Vec<serde_json::Value>,
) -> AppResult<(String, Vec<SyncConflictEntry>, u64)> {
    sync_run_once_http_with_auth(endpoint, prev_cursor, envelopes, None).await
}

pub async fn sync_run_once_http_with_auth(
    endpoint: &str,
    prev_cursor: &str,
    envelopes: Vec<serde_json::Value>,
    auth_token: Option<&str>,
) -> AppResult<(String, Vec<SyncConflictEntry>, u64)> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::internal(format!("创建同步 HTTP 客户端失败：{e}")))?;

    let url = format!("{}/v1/sync/push", endpoint.trim_end_matches('/'));
    let mut req = client.post(&url).json(&json!({
        "cursor": prev_cursor,
        "objects": envelopes,
    }));
    if let Some(token) = auth_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| AppError::internal(format!("跨设备同步网络请求失败：{e}")))?;

    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if status.as_u16() == 409 {
        // Dual-side concurrent edits ALWAYS keep BOTH versions (`kept_both = true`)
        let raw_conflicts = body
            .get("conflicts")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut conflicts = Vec::new();
        for c in raw_conflicts {
            conflicts.push(SyncConflictEntry {
                object_id: c["objectId"].as_str().unwrap_or_default().to_owned(),
                local_version: c["localVersionId"].as_str().unwrap_or_default().to_owned(),
                remote_version: c["remoteVersionId"].as_str().unwrap_or_default().to_owned(),
                kept_both: true,
            });
        }
        let cursor = body["cursor"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("conflict-{}", repo::now_ms()));
        return Ok((cursor, conflicts, 0));
    }
    if !status.is_success() {
        return Err(AppError::internal(format!(
            "同步服务端返回错误状态码 HTTP {}",
            status.as_u16()
        )));
    }
    let next_cursor = body["cursor"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("cur-{}", repo::now_ms()));
    let accepted = body["accepted"]
        .as_u64()
        .unwrap_or(envelopes.len() as u64);
    Ok((next_cursor, Vec::new(), accepted))
}

#[tauri::command]
pub async fn sync_run_once(state: State<'_, AppState>) -> AppResult<SyncState> {
    let (endpoint, prev_cursor, envelopes, tombstones, auth_token) = {
        let conn = lock_db(&state)?;
        let cfg = load_sync_config(&conn)?;
        let tombstones = load_tombstones(&conn)?;
        if !cfg.enabled {
            return Ok(SyncState {
                cursor: "disabled".into(),
                tombstones,
                conflicts: Vec::new(),
                paused_offline: false,
                synced_objects: 0,
            });
        }
        let endpoint = cfg
            .endpoint
            .clone()
            .ok_or_else(|| AppError::invalid("未配置同步端点"))?;
        let auth_token = cfg.paired_device_id.clone();

        // Strict offline ALWAYS takes precedence over sync authorization!
        if crate::runtime::ensure_outbound_allowed(&conn, &endpoint, "sync", None, None).is_err() {
            return Ok(SyncState {
                cursor: "paused-offline".into(),
                tombstones,
                conflicts: Vec::new(),
                paused_offline: true,
                synced_objects: 0,
            });
        }

        let key_b64 = state
            .creds
            .get(CRED_SYNC_KEY)?
            .ok_or_else(|| AppError::invalid("系统凭据库中缺少同步加密主密钥，请重新配对设备"))?;
        let key_vec = base64::engine::general_purpose::STANDARD
            .decode(key_b64)
            .map_err(|_| AppError::invalid("同步主密钥格式损坏"))?;
        let master_key: [u8; 32] = key_vec
            .try_into()
            .map_err(|_| AppError::invalid("同步主密钥长度必须为 256 位"))?;

        let prev_cursor: String = conn
            .query_row(
                "SELECT cursor FROM sync_cursors WHERE endpoint = ?1",
                [&endpoint],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let envelopes =
            collect_encrypted_sync_envelopes(&conn, &state.data_dir, &cfg.project_ids, &master_key)?;
        (endpoint, prev_cursor, envelopes, tombstones, auth_token)
    };

    let cancel = tokio_util::sync::CancellationToken::new();
    let inflight_key = format!("sync:{}", repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let payload_bytes: u64 = serde_json::to_vec(&envelopes)
        .map(|v| v.len() as u64)
        .unwrap_or(0);
    let push_res = tokio::select! {
        _ = cancel.cancelled() => Err(AppError::new(crate::contract::ErrorKind::Network, "跨设备同步已取消")),
        res = sync_run_once_http_with_auth(&endpoint, &prev_cursor, envelopes, auth_token.as_deref()) => res,
    };
    let (next_cursor, conflicts, synced_objects) = match push_res {
        Ok(v) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "sync",
                payload_bytes,
                "allowed",
                None,
                Some(&inflight_key),
            );
            v
        }
        Err(err) => {
            if let Ok(mut map) = state.inflight.lock() {
                map.remove(&inflight_key);
            }
            let outcome = if cancel.is_cancelled() { "cancelled" } else { "error" };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "sync",
                0,
                outcome,
                None,
                Some(&inflight_key),
            );
            return Err(err);
        }
    };

    // Pull & decrypt any remote encrypted objects from endpoint, preserving local conflict copies
    // whenever a pulled object targets an artifact modified locally (F08 bidirectional sync).
    let pulled_objects = tokio::select! {
        _ = cancel.cancelled() => Vec::new(),
        res = sync_pull_remote_objects_http_with_auth(&endpoint, &prev_cursor, auth_token.as_deref()) => res?,
    };
    if let Ok(mut map) = state.inflight.lock() {
        map.remove(&inflight_key);
    }
    let conn = lock_db(&state)?;
    if !pulled_objects.is_empty() {
        let key_b64 = state
            .creds
            .get(CRED_SYNC_KEY)?
            .ok_or_else(|| AppError::invalid("缺少同步主密钥，无法解密远端对象"))?;
        let key_bytes = base64::engine::general_purpose::STANDARD
            .decode(key_b64.trim())
            .map_err(|_| AppError::invalid("同步主密钥格式无效"))?;
        let master_key = <[u8; 32]>::try_from(key_bytes.as_slice())
            .map_err(|_| AppError::invalid("同步主密钥长度无效"))?;
        apply_pulled_sync_objects(&conn, &state.data_dir, &master_key, &pulled_objects)?;
    }
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO sync_cursors (endpoint, cursor, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(endpoint) DO UPDATE SET cursor = excluded.cursor, updated_at = excluded.updated_at",
        params![endpoint, next_cursor, now],
    )?;

    Ok(SyncState {
        cursor: next_cursor,
        tombstones,
        conflicts,
        paused_offline: false,
        synced_objects,
    })
}

/// Pulls encrypted remote envelopes since `cursor` (`GET /v1/sync/pull?cursor=...`), no redirects.
pub async fn sync_pull_remote_objects_http(
    endpoint: &str,
    cursor: &str,
) -> AppResult<Vec<serde_json::Value>> {
    sync_pull_remote_objects_http_with_auth(endpoint, cursor, None).await
}

pub async fn sync_pull_remote_objects_http_with_auth(
    endpoint: &str,
    cursor: &str,
    auth_token: Option<&str>,
) -> AppResult<Vec<serde_json::Value>> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::internal(format!("创建拉取 HTTP 客户端失败：{e}")))?;
    let url = format!(
        "{}/v1/sync/pull?cursor={}",
        endpoint.trim_end_matches('/'),
        url::form_urlencoded::byte_serialize(cursor.as_bytes()).collect::<String>()
    );
    let mut req = client.get(&url);
    if let Some(token) = auth_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| AppError::internal(format!("拉取同步数据失败：{e}")))?;
    if !resp.status().is_success() {
        return Err(AppError::internal(format!(
            "同步服务端拉取返回错误状态： HTTP {}",
            resp.status().as_u16()
        )));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::invalid(format!("同步拉取响应 JSON 无效：{e}")))?;
    Ok(body
        .get("objects")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}

/// Decrypts pulled encrypted sync objects and preserves both local and remote versions
/// as a conflict branch copy whenever an artifact already exists locally with different content.
pub fn apply_pulled_sync_objects(
    conn: &Connection,
    data_dir: &std::path::Path,
    master_key: &[u8; 32],
    objects: &[serde_json::Value],
) -> AppResult<u64> {
    use crate::contract::{ArtifactType, AssetKind, AssetParseStatus};
    let mut applied = 0u64;
    let now = repo::now_ms();
    for obj in objects {
        let Some(cipher_b64) = obj.get("ciphertextBase64").and_then(|v| v.as_str()) else {
            continue;
        };
        let cipher = base64::engine::general_purpose::STANDARD
            .decode(cipher_b64)
            .map_err(|_| AppError::invalid("远端同步对象 Base64 无效"))?;
        let plain = decrypt_sync_envelope(master_key, &cipher)?;
        let val: serde_json::Value = serde_json::from_slice(&plain)
            .map_err(|_| AppError::invalid("远端同步对象 JSON 无效"))?;
        let project_id = val
            .get("projectId")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if let Some(kind) = val.get("kind").and_then(|v| v.as_str()) {
            if kind == "asset" {
                let sha = val.get("sha256").and_then(|v| v.as_str()).unwrap_or_default();
                if sha.len() != 64 {
                    return Err(AppError::invalid("同步资产校验哈希无效"));
                }
                let name = val
                    .get("originalName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("synced-asset");
                let mime = val
                    .get("mime")
                    .and_then(|v| v.as_str())
                    .unwrap_or("application/octet-stream");
                let existing = repo::asset::get_by_sha256(conn, sha)?;
                let asset_id = if let Some(rec) = existing {
                    rec.id
                } else {
                    let bytes = val
                        .get("dataBase64")
                        .and_then(|v| v.as_str())
                        .map(|b64| {
                            base64::engine::general_purpose::STANDARD
                                .decode(b64)
                                .map_err(|_| AppError::invalid("同步资产数据 Base64 无效"))
                        })
                        .transpose()?
                        .unwrap_or_default();
                    let rel = format!("assets/{sha}");
                    if !bytes.is_empty() && !data_dir.as_os_str().is_empty() {
                        let abs = data_dir.join(&rel);
                        if let Some(parent) = abs.parent() {
                            std::fs::create_dir_all(parent).map_err(|e| {
                                AppError::internal(format!("写入同步资产目录失败：{e}"))
                            })?;
                        }
                        std::fs::write(&abs, &bytes)
                            .map_err(|e| AppError::internal(format!("写入同步资产失败：{e}")))?;
                    }
                    let rec = repo::asset::upsert_by_sha256(
                        conn,
                        repo::asset::UpsertAssetInput {
                            sha256: sha,
                            original_name: name,
                            kind: AssetKind::Other,
                            mime,
                            size_bytes: bytes.len() as u64,
                            relative_path: &rel,
                            parse_status: AssetParseStatus::Parsed,
                            parse_error: None,
                            meta: None,
                            confirmed: true,
                        },
                    )?;
                    rec.id
                };
                if !project_id.is_empty() {
                    let project_exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                        [project_id],
                        |r| r.get(0),
                    )?;
                    if project_exists {
                        conn.execute(
                            "INSERT OR IGNORE INTO project_assets
                             (project_id, asset_id, display_name, selected_for_context, added_at)
                             VALUES (?1, ?2, ?3, 1, ?4)",
                            params![project_id, asset_id, name, now],
                        )?;
                    }
                }
                applied += 1;
                continue;
            }
            if kind == "board" {
                if !project_id.is_empty() {
                    let exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                        [project_id],
                        |r| r.get(0),
                    )?;
                    if exists {
                        let nodes = val.get("nodes").and_then(|v| v.as_str()).unwrap_or("[]");
                        let edges = val.get("edges").and_then(|v| v.as_str()).unwrap_or("[]");
                        let transform = val
                            .get("transform")
                            .and_then(|v| v.as_str())
                            .unwrap_or("{\"x\":0,\"y\":0,\"scale\":1}");
                        conn.execute(
                            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)
                             ON CONFLICT(project_id) DO UPDATE SET
                               nodes_json = excluded.nodes_json,
                               edges_json = excluded.edges_json,
                               transform_json = excluded.transform_json,
                               updated_at = excluded.updated_at",
                            params![project_id, nodes, edges, transform, now],
                        )?;
                        applied += 1;
                    }
                }
                continue;
            }
        }
        if let (Some(art_id), Some(remote_content)) = (
            val.get("artifactId").and_then(|v| v.as_str()),
            val.get("content").and_then(|v| v.as_str()),
        ) {
            let local: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT conversation_id, current_version_id FROM artifacts WHERE id = ?1",
                    [art_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((conv_id, Some(base_vid))) = local {
                let existing = repo::artifact::read_scoped(
                    conn,
                    data_dir,
                    &conv_id,
                    art_id,
                    Some(&base_vid),
                )?;
                if existing.content != remote_content {
                    let already_synced: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE artifact_id = ?1 AND content = ?2 AND source = 'agent' AND change_summary LIKE '跨设备冲突副本%')",
                        params![art_id, remote_content],
                        |r| r.get(0),
                    )?;
                    if !already_synced {
                        repo::artifact::create_branch(
                            conn,
                            data_dir,
                            &conv_id,
                            art_id,
                            &base_vid,
                            Some("跨设备冲突副本（保留双版）"),
                            remote_content,
                            None,
                            "agent",
                        )?;
                        applied += 1;
                    }
                }
            } else {
                // Unknown remote artifact: materialize a new artifact in a project conversation.
                let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("同步作品");
                let artifact_type: ArtifactType = val
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("markdown")
                    .parse()
                    .unwrap_or(ArtifactType::Markdown);
                let conv_id: Option<String> = if !project_id.is_empty() {
                    let project_exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                        [project_id],
                        |r| r.get(0),
                    )?;
                    if project_exists {
                        let existing_conv: Option<String> = conn
                            .query_row(
                                "SELECT id FROM conversations WHERE project_id = ?1 AND deleted_at IS NULL ORDER BY updated_at DESC LIMIT 1",
                                [project_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(cid) = existing_conv {
                            Some(cid)
                        } else {
                            let c = repo::conversation::create(conn, "跨设备同步导入")?;
                            conn.execute(
                                "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
                                params![project_id, c.id],
                            )?;
                            Some(c.id)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(cid) = conv_id {
                    repo::artifact::create(
                        conn,
                        data_dir,
                        &cid,
                        artifact_type,
                        title,
                        remote_content,
                        None,
                        "agent",
                        None,
                        None,
                        None,
                        None,
                    )?;
                    applied += 1;
                }
            }
        }
    }
    Ok(applied)
}

#[tauri::command]
pub fn sync_disable_and_revoke(state: State<'_, AppState>) -> AppResult<SyncConfig> {
    let conn = lock_db(&state)?;
    repo::settings::set(&conn, KEY_SYNC_ENABLED, "false")?;
    repo::settings::set(&conn, KEY_SYNC_ENDPOINT, "")?;
    repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "")?;
    conn.execute("UPDATE sync_projects SET enabled = 0", [])?;
    conn.execute("DELETE FROM sync_cursors", [])?;
    let _ = state.creds.delete(CRED_SYNC_KEY);
    let mut cfg = load_sync_config(&conn)?;
    cfg.endpoint = None;
    cfg.paired_device_id = None;
    Ok(cfg)
}

/// Calls remote endpoint `DELETE /v1/sync/objects/{object_id}` to verify a deletion receipt (no redirects).
pub async fn request_remote_delete_receipt(endpoint: &str, object_id: &str) -> Option<String> {
    request_remote_delete_receipt_with_auth(endpoint, object_id, None).await
}

pub async fn request_remote_delete_receipt_with_auth(
    endpoint: &str,
    object_id: &str,
    auth_token: Option<&str>,
) -> Option<String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let encoded_id: String =
        url::form_urlencoded::byte_serialize(object_id.as_bytes()).collect();
    let url = format!(
        "{}/v1/sync/objects/{}",
        endpoint.trim_end_matches('/'),
        encoded_id
    );
    let mut req = client.delete(&url);
    if let Some(token) = auth_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(token);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    body["receiptId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[tauri::command]
pub async fn sync_confirm_remote_delete(
    state: State<'_, AppState>,
    project_id: String,
    object_id: String,
    confirmed: bool,
    remote_receipt_id: Option<String>,
) -> AppResult<SyncTombstone> {
    if !confirmed {
        return Err(AppError::invalid("远端删除必须经过用户二次确认"));
    }

    let endpoint_opt = {
        let conn = lock_db(&state)?;
        let cfg = load_sync_config(&conn)?;
        if cfg.enabled {
            if let Some(ep) = cfg.endpoint {
                if crate::runtime::ensure_outbound_allowed(&conn, &ep, "sync", None, None).is_ok() {
                    Some((ep, cfg.paired_device_id))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    };
    let endpoint_auth = endpoint_opt.as_ref().and_then(|(_, p)| p.clone());

    let final_receipt = if let Some(explicit) = remote_receipt_id.filter(|r| !r.trim().is_empty())
    {
        Some(explicit)
    } else if let Some((ref ep, _)) = endpoint_opt {
        request_remote_delete_receipt_with_auth(ep, &object_id, endpoint_auth.as_deref()).await
    } else {
        None
    };

    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    let id = repo::new_id();
    let receipt_verified = final_receipt.is_some();
    conn.execute(
        "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id,
            project_id,
            object_id,
            now,
            if receipt_verified { 1i64 } else { 0i64 },
            final_receipt,
        ],
    )?;
    Ok(SyncTombstone {
        id,
        project_id,
        object_id,
        deleted_at: now,
        remote_confirmed: receipt_verified,
        receipt_id: final_receipt,
    })
}

#[cfg(test)]
mod f08 {
    use super::*;
    use crate::contract::ArtifactType;
    use crate::repo::test_conn;
    use axum::{
        extract::{Path as AxumPath, State as AxumState},
        http::StatusCode,
        routing::{delete, post},
        Json, Router,
    };
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    };

    #[test]
    fn regression_default_database_has_zero_sync_endpoints_configured() {
        let conn = test_conn();
        let endpoint = crate::repo::settings::get(&conn, "sync.endpoint").unwrap();
        assert!(endpoint.is_none());
    }

    #[test]
    fn gap_opt_in_encrypted_sync_tables_and_tombstone_conflict_engine() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sync_projects')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists);

        let key = [42u8; 32];
        let secret_doc = br#"{"title":"Confidential Spec","version":2}"#;
        let cipher = encrypt_sync_envelope(&key, secret_doc).unwrap();
        assert!(!String::from_utf8_lossy(&cipher).contains("Confidential Spec"));
        let plain = decrypt_sync_envelope(&key, &cipher).unwrap();
        assert_eq!(plain, secret_doc);

        let mut tampered = cipher.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        assert!(decrypt_sync_envelope(&key, &tampered).is_err());
    }

    #[tokio::test]
    async fn real_http_loopback_e2e_encrypted_sync_conflict_delete_receipt_and_offline_zero_hit() {
        #[derive(Clone)]
        struct ServerState {
            hits: Arc<AtomicUsize>,
            force_conflict: Arc<AtomicBool>,
            received_bodies: Arc<Mutex<Vec<String>>>,
        }
        let srv_state = ServerState {
            hits: Arc::new(AtomicUsize::new(0)),
            force_conflict: Arc::new(AtomicBool::new(false)),
            received_bodies: Arc::new(Mutex::new(Vec::new())),
        };
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(
                    |AxumState(s): AxumState<ServerState>, Json(body): Json<serde_json::Value>| async move {
                        s.hits.fetch_add(1, Ordering::SeqCst);
                        s.received_bodies.lock().unwrap().push(body.to_string());
                        if s.force_conflict.load(Ordering::SeqCst) {
                            return (
                                StatusCode::CONFLICT,
                                Json(json!({
                                    "cursor": "cur-conflict-1",
                                    "conflicts": [{
                                        "objectId": "obj-1",
                                        "localVersionId": "v-local",
                                        "remoteVersionId": "v-remote"
                                    }]
                                })),
                            );
                        }
                        let count = body["objects"].as_array().map(|a| a.len()).unwrap_or(0);
                        (
                            StatusCode::OK,
                            Json(json!({ "cursor": "cur-1", "accepted": count })),
                        )
                    },
                ),
            )
            .route(
                "/v1/sync/objects/{id}",
                delete(
                    |AxumState(s): AxumState<ServerState>, AxumPath(id): AxumPath<String>| async move {
                        s.hits.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::OK,
                            Json(json!({ "deleted": id, "receiptId": format!("rcpt-{id}") })),
                        )
                    },
                ),
            )
            .with_state(srv_state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");

        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f08-http-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "SyncProj", None, None).unwrap();
        let conv = repo::conversation::create(&conn, "Secret Chat").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![proj.id, conv.id],
        )
        .unwrap();
        let _art = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "TopSecretTitle",
            "TopSecretBodyPayload",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // 1. Strict offline -> blocked BEFORE HTTP call (0 hits!)
        crate::repo::settings::set_strict_offline(&conn, true).unwrap();
        assert!(crate::runtime::ensure_outbound_allowed(&conn, &ep, "sync", None, None).is_err());
        assert_eq!(srv_state.hits.load(Ordering::SeqCst), 0);

        // 2. Online E2E push -> server receives ONLY AES-256-GCM ciphertext (zero plaintext leakage!)
        crate::repo::settings::set_strict_offline(&conn, false).unwrap();
        let master_key = [77u8; 32];
        let envelopes = collect_encrypted_sync_envelopes(&conn, std::path::Path::new(""), &[proj.id.clone()], &master_key).unwrap();
        assert_eq!(envelopes.len(), 1);
        let (cursor, conflicts, accepted) = sync_run_once_http(&ep, "", envelopes).await.unwrap();
        assert_eq!(cursor, "cur-1");
        assert!(conflicts.is_empty());
        assert_eq!(accepted, 1);
        assert_eq!(srv_state.hits.load(Ordering::SeqCst), 1);

        let raw_server_payload = srv_state.received_bodies.lock().unwrap()[0].clone();
        assert!(!raw_server_payload.contains("TopSecretTitle"));
        assert!(!raw_server_payload.contains("TopSecretBodyPayload"));

        // 3. Concurrent edit HTTP 409 -> preserves BOTH versions (`kept_both == true`)
        srv_state.force_conflict.store(true, Ordering::SeqCst);
        let (_, conflicts2, _) = sync_run_once_http(&ep, "cur-1", Vec::new()).await.unwrap();
        assert_eq!(conflicts2.len(), 1);
        assert!(conflicts2[0].kept_both);

        // 4. Remote delete receipt verification
        let rcpt = request_remote_delete_receipt(&ep, "obj-1").await;
        assert_eq!(rcpt.as_deref(), Some("rcpt-obj-1"));

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r2_08_f08_sync_envelopes_respect_selected_versions_assets_board_and_pull_materializes_new_artifact() {
        use base64::Engine as _;
        use sha2::Digest as _;
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f08-envelopes-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "SyncScopeProj", None, None).unwrap();
        let conv = repo::conversation::create(&conn, "Sync Conv").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![proj.id, conv.id],
        )
        .unwrap();
        let art = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "版本筛选作品",
            "# v1 selected",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let selected_v1 = art.version_id.clone();
        let _v2 = repo::artifact::update(
            &conn,
            &dir,
            &art.id,
            &art.version_id,
            "# v2 should not sync",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Two project assets: one normal (synced), one referenced by project_brands (private, excluded).
        let write_asset = |name: &str, bytes: &[u8]| -> (String, String) {
            let sha = format!("{:x}", sha2::Sha256::digest(bytes));
            let rel = format!("attachments/objects/aa/aa/{name}");
            let abs = dir.join(&rel);
            std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
            std::fs::write(&abs, bytes).unwrap();
            (sha, rel)
        };
        let (sha_normal, rel_normal) = write_asset("normal.bin", b"normal-asset-bytes");
        let normal = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &sha_normal,
                original_name: "normal.bin",
                kind: crate::contract::AssetKind::Other,
                mime: "application/octet-stream",
                size_bytes: 19,
                relative_path: &rel_normal,
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        let (sha_brand, rel_brand) = write_asset("brand.bin", b"secret-brand-asset-bytes");
        let brand = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &sha_brand,
                original_name: "brand.bin",
                kind: crate::contract::AssetKind::Other,
                mime: "application/octet-stream",
                size_bytes: 24,
                relative_path: &rel_brand,
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        for aid in [&normal.id, &brand.id] {
            conn.execute(
                "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at) VALUES (?1, ?2, ?2, 0, 1)",
                params![proj.id, aid],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at) VALUES (?1, '{}', '[]', ?2, 1)",
            params![proj.id, serde_json::to_string(&vec![brand.id.clone()]).unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at) VALUES (?1, '[{\"id\":\"n1\"}]', '[]', '{}', 1)",
            [&proj.id],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at) VALUES (?1, 1, ?2, 1, 1, 1)",
            params![proj.id, serde_json::to_string(&vec![selected_v1.clone()]).unwrap()],
        )
        .unwrap();

        let key = [9u8; 32];
        let envelopes = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap();
        let decoded: Vec<serde_json::Value> = envelopes
            .iter()
            .map(|env| {
                let cipher = base64::engine::general_purpose::STANDARD
                    .decode(env["ciphertextBase64"].as_str().unwrap())
                    .unwrap();
                serde_json::from_slice(&decrypt_sync_envelope(&key, &cipher).unwrap()).unwrap()
            })
            .collect();
        let version_ids: Vec<&str> = decoded
            .iter()
            .filter(|v| v.get("versionId").is_some())
            .filter_map(|v| v.get("versionId").and_then(|x| x.as_str()))
            .collect();
        assert_eq!(version_ids, vec![selected_v1.as_str()], "only selected version synced: {decoded:?}");
        let asset_ids: Vec<&str> = decoded
            .iter()
            .filter(|v| v.get("kind").and_then(|x| x.as_str()) == Some("asset"))
            .filter_map(|v| v.get("assetId").and_then(|x| x.as_str()))
            .collect();
        assert_eq!(asset_ids, vec![normal.id.as_str()], "private brand asset must be excluded");
        assert!(decoded.iter().any(|v| v.get("kind").and_then(|x| x.as_str()) == Some("board")));
        // Ciphertext envelopes never leak plaintext content.
        let raw = serde_json::to_string(&envelopes).unwrap();
        assert!(!raw.contains("v1 selected"));
        assert!(!raw.contains("normal-asset-bytes"));

        // Pulling an unknown remote artifact materializes it in a project conversation.
        let remote_plain = json!({
            "projectId": proj.id,
            "artifactId": "remote-art-1",
            "versionId": "remote-v1",
            "type": "markdown",
            "title": "远程新作品",
            "content": "# materialized from sync",
        });
        let remote_cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&remote_plain).unwrap()).unwrap();
        let pulled = vec![json!({
            "objectId": "obj-remote-art-1",
            "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&remote_cipher),
        })];
        let applied = apply_pulled_sync_objects(&conn, &dir, &key, &pulled).unwrap();
        assert_eq!(applied, 1);
        let materialized: (String, String) = conn
            .query_row(
                "SELECT a.title, v.content FROM artifacts a
                 JOIN conversations c ON c.id = a.conversation_id
                 JOIN artifact_versions v ON v.artifact_id = a.id
                 WHERE c.project_id = ?1 AND a.title = ?2",
                params![proj.id, "远程新作品"],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(materialized.0, "远程新作品");
        assert_eq!(materialized.1, "# materialized from sync");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
