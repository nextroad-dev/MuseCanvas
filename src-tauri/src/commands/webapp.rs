//! Native-only directory import capabilities and scoped immutable website access.
//!
//! IPC never accepts an import source path. The native picker freezes a bounded
//! byte snapshot, and confirmation consumes a short-lived, window/conversation
//! bound capability. No code, package manager, shell, or dev server is executed.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactDocument, ArtifactExportMode, ArtifactExportResult,
    ArtifactType, WebAppFileContent, WebAppImportPreview, WebAppPreviewRegistration,
};
use crate::{repo, webapp, AppState};
use rand::{rngs::OsRng, TryRngCore};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const IMPORT_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_PENDING_IMPORTS: usize = 4;
const MAX_PENDING_BYTES: u64 = 200 * 1024 * 1024;
const TEXT_PREVIEW_BYTES: usize = 256 * 1024;

struct ImportWindowScope {
    alive: AtomicBool,
    closed: tokio::sync::Notify,
}

impl ImportWindowScope {
    fn new() -> Self {
        Self { alive: AtomicBool::new(true), closed: tokio::sync::Notify::new() }
    }

    fn is_live(&self) -> bool { self.alive.load(Ordering::Acquire) }

    fn revoke(&self) {
        self.alive.store(false, Ordering::Release);
        self.closed.notify_waiters();
    }
}

struct PendingImport {
    conversation_id: String,
    window_label: String,
    // Identity belongs to this native window instance, not its reusable label.
    window_liveness: Arc<ImportWindowScope>,
    prepared: webapp::PreparedImport,
    created_at: Instant,
}

#[derive(Default)]
struct ImportRegistry {
    pending: BTreeMap<String, PendingImport>,
    window_scopes: BTreeMap<String, Arc<ImportWindowScope>>,
}

impl ImportRegistry {
    fn window_scope(&mut self, window_label: &str) -> (Arc<ImportWindowScope>, bool) {
        if let Some(scope) = self.window_scopes.get(window_label)
            .filter(|scope| scope.is_live())
        {
            return (scope.clone(), false);
        }
        let scope = Arc::new(ImportWindowScope::new());
        self.window_scopes.insert(window_label.to_owned(), scope.clone());
        (scope, true)
    }

    fn close_window(&mut self, window_label: &str, scope: &Arc<ImportWindowScope>) {
        scope.revoke();
        self.pending.retain(|_, item| !Arc::ptr_eq(&item.window_liveness, scope));
        if self.window_scopes.get(window_label)
            .is_some_and(|current| Arc::ptr_eq(current, scope))
        {
            self.window_scopes.remove(window_label);
        }
    }

    fn prune(&mut self, now: Instant) {
        self.pending.retain(|_, item| {
            item.window_liveness.is_live()
                && now.saturating_duration_since(item.created_at) < IMPORT_TTL
        });
        self.window_scopes.retain(|_, scope| scope.is_live());
    }

    fn insert(
        &mut self,
        conversation_id: &str,
        window_label: &str,
        window_liveness: &Arc<ImportWindowScope>,
        prepared: webapp::PreparedImport,
        now: Instant,
    ) -> AppResult<WebAppImportPreview> {
        self.prune(now);
        if !window_liveness.is_live()
            || !self.window_scopes.get(window_label)
                .is_some_and(|current| Arc::ptr_eq(current, window_liveness))
        {
            return Err(AppError::invalid("导入窗口已关闭或替换，请重新选择目录"));
        }
        let total_bytes = prepared.manifest.files.iter().map(|f| f.size_bytes).sum::<u64>();
        let pending_bytes = self.pending.values().map(|item| {
            item.prepared.manifest.files.iter().map(|f| f.size_bytes).sum::<u64>()
        }).sum::<u64>();
        if self.pending.len() >= MAX_PENDING_IMPORTS
            || pending_bytes.saturating_add(total_bytes) > MAX_PENDING_BYTES
        {
            return Err(AppError::invalid("待确认的网页导入已达上限，请先确认或取消其他导入"));
        }
        let import_id = loop {
            let mut bytes = [0u8; 32];
            OsRng.try_fill_bytes(&mut bytes)
                .map_err(|_| AppError::internal("无法生成目录导入许可"))?;
            let value: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            if !self.pending.contains_key(&value) { break value; }
        };
        let preview = WebAppImportPreview {
            import_id: import_id.clone(),
            entry_point: prepared.manifest.entry_point.clone(),
            files: prepared.manifest.files.clone(),
            total_bytes,
            warnings: prepared.warnings.clone(),
            expires_at: repo::now_ms().saturating_add(IMPORT_TTL.as_millis() as i64),
        };
        self.pending.insert(import_id, PendingImport {
            conversation_id: conversation_id.to_owned(),
            window_label: window_label.to_owned(),
            window_liveness: window_liveness.clone(),
            prepared,
            created_at: now,
        });
        Ok(preview)
    }

