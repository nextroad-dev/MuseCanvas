//! Real end-to-end isolation and functional tests for the WASM Python sandbox.
//!
//! These tests spawn the real `musecanvas_pyworker` binary running CPython 3.15.3
//! `wasm32-wasip1` under Wasmtime. They verify:
//! 1. Basic arithmetic + stdout
//! 2. `INPUT_DATA` + `emit_result` strict JSON + SHA-256 tracking
//! 3. Standard library availability (`math`, `statistics`, `decimal`, `json`, `csv`, `datetime`)
//! 4. Syntax error classification (`verified == false`)
//! 5. Runtime error classification (`verified == false`)
//! 6. Non-finite JSON rejection (`NaN` / `Infinity` cannot pass `emit_result`)
//! 7. Zero host environment variable leakage
//! 8. Zero host filesystem write access
//! 9. Zero host filesystem read access (outside read-only `/lib`)
//! 10. Zero network / socket access
//! 11. Zero subprocess execution (`os.system`, `subprocess.run`)
//! 12. Timeout / infinite loop termination (`Timeout`, `verified == false`)
//! 13. Memory limit enforcement (`MemoryLimit`, `verified == false`)
//! 14. Output limit truncation (`OutputLimit`, `truncated == true`, `verified == false`)
//! 15. Cancellation via `CancellationToken` (`Cancelled`, `verified == false`)

use super::protocol::{extract_structured_result, parse_finite_json, truncate_utf8_lossy};
use super::{
    execute_python, locate_runtime_paths, platform_compute_status, wasm_root_candidates,
    ComputeExecRequest,
};
use crate::contract::ComputeRunStatus;
use std::path::Path;
use tokio_util::sync::CancellationToken;

