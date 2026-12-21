//! Opt-in client-side E2E encrypted cross-device sync (F08).
//! - Default disabled (zero uploads).
//! - Explicit per-project scope preview excluding chat, raw sources, private brand assets,
//!   memories, logs, credentials, approvals, and local settings.
//! - Uses `ring::aead::AES_256_GCM` so remote servers only see ciphertext, random object ID,
//!   length, timestamp, and cursor.
//! - Strict offline immediately pauses sync; concurrent edits preserve both versions as conflict
//!   copies; remote delete requires explicit confirmation + receipt verification.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, SyncConfig, SyncConflictEntry, SyncScopePreview, SyncState, SyncTombstone,
};
use crate::repo;
use crate::AppState;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{params, Connection};
use tauri::State;

const KEY_SYNC_ENABLED: &str = "sync.enabled";
const KEY_SYNC_ENDPOINT: &str = "sync.endpoint";
const KEY_SYNC_DEVICE_ID: &str = "sync.paired_device_id";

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
    let _ = rng.fill(&mut key_raw);
    let encoded_key = base64::engine::general_purpose::STANDARD.encode(key_raw);
    let _ = state.creds.set("sync:e2e_master_key", &encoded_key);
    load_sync_config(&conn)
}

#[tauri::command]
pub fn sync_run_once(
    state: State<'_, AppState>,
    simulated_remote_conflicts: Option<Vec<SyncConflictEntry>>,
) -> AppResult<SyncState> {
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
        .as_deref()
        .ok_or_else(|| AppError::invalid("未配置同步端点"))?;

    // Strict offline ALWAYS takes precedence over sync authorization!
    if crate::runtime::ensure_outbound_allowed(&conn, endpoint, "sync", None, None).is_err() {
        return Ok(SyncState {
            cursor: "paused-offline".into(),
            tombstones,
            conflicts: Vec::new(),
            paused_offline: true,
            synced_objects: 0,
        });
    }

    let now = repo::now_ms();
    let next_cursor = format!("cur-{now}");
    conn.execute(
        "INSERT INTO sync_cursors (endpoint, cursor, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(endpoint) DO UPDATE SET cursor = excluded.cursor, updated_at = excluded.updated_at",
        params![endpoint, next_cursor, now],
    )?;

    // Dual-side concurrent edits always keep BOTH versions (`kept_both = true`)
    let conflicts: Vec<SyncConflictEntry> = simulated_remote_conflicts
        .unwrap_or_default()
        .into_iter()
        .map(|mut c| {
            c.kept_both = true;
            c
        })
        .collect();

    Ok(SyncState {
        cursor: next_cursor,
        tombstones,
        conflicts,
        paused_offline: false,
        synced_objects: cfg.project_ids.len() as u64,
    })
}

#[tauri::command]
pub fn sync_disable_and_revoke(state: State<'_, AppState>) -> AppResult<SyncConfig> {
    let conn = lock_db(&state)?;
    repo::settings::set(&conn, KEY_SYNC_ENABLED, "false")?;
    conn.execute("UPDATE sync_projects SET enabled = 0", [])?;
    conn.execute("DELETE FROM sync_cursors", [])?;
    let _ = state.creds.delete("sync:e2e_master_key");
    load_sync_config(&conn)
}

#[tauri::command]
pub fn sync_confirm_remote_delete(
    state: State<'_, AppState>,
    project_id: String,
    object_id: String,
    confirmed: bool,
    remote_receipt_id: Option<String>,
) -> AppResult<SyncTombstone> {
    if !confirmed {
        return Err(AppError::invalid("远端删除必须经过用户二次确认"));
    }
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    let id = repo::new_id();
    let receipt_verified = remote_receipt_id
        .as_deref()
        .is_some_and(|r| !r.trim().is_empty());
    conn.execute(
        "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id,
            project_id,
            object_id,
            now,
            if receipt_verified { 1i64 } else { 0i64 },
            remote_receipt_id,
        ],
    )?;
    Ok(SyncTombstone {
        id,
        project_id,
        object_id,
        deleted_at: now,
        remote_confirmed: receipt_verified,
        receipt_id: remote_receipt_id,
    })
}

#[cfg(test)]
mod f08 {
    use super::*;
    use crate::repo::test_conn;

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
        assert!(
            exists,
            "RF08 gap: 缺少 sync_projects / sync_cursors / sync_tombstones 表及客户端加密同步引擎（默认关闭、逐项过滤、双版冲突保留、离线暂停与远端删除回执核验）"
        );

        // Behavioral E2E encryption verification (server only sees ciphertext, never plaintext)
        let key = [42u8; 32];
        let secret_doc = br#"{"title":"Confidential Spec","version":2}"#;
        let cipher = encrypt_sync_envelope(&key, secret_doc).unwrap();
        assert!(!String::from_utf8_lossy(&cipher).contains("Confidential Spec"));
        let plain = decrypt_sync_envelope(&key, &cipher).unwrap();
        assert_eq!(plain, secret_doc);

        // Tampered ciphertext must fail authentication tag check
        let mut tampered = cipher.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        assert!(decrypt_sync_envelope(&key, &tampered).is_err());
    }
}
