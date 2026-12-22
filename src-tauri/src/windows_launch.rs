//! Windows launch-environment pre-check and native startup error reporting.
//!
//! When an executable inherits NTFS `Mandatory Label\Low Mandatory Level` (for
//! example from a sandboxed workspace directory), launching it as a standard
//! user downgrades the process to Low Integrity Level (`RID < 0x2000`). Edge
//! WebView2 cannot initialize its sandbox or write to `%LOCALAPPDATA%` under
//! Low IL and aborts. Checking the process integrity level before initializing
//! Tauri and showing a native `MessageBoxW` avoids a silent `panic = "abort"`
//! crash in release builds.

use std::path::Path;

/// Windows `SECURITY_MANDATORY_MEDIUM_RID` (`0x00002000`).
pub const SECURITY_MANDATORY_MEDIUM_RID: u32 = 0x2000;

/// Returns `true` when the Windows integrity RID is below Medium (e.g.
/// Untrusted `0x0000` or Low `0x1000`), where Edge WebView2 cannot start.
pub fn is_below_medium_integrity(rid: u32) -> bool {
    rid < SECURITY_MANDATORY_MEDIUM_RID
}

/// Formats an actionable error message when MuseCanvas starts below Medium IL.
pub fn format_low_integrity_message(exe_path: Option<&Path>, rid: u32) -> String {
    let exe_display = exe_path
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "musecanvas.exe".to_string());
    let dir_display = exe_path
        .and_then(|p| p.parent())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<应用所在目录>".to_string());

    format!(
        "检测到当前进程以低完整性级别（Low Integrity Level，RID 0x{rid:04X}）启动。\n\
         Microsoft Edge WebView2 无法在低完整性级别下初始化沙箱或写入用户数据目录。\n\n\
         常见原因：程序或其所在目录继承了 NTFS \"Low Mandatory Level\" 安全标记。\n\n\
         请任选以下方式之一修复后再以普通用户启动：\n\
         1. 将 musecanvas.exe 复制（Copy，不要在同盘内直接剪切/移动）到桌面等普通目录后运行；\n\
         2. 在终端执行以下命令重置完整性级别：\n\
            icacls \"{exe_display}\" /setintegritylevel M\n\
            或在管理员终端重置所在目录：\n\
            icacls \"{dir_display}\" /setintegritylevel \"(OI)(CI)M\""
    )
}

/// Formats a user-facing startup failure message for unexpected Tauri runtime errors.
pub fn format_startup_error_message(error: &str) -> String {
    format!(
        "MuseCanvas 启动过程中发生错误，无法打开主窗口。\n\n\
         错误详情：{error}\n\n\
         请确认已安装 Microsoft Edge WebView2 Runtime，并检查当前用户对数据目录的读写权限。"
    )
}

/// Checks whether the current process launch environment can host MuseCanvas.
pub fn check_launch_environment() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if let Some(rid) = win32::current_process_integrity_rid() {
            if is_below_medium_integrity(rid) {
                let exe = std::env::current_exe().ok();
                return Err(format_low_integrity_message(exe.as_deref(), rid));
            }
        }
    }
    Ok(())
}

/// Reports a fatal startup error to stderr and, on Windows, shows a native error dialog.
pub fn report_fatal_startup_error(title: &str, message: &str) {
    report_fatal_startup_error_with(title, message, |title, message| {
        #[cfg(target_os = "windows")]
        win32::show_error_dialog(title, message);
        #[cfg(not(target_os = "windows"))]
        let _ = (title, message);
    });
}

fn report_fatal_startup_error_with(
    title: &str,
    message: &str,
    show_dialog: impl FnOnce(&str, &str),
) {
    eprintln!("{title}: {message}");
    show_dialog(title, message);
}

