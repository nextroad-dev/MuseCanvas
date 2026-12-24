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
    AppError, AppResult, SyncConfig, SyncConflictEntry, SyncProjectScope, SyncScopePreview,
    SyncState, SyncTombstone,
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
    let mut stmt = conn.prepare(
        "SELECT project_id, selected_versions_json, include_assets, include_board
         FROM sync_projects WHERE enabled = 1 ORDER BY project_id ASC",
    )?;
    let scope_rows: Vec<SyncProjectScope> = stmt
        .query_map([], |r| {
            let versions_json: String = r.get(1)?;
            Ok(SyncProjectScope {
                project_id: r.get(0)?,
                selected_version_ids: serde_json::from_str(&versions_json).unwrap_or_default(),
                include_assets: r.get::<_, i64>(2)? != 0,
                include_board: r.get::<_, i64>(3)? != 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let project_ids: Vec<String> = scope_rows.iter().map(|s| s.project_id.clone()).collect();
    Ok(SyncConfig {
        enabled,
        endpoint,
        project_ids,
        paired_device_id,
        project_scopes: scope_rows,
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

fn project_owned_versions(
    conn: &Connection,
    project_id: &str,
) -> AppResult<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT av.id FROM artifact_versions av
         JOIN artifacts a ON a.id = av.artifact_id
         JOIN conversations c ON c.id = a.conversation_id
         WHERE c.project_id = ?1 AND c.deleted_at IS NULL",
    )?;
    let versions = stmt
        .query_map([project_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(versions)
}

fn private_brand_asset_ids(
    conn: &Connection,
    project_id: &str,
) -> AppResult<std::collections::HashSet<String>> {
    let ids: std::collections::HashSet<String> = conn
        .query_row(
            "SELECT asset_ids_json FROM project_brands WHERE project_id = ?1",
            [project_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .collect();
    Ok(ids)
}

/// Project assets eligible for sync: confirmed assets scoped to the project, excluding
/// assets referenced by private project brands. Upload and preview share this query so the
/// previewed manifest always matches what is actually encrypted and uploaded.
fn query_sync_scope_assets(
    conn: &Connection,
    project_id: &str,
) -> AppResult<(Vec<String>, Vec<String>)> {
    let private_brand_assets: std::collections::HashSet<String> = conn
        .query_row(
            "SELECT asset_ids_json FROM project_brands WHERE project_id = ?1",
            [project_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut stmt = conn.prepare(
        "SELECT a.id, a.sha256
         FROM project_assets pa
         JOIN assets a ON a.id = pa.asset_id
         WHERE pa.project_id = ?1 AND a.confirmed = 1
         ORDER BY a.id ASC",
    )?;
    let rows: Vec<(String, String)> = stmt
        .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut included_assets = Vec::new();
    let mut included_shas = Vec::new();
    for (aid, sha) in rows {
        if private_brand_assets.contains(&aid) {
            continue;
        }
        included_assets.push(aid);
        included_shas.push(sha);
    }
    Ok((included_assets, included_shas))
}

#[tauri::command]
pub fn sync_preview_scope(
    state: State<'_, AppState>,
    project_id: String,
    selected_version_ids: Vec<String>,
    include_board: Option<bool>,
    include_assets: Option<bool>,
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
    let owned_versions = project_owned_versions(&conn, &project_id)?;
    let mut included_versions = Vec::new();
    let mut missing_dependencies = Vec::new();
    for vid in &selected_version_ids {
        if owned_versions.contains(vid) {
            included_versions.push(vid.clone());
        } else {
            missing_dependencies.push(format!("缺少作品版本 {vid}"));
        }
    }
    let (included_assets, _) = if include_assets.unwrap_or(false) {
        query_sync_scope_assets(&conn, &project_id)?
    } else {
        (Vec::new(), Vec::new())
    };

    Ok(SyncScopePreview {
        project_id,
        included_versions,
        included_assets,
        included_board: include_board.unwrap_or(false),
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
    let loopback = match parsed.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    let allowed = match parsed.scheme() {
        "https" => parsed.host().is_some(),
        "http" => loopback,
        _ => false,
    };
    if !allowed {
        return Err(AppError::invalid("跨设备同步端点必须使用 HTTPS（仅本机回环允许 HTTP）"));
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProjectScopeInput {
    pub project_id: String,
    #[serde(default)]
    pub selected_version_ids: Vec<String>,
    #[serde(default)]
    pub include_assets: bool,
    #[serde(default)]
    pub include_board: bool,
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
    project_scopes: Option<Vec<SyncProjectScopeInput>>,
) -> AppResult<SyncConfig> {
    sync_enable_inner(
        &state,
        endpoint,
        project_ids,
        paired_device_id,
        selected_version_ids,
        include_assets,
        include_board,
        pairing_secret,
        project_scopes,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_enable_inner(
    state: &AppState,
    endpoint: String,
    project_ids: Vec<String>,
    paired_device_id: String,
    selected_version_ids: Option<Vec<String>>,
    include_assets: Option<bool>,
    include_board: Option<bool>,
    pairing_secret: Option<String>,
    project_scopes: Option<Vec<SyncProjectScopeInput>>,
) -> AppResult<SyncConfig> {
    let clean_ep = validate_sync_endpoint(&endpoint)?;
    if paired_device_id.trim().is_empty() {
        return Err(AppError::invalid("启用跨设备同步前必须完成新设备配对"));
    }
    let conn = lock_db(state)?;
    let now = repo::now_ms();
    // Validate every project/version/scope BEFORE mutating any setting or row; then commit the
    // configuration atomically in one transaction so a failure never leaves partial activation.
    let requested_versions = selected_version_ids.unwrap_or_default();
    let legacy_assets = include_assets.unwrap_or(false);
    let legacy_board = include_board.unwrap_or(false);
    let scopes: Vec<SyncProjectScopeInput> = if let Some(scopes) = project_scopes {
        let allowed: std::collections::HashSet<String> = project_ids.iter().cloned().collect();
        if !allowed.is_empty() {
            for scope in &scopes {
                if !allowed.contains(&scope.project_id) {
                    return Err(AppError::invalid(format!(
                        "同步配置包含未在项目清单中的项目：{}",
                        scope.project_id
                    )));
                }
            }
        }
        scopes
    } else {
        project_ids
            .iter()
            .map(|pid| SyncProjectScopeInput {
                project_id: pid.clone(),
                selected_version_ids: requested_versions.clone(),
                include_assets: legacy_assets,
                include_board: legacy_board,
            })
            .collect()
    };
    let mut normalized: Vec<(String, String, i64, i64)> = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [&scope.project_id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(AppError::invalid(format!("待同步项目不存在：{}", scope.project_id)));
        }
        let owned = project_owned_versions(&conn, &scope.project_id)?;
        let mut selected_for_project: Vec<String> = Vec::new();
        for version_id in &scope.selected_version_ids {
            if owned.contains(version_id) && !selected_for_project.contains(version_id) {
                selected_for_project.push(version_id.clone());
            }
        }
        let selected_versions_json = serde_json::to_string(&selected_for_project)?;
        normalized.push((
            scope.project_id,
            selected_versions_json,
            if scope.include_assets { 1 } else { 0 },
            if scope.include_board { 1 } else { 0 },
        ));
    }
    // Prepare the E2E master key before touching DB state; existing keys are never overwritten.
    let existing_key = state
        .creds
        .get(CRED_SYNC_KEY)?
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty());
    if existing_key.is_none() {
        let new_key = if let Some(secret) = pairing_secret
            .map(|s| s.trim().to_owned())
            .filter(|s| s.len() >= 12)
        {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(secret.as_bytes());
            base64::engine::general_purpose::STANDARD.encode(digest.as_slice())
        } else {
            let rng = SystemRandom::new();
            let mut key_raw = [0u8; 32];
            rng.fill(&mut key_raw)
                .map_err(|_| AppError::internal("同步主密钥生成失败"))?;
            base64::engine::general_purpose::STANDARD.encode(key_raw)
        };
        state.creds.set(CRED_SYNC_KEY, &new_key)?;
    }
    let tx = conn.unchecked_transaction()?;
    repo::settings::set(&tx, KEY_SYNC_ENABLED, "true")?;
    repo::settings::set(&tx, KEY_SYNC_ENDPOINT, &clean_ep)?;
    repo::settings::set(&tx, KEY_SYNC_DEVICE_ID, paired_device_id.trim())?;
    tx.execute("UPDATE sync_projects SET enabled = 0", [])?;
    for (project_id, selected_versions_json, assets_flag, board_flag) in normalized {
        tx.execute(
            "INSERT INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project_id) DO UPDATE SET
               enabled = 1,
               selected_versions_json = excluded.selected_versions_json,
               include_assets = excluded.include_assets,
               include_board = excluded.include_board,
               updated_at = excluded.updated_at",
            params![project_id, &selected_versions_json, assets_flag, board_flag, now],
        )?;
    }
    tx.commit()?;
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
    ensure_sync_remote_map(conn)?;
    let stable_object_id = |seed: &str| -> String {
        let hex = format!("{:x}", Sha256::digest(seed.as_bytes()));
        format!("obj-{}", &hex[..24])
    };
    let mut envelopes = Vec::new();
    let now = repo::now_ms();
    for pid in project_ids {
        let Some((selected_versions_json, include_assets, include_board)) = conn
            .query_row(
                "SELECT selected_versions_json, include_assets, include_board
                 FROM sync_projects WHERE project_id = ?1 AND enabled = 1",
                [pid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
            )
            .optional()?
        else {
            // Explicit opt-in only: an unconfigured or disabled project never uploads anything.
            continue;
        };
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
            let _ = current_version_id;
            if selected_versions.is_empty() || !selected_versions.contains(&version_id) {
                continue;
            }
            if kind == "webapp" {
                return Err(AppError::invalid(
                    "网页产物暂不支持跨设备同步，请取消该版本的同步选择并使用项目迁移包",
                ));
            }
            let resolved_content = if let Some(c) = content {
                c
            } else if let Some(rel) = file_path.as_deref() {
                if data_dir.as_os_str().is_empty() {
                    return Err(AppError::invalid(format!(
                        "同步作品版本缺少磁盘数据目录，无法读取 blob：{rel}"
                    )));
                }
                std::fs::read_to_string(data_dir.join(rel)).map_err(|e| {
                    AppError::invalid(format!(
                        "同步作品版本缺少磁盘 blob 或无法读取：{rel} ({e})"
                    ))
                })?
            } else {
                return Err(AppError::invalid(
                    "同步作品版本既无内联内容也无磁盘 blob 路径",
                ));
            };
            // If this artifact/version was materialized from a remote object, re-use the remote
            // artifact/version identity for upload so the peer updates the existing object instead
            // of creating a duplicate materialized copy.
            let reverse_mapping: Option<(String, String)> = conn
                .query_row(
                    "SELECT remote_artifact_id, remote_version_id FROM sync_remote_artifacts
                     WHERE project_id = ?1 AND local_artifact_id = ?2 AND local_version_id = ?3
                     ORDER BY updated_at DESC LIMIT 1",
                    params![pid, &artifact_id, &version_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (wire_artifact_id, wire_version_id) = reverse_mapping
                .map(|(ra, rv)| (ra, rv))
                .unwrap_or_else(|| (artifact_id.clone(), version_id.clone()));
            let plain = serde_json::to_vec(&json!({
                "projectId": pid,
                "artifactId": wire_artifact_id,
                "versionId": wire_version_id,
                "type": kind,
                "title": title,
                "content": resolved_content,
            }))?;
            let cipher = encrypt_sync_envelope(master_key, &plain)?;
            let object_id =
                stable_object_id(&format!("art:{pid}:{wire_artifact_id}:{wire_version_id}"));
            envelopes.push(json!({
                "objectId": object_id,
                "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
                "byteLength": cipher.len(),
                "timestamp": now,
            }));
        }
        if include_assets != 0 {
            // Dependent project assets (confirmed only, excluding private project_brands assets)
            let private_brand_assets = private_brand_asset_ids(conn, pid)?;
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
                if data_dir.as_os_str().is_empty() {
                    return Err(AppError::invalid(format!(
                        "同步资产缺少磁盘数据目录，无法读取 blob：{rel}"
                    )));
                }
                let bytes = crate::attachments::store::read_object_bytes(data_dir, &rel, &sha)
                    .map_err(|e| {
                        AppError::invalid(format!("同步资产缺少磁盘 blob 或校验失败：{rel} ({e})"))
                    })?;
                let data_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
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
    sync_run_once_inner(&state).await
}

pub(crate) async fn sync_run_once_inner(state: &AppState) -> AppResult<SyncState> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let (endpoint, prev_cursor, envelopes, tombstones, auth_token) = {
        let conn = lock_db(state)?;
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
                if cancel.is_cancelled() { 0 } else { payload_bytes },
                outcome,
                None,
                Some(&inflight_key),
            );
            return Err(err);
        }
    };

    // Pull & decrypt any remote encrypted objects from endpoint, preserving local conflict copies
    // whenever a pulled object targets an artifact modified locally (F08 bidirectional sync).
    // On 409 conflict, force a full pull (cursor="") so remote objects since the beginning
    // are decrypted and preserved as a dual-version conflict branch locally.
    let pull_cursor = if conflicts.is_empty() { prev_cursor.as_str() } else { "" };
    let pull_res = tokio::select! {
        _ = cancel.cancelled() => Err(AppError::new(crate::contract::ErrorKind::Network, "跨设备同步拉取已取消")),
        res = sync_pull_remote_objects_http_with_auth_bytes(&endpoint, pull_cursor, auth_token.as_deref()) => res,
    };
    if let Ok(mut map) = state.inflight.lock() {
        map.remove(&inflight_key);
    }
    let pulled_objects = match pull_res {
        Ok((objects, pull_bytes)) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "sync",
                pull_bytes,
                "allowed",
                None,
                Some(&inflight_key),
            );
            objects
        }
        Err(err) => {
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
            // Never advance the cursor when pull is cancelled or fails.
            return Err(err);
        }
    };
    let conn = lock_db(state)?;
    let master_key = if pulled_objects.is_empty() {
        None
    } else {
        let key_b64 = state
            .creds
            .get(CRED_SYNC_KEY)?
            .ok_or_else(|| AppError::invalid("缺少同步主密钥，无法解密远端对象"))?;
        let key_bytes = base64::engine::general_purpose::STANDARD
            .decode(key_b64.trim())
            .map_err(|_| AppError::invalid("同步主密钥格式无效"))?;
        Some(
            <[u8; 32]>::try_from(key_bytes.as_slice())
                .map_err(|_| AppError::invalid("同步主密钥长度无效"))?,
        )
    };
    // Apply pulled objects and advance the cursor in ONE transaction: a mid-apply failure
    // rolls back every DB write, removes freshly staged asset blobs, and leaves the cursor
    // untouched so the pull can be retried safely.
    let mut staged_files = Vec::new();
    let tx = conn.unchecked_transaction()?;
    let apply_result: AppResult<()> = (|| {
        if let Some(master_key) = master_key.as_ref() {
            apply_pulled_sync_objects_in_tx(
                &tx,
                &state.data_dir,
                master_key,
                &pulled_objects,
                &mut staged_files,
            )?;
        }
        let now = repo::now_ms();
        tx.execute(
            "INSERT INTO sync_cursors (endpoint, cursor, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(endpoint) DO UPDATE SET cursor = excluded.cursor, updated_at = excluded.updated_at",
            params![endpoint, next_cursor, now],
        )?;
        Ok(())
    })();
    match apply_result {
        Ok(()) => {
            if let Err(err) = tx.commit() {
                cleanup_staged_sync_files(&staged_files);
                return Err(err.into());
            }
        }
        Err(err) => {
            drop(tx);
            cleanup_staged_sync_files(&staged_files);
            return Err(err);
        }
    }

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
    Ok(sync_pull_remote_objects_http_with_auth_bytes(endpoint, cursor, auth_token)
        .await?
        .0)
}

pub async fn sync_pull_remote_objects_http_with_auth_bytes(
    endpoint: &str,
    cursor: &str,
    auth_token: Option<&str>,
) -> AppResult<(Vec<serde_json::Value>, u64)> {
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
    let raw = resp
        .bytes()
        .await
        .map_err(|e| AppError::internal(format!("读取同步拉取响应失败：{e}")))?;
    let byte_len = raw.len() as u64;
    let body: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::invalid(format!("同步拉取响应 JSON 无效：{e}")))?;
    Ok((
        body.get("objects")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default(),
        byte_len,
    ))
}

fn ensure_sync_remote_map(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_remote_artifacts (
            project_id         TEXT NOT NULL,
            remote_artifact_id TEXT NOT NULL,
            remote_version_id  TEXT NOT NULL,
            local_artifact_id  TEXT NOT NULL,
            local_version_id   TEXT NOT NULL,
            updated_at         INTEGER NOT NULL,
            PRIMARY KEY (project_id, remote_artifact_id, remote_version_id)
        )",
    )?;
    Ok(())
}

fn sync_remote_lookup(
    conn: &Connection,
    project_id: &str,
    remote_artifact_id: &str,
    remote_version_id: &str,
) -> AppResult<Option<(String, String)>> {
    Ok(conn
        .query_row(
            "SELECT local_artifact_id, local_version_id FROM sync_remote_artifacts
             WHERE project_id = ?1 AND remote_artifact_id = ?2 AND remote_version_id = ?3",
            params![project_id, remote_artifact_id, remote_version_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn sync_remote_record(
    conn: &Connection,
    project_id: &str,
    remote_artifact_id: &str,
    remote_version_id: &str,
    local_artifact_id: &str,
    local_version_id: &str,
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO sync_remote_artifacts
         (project_id, remote_artifact_id, remote_version_id, local_artifact_id, local_version_id, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(project_id, remote_artifact_id, remote_version_id) DO UPDATE SET
           local_artifact_id = excluded.local_artifact_id,
           local_version_id = excluded.local_version_id,
           updated_at = excluded.updated_at",
        params![
            project_id,
            remote_artifact_id,
            remote_version_id,
            local_artifact_id,
            local_version_id,
            now
        ],
    )?;
    Ok(())
}

fn verify_sync_asset_sha(declared_sha: &str, bytes: &[u8]) -> AppResult<()> {
    use sha2::{Digest, Sha256};
    if declared_sha.len() != 64 || !declared_sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::invalid("同步资产校验哈希无效"));
    }
    let actual = format!("{:x}", Sha256::digest(bytes));
    if !actual.eq_ignore_ascii_case(declared_sha) {
        return Err(AppError::invalid("同步资产内容与 SHA-256 校验值不匹配"));
    }
    Ok(())
}

fn cleanup_staged_sync_files(paths: &[std::path::PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

struct PulledSyncProjectScope {
    selected_versions: Vec<String>,
    include_assets: bool,
    include_board: bool,
}

fn load_pulled_sync_project_scope(
    conn: &Connection,
    project_id: &str,
) -> AppResult<Option<PulledSyncProjectScope>> {
    let row: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT sp.selected_versions_json, sp.include_assets, sp.include_board
             FROM sync_projects sp
             JOIN projects p ON p.id = sp.project_id
             WHERE sp.project_id = ?1 AND sp.enabled = 1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((versions_json, include_assets, include_board)) = row else {
        return Ok(None);
    };
    let selected_versions: Vec<String> = serde_json::from_str(&versions_json)
        .map_err(|_| AppError::invalid("同步项目已选版本配置无效"))?;
    Ok(Some(PulledSyncProjectScope {
        selected_versions,
        include_assets: include_assets != 0,
        include_board: include_board != 0,
    }))
}

/// Enforces that a pulled object targets an existing project explicitly opted into sync and
/// that the object kind is covered by that project's configured sync scope.
fn validate_pulled_sync_object_scope(
    conn: &Connection,
    project_id: &str,
    kind: Option<&str>,
) -> AppResult<()> {
    let project_id = project_id.trim();
    if project_id.is_empty() {
        return Err(AppError::invalid("远端同步对象缺少项目标识"));
    }
    let scope = load_pulled_sync_project_scope(conn, project_id)?.ok_or_else(|| {
        AppError::invalid(format!("远端同步对象所属项目未启用同步：{project_id}"))
    })?;
    match kind {
        Some("asset") => {
            if !scope.include_assets {
                return Err(AppError::invalid(
                    "远端同步资产超出同步范围：项目未启用资产同步",
                ));
            }
        }
        Some("board") => {
            if !scope.include_board {
                return Err(AppError::invalid(
                    "远端同步画板超出同步范围：项目未启用画板同步",
                ));
            }
        }
        _ => {
            if !scope
                .selected_versions
                .iter()
                .any(|version_id| !version_id.trim().is_empty())
            {
                return Err(AppError::invalid(
                    "远端同步作品超出同步范围：项目未选择任何同步版本",
                ));
            }
        }
    }
    Ok(())
}

const SYNC_MAX_ARTIFACT_BYTES: usize = 2 * 1024 * 1024;
const SYNC_MAX_TITLE_CHARS: usize = 256;

fn sync_validate_artifact_title(raw: &str) -> AppResult<String> {
    let title = raw.trim();
    if title.is_empty() {
        return Err(AppError::invalid("artifact title must not be empty"));
    }
    if title.chars().count() > SYNC_MAX_TITLE_CHARS {
        return Err(AppError::invalid("artifact title exceeds 256 characters"));
    }
    Ok(title.to_owned())
}

fn sync_validate_artifact_content(
    artifact_type: crate::contract::ArtifactType,
    content: &str,
) -> AppResult<()> {
    if content.len() > SYNC_MAX_ARTIFACT_BYTES {
        return Err(AppError::invalid("artifact content exceeds 2 MiB"));
    }
    match artifact_type {
        crate::contract::ArtifactType::WebApp => Err(AppError::invalid(
            "网页产物不能从同步清单导入，请使用完整项目迁移包",
        )),
        crate::contract::ArtifactType::Chart => {
            crate::artifact_spec::validate_chart_json(content)
        }
        crate::contract::ArtifactType::Composition => {
            crate::artifact_spec::validate_composition_json(content)
        }
        crate::contract::ArtifactType::Custom(_) => {
            if content.len() > crate::artifact_spec::MAX_ARTIFACT_SPEC_BYTES {
                return Err(AppError::invalid("custom artifact content exceeds 2 MiB"));
            }
            let value: serde_json::Value = serde_json::from_str(content).map_err(|e| {
                AppError::invalid(format!("custom artifact content must be valid JSON: {e}"))
            })?;
            if !value.is_object() {
                return Err(AppError::invalid(
                    "custom artifact content must be a JSON object",
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Transaction-aware artifact creation used by pulled sync materialization.
/// `repo::artifact::create` opens its own `unchecked_transaction`, which cannot nest inside the
/// pull transaction, so the same rows are written directly on the caller's connection. Content is
/// stored inline (valid for all artifact sizes up to the 2 MiB validation limit), avoiding extra
/// untracked disk files.
fn sync_create_artifact_in_tx(
    conn: &Connection,
    conversation_id: &str,
    artifact_type: crate::contract::ArtifactType,
    title: &str,
    content: &str,
    source: &str,
) -> AppResult<(String, String)> {
    if !matches!(source, "agent" | "user") {
        return Err(AppError::invalid("artifact source must be agent or user"));
    }
    let title = sync_validate_artifact_title(title)?;
    sync_validate_artifact_content(artifact_type, content)?;
    repo::conversation::get(conn, conversation_id)?;
    let artifact_id = repo::new_id();
    let version_id = repo::new_id();
    let created_at = repo::now_ms();
    let sha256 = repo::artifact::hash_bytes(content.as_bytes());
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?5)",
        params![
            artifact_id,
            conversation_id,
            artifact_type.as_str(),
            title,
            created_at
        ],
    )?;
    conn.execute(
        "INSERT INTO artifact_versions
         (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256,
          title, change_summary, reverted_from_version_id, label, milestone, branch_id, created_at)
         VALUES (?1, ?2, NULL, ?3, NULL, NULL, ?4, NULL, ?5, ?6, NULL, NULL, NULL, 0, NULL, ?7)",
        params![version_id, artifact_id, source, content, sha256, title, created_at],
    )?;
    conn.execute(
        "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
        params![version_id, artifact_id],
    )?;
    Ok((artifact_id, version_id))
}

/// Transaction-aware conflict branch creation mirroring `repo::artifact::create_branch` (which
/// also opens its own non-nestable transaction).
fn sync_create_artifact_branch_in_tx(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    artifact_id: &str,
    from_version_id: &str,
    branch_label: Option<&str>,
    content: &str,
    source: &str,
) -> AppResult<(String, String)> {
    if !matches!(source, "agent" | "user") {
        return Err(AppError::invalid("artifact source must be agent or user"));
    }
    let base_doc = repo::artifact::read_scoped(
        conn,
        data_dir,
        conversation_id,
        artifact_id,
        Some(from_version_id),
    )?;
    sync_validate_artifact_content(base_doc.r#type, content)?;
    let new_ver_id = repo::new_id();
    let branch_id = repo::new_id();
    let now = repo::now_ms();
    let effective_title = sync_validate_artifact_title(&base_doc.title)?;
    let clean_label: Option<String> = branch_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect());
    let summary = clean_label
        .as_deref()
        .map(|lbl| format!("从 v{} 分支：{lbl}", base_doc.version_number))
        .unwrap_or_else(|| format!("从 v{} 派生新方案", base_doc.version_number));
    let sha256 = repo::artifact::hash_bytes(content.as_bytes());
    conn.execute(
        "INSERT INTO artifact_versions
         (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256,
          title, change_summary, reverted_from_version_id, label, milestone, branch_id, created_at)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, NULL, ?7, ?8, ?9, NULL, ?10, 0, ?11, ?12)",
        params![
            new_ver_id,
            artifact_id,
            from_version_id,
            source,
            base_doc.language,
            content,
            sha256,
            effective_title,
            summary,
            clean_label,
            branch_id,
            now
        ],
    )?;
    conn.execute(
        "UPDATE artifacts SET updated_at = ?1 WHERE id = ?2",
        params![now, artifact_id],
    )?;
    Ok((artifact_id.to_owned(), new_ver_id))
}

/// Decrypts pulled encrypted sync objects and preserves both local and remote versions
/// as a conflict branch copy whenever an artifact already exists locally with different content.
/// Runs in its own transaction, rolling back DB writes and removing staged asset blobs on failure.
pub fn apply_pulled_sync_objects(
    conn: &Connection,
    data_dir: &std::path::Path,
    master_key: &[u8; 32],
    objects: &[serde_json::Value],
) -> AppResult<u64> {
    let mut staged_files = Vec::new();
    let tx = conn.unchecked_transaction()?;
    match apply_pulled_sync_objects_in_tx(
        &tx,
        data_dir,
        master_key,
        objects,
        &mut staged_files,
    ) {
        Ok(applied) => {
            if let Err(err) = tx.commit() {
                cleanup_staged_sync_files(&staged_files);
                return Err(err.into());
            }
            Ok(applied)
        }
        Err(err) => {
            drop(tx);
            cleanup_staged_sync_files(&staged_files);
            Err(err)
        }
    }
}

/// Transaction-scoped pull apply. Caller owns the transaction and is responsible for calling
/// [`cleanup_staged_sync_files`] with the returned staged paths if the transaction fails.
pub(crate) fn apply_pulled_sync_objects_in_tx(
    conn: &Connection,
    data_dir: &std::path::Path,
    master_key: &[u8; 32],
    objects: &[serde_json::Value],
    staged_files: &mut Vec<std::path::PathBuf>,
) -> AppResult<u64> {
    use crate::contract::{ArtifactType, AssetKind, AssetParseStatus};
    let mut applied = 0u64;
    let now = repo::now_ms();
    ensure_sync_remote_map(conn)?;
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
        let kind = val.get("kind").and_then(|v| v.as_str());
        validate_pulled_sync_object_scope(conn, project_id, kind)?;
        if let Some(kind) = kind {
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
                let bytes_opt = val
                    .get("dataBase64")
                    .and_then(|v| v.as_str())
                    .map(|b64| {
                        base64::engine::general_purpose::STANDARD
                            .decode(b64)
                            .map_err(|_| AppError::invalid("同步资产数据 Base64 无效"))
                    })
                    .transpose()?;
                let asset_id = if let Some(rec) = existing {
                    // Existing local blob: any freshly provided bytes must still be intact.
                    if let Some(bytes) = bytes_opt.as_deref() {
                        if bytes.is_empty() {
                            return Err(AppError::invalid("同步资产二进制数据为空"));
                        }
                        verify_sync_asset_sha(sha, bytes)?;
                    }
                    rec.id
                } else {
                    let bytes = bytes_opt
                        .as_deref()
                        .filter(|b| !b.is_empty())
                        .ok_or_else(|| AppError::invalid("同步资产缺少二进制数据"))?;
                    verify_sync_asset_sha(sha, bytes)?;
                    let rel = format!("assets/{sha}");
                    if !data_dir.as_os_str().is_empty() {
                        let abs = data_dir.join(&rel);
                        let existed_before = abs.exists();
                        if let Some(parent) = abs.parent() {
                            std::fs::create_dir_all(parent).map_err(|e| {
                                AppError::internal(format!("写入同步资产目录失败：{e}"))
                            })?;
                        }
                        if let Err(e) = std::fs::write(&abs, bytes) {
                            if !existed_before {
                                let _ = std::fs::remove_file(&abs);
                            }
                            return Err(AppError::internal(format!("写入同步资产失败：{e}")));
                        }
                        if !existed_before {
                            staged_files.push(abs);
                        }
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
        let Some(art_id) = val
            .get("artifactId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            return Err(AppError::invalid("远端同步对象缺少作品标识"));
        };
        let remote_content = val
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::invalid("同步作品对象缺少内容"))?
            .to_owned();
        let remote_version_id = val
            .get("versionId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| AppError::invalid("同步作品对象缺少版本标识"))?;

        // Idempotency: exact remote (project, artifact, version) mapping already materialized.
        if let Some((mapped_art, _)) =
            sync_remote_lookup(conn, project_id, art_id, remote_version_id)?
        {
            let still_exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM artifacts WHERE id = ?1)",
                [&mapped_art],
                |r| r.get(0),
            )?;
            if still_exists {
                continue;
            }
        }

        let mapped_art: Option<String> = conn
            .query_row(
                "SELECT local_artifact_id FROM sync_remote_artifacts
                 WHERE project_id = ?1 AND remote_artifact_id = ?2
                 ORDER BY updated_at DESC LIMIT 1",
                params![project_id, art_id],
                |r| r.get(0),
            )
            .optional()?;
        let resolved_local = mapped_art
            .filter(|lid| {
                conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifacts WHERE id = ?1)",
                    [lid],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap_or(false)
            })
            .or_else(|| {
                conn.query_row(
                    "SELECT id FROM artifacts WHERE id = ?1",
                    [art_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
            });

        if let Some(local_art_id) = resolved_local {
            let (conv_id, current_vid): (String, Option<String>) = conn.query_row(
                "SELECT conversation_id, current_version_id FROM artifacts WHERE id = ?1",
                [&local_art_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if let Some(base_vid) = current_vid {
                // Existing identical version (e.g. previously materialized / conflict copy).
                let existing_versions: Vec<(String, String)> = {
                    let mut stmt = conn.prepare(
                        "SELECT id, content FROM artifact_versions
                         WHERE artifact_id = ?1 ORDER BY created_at DESC, id DESC",
                    )?;
                    let rows = stmt
                        .query_map([&local_art_id], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1).unwrap_or_default()))
                        })?
                        .collect::<rusqlite::Result<_>>()?;
                    rows
                };
                if let Some((existing_vid, _)) = existing_versions
                    .iter()
                    .find(|(_, content)| content == &remote_content)
                {
                    sync_remote_record(
                        conn,
                        project_id,
                        art_id,
                        remote_version_id,
                        &local_art_id,
                        existing_vid,
                        now,
                    )?;
                    applied += 1;
                    continue;
                }
                let existing = repo::artifact::read_scoped(
                    conn,
                    data_dir,
                    &conv_id,
                    &local_art_id,
                    Some(&base_vid),
                )?;
                if existing.content != remote_content {
                    // Preserve BOTH local and remote content as a conflict branch (never overwrite).
                    let (branch_artifact_id, branch_version_id) =
                        sync_create_artifact_branch_in_tx(
                            conn,
                            data_dir,
                            &conv_id,
                            &local_art_id,
                            &base_vid,
                            Some("跨设备冲突副本（保留双版）"),
                            &remote_content,
                            "agent",
                        )?;
                    sync_remote_record(
                        conn,
                        project_id,
                        art_id,
                        remote_version_id,
                        &branch_artifact_id,
                        &branch_version_id,
                        now,
                    )?;
                    applied += 1;
                } else {
                    sync_remote_record(
                        conn,
                        project_id,
                        art_id,
                        remote_version_id,
                        &local_art_id,
                        &base_vid,
                        now,
                    )?;
                    applied += 1;
                }
            }
            continue;
        }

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
            let (created_artifact_id, created_version_id) = sync_create_artifact_in_tx(
                conn,
                &cid,
                artifact_type,
                title,
                &remote_content,
                "agent",
            )?;
            sync_remote_record(
                conn,
                project_id,
                art_id,
                remote_version_id,
                &created_artifact_id,
                &created_version_id,
                now,
            )?;
            applied += 1;
        }
    }
    Ok(applied)
}

#[tauri::command]
pub fn sync_disable_and_revoke(state: State<'_, AppState>) -> AppResult<SyncConfig> {
    // Cancel every in-flight sync HTTP exchange before clearing credentials/cursors.
    if let Ok(mut inflight) = state.inflight.lock() {
        let keys: Vec<String> = inflight
            .keys()
            .filter(|k| k.starts_with("sync:"))
            .cloned()
            .collect();
        for key in keys {
            if let Some(token) = inflight.remove(&key) {
                token.cancel();
            }
        }
    }
    let conn = lock_db(&state)?;
    repo::settings::set(&conn, KEY_SYNC_ENABLED, "false")?;
    repo::settings::set(&conn, KEY_SYNC_ENDPOINT, "")?;
    repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "")?;
    conn.execute("UPDATE sync_projects SET enabled = 0", [])?;
    conn.execute("DELETE FROM sync_cursors", [])?;
    // Propagate credential deletion failures: revocation must not silently leave the key behind.
    if state.creds.get(CRED_SYNC_KEY)?.is_some() {
        state.creds.delete(CRED_SYNC_KEY)?;
    }
    let mut cfg = load_sync_config(&conn)?;
    cfg.endpoint = None;
    cfg.paired_device_id = None;
    Ok(cfg)
}

/// Calls remote endpoint `DELETE /v1/sync/objects/{object_id}` to verify a deletion receipt (no redirects).
pub async fn request_remote_delete_receipt(endpoint: &str, object_id: &str) -> Option<String> {
    request_remote_delete_receipt_with_auth(endpoint, object_id, None).await
}

/// Calls remote DELETE with strict offline checks, cancellation and audit already applied by caller;
/// returns (receiptId, responseBytes). When `expected_project_id` is supplied it is sent with the
/// request and any `projectId` echoed in the receipt must match both it and the requested object.
async fn request_remote_delete_receipt_detailed(
    endpoint: &str,
    object_id: &str,
    expected_project_id: Option<&str>,
    auth_token: Option<&str>,
) -> AppResult<(String, u64)> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| AppError::internal(format!("创建远端删除 HTTP 客户端失败：{e}")))?;
    let encoded_id: String =
        url::form_urlencoded::byte_serialize(object_id.as_bytes()).collect();
    let mut url = format!(
        "{}/v1/sync/objects/{}",
        endpoint.trim_end_matches('/'),
        encoded_id
    );
    if let Some(project_id) = expected_project_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let encoded_project: String =
            url::form_urlencoded::byte_serialize(project_id.as_bytes()).collect();
        url.push_str(&format!("?projectId={encoded_project}"));
    }
    let mut req = client.delete(&url);
    if let Some(token) = auth_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| AppError::internal(format!("远端删除请求失败：{e}")))?;
    if !resp.status().is_success() {
        return Err(AppError::internal(format!(
            "远端删除服务端返回错误状态：HTTP {}",
            resp.status().as_u16()
        )));
    }
    let raw = resp
        .bytes()
        .await
        .map_err(|e| AppError::internal(format!("读取远端删除回执失败：{e}")))?;
    let byte_len = raw.len() as u64;
    let body: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::invalid(format!("远端删除回执 JSON 无效：{e}")))?;
    let receipt = body["receiptId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::invalid("远端删除回执缺少 receiptId"))?
        .to_owned();
    // Bind any object/project metadata echoed by the server to the requested DELETE target.
    if let Some(raw_object_id) = body.get("objectId").filter(|v| !v.is_null()) {
        let receipt_object_id = raw_object_id
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::invalid("远端删除回执 objectId 无效"))?;
        if receipt_object_id != object_id {
            return Err(AppError::invalid("远端删除回执 objectId 与请求对象不匹配"));
        }
    }
    if let Some(raw_project_id) = body.get("projectId").filter(|v| !v.is_null()) {
        let receipt_project_id = raw_project_id
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::invalid("远端删除回执 projectId 无效"))?;
        if let Some(expected) = expected_project_id.map(str::trim).filter(|s| !s.is_empty()) {
            if receipt_project_id != expected {
                return Err(AppError::invalid("远端删除回执 projectId 与请求项目不匹配"));
            }
        }
    }
    if let Some(deleted) = body.get("deleted").and_then(|v| v.as_str()) {
        if !deleted.trim().is_empty() && deleted.trim() != object_id {
            return Err(AppError::invalid("远端删除回执 deleted 与请求对象不匹配"));
        }
    }
    Ok((receipt, byte_len))
}

pub async fn request_remote_delete_receipt_with_auth(
    endpoint: &str,
    object_id: &str,
    auth_token: Option<&str>,
) -> Option<String> {
    request_remote_delete_receipt_detailed(endpoint, object_id, None, auth_token)
        .await
        .ok()
        .map(|(receipt, _)| receipt)
}

#[tauri::command]
pub async fn sync_confirm_remote_delete(
    state: State<'_, AppState>,
    project_id: String,
    object_id: String,
    confirmed: bool,
    remote_receipt_id: Option<String>,
) -> AppResult<SyncTombstone> {
    sync_confirm_remote_delete_inner(
        &state,
        project_id,
        object_id,
        confirmed,
        remote_receipt_id,
    )
    .await
}

fn project_in_enabled_sync_scope(conn: &Connection, project_id: &str) -> AppResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM sync_projects sp
            JOIN projects p ON p.id = sp.project_id
            WHERE sp.project_id = ?1 AND sp.enabled = 1
         )",
        [project_id],
        |r| r.get(0),
    )?)
}

pub(crate) async fn sync_confirm_remote_delete_inner(
    state: &AppState,
    project_id: String,
    object_id: String,
    confirmed: bool,
    remote_receipt_id: Option<String>,
) -> AppResult<SyncTombstone> {
    if !confirmed {
        return Err(AppError::invalid("远端删除必须经过用户二次确认"));
    }
    if object_id.trim().is_empty() {
        return Err(AppError::invalid("远端删除缺少对象标识"));
    }
    // Never trust a client-supplied receipt: remote confirmation is only issued after a real
    // DELETE against the configured endpoint succeeds and returns a server receipt bound to the
    // requested object/project within the enabled sync scope.
    let _ = remote_receipt_id;
    let (endpoint, auth_token) = {
        let conn = lock_db(state)?;
        let cfg = load_sync_config(&conn)?;
        if !cfg.enabled {
            return Err(AppError::invalid("跨设备同步未启用，无法确认远端删除"));
        }
        if !project_in_enabled_sync_scope(&conn, &project_id)? {
            return Err(AppError::invalid(
                "目标项目不在已启用的同步范围内，无法确认远端删除",
            ));
        }
        let endpoint = cfg
            .endpoint
            .clone()
            .ok_or_else(|| AppError::invalid("未配置同步端点，无法确认远端删除"))?;
        crate::runtime::ensure_outbound_allowed(&conn, &endpoint, "sync", None, None)?;
        (endpoint, cfg.paired_device_id)
    };
    let cancel = tokio_util::sync::CancellationToken::new();
    let inflight_key = format!("sync:delete:{}", repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let result = tokio::select! {
        _ = cancel.cancelled() => Err(AppError::new(crate::contract::ErrorKind::Network, "远端删除已取消")),
        res = request_remote_delete_receipt_detailed(&endpoint, &object_id, Some(&project_id), auth_token.as_deref()) => res,
    };
    if let Ok(mut map) = state.inflight.lock() {
        map.remove(&inflight_key);
    }
    let (receipt, _bytes) = match result {
        Ok(v) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "sync",
                v.1,
                "allowed",
                None,
                Some(&inflight_key),
            );
            v
        }
        Err(err) => {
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

    let conn = lock_db(state)?;
    let final_cfg = load_sync_config(&conn)?;
    if !final_cfg.enabled || !project_in_enabled_sync_scope(&conn, &project_id)? {
        return Err(AppError::invalid(
            "同步已停用或目标项目不在同步范围内，无法确认远端删除",
        ));
    }
    let now = repo::now_ms();
    let id = repo::new_id();
    conn.execute(
        "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
         VALUES (?1, ?2, ?3, ?4, 1, ?5)",
        params![id, project_id, object_id, now, receipt],
    )?;
    Ok(SyncTombstone {
        id,
        project_id,
        object_id,
        deleted_at: now,
        remote_confirmed: true,
        receipt_id: Some(receipt),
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
        let art = repo::artifact::create(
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
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 0, 0, 1)",
            params![proj.id, serde_json::to_string(&vec![art.version_id.clone()]).unwrap()],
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

#[cfg(test)]
mod q02r4_f08_extra_tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn endpoint_accepts_ipv6_loopback_and_rejects_userinfo_and_public_http() {
        assert!(validate_sync_endpoint("http://[::1]:8080").is_ok());
        assert!(validate_sync_endpoint("http://127.0.0.1:9").is_ok());
        assert!(validate_sync_endpoint("https://sync.example.com/v1").is_ok());
        assert!(validate_sync_endpoint("http://localhost.evil.com").is_err());
        assert!(validate_sync_endpoint("http://127.0.0.1@evil.com").is_err());
        assert!(validate_sync_endpoint("http://[::1]@evil.com").is_err());
        assert!(validate_sync_endpoint("https://user:pass@sync.example.com").is_err());
        assert!(validate_sync_endpoint("https://sync.example.com/#frag").is_err());
    }

    #[test]
    fn pulled_blob_missing_or_mismatched_sha_is_rejected_and_artifact_idempotent() {
        use base64::Engine as _;
        use sha2::Digest as _;
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f08-blob-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "BlobProj", None, None).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 1, 1, 1)",
            params![proj.id, serde_json::to_string(&vec!["v-opt-in".to_owned()]).unwrap()],
        )
        .unwrap();
        let key = [7u8; 32];
        let sha = format!("{:x}", sha2::Sha256::digest(b"asset-bytes"));
        let bad_sha = format!("{:x}", sha2::Sha256::digest(b"other-bytes"));
        let missing_blob = json!({ "projectId": proj.id, "kind": "asset", "sha256": sha.clone(), "originalName": "a.bin", "mime": "application/octet-stream" });
        let missing_cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&missing_blob).unwrap()).unwrap();
        let missing_obj = vec![json!({ "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&missing_cipher) })];
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &missing_obj).is_err());
        let tampered = json!({ "projectId": proj.id, "kind": "asset", "sha256": sha.clone(), "originalName": "a.bin", "mime": "application/octet-stream", "dataBase64": base64::engine::general_purpose::STANDARD.encode(b"wrong-bytes") });
        assert_ne!(sha, bad_sha);
        let tampered_cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&tampered).unwrap()).unwrap();
        let tampered_obj = vec![json!({ "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&tampered_cipher) })];
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &tampered_obj).is_err());
        let good = json!({ "projectId": proj.id, "kind": "asset", "sha256": sha.clone(), "originalName": "a.bin", "mime": "application/octet-stream", "dataBase64": base64::engine::general_purpose::STANDARD.encode(b"asset-bytes") });
        let good_cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&good).unwrap()).unwrap();
        let good_obj = vec![json!({ "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&good_cipher) })];
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &good_obj).unwrap(), 1);

        let art = json!({ "projectId": proj.id, "artifactId": "remote-art-idem", "versionId": "rv1", "type": "markdown", "title": "Once", "content": "# once" });
        let art_cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&art).unwrap()).unwrap();
        let art_obj = vec![json!({ "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&art_cipher) })];
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &art_obj).unwrap(), 1);
        // Replaying the same remote artifact/version must not create a duplicate artifact.
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &art_obj).unwrap(), 0);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM artifacts WHERE title = 'Once'", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod q02r5_f08_tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::repo::test_conn;
    use std::sync::Arc;

    #[test]
    fn sync_config_returns_persisted_scopes_and_enable_rejects_without_partial_writes() {
        let conn = test_conn();
        let proj = crate::projects::repo::create(&conn, "ScopeProj", None, None).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 1, 0, 1)",
            params![proj.id, serde_json::to_string(&vec!["ver-1".to_owned()]).unwrap()],
        )
        .unwrap();
        let cfg = load_sync_config(&conn).unwrap();
        assert_eq!(cfg.project_ids, vec![proj.id.clone()]);
        assert_eq!(cfg.project_scopes.len(), 1);
        assert_eq!(cfg.project_scopes[0].project_id, proj.id);
        assert_eq!(cfg.project_scopes[0].selected_version_ids, vec!["ver-1".to_owned()]);
        assert!(cfg.project_scopes[0].include_assets);
        assert!(!cfg.project_scopes[0].include_board);

        let state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let p = crate::projects::repo::create(&*lock_db(&state).unwrap(), "RealProj", None, None).unwrap();
        // Invalid endpoint writes nothing.
        let bad_ep = sync_enable_inner(
            &state,
            "http://evil.example/v1".into(),
            vec![p.id.clone()],
            "dev-1".into(),
            None,
            None,
            None,
            None,
            None,
        );
        assert!(bad_ep.is_err());
        {
            let conn = lock_db(&state).unwrap();
            assert_eq!(repo::settings::get(&conn, KEY_SYNC_ENABLED).unwrap().as_deref(), None);
            let rows: i64 = conn.query_row("SELECT COUNT(*) FROM sync_projects", [], |r| r.get(0)).unwrap();
            assert_eq!(rows, 0);
        }
        // Missing project rolls back before enabling.
        let missing = sync_enable_inner(
            &state,
            "https://sync.example.com/v1".into(),
            vec![p.id.clone()],
            "dev-1".into(),
            None,
            None,
            None,
            None,
            Some(vec![SyncProjectScopeInput {
                project_id: "missing-project".into(),
                selected_version_ids: vec![],
                include_assets: true,
                include_board: true,
            }]),
        );
        assert!(missing.is_err());
        {
            let conn = lock_db(&state).unwrap();
            assert_eq!(repo::settings::get(&conn, KEY_SYNC_ENABLED).unwrap().as_deref(), None);
        }
        // Valid enable persists scopes and returns them on next config load.
        let ok = sync_enable_inner(
            &state,
            "https://sync.example.com/v1".into(),
            vec![p.id.clone()],
            "dev-1".into(),
            None,
            None,
            None,
            None,
            Some(vec![SyncProjectScopeInput {
                project_id: p.id.clone(),
                selected_version_ids: vec![],
                include_assets: false,
                include_board: true,
            }]),
        )
        .unwrap();
        assert!(ok.enabled);
        assert_eq!(ok.project_scopes.len(), 1);
        assert!(ok.project_scopes[0].include_board);
        assert!(!ok.project_scopes[0].include_assets);
        let roundtrip = load_sync_config(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(roundtrip.project_scopes, ok.project_scopes);
    }

    #[test]
    fn upload_rejects_missing_artifact_blob_and_asset_blob() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f08-missing-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "MissingBlobProj", None, None).unwrap();
        let conv = repo::conversation::create(&conn, "Missing").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![proj.id, conv.id],
        )
        .unwrap();
        let art = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "DiskArt",
            "# inline",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute(
            "UPDATE artifact_versions SET content = NULL, file_path = 'missing/blob.txt' WHERE id = ?1",
            [&art.version_id],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 0, 0, 1)",
            params![proj.id, serde_json::to_string(&vec![art.version_id.clone()]).unwrap()],
        )
        .unwrap();
        let key = [3u8; 32];
        assert!(collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).is_err());

        // Inline content works, then missing asset blob must also fail rather than upload empty bytes.
        let art2 = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "InlineArt",
            "# inline ok",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 1, 0, 1)",
            params![proj.id, serde_json::to_string(&vec![art2.version_id.clone()]).unwrap()],
        )
        .unwrap();
        let asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                original_name: "loss.bin",
                kind: crate::contract::AssetKind::Other,
                mime: "application/octet-stream",
                size_bytes: 4,
                relative_path: "attachments/objects/aa/aa/loss.bin",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
             VALUES (?1, ?2, 'loss', 0, 1)",
            params![proj.id, asset.id],
        )
        .unwrap();
        assert!(collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pulled_materialized_artifact_reuploads_with_remote_identity() {
        use base64::Engine as _;
        use sha2::Digest as _;
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f08-reupload-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "RoundTripProj", None, None).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 0, 0, 1)",
            params![proj.id, serde_json::to_string(&vec!["v-opt-in".to_owned()]).unwrap()],
        )
        .unwrap();
        let key = [5u8; 32];
        let remote = json!({
            "projectId": proj.id,
            "artifactId": "remote-art-r",
            "versionId": "remote-ver-r",
            "type": "markdown",
            "title": "Remote",
            "content": "# remote",
        });
        let cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&remote).unwrap()).unwrap();
        let objects = vec![json!({
            "objectId": "obj-remote",
            "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
        })];
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &objects).unwrap(), 1);
        let local_vid: String = conn
            .query_row(
                "SELECT v.id FROM artifacts a JOIN artifact_versions v ON v.artifact_id = a.id WHERE a.title = 'Remote'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, 1, ?2, 0, 0, 1)",
            params![proj.id, serde_json::to_string(&vec![local_vid]).unwrap()],
        )
        .unwrap();
        let envelopes = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap();
        assert_eq!(envelopes.len(), 1);
        let decrypted: serde_json::Value = {
            let c = base64::engine::general_purpose::STANDARD
                .decode(envelopes[0]["ciphertextBase64"].as_str().unwrap())
                .unwrap();
            serde_json::from_slice(&decrypt_sync_envelope(&key, &c).unwrap()).unwrap()
        };
        assert_eq!(decrypted["artifactId"], "remote-art-r");
        assert_eq!(decrypted["versionId"], "remote-ver-r");
        let expected_obj = {
            let hex = format!("{:x}", sha2::Sha256::digest(format!("art:{}:remote-art-r:remote-ver-r", proj.id).as_bytes()));
            format!("obj-{}", &hex[..24])
        };
        assert_eq!(envelopes[0]["objectId"], expected_obj);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn remote_delete_ignores_client_receipt_and_requires_server_delete_with_audit() {
        use axum::{http::StatusCode, routing::delete, Json, Router};
        let app = Router::new().route(
            "/v1/sync/objects/{id}",
            delete(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                (StatusCode::OK, Json(json!({ "deleted": id, "receiptId": format!("rcpt-{id}") })))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");

        let state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let proj = {
            let conn = lock_db(&state).unwrap();
            let p = crate::projects::repo::create(&conn, "DeleteProj", None, None).unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
                 VALUES (?1, 1, ?2, 1, 1, 1)",
                params![p.id, serde_json::to_string(&vec!["v-1".to_owned()]).unwrap()],
            )
            .unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
            p
        };
        // Offline blocks DELETE and leaves no confirmed tombstone.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        assert!(sync_confirm_remote_delete_inner(
            &state,
            proj.id.clone(),
            "obj-offline".into(),
            true,
            Some("forged-receipt".into()),
        )
        .await
        .is_err());
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, false).unwrap();
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM sync_tombstones", [], |r| r.get(0)).unwrap();
            assert_eq!(count, 0);
        }
        // Client-supplied receipt is ignored; server receipt is used and audited.
        let tomb = sync_confirm_remote_delete_inner(
            &state,
            proj.id.clone(),
            "obj-1".into(),
            true,
            Some("forged-receipt".into()),
        )
        .await
        .unwrap();
        assert!(tomb.remote_confirmed);
        assert_eq!(tomb.receipt_id.as_deref(), Some("rcpt-obj-1"));
        let logs = {
            let conn = lock_db(&state).unwrap();
            repo::settings::list_outbound_audit(&conn, Some(10)).unwrap()
        };
        assert!(logs.iter().any(|l| l.category == "sync" && l.outcome == "allowed"));
        handle.abort();
    }

    #[tokio::test]
    async fn push_transport_failure_audits_error_not_cancelled_and_keeps_cursor() {
        use axum::{http::StatusCode, routing::post, Router};
        let app = Router::new().route(
            "/v1/sync/push",
            post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "fail") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");
        let dir = std::env::temp_dir().join(format!("mc-f08-pusherr-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        {
            let conn = lock_db(&state).unwrap();
            let proj = crate::projects::repo::create(&conn, "PushErrProj", None, None).unwrap();
            let conv = repo::conversation::create(&conn, "PushErr").unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
                params![proj.id, conv.id],
            )
            .unwrap();
            let art = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                crate::contract::ArtifactType::Markdown,
                "PushErrArt",
                "# inline content",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
                 VALUES (?1, 1, ?2, 0, 0, 1)",
                params![proj.id, serde_json::to_string(&vec![art.version_id]).unwrap()],
            )
            .unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
        }
        let key_b64 = base64::engine::general_purpose::STANDARD.encode([8u8; 32]);
        state.creds.set(CRED_SYNC_KEY, &key_b64).unwrap();
        assert!(sync_run_once_inner(&state).await.is_err());
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(5)).unwrap();
        let sync_log = logs.iter().find(|l| l.category == "sync").expect("sync audit row");
        assert_eq!(sync_log.outcome, "error");
        assert_ne!(sync_log.outcome, "cancelled");
        let cursor_rows: i64 = conn.query_row("SELECT COUNT(*) FROM sync_cursors", [], |r| r.get(0)).unwrap();
        assert_eq!(cursor_rows, 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
        handle.abort();
    }
}

