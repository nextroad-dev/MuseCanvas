//! Dedicated one-shot WASM Python sandbox worker process.
//!
//! Security boundary:
//! - Runs CPython `wasm32-wasip1` inside Wasmtime with:
//!   - linear memory capped via `StoreLimitsBuilder` (`trap_on_grow_failure(true)`),
//!   - instruction fuel budget (`consume_fuel(true)`),
//!   - wall-clock epoch interruption (`epoch_interruption(true)`),
//!   - zero threads (`wasm_threads(false)`),
//!   - zero inherited host environment variables,
//!   - zero network / socket capabilities,
//!   - zero writable host filesystem directories (only the read-only stdlib dir at `/lib`),
//!   - bounded in-memory stdin/stdout/stderr pipes.
//! - Accepts one JSON request on stdin and emits one JSON response on stdout.
//! - Never executes host Python, never invokes a system shell.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wasmtime::{
    Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap,
};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};
use wasmtime_wasi::{FsPerms, WasiCtxBuilder};

const MAX_STDIN_REQUEST_BYTES: usize = 512 * 1024;
const DEFAULT_FUEL_BUDGET: u64 = 10_000_000_000;
const RUNTIME_VERSION: &str = "CPython 3.15.3 (WASI)";
const RESULT_MARKER_PREFIX: &str = "__MUSECANVAS_RESULT_JSON__:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ComputeRunStatus {
    Ok,
    SyntaxError,
    RuntimeError,
    Timeout,
    MemoryLimit,
    OutputLimit,
    Cancelled,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerRequest {
    code: String,
    #[serde(default)]
    input_data: Option<String>,
    timeout_ms: u64,
    memory_limit_bytes: usize,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
    wasm_path: String,
    lib_path: String,
    #[serde(default)]
    cwasm_path: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkerResponse {
    status: ComputeRunStatus,
    stdout: String,
    stderr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    structured_result_json: Option<String>,
    duration_ms: u64,
    truncated: bool,
    runtime_version: String,
}

struct WorkerState {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

fn truncate_utf8_lossy(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && (bytes[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    (String::from_utf8_lossy(&bytes[..end]).into_owned(), true)
}

fn extract_structured_result(stdout: &str) -> (String, Option<String>) {
    let mut kept_lines = Vec::new();
    let mut last_json: Option<String> = None;

    for line in stdout.split('\n') {
        let trimmed = line.strip_suffix('\r').unwrap_or(line);
        if let Some(payload) = trimmed.strip_prefix(RESULT_MARKER_PREFIX) {
            last_json = Some(payload.to_owned());
        } else {
            kept_lines.push(line);
        }
    }

    if last_json.is_some() {
        (kept_lines.join("\n"), last_json)
    } else {
        (stdout.to_owned(), None)
    }
}

fn build_python_bootstrap(user_code: &str, input_data: Option<&str>) -> String {
    let encoded_code = serde_json::to_string(user_code).unwrap_or_else(|_| "\"\"".to_owned());
    let encoded_input = match input_data {
        Some(data) => serde_json::to_string(data).unwrap_or_else(|_| "null".to_owned()),
        None => "None".to_owned(),
    };
    let marker = serde_json::to_string(RESULT_MARKER_PREFIX).unwrap_or_else(|_| "\"\"".to_owned());

    format!(
        r#"import json, sys

_MC_RAW_INPUT = {encoded_input}
if _MC_RAW_INPUT is not None:
    try:
        INPUT_DATA = json.loads(_MC_RAW_INPUT)
    except Exception:
        INPUT_DATA = _MC_RAW_INPUT
else:
    INPUT_DATA = None

_MC_MARKER = {marker}

def emit_result(value):
    text = json.dumps(value, ensure_ascii=False, allow_nan=False)
    print(_MC_MARKER + text, flush=True)

_MC_CODE = {encoded_code}
_MC_NS = {{
    "__name__": "__main__",
    "INPUT_DATA": INPUT_DATA,
    "emit_result": emit_result,
}}

try:
    _MC_COMPILED = compile(_MC_CODE, "<musecanvas>", "exec")
except SyntaxError:
    import traceback
    sys.stderr.write("SYNTAX_ERROR\n")
    traceback.print_exc(file=sys.stderr)
    sys.exit(2)

try:
    exec(_MC_COMPILED, _MC_NS, _MC_NS)
except SystemExit:
    raise
except BaseException:
    import traceback
    sys.stderr.write("RUNTIME_ERROR\n")
    traceback.print_exc(file=sys.stderr)
    sys.exit(1)
"#
    )
}

fn write_response(resp: &WorkerResponse) {
    if let Ok(json) = serde_json::to_vec(resp) {
        let stdout = io::stdout();
        let mut handle = stdout.lock();
        let _ = handle.write_all(&json);
        let _ = handle.flush();
    }
}

fn run_sandbox(req: WorkerRequest) -> WorkerResponse {
    let start = Instant::now();
    let max_stdout = req.max_stdout_bytes.max(1024);
    let max_stderr = req.max_stderr_bytes.max(1024);
    let timeout_ms = req.timeout_ms.clamp(500, 15_000);
    let memory_limit = req.memory_limit_bytes.clamp(16 * 1024 * 1024, 128 * 1024 * 1024);

    let mut config = Config::new();
    config.consume_fuel(true);
    config.epoch_interruption(true);

    let engine = match Engine::new(&config) {
        Ok(engine) => engine,
        Err(ref err) => {
            return WorkerResponse {
                status: ComputeRunStatus::RuntimeError,
                stdout: String::new(),
                stderr: format!("failed to initialize WASM engine: {err}"),
                structured_result_json: None,
                duration_ms: start.elapsed().as_millis() as u64,
                truncated: false,
                runtime_version: RUNTIME_VERSION.to_owned(),
            };
        }
    };

    let wasm_path = Path::new(&req.wasm_path);
    let cwasm_path = req
        .cwasm_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| wasm_path.with_extension("cwasm"));
    let module = if cwasm_path.is_file() {
        // SAFETY: `python.cwasm` is AOT-precompiled locally by this exact
        // `musecanvas_pyworker` binary from the bundled CPython `python.wasm`.
        match unsafe { Module::deserialize_file(&engine, &cwasm_path) } {
            Ok(module) => module,
            Err(_) => match Module::from_file(&engine, wasm_path) {
                Ok(module) => module,
                Err(err) => {
                    return WorkerResponse {
                        status: ComputeRunStatus::RuntimeError,
                        stdout: String::new(),
                        stderr: format!("failed to load python.wasm: {err}"),
                        structured_result_json: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                        truncated: false,
                        runtime_version: RUNTIME_VERSION.to_owned(),
                    };
                }
            },
        }
    } else {
        match Module::from_file(&engine, wasm_path) {
            Ok(module) => module,
            Err(err) => {
                return WorkerResponse {
                    status: ComputeRunStatus::RuntimeError,
                    stdout: String::new(),
                    stderr: format!("failed to load python.wasm: {err}"),
                    structured_result_json: None,
                    duration_ms: start.elapsed().as_millis() as u64,
                    truncated: false,
                    runtime_version: RUNTIME_VERSION.to_owned(),
                };
            }
        }
    };

    let mut linker: Linker<WorkerState> = Linker::new(&engine);
    if let Err(err) = p1::add_to_linker_sync(&mut linker, |state| &mut state.wasi) {
        return WorkerResponse {
            status: ComputeRunStatus::RuntimeError,
            stdout: String::new(),
            stderr: format!("failed to link WASI preview1: {err}"),
            structured_result_json: None,
            duration_ms: start.elapsed().as_millis() as u64,
            truncated: false,
            runtime_version: RUNTIME_VERSION.to_owned(),
        };
    }

    // Reserve +1 byte so we can reliably detect overflow past the limit.
    let stdout_pipe = MemoryOutputPipe::new(max_stdout.saturating_add(1));
    let stderr_pipe = MemoryOutputPipe::new(max_stderr.saturating_add(1));
    let stdin_pipe = MemoryInputPipe::new(Vec::<u8>::new());

    let bootstrap = build_python_bootstrap(&req.code, req.input_data.as_deref());

    let mut wasi_builder = WasiCtxBuilder::new();
    wasi_builder
        .stdin(stdin_pipe)
        .stdout(stdout_pipe.clone())
        .stderr(stderr_pipe.clone())
        .env("PYTHONHOME", "/")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONUNBUFFERED", "1")
        .args(&["python", "-B", "-s", "-P", "-c", &bootstrap]);

    // Mount ONLY the read-only CPython stdlib directory at `/lib`.
    if let Err(err) = wasi_builder.preopened_dir(&req.lib_path, "/lib", FsPerms::ReadOnly) {
        return WorkerResponse {
            status: ComputeRunStatus::RuntimeError,
            stdout: String::new(),
            stderr: format!("failed to preopen read-only stdlib dir: {err}"),
            structured_result_json: None,
            duration_ms: start.elapsed().as_millis() as u64,
            truncated: false,
            runtime_version: RUNTIME_VERSION.to_owned(),
        };
    }

    let wasi = wasi_builder.build_p1();
    let limits = StoreLimitsBuilder::new()
        .memory_size(memory_limit)
        .trap_on_grow_failure(true)
        .instances(4)
        .tables(16)
        .build();

    let mut store = Store::new(&engine, WorkerState { wasi, limits });
    store.limiter(|state| &mut state.limits);
    if let Err(err) = store.set_fuel(DEFAULT_FUEL_BUDGET) {
        return WorkerResponse {
            status: ComputeRunStatus::RuntimeError,
            stdout: String::new(),
            stderr: format!("failed to configure fuel limit: {err}"),
            structured_result_json: None,
            duration_ms: start.elapsed().as_millis() as u64,
            truncated: false,
            runtime_version: RUNTIME_VERSION.to_owned(),
        };
    }
    store.set_epoch_deadline(1);

    let timed_out = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let timer_engine = engine.clone();
    let timer_timed_out = timed_out.clone();
    let timer_done = done.clone();
    let timer_handle = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            if timer_done.load(Ordering::Relaxed) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(remaining.min(Duration::from_millis(25)));
        }
        if !timer_done.load(Ordering::Relaxed) {
            timer_timed_out.store(true, Ordering::Release);
            timer_engine.increment_epoch();
        }
    });

    let exec_result = (|| -> Result<i32, wasmtime::Error> {
        let instance = linker.instantiate(&mut store, &module)?;
        let start_fn = instance.get_typed_func::<(), ()>(&mut store, "_start")?;
        match start_fn.call(&mut store, ()) {
            Ok(()) => Ok(0),
            Err(err) => {
                if let Some(exit) = err.downcast_ref::<wasmtime_wasi::I32Exit>() {
                    Ok(exit.0)
                } else {
                    Err(err)
                }
            }
        }
    })();

    done.store(true, Ordering::Release);
    let _ = timer_handle.join();

    // Drain pipes using a Mutex-safe contents() snapshot.
    let raw_stdout = stdout_pipe.contents();
    let raw_stderr = stderr_pipe.contents();

    let (mut stdout, stdout_truncated) = truncate_utf8_lossy(&raw_stdout, max_stdout);
    let (stderr, stderr_truncated) = truncate_utf8_lossy(&raw_stderr, max_stderr);
    let truncated = stdout_truncated || stderr_truncated;

    // Extract structured result line before returning.
    let structured_result_json = if !stdout_truncated {
        let (cleaned, extracted) = extract_structured_result(&stdout);
        stdout = cleaned;
        extracted
    } else {
        None
    };

    let mut status = match exec_result {
        Ok(0) => {
            if truncated {
                ComputeRunStatus::OutputLimit
            } else {
                ComputeRunStatus::Ok
            }
        }
        Ok(2) if stderr.lines().any(|line| line.trim() == "SYNTAX_ERROR") => {
            ComputeRunStatus::SyntaxError
        }
        Ok(_) => {
            if truncated {
                ComputeRunStatus::OutputLimit
            } else if stderr.contains("MemoryError") {
                ComputeRunStatus::MemoryLimit
            } else {
                ComputeRunStatus::RuntimeError
            }
        }
        Err(ref err) => {
            let err_text = format!("{err:?}");
            if truncated {
                ComputeRunStatus::OutputLimit
            } else if timed_out.load(Ordering::Acquire) {
                ComputeRunStatus::Timeout
            } else if let Some(trap) = err.downcast_ref::<Trap>() {
                match trap {
                    Trap::Interrupt | Trap::OutOfFuel => ComputeRunStatus::Timeout,
                    Trap::MemoryOutOfBounds | Trap::AllocationTooLarge => {
                        ComputeRunStatus::MemoryLimit
                    }
                    _ => {
                        if stderr.contains("MemoryError")
                            || err_text.contains("memory")
                            || err_text.contains("sbrk")
                            || err_text.contains("grow")
                        {
                            ComputeRunStatus::MemoryLimit
                        } else {
                            ComputeRunStatus::RuntimeError
                        }
                    }
                }
            } else if err_text.contains("memory")
                || err_text.contains("grow")
                || err_text.contains("sbrk")
                || stderr.contains("MemoryError")
            {
                ComputeRunStatus::MemoryLimit
            } else {
                ComputeRunStatus::RuntimeError
            }
        }
    };

    // If stderr was truncated during a successful run, mark OutputLimit.
    if status == ComputeRunStatus::Ok && truncated {
        status = ComputeRunStatus::OutputLimit;
    }

    let final_stderr = match (exec_result, status) {
        (Err(err), ComputeRunStatus::Timeout) if stderr.is_empty() => {
            format!("execution exceeded time/instruction limit: {err}")
        }
        (Err(err), ComputeRunStatus::MemoryLimit) if stderr.is_empty() => {
            format!("execution exceeded memory limit: {err}")
        }
        (Err(err), ComputeRunStatus::RuntimeError) if stderr.is_empty() => err.to_string(),
        _ => stderr,
    };

    WorkerResponse {
        status,
        stdout,
        stderr: final_stderr,
        structured_result_json,
        duration_ms: start.elapsed().as_millis() as u64,
        truncated,
        runtime_version: RUNTIME_VERSION.to_owned(),
    }
}