#[cfg(target_os = "windows")]
mod win32 {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type Handle = *mut c_void;
    type Bool = i32;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_INTEGRITY_LEVEL: u32 = 25;
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[repr(C)]
    struct TokenMandatoryLabel {
        label: SidAndAttributes,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(handle: Handle) -> Bool;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: u32,
            token_handle: *mut Handle,
        ) -> Bool;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: u32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> Bool;
        fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
        fn GetSidSubAuthority(sid: *mut c_void, sub_authority: u32) -> *mut u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: Handle,
            text: *const u16,
            caption: *const u16,
            utype: u32,
        ) -> i32;
    }

    struct HandleGuard(Handle);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned Win32 kernel handle opened by `OpenProcessToken`.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn current_process_integrity_rid() -> Option<u32> {
        let mut raw_token: Handle = null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for the current process,
        // and `raw_token` is a valid out-pointer.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) };
        if opened == 0 || raw_token.is_null() {
            return None;
        }
        let _token_guard = HandleGuard(raw_token);

        let mut required_bytes: u32 = 0;
        // SAFETY: First pass queries required buffer size with null buffer and zero length.
        unsafe {
            GetTokenInformation(
                raw_token,
                TOKEN_INTEGRITY_LEVEL,
                null_mut(),
                0,
                &mut required_bytes,
            );
        }
        let min_size = std::mem::size_of::<TokenMandatoryLabel>();
        if (required_bytes as usize) < min_size {
            return None;
        }

        let word_size = std::mem::size_of::<usize>();
        let word_len = (required_bytes as usize).div_ceil(word_size);
        let mut buffer = vec![0usize; word_len];
        let buffer_bytes = (word_len * word_size) as u32;

        // SAFETY: `buffer` is pointer-aligned (`usize`) and holds at least `required_bytes`.
        let ok = unsafe {
            GetTokenInformation(
                raw_token,
                TOKEN_INTEGRITY_LEVEL,
                buffer.as_mut_ptr().cast::<c_void>(),
                buffer_bytes,
                &mut required_bytes,
            )
        };
        if ok == 0 || (required_bytes as usize) < min_size {
            return None;
        }

        // SAFETY: `buffer` contains a valid `TOKEN_MANDATORY_LABEL` populated by `GetTokenInformation`.
        let label = unsafe { &*(buffer.as_ptr().cast::<TokenMandatoryLabel>()) };
        let sid = label.label.sid;
        if sid.is_null() {
            return None;
        }

        // SAFETY: `sid` points into `buffer` and was validated by Windows as a mandatory label SID.
        let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
        if count_ptr.is_null() {
            return None;
        }
        // SAFETY: `count_ptr` is non-null and points to the sub-authority count byte inside `sid`.
        let count = unsafe { *count_ptr };
        if count == 0 {
            return None;
        }

        // SAFETY: `count - 1` is a valid sub-authority index in `sid`.
        let rid_ptr = unsafe { GetSidSubAuthority(sid, u32::from(count - 1)) };
        if rid_ptr.is_null() {
            return None;
        }
        // SAFETY: `rid_ptr` is non-null and points to the final RID `u32` inside `sid`.
        Some(unsafe { *rid_ptr })
    }

    pub fn show_error_dialog(title: &str, body: &str) {
        let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let body_wide: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
        let title_ptr = if title_wide.is_empty() {
            null()
        } else {
            title_wide.as_ptr()
        };
        let body_ptr = if body_wide.is_empty() {
            null()
        } else {
            body_wide.as_ptr()
        };
        // SAFETY: Both strings are NUL-terminated UTF-16 buffers valid for the duration of the call.
        unsafe {
            MessageBoxW(null_mut(), body_ptr, title_ptr, MB_OK | MB_ICONERROR);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrity_level_classification() {
        assert!(is_below_medium_integrity(0x0000));
        assert!(is_below_medium_integrity(0x1000));
        assert!(!is_below_medium_integrity(0x2000));
        assert!(!is_below_medium_integrity(0x3000));
        assert!(!is_below_medium_integrity(0x4000));
    }

    #[test]
    fn low_integrity_message_includes_rid_and_remediation() {
        let path = Path::new(r"D:\Project\MuseCanvas\src-tauri\target\release\musecanvas.exe");
        let msg = format_low_integrity_message(Some(path), 0x1000);
        assert!(msg.contains("0x1000"));
        assert!(msg.contains("icacls"));
        assert!(msg.contains(r"D:\Project\MuseCanvas\src-tauri\target\release\musecanvas.exe"));
    }

    #[test]
    fn startup_error_message_includes_cause() {
        let msg = format_startup_error_message("WebView2 initialization failed");
        assert!(msg.contains("WebView2 initialization failed"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn current_process_integrity_rid_is_readable() {
        let rid = win32::current_process_integrity_rid().expect("should read Windows integrity RID");
        assert!(rid >= 0x1000, "unexpected integrity RID: 0x{rid:04X}");
    }

    #[test]
    fn low_integrity_message_without_path_uses_placeholders() {
        let msg = format_low_integrity_message(None, 0x0000);
        assert!(msg.contains("musecanvas.exe"));
        assert!(msg.contains("<应用所在目录>"));
        assert!(msg.contains("0x0000"));
    }

    #[test]
    fn launch_environment_check_passes_for_normal_integrity() {
        assert_eq!(check_launch_environment(), Ok(()));
    }

    #[test]
    fn fatal_startup_error_reports_message_and_invokes_dialog_once() {
        let mut seen: Vec<(String, String)> = Vec::new();
        report_fatal_startup_error_with("MuseCanvas 启动失败", "detail", |title, body| {
            seen.push((title.to_owned(), body.to_owned()));
        });
        assert_eq!(
            seen,
            vec![("MuseCanvas 启动失败".into(), "detail".into())]
        );
    }
}
