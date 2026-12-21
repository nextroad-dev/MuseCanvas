//! Detached native window management, monitor-unplug bounds reclamation,
//! single-instance summon, and opt-in OS global hotkey registration (A12).

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, GlobalShortcutConfig, WindowBounds, WindowWorkspaceState,
};
use crate::repo;
use crate::AppState;
use std::sync::{mpsc, Arc};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl,
    WebviewWindowBuilder,
};

const KEY_WINDOW_STATES: &str = "workspace.windows.v1";
const KEY_GLOBAL_SHORTCUT: &str = "workspace.global_shortcut.v1";
const DEFAULT_GLOBAL_CHORD: &str = "Ctrl+Alt+M";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Active OS hotkey thread handle. Dropping cleanly posts `WM_QUIT` and calls `UnregisterHotKey`.
pub struct HotkeyRegistration {
    pub chord: String,
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl HotkeyRegistration {
    pub fn unregister(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        #[cfg(windows)]
        {
            if self.thread_id != 0 {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        self.thread_id,
                        windows_sys::Win32::UI::WindowsAndMessaging::WM_QUIT,
                        0,
                        0,
                    );
                }
                self.thread_id = 0;
            }
            if let Some(handle) = self.join_handle.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for HotkeyRegistration {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Manages the single opt-in OS-level global summon hotkey for this process.
#[derive(Default)]
pub struct GlobalHotkeyManager {
    active: Option<HotkeyRegistration>,
}

impl GlobalHotkeyManager {
    pub fn new() -> Self {
        Self { active: None }
    }

    pub fn is_registered(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_chord(&self) -> Option<&str> {
        self.active.as_ref().map(|r| r.chord.as_str())
    }

    pub fn unregister(&mut self) {
        if let Some(reg) = self.active.take() {
            reg.unregister();
        }
    }

    /// Registers a real OS global hotkey (Win32 `RegisterHotKey` on Windows).
    /// Unregisters any previously held chord first; if registration fails (e.g. chord conflict),
    /// leaves no leaked handle and returns a structured conflict/invalid `AppError`.
    pub fn register<F>(&mut self, chord: &str, on_trigger: F) -> AppResult<()>
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.unregister();
        let reg = register_os_hotkey(chord, Arc::new(on_trigger))?;
        self.active = Some(reg);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedHotkey {
    pub modifiers: u32,
    pub vk: u32,
}

/// Parses a human chord string like `Ctrl+Alt+M` or `Ctrl+Shift+Space` into Win32 modifiers + VK.
pub fn parse_shortcut_chord(chord: &str) -> AppResult<ParsedHotkey> {
    let trimmed = chord.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("快捷键组合不能为空"));
    }
    #[cfg(windows)]
    let (mod_alt, mod_ctrl, mod_shift, mod_win) = (
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_ALT,
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL,
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_SHIFT,
        windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_WIN,
    );
    #[cfg(not(windows))]
    let (mod_alt, mod_ctrl, mod_shift, mod_win) = (0x0001u32, 0x0002u32, 0x0004u32, 0x0008u32);

    let mut modifiers = 0u32;
    let mut key_token: Option<String> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "mod" => modifiers |= mod_ctrl,
            "alt" | "option" => modifiers |= mod_alt,
            "shift" => modifiers |= mod_shift,
            "win" | "super" | "meta" | "cmd" => modifiers |= mod_win,
            other => {
                if key_token.is_some() {
                    return Err(AppError::invalid(format!(
                        "快捷键组合「{trimmed}」只能包含一个主键"
                    )));
                }
                key_token = Some(other.to_owned());
            }
        }
    }

    if modifiers == 0 {
        return Err(AppError::invalid(
            "全局快捷唤起必须至少包含一个修饰键（Ctrl/Alt/Shift/Win）",
        ));
    }

    let key = key_token
        .as_deref()
        .ok_or_else(|| AppError::invalid("快捷键组合缺少主键（例如 Ctrl+Alt+M）"))?;

    let vk = match key {
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "escape" | "esc" => 0x1B,
        "backspace" => 0x08,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "insert" => 0x2D,
        "delete" => 0x2E,
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphabetic() {
                b.to_ascii_uppercase() as u32
            } else if b.is_ascii_digit() {
                b as u32
            } else {
                return Err(AppError::invalid(format!("不支持的快捷键主键：{s}")));
            }
        }
        s if s.starts_with('f') && s.len() <= 3 => {
            let num: u32 = s[1..]
                .parse()
                .map_err(|_| AppError::invalid(format!("不支持的功能键：{s}")))?;
            if (1..=24).contains(&num) {
                0x70 + (num - 1)
            } else {
                return Err(AppError::invalid(format!("功能键超出范围：{s}")));
            }
        }
        other => {
            return Err(AppError::invalid(format!("不支持的快捷键主键：{other}")));
        }
    };

