//! Tauri commands for consistent backup export, isolated inspection, and confirmed restore.
//!
//! Each command delegates to a plain function over `&AppState` so tests can run without a Tauri
//! runtime. Restore refuses to run while chat requests are in flight, never touches the OS
//! credential store automatically, never auto-starts MCP, and never auto-connects web search.

use super::conversation::lock_db;
use crate::backup::{
    export_backup_with_overwrite, inspect_backup, restore_backup_confirmed, ArchiveLimits,
};
use crate::contract::{
    AppError, AppResult, BackupExportResult, BackupPreview, BackupRestoreResult,
    BackupSavePathSelection,
};
use crate::db;
use crate::export::path_guard::validate_file_name;
use crate::repo;
use crate::AppState;
use std::path::Path;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

pub const DB_FILE_NAME: &str = "musecanvas.db";

fn ensure_idle(state: &AppState) -> AppResult<()> {
    let inflight_chat = state
        .inflight
        .lock()
        .map_err(|_| AppError::internal("inflight lock poisoned"))?
        .len();
    if inflight_chat > 0 {
        return Err(AppError::invalid(
            "当前有正在进行的对话请求，请等待完成或取消后再恢复备份",
        ));
    }
    Ok(())
}

fn max_supported_schema(state: &AppState) -> AppResult<i64> {
    let conn = lock_db(state)?;
    db::schema_version(&conn).map_err(|e| AppError::internal(format!("failed to query schema version: {e}")))
}

const DEFAULT_BACKUP_FILE_NAME: &str = "MuseCanvas-backup.zip";

/// Sanitizes an optional default filename passed to the native Save dialog.
/// Falls back to `MuseCanvas-backup.zip` on empty or unsafe inputs.
pub fn sanitize_default_backup_file_name(raw: Option<&str>) -> String {
    let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_BACKUP_FILE_NAME.to_owned();
    };
    if candidate.contains('/')
        || candidate.contains('\\')
        || candidate.contains("..")
        || candidate.contains('\0')
    {
        return DEFAULT_BACKUP_FILE_NAME.to_owned();
    }
    let with_ext = if candidate.to_ascii_lowercase().ends_with(".zip") {
        candidate.to_owned()
    } else {
        format!("{candidate}.zip")
    };
    if validate_file_name(&with_ext).is_err() {
        return DEFAULT_BACKUP_FILE_NAME.to_owned();
    }
    with_ext
}

/// Opens the OS native Save dialog restricted to `.zip` backup archives.
/// Returns `Ok(None)` when cancelled by the user.
#[tauri::command]
pub async fn backup_pick_export_path(
    app: AppHandle,
    window: WebviewWindow,
    default_file_name: Option<String>,
) -> AppResult<Option<BackupSavePathSelection>> {
    let safe_name = sanitize_default_backup_file_name(default_file_name.as_deref());
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_parent(&window)
        .set_title("保存备份")
        .set_file_name(&safe_name)
        .add_filter("MuseCanvas 备份", &["zip"])
        .save_file(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = rx
        .await
        .map_err(|_| AppError::internal("系统文件选择器当前不可用"))?;
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::invalid(format!("无法读取所选路径：{e}")))?;
    let path_str = path_buf
        .to_str()
        .ok_or_else(|| AppError::invalid("所选路径包含无法识别的字符"))?
        .to_owned();
    // Windows IFileSaveDialog and macOS NSSavePanel only return an existing path
    // after the user explicitly confirms replacing it in the native dialog.
    let overwrite_confirmed = std::fs::symlink_metadata(&path_buf).is_ok();
    Ok(Some(BackupSavePathSelection {
        path: path_str,
        overwrite_confirmed,
    }))
}

