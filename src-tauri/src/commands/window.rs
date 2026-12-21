//! Detached window management, monitor-unplug bounds reclamation, and single-instance summon (A12).

use super::conversation::lock_db;
use crate::contract::{AppError, AppResult, WindowBounds, WindowWorkspaceState};
use crate::repo;
use crate::AppState;
use tauri::{AppHandle, Manager, State};

const KEY_WINDOW_STATES: &str = "workspace.windows.v1";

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

/// Clamps window bounds back into visible primary display area (e.g. after external monitor unplug).
pub fn clamp_bounds_to_safe_area(bounds: &WindowBounds, screen_w: u32, screen_h: u32) -> WindowBounds {
    let safe_sw = screen_w.max(800) as i32;
    let safe_sh = screen_h.max(600) as i32;
    let width = bounds.width.clamp(480, safe_sw as u32);
    let height = bounds.height.clamp(360, safe_sh as u32);
    let max_x = (safe_sw - width as i32).max(0);
    let max_y = (safe_sh - height as i32).max(0);
    WindowBounds {
        x: bounds.x.clamp(0, max_x),
        y: bounds.y.clamp(0, max_y),
        width,
        height,
    }
}

#[tauri::command]
pub fn window_detach_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
    view_mode: Option<String>,
    bounds: Option<WindowBounds>,
) -> AppResult<WindowWorkspaceState> {
    {
        let conn = lock_db(&state)?;
        repo::conversation::get(&conn, &conversation_id)?;
    }
    let mut windows = load_window_states(&state)?;
    let next_bounds = bounds.unwrap_or(WindowBounds {
        x: 80,
        y: 80,
        width: 1080,
        height: 760,
    });
    let mode = view_mode.unwrap_or_else(|| "detached".to_owned());
    let entry = WindowWorkspaceState {
        window_id: format!("detached-{}", repo::new_id()),
        view_mode: mode,
        bounds: clamp_bounds_to_safe_area(&next_bounds, 1920, 1080),
        conversation_id: Some(conversation_id),
        revision: 1,
    };
    windows.push(entry.clone());
    save_window_states(&state, &windows)?;
    Ok(entry)
}

#[tauri::command]
pub fn window_reclaim_bounds(
    state: State<'_, AppState>,
    window_id: String,
    bounds: WindowBounds,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
) -> AppResult<WindowWorkspaceState> {
    let clamped = clamp_bounds_to_safe_area(
        &bounds,
        screen_width.unwrap_or(1920),
        screen_height.unwrap_or(1080),
    );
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
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        let pos = win.outer_position().ok();
        let size = win.outer_size().ok();
        Ok(WindowWorkspaceState {
            window_id: "main".to_owned(),
            view_mode: "normal".to_owned(),
            bounds: WindowBounds {
                x: pos.map(|p| p.x).unwrap_or(0),
                y: pos.map(|p| p.y).unwrap_or(0),
                width: size.map(|s| s.width).unwrap_or(1280),
                height: size.map(|s| s.height).unwrap_or(800),
            },
            conversation_id: None,
            revision: 1,
        })
    } else {
        Err(AppError::not_found("主窗口实例不可用"))
    }
}