    Ok(ParsedHotkey { modifiers, vk })
}

#[cfg(windows)]
pub fn register_os_hotkey(
    chord: &str,
    on_trigger: Arc<dyn Fn() + Send + Sync>,
) -> AppResult<HotkeyRegistration> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_HOTKEY_ALREADY_REGISTERED};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, PeekMessageW, MSG, PM_NOREMOVE, WM_HOTKEY,
    };

    const HOTKEY_ID: i32 = 0x4D43; // 'MC'
    let parsed = parse_shortcut_chord(chord)?;
    let (tx, rx) = mpsc::sync_channel::<AppResult<u32>>(1);
    let chord_owned = chord.trim().to_owned();

    let join_handle = std::thread::Builder::new()
        .name("musecanvas-hotkey".into())
        .spawn(move || {
            unsafe {
                // Force creation of the thread message queue before reporting readiness.
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);

                let ok = RegisterHotKey(
                    std::ptr::null_mut(),
                    HOTKEY_ID,
                    parsed.modifiers | MOD_NOREPEAT,
                    parsed.vk,
                );
                if ok == 0 {
                    let code = GetLastError();
                    let err = if code == ERROR_HOTKEY_ALREADY_REGISTERED {
                        AppError::invalid(format!(
                            "全局快捷键「{chord_owned}」已被其他应用或窗口占用，请更换组合键"
                        ))
                    } else {
                        AppError::invalid(format!(
                            "无法注册全局快捷键「{chord_owned}」(Windows error {code})"
                        ))
                    };
                    let _ = tx.send(Err(err));
                    return;
                }

                let tid = GetCurrentThreadId();
                let _ = tx.send(Ok(tid));

                loop {
                    let status = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                    if status <= 0 {
                        // 0 = WM_QUIT, -1 = error
                        break;
                    }
                    if msg.message == WM_HOTKEY && msg.wParam == HOTKEY_ID as usize {
                        on_trigger();
                    }
                }

                let _ = UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID);
            }
        })
        .map_err(|e| AppError::internal(format!("启动全局快捷键监听线程失败：{e}")))?;

    match rx.recv() {
        Ok(Ok(thread_id)) => Ok(HotkeyRegistration {
            chord: chord.trim().to_owned(),
            thread_id,
            join_handle: Some(join_handle),
        }),
        Ok(Err(err)) => {
            let _ = join_handle.join();
            Err(err)
        }
        Err(_) => {
            let _ = join_handle.join();
            Err(AppError::internal("全局快捷键线程意外退出"))
        }
    }
}

#[cfg(not(windows))]
pub fn register_os_hotkey(
    chord: &str,
    _on_trigger: Arc<dyn Fn() + Send + Sync>,
) -> AppResult<HotkeyRegistration> {
    let _ = parse_shortcut_chord(chord)?;
    Err(AppError::invalid(
        "当前操作系统暂不支持系统级全局快捷键注册，请在 Windows 桌面环境使用",
    ))
}

fn load_window_states(state: &AppState) -> AppResult<Vec<WindowWorkspaceState>> {
    let conn = lock_db(state)?;
    let raw = repo::settings::get(&conn, KEY_WINDOW_STATES)?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Vec<WindowWorkspaceState>>(&s).ok())
        .unwrap_or_default())
}

