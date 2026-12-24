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
use std::sync::{Mutex, OnceLock};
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
static CACHE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static PRECOMPILE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

const PRECOMPILE_TIMEOUT_SECS: u64 = 60;

pub fn set_resource_dir(dir: PathBuf) {
    let _ = RESOURCE_DIR.set(dir);
}

pub fn set_cache_dir(dir: PathBuf) {
    if let Ok(mut slot) = CACHE_DIR.lock() {
        *slot = Some(dir);
    }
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

    let cache_dir = CACHE_DIR.lock().ok().and_then(|slot| slot.clone())?;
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
    if std::fs::create_dir_all(&cache_dir).is_err() {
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

#[cfg(test)]
mod inline_tests {
    use super::*;
    use crate::contract::ComputeRunStatus;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("tmp")
                .join(format!(
                    "musecanvas-compute-{label}-{}",
                    uuid::Uuid::now_v7()
                ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[allow(unused_variables)]
    fn write_script(dir: &Path, std_windows: &str, std_unix: &str) -> PathBuf {
        #[cfg(windows)]
        {
            let path = dir.join("worker.cmd");
            fs::write(&path, std_windows).unwrap();
            path
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("worker.sh");
            fs::write(&path, std_unix).unwrap();
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).unwrap();
            path
        }
    }

    fn response_worker(dir: &Path, response_json: &str) -> PathBuf {
        fs::write(dir.join("response.json"), response_json).unwrap();
        write_script(
            dir,
            "@echo off\r\ntype \"%~dp0response.json\"\r\n",
            "#!/bin/sh\ncat \"$(dirname \"$0\")/response.json\"\n",
        )
    }

    fn dual_stream_worker(dir: &Path, stdout_text: &str, stderr_text: &str) -> PathBuf {
        fs::write(dir.join("stdout.txt"), stdout_text).unwrap();
        fs::write(dir.join("stderr.txt"), stderr_text).unwrap();
        write_script(
            dir,
            "@echo off\r\ntype \"%~dp0stdout.txt\"\r\ntype \"%~dp0stderr.txt\" 1>&2\r\n",
            "#!/bin/sh\ncat \"$(dirname \"$0\")/stdout.txt\"\ncat \"$(dirname \"$0\")/stderr.txt\" >&2\n",
        )
    }

    fn hanging_worker(dir: &Path) -> PathBuf {
        write_script(
            dir,
            "@echo off\r\n:loop\r\ngoto loop\r\n",
            "#!/bin/sh\n/bin/sleep 30\n",
        )
    }

    fn paths_for(dir: &Path, worker_bin: PathBuf, with_cwasm: bool) -> ComputeRuntimePaths {
        let wasm_path = dir.join("python.wasm");
        if !wasm_path.exists() {
            fs::write(&wasm_path, b"wasm-bytes").unwrap();
        }
        let lib_path = dir.join("lib");
        fs::create_dir_all(&lib_path).unwrap();
        if with_cwasm {
            fs::write(dir.join("python.cwasm"), b"cwasm-bytes").unwrap();
        }
        ComputeRuntimePaths {
            worker_bin,
            wasm_path,
            lib_path,
        }
    }

    fn req(code: &str, input: Option<&str>, timeout_ms: Option<u64>) -> ComputeExecRequest {
        ComputeExecRequest {
            code: code.to_owned(),
            input_data: input.map(str::to_owned),
            input_label: Some("input.json".to_owned()),
            timeout_ms,
        }
    }

    fn success_response(structured: Option<&str>, truncated: bool, status: &str) -> String {
        let structured_field = match structured {
            Some(raw) => format!(",\"structuredResultJson\":{}", serde_json::to_string(raw).unwrap()),
            None => String::new(),
        };
        format!(
            "{{\"status\":\"{status}\",\"stdout\":\"done\",\"stderr\":\"\",\"durationMs\":5,\"truncated\":{truncated},\"runtimeVersion\":\"fake-1\"{structured_field}}}"
        )
    }

    #[test]
    fn execute_python_validates_request_bounds_and_reports_spawn_failures() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let cancel = CancellationToken::new();
            let blank = execute_python(req("   ", None, None), cancel.clone()).await;
            assert_eq!(blank.status, ComputeRunStatus::RuntimeError);
            assert!(blank.stderr.contains("代码长度"));
            assert!(!blank.verified);
            assert!(blank.input_sha256.is_none());

            let too_long = execute_python(
                req(&"x".repeat(MAX_CODE_BYTES + 1), None, None),
                cancel.clone(),
            )
            .await;
            assert_eq!(too_long.status, ComputeRunStatus::RuntimeError);
            assert!(too_long.stderr.contains("代码长度"));

            let big_input = "y".repeat(MAX_INPUT_DATA_BYTES + 1);
            let too_big = execute_python(
                req("x = 1", Some(&big_input), None),
                cancel.clone(),
            )
            .await;
            assert_eq!(too_big.status, ComputeRunStatus::RuntimeError);
            assert!(too_big.stderr.contains("inputData"));
            assert!(too_big.input_sha256.is_some());

            // Side-by-side cwasm skips precompile, then missing worker fails to spawn.
            let dir = TempDir::new("spawn-fail");
            let paths = paths_for(
                dir.path(),
                dir.path().join("missing-worker.exe"),
                true,
            );
            let failed = execute_python_with_paths(
                req("x = 1", Some("{\"a\":1}"), Some(1_000)),
                paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(failed.status, ComputeRunStatus::RuntimeError);
            assert!(failed.stderr.contains("无法启动隔离计算进程"));
            assert_eq!(failed.input_label.as_deref(), Some("input.json"));
            let expected_sha = sha256_hex("{\"a\":1}");
            assert_eq!(failed.input_sha256.as_deref(), Some(expected_sha.as_str()));
            assert!(!failed.verified);

            // Missing worker and wasm with no side-by-side cwasm exercises metadata failure.
            let missing_dir = TempDir::new("missing-both");
            let missing_paths = ComputeRuntimePaths {
                worker_bin: missing_dir.path().join("nope.exe"),
                wasm_path: missing_dir.path().join("nope.wasm"),
                lib_path: missing_dir.path().join("lib"),
            };
            let missing = execute_python_with_paths(
                req("x = 1", None, None),
                missing_paths,
                cancel,
            )
            .await;
            assert_eq!(missing.status, ComputeRunStatus::RuntimeError);
            assert!(missing.stderr.contains("无法启动隔离计算进程"));
        });
    }

    #[test]
    fn fake_worker_responses_cover_structured_truncated_overflow_and_parse_errors() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let cancel = CancellationToken::new();

            // Valid structured result.
            let ok_dir = TempDir::new("ok");
            let ok_worker = response_worker(
                ok_dir.path(),
                &success_response(Some("{\"value\":42}"), false, "ok"),
            );
            let ok_paths = paths_for(ok_dir.path(), ok_worker, true);
            let ok = execute_python_with_paths(
                req("x = 1", Some("{}"), Some(2_000)),
                ok_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(ok.status, ComputeRunStatus::Ok, "stderr: {}", ok.stderr);
            assert!(ok.verified);
            assert!(!ok.truncated);
            assert_eq!(ok.stdout, "done");
            assert_eq!(ok.runtime_version, "fake-1");
            assert!(ok.duration_ms >= 5);
            assert_eq!(ok.structured_result, Some(serde_json::json!({"value": 42})));

            // Worker reports truncated even with Ok status -> OutputLimit.
            let trunc_dir = TempDir::new("trunc");
            let trunc_worker =
                response_worker(trunc_dir.path(), &success_response(None, true, "ok"));
            let trunc_paths = paths_for(trunc_dir.path(), trunc_worker, true);
            let trunc = execute_python_with_paths(
                req("x = 1", None, None),
                trunc_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(trunc.status, ComputeRunStatus::OutputLimit);
            assert!(trunc.truncated);
            assert!(!trunc.verified);

            // Non-Ok worker status with valid structured JSON remains RuntimeError.
            let err_status_dir = TempDir::new("err-status");
            let err_status_worker = response_worker(
                err_status_dir.path(),
                &success_response(Some("[1,2]"), false, "runtimeError"),
            );
            let err_status_paths = paths_for(err_status_dir.path(), err_status_worker, true);
            let err_status = execute_python_with_paths(
                req("x = 1", None, None),
                err_status_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(err_status.status, ComputeRunStatus::RuntimeError);
            assert_eq!(err_status.structured_result, Some(serde_json::json!([1, 2])));
            assert!(!err_status.verified);

            // Invalid structured JSON is rejected and appended to existing stderr.
            let bad_struct_dir = TempDir::new("bad-struct");
            let bad_struct_worker = response_worker(
                bad_struct_dir.path(),
                &success_response(Some("{\"a\":NaN}"), false, "ok"),
            );
            let bad_struct_paths = paths_for(bad_struct_dir.path(), bad_struct_worker, true);
            let bad_struct = execute_python_with_paths(
                req("x = 1", None, None),
                bad_struct_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(bad_struct.status, ComputeRunStatus::RuntimeError);
            assert!(bad_struct.stderr.contains("结构化结果校验失败"));
            assert!(bad_struct.structured_result.is_none());

            // Parse failure with empty stderr uses the serde error message.
            let invalid_empty_dir = TempDir::new("invalid-empty");
            let invalid_empty_worker =
                dual_stream_worker(invalid_empty_dir.path(), "not json", "");
            let invalid_empty_paths = paths_for(invalid_empty_dir.path(), invalid_empty_worker, true);
            let invalid_empty = execute_python_with_paths(
                req("x = 1", None, None),
                invalid_empty_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(invalid_empty.status, ComputeRunStatus::RuntimeError);
            assert!(invalid_empty.stderr.contains("worker 响应解析失败"));

            // Parse failure with worker stderr prefers stderr content.
            let invalid_err_dir = TempDir::new("invalid-err");
            let invalid_err_worker =
                dual_stream_worker(invalid_err_dir.path(), "not json", "engine exploded");
            let invalid_err_paths = paths_for(invalid_err_dir.path(), invalid_err_worker, true);
            let invalid_err = execute_python_with_paths(
                req("x = 1", None, None),
                invalid_err_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(invalid_err.status, ComputeRunStatus::RuntimeError);
            assert_eq!(invalid_err.stderr, "engine exploded");

            // Oversized stdout is bounded and classified as OutputLimit.
            let overflow_dir = TempDir::new("stdout-overflow");
            let overflow_worker = dual_stream_worker(
                overflow_dir.path(),
                &"A".repeat(MAX_WORKER_RESPONSE_BYTES + 4096),
                "",
            );
            let overflow_paths = paths_for(overflow_dir.path(), overflow_worker, true);
            let overflow = execute_python_with_paths(
                req("x = 1", None, None),
                overflow_paths,
                cancel.clone(),
            )
            .await;
            assert_eq!(overflow.status, ComputeRunStatus::OutputLimit);
            assert!(overflow.truncated);
            assert!(!overflow.verified);
            assert!(overflow.stdout.is_empty());
            assert!(overflow.stderr.contains("worker 响应超出大小上限"));

            // Oversized stderr marks an otherwise-ok response truncated -> OutputLimit.
            let stderr_dir = TempDir::new("stderr-overflow");
            fs::write(stderr_dir.path().join("stderr.txt"), "E".repeat(MAX_STDERR_BYTES + 4096))
                .unwrap();
            fs::write(
                stderr_dir.path().join("stdout.txt"),
                success_response(None, false, "ok"),
            )
            .unwrap();
            let stderr_worker = write_script(
                stderr_dir.path(),
                "@echo off\r\ntype \"%~dp0stdout.txt\"\r\ntype \"%~dp0stderr.txt\" 1>&2\r\n",
                "#!/bin/sh\ncat \"$(dirname \"$0\")/stdout.txt\"\ncat \"$(dirname \"$0\")/stderr.txt\" >&2\n",
            );
            let stderr_paths = paths_for(stderr_dir.path(), stderr_worker, true);
            let stderr_overflow = execute_python_with_paths(
                req("x = 1", None, None),
                stderr_paths,
                cancel,
            )
            .await;
            assert_eq!(stderr_overflow.status, ComputeRunStatus::OutputLimit);
            assert!(stderr_overflow.truncated);
            assert!(!stderr_overflow.verified);
            assert!(stderr_overflow.stderr.len() <= MAX_STDERR_BYTES);
        });
    }

    #[test]
    fn execute_python_with_paths_honors_cancel_and_timeout() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let hang_dir = TempDir::new("cancel");
            let hang_worker = hanging_worker(hang_dir.path());
            let hang_paths = paths_for(hang_dir.path(), hang_worker, true);
            let cancelled_token = CancellationToken::new();
            cancelled_token.cancel();
            let cancelled = execute_python_with_paths(
                req("while True: pass", None, Some(500)),
                hang_paths,
                cancelled_token,
            )
            .await;
            assert_eq!(cancelled.status, ComputeRunStatus::Cancelled);
            assert!(!cancelled.verified);
            assert!(cancelled.stderr.contains("计算已取消"));

            let timeout_dir = TempDir::new("timeout");
            let timeout_worker = hanging_worker(timeout_dir.path());
            let timeout_paths = paths_for(timeout_dir.path(), timeout_worker, true);
            let timed_out = execute_python_with_paths(
                req("while True: pass", None, Some(500)),
                timeout_paths,
                CancellationToken::new(),
            )
            .await;
            assert_eq!(timed_out.status, ComputeRunStatus::Timeout);
            assert!(!timed_out.verified);
            assert!(timed_out.stderr.contains("计算超时"));
        });
    }

    #[test]
    fn set_runtime_dirs_and_precompile_cwasm_paths() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            set_resource_dir(manifest.clone());
            let cache_dir = TempDir::new("cache");
            set_cache_dir(cache_dir.path().to_path_buf());

            // Precompile path: no side-by-side .cwasm, fake worker implements --precompile.
            let pre_dir = TempDir::new("precompile");
            fs::write(
                pre_dir.path().join("response.json"),
                success_response(None, false, "ok"),
            )
            .unwrap();
            let pre_worker = write_script(
                pre_dir.path(),
                "@echo off\r\nif \"%~1\"==\"--precompile\" (\r\n  echo x> \"%~3\"\r\n  exit /b 0\r\n)\r\ntype \"%~dp0response.json\"\r\n",
                "#!/bin/sh\nif [ \"$1\" = \"--precompile\" ]; then\n  echo x > \"$3\"\n  exit 0\nfi\ncat \"$(dirname \"$0\")/response.json\"\n",
            );
            let wasm_path = pre_dir.path().join("python.wasm");
            fs::write(&wasm_path, b"wasm-precompile").unwrap();
            let lib_path = pre_dir.path().join("lib");
            fs::create_dir_all(&lib_path).unwrap();
            let pre_paths = ComputeRuntimePaths {
                worker_bin: pre_worker,
                wasm_path: wasm_path.clone(),
                lib_path: lib_path.clone(),
            };
            let first = execute_python_with_paths(
                req("x = 1", None, Some(2_000)),
                pre_paths.clone(),
                CancellationToken::new(),
            )
            .await;
            assert_eq!(first.status, ComputeRunStatus::Ok, "stderr: {}", first.stderr);
            assert!(first.verified);
            let cached: Vec<_> = fs::read_dir(cache_dir.path())
                .unwrap()
                .filter_map(|e| e.ok())
                .collect();
            assert!(!cached.is_empty(), "precompiled cwasm must be cached");

            // Second call hits the cache file early without invoking --precompile.
            let second = execute_python_with_paths(
                req("x = 2", None, None),
                pre_paths,
                CancellationToken::new(),
            )
            .await;
            assert_eq!(second.status, ComputeRunStatus::Ok, "stderr: {}", second.stderr);

            // Existing worker but missing wasm -> resolve returns None and worker still runs.
            let missing_wasm_dir = TempDir::new("missing-wasm");
            let missing_wasm_worker = response_worker(
                missing_wasm_dir.path(),
                &success_response(None, false, "ok"),
            );
            let missing_wasm_paths = ComputeRuntimePaths {
                worker_bin: missing_wasm_worker,
                wasm_path: missing_wasm_dir.path().join("absent.wasm"),
                lib_path: missing_wasm_dir.path().join("lib"),
            };
            let missing_wasm = execute_python_with_paths(
                req("x = 1", None, None),
                missing_wasm_paths,
                CancellationToken::new(),
            )
            .await;
            assert_eq!(
                missing_wasm.status,
                ComputeRunStatus::Ok,
                "stderr: {}",
                missing_wasm.stderr
            );

            // Failing precompile status is tolerated; worker then returns empty stdout.
            let fail_dir = TempDir::new("fail-precompile");
            fs::write(fail_dir.path().join("python.wasm"), b"wasm-fail").unwrap();
            let fail_worker = write_script(
                fail_dir.path(),
                "@echo off\r\nexit /b 1\r\n",
                "#!/bin/sh\nexit 1\n",
            );
            let fail_paths = ComputeRuntimePaths {
                worker_bin: fail_worker,
                wasm_path: fail_dir.path().join("python.wasm"),
                lib_path: fail_dir.path().join("lib"),
            };
            let failed = execute_python_with_paths(
                req("x = 1", None, None),
                fail_paths,
                CancellationToken::new(),
            )
            .await;
            assert_eq!(failed.status, ComputeRunStatus::RuntimeError);
            assert!(failed.stderr.contains("worker 响应解析失败"));
        });
    }

    #[test]
    fn platform_status_and_wasm_root_candidates_cover_optional_inputs() {
        let status = platform_compute_status();
        assert_eq!(status.platform, std::env::consts::OS);
        let manifest = Path::new("/manifest");
        let none = wasm_root_candidates(None, None, manifest);
        assert_eq!(none, vec![manifest.join(DEV_WASM_REL_DIR)]);
        let with_exe = wasm_root_candidates(None, Some(Path::new("/exe-dir")), manifest);
        assert!(with_exe.contains(&PathBuf::from("/exe-dir").join(DEV_WASM_REL_DIR)));
        let root_exe = wasm_root_candidates(None, Some(Path::new("/")), manifest);
        assert!(root_exe.contains(&manifest.join(DEV_WASM_REL_DIR)));
    }

    #[test]
    fn read_bounded_marks_truncation_on_partial_and_zero_budget_reads() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (data, truncated) = read_bounded(&b"abcdef"[..], 4).await.unwrap();
            assert_eq!(data, b"abcd");
            assert!(truncated);

            let (data, truncated) = read_bounded(&b"abcdef"[..], 0).await.unwrap();
            assert!(data.is_empty());
            assert!(truncated);

            let (data, truncated) = read_bounded(&b"abc"[..], 3).await.unwrap();
            assert_eq!(data, b"abc");
            assert!(!truncated);
        });
    }

    #[test]
    fn invalid_structured_result_appends_to_nonempty_stderr() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = TempDir::new("bad-struct-stderr");
            let response = serde_json::json!({
                "status": "ok",
                "stdout": "done",
                "stderr": "worker warning",
                "structuredResultJson": "{\"a\":NaN}",
                "durationMs": 5,
                "truncated": false,
                "runtimeVersion": "fake-1"
            })
            .to_string();
            let worker = response_worker(dir.path(), &response);
            let paths = paths_for(dir.path(), worker, true);
            let result = execute_python_with_paths(
                req("x = 1", None, Some(2_000)),
                paths,
                CancellationToken::new(),
            )
            .await;
            assert_eq!(result.status, ComputeRunStatus::RuntimeError);
            assert!(result.stderr.starts_with("worker warning\n"));
            assert!(result.stderr.contains("结构化结果校验失败"));
        });
    }

    #[test]
    fn resolve_cwasm_cache_hits_concurrent_path_and_create_dir_failure() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let cache_dir = TempDir::new("resolve-cache");
            set_cache_dir(cache_dir.path().to_path_buf());

            let dir = TempDir::new("resolve-concurrent");
            let worker = write_script(
                dir.path(),
                "@echo off\r\necho x> \"%~3\"\r\n",
                "#!/bin/sh\nsleep 0.3\necho x > \"$3\"\n",
            );
            fs::write(dir.path().join("python.wasm"), b"wasm-concurrent").unwrap();
            let lib_path = dir.path().join("lib");
            fs::create_dir_all(&lib_path).unwrap();
            let paths = ComputeRuntimePaths {
                worker_bin: worker,
                wasm_path: dir.path().join("python.wasm"),
                lib_path,
            };
            let (first, second) = tokio::join!(
                resolve_or_precompile_cwasm(&paths),
                resolve_or_precompile_cwasm(&paths)
            );
            let first = first.expect("first precompile must succeed");
            let second = second.expect("second path must reuse cache");
            assert_eq!(first, second);
            assert!(first.is_file());

            // A cache directory path that is a file makes create_dir_all fail.
            let invalid_cache = TempDir::new("resolve-invalid-cache");
            let cache_file = invalid_cache.path().join("not-a-dir");
            fs::write(&cache_file, b"file").unwrap();
            set_cache_dir(cache_file);
            let dir2 = TempDir::new("resolve-badcache");
            let worker2 = write_script(
                dir2.path(),
                "@echo off\r\n",
                "#!/bin/sh\nexit 0\n",
            );
            fs::write(dir2.path().join("python.wasm"), b"wasm-badcache").unwrap();
            let lib2 = dir2.path().join("lib");
            fs::create_dir_all(&lib2).unwrap();
            let paths2 = ComputeRuntimePaths {
                worker_bin: worker2,
                wasm_path: dir2.path().join("python.wasm"),
                lib_path: lib2,
            };
            assert!(resolve_or_precompile_cwasm(&paths2).await.is_none());

            // Spawn failure of the precompile command is treated as a failed precompile.
            let dir3 = TempDir::new("resolve-spawnfail");
            fs::write(dir3.path().join("python.wasm"), b"wasm-spawnfail").unwrap();
            let lib3 = dir3.path().join("lib");
            fs::create_dir_all(&lib3).unwrap();
            set_cache_dir(cache_dir.path().to_path_buf());
            let paths3 = ComputeRuntimePaths {
                worker_bin: dir3.path().to_path_buf(),
                wasm_path: dir3.path().join("python.wasm"),
                lib_path: lib3,
            };
            assert!(resolve_or_precompile_cwasm(&paths3).await.is_none());
        });
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_object_rejects_invalid_pid() {
        let job = win_job::KillOnCloseJob::new().unwrap();
        assert!(!job.assign_pid(0));
        job.terminate();
    }
}