fn precompile_wasm(wasm_path: &str, cwasm_path: &str) -> Result<(), String> {
    let mut config = Config::new();
    config.consume_fuel(true);
    config.epoch_interruption(true);
    let engine = Engine::new(&config).map_err(|e| format!("engine init failed: {e}"))?;
    let bytes = std::fs::read(wasm_path).map_err(|e| format!("read wasm failed: {e}"))?;
    let compiled = engine
        .precompile_module(&bytes)
        .map_err(|e| format!("precompile failed: {e}"))?;
    std::fs::write(cwasm_path, compiled).map_err(|e| format!("write cwasm failed: {e}"))?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 4 && args[1] == "--precompile" {
        if let Err(err) = precompile_wasm(&args[2], &args[3]) {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }

    let mut raw = Vec::new();
    let stdin = io::stdin();
    let mut handle = stdin.lock().take((MAX_STDIN_REQUEST_BYTES as u64) + 1);
    if let Err(err) = handle.read_to_end(&mut raw) {
        write_response(&WorkerResponse {
            status: ComputeRunStatus::RuntimeError,
            stdout: String::new(),
            stderr: format!("failed to read worker request: {err}"),
            structured_result_json: None,
            duration_ms: 0,
            truncated: false,
            runtime_version: RUNTIME_VERSION.to_owned(),
        });
        return;
    }
    if raw.len() > MAX_STDIN_REQUEST_BYTES {
        write_response(&WorkerResponse {
            status: ComputeRunStatus::RuntimeError,
            stdout: String::new(),
            stderr: "worker request exceeds size limit".to_owned(),
            structured_result_json: None,
            duration_ms: 0,
            truncated: false,
            runtime_version: RUNTIME_VERSION.to_owned(),
        });
        return;
    }
    let req: WorkerRequest = match serde_json::from_slice(&raw) {
        Ok(req) => req,
        Err(ref err) => {
            write_response(&WorkerResponse {
                status: ComputeRunStatus::RuntimeError,
                stdout: String::new(),
                stderr: format!("invalid worker request JSON: {err}"),
                structured_result_json: None,
                duration_ms: 0,
                truncated: false,
                runtime_version: RUNTIME_VERSION.to_owned(),
            });
            return;
        }
    };

    let resp = run_sandbox(req);
    write_response(&resp);
}