fn save_window_states(state: &AppState, items: &[WindowWorkspaceState]) -> AppResult<()> {
    let conn = lock_db(state)?;
    let raw = serde_json::to_string(items)?;
    repo::settings::set(&conn, KEY_WINDOW_STATES, &raw)
}

pub fn load_global_shortcut_config(state: &AppState) -> AppResult<GlobalShortcutConfig> {
    let conn = lock_db(state)?;
    let raw = repo::settings::get(&conn, KEY_GLOBAL_SHORTCUT)?;
    let mut cfg = raw
        .and_then(|s| serde_json::from_str::<GlobalShortcutConfig>(&s).ok())
        .unwrap_or(GlobalShortcutConfig {
            enabled: false,
            chord: DEFAULT_GLOBAL_CHORD.to_owned(),
            registered: false,
            last_error: None,
        });
    if let Ok(mgr) = state.global_hotkey.lock() {
        cfg.registered = mgr.is_registered();
    }
    Ok(cfg)
}

fn save_global_shortcut_config(state: &AppState, cfg: &GlobalShortcutConfig) -> AppResult<()> {
    let conn = lock_db(state)?;
    let raw = serde_json::to_string(cfg)?;
    repo::settings::set(&conn, KEY_GLOBAL_SHORTCUT, &raw)
}

/// Clamps window bounds back into visible primary display area (e.g. after external monitor unplug).
pub fn clamp_bounds_to_safe_area(bounds: &WindowBounds, screen_w: u32, screen_h: u32) -> WindowBounds {
    reclaim_bounds_against_monitors(
        bounds,
        &[MonitorRect {
            x: 0,
            y: 0,
            width: screen_w.max(800),
            height: screen_h.max(600),
        }],
    )
}

/// Evaluates window bounds against all currently connected monitors.
/// If at least a 120×80 visible grab region intersects any connected monitor, preserves position;
/// otherwise (e.g., external display unplugged) clamps into the primary monitor (monitors[0]).
pub fn reclaim_bounds_against_monitors(
    bounds: &WindowBounds,
    monitors: &[MonitorRect],
) -> WindowBounds {
    let primary = monitors.first().copied().unwrap_or(MonitorRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    });
    let safe_w = primary.width.max(800);
    let safe_h = primary.height.max(600);
    let width = bounds.width.clamp(480, safe_w);
    let height = bounds.height.clamp(360, safe_h);

    let bx2 = bounds.x.saturating_add(width as i32);
    let by2 = bounds.y.saturating_add(height as i32);

    let visible_on_any = monitors.iter().any(|m| {
        let mx2 = m.x.saturating_add(m.width as i32);
        let my2 = m.y.saturating_add(m.height as i32);
        let overlap_w = bx2.min(mx2) - bounds.x.max(m.x);
        let overlap_h = by2.min(my2) - bounds.y.max(m.y);
        overlap_w >= 120 && overlap_h >= 80
    });

    if visible_on_any {
        return WindowBounds {
            x: bounds.x,
            y: bounds.y,
            width,
            height,
        };
    }

    let max_x = primary.x.saturating_add((safe_w - width) as i32);
    let max_y = primary.y.saturating_add((safe_h - height) as i32);
    WindowBounds {
        x: bounds.x.clamp(primary.x, max_x.max(primary.x)),
        y: bounds.y.clamp(primary.y, max_y.max(primary.y)),
        width,
        height,
    }
}

fn current_monitor_rects(app: &AppHandle) -> Vec<MonitorRect> {
    let mut rects = Vec::new();
    if let Ok(Some(primary)) = app.primary_monitor() {
        let pos = primary.position();
        let size = primary.size();
        rects.push(MonitorRect {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        });
    }
    if let Ok(all) = app.available_monitors() {
        for m in all {
            let pos = m.position();
            let size = m.size();
            let r = MonitorRect {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
            };
            if !rects.contains(&r) {
                rects.push(r);
            }
        }
    }
    if rects.is_empty() {
        rects.push(MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        });
    }
    rects
}

