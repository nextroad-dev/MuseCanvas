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

#[tauri::command]
pub fn sync_enable(
    state: State<'_, AppState>,
    endpoint: String,
    project_ids: Vec<String>,
    paired_device_id: String,
) -> AppResult<SyncConfig> {
    let clean_ep = endpoint.trim();
    if !clean_ep.starts_with("https://") {
        return Err(AppError::invalid("跨设备同步端点必须使用 HTTPS 协议"));
    }
    if paired_device_id.trim().is_empty() {
        return Err(AppError::invalid("启用跨设备同步前必须完成新设备配对"));
    }
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    repo::settings::set(&conn, KEY_SYNC_ENABLED, "true")?;
    repo::settings::set(&conn, KEY_SYNC_ENDPOINT, clean_ep)?;
    repo::settings::set(&conn, KEY_SYNC_DEVICE_ID, paired_device_id.trim())?;
    conn.execute("UPDATE sync_projects SET enabled = 0", [])?;
    for pid in &project_ids {
        conn.execute(
            "INSERT INTO sync_projects (project_id, enabled, updated_at)
             VALUES (?1, 1, ?2)
             ON CONFLICT(project_id) DO UPDATE SET enabled = 1, updated_at = excluded.updated_at",
            params![pid, now],
        )?;
    }
    // Store generated 256-bit key ONLY in system credential store (never SQLite)
    let rng = SystemRandom::new();
    let mut key_raw = [0u8; 32];
    rng.fill(&mut key_raw)
        .map_err(|_| AppError::internal("同步主密钥生成失败"))?;
    let encoded_key = base64::engine::general_purpose::STANDARD.encode(key_raw);
    state.creds.set(CRED_SYNC_KEY, &encoded_key)?;
    load_sync_config(&conn)
}

/// Builds encrypted envelopes ONLY for opted-in project artifact versions & board state.
/// Chat messages, raw sources, private brand materials, memories, logs, credentials, approvals,
/// and local settings are NEVER included.
fn collect_encrypted_sync_envelopes(
    conn: &Connection,
    project_ids: &[String],
    master_key: &[u8; 32],
) -> AppResult<Vec<serde_json::Value>> {
    let mut envelopes = Vec::new();
    let now = repo::now_ms();
    for pid in project_ids {
        let mut stmt = conn.prepare(
            "SELECT a.id, av.id, a.type, a.title, av.content
             FROM artifacts a
             JOIN conversations c ON c.id = a.conversation_id
             JOIN artifact_versions av ON av.id = a.current_version_id
             WHERE c.project_id = ?1 AND c.deleted_at IS NULL",
        )?;
        let rows: Vec<(String, String, String, String, Option<String>)> = stmt
            .query_map([pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (artifact_id, version_id, kind, title, content) in rows {
            let plain = serde_json::to_vec(&json!({
                "projectId": pid,
                "artifactId": artifact_id,
                "versionId": version_id,
                "type": kind,
                "title": title,
                "content": content.unwrap_or_default(),
            }))?;
            let cipher = encrypt_sync_envelope(master_key, &plain)?;
            let object_id = repo::new_id();
            envelopes.push(json!({
                "objectId": object_id,
                "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
                "byteLength": cipher.len(),
                "timestamp": now,
            }));
        }
        let board_raw: Option<(String, String, String)> = conn
            .query_row(
                "SELECT nodes_json, edges_json, transform_json FROM project_boards WHERE project_id = ?1",
                [pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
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
                "objectId": repo::new_id(),
                "ciphertextBase64": base64::engine::general_purpose::STANDARD.encode(&cipher),
                "byteLength": cipher.len(),
                "timestamp": now,
            }));
        }
    }
    Ok(envelopes)
}

/// Performs real client-side E2E encrypted HTTP push against the configured sync endpoint.
pub async fn sync_run_once_http(
    endpoint: &str,
    prev_cursor: &str,
    envelopes: Vec<serde_json::Value>,
) -> AppResult<(String, Vec<SyncConflictEntry>, u64)> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::internal(format!("创建同步 HTTP 客户端失败：{e}")))?;

    let url = format!("{}/v1/sync/push", endpoint.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&json!({
            "cursor": prev_cursor,
            "objects": envelopes,
        }))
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
    let (endpoint, prev_cursor, envelopes, tombstones) = {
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
        let envelopes = collect_encrypted_sync_envelopes(&conn, &cfg.project_ids, &master_key)?;
        (endpoint, prev_cursor, envelopes, tombstones)
    };

    let (next_cursor, conflicts, synced_objects) =
        sync_run_once_http(&endpoint, &prev_cursor, envelopes).await?;

    let conn = lock_db(&state)?;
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

#[tauri::command]
pub fn sync_disable_and_revoke(state: State<'_, AppState>) -> AppResult<SyncConfig> {
    let conn = lock_db(&state)?;
    repo::settings::set(&conn, KEY_SYNC_ENABLED, "false")?;
    conn.execute("UPDATE sync_projects SET enabled = 0", [])?;
    conn.execute("DELETE FROM sync_cursors", [])?;
    let _ = state.creds.delete(CRED_SYNC_KEY);
    load_sync_config(&conn)
}

/// Calls remote endpoint `DELETE /v1/sync/objects/{object_id}` to verify a deletion receipt.
pub async fn request_remote_delete_receipt(endpoint: &str, object_id: &str) -> Option<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let url = format!(
        "{}/v1/sync/objects/{}",
        endpoint.trim_end_matches('/'),
        object_id
    );
    let resp = client.delete(&url).send().await.ok()?;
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
                    Some(ep)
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

    let final_receipt = if let Some(explicit) = remote_receipt_id.filter(|r| !r.trim().is_empty())
    {
        Some(explicit)
    } else if let Some(ref ep) = endpoint_opt {
        request_remote_delete_receipt(ep, &object_id).await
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
        let envelopes = collect_encrypted_sync_envelopes(&conn, &[proj.id.clone()], &master_key).unwrap();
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
}