#[cfg(test)]
mod q02r6_03_f08_tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::repo::test_conn;
    use axum::{
        extract::Path as AxumPath,
        http::StatusCode,
        routing::{delete, get, post},
        Json, Router,
    };
    use sha2::{Digest as _, Sha256};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    fn enc_obj(key: &[u8; 32], payload: serde_json::Value) -> serde_json::Value {
        let cipher =
            encrypt_sync_envelope(key, &serde_json::to_vec(&payload).unwrap()).unwrap();
        json!({
            "objectId": format!("obj-{}", repo::new_id()),
            "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
            "byteLength": cipher.len(),
            "timestamp": 1,
        })
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn set_sync_project(
        conn: &Connection,
        project_id: &str,
        enabled: i64,
        versions: &[&str],
        include_assets: i64,
        include_board: i64,
    ) {
        let versions_json = serde_json::to_string(
            &versions.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects
             (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            params![
                project_id,
                enabled,
                versions_json,
                include_assets,
                include_board
            ],
        )
        .unwrap();
    }

    fn asset_payload(project_id: &str, bytes: &[u8]) -> (String, serde_json::Value) {
        let sha = sha256_hex(bytes);
        let payload = json!({
            "projectId": project_id,
            "kind": "asset",
            "assetId": format!("asset-{sha}"),
            "sha256": sha,
            "originalName": "synced.bin",
            "mime": "application/octet-stream",
            "dataBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
        });
        (sha, payload)
    }

    fn artifact_payload(
        project_id: &str,
        artifact_id: &str,
        version_id: &str,
        content: &str,
    ) -> serde_json::Value {
        json!({
            "projectId": project_id,
            "artifactId": artifact_id,
            "versionId": version_id,
            "type": "markdown",
            "title": "同步作品",
            "content": content,
        })
    }

    fn board_payload(project_id: &str) -> serde_json::Value {
        json!({
            "projectId": project_id,
            "kind": "board",
            "nodes": "[{\"id\":\"injected-node\"}]",
            "edges": "[]",
            "transform": "{\"x\":9,\"y\":9,\"scale\":2}",
        })
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-f08-r6-{label}-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn out_of_scope_project_objects_are_rejected_without_rows_or_files() {
        let conn = test_conn();
        ensure_sync_remote_map(&conn).unwrap();
        let dir = temp_dir("out-of-scope");
        let proj = crate::projects::repo::create(&conn, "UnconfiguredProj", None, None).unwrap();
        let key = [11u8; 32];

        let (sha, asset) = asset_payload(&proj.id, b"out-of-scope-asset");
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &[enc_obj(&key, asset)]).is_err());
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &[enc_obj(&key, board_payload(&proj.id))]).is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(&key, artifact_payload(&proj.id, "art-out", "v-out", "# out"))],
        )
        .is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({
                    "projectId": "missing-project",
                    "artifactId": "art-missing",
                    "versionId": "v-missing",
                    "content": "# missing"
                }),
            )],
        )
        .is_err());

        // A valid first object for an opted-in project followed by an out-of-scope object must
        // roll back the earlier asset DB rows and remove its freshly written blob.
        let scoped = crate::projects::repo::create(&conn, "ScopedProj", None, None).unwrap();
        set_sync_project(&conn, &scoped.id, 1, &["v-scoped"], 1, 1);
        let (scoped_sha, scoped_asset) = asset_payload(&scoped.id, b"scoped-asset-bytes");
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[
                enc_obj(&key, scoped_asset),
                enc_obj(&key, artifact_payload(&proj.id, "art-late", "v-late", "# late")),
            ],
        )
        .is_err());

        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count("assets"), 0);
        assert_eq!(count("project_assets"), 0);
        assert_eq!(count("artifacts"), 0);
        assert_eq!(count("artifact_versions"), 0);
        assert_eq!(count("project_boards"), 0);
        assert_eq!(count("sync_remote_artifacts"), 0);
        assert!(!dir.join(format!("assets/{sha}")).exists());
        assert!(!dir.join(format!("assets/{scoped_sha}")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn include_assets_disabled_rejects_pulled_asset_without_writes() {
        let conn = test_conn();
        ensure_sync_remote_map(&conn).unwrap();
        let dir = temp_dir("no-assets");
        let proj = crate::projects::repo::create(&conn, "NoAssetsProj", None, None).unwrap();
        set_sync_project(&conn, &proj.id, 1, &["v1"], 0, 1);
        let key = [12u8; 32];
        let (sha, payload) = asset_payload(&proj.id, b"asset-not-opted-in");
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &[enc_obj(&key, payload)]).is_err());
        let assets: i64 = conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0)).unwrap();
        let links: i64 = conn.query_row("SELECT COUNT(*) FROM project_assets", [], |r| r.get(0)).unwrap();
        assert_eq!(assets, 0);
        assert_eq!(links, 0);
        assert!(!dir.join(format!("assets/{sha}")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn include_board_disabled_rejects_pulled_board_without_overwrite() {
        let conn = test_conn();
        let proj = crate::projects::repo::create(&conn, "NoBoardProj", None, None).unwrap();
        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
             VALUES (?1, '[{\"id\":\"original\"}]', '[]', '{\"x\":0,\"y\":0,\"scale\":1}', 1)",
            [&proj.id],
        )
        .unwrap();
        set_sync_project(&conn, &proj.id, 1, &["v1"], 1, 0);
        let key = [13u8; 32];
        assert!(apply_pulled_sync_objects(
            &conn,
            &std::path::Path::new(""),
            &key,
            &[enc_obj(&key, board_payload(&proj.id))],
        )
        .is_err());
        let nodes: String = conn
            .query_row(
                "SELECT nodes_json FROM project_boards WHERE project_id = ?1",
                [&proj.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(nodes, "[{\"id\":\"original\"}]");
    }

    #[test]
    fn artifact_for_disabled_project_or_empty_version_selection_is_rejected() {
        let conn = test_conn();
        let dir = temp_dir("artifact-scope");
        let key = [14u8; 32];

        let disabled = crate::projects::repo::create(&conn, "DisabledProj", None, None).unwrap();
        set_sync_project(&conn, &disabled.id, 0, &["v1"], 1, 1);
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(&key, artifact_payload(&disabled.id, "art-disabled", "v1", "# disabled"))],
        )
        .is_err());

        let empty_selection =
            crate::projects::repo::create(&conn, "EmptySelectionProj", None, None).unwrap();
        set_sync_project(&conn, &empty_selection.id, 1, &[], 1, 1);
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(&key, artifact_payload(&empty_selection.id, "art-empty", "v1", "# empty"))],
        )
        .is_err());

        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count("artifacts"), 0);
        assert_eq!(count("artifact_versions"), 0);
        assert_eq!(count("conversations"), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mid_apply_failure_rolls_back_rows_removes_staged_asset_and_keeps_cursor() {
        let dir = temp_dir("midfail");
        let mut state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = dir.clone();
        let key = [21u8; 32];
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(key);
        state.creds.set(CRED_SYNC_KEY, &key_b64).unwrap();

        let proj = {
            let conn = lock_db(&state).unwrap();
            let p = crate::projects::repo::create(&conn, "MidFailProj", None, None).unwrap();
            set_sync_project(&conn, &p.id, 1, &["v-opt-in"], 1, 0);
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
            p
        };
        let (sha, asset) = asset_payload(&proj.id, b"staged-asset-that-must-be-removed");
        let malformed_artifact = json!({
            "projectId": proj.id,
            "artifactId": "broken-artifact",
            "versionId": "v-broken",
            "type": "markdown",
            "title": "Missing Content",
        });
        let pulled = vec![enc_obj(&key, asset), enc_obj(&key, malformed_artifact)];

        let pull_objects = pulled.clone();
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async {
                    (
                        StatusCode::OK,
                        Json(json!({ "cursor": "cur-new", "accepted": 0 })),
                    )
                }),
            )
            .route(
                "/v1/sync/pull",
                get(move || {
                    let objects = pull_objects.clone();
                    async move { (StatusCode::OK, Json(json!({ "objects": objects }))) }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
            conn.execute(
                "INSERT INTO sync_cursors (endpoint, cursor, updated_at) VALUES (?1, 'cur-old', 1)",
                [&ep],
            )
            .unwrap();
        }
        let assets_dir = dir.join("assets");
        std::fs::create_dir_all(&assets_dir).unwrap();
        let pre_existing = assets_dir.join("keep-me.bin");
        std::fs::write(&pre_existing, b"pre-existing").unwrap();
        let staged_path = dir.join(format!("assets/{sha}"));

        assert!(sync_run_once_inner(&state).await.is_err());

        let conn = lock_db(&state).unwrap();
        let cursor: String = conn
            .query_row(
                "SELECT cursor FROM sync_cursors WHERE endpoint = ?1",
                [&ep],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cursor, "cur-old", "cursor must not advance on apply failure");
        let count_rows = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count_rows("assets"), 0);
        assert_eq!(count_rows("project_assets"), 0);
        assert_eq!(count_rows("artifacts"), 0);
        assert_eq!(count_rows("artifact_versions"), 0);
        assert_eq!(count_rows("sync_remote_artifacts"), 0);
        assert!(!staged_path.exists(), "newly staged asset blob must be removed on rollback");
        assert!(pre_existing.exists(), "pre-existing file must not be deleted");
        drop(conn);
        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn successful_pull_commits_materialized_rows_asset_and_cursor_together() {
        let dir = temp_dir("success");
        let mut state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = dir.clone();
        let key = [22u8; 32];
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(key);
        state.creds.set(CRED_SYNC_KEY, &key_b64).unwrap();

        let proj = {
            let conn = lock_db(&state).unwrap();
            let p = crate::projects::repo::create(&conn, "PullSuccessProj", None, None).unwrap();
            set_sync_project(&conn, &p.id, 1, &["v-opt-in"], 1, 0);
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
            p
        };
        let (sha, asset) = asset_payload(&proj.id, b"committed-asset-bytes");
        let pulled = vec![
            enc_obj(&key, asset),
            enc_obj(
                &key,
                artifact_payload(&proj.id, "remote-art-ok", "remote-v-ok", "# committed artifact"),
            ),
        ];

        let pull_objects = pulled.clone();
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async {
                    (
                        StatusCode::OK,
                        Json(json!({ "cursor": "cur-next", "accepted": 0 })),
                    )
                }),
            )
            .route(
                "/v1/sync/pull",
                get(move || {
                    let objects = pull_objects.clone();
                    async move { (StatusCode::OK, Json(json!({ "objects": objects }))) }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
        }

        let sync_state = sync_run_once_inner(&state).await.unwrap();
        assert_eq!(sync_state.cursor, "cur-next");
        let conn = lock_db(&state).unwrap();
        let cursor: String = conn
            .query_row(
                "SELECT cursor FROM sync_cursors WHERE endpoint = ?1",
                [&ep],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cursor, "cur-next");
        let asset_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets WHERE sha256 = ?1", [&sha], |r| r.get(0))
            .unwrap();
        assert_eq!(asset_count, 1);
        let link_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM project_assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(link_count, 1);
        let (title, content): (String, String) = conn
            .query_row(
                "SELECT a.title, v.content FROM artifacts a
                 JOIN conversations c ON c.id = a.conversation_id
                 JOIN artifact_versions v ON v.artifact_id = a.id
                 WHERE c.project_id = ?1",
                [&proj.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, "同步作品");
        assert_eq!(content, "# committed artifact");
        let remote_map_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sync_remote_artifacts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remote_map_count, 1);
        assert!(dir.join(format!("assets/{sha}")).exists());
        drop(conn);
        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn remote_delete_rejects_mismatched_or_out_of_scope_receipt_metadata() {
        let state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let (proj, peer) = {
            let conn = lock_db(&state).unwrap();
            let p = crate::projects::repo::create(&conn, "BoundDeleteProj", None, None).unwrap();
            let peer = crate::projects::repo::create(&conn, "OutOfScopeDeleteProj", None, None).unwrap();
            set_sync_project(&conn, &p.id, 1, &["v1"], 1, 1);
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
            (p, peer)
        };
        let expected_project = proj.id.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_for_route = hits.clone();
        let app = Router::new().route(
            "/v1/sync/objects/{id}",
            delete(move |AxumPath(id): AxumPath<String>| {
                let expected_project = expected_project.clone();
                let hits = hits_for_route.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let body = match id.as_str() {
                        "obj-bad-object" => json!({
                            "receiptId": "rcpt-bad-object",
                            "objectId": "other-object",
                            "projectId": expected_project,
                        }),
                        "obj-bad-project" => json!({
                            "receiptId": "rcpt-bad-project",
                            "objectId": id,
                            "projectId": "other-project",
                        }),
                        "obj-bad-deleted" => json!({
                            "receiptId": "rcpt-bad-deleted",
                            "deleted": "other-object",
                        }),
                        _ => json!({
                            "receiptId": format!("rcpt-{id}"),
                            "objectId": id,
                            "projectId": expected_project,
                        }),
                    };
                    (StatusCode::OK, Json(body))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
        }

        // Out-of-scope project is rejected before any DELETE is sent.
        assert!(sync_confirm_remote_delete_inner(
            &state,
            peer.id.clone(),
            "obj-peer".into(),
            true,
            None,
        )
        .await
        .is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        for bad_object in ["obj-bad-object", "obj-bad-project", "obj-bad-deleted"] {
            assert!(sync_confirm_remote_delete_inner(
                &state,
                proj.id.clone(),
                bad_object.into(),
                true,
                Some("rcpt-bad-object".into()),
            )
            .await
            .is_err());
        }
        {
            let conn = lock_db(&state).unwrap();
            let tombstones: i64 = conn
                .query_row("SELECT COUNT(*) FROM sync_tombstones", [], |r| r.get(0))
                .unwrap();
            assert_eq!(tombstones, 0);
        }

        // Matching metadata plus a real server receipt succeeds and ignores the client receipt.
        let tomb = sync_confirm_remote_delete_inner(
            &state,
            proj.id.clone(),
            "obj-ok".into(),
            true,
            Some("forged-receipt".into()),
        )
        .await
        .unwrap();
        assert!(tomb.remote_confirmed);
        assert_eq!(tomb.receipt_id.as_deref(), Some("rcpt-obj-ok"));
        handle.abort();
    }
}

#[cfg(test)]
mod extra_f08_tests {
    use super::*;
    use crate::contract::{CredentialStore, InMemoryCredentialStore};
    use crate::repo::test_conn;
    use axum::{
        extract::{Path as AxumPath, Query},
        http::StatusCode,
        response::{IntoResponse, Response},
        routing::{delete, get, post},
        Json, Router,
    };
    use std::collections::HashMap;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    };
    use tokio_util::sync::CancellationToken;

    fn command_state<'a>(state: &'a crate::AppState) -> tauri::State<'a, crate::AppState> {
        assert_eq!(
            std::mem::size_of::<tauri::State<'static, crate::AppState>>(),
            std::mem::size_of::<&'static crate::AppState>()
        );
        assert_eq!(
            std::mem::align_of::<tauri::State<'static, crate::AppState>>(),
            std::mem::align_of::<&'static crate::AppState>()
        );
        unsafe {
            std::mem::transmute::<&'a crate::AppState, tauri::State<'a, crate::AppState>>(state)
        }
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-f08-extra-{label}-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_scope(
        conn: &Connection,
        project_id: &str,
        enabled: i64,
        versions: &[&str],
        include_assets: i64,
        include_board: i64,
    ) {
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects
             (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            params![
                project_id,
                enabled,
                serde_json::to_string(&versions.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>()).unwrap(),
                include_assets,
                include_board
            ],
        )
        .unwrap();
    }

    fn enc_obj(key: &[u8; 32], payload: serde_json::Value) -> serde_json::Value {
        let cipher = encrypt_sync_envelope(key, &serde_json::to_vec(&payload).unwrap()).unwrap();
        json!({
            "objectId": format!("obj-{}", repo::new_id()),
            "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
            "byteLength": cipher.len(),
            "timestamp": 1,
        })
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        format!("{:x}", sha2::Sha256::digest(bytes))
    }

    #[test]
    fn sync_config_scope_preview_and_enable_edge_branches() {
        use sha2::Digest as _;
        let conn = test_conn();
        let dir = temp_dir("config");
        let proj = crate::projects::repo::create(&conn, "SyncProj", None, None).unwrap();
        let conv = repo::conversation::create(&conn, "SyncConv").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![proj.id, conv.id],
        )
        .unwrap();
        let art = repo::artifact::create(&conn, &dir, &conv.id, crate::contract::ArtifactType::Markdown, "A", "a", None, "user", None, None, None, None).unwrap();

        assert!(decrypt_sync_envelope(&[1u8; 32], &[0u8; 20]).is_err());

        repo::settings::set(&conn, KEY_SYNC_ENABLED, "1").unwrap();
        set_scope(&conn, &proj.id, 1, &[&art.version_id], 1, 0);
        conn.execute(
            "UPDATE sync_projects SET selected_versions_json = 'bad-json' WHERE project_id = ?1",
            [&proj.id],
        )
        .unwrap();
        let cfg = load_sync_config(&conn).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.project_scopes[0].selected_version_ids, Vec::<String>::new());
        assert!(cfg.project_scopes[0].include_assets);
        assert!(!cfg.project_scopes[0].include_board);
        set_scope(&conn, &proj.id, 1, &[&art.version_id], 1, 0);

        conn.execute(
            "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
             VALUES ('t1', ?1, 'o1', 10, 0, NULL), ('t2', ?1, 'o2', 20, 1, 'rcpt')",
            [&proj.id],
        )
        .unwrap();
        let tombstones = load_tombstones(&conn).unwrap();
        assert_eq!(tombstones.len(), 2);
        assert_eq!(tombstones[0].id, "t2");
        assert!(tombstones[0].remote_confirmed);
        assert!(!tombstones[1].remote_confirmed);

        let state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let (p_id, a_version, a2_version, deleted_version, normal_id, asset_sha) = {
            let conn = lock_db(&state).unwrap();
            let p = crate::projects::repo::create(&conn, "StateProj", None, None).unwrap();
            let c = repo::conversation::create(&conn, "StateConv").unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
                params![p.id, c.id],
            )
            .unwrap();
            let a = repo::artifact::create(&conn, &dir, &c.id, crate::contract::ArtifactType::Markdown, "SA", "a", None, "user", None, None, None, None).unwrap();
            let a2 = repo::artifact::update(&conn, &dir, &a.id, &a.version_id, "a2", "user", None, None, None, None).unwrap();
            let deleted_conv = repo::conversation::create(&conn, "Deleted").unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = ?1, deleted_at = 1 WHERE id = ?2",
                params![p.id, deleted_conv.id],
            )
            .unwrap();
            let deleted_art = repo::artifact::create(&conn, &dir, &deleted_conv.id, crate::contract::ArtifactType::Markdown, "D", "d", None, "user", None, None, None, None).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            set_scope(&conn, &p.id, 1, &[&a.version_id], 1, 0);
            conn.execute(
                "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
                 VALUES ('st1', ?1, 'so1', 5, 1, 'rc')",
                [&p.id],
            )
            .unwrap();

            let asset_bytes = b"scope-asset";
            let asset_sha = format!("{:x}", sha2::Sha256::digest(asset_bytes));
            let asset_rel = "attachments/objects/dd/dd/scope.bin";
            let asset_abs = dir.join(asset_rel);
            std::fs::create_dir_all(asset_abs.parent().unwrap()).unwrap();
            std::fs::write(&asset_abs, asset_bytes).unwrap();
            let normal = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: &asset_sha,
                    original_name: "scope.bin",
                    kind: crate::contract::AssetKind::Other,
                    mime: "application/octet-stream",
                    size_bytes: asset_bytes.len() as u64,
                    relative_path: asset_rel,
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap();
            let brand_sha = format!("{:x}", sha2::Sha256::digest(b"brand"));
            let brand = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: &brand_sha,
                    original_name: "brand.bin",
                    kind: crate::contract::AssetKind::Other,
                    mime: "application/octet-stream",
                    size_bytes: 5,
                    relative_path: "attachments/objects/dd/dd/brand.bin",
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap();
            let unconfirmed_sha = format!("{:x}", sha2::Sha256::digest(b"unconfirmed"));
            let unconfirmed = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: &unconfirmed_sha,
                    original_name: "unconfirmed.bin",
                    kind: crate::contract::AssetKind::Other,
                    mime: "application/octet-stream",
                    size_bytes: 11,
                    relative_path: "attachments/objects/dd/dd/unconfirmed.bin",
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: false,
                },
            )
            .unwrap();
            for aid in [&normal.id, &brand.id, &unconfirmed.id] {
                conn.execute(
                    "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
                     VALUES (?1, ?2, ?2, 0, 1)",
                    params![p.id, aid],
                )
                .unwrap();
            }
            assert!(private_brand_asset_ids(&conn, "no-brand").unwrap().is_empty());
            conn.execute(
                "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
                 VALUES (?1, '{}', '[]', 'bad-json', 1)",
                [&p.id],
            )
            .unwrap();
            assert!(private_brand_asset_ids(&conn, &p.id).unwrap().is_empty());
            conn.execute(
                "UPDATE project_brands SET asset_ids_json = ?1 WHERE project_id = ?2",
                params![serde_json::to_string(&vec![brand.id.clone()]).unwrap(), p.id],
            )
            .unwrap();
            let (ids, shas) = query_sync_scope_assets(&conn, &p.id).unwrap();
            assert_eq!(ids, vec![normal.id.clone()]);
            assert_eq!(shas, vec![asset_sha.clone()]);
            (
                p.id,
                a.version_id,
                a2.version_id,
                deleted_art.version_id,
                normal.id,
                asset_sha,
            )
        };

        let cfg = sync_config_get(command_state(&state)).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.project_ids, vec![p_id.clone()]);
        assert!(sync_preview_scope(
            command_state(&state),
            "missing-project".into(),
            vec![],
            None,
            None,
        )
        .is_err());
        let preview = sync_preview_scope(
            command_state(&state),
            p_id.clone(),
            vec![
                a_version.clone(),
                a2_version.clone(),
                deleted_version.clone(),
                "missing-v".into(),
            ],
            Some(true),
            Some(true),
        )
        .unwrap();
        assert_eq!(preview.included_versions, vec![a_version.clone(), a2_version.clone()]);
        assert_eq!(preview.included_assets, vec![normal_id.clone()]);
        assert!(preview.included_board);
        assert_eq!(preview.excluded_categories.len(), 8);
        assert!(preview.missing_dependencies.iter().any(|m| m.contains("missing-v")));
        let preview_off = sync_preview_scope(
            command_state(&state),
            p_id.clone(),
            vec![],
            None,
            None,
        )
        .unwrap();
        assert!(preview_off.included_assets.is_empty());
        assert!(!preview_off.included_board);
        let _ = asset_sha;

        assert!(validate_sync_endpoint("not a url").is_err());
        assert!(validate_sync_endpoint("ftp://example.com").is_err());
        assert!(validate_sync_endpoint("mailto:user@example.com").is_err());
        assert!(validate_sync_endpoint("http://example.com").is_err());
        assert_eq!(
            validate_sync_endpoint(" https://sync.example.com/ ").unwrap(),
            "https://sync.example.com"
        );
        assert_eq!(
            validate_sync_endpoint("http://localhost:8080/").unwrap(),
            "http://localhost:8080"
        );

        let state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let (p, c, a, a2) = {
            let conn = lock_db(&state).unwrap();
            let p = crate::projects::repo::create(&conn, "EnableProj", None, None).unwrap();
            let c = repo::conversation::create(&conn, "EnableConv").unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
                params![p.id, c.id],
            )
            .unwrap();
            let a = repo::artifact::create(&conn, &dir, &c.id, crate::contract::ArtifactType::Markdown, "EA", "a", None, "user", None, None, None, None).unwrap();
            let a2 = repo::artifact::update(&conn, &dir, &a.id, &a.version_id, "a2", "user", None, None, None, None).unwrap();
            (p, c, a, a2)
        };
        let secret = "pairing-secret-123";
        let enabled = sync_enable(
            command_state(&state),
            "https://sync.example.com/".into(),
            vec![p.id.clone()],
            " dev-1 ".into(),
            Some(vec![a.version_id.clone(), a.version_id.clone(), "missing".into()]),
            Some(true),
            Some(false),
            Some(secret.into()),
            None,
        )
        .unwrap();
        assert!(enabled.enabled);
        assert_eq!(enabled.endpoint.as_deref(), Some("https://sync.example.com"));
        assert_eq!(enabled.paired_device_id.as_deref(), Some("dev-1"));
        assert_eq!(enabled.project_scopes.len(), 1);
        assert_eq!(enabled.project_scopes[0].selected_version_ids, vec![a.version_id.clone()]);
        assert!(enabled.project_scopes[0].include_assets);
        assert!(!enabled.project_scopes[0].include_board);
        let expected_key = base64::engine::general_purpose::STANDARD
            .encode(sha2::Sha256::digest(secret.as_bytes()).as_slice());
        assert_eq!(state.creds.get(CRED_SYNC_KEY).unwrap().as_deref(), Some(expected_key.as_str()));
        let key_before = state.creds.get(CRED_SYNC_KEY).unwrap().unwrap();

        let err = sync_enable_inner(
            &state,
            "https://sync.example.com".into(),
            vec![p.id.clone()],
            "   ".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(err.message.contains("新设备配对"), "{}", err.message);
        let err = sync_enable_inner(
            &state,
            "https://sync.example.com".into(),
            vec![p.id.clone()],
            "dev-1".into(),
            None,
            None,
            None,
            None,
            Some(vec![SyncProjectScopeInput {
                project_id: "other-project".into(),
                selected_version_ids: vec![],
                include_assets: false,
                include_board: false,
            }]),
        )
        .unwrap_err();
        assert!(err.message.contains("未在项目清单中的项目"), "{}", err.message);
        let err = sync_enable_inner(
            &state,
            "https://sync.example.com".into(),
            vec![],
            "dev-1".into(),
            None,
            None,
            None,
            None,
            Some(vec![SyncProjectScopeInput {
                project_id: "missing-project".into(),
                selected_version_ids: vec![],
                include_assets: false,
                include_board: false,
            }]),
        )
        .unwrap_err();
        assert!(err.message.contains("待同步项目不存在"), "{}", err.message);
        let scoped = sync_enable_inner(
            &state,
            "https://sync.example.com".into(),
            vec![p.id.clone()],
            "dev-2".into(),
            Some(vec!["ignored".into()]),
            Some(true),
            Some(true),
            Some("another-secret-456".into()),
            Some(vec![SyncProjectScopeInput {
                project_id: p.id.clone(),
                selected_version_ids: vec![a2.version_id.clone(), "bad".into()],
                include_assets: false,
                include_board: true,
            }]),
        )
        .unwrap();
        assert_eq!(scoped.paired_device_id.as_deref(), Some("dev-2"));
        assert_eq!(scoped.project_scopes[0].selected_version_ids, vec![a2.version_id.clone()]);
        assert!(!scoped.project_scopes[0].include_assets);
        assert!(scoped.project_scopes[0].include_board);
        assert_eq!(state.creds.get(CRED_SYNC_KEY).unwrap().unwrap(), key_before);

        state.creds.set(CRED_SYNC_KEY, "   ").unwrap();
        let random_key_cfg = sync_enable_inner(
            &state,
            "https://sync.example.com".into(),
            vec![p.id.clone()],
            "dev-3".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(random_key_cfg.enabled);
        let random_key = state.creds.get(CRED_SYNC_KEY).unwrap().unwrap();
        assert_ne!(random_key, "   ");
        assert_eq!(
            base64::engine::general_purpose::STANDARD.decode(random_key).unwrap().len(),
            32
        );
        let _ = c;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_encrypted_sync_envelopes_covers_skips_missing_blobs_assets_board_and_remote_mapping() {
        use base64::Engine as _;
        let conn = test_conn();
        let dir = temp_dir("collect");
        let key = [31u8; 32];
        let proj = crate::projects::repo::create(&conn, "CollectProj", None, None).unwrap();
        let disabled_proj = crate::projects::repo::create(&conn, "DisabledProj", None, None).unwrap();
        let conv = repo::conversation::create(&conn, "CollectConv").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![proj.id, conv.id],
        )
        .unwrap();
        let art = repo::artifact::create(&conn, &dir, &conv.id, crate::contract::ArtifactType::Markdown, "Art", "inline-content", None, "user", None, None, None, None).unwrap();
        set_scope(&conn, &proj.id, 1, &[&art.version_id], 1, 1);
        set_scope(&conn, &disabled_proj.id, 0, &[&art.version_id], 1, 1);

        let asset_bytes = b"collect-asset";
        let asset_sha = sha256_hex(asset_bytes);
        let asset_rel = "attachments/objects/ee/ee/collect.bin";
        let asset_abs = dir.join(asset_rel);
        std::fs::create_dir_all(asset_abs.parent().unwrap()).unwrap();
        std::fs::write(&asset_abs, asset_bytes).unwrap();
        let normal = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &asset_sha,
                original_name: "collect.bin",
                kind: crate::contract::AssetKind::Other,
                mime: "application/octet-stream",
                size_bytes: asset_bytes.len() as u64,
                relative_path: asset_rel,
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
             VALUES (?1, ?2, 'collect', 0, 1)",
            params![proj.id, normal.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
             VALUES (?1, '{}', '[]', 'bad-json', 1)",
            [&proj.id],
        )
        .unwrap();

        let envelopes = collect_encrypted_sync_envelopes(
            &conn,
            &dir,
            &[disabled_proj.id.clone(), "unconfigured".into(), proj.id.clone()],
            &key,
        )
        .unwrap();
        // artifact + asset, board absent (include_board=1 but no board row)
        assert_eq!(envelopes.len(), 2, "{envelopes:?}");
        let decoded: Vec<serde_json::Value> = envelopes
            .iter()
            .map(|env| {
                let cipher = base64::engine::general_purpose::STANDARD
                    .decode(env["ciphertextBase64"].as_str().unwrap())
                    .unwrap();
                serde_json::from_slice(&decrypt_sync_envelope(&key, &cipher).unwrap()).unwrap()
            })
            .collect();
        assert!(decoded.iter().any(|v| v.get("kind").and_then(|k| k.as_str()) == Some("asset")));
        assert!(decoded.iter().any(|v| v.get("versionId").and_then(|k| k.as_str()) == Some(art.version_id.as_str())));

        // Board present adds an envelope.
        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
             VALUES (?1, '[]', '[]', '{}', 1)",
            [&proj.id],
        )
        .unwrap();
        let with_board = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap();
        assert_eq!(with_board.len(), 3);

        // Remote mapping re-uses remote artifact/version identity.
        ensure_sync_remote_map(&conn).unwrap();
        sync_remote_record(&conn, &proj.id, "remote-art", "remote-ver", &art.id, &art.version_id, 1).unwrap();
        let remapped = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap();
        let remapped_decoded: Vec<serde_json::Value> = remapped
            .iter()
            .filter_map(|env| {
                let cipher = base64::engine::general_purpose::STANDARD
                    .decode(env["ciphertextBase64"].as_str().unwrap())
                    .ok()?;
                serde_json::from_slice(&decrypt_sync_envelope(&key, &cipher).unwrap()).ok()
            })
            .collect();
        assert!(remapped_decoded.iter().any(|v| {
            v.get("artifactId").and_then(|x| x.as_str()) == Some("remote-art")
                && v.get("versionId").and_then(|x| x.as_str()) == Some("remote-ver")
        }));
        assert!(sync_remote_lookup(&conn, &proj.id, "remote-art", "remote-ver").unwrap().is_some());

        // Malformed selected_versions_json falls back to empty selection (still includes asset/board).
        conn.execute(
            "UPDATE sync_projects SET selected_versions_json = 'bad-json' WHERE project_id = ?1",
            [&proj.id],
        )
        .unwrap();
        let malformed_selection =
            collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap();
        assert!(!malformed_selection.iter().any(|env| {
            let cipher = base64::engine::general_purpose::STANDARD
                .decode(env["ciphertextBase64"].as_str().unwrap())
                .unwrap();
            let v: serde_json::Value =
                serde_json::from_slice(&decrypt_sync_envelope(&key, &cipher).unwrap()).unwrap();
            v.get("versionId").is_some()
        }));
        set_scope(&conn, &proj.id, 1, &[&art.version_id], 1, 0);

        // Missing artifact data_dir / missing blob / no content and no path.
        conn.execute(
            "UPDATE artifact_versions SET content = NULL, file_path = 'missing.txt' WHERE id = ?1",
            [&art.version_id],
        )
        .unwrap();
        let err = collect_encrypted_sync_envelopes(&conn, std::path::Path::new(""), &[proj.id.clone()], &key).unwrap_err();
        assert!(err.message.contains("缺少磁盘数据目录"), "{}", err.message);
        let err = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap_err();
        assert!(err.message.contains("缺少磁盘 blob"), "{}", err.message);
        conn.execute(
            "UPDATE artifact_versions SET content = NULL, file_path = NULL WHERE id = ?1",
            [&art.version_id],
        )
        .unwrap();
        let err = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap_err();
        assert!(err.message.contains("既无内联内容也无磁盘 blob"), "{}", err.message);

        // Asset missing data_dir and missing blob.
        set_scope(&conn, &proj.id, 1, &[], 1, 0);
        let err = collect_encrypted_sync_envelopes(&conn, std::path::Path::new(""), &[proj.id.clone()], &key).unwrap_err();
        assert!(err.message.contains("同步资产缺少磁盘数据目录"), "{}", err.message);
        std::fs::remove_file(&asset_abs).unwrap();
        let err = collect_encrypted_sync_envelopes(&conn, &dir, &[proj.id.clone()], &key).unwrap_err();
        assert!(err.message.contains("同步资产缺少磁盘 blob"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn http_push_pull_and_receipt_edge_branches() {
        use base64::Engine as _;
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|Json(body): Json<serde_json::Value>| async move {
                    let cursor = body["cursor"].as_str().unwrap_or("");
                    match cursor {
                        "empty-ok" => (StatusCode::OK, Json(json!({}))),
                        "conflict-empty" => (StatusCode::CONFLICT, Json(json!({}))),
                        "error" => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({}))),
                        _ => (StatusCode::OK, Json(json!({"cursor": "ok", "accepted": 1}))),
                    }
                }),
            )
            .route(
                "/v1/sync/pull",
                get(
                    |Query(params): Query<HashMap<String, String>>| async move {
                        match params.get("cursor").map(String::as_str).unwrap_or("") {
                            "err" => (StatusCode::INTERNAL_SERVER_ERROR, "fail").into_response(),
                            "badjson" => (StatusCode::OK, "not-json").into_response(),
                            "empty" => (StatusCode::OK, Json(json!({"foo": 1}))).into_response(),
                            _ => (StatusCode::OK, Json(json!({"objects": [{"id": "o1"}]}))).into_response(),
                        }
                    },
                ),
            )
            .route(
                "/v1/sync/objects/{id}",
                delete(
                    |AxumPath(id): AxumPath<String>| async move {
                        let response: Response = match id.as_str() {
                            "err" => (StatusCode::INTERNAL_SERVER_ERROR, "fail").into_response(),
                            "badjson" => (StatusCode::OK, "not-json").into_response(),
                            "noreceipt" => (StatusCode::OK, Json(json!({"receiptId": "  "}))).into_response(),
                            "badobject" => (StatusCode::OK, Json(json!({"receiptId": "r", "objectId": 123}))).into_response(),
                            "badproject" => (StatusCode::OK, Json(json!({"receiptId": "r", "projectId": 123}))).into_response(),
                            "baddeleted" => (StatusCode::OK, Json(json!({"receiptId": "r", "deleted": "other"}))).into_response(),
                            "ok" => (StatusCode::OK, Json(json!({
                                "receiptId": "rcpt-ok",
                                "objectId": "ok",
                                "projectId": "some-project",
                                "deleted": "ok"
                            }))).into_response(),
                            _ => (StatusCode::OK, Json(json!({"receiptId": format!("rcpt-{id}")}))).into_response(),
                        };
                        response
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");

        let (cursor, conflicts, accepted) =
            sync_run_once_http_with_auth(&ep, "c1", vec![json!({})], Some(" tok ")).await.unwrap();
        assert_eq!(cursor, "ok");
        assert!(conflicts.is_empty());
        assert_eq!(accepted, 1);
        let (cursor, _, accepted) =
            sync_run_once_http_with_auth(&ep, "empty-ok", vec![json!({}), json!({})], Some("   ")).await.unwrap();
        assert!(cursor.starts_with("cur-"));
        assert_eq!(accepted, 2);
        let (cursor, conflicts, accepted) =
            sync_run_once_http_with_auth(&ep, "conflict-empty", vec![], None).await.unwrap();
        assert!(cursor.starts_with("conflict-"));
        assert!(conflicts.is_empty());
        assert_eq!(accepted, 0);
        let err = sync_run_once_http(&ep, "error", vec![]).await.unwrap_err();
        assert!(err.message.contains("HTTP 500"), "{}", err.message);

        let objects = sync_pull_remote_objects_http(&ep, "").await.unwrap();
        assert_eq!(objects.len(), 1);
        let objects = sync_pull_remote_objects_http_with_auth(&ep, "", Some("tok")).await.unwrap();
        assert_eq!(objects.len(), 1);
        let (empty_objects, bytes) =
            sync_pull_remote_objects_http_with_auth_bytes(&ep, "empty", Some("  ")).await.unwrap();
        assert!(empty_objects.is_empty());
        assert!(bytes > 0);
        assert!(sync_pull_remote_objects_http(&ep, "err").await.is_err());
        assert!(sync_pull_remote_objects_http(&ep, "badjson").await.is_err());

        assert_eq!(
            request_remote_delete_receipt_with_auth(&ep, "ok", Some("tok")).await.as_deref(),
            Some("rcpt-ok")
        );
        assert_eq!(request_remote_delete_receipt(&ep, "plain").await.as_deref(), Some("rcpt-plain"));
        for id in ["err", "badjson", "noreceipt", "badobject", "badproject", "baddeleted"] {
            assert!(request_remote_delete_receipt(&ep, id).await.is_none(), "id={id}");
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = listener.local_addr().unwrap();
        drop(listener);
        let dead_ep = format!("http://{dead_addr}");
        assert!(sync_run_once_http(&dead_ep, "", vec![]).await.is_err());
        assert!(sync_pull_remote_objects_http(&dead_ep, "").await.is_err());
        assert!(request_remote_delete_receipt(&dead_ep, "x").await.is_none());

        assert!(verify_sync_asset_sha("short", b"x").is_err());
        assert!(verify_sync_asset_sha(&"z".repeat(64), b"x").is_err());
        let good_sha = sha256_hex(b"payload");
        assert!(verify_sync_asset_sha(&good_sha, b"other").is_err());
        assert!(verify_sync_asset_sha(&good_sha.to_ascii_uppercase(), b"payload").is_ok());
        let _ = base64::engine::general_purpose::STANDARD.encode(b"x");

        assert!(sync_validate_artifact_title("  ").is_err());
        assert!(sync_validate_artifact_title(&"t".repeat(257)).is_err());
        assert_eq!(sync_validate_artifact_title("  Title ").unwrap(), "Title");
        let too_big = "x".repeat(SYNC_MAX_ARTIFACT_BYTES + 1);
        assert!(sync_validate_artifact_content(crate::contract::ArtifactType::Markdown, &too_big).is_err());
        assert!(sync_validate_artifact_content(crate::contract::ArtifactType::Chart, "bad").is_err());
        assert!(sync_validate_artifact_content(
            crate::contract::ArtifactType::Chart,
            r#"{"schemaVersion":1,"kind":"bar","categories":["A"],"series":[{"name":"S","values":[1]}]}"#
        )
        .is_ok());
        assert!(sync_validate_artifact_content(crate::contract::ArtifactType::Composition, "bad").is_err());
        let custom_type: crate::contract::ArtifactType = "custom:card".parse().unwrap();
        assert!(sync_validate_artifact_content(custom_type, "bad-json").is_err());
        assert!(sync_validate_artifact_content(
            "custom:card".parse().unwrap(),
            "[]"
        )
        .is_err());
        assert!(sync_validate_artifact_content("custom:card".parse().unwrap(), "{}").is_ok());

        let conn = test_conn();
        let dir = temp_dir("branch-helper");
        let conv = repo::conversation::create(&conn, "Branch").unwrap();
        assert!(sync_create_artifact_in_tx(&conn, &conv.id, crate::contract::ArtifactType::Markdown, "T", "C", "bogus").is_err());
        assert!(sync_create_artifact_in_tx(&conn, "missing", crate::contract::ArtifactType::Markdown, "T", "C", "user").is_err());
        let base = repo::artifact::create(&conn, &dir, &conv.id, crate::contract::ArtifactType::Markdown, "Base", "base", None, "user", None, None, None, None).unwrap();
        assert!(sync_create_artifact_branch_in_tx(
            &conn,
            &dir,
            &conv.id,
            &base.id,
            &base.version_id,
            None,
            "x",
            "bogus",
        )
        .is_err());
        let (_, new_vid) = sync_create_artifact_branch_in_tx(
            &conn,
            &dir,
            &conv.id,
            &base.id,
            &base.version_id,
            None,
            "derived",
            "user",
        )
        .unwrap();
        let derived = repo::artifact::read(&conn, &dir, &base.id, Some(&new_vid)).unwrap();
        assert_eq!(derived.content, "derived");
        assert_eq!(derived.change_summary.as_deref(), Some("从 v1 派生新方案"));
        let long_label = "L".repeat(130);
        let (_, labelled_vid) = sync_create_artifact_branch_in_tx(
            &conn,
            &dir,
            &conv.id,
            &base.id,
            &base.version_id,
            Some(long_label.as_str()),
            "labelled",
            "agent",
        )
        .unwrap();
        let labelled = repo::artifact::read(&conn, &dir, &base.id, Some(&labelled_vid)).unwrap();
        assert!(labelled.change_summary.as_deref().unwrap().contains(&"L".repeat(120)));
        let _ = std::fs::remove_dir_all(&dir);
        handle.abort();
    }

    #[test]
    fn apply_pulled_sync_objects_covers_validation_assets_board_artifacts_and_conflicts() {
        use base64::Engine as _;
        let conn = test_conn();
        let dir = temp_dir("apply");
        ensure_sync_remote_map(&conn).unwrap();
        let key = [41u8; 32];
        let proj = crate::projects::repo::create(&conn, "ApplyProj", None, None).unwrap();
        set_scope(&conn, &proj.id, 1, &["v-opt-in"], 1, 1);

        assert_eq!(
            apply_pulled_sync_objects(&conn, &dir, &key, &[json!({})]).unwrap(),
            0
        );
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[json!({"ciphertextBase64": "!!!"})]
        )
        .is_err());
        let not_json_cipher = encrypt_sync_envelope(&key, b"not-json").unwrap();
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[json!({
                "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&not_json_cipher)
            })]
        )
        .is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(&key, json!({"artifactId": "a", "versionId": "v", "content": "c"}))]
        )
        .is_err());

        conn.execute(
            "UPDATE sync_projects SET selected_versions_json = 'bad-json' WHERE project_id = ?1",
            [&proj.id],
        )
        .unwrap();
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "artifactId": "a", "versionId": "v", "content": "c"})
            )]
        )
        .is_err());
        set_scope(&conn, &proj.id, 1, &["v-opt-in"], 1, 1);

        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "kind": "asset", "sha256": "short"})
            )]
        )
        .is_err());
        let bytes = b"pulled-asset-default";
        let sha = sha256_hex(bytes);
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "kind": "asset", "sha256": sha, "dataBase64": "!!!"})
            )]
        )
        .is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "kind": "asset", "sha256": sha})
            )]
        )
        .is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "kind": "asset", "sha256": sha, "dataBase64": ""})
            )]
        )
        .is_err());

        let default_asset = enc_obj(
            &key,
            json!({"projectId": proj.id, "kind": "asset", "sha256": sha, "dataBase64": b64}),
        );
        assert_eq!(
            apply_pulled_sync_objects(&conn, std::path::Path::new(""), &key, &[default_asset.clone()])
                .unwrap(),
            1
        );
        let stored = repo::asset::get_by_sha256(&conn, &sha).unwrap().unwrap();
        assert_eq!(stored.original_name, "synced-asset");
        assert_eq!(stored.mime, "application/octet-stream");

        // Existing local record paths: no bytes, empty bytes, mismatched bytes, matching bytes.
        let no_bytes = enc_obj(
            &key,
            json!({"projectId": proj.id, "kind": "asset", "sha256": sha}),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[no_bytes]).unwrap(), 1);
        let empty_bytes = enc_obj(
            &key,
            json!({"projectId": proj.id, "kind": "asset", "sha256": sha, "dataBase64": ""}),
        );
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &[empty_bytes]).is_err());
        let wrong_b64 = base64::engine::general_purpose::STANDARD.encode(b"wrong");
        let wrong_bytes = enc_obj(
            &key,
            json!({"projectId": proj.id, "kind": "asset", "sha256": sha, "dataBase64": wrong_b64}),
        );
        assert!(apply_pulled_sync_objects(&conn, &dir, &key, &[wrong_bytes]).is_err());
        let good_again = enc_obj(
            &key,
            json!({"projectId": proj.id, "kind": "asset", "sha256": sha, "dataBase64": b64}),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[good_again]).unwrap(), 1);

        // Pre-existing target file (existed_before=true) is overwritten and not staged as new.
        let pre_bytes = b"pre-existing-asset";
        let pre_sha = sha256_hex(pre_bytes);
        let pre_rel = format!("assets/{pre_sha}");
        let pre_abs = dir.join(&pre_rel);
        std::fs::create_dir_all(pre_abs.parent().unwrap()).unwrap();
        std::fs::write(&pre_abs, b"old").unwrap();
        let pre_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "kind": "asset",
                "sha256": pre_sha,
                "dataBase64": base64::engine::general_purpose::STANDARD.encode(pre_bytes)
            }),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[pre_payload]).unwrap(), 1);
        assert_eq!(std::fs::read(&pre_abs).unwrap(), pre_bytes.to_vec());

        // Write failures: parent path is a file, and target path is a directory.
        let fail_bytes = b"fail-asset";
        let fail_sha = sha256_hex(fail_bytes);
        let fail_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "kind": "asset",
                "sha256": fail_sha,
                "dataBase64": base64::engine::general_purpose::STANDARD.encode(fail_bytes)
            }),
        );
        let dir_parent_file = temp_dir("asset-parent-file");
        std::fs::write(dir_parent_file.join("assets"), b"file").unwrap();
        assert!(apply_pulled_sync_objects(&conn, &dir_parent_file, &key, &[fail_payload.clone()]).is_err());
        let dir_target_dir = temp_dir("asset-target-dir");
        std::fs::create_dir_all(dir_target_dir.join(format!("assets/{fail_sha}"))).unwrap();
        assert!(apply_pulled_sync_objects(&conn, &dir_target_dir, &key, &[fail_payload]).is_err());
        let _ = std::fs::remove_dir_all(&dir_parent_file);
        let _ = std::fs::remove_dir_all(&dir_target_dir);

        // Board with minimal fields uses defaults.
        assert_eq!(
            apply_pulled_sync_objects(
                &conn,
                &dir,
                &key,
                &[enc_obj(&key, json!({"projectId": proj.id, "kind": "board"}))]
            )
            .unwrap(),
            1
        );
        let (nodes, edges, transform): (String, String, String) = conn
            .query_row(
                "SELECT nodes_json, edges_json, transform_json FROM project_boards WHERE project_id = ?1",
                [&proj.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(nodes, "[]");
        assert_eq!(edges, "[]");
        assert_eq!(transform, "{\"x\":0,\"y\":0,\"scale\":1}");
        assert_eq!(
            apply_pulled_sync_objects(
                &conn,
                &dir,
                &key,
                &[enc_obj(
                    &key,
                    json!({"projectId": proj.id, "kind": "board", "transform": 123})
                )]
            )
            .unwrap(),
            1
        );
        let transform2: String = conn
            .query_row(
                "SELECT transform_json FROM project_boards WHERE project_id = ?1",
                [&proj.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(transform2, "{\"x\":0,\"y\":0,\"scale\":1}");

        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(&key, json!({"projectId": proj.id, "kind": "weird"}))]
        )
        .is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "artifactId": "a1", "versionId": "v1"})
            )]
        )
        .is_err());
        assert!(apply_pulled_sync_objects(
            &conn,
            &dir,
            &key,
            &[enc_obj(
                &key,
                json!({"projectId": proj.id, "artifactId": "a1", "content": "x"})
            )]
        )
        .is_err());

        // Stale remote mapping to a deleted local artifact -> materialize in new conversation,
        // default title/type fallback, invalid type falls back to markdown.
        sync_remote_record(&conn, &proj.id, "stale-art", "stale-v", "gone-art", "gone-v", 1).unwrap();
        let stale_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "artifactId": "stale-art",
                "versionId": "stale-v",
                "type": "bogus-type",
                "content": "fresh-content"
            }),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[stale_payload]).unwrap(), 1);
        let (title, kind, content, conv_id): (String, String, String, String) = conn
            .query_row(
                "SELECT a.title, a.type, v.content, a.conversation_id FROM artifacts a
                 JOIN artifact_versions v ON v.artifact_id = a.id
                 WHERE v.content = 'fresh-content'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(title, "同步作品");
        assert_eq!(kind, "markdown");
        assert_eq!(content, "fresh-content");
        let conv_title: String = conn
            .query_row("SELECT title FROM conversations WHERE id = ?1", [&conv_id], |r| r.get(0))
            .unwrap();
        assert_eq!(conv_title, "跨设备同步导入");
        let mapped_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sync_remote_artifacts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mapped_count, 1);

        // Same remote artifact, new version with identical content -> existing_versions match path.
        let same_content_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "artifactId": "stale-art",
                "versionId": "stale-v2",
                "type": "markdown",
                "title": "Duplicate",
                "content": "fresh-content"
            }),
        );
        assert_eq!(
            apply_pulled_sync_objects(&conn, &dir, &key, &[same_content_payload]).unwrap(),
            1
        );

        // New remote artifact in project with existing conversation uses existing conversation.
        let second_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "artifactId": "second-new",
                "versionId": "v1",
                "type": "markdown",
                "title": "Second",
                "content": "second-content"
            }),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[second_payload.clone()]).unwrap(), 1);
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[second_payload]).unwrap(), 0);

        // Conflict branch preserves both local and remote content.
        let local = repo::artifact::create(&conn, &dir, &conv_id, crate::contract::ArtifactType::Markdown, "Local", "local-content", None, "user", None, None, None, None).unwrap();
        let conflict_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "artifactId": local.id,
                "versionId": "remote-conflict-v1",
                "type": "markdown",
                "title": "Remote",
                "content": "remote-content"
            }),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[conflict_payload]).unwrap(), 1);
        let versions: Vec<(String, String, Option<String>)> = {
            let mut stmt = conn
                .prepare("SELECT id, content, change_summary FROM artifact_versions WHERE artifact_id = ?1 ORDER BY created_at ASC, id ASC")
                .unwrap();
            stmt.query_map([&local.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(versions.len(), 2);
        assert!(versions.iter().any(|(_, c, _)| c == "remote-content"));
        assert!(versions
            .iter()
            .any(|(_, c, s)| c == "remote-content" && s.as_deref().unwrap_or("").contains("跨设备冲突副本")));

        // Existing content equal but not found in inline version list (file-backed version column NULL).
        let same_doc = repo::artifact::create(&conn, &dir, &conv_id, crate::contract::ArtifactType::Markdown, "Same", "same-content", None, "user", None, None, None, None).unwrap();
        std::fs::create_dir_all(dir.join("artifacts")).unwrap();
        std::fs::write(dir.join("artifacts/same.txt"), "same-content").unwrap();
        conn.execute(
            "UPDATE artifact_versions SET content = NULL, file_path = 'artifacts/same.txt' WHERE id = ?1",
            [&same_doc.version_id],
        )
        .unwrap();
        let same_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "artifactId": same_doc.id,
                "versionId": "same-remote-v1",
                "type": "markdown",
                "title": "Same",
                "content": "same-content"
            }),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[same_payload]).unwrap(), 1);
        let same_mapping: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sync_remote_artifacts WHERE remote_artifact_id = ?1 AND remote_version_id = 'same-remote-v1'",
                [&same_doc.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(same_mapping, 1);

        // Local artifact with no current version is skipped without creating a duplicate.
        let null_current = repo::artifact::create(&conn, &dir, &conv_id, crate::contract::ArtifactType::Markdown, "NullCurrent", "nc", None, "user", None, None, None, None).unwrap();
        conn.execute(
            "UPDATE artifacts SET current_version_id = NULL WHERE id = ?1",
            [&null_current.id],
        )
        .unwrap();
        let null_payload = enc_obj(
            &key,
            json!({
                "projectId": proj.id,
                "artifactId": null_current.id,
                "versionId": "null-v1",
                "content": "ignored"
            }),
        );
        assert_eq!(apply_pulled_sync_objects(&conn, &dir, &key, &[null_payload]).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sync_run_once_inner_offline_missing_key_pull_failures_and_cancellation() {
        use base64::Engine as _;
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = crate::AppState::new(test_conn(), creds.clone());
        let disabled = sync_run_once_inner(&state).await.unwrap();
        assert_eq!(disabled.cursor, "disabled");
        assert!(!disabled.paused_offline);
        assert_eq!(disabled.synced_objects, 0);
        let wrapper_disabled = sync_run_once(command_state(&state)).await.unwrap();
        assert_eq!(wrapper_disabled.cursor, "disabled");

        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
        }
        let err = sync_run_once_inner(&state).await.unwrap_err();
        assert!(err.message.contains("未配置同步端点"), "{}", err.message);

        let ep = "http://127.0.0.1:9".to_owned();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
            conn.execute(
                "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
                 VALUES ('t1', 'p', 'o', 1, 1, 'r')",
                [],
            )
            .unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let offline = sync_run_once_inner(&state).await.unwrap();
        assert!(offline.paused_offline);
        assert_eq!(offline.cursor, "paused-offline");
        assert_eq!(offline.tombstones.len(), 1);
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }

        let err = sync_run_once_inner(&state).await.unwrap_err();
        assert!(err.message.contains("缺少同步加密主密钥"), "{}", err.message);
        creds.set(CRED_SYNC_KEY, "!!!").unwrap();
        let err = sync_run_once_inner(&state).await.unwrap_err();
        assert!(err.message.contains("主密钥格式损坏"), "{}", err.message);
        creds.set(
            CRED_SYNC_KEY,
            &base64::engine::general_purpose::STANDARD.encode([1u8; 4]),
        )
        .unwrap();
        let err = sync_run_once_inner(&state).await.unwrap_err();
        assert!(err.message.contains("长度必须为 256 位"), "{}", err.message);

        // Pull failure audits error and leaves cursor untouched.
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async { (StatusCode::OK, Json(json!({"cursor": "cur-new", "accepted": 0}))) }),
            )
            .route(
                "/v1/sync/pull",
                get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "fail") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let good_key = base64::engine::general_purpose::STANDARD.encode([5u8; 32]);
        creds.set(CRED_SYNC_KEY, &good_key).unwrap();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &format!("http://{addr}")).unwrap();
        }
        assert!(sync_run_once_inner(&state).await.is_err());
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(5)).unwrap();
            assert!(logs.iter().any(|l| l.category == "sync" && l.outcome == "error"));
            let cursor_rows: i64 = conn.query_row("SELECT COUNT(*) FROM sync_cursors", [], |r| r.get(0)).unwrap();
            assert_eq!(cursor_rows, 0);
        }
        handle.abort();

        // Successful pull with zero remote objects completes and advances cursor.
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async { (StatusCode::OK, Json(json!({"cursor": "cur-empty", "accepted": 0}))) }),
            )
            .route(
                "/v1/sync/pull",
                get(|| async { (StatusCode::OK, Json(json!({"objects": []}))) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        creds.set(CRED_SYNC_KEY, &good_key).unwrap();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &format!("http://{addr}")).unwrap();
        }
        let empty_state = sync_run_once_inner(&state).await.unwrap();
        assert_eq!(empty_state.cursor, "cur-empty");
        assert_eq!(empty_state.synced_objects, 0);
        assert!(!empty_state.paused_offline);
        {
            let conn = lock_db(&state).unwrap();
            conn.execute("DELETE FROM sync_cursors", []).unwrap();
        }
        handle.abort();

        // Key mutations between push and pull are validated again after pull.
        let mode = Arc::new(AtomicUsize::new(0));
        let mode_for_route = mode.clone();
        let creds_for_route = creds.clone();
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async { (StatusCode::OK, Json(json!({"cursor": "cur", "accepted": 0}))) }),
            )
            .route(
                "/v1/sync/pull",
                get(move || {
                    let mode = mode_for_route.clone();
                    let creds = creds_for_route.clone();
                    async move {
                        match mode.load(Ordering::SeqCst) {
                            0 => {
                                creds.delete(CRED_SYNC_KEY).unwrap();
                            }
                            1 => {
                                creds.set(CRED_SYNC_KEY, "!!!").unwrap();
                            }
                            _ => {
                                creds
                                    .set(
                                        CRED_SYNC_KEY,
                                        &base64::engine::general_purpose::STANDARD.encode([1u8; 4]),
                                    )
                                    .unwrap();
                            }
                        }
                        (StatusCode::OK, Json(json!({"objects": [{"id": "x"}]})))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &format!("http://{addr}")).unwrap();
        }
        for (m, needle) in [
            (0usize, "缺少同步主密钥，无法解密远端对象"),
            (1, "同步主密钥格式无效"),
            (2, "同步主密钥长度无效"),
        ] {
            creds.set(CRED_SYNC_KEY, &good_key).unwrap();
            mode.store(m, Ordering::SeqCst);
            let err = sync_run_once_inner(&state).await.unwrap_err();
            assert!(err.message.contains(needle), "mode={m} err={}", err.message);
        }
        handle.abort();

        // Push cancellation records cancelled audit and removes inflight entry.
        let entered = Arc::new(AtomicBool::new(false));
        let entered_push = entered.clone();
        let app = Router::new().route(
            "/v1/sync/push",
            post(move || {
                let entered = entered_push.clone();
                async move {
                    entered.store(true, Ordering::SeqCst);
                    std::future::pending::<Response>().await
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        creds.set(CRED_SYNC_KEY, &good_key).unwrap();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &format!("http://{addr}")).unwrap();
        }
        let state_arc = Arc::new(state);
        let st = state_arc.clone();
        let run_handle = tokio::spawn(async move { sync_run_once_inner(st.as_ref()).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if entered.load(Ordering::SeqCst) {
                    let map = state_arc.inflight.lock().unwrap();
                    if let Some(tok) = map.keys().find(|k| k.starts_with("sync:")).and_then(|k| map.get(k)) {
                        tok.cancel();
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let err = run_handle.await.unwrap().unwrap_err();
        assert!(err.message.contains("取消"), "{}", err.message);
        {
            let conn = lock_db(&state_arc).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(5)).unwrap();
            assert!(logs.iter().any(|l| l.category == "sync" && l.outcome == "cancelled"));
            let cursor_rows: i64 = conn.query_row("SELECT COUNT(*) FROM sync_cursors", [], |r| r.get(0)).unwrap();
            assert_eq!(cursor_rows, 0);
        }
        server.abort();

        // Pull cancellation records cancelled audit and never advances cursor.
        let pull_entered = Arc::new(AtomicBool::new(false));
        let pull_entered_route = pull_entered.clone();
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async { (StatusCode::OK, Json(json!({"cursor": "cur", "accepted": 0}))) }),
            )
            .route(
                "/v1/sync/pull",
                get(move || {
                    let entered = pull_entered_route.clone();
                    async move {
                        entered.store(true, Ordering::SeqCst);
                        std::future::pending::<Response>().await
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        {
            let conn = lock_db(&state_arc).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &format!("http://{addr}")).unwrap();
        }
        let st = state_arc.clone();
        let run_handle = tokio::spawn(async move { sync_run_once_inner(st.as_ref()).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if pull_entered.load(Ordering::SeqCst) {
                    let map = state_arc.inflight.lock().unwrap();
                    if let Some(tok) = map.keys().find(|k| k.starts_with("sync:")).and_then(|k| map.get(k)) {
                        tok.cancel();
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let err = run_handle.await.unwrap().unwrap_err();
        assert!(err.message.contains("取消"), "{}", err.message);
        {
            let conn = lock_db(&state_arc).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(5)).unwrap();
            assert!(logs.iter().any(|l| l.category == "sync" && l.outcome == "cancelled"));
            let cursor_rows: i64 = conn.query_row("SELECT COUNT(*) FROM sync_cursors", [], |r| r.get(0)).unwrap();
            assert_eq!(cursor_rows, 0);
        }
        server.abort();
    }

    #[tokio::test]
    async fn sync_disable_revoke_and_remote_delete_confirmation_edges() {
        let dir = temp_dir("disable");
        let mut state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = dir.clone();
        state.creds.set(CRED_SYNC_KEY, "secret-key").unwrap();
        let sync_token = CancellationToken::new();
        let other_token = CancellationToken::new();
        {
            let conn = lock_db(&state).unwrap();
            let proj = crate::projects::repo::create(&conn, "DisableProj", None, None).unwrap();
            set_scope(&conn, &proj.id, 1, &["v1"], 1, 1);
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, "https://sync.example.com").unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-1").unwrap();
            conn.execute(
                "INSERT INTO sync_cursors (endpoint, cursor, updated_at) VALUES ('ep', 'cur', 1)",
                [],
            )
            .unwrap();
        }
        {
            let mut inflight = state.inflight.lock().unwrap();
            inflight.insert("sync:abc".into(), sync_token.clone());
            inflight.insert("other:1".into(), other_token.clone());
        }
        let cfg = sync_disable_and_revoke(command_state(&state)).unwrap();
        assert!(!cfg.enabled);
        assert!(cfg.endpoint.is_none());
        assert!(cfg.paired_device_id.is_none());
        assert!(sync_token.is_cancelled());
        assert!(!other_token.is_cancelled());
        assert!(state.creds.get(CRED_SYNC_KEY).unwrap().is_none());
        {
            let conn = lock_db(&state).unwrap();
            assert_eq!(repo::settings::get(&conn, KEY_SYNC_ENABLED).unwrap().as_deref(), Some("false"));
            assert_eq!(repo::settings::get(&conn, KEY_SYNC_ENDPOINT).unwrap().as_deref(), Some(""));
            assert_eq!(repo::settings::get(&conn, KEY_SYNC_DEVICE_ID).unwrap().as_deref(), Some(""));
            let enabled: i64 = conn.query_row("SELECT COUNT(*) FROM sync_projects WHERE enabled = 1", [], |r| r.get(0)).unwrap();
            assert_eq!(enabled, 0);
            let cursors: i64 = conn.query_row("SELECT COUNT(*) FROM sync_cursors", [], |r| r.get(0)).unwrap();
            assert_eq!(cursors, 0);
        }
        assert!(sync_disable_and_revoke(command_state(&state)).unwrap().endpoint.is_none());

        // Remote delete validation, wrapper success, cancellation, and final disabled check.
        let expected_project = Arc::new(std::sync::Mutex::new(String::new()));
        let cancel_entered = Arc::new(AtomicBool::new(false));
        let slow_entered = Arc::new(AtomicBool::new(false));
        let slow_release = Arc::new(AtomicBool::new(false));
        let expected_project_route = expected_project.clone();
        let cancel_entered_route = cancel_entered.clone();
        let slow_entered_route = slow_entered.clone();
        let slow_release_route = slow_release.clone();
        let app = Router::new().route(
            "/v1/sync/objects/{id}",
            delete(move |AxumPath(id): AxumPath<String>| {
                let expected_project = expected_project_route.clone();
                let cancel_entered = cancel_entered_route.clone();
                let slow_entered = slow_entered_route.clone();
                let slow_release = slow_release_route.clone();
                async move {
                    if id == "cancel" {
                        cancel_entered.store(true, Ordering::SeqCst);
                        std::future::pending::<Response>().await
                    } else if id == "slow" {
                        slow_entered.store(true, Ordering::SeqCst);
                        while !slow_release.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        let project = expected_project.lock().unwrap().clone();
                        (StatusCode::OK, Json(json!({
                            "receiptId": "rcpt-slow",
                            "objectId": "slow",
                            "projectId": project,
                            "deleted": "slow"
                        })))
                        .into_response()
                    } else {
                        let project = expected_project.lock().unwrap().clone();
                        (StatusCode::OK, Json(json!({
                            "receiptId": format!("rcpt-{id}"),
                            "objectId": id,
                            "projectId": project,
                            "deleted": id
                        })))
                        .into_response()
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");

        let state2 = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let proj2 = {
            let conn = lock_db(&state2).unwrap();
            crate::projects::repo::create(&conn, "DeleteEdgeProj", None, None).unwrap()
        };
        *expected_project.lock().unwrap() = proj2.id.clone();
        assert!(sync_confirm_remote_delete(
            command_state(&state2),
            proj2.id.clone(),
            "obj".into(),
            false,
            None,
        )
        .await
        .unwrap_err()
        .message
        .contains("二次确认"));
        assert!(sync_confirm_remote_delete(
            command_state(&state2),
            proj2.id.clone(),
            "  ".into(),
            true,
            None,
        )
        .await
        .unwrap_err()
        .message
        .contains("缺少对象标识"));
        assert!(sync_confirm_remote_delete(
            command_state(&state2),
            proj2.id.clone(),
            "obj".into(),
            true,
            None,
        )
        .await
        .unwrap_err()
        .message
        .contains("未启用"));
        {
            let conn = lock_db(&state2).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            set_scope(&conn, &proj2.id, 1, &["v1"], 1, 1);
        }
        assert!(sync_confirm_remote_delete(
            command_state(&state2),
            proj2.id.clone(),
            "obj".into(),
            true,
            None,
        )
        .await
        .unwrap_err()
        .message
        .contains("未配置同步端点"));
        {
            let conn = lock_db(&state2).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-2").unwrap();
        }
        let tomb = sync_confirm_remote_delete(
            command_state(&state2),
            proj2.id.clone(),
            "obj".into(),
            true,
            Some("ignored".into()),
        )
        .await
        .unwrap();
        assert!(tomb.remote_confirmed);
        assert_eq!(tomb.receipt_id.as_deref(), Some("rcpt-obj"));

        let state2 = Arc::new(state2);
        let st = state2.clone();
        let proj_id = proj2.id.clone();
        let cancel_handle = tokio::spawn(async move {
            sync_confirm_remote_delete_inner(st.as_ref(), proj_id, "cancel".into(), true, None).await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if cancel_entered.load(Ordering::SeqCst) {
                    let map = state2.inflight.lock().unwrap();
                    if let Some(tok) = map
                        .keys()
                        .find(|k| k.starts_with("sync:delete:"))
                        .and_then(|k| map.get(k))
                    {
                        tok.cancel();
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let err = cancel_handle.await.unwrap().unwrap_err();
        assert!(err.message.contains("取消"), "{}", err.message);
        {
            let conn = lock_db(&state2).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(5)).unwrap();
            assert!(logs.iter().any(|l| l.category == "sync" && l.outcome == "cancelled"));
        }

        let st = state2.clone();
        let proj_id = proj2.id.clone();
        let slow_handle = tokio::spawn(async move {
            sync_confirm_remote_delete_inner(st.as_ref(), proj_id, "slow".into(), true, None).await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if slow_entered.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        {
            let conn = lock_db(&state2).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "false").unwrap();
        }
        slow_release.store(true, Ordering::SeqCst);
        let err = slow_handle.await.unwrap().unwrap_err();
        assert!(err.message.contains("同步已停用"), "{}", err.message);
        {
            let conn = lock_db(&state2).unwrap();
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM sync_tombstones WHERE object_id = 'slow'", [], |r| r.get(0)).unwrap();
            assert_eq!(count, 0);
        }
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
#[cfg(test)]
mod coverage_extra {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::repo::test_conn;
    use axum::{
        extract::Path as AxumPath,
        http::StatusCode,
        routing::{delete, get, post},
        Json, Router,
    };
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn command_state(state: &crate::AppState) -> tauri::State<'_, crate::AppState> {
        unsafe {
            std::mem::transmute::<&crate::AppState, tauri::State<'_, crate::AppState>>(state)
        }
    }

    fn set_scope(
        conn: &Connection,
        project_id: &str,
        enabled: i64,
        versions: &[&str],
        include_assets: i64,
        include_board: i64,
    ) {
        conn.execute(
            "INSERT OR REPLACE INTO sync_projects
             (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            params![
                project_id,
                enabled,
                serde_json::to_string(&versions.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>()).unwrap(),
                include_assets,
                include_board
            ],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn poisoned_inflight_mutex_paths_still_run_and_revoke() {
        let app = Router::new()
            .route(
                "/v1/sync/push",
                post(|| async { (StatusCode::OK, Json(json!({"cursor": "cur-p", "accepted": 0}))) }),
            )
            .route(
                "/v1/sync/pull",
                get(|| async { (StatusCode::OK, Json(json!({"objects": []}))) }),
            )
            .route(
                "/v1/sync/objects/{id}",
                delete(|AxumPath(id): AxumPath<String>| async move {
                    (
                        StatusCode::OK,
                        Json(json!({"receiptId": format!("rcpt-{id}"), "objectId": id, "deleted": id})),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let ep = format!("http://{addr}");
        let dir = std::env::temp_dir().join(format!("mc-sync-poison-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = crate::AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = dir.clone();
        let proj = {
            let conn = lock_db(&state).unwrap();
            let proj = crate::projects::repo::create(&conn, "PoisonProj", None, None).unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENABLED, "true").unwrap();
            repo::settings::set(&conn, KEY_SYNC_ENDPOINT, &ep).unwrap();
            repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, "dev-p").unwrap();
            set_scope(&conn, &proj.id, 1, &["v1"], 0, 0);
            proj
        };
        state
            .creds
            .set(
                CRED_SYNC_KEY,
                &base64::engine::general_purpose::STANDARD.encode([4u8; 32]),
            )
            .unwrap();
        let state = Arc::new(state);
        let poison = state.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poison.inflight.lock().unwrap();
            panic!("poison inflight");
        })
        .join();

        let pushed = sync_run_once_inner(&state).await.unwrap();
        assert_eq!(pushed.cursor, "cur-p");
        assert_eq!(pushed.synced_objects, 0);

        let tomb = sync_confirm_remote_delete_inner(
            &state,
            proj.id.clone(),
            "obj-p".into(),
            true,
            None,
        )
        .await
        .unwrap();
        assert_eq!(tomb.receipt_id.as_deref(), Some("rcpt-obj-p"));

        let cfg = sync_disable_and_revoke(command_state(&state)).unwrap();
        assert!(!cfg.enabled);
        assert!(state.inflight.lock().is_err());

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn pulled_asset_write_failure_errors_cleanly() {
        use base64::Engine as _;
        use sha2::Digest as _;
        use std::os::unix::fs::PermissionsExt;
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-sync-writefail-{}", repo::new_id()));
        let assets_dir = dir.join("assets");
        std::fs::create_dir_all(&assets_dir).unwrap();
        std::fs::set_permissions(&assets_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let proj = crate::projects::repo::create(&conn, "WriteFail", None, None).unwrap();
        set_scope(&conn, &proj.id, 1, &["v1"], 1, 0);
        let key = [6u8; 32];
        let bytes = b"asset-write-failure-payload";
        let sha = format!("{:x}", sha2::Sha256::digest(bytes));
        let payload = json!({
            "projectId": proj.id,
            "kind": "asset",
            "sha256": sha,
            "originalName": "fail.bin",
            "mime": "application/octet-stream",
            "dataBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
        });
        let cipher = encrypt_sync_envelope(&key, &serde_json::to_vec(&payload).unwrap()).unwrap();
        let objects = vec![json!({
            "objectId": "obj-write-fail",
            "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
        })];
        let err = apply_pulled_sync_objects(&conn, &dir, &key, &objects).unwrap_err();
        assert!(err.message.contains("写入同步资产失败"), "{}", err.message);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets WHERE sha256 = ?1", [&sha], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
        let _ = std::fs::set_permissions(&assets_dir, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn spawn_truncated_http_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{\"objects\":",
                    )
                    .await;
                let _ = stream.shutdown().await;
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn truncated_http_bodies_surface_read_errors_for_pull_and_delete() {
        let (ep, handle) = spawn_truncated_http_server().await;
        let err = sync_pull_remote_objects_http_with_auth_bytes(&ep, "cur", None)
            .await
            .unwrap_err();
        assert!(err.message.contains("读取同步拉取响应失败"), "{}", err.message);
        handle.abort();

        let (ep, handle) = spawn_truncated_http_server().await;
        let err = request_remote_delete_receipt_detailed(&ep, "obj", None, None)
            .await
            .unwrap_err();
        assert!(err.message.contains("读取远端删除回执失败"), "{}", err.message);
        handle.abort();
    }
}