fn detached_window_label(conversation_id: &str) -> String {
    let sanitized: String = conversation_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!("detached-{sanitized}")
}

/// Summons the single `main` window instance, reclaiming off-screen bounds if its monitor disappeared.
pub fn summon_main_window(app: &AppHandle) -> AppResult<WindowWorkspaceState> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| AppError::not_found("主窗口实例不可用"))?;

    let pos = win.outer_position().ok();
    let size = win.outer_size().ok();
    let raw_bounds = WindowBounds {
        x: pos.map(|p| p.x).unwrap_or(0),
        y: pos.map(|p| p.y).unwrap_or(0),
        width: size.map(|s| s.width).unwrap_or(1280),
        height: size.map(|s| s.height).unwrap_or(800),
    };
    let monitors = current_monitor_rects(app);
    let safe_bounds = reclaim_bounds_against_monitors(&raw_bounds, &monitors);
    if safe_bounds != raw_bounds {
        let _ = win.set_position(PhysicalPosition::new(safe_bounds.x, safe_bounds.y));
        let _ = win.set_size(PhysicalSize::new(safe_bounds.width, safe_bounds.height));
    }

    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    let _ = app.emit("workspace-window-summoned", "main");

    Ok(WindowWorkspaceState {
        window_id: "main".to_owned(),
        view_mode: "normal".to_owned(),
        bounds: safe_bounds,
        conversation_id: None,
        revision: 1,
    })
}

/// Restores previously opted-in OS global hotkey at startup without ever enabling it unsolicited.
pub fn restore_opt_in_global_hotkey_on_startup(app: &AppHandle, state: &AppState) {
    let Ok(mut cfg) = load_global_shortcut_config(state) else {
        return;
    };
    if !cfg.enabled {
        return;
    }
    let handle = app.clone();
    let res = state
        .global_hotkey
        .lock()
        .map_err(|_| AppError::internal("全局快捷键锁异常"))
        .and_then(|mut mgr| {
            mgr.register(&cfg.chord, move || {
                let _ = summon_main_window(&handle);
            })
        });
    match res {
        Ok(()) => {
            cfg.registered = true;
            cfg.last_error = None;
        }
        Err(err) => {
            cfg.registered = false;
            cfg.last_error = Some(err.message);
        }
    }
    let _ = save_global_shortcut_config(state, &cfg);
}

#[tauri::command]
pub fn window_detach_conversation(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    view_mode: Option<String>,
    bounds: Option<WindowBounds>,
) -> AppResult<WindowWorkspaceState> {
    let conv = {
        let conn = lock_db(&state)?;
        repo::conversation::get(&conn, &conversation_id)?
    };
    let label = detached_window_label(&conversation_id);
    let monitors = current_monitor_rects(&app);
    let next_bounds = bounds.unwrap_or(WindowBounds {
        x: 96,
        y: 96,
        width: 1080,
        height: 760,
    });
    let safe_bounds = reclaim_bounds_against_monitors(&next_bounds, &monitors);
    let mode = view_mode.unwrap_or_else(|| "detached".to_owned());

    if let Some(existing_win) = app.get_webview_window(&label) {
        let _ = existing_win.unminimize();
        let _ = existing_win.show();
        let _ = existing_win.set_focus();
    } else {
        let url = WebviewUrl::App(
            format!("index.html?detachedConversationId={conversation_id}").into(),
        );
        let title = if conv.title.trim().is_empty() {
            "MuseCanvas · 独立会话窗口".to_owned()
        } else {
            format!("MuseCanvas · {}", conv.title)
        };
        let win = WebviewWindowBuilder::new(&app, &label, url)
            .title(title)
            .inner_size(safe_bounds.width as f64, safe_bounds.height as f64)
            .position(safe_bounds.x as f64, safe_bounds.y as f64)
            .min_inner_size(640.0, 480.0)
            .decorations(false)
            .resizable(true)
            .build()
            .map_err(|e| AppError::internal(format!("创建独立会话窗口失败：{e}")))?;
        let _ = win.set_focus();
    }

    let mut windows = load_window_states(&state)?;
    let entry = if let Some(existing) = windows.iter_mut().find(|w| w.window_id == label) {
        existing.view_mode = mode;
        existing.bounds = safe_bounds;
        existing.conversation_id = Some(conversation_id);
        existing.revision = existing.revision.saturating_add(1);
        existing.clone()
    } else {
        let created = WindowWorkspaceState {
            window_id: label,
            view_mode: mode,
            bounds: safe_bounds,
            conversation_id: Some(conversation_id),
            revision: 1,
        };
        windows.push(created.clone());
        created
    };
    save_window_states(&state, &windows)?;
    Ok(entry)
}

