//! Isolated local Python compute supervisor.
//!
//! Never runs host `python.exe` / `/usr/bin/python3` or a system shell.
//! Every execution spawns a fresh, one-shot `musecanvas_pyworker` process with:
//! - cleared environment (`.env_clear()`),
//! - Windows Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (or Unix process group),
//! - bounded stdin / stdout / stderr pipes,
//! - host-side timeout kill backstop + cooperative `CancellationToken`,
//! - Wasmtime linear memory cap, fuel budget, epoch interruption, and zero WASI
//!   env/net/writable-fs capabilities inside the worker.

pub mod protocol;

#[cfg(test)]
mod tests;

use crate::contract::{ComputePlatformStatus, ComputeResultDetail, ComputeRunStatus};
use protocol::{
    parse_finite_json, truncate_utf8_lossy, WorkerRequest, WorkerResponse, DEFAULT_TIMEOUT_MS,
    MAX_CODE_BYTES, MAX_INPUT_DATA_BYTES, MAX_MEMORY_BYTES, MAX_STDERR_BYTES, MAX_STDOUT_BYTES,
    MAX_TIMEOUT_MS, MAX_WORKER_RESPONSE_BYTES, MIN_TIMEOUT_MS, RUNTIME_NAME, RUNTIME_VERSION,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Host-side extra grace period beyond the worker's internal WASM epoch timer
/// before the supervisor force-kills the worker process.
const HOST_KILL_GRACE_MS: u64 = 2_000;

/// Relative path under `src-tauri/` where the CPython WASM bundle lives in dev.
const DEV_WASM_REL_DIR: &str = "resources/python-wasm/cpython-3.15.3";

/// Tauri bundled resource directory injected during app setup so packaged builds
/// on Windows, macOS (`Contents/Resources`), and Linux (`.deb` / `.AppImage`)
/// always resolve the bundled CPython WASM runtime reliably.
static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
static PRECOMPILE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

const PRECOMPILE_TIMEOUT_SECS: u64 = 60;

pub fn set_resource_dir(dir: PathBuf) {
    let _ = RESOURCE_DIR.set(dir);
}

pub fn set_cache_dir(dir: PathBuf) {
    let _ = CACHE_DIR.set(dir);
}

#[derive(Debug, Clone)]
pub struct ComputeExecRequest {
    pub code: String,
    pub input_data: Option<String>,
    pub input_label: Option<String>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ComputeRuntimePaths {
    pub worker_bin: PathBuf,
    pub wasm_path: PathBuf,
    pub lib_path: PathBuf,
}

fn worker_bin_name() -> &'static str {
    if cfg!(windows) {
        "musecanvas_pyworker.exe"
    } else {
        "musecanvas_pyworker"
    }
}

pub(crate) fn wasm_root_candidates(
    resource_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    manifest_dir: &Path,
) -> Vec<PathBuf> {
    let mut wasm_roots = Vec::new();
    if let Some(res_dir) = resource_dir {
        wasm_roots.push(res_dir.join(DEV_WASM_REL_DIR));
        wasm_roots.push(res_dir.join("python-wasm").join("cpython-3.15.3"));
    }
    if let Some(dir) = exe_dir {
        wasm_roots.push(dir.join(DEV_WASM_REL_DIR));
        if let Some(parent) = dir.parent() {
            // macOS .app bundle: Contents/MacOS/<exe> -> Contents/Resources/...
            wasm_roots.push(parent.join("Resources").join(DEV_WASM_REL_DIR));
            wasm_roots.push(
                parent
                    .join("Resources")
                    .join("python-wasm")
                    .join("cpython-3.15.3"),
            );
            wasm_roots.push(parent.join(DEV_WASM_REL_DIR));
            // Linux .deb / .AppImage fallback: <prefix>/bin/<exe> -> <prefix>/lib/MuseCanvas/...
            wasm_roots.push(parent.join("lib").join("MuseCanvas").join(DEV_WASM_REL_DIR));
        }
    }
    wasm_roots.push(manifest_dir.join(DEV_WASM_REL_DIR));
    wasm_roots
}

/// Locate the worker binary and CPython WASM runtime bundle.
pub fn locate_runtime_paths() -> Option<ComputeRuntimePaths> {
    let bin_name = worker_bin_name();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    let mut worker_candidates = Vec::new();
    if let Some(ref dir) = exe_dir {
        worker_candidates.push(dir.join(bin_name));
        // Unit tests run inside `target/debug/deps/`.
        if let Some(parent) = dir.parent() {
            worker_candidates.push(parent.join(bin_name));
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    worker_candidates.push(manifest_dir.join("target").join("debug").join(bin_name));
    worker_candidates.push(manifest_dir.join("target").join("release").join(bin_name));

    let worker_bin = worker_candidates.into_iter().find(|p| p.is_file())?;

    let wasm_roots = wasm_root_candidates(
        RESOURCE_DIR.get().map(PathBuf::as_path),
        exe_dir.as_deref(),
        &manifest_dir,
    );

    for root in wasm_roots {
        let wasm_path = root.join("python.wasm");
        let lib_path = root.join("lib");
        if wasm_path.is_file() && lib_path.is_dir() {
            return Some(ComputeRuntimePaths {
                worker_bin,
                wasm_path,
                lib_path,
            });
        }
    }

    None
}

/// Report platform availability for isolated Python computation.
///
/// Desktop platforms (Windows, macOS, Linux) are enabled ONLY when both the
/// `musecanvas_pyworker` binary and the CPython WASM runtime bundle are present.
pub fn platform_compute_status() -> ComputePlatformStatus {
    let platform = std::env::consts::OS.to_owned();

    if !cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )) {
        return ComputePlatformStatus {
            available: false,
            platform,
            runtime_name: None,
            runtime_version: None,
            reason: Some("当前平台暂未完成计算沙箱隔离验证".to_owned()),
        };
    }

    match locate_runtime_paths() {
        Some(_) => ComputePlatformStatus {
            available: true,
            platform,
            runtime_name: Some(RUNTIME_NAME.to_owned()),
            runtime_version: Some(RUNTIME_VERSION.to_owned()),
            reason: None,
        },
        None => ComputePlatformStatus {
            available: false,
            platform,
            runtime_name: Some(RUNTIME_NAME.to_owned()),
            runtime_version: Some(RUNTIME_VERSION.to_owned()),
            reason: Some("未找到 musecanvas_pyworker 或 CPython WASM 运行时文件".to_owned()),
        },
    }
}

pub fn sha256_hex(data: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn read_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), std::io::Error> {
    let mut buf = Vec::with_capacity(max_bytes.min(8192));
    let mut chunk = [0u8; 4096];
    let mut truncated = false;

    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining > 0 {
            let take = n.min(remaining);
            buf.extend_from_slice(&chunk[..take]);
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }

    Ok((buf, truncated))
}

#[cfg(windows)]
mod win_job {
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    /// RAII wrapper around a Windows Job Object configured with
    /// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub struct KillOnCloseJob {
        handle: HANDLE,
    }

    unsafe impl Send for KillOnCloseJob {}
    unsafe impl Sync for KillOnCloseJob {}

    impl KillOnCloseJob {
        pub fn new() -> Option<Self> {
            unsafe {
                let handle = CreateJobObjectW(ptr::null(), ptr::null());
                if handle.is_null() {
                    return None;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 {
                    CloseHandle(handle);
                    return None;
                }
                Some(Self { handle })
            }
        }

        pub fn assign_pid(&self, pid: u32) -> bool {
            unsafe {
                let proc_handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if proc_handle.is_null() {
                    return false;
                }
                let ok = AssignProcessToJobObject(self.handle, proc_handle);
                CloseHandle(proc_handle);
                ok != 0
            }
        }

        pub fn terminate(&self) {
            unsafe {
                let _ = TerminateJobObject(self.handle, 1);
            }
        }
    }

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

fn error_result(
    code: String,
    input_label: Option<String>,
    input_sha256: Option<String>,
    status: ComputeRunStatus,
    stderr: String,
    duration_ms: u64,
) -> ComputeResultDetail {
    ComputeResultDetail {
        code,
        input_label,
        input_sha256,
        status,
        stdout: String::new(),
        stderr,
        structured_result: None,
        duration_ms,
        runtime_version: RUNTIME_VERSION.to_owned(),
        truncated: false,
        verified: false,
    }
}

/// Execute untrusted Python code inside an isolated one-shot WASM worker process.
pub async fn execute_python(
    req: ComputeExecRequest,
    cancel: CancellationToken,
) -> ComputeResultDetail {
    let start = Instant::now();
    let input_sha256 = req.input_data.as_deref().map(sha256_hex);

    if req.code.trim().is_empty() || req.code.len() > MAX_CODE_BYTES {
        return error_result(
            req.code,
            req.input_label,
            input_sha256,
            ComputeRunStatus::RuntimeError,
            format!("代码长度必须在 1 到 {MAX_CODE_BYTES} 字节之间"),
            start.elapsed().as_millis() as u64,
        );
    }

    if let Some(ref data) = req.input_data {
        if data.len() > MAX_INPUT_DATA_BYTES {
            return error_result(
                req.code,
                req.input_label,
                input_sha256,
                ComputeRunStatus::RuntimeError,
                format!("inputData 超过 {MAX_INPUT_DATA_BYTES} 字节上限"),
                start.elapsed().as_millis() as u64,
            );
        }
    }

    let paths = match locate_runtime_paths() {
        Some(paths) => paths,
        None => {
            return error_result(
                req.code,
                req.input_label,
                input_sha256,
                ComputeRunStatus::RuntimeError,
                "未找到 musecanvas_pyworker 或 CPython WASM 运行时文件".to_owned(),
                start.elapsed().as_millis() as u64,
            );
        }
    };

    execute_python_with_paths(req, paths, cancel).await
}

/// Resolve an existing `.cwasm` AOT artifact or precompile one once into the
/// writable per-user cache directory for this exact host CPU & binary version.
async fn resolve_or_precompile_cwasm(paths: &ComputeRuntimePaths) -> Option<PathBuf> {
    let side_by_side = paths.wasm_path.with_extension("cwasm");
    if side_by_side.is_file() {
        return Some(side_by_side);
    }

    let cache_dir = CACHE_DIR.get()?;
    let worker_len = std::fs::metadata(&paths.worker_bin).ok()?.len();
    let wasm_len = std::fs::metadata(&paths.wasm_path).ok()?.len();
    let cache_name = format!(
        "cpython-3.15.3-{}-{}-v{}-{}-{}.cwasm",
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION"),
        worker_len,
        wasm_len,
    );
    let cache_path = cache_dir.join(cache_name);
    if cache_path.is_file() {
        return Some(cache_path);
    }

    let lock = PRECOMPILE_LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    let _guard = lock.lock().await;
    if cache_path.is_file() {
        return Some(cache_path);
    }
    if std::fs::create_dir_all(cache_dir).is_err() {
        return None;
    }

    let tmp_path = cache_dir.join(format!(
        "precompile-{}.cwasm.tmp",
        uuid::Uuid::now_v7()
    ));
    let mut cmd = Command::new(&paths.worker_bin);
    cmd.env_clear()
        .arg("--precompile")
        .arg(&paths.wasm_path)
        .arg(&tmp_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let ok = match tokio::time::timeout(
        Duration::from_secs(PRECOMPILE_TIMEOUT_SECS),
        cmd.status(),
    )
    .await
    {
        Ok(Ok(status)) => status.success(),
        _ => false,
    };

    if ok && std::fs::metadata(&tmp_path).map(|m| m.len() > 0).unwrap_or(false) {
        if std::fs::rename(&tmp_path, &cache_path).is_ok() {
            return Some(cache_path);
        }
        // On Windows rename can fail if target appeared concurrently; accept existing file.
        let _ = std::fs::remove_file(&tmp_path);
        if cache_path.is_file() {
            return Some(cache_path);
        }
        return None;
    }

    let _ = std::fs::remove_file(&tmp_path);
    None
}

/// Execute Python using explicitly resolved runtime paths (also used by unit tests).
pub async fn execute_python_with_paths(
    req: ComputeExecRequest,
    paths: ComputeRuntimePaths,
    cancel: CancellationToken,
) -> ComputeResultDetail {
    let cwasm_path = resolve_or_precompile_cwasm(&paths).await;
    let start = Instant::now();
    let input_sha256 = req.input_data.as_deref().map(sha256_hex);
    let timeout_ms = req
        .timeout_ms
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);

    let worker_req = WorkerRequest {
        code: req.code.clone(),
        input_data: req.input_data.clone(),
        timeout_ms,
        memory_limit_bytes: MAX_MEMORY_BYTES,
        max_stdout_bytes: MAX_STDOUT_BYTES,
        max_stderr_bytes: MAX_STDERR_BYTES,
        wasm_path: paths.wasm_path.to_string_lossy().into_owned(),
        lib_path: paths.lib_path.to_string_lossy().into_owned(),
        cwasm_path: cwasm_path.map(|p| p.to_string_lossy().into_owned()),
    };

    let payload = match serde_json::to_vec(&worker_req) {
        Ok(bytes) => bytes,
        Err(err) => {
            return error_result(
                req.code,
                req.input_label,
                input_sha256,
                ComputeRunStatus::RuntimeError,
                format!("无法序列化计算请求: {err}"),
                start.elapsed().as_millis() as u64,
            );
        }
    };

    let mut cmd = Command::new(&paths.worker_bin);
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    cmd.process_group(0);

    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return error_result(
                req.code,
                req.input_label,
                input_sha256,
                ComputeRunStatus::RuntimeError,
                format!("无法启动隔离计算进程: {err}"),
                start.elapsed().as_millis() as u64,
            );
        }
    };

    #[cfg(windows)]
    let job = win_job::KillOnCloseJob::new().map(|j| {
        if let Some(pid) = child.id() {
            let _ = j.assign_pid(pid);
        }
        j
    });

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&payload).await;
        let _ = stdin.shutdown().await;
    }

    let stdout_reader = child.stdout.take();
    let stderr_reader = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        match stdout_reader {
            Some(r) => read_bounded(r, MAX_WORKER_RESPONSE_BYTES).await,
            None => Ok((Vec::new(), false)),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr_reader {
            Some(r) => read_bounded(r, MAX_STDERR_BYTES).await,
            None => Ok((Vec::new(), false)),
        }
    });

    let hard_timeout = Duration::from_millis(timeout_ms.saturating_add(HOST_KILL_GRACE_MS));

    let wait_outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ComputeRunStatus::Cancelled),
        _ = tokio::time::sleep(hard_timeout) => Err(ComputeRunStatus::Timeout),
        res = child.wait() => Ok(res),
    };

    let (stdout_bytes, stdout_overflow) = match wait_outcome {
        Err(status) => {
            #[cfg(windows)]
            if let Some(ref j) = job {
                j.terminate();
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            let reason = match status {
                ComputeRunStatus::Cancelled => "计算已取消",
                _ => "计算超时，隔离进程已强制终止",
            };
            return error_result(
                req.code,
                req.input_label,
                input_sha256,
                status,
                reason.to_owned(),
                start.elapsed().as_millis() as u64,
            );
        }
        Ok(_) => match stdout_task.await {
            Ok(Ok(pair)) => pair,
            _ => (Vec::new(), false),
        },
    };

    let (stderr_bytes, stderr_overflow) = match stderr_task.await {
        Ok(Ok(pair)) => pair,
        _ => (Vec::new(), false),
    };

    let total_duration = start.elapsed().as_millis() as u64;

    if stdout_overflow {
        return ComputeResultDetail {
            code: req.code,
            input_label: req.input_label,
            input_sha256,
            status: ComputeRunStatus::OutputLimit,
            stdout: String::new(),
            stderr: "worker 响应超出大小上限".to_owned(),
            structured_result: None,
            duration_ms: total_duration,
            runtime_version: RUNTIME_VERSION.to_owned(),
            truncated: true,
            verified: false,
        };
    }

    let worker_resp: WorkerResponse = match serde_json::from_slice(&stdout_bytes) {
        Ok(resp) => resp,
        Err(err) => {
            let (stderr_text, _) = truncate_utf8_lossy(&stderr_bytes, MAX_STDERR_BYTES);
            return error_result(
                req.code,
                req.input_label,
                input_sha256,
                ComputeRunStatus::RuntimeError,
                if stderr_text.is_empty() {
                    format!("worker 响应解析失败: {err}")
                } else {
                    stderr_text
                },
                total_duration,
            );
        }
    };

    let mut status = worker_resp.status;
    let mut stderr = worker_resp.stderr;
    let truncated = worker_resp.truncated || stderr_overflow;
    let mut structured_result = None;

    if let Some(raw_json) = worker_resp.structured_result_json {
        match parse_finite_json(&raw_json) {
            Ok(value) => structured_result = Some(value),
            Err(err) => {
                status = ComputeRunStatus::RuntimeError;
                if !stderr.is_empty() {
                    stderr.push('\n');
                }
                stderr.push_str(&format!("结构化结果校验失败: {err}"));
            }
        }
    }

    if status == ComputeRunStatus::Ok && truncated {
        status = ComputeRunStatus::OutputLimit;
    }

    let verified = status == ComputeRunStatus::Ok && !truncated;

    ComputeResultDetail {
        code: req.code,
        input_label: req.input_label,
        input_sha256,
        status,
        stdout: worker_resp.stdout,
        stderr,
        structured_result,
        duration_ms: worker_resp.duration_ms.max(total_duration),
        runtime_version: worker_resp.runtime_version,
        truncated,
        verified,
    }
}