#[test]
fn protocol_helpers_validate_finite_json_and_utf8_truncation() {
    assert!(parse_finite_json(r#"{"a":1,"b":2.5,"c":[true,null,"ok"]}"#).is_ok());
    assert!(parse_finite_json(r#"{"a":NaN}"#).is_err());
    assert!(parse_finite_json(r#"{"a":Infinity}"#).is_err());
    assert!(parse_finite_json(r#"{"a":-Infinity}"#).is_err());
    assert!(parse_finite_json("not json").is_err());

    let (clean, raw) = extract_structured_result("hello\n__MUSECANVAS_RESULT_JSON__:{\"x\":42}\n");
    assert_eq!(raw.as_deref(), Some("{\"x\":42}"));
    assert_eq!(clean, "hello\n");

    let (truncated, was_truncated) = truncate_utf8_lossy("中文测试".as_bytes(), 5);
    assert!(was_truncated);
    assert_eq!(truncated, "中");
}

#[test]
fn platform_status_matches_host_os_gate() {
    let status = platform_compute_status();
    if cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )) {
        // When worker binary + WASM bundle are present, desktop platforms report available.
        let has_paths = locate_runtime_paths().is_some();
        assert_eq!(status.available, has_paths);
    } else {
        assert!(!status.available);
        assert!(status.reason.is_some());
    }
}

#[test]
fn wasm_root_candidates_cover_packaged_desktop_layouts() {
    let res_dir = Path::new("/opt/MuseCanvas/Resources");
    let exe_dir = Path::new("/Applications/MuseCanvas.app/Contents/MacOS");
    let manifest_dir = Path::new("/repo/src-tauri");
    let candidates = wasm_root_candidates(Some(res_dir), Some(exe_dir), manifest_dir);

    assert_eq!(
        candidates[0],
        res_dir.join("resources/python-wasm/cpython-3.15.3")
    );
    assert!(candidates.contains(&Path::new(
        "/Applications/MuseCanvas.app/Contents/Resources/resources/python-wasm/cpython-3.15.3"
    ).to_path_buf()));
    assert!(candidates.contains(&exe_dir.join("resources/python-wasm/cpython-3.15.3")));
    assert!(candidates.contains(&manifest_dir.join("resources/python-wasm/cpython-3.15.3")));
}

fn require_runtime() -> bool {
    if locate_runtime_paths().is_none() {
        eprintln!(
            "Skipping WASM sandbox runtime test: build `musecanvas_pyworker` first \
             (`cargo build --bin musecanvas_pyworker`)."
        );
        return false;
    }
    // Enable AOT .cwasm precompilation cache (matching production app setup in lib.rs)
    // so cold Cranelift JIT of CPython 3.15.3 does not consume the 10s script timeout.
    super::set_cache_dir(std::env::temp_dir().join("musecanvas-test-wasm-cache"));
    true
}

#[tokio::test]
async fn sandbox_runs_arithmetic_and_structured_result() {
    if !require_runtime() {
        return;
    }
    let res = execute_python(
        ComputeExecRequest {
            code: r#"
total = sum(INPUT_DATA["values"])
mean = total / len(INPUT_DATA["values"])
print(f"total={total}")
emit_result({"total": total, "mean": mean})
"#
            .into(),
            input_data: Some(r#"{"values":[10,20,30,40]}"#.into()),
            input_label: Some("sample.json".into()),
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;

    assert_eq!(res.status, ComputeRunStatus::Ok, "stderr: {}", res.stderr);
    assert!(res.verified);
    assert!(!res.truncated);
    assert!(res.stdout.contains("total=100"));
    assert_eq!(res.input_label.as_deref(), Some("sample.json"));
    assert!(res.input_sha256.as_deref().is_some_and(|h| h.len() == 64));
    assert_eq!(
        res.structured_result,
        Some(serde_json::json!({ "total": 100, "mean": 25.0 }))
    );
}

#[tokio::test]
async fn sandbox_provides_core_stdlib() {
    if !require_runtime() {
        return;
    }
    let res = execute_python(
        ComputeExecRequest {
            code: r#"
import math, statistics, decimal, json, csv, io, datetime, collections
d = decimal.Decimal("0.1") + decimal.Decimal("0.2")
rows = list(csv.reader(io.StringIO("a,b\n1,2\n3,4")))
emit_result({
    "sqrt2": round(math.sqrt(2), 6),
    "stdev": round(statistics.stdev([2, 4, 4, 4, 5, 5, 7, 9]), 4),
    "decimal": str(d),
    "csvRows": len(rows),
    "year": datetime.date(2026, 12, 19).year,
    "top": collections.Counter("ababa").most_common(1)[0][0],
})
"#
            .into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;

    assert_eq!(res.status, ComputeRunStatus::Ok, "stderr: {}", res.stderr);
    assert!(res.verified);
    assert_eq!(
        res.structured_result,
        Some(serde_json::json!({
            "sqrt2": 1.414214,
            "stdev": 2.1381,
            "decimal": "0.3",
            "csvRows": 3,
            "year": 2026,
            "top": "a"
        }))
    );
}

#[tokio::test]
async fn sandbox_classifies_syntax_and_runtime_errors() {
    if !require_runtime() {
        return;
    }
    let syntax = execute_python(
        ComputeExecRequest {
            code: "def broken(:\n  pass".into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;
    assert_eq!(
        syntax.status,
        ComputeRunStatus::SyntaxError,
        "stderr: {}",
        syntax.stderr
    );
    assert!(
        !syntax
            .stderr
            .contains("Could not find the platform standard library directory"),
        "unexpected CPython home warning in stderr: {}",
        syntax.stderr
    );
    assert!(!syntax.verified);

    let runtime = execute_python(
        ComputeExecRequest {
            code: "x = 1 / 0".into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;
    assert_eq!(runtime.status, ComputeRunStatus::RuntimeError);
    assert!(!runtime.verified);
    assert!(runtime.stderr.contains("ZeroDivisionError"));
}

#[tokio::test]
async fn sandbox_rejects_nan_and_infinity_in_emit_result() {
    if !require_runtime() {
        return;
    }
    for expr in ["float('nan')", "float('inf')", "float('-inf')"] {
        let res = execute_python(
            ComputeExecRequest {
                code: format!("emit_result({expr})"),
                input_data: None,
                input_label: None,
                timeout_ms: Some(10_000),
            },
            CancellationToken::new(),
        )
        .await;
        assert_eq!(res.status, ComputeRunStatus::RuntimeError, "expr={expr}");
        assert!(!res.verified);
        assert!(res.structured_result.is_none());
    }
}

#[tokio::test]
async fn sandbox_blocks_host_env_leakage() {
    if !require_runtime() {
        return;
    }
    std::env::set_var("MUSECANVAS_SECRET_CANARY", "DO_NOT_LEAK_12345");
    let res = execute_python(
        ComputeExecRequest {
            code: r#"
import os
env_keys = sorted(os.environ.keys())
emit_result({"keys": env_keys, "canary": os.environ.get("MUSECANVAS_SECRET_CANARY")})
"#
            .into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;
    std::env::remove_var("MUSECANVAS_SECRET_CANARY");

    assert_eq!(res.status, ComputeRunStatus::Ok, "stderr: {}", res.stderr);
    let val = res.structured_result.unwrap();
    assert!(val["canary"].is_null(), "host env leaked: {val}");
    let keys = val["keys"].as_array().unwrap();
    for k in keys {
        let ks = k.as_str().unwrap();
        assert!(
            matches!(
                ks,
                "PYTHONHOME" | "PYTHONDONTWRITEBYTECODE" | "PYTHONNOUSERSITE" | "PYTHONUNBUFFERED"
            ),
            "unexpected env var exposed inside sandbox: {ks}"
        );
    }
}

#[tokio::test]
async fn sandbox_blocks_filesystem_write_and_host_read() {
    if !require_runtime() {
        return;
    }
    let temp_target = std::env::temp_dir().join("musecanvas_sandbox_escape_test.txt");
    let _ = std::fs::write(&temp_target, "HOST_SECRET");
    let escaped_path = temp_target.to_string_lossy().replace('\\', "\\\\");

    let res = execute_python(
        ComputeExecRequest {
            code: format!(
                r#"
write_blocked = False
try:
    with open("/tmp/escape.txt", "w") as f:
        f.write("pwned")
except Exception:
    write_blocked = True

lib_write_blocked = False
try:
    with open("/lib/escape.txt", "w") as f:
        f.write("pwned")
except Exception:
    lib_write_blocked = True

read_blocked = False
try:
    with open("{escaped_path}", "r") as f:
        f.read()
except Exception:
    read_blocked = True

emit_result({{
    "writeBlocked": write_blocked,
    "libWriteBlocked": lib_write_blocked,
    "readBlocked": read_blocked,
}})
"#
            ),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;

    let _ = std::fs::remove_file(&temp_target);

    assert_eq!(res.status, ComputeRunStatus::Ok, "stderr: {}", res.stderr);
    assert_eq!(
        res.structured_result,
        Some(serde_json::json!({
            "writeBlocked": true,
            "libWriteBlocked": true,
            "readBlocked": true,
        }))
    );
}

#[tokio::test]
async fn sandbox_blocks_network_and_subprocess() {
    if !require_runtime() {
        return;
    }
    let res = execute_python(
        ComputeExecRequest {
            code: r#"
net_blocked = False
try:
    import socket
    s = socket.socket()
    s.connect(("1.1.1.1", 80))
except Exception:
    net_blocked = True

proc_blocked = False
try:
    import subprocess
    subprocess.run(["echo", "hi"], check=True)
except Exception:
    proc_blocked = True

emit_result({"netBlocked": net_blocked, "procBlocked": proc_blocked})
"#
            .into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;

    assert_eq!(res.status, ComputeRunStatus::Ok, "stderr: {}", res.stderr);
    assert_eq!(
        res.structured_result,
        Some(serde_json::json!({
            "netBlocked": true,
            "procBlocked": true,
        }))
    );
}

#[tokio::test]
async fn sandbox_terminates_infinite_loop_on_timeout() {
    if !require_runtime() {
        return;
    }
    let res = execute_python(
        ComputeExecRequest {
            code: "while True:\n    pass".into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(1_000),
        },
        CancellationToken::new(),
    )
    .await;

    assert_eq!(res.status, ComputeRunStatus::Timeout, "stderr: {}", res.stderr);
    assert!(!res.verified);
}

#[tokio::test]
async fn sandbox_enforces_memory_limit() {
    if !require_runtime() {
        return;
    }
    let res = execute_python(
        ComputeExecRequest {
            code: "x = bytearray(200 * 1024 * 1024)".into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;

    assert_eq!(
        res.status,
        ComputeRunStatus::MemoryLimit,
        "stderr: {}",
        res.stderr
    );
    assert!(!res.verified);
}

#[tokio::test]
async fn sandbox_truncates_excessive_stdout() {
    if !require_runtime() {
        return;
    }
    let res = execute_python(
        ComputeExecRequest {
            code: "print('A' * 200000)".into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(10_000),
        },
        CancellationToken::new(),
    )
    .await;

    assert_eq!(res.status, ComputeRunStatus::OutputLimit);
    assert!(res.truncated);
    assert!(!res.verified);
    assert!(res.stdout.len() <= 64 * 1024);
}

#[tokio::test]
async fn sandbox_supports_cancellation() {
    if !require_runtime() {
        return;
    }
    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        cancel_clone.cancel();
    });

    let res = execute_python(
        ComputeExecRequest {
            code: "while True:\n    pass".into(),
            input_data: None,
            input_label: None,
            timeout_ms: Some(15_000),
        },
        cancel,
    )
    .await;

    assert_eq!(res.status, ComputeRunStatus::Cancelled);
    assert!(!res.verified);
}