#[tauri::command]
pub fn window_reclaim_bounds(
    app: AppHandle,
    state: State<'_, AppState>,
    window_id: String,
    bounds: WindowBounds,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
) -> AppResult<WindowWorkspaceState> {
    let clamped = if let (Some(sw), Some(sh)) = (screen_width, screen_height) {
        clamp_bounds_to_safe_area(&bounds, sw, sh)
    } else {
        let monitors = current_monitor_rects(&app);
        reclaim_bounds_against_monitors(&bounds, &monitors)
    };

    if let Some(win) = app.get_webview_window(&window_id) {
        let _ = win.set_position(PhysicalPosition::new(clamped.x, clamped.y));
        let _ = win.set_size(PhysicalSize::new(clamped.width, clamped.height));
        let _ = win.unminimize();
        let _ = win.show();
    }

    let mut windows = load_window_states(&state)?;
    let updated = if let Some(existing) = windows.iter_mut().find(|w| w.window_id == window_id) {
        existing.bounds = clamped;
        existing.revision = existing.revision.saturating_add(1);
        existing.clone()
    } else {
        let created = WindowWorkspaceState {
            window_id,
            view_mode: "normal".to_owned(),
            bounds: clamped,
            conversation_id: None,
            revision: 1,
        };
        windows.push(created.clone());
        created
    };
    save_window_states(&state, &windows)?;
    Ok(updated)
}

#[tauri::command]
pub fn window_summon_main(app: AppHandle) -> AppResult<WindowWorkspaceState> {
    summon_main_window(&app)
}

#[tauri::command]
pub fn window_global_shortcut_get(state: State<'_, AppState>) -> AppResult<GlobalShortcutConfig> {
    load_global_shortcut_config(&state)
}

#[tauri::command]
pub fn window_global_shortcut_set(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    chord: String,
) -> AppResult<GlobalShortcutConfig> {
    let clean_chord = if chord.trim().is_empty() {
        DEFAULT_GLOBAL_CHORD.to_owned()
    } else {
        chord.trim().to_owned()
    };

    // Always validate syntax before mutating OS registration.
    let _ = parse_shortcut_chord(&clean_chord)?;

    let mut mgr = state
        .global_hotkey
        .lock()
        .map_err(|_| AppError::internal("全局快捷键锁异常"))?;

    if !enabled {
        mgr.unregister();
        let cfg = GlobalShortcutConfig {
            enabled: false,
            chord: clean_chord,
            registered: false,
            last_error: None,
        };
        save_global_shortcut_config(&state, &cfg)?;
        return Ok(cfg);
    }

    let handle = app.clone();
    match mgr.register(&clean_chord, move || {
        let _ = summon_main_window(&handle);
    }) {
        Ok(()) => {
            let cfg = GlobalShortcutConfig {
                enabled: true,
                chord: clean_chord,
                registered: true,
                last_error: None,
            };
            save_global_shortcut_config(&state, &cfg)?;
            Ok(cfg)
        }
        Err(err) => {
            let cfg = GlobalShortcutConfig {
                enabled: false,
                chord: clean_chord,
                registered: false,
                last_error: Some(err.message.clone()),
            };
            save_global_shortcut_config(&state, &cfg)?;
            Err(err)
        }
    }
}

#[cfg(test)]
mod a12_tests {
    use super::*;
    use crate::contract::{ErrorKind, InMemoryCredentialStore};
    use crate::db;