    fn take(
        &mut self,
        import_id: &str,
        conversation_id: &str,
        window_label: &str,
        now: Instant,
    ) -> AppResult<webapp::PreparedImport> {
        self.prune(now);
        let pending = self.pending.get(import_id)
            .ok_or_else(|| AppError::invalid("导入许可已取消、过期或已使用，请重新选择目录"))?;
        if pending.conversation_id != conversation_id || pending.window_label != window_label {
            return Err(AppError::invalid("目录导入许可不属于当前窗口与会话"));
        }
        Ok(self.pending.remove(import_id).expect("checked import exists").prepared)
    }

    fn cancel(&mut self, import_id: &str, window_label: &str) {
        self.prune(Instant::now());
        if self.pending.get(import_id).is_some_and(|p| p.window_label == window_label) {
            self.pending.remove(import_id);
        }
    }
}

async fn wait_for_picker<T>(
    scope: &ImportWindowScope,
    receiver: tokio::sync::oneshot::Receiver<T>,
) -> AppResult<T> {
    let closed = scope.closed.notified();
    tokio::pin!(closed);
    // Subscribe before checking liveness so destruction cannot be missed in
    // between. OS picker callbacks are not required to run after parent teardown.
    closed.as_mut().enable();
    if !scope.is_live() {
        return Err(AppError::invalid("导入窗口已关闭，请重新选择目录"));
    }
    tokio::select! {
        biased;
        _ = closed => Err(AppError::invalid("导入窗口已关闭，请重新选择目录")),
        result = receiver => result.map_err(|_| AppError::internal("系统目录选择器不可用")),
    }
}

fn imports() -> &'static Mutex<ImportRegistry> {
    static IMPORTS: OnceLock<Mutex<ImportRegistry>> = OnceLock::new();
    IMPORTS.get_or_init(|| Mutex::new(ImportRegistry::default()))
}

fn scan_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(2))
}

fn import_window_scope(window: &WebviewWindow) -> AppResult<Arc<ImportWindowScope>> {
    let (scope, watch) = imports().lock()
        .map_err(|_| AppError::internal("导入许可注册表不可用"))?
        .window_scope(window.label());
    if watch {
        let liveness = scope.clone();
        let label = window.label().to_owned();
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                // Mark first, before waiting for the registry lock: any racing
                // scan completion or capability consumption then fails closed.
                liveness.revoke();
                if let Ok(mut registry) = imports().lock() {
                    registry.close_window(&label, &liveness);
                }
            }
        });
    }
    // Cover a window that was already destroyed before its listener attached.
    if window.inner_size().is_err() {
        scope.revoke();
        if let Ok(mut registry) = imports().lock() {
            registry.close_window(window.label(), &scope);
        }
        return Err(AppError::invalid("导入窗口已关闭，请重新选择目录"));
    }
    Ok(scope)
}

fn ensure_live_conversation(conn: &rusqlite::Connection, id: &str) -> AppResult<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ?1 AND deleted_at IS NULL)",
        [id], |r| r.get(0),
    )?;
    if !exists { return Err(AppError::not_found("会话不存在或已在回收站中")); }
    Ok(())
}

fn read_scoped_manifest(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    version_id: &str,
) -> AppResult<webapp::WebAppManifest> {
    ensure_live_conversation(conn, conversation_id)?;
    let doc = repo::artifact::read_scoped(conn, data_dir, conversation_id, artifact_id, Some(version_id))?;
    if doc.r#type != ArtifactType::WebApp {
        return Err(AppError::invalid("此作品不是网页产物"));
    }
    webapp::parse_manifest(&doc.content)
}