/// Opens the OS native Open dialog restricted to `.zip` backup archives.
/// Returns `Ok(None)` when cancelled by the user.
#[tauri::command]
pub async fn backup_pick_restore_path(
    app: AppHandle,
    window: WebviewWindow,
) -> AppResult<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_parent(&window)
        .set_title("选择备份文件")
        .add_filter("MuseCanvas 备份", &["zip"])
        .pick_file(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = rx
        .await
        .map_err(|_| AppError::internal("系统文件选择器当前不可用"))?;
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::invalid(format!("无法读取所选路径：{e}")))?;
    let path_str = path_buf
        .to_str()
        .ok_or_else(|| AppError::invalid("所选路径包含无法识别的字符"))?
        .to_owned();
    Ok(Some(path_str))
}

#[tauri::command]
pub fn backup_export(
    state: State<'_, AppState>,
    destination_path: String,
    allow_overwrite: Option<bool>,
) -> AppResult<BackupExportResult> {
    export(&state, &destination_path, allow_overwrite.unwrap_or(false))
}

pub fn export(
    state: &AppState,
    destination_path: &str,
    allow_overwrite: bool,
) -> AppResult<BackupExportResult> {
    let _operation = crate::backup::maintenance::begin_operation(&state.db)?;
    let trimmed = destination_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("请选择备份保存路径"));
    }
    let conn = lock_db(state)?;
    export_backup_with_overwrite(
        &conn,
        &state.data_dir,
        Path::new(trimmed),
        repo::now_ms(),
        env!("CARGO_PKG_VERSION"),
        ArchiveLimits::default(),
        allow_overwrite,
    )
}

#[tauri::command]
pub fn backup_inspect_archive(
    state: State<'_, AppState>,
    archive_path: String,
) -> AppResult<BackupPreview> {
    inspect(&state, &archive_path)
}

pub fn inspect(state: &AppState, archive_path: &str) -> AppResult<BackupPreview> {
    let trimmed = archive_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("请选择要检查的备份文件"));
    }
    let max_schema = max_supported_schema(state)?;
    inspect_backup(Path::new(trimmed), max_schema, ArchiveLimits::default())
}

#[tauri::command]
pub fn backup_restore_confirm(
    state: State<'_, AppState>,
    archive_path: String,
    expected_archive_sha256: String,
) -> AppResult<BackupRestoreResult> {
    restore_confirm(&state, &archive_path, &expected_archive_sha256)
}