    fn test_state() -> AppState {
        let conn = db::open(std::path::Path::new(":memory:")).expect("in-memory db");
        AppState::new(conn, Arc::new(InMemoryCredentialStore::default()))
    }

    #[test]
    fn a12_parse_shortcut_chord_validates_modifiers_and_keys() {
        let parsed = parse_shortcut_chord("Ctrl+Alt+M").expect("valid chord");
        assert_ne!(parsed.modifiers, 0);
        assert_eq!(parsed.vk, b'M' as u32);

        let f24 = parse_shortcut_chord("Ctrl+Alt+Shift+F24").expect("valid F24 chord");
        assert_eq!(f24.vk, 0x87);

        // Modifier-only or empty chords must be rejected cleanly
        assert!(parse_shortcut_chord("").is_err());
        assert!(parse_shortcut_chord("M").is_err());
        assert!(parse_shortcut_chord("Ctrl+Alt").is_err());
    }

    #[test]
    fn a12_reclaim_bounds_recovers_offscreen_unplugged_monitor_and_preserves_attached() {
        let single_primary = vec![MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }];
        let dual_monitors = vec![
            MonitorRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            MonitorRect {
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
            },
        ];

        // While second monitor is attached, window at x=2100 stays on second monitor.
        let on_secondary = WindowBounds {
            x: 2100,
            y: 120,
            width: 1080,
            height: 760,
        };
        assert_eq!(
            reclaim_bounds_against_monitors(&on_secondary, &dual_monitors),
            on_secondary
        );

        // After unplugging second monitor, window is reclaimed safely into primary monitor.
        let reclaimed = reclaim_bounds_against_monitors(&on_secondary, &single_primary);
        assert!(reclaimed.x >= 0 && reclaimed.x + reclaimed.width as i32 <= 1920);
        assert!(reclaimed.y >= 0 && reclaimed.y + reclaimed.height as i32 <= 1080);

        // Negative left unplugged monitor also reclaimed cleanly.
        let left_offscreen = WindowBounds {
            x: -2400,
            y: -300,
            width: 1200,
            height: 800,
        };
        let reclaimed_left = reclaim_bounds_against_monitors(&left_offscreen, &single_primary);
        assert_eq!(reclaimed_left.x, 0);
        assert_eq!(reclaimed_left.y, 0);
    }

    #[test]
    fn a12_global_shortcut_default_disabled_and_persisted() {
        let state = test_state();
        let initial = load_global_shortcut_config(&state).expect("load default");
        assert!(!initial.enabled);
        assert!(!initial.registered);
        assert_eq!(initial.chord, DEFAULT_GLOBAL_CHORD);
    }

    #[cfg(windows)]
    #[test]
    fn a12_windows_register_hotkey_conflict_and_clean_unregister() {
        // Use an unobtrusive F24 combo so this real Windows OS RegisterHotKey test never disturbs user shortcuts.
        let chord = "Ctrl+Alt+Shift+F24";
        let mut mgr1 = GlobalHotkeyManager::new();
        let mut mgr2 = GlobalHotkeyManager::new();

        mgr1.register(chord, || {})
            .expect("first OS RegisterHotKey must succeed");
        assert!(mgr1.is_registered());

        // Second registration on the same chord MUST fail cleanly (ERROR_HOTKEY_ALREADY_REGISTERED).
        let conflict = mgr2.register(chord, || {});
        assert!(conflict.is_err(), "duplicate OS hotkey must fail safely");
        let err = conflict.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(
            err.message.contains("占用"),
            "expected hotkey conflict message, got: {}",
            err.message
        );
        assert!(!mgr2.is_registered());

        // Cleanly unregistering first handle releases the OS hotkey so re-registration succeeds.
        mgr1.unregister();
        assert!(!mgr1.is_registered());

        mgr2.register(chord, || {})
            .expect("OS hotkey must be re-registrable after UnregisterHotKey");
        assert!(mgr2.is_registered());
        mgr2.unregister();
        assert!(!mgr2.is_registered());
    }
}
