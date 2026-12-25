//! Detached native window management, monitor-unplug bounds reclamation,
//! and single-instance summon (A12).

use super::conversation::lock_db;
use crate::contract::{AppError, AppResult, WindowBounds, WindowWorkspaceState};
use crate::repo;
use crate::AppState;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl,
    WebviewWindowBuilder,
};

const KEY_WINDOW_STATES: &str = "workspace.windows.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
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

#[cfg(test)]
mod a12_tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::db;
    use std::sync::Arc;

    fn test_state() -> AppState {
        let conn = db::open(std::path::Path::new(":memory:")).expect("in-memory db");
        AppState::new(conn, Arc::new(InMemoryCredentialStore::default()))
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
    fn a12_window_states_roundtrip_and_corrupt_json_falls_back_empty() {
        let state = test_state();
        assert!(load_window_states(&state).unwrap().is_empty());

        let items = vec![WindowWorkspaceState {
            window_id: "main".into(),
            view_mode: "normal".into(),
            bounds: WindowBounds {
                x: 10,
                y: 20,
                width: 1280,
                height: 800,
            },
            conversation_id: Some("conv-1".into()),
            revision: 3,
        }];
        save_window_states(&state, &items).unwrap();
        assert_eq!(load_window_states(&state).unwrap(), items);

        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_WINDOW_STATES, "not json").unwrap();
        }
        assert!(load_window_states(&state).unwrap().is_empty());
    }

    #[test]
    fn a12_clamp_bounds_to_safe_area_handles_minimums_and_offscreen() {
        let tiny = WindowBounds {
            x: 10,
            y: 10,
            width: 100,
            height: 100,
        };
        assert_eq!(
            clamp_bounds_to_safe_area(&tiny, 1280, 720),
            WindowBounds {
                x: 10,
                y: 10,
                width: 480,
                height: 360,
            }
        );

        let huge = WindowBounds {
            x: 500,
            y: 400,
            width: 4000,
            height: 3000,
        };
        assert_eq!(
            clamp_bounds_to_safe_area(&huge, 1280, 720),
            WindowBounds {
                x: 500,
                y: 400,
                width: 1280,
                height: 720,
            }
        );

        // Screen dimensions below the 800x600 floor still use the floor as the safe area.
        let too_big = WindowBounds {
            x: 5000,
            y: 5000,
            width: 2000,
            height: 1500,
        };
        let clamped = clamp_bounds_to_safe_area(&too_big, 640, 480);
        assert_eq!(clamped.width, 800);
        assert_eq!(clamped.height, 600);
        assert_eq!(clamped.x, 0);
        assert_eq!(clamped.y, 0);
    }

    #[test]
    fn a12_reclaim_bounds_handles_empty_monitors_size_clamps_and_primary_offset() {
        let bounds = WindowBounds {
            x: 3000,
            y: 2000,
            width: 1080,
            height: 760,
        };
        let reclaimed = reclaim_bounds_against_monitors(&bounds, &[]);
        assert_eq!(
            reclaimed,
            WindowBounds {
                x: 840,
                y: 320,
                width: 1080,
                height: 760,
            }
        );

        // Too-small dimensions clamp upward while a visible position is preserved.
        let small = WindowBounds {
            x: 100,
            y: 100,
            width: 100,
            height: 100,
        };
        let preserved = reclaim_bounds_against_monitors(
            &small,
            &[MonitorRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }],
        );
        assert_eq!(preserved.x, 100);
        assert_eq!(preserved.y, 100);
        assert_eq!(preserved.width, 480);
        assert_eq!(preserved.height, 360);

        // A monitor with a non-zero origin reclaims into that monitor's safe area.
        let offset_monitor = MonitorRect {
            x: 1000,
            y: 500,
            width: 1600,
            height: 900,
        };
        let off = WindowBounds {
            x: -5000,
            y: -5000,
            width: 2000,
            height: 1200,
        };
        let reclaimed_offset = reclaim_bounds_against_monitors(&off, &[offset_monitor]);
        assert_eq!(reclaimed_offset.x, 1000);
        assert_eq!(reclaimed_offset.y, 500);
        assert_eq!(reclaimed_offset.width, 1600);
        assert_eq!(reclaimed_offset.height, 900);

        // Tiny partial overlap under the 120x80 grab threshold is reclaimed.
        let barely = WindowBounds {
            x: 1900,
            y: 1060,
            width: 1080,
            height: 760,
        };
        let reclaimed_barely = reclaim_bounds_against_monitors(
            &barely,
            &[MonitorRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }],
        );
        assert_eq!(reclaimed_barely.x, 840);
        assert_eq!(reclaimed_barely.y, 320);
    }

    #[test]
    fn a12_detached_window_label_sanitizes_unsafe_characters() {
        assert_eq!(
            detached_window_label("conv-123_abc"),
            "detached-conv-123_abc"
        );
        assert_eq!(
            detached_window_label("a b/c?d"),
            "detached-a_b_c_d"
        );
    }
}