/// The picker is the sole source of host paths for website imports.
#[tauri::command]
pub async fn artifact_webapp_pick_import(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Option<WebAppImportPreview>> {
    ensure_live_conversation(&*lock_db(&state)?, &conversation_id)?;
    let slot = scan_slots().try_acquire()
        .map_err(|_| AppError::invalid("正在处理其他目录导入，请稍后重试"))?;
    let window_liveness = import_window_scope(&window)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().set_parent(&window).set_title("导入网页产物目录（包含 index.html）")
        .pick_folder(move |picked| { let _ = tx.send(picked); });
    let Some(picked) = wait_for_picker(&window_liveness, rx).await? else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|_| AppError::invalid("无法读取所选目录"))?;
    // Filesystem traversal and hashing must not hold the application DB lock or
    // run on the UI thread. Confirmation never reads the mutable source again.
    let scan_liveness = window_liveness.clone();
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        // A dropped IPC future must not free capacity while its blocking scan
        // is still reading. Cancellation is checked between bounded reads.
        let _slot = slot;
        webapp::import::scan_directory_cancellable(&path, || !scan_liveness.is_live())
    })
        .await.map_err(|_| AppError::internal("目录预检任务中断"))??;
    ensure_live_conversation(&*lock_db(&state)?, &conversation_id)?;
    let preview = imports().lock().map_err(|_| AppError::internal("导入许可注册表不可用"))?
        .insert(&conversation_id, window.label(), &window_liveness, prepared, Instant::now())?;
    Ok(Some(preview))
}

fn commit_import(
    db: &Mutex<rusqlite::Connection>,
    data_dir: &Path,
    prepared: &webapp::PreparedImport,
    conversation_id: &str,
    title: &str,
    artifact_id: Option<&str>,
    base_version_id: Option<&str>,
) -> AppResult<ArtifactDocument> {
    if title.trim().is_empty() || title.trim().chars().count() > 256 {
        return Err(AppError::invalid("作品标题应为 1–256 个字符"));
    }
    if artifact_id.is_some() != base_version_id.is_some() {
        return Err(AppError::invalid("重新导入必须同时指定作品和基版本"));
    }
    {
        let conn = db.lock().map_err(|_| AppError::internal("数据库锁不可用"))?;
        ensure_live_conversation(&conn, conversation_id)?;
        if let (Some(id), Some(base)) = (artifact_id, base_version_id) {
            let doc = repo::artifact::read_scoped(&conn, data_dir, conversation_id, id, None)?;
            if doc.r#type != ArtifactType::WebApp || doc.version_id != base {
                return Err(AppError::invalid("网页产物基版本已变化，请重新载入后导入"));
            }
        }
    }
    webapp::persist_prepared(data_dir, prepared)?;
    let content = serde_json::to_string(&prepared.manifest)?;
    let conn = db.lock().map_err(|_| AppError::internal("数据库锁不可用"))?;
    ensure_live_conversation(&conn, conversation_id)?;
    let doc = match (artifact_id, base_version_id) {
        (Some(id), Some(base)) => {
            // Re-check scope while holding the same lock as the version write.
            repo::artifact::read_scoped(&conn, data_dir, conversation_id, id, None)?;
            repo::artifact::reimport_webapp(&conn, data_dir, id, base, title, &content)?
        }
        _ => repo::artifact::create_imported_webapp(&conn, data_dir, conversation_id, title, &content)?,
    };
    let _ = crate::local_search::index::upsert_artifact(&conn, data_dir, &doc.id);
    Ok(doc)
}

#[tauri::command]
pub async fn artifact_webapp_commit_import(
    window: WebviewWindow,
    state: State<'_, AppState>,
    conversation_id: String,
    import_id: String,
    title: String,
    artifact_id: Option<String>,
    base_version_id: Option<String>,
) -> AppResult<ArtifactDocument> {
    let operation = crate::backup::maintenance::begin_operation(&state.db)?;
    let prepared = imports().lock().map_err(|_| AppError::internal("导入许可注册表不可用"))?
        .take(&import_id, &conversation_id, window.label(), Instant::now())?;
    let db = state.db.clone();
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = operation;
        commit_import(&db, &data_dir, &prepared, &conversation_id, &title,
            artifact_id.as_deref(), base_version_id.as_deref())
    }).await.map_err(|_| AppError::internal("目录导入提交任务中断"))?
}