pub fn restore_confirm(
    state: &AppState,
    archive_path: &str,
    expected_archive_sha256: &str,
) -> AppResult<BackupRestoreResult> {
    let trimmed = archive_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("请选择要恢复的备份文件"));
    }
    let _maintenance = crate::backup::maintenance::begin_maintenance(&state.db)?;
    ensure_idle(state)?;
    let max_schema = max_supported_schema(state)?;
    let result = {
        let mut conn = lock_db(state)?;
        restore_backup_confirmed(
            &mut conn,
            &state.data_dir,
            DB_FILE_NAME,
            Path::new(trimmed),
            expected_archive_sha256.trim(),
            max_schema,
            repo::now_ms(),
            ArchiveLimits::default(),
        )?
    };
    // Clear in-memory caches across restores.
    // Never touch OS Credential Manager, never auto-start MCP, never auto-connect search.
    state.model_meta_cache.clear_all();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{InMemoryCredentialStore, ErrorKind};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn sanitize_default_backup_file_name_guards_input() {
        assert_eq!(
            sanitize_default_backup_file_name(Some("MuseCanvas-2026-12-19.zip")),
            "MuseCanvas-2026-12-19.zip"
        );
        assert_eq!(
            sanitize_default_backup_file_name(Some("MuseCanvas-2026-12-19")),
            "MuseCanvas-2026-12-19.zip"
        );
        assert_eq!(
            sanitize_default_backup_file_name(None),
            "MuseCanvas-backup.zip"
        );
        assert_eq!(
            sanitize_default_backup_file_name(Some("")),
            "MuseCanvas-backup.zip"
        );
        assert_eq!(
            sanitize_default_backup_file_name(Some("../evil.zip")),
            "MuseCanvas-backup.zip"
        );
        assert_eq!(
            sanitize_default_backup_file_name(Some("dir\\backup.zip")),
            "MuseCanvas-backup.zip"
        );
        assert_eq!(
            sanitize_default_backup_file_name(Some("CON.zip")),
            "MuseCanvas-backup.zip"
        );
    }

    #[test]
    fn backup_commands_validate_paths_and_busy_state() {
        let dir = std::env::temp_dir().join(format!("mc-commands-backup-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join(DB_FILE_NAME);
        let conn = db::open(&db_path).unwrap();
        let state = AppState::new_with_data_dir(
            conn,
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();

        assert!(max_supported_schema(&state).unwrap() > 0);
        ensure_idle(&state).unwrap();

        assert_eq!(export(&state, "   ", false).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(inspect(&state, "   ").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(
            restore_confirm(&state, "   ", "sha").unwrap_err().kind,
            ErrorKind::Invalid
        );

        // In-flight chat blocks restore before any DB mutation.
        {
            let mut inflight = state.inflight.lock().unwrap();
            inflight.insert("req-1".into(), CancellationToken::new());
        }
        assert_eq!(ensure_idle(&state).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(
            restore_confirm(&state, "whatever.zip", "sha").unwrap_err().kind,
            ErrorKind::Invalid
        );
        state.inflight.lock().unwrap().clear();
        let operation = crate::backup::maintenance::begin_operation(&state.db).unwrap();
        assert!(restore_confirm(&state, "whatever.zip", "sha").unwrap_err().message.contains("正在运行的任务"));
        drop(operation);

        // Export, inspect, and restore round-trip against the temp data dir.
        let archive = dir.join("roundtrip.zip");
        let archive_str = archive.to_string_lossy().into_owned();
        let exported = export(&state, &archive_str, true).unwrap();
        assert!(archive.exists());
        assert!(!exported.sha256.is_empty());
        let preview = inspect(&state, &archive_str).unwrap();
        assert_eq!(preview.archive_sha256, exported.sha256);
        restore_confirm(&state, &archive_str, &preview.archive_sha256).unwrap();

        assert!(inspect(&state, dir.join("missing.zip").to_string_lossy().as_ref()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[test]
    fn backup_command_wrappers_export_inspect_restore_and_error_paths() {
        let dir = std::env::temp_dir().join(format!("mc-commands-backup-wrap-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = db::open(&dir.join(DB_FILE_NAME)).unwrap();
        let state = AppState::new_with_data_dir(
            conn,
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();

        assert_eq!(
            backup_export(command_state(&state), "   ".into(), None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            backup_inspect_archive(command_state(&state), "  ".into())
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            backup_restore_confirm(command_state(&state), "  ".into(), "sha".into())
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        let archive = dir.join("wrapped.zip");
        let archive_str = archive.to_string_lossy().into_owned();
        let exported = backup_export(
            command_state(&state),
            archive_str.clone(),
            Some(false),
        )
        .unwrap();
        assert!(archive.exists());
        assert_eq!(exported.path, archive_str);

        let preview = backup_inspect_archive(command_state(&state), archive_str.clone()).unwrap();
        assert_eq!(preview.archive_sha256, exported.sha256);
        let restored = backup_restore_confirm(
            command_state(&state),
            archive_str,
            preview.archive_sha256.clone(),
        )
        .unwrap();
        assert_eq!(restored.schema_version, preview.manifest.schema_version);

        // A poisoned inflight lock surfaces as an internal error before touching the archive.
        let poisoned_dir =
            std::env::temp_dir().join(format!("mc-commands-backup-poison-{}", repo::new_id()));
        std::fs::create_dir_all(&poisoned_dir).unwrap();
        let conn = db::open(&poisoned_dir.join(DB_FILE_NAME)).unwrap();
        let poisoned = AppState::new_with_data_dir(
            conn,
            Arc::new(InMemoryCredentialStore::new()),
            poisoned_dir.clone(),
        )
        .unwrap();
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                let _guard = poisoned.inflight.lock().unwrap();
                panic!("poison inflight lock");
            });
            let _ = handle.join();
        });
        let err = restore_confirm(&poisoned, "whatever.zip", "sha").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("inflight lock poisoned"));

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&poisoned_dir);
    }
}