#[tauri::command]
pub fn artifact_webapp_cancel_import(window: WebviewWindow, import_id: String) {
    if let Ok(mut registry) = imports().lock() { registry.cancel(&import_id, window.label()); }
}

#[tauri::command]
pub async fn artifact_webapp_read_file(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: String,
    path: String,
) -> AppResult<WebAppFileContent> {
    let operation = crate::backup::maintenance::begin_operation(&state.db)?;
    let manifest = read_scoped_manifest(&*lock_db(&state)?, &state.data_dir,
        &conversation_id, &artifact_id, &version_id)?;
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = operation;
        read_manifest_file(&data_dir, &manifest, &path)
    })
        .await.map_err(|_| AppError::internal("文件读取任务中断"))?
}

fn read_manifest_file(data_dir: &Path, manifest: &webapp::WebAppManifest, path: &str) -> AppResult<WebAppFileContent> {
    let file = manifest.files.iter().find(|f| f.path == path)
        .ok_or_else(|| AppError::not_found("文件不在此版本的冻结清单中"))?;
    let bytes = webapp::read_blob(data_dir, file)?;
    let (text, truncated) = if file.text {
        let text = std::str::from_utf8(&bytes).map_err(|_| AppError::invalid("文件不是有效 UTF-8 文本"))?;
        let mut end = text.len().min(TEXT_PREVIEW_BYTES);
        while !text.is_char_boundary(end) { end -= 1; }
        (Some(text[..end].to_owned()), end < text.len())
    } else { (None, false) };
    Ok(WebAppFileContent { path: file.path.clone(), mime_type: file.mime_type.clone(),
        size_bytes: file.size_bytes, text, truncated })
}

#[tauri::command]
pub async fn artifact_webapp_preview_register(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: String,
) -> AppResult<WebAppPreviewRegistration> {
    let operation = crate::backup::maintenance::begin_operation(&state.db)?;
    // Fail closed before reading potentially large blobs; protocol-layer tests
    // are not a substitute for the still-required native WebView gate.
    let permit = webapp::preview::prepare_registration()?;
    let manifest = read_scoped_manifest(&*lock_db(&state)?, &state.data_dir,
        &conversation_id, &artifact_id, &version_id)?;
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = operation;
        let files = webapp::load_preview_files(&data_dir, &manifest)?;
        webapp::preview::register_prepared(permit, files, &manifest.entry_point)
    }).await.map_err(|_| AppError::internal("预览加载任务中断"))?
}

#[tauri::command]
pub fn artifact_webapp_preview_release(id: String) { webapp::preview::release(&id); }

#[tauri::command]
pub async fn artifact_webapp_export(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: String,
    path: String,
    allow_overwrite: bool,
) -> AppResult<ArtifactExportResult> {
    let operation = crate::backup::maintenance::begin_operation(&state.db)?;
    let manifest = read_scoped_manifest(&*lock_db(&state)?, &state.data_dir,
        &conversation_id, &artifact_id, &version_id)?;
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = operation;
        export_manifest(&data_dir, &manifest, &path, allow_overwrite)
    })
        .await.map_err(|_| AppError::internal("导出任务中断"))?
}

fn export_manifest(
    data_dir: &Path,
    manifest: &webapp::WebAppManifest,
    path: &str,
    allow_overwrite: bool,
) -> AppResult<ArtifactExportResult> {
    use crate::backup::archive::{ArchiveLimits, ArchiveSource, write_zip_archive_with_overwrite};
    let validated = crate::export::path_guard::validate_export_path(path, allow_overwrite)?;
    let canonical_data = std::fs::canonicalize(data_dir)
        .map_err(|_| AppError::invalid("作品数据目录不存在"))?;
    if validated.target_path.starts_with(&canonical_data) {
        return Err(AppError::invalid("不能将导出文件写入应用数据目录"));
    }
    if !validated.file_name.to_ascii_lowercase().ends_with(".zip") {
        return Err(AppError::invalid("网页产物需要导出为 .zip 文件"));
    }
    let files = webapp::load_preview_files(data_dir, manifest)?;
    let entries = files.into_iter().map(|(path, (_, bytes))| (path, ArchiveSource::Bytes(bytes))).collect();
    write_zip_archive_with_overwrite(&validated.target_path, &entries, ArchiveLimits::default(), allow_overwrite)?;
    let (sha256, bytes_written) = crate::backup::manifest::sha256_file(&validated.target_path)?;
    Ok(ArtifactExportResult {
        path: validated.target_path.to_string_lossy().into_owned(), bytes_written, sha256,
        mode: ArtifactExportMode::Zip, sidecar_path: None,
        warnings: vec!["此包保留网页脚本，未经安全静态净化；请仅在信任内容的环境中运行。".into(),
            "需使用静态站点服务器打开；file://、后端接口和浏览器存储兼容性不在保证范围内。".into()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct Fixture { root: PathBuf, source: PathBuf, data: PathBuf }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("mc-webapp-command-{}", repo::new_id()));
            let source = root.join("source");
            let data = root.join("data");
            fs::create_dir_all(source.join("assets")).unwrap();
            fs::create_dir_all(&data).unwrap();
            fs::write(source.join("index.html"), "<!doctype html><script type=\"module\" src=\"./assets/app.js\"></script>").unwrap();
            fs::write(source.join("assets/app.js"), "document.body.dataset.loaded = 'yes';").unwrap();
            fs::write(source.join("assets/logo.png"), [0u8, 128, 255, 42]).unwrap();
            Self { root, source, data }
        }
        fn prepared(&self) -> webapp::PreparedImport { webapp::scan_directory(&self.source).unwrap() }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.root); }
    }

    #[test]
    fn webapp_import_capabilities_are_scoped_expiring_and_single_use() {
        let fixture = Fixture::new();
        let mut registry = ImportRegistry::default();
        let now = Instant::now();
        let scope = registry.window_scope("window").0;
        let preview = registry.insert("conversation", "window", &scope, fixture.prepared(), now).unwrap();
        assert_eq!(preview.import_id.len(), 64);
        assert!(preview.files.iter().any(|f| f.path == "assets/app.js"));
        let serialized = serde_json::to_string(&preview).unwrap();
        assert!(!serialized.contains(fixture.source.to_str().unwrap()));
        assert!(registry.take(&preview.import_id, "other", "window", now).is_err());
        assert!(registry.take(&preview.import_id, "conversation", "other", now).is_err());
        registry.cancel(&preview.import_id, "other");
        assert!(registry.take(&preview.import_id, "conversation", "window", now).is_ok());
        assert!(registry.take(&preview.import_id, "conversation", "window", now).is_err());
        let expired = registry.insert("conversation", "window", &scope, fixture.prepared(), now).unwrap();
        assert!(registry.take(&expired.import_id, "conversation", "window", now + IMPORT_TTL).is_err());
        let cancelled = registry.insert("conversation", "window", &scope, fixture.prepared(), now).unwrap();
        registry.cancel(&cancelled.import_id, "window");
        assert!(registry.take(&cancelled.import_id, "conversation", "window", now).is_err());
    }

    #[test]
    fn webapp_pending_imports_have_a_hard_count_limit() {
        let fixture = Fixture::new();
        let mut registry = ImportRegistry::default();
        let scope = registry.window_scope("w").0;
        for _ in 0..MAX_PENDING_IMPORTS {
            registry.insert("c", "w", &scope, fixture.prepared(), Instant::now()).unwrap();
        }
        assert!(registry.insert("c", "w", &scope, fixture.prepared(), Instant::now()).is_err());
        assert_eq!(registry.pending.len(), MAX_PENDING_IMPORTS);
    }

    #[test]
    fn webapp_destroyed_windows_revoke_imports_and_reject_late_scans_after_label_reuse() {
        let fixture = Fixture::new();
        let now = Instant::now();
        let mut registry = ImportRegistry::default();
        let old_scope = registry.window_scope("window").0;
        let preview = registry.insert("c", "window", &old_scope, fixture.prepared(), now).unwrap();
        // Destruction marks liveness before its cleanup callback can obtain the
        // registry lock. Taking a capability during that interval must fail too.
        old_scope.revoke();
        assert!(registry.take(&preview.import_id, "c", "window", now).is_err());
        let new_scope = registry.window_scope("window").0;
        assert!(!Arc::ptr_eq(&old_scope, &new_scope));
        let current = registry.insert("c", "window", &new_scope, fixture.prepared(), now).unwrap();
        registry.close_window("window", &old_scope);
        assert!(registry.insert("c", "window", &old_scope, fixture.prepared(), now).is_err(),
            "a late native scan may not reuse a new window's identical label");
        assert!(registry.take(&current.import_id, "c", "window", now).is_ok());
        let pending = registry.insert("c", "window", &new_scope, fixture.prepared(), now).unwrap();
        registry.close_window("window", &new_scope);
        assert!(registry.take(&pending.import_id, "c", "window", now).is_err());
        assert!(registry.pending.is_empty());
    }

    #[tokio::test]
    async fn webapp_destroyed_window_unblocks_a_picker_even_without_an_os_callback() {
        let scope = ImportWindowScope::new();
        let (_sender, receiver) = tokio::sync::oneshot::channel::<Option<String>>();
        let (result, ()) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(wait_for_picker(&scope, receiver), async { scope.revoke(); })
        }).await.expect("window destruction must not leave the native picker slot occupied");
        assert!(result.unwrap_err().message.contains("窗口已关闭"));
        let (sender, receiver) = tokio::sync::oneshot::channel();
        sender.send(Some("late picker result")).unwrap();
        assert!(wait_for_picker(&scope, receiver).await.is_err());
    }

    #[test]
    fn webapp_commands_freeze_scope_version_and_export_real_site_bytes() {
        let fixture = Fixture::new();
        let db = Mutex::new(repo::test_conn());
        let conversation = repo::conversation::create(&db.lock().unwrap(), "Website").unwrap();
        let other = repo::conversation::create(&db.lock().unwrap(), "Other").unwrap();
        let prepared = fixture.prepared();
        // Confirmation uses the exact frozen preview even if the original changes.
        fs::write(fixture.source.join("assets/app.js"), "changed after preview").unwrap();
        let doc = commit_import(&db, &fixture.data, &prepared, &conversation.id, "Site", None, None).unwrap();
        fs::remove_dir_all(&fixture.source).unwrap();
        let manifest = read_scoped_manifest(&db.lock().unwrap(), &fixture.data,
            &conversation.id, &doc.id, &doc.version_id).unwrap();
        let js = read_manifest_file(&fixture.data, &manifest, "assets/app.js").unwrap();
        assert_eq!(js.text.as_deref(), Some("document.body.dataset.loaded = 'yes';"));
        let binary = read_manifest_file(&fixture.data, &manifest, "assets/logo.png").unwrap();
        assert!(binary.text.is_none());
        assert_eq!(binary.size_bytes, 4);
        assert!(read_manifest_file(&fixture.data, &manifest, "../index.html").is_err());
        assert!(read_scoped_manifest(&db.lock().unwrap(), &fixture.data,
            &other.id, &doc.id, &doc.version_id).is_err());
        let export = fixture.root.join("site.zip");
        let result = export_manifest(&fixture.data, &manifest, export.to_str().unwrap(), false).unwrap();
        assert_eq!(result.mode, ArtifactExportMode::Zip);
        assert!(!result.warnings.is_empty());
        let extracted = fixture.root.join("extracted");
        crate::backup::archive::extract_zip_archive(&export, &extracted,
            crate::backup::archive::ArchiveLimits::default()).unwrap();
        assert_eq!(fs::read_to_string(extracted.join("assets/app.js")).unwrap(), js.text.unwrap());
        assert!(fs::read_to_string(extracted.join("index.html")).unwrap().contains("<script"));
        assert_eq!(fs::read(extracted.join("assets/logo.png")).unwrap(), [0u8,128,255,42]);
        assert!(export_manifest(&fixture.data, &manifest, export.to_str().unwrap(), false).is_err());
        assert!(export_manifest(&fixture.data, &manifest,
            fixture.data.join("forbidden.zip").to_str().unwrap(), false).is_err());
        assert!(export_manifest(&fixture.data, &manifest,
            fixture.root.join("site.html").to_str().unwrap(), false).is_err());
    }

    #[test]
    fn webapp_generic_writes_cannot_introduce_or_mutate_file_manifests() {
        let fixture = Fixture::new();
        let db = Mutex::new(repo::test_conn());
        let conversation = repo::conversation::create(&db.lock().unwrap(), "Website").unwrap();
        let prepared = fixture.prepared();
        let doc = commit_import(&db, &fixture.data, &prepared, &conversation.id, "Site", None, None).unwrap();
        let conn = db.lock().unwrap();
        assert!(repo::artifact::create(&conn, &fixture.data, &conversation.id,
            ArtifactType::WebApp, "Forged", &doc.content, None, "user", None, None, None, None).is_err());
        let mut forged: serde_json::Value = serde_json::from_str(&doc.content).unwrap();
        forged["treeHash"] = serde_json::json!("0".repeat(64));
        assert!(repo::artifact::update(&conn, &fixture.data, &doc.id, &doc.version_id,
            &forged.to_string(), "user", None, None, None, None).is_err());
        assert!(repo::artifact::create_branch(&conn, &fixture.data, &conversation.id,
            &doc.id, &doc.version_id, None, &forged.to_string(), None, "user").is_err());
        let branch = repo::artifact::create_branch(&conn, &fixture.data, &conversation.id,
            &doc.id, &doc.version_id, Some("unchanged"), &doc.content, None, "user").unwrap();
        assert_eq!(branch.content, doc.content);
        let copy = crate::local_search::library::copy_artifact_to_conversation(&conn, &fixture.data,
            &doc.id, Some(&doc.version_id), &conversation.id).unwrap();
        let copied = repo::artifact::read(&conn, &fixture.data, &copy.artifact.id, None).unwrap();
        assert_eq!(copied.content, doc.content);
    }

    #[test]
    fn webapp_reimport_is_atomic_versioned_and_rejects_stale_base() {
        let fixture = Fixture::new();
        let db = Mutex::new(repo::test_conn());
        let conversation = repo::conversation::create(&db.lock().unwrap(), "Website").unwrap();
        let prepared = fixture.prepared();
        let first = commit_import(&db, &fixture.data, &prepared, &conversation.id, "Site", None, None).unwrap();
        fs::write(fixture.source.join("assets/app.js"), "second snapshot").unwrap();
        let second = commit_import(&db, &fixture.data, &fixture.prepared(), &conversation.id,
            "Site", Some(&first.id), Some(&first.version_id)).unwrap();
        assert_ne!(second.version_id, first.version_id);
        assert!(commit_import(&db, &fixture.data, &prepared, &conversation.id, "Site",
            Some(&first.id), Some(&first.version_id)).is_err());
        let conn = db.lock().unwrap();
        let restored = repo::artifact::revert_with_hook(&conn, &fixture.data, &conversation.id,
            &first.id, &second.version_id, &first.version_id, |_,_,_,_,_| Ok(())).unwrap();
        assert_eq!(restored.content, first.content);
        assert_ne!(restored.version_id, first.version_id);
        assert_eq!(repo::artifact::history(&conn, &first.id).unwrap().len(), 3);
    }

    #[test]
    fn webapp_text_preview_is_bounded_without_splitting_utf8() {
        let fixture = Fixture::new();
        fs::write(fixture.source.join("assets/large.txt"), "汉字".repeat(100_000)).unwrap();
        let prepared = fixture.prepared();
        webapp::persist_prepared(&fixture.data, &prepared).unwrap();
        let text = read_manifest_file(&fixture.data, &prepared.manifest, "assets/large.txt").unwrap();
        assert!(text.truncated);
        assert!(text.text.as_ref().unwrap().len() <= TEXT_PREVIEW_BYTES);
        assert!(text.text.unwrap().chars().all(|ch| ch == '汉' || ch == '字'));
    }
}
