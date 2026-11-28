use crate::models::{AppData, AppSettings, DockEdge, PanelStyle};
use crate::platform;
use crate::storage;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

/// Shared runtime state protected by a lightweight mutex.
pub struct DockState {
    pub data: AppData,
    pub app_data_dir: PathBuf,
    pub is_visible: bool,
    pub is_fullscreen: bool,
    pub settings_open: bool,
    pub is_dragging: bool,
    /// Current docked window rectangle in physical pixels: (x, y, w, h)
    pub window_rect_phys: (f64, f64, f64, f64),
    /// Primary monitor bounds in physical pixels: (x, y, w, h)
    pub primary_rect_phys: (i32, i32, i32, i32),
    pub scale_factor: f64,
    pub self_hwnd: Option<isize>,
}

pub type SharedDockState = Arc<Mutex<DockState>>;

/// Compute compact logical window size + anchored physical position on the primary monitor.
pub fn compute_window_geometry(
    settings: &AppSettings,
    settings_open: bool,
    primary_rect_phys: (i32, i32, i32, i32),
    scale: f64,
) -> (LogicalSize<f64>, PhysicalPosition<i32>) {
    let (px, py, pw, ph) = primary_rect_phys;
    let max_logical_w = (pw as f64 / scale) * 0.88;
    let max_logical_h = (ph as f64 / scale) * 0.88;

    let cell_w = 56.0_f64;
    let cell_h = 56.0_f64;
    let gap = 8.0_f64;
    let inner_pad_x = 24.0_f64;
    let inner_pad_y = 20.0_f64;
    let toolbar_h = 26.0_f64;
    // Extra transparent padding around panel so floating gap & drop-shadow never clip
    let outer_pad = match settings.style {
        PanelStyle::Glass => 18.0_f64,
        PanelStyle::Pill => 28.0_f64,
    };

    let cols = settings.cols as f64;
    let rows = settings.rows as f64;

    let mut win_w = cols * cell_w + (cols - 1.0).max(0.0) * gap + inner_pad_x + outer_pad * 2.0;
    let mut win_h =
        rows * cell_h + (rows - 1.0).max(0.0) * gap + inner_pad_y + toolbar_h + outer_pad * 2.0;

    if settings_open {
        win_w = win_w.max(410.0);
        win_h = win_h.max(380.0);
    }

    win_w = win_w.clamp(140.0, max_logical_w);
    win_h = win_h.clamp(100.0, max_logical_h);

    let win_w_phys = (win_w * scale).round() as i32;
    let win_h_phys = (win_h * scale).round() as i32;
    let ratio = settings.edge_offset_ratio.clamp(0.05, 0.95);

    let (x, y) = match settings.edge {
        DockEdge::Left => {
            let y_range = (ph - win_h_phys).max(0) as f64;
            (px, py + (y_range * ratio).round() as i32)
        }
        DockEdge::Right => {
            let y_range = (ph - win_h_phys).max(0) as f64;
            (px + pw - win_w_phys, py + (y_range * ratio).round() as i32)
        }
        DockEdge::Top => {
            let x_range = (pw - win_w_phys).max(0) as f64;
            (px + (x_range * ratio).round() as i32, py)
        }
        DockEdge::Bottom => {
            let x_range = (pw - win_w_phys).max(0) as f64;
            (px + (x_range * ratio).round() as i32, py + ph - win_h_phys)
        }
    };

    (LogicalSize::new(win_w, win_h), PhysicalPosition::new(x, y))
}

/// Apply current docked size & position to the main window (anchored to primary monitor).
pub fn apply_dock_layout(window: &WebviewWindow, shared: &SharedDockState) {
    let monitor = match window.primary_monitor() {
        Ok(Some(m)) => m,
        _ => return,
    };

    let m_pos = monitor.position();
    let m_size = monitor.size();
    let scale = monitor.scale_factor();
    let primary_rect = (m_pos.x, m_pos.y, m_size.width as i32, m_size.height as i32);

    let (size, pos) = {
        let mut guard = shared.lock().unwrap();
        guard.primary_rect_phys = primary_rect;
        guard.scale_factor = scale;
        let (s, p) = compute_window_geometry(
            &guard.data.settings,
            guard.settings_open,
            primary_rect,
            scale,
        );
        guard.window_rect_phys = (
            p.x as f64,
            p.y as f64,
            s.width * scale,
            s.height * scale,
        );
        (s, p)
    };

    let _ = window.set_size(size);
    let _ = window.set_position(pos);
}

/// Snap the window to the nearest of the 4 edges on the primary monitor after user drag.
pub fn snap_to_nearest_edge(window: &WebviewWindow, shared: &SharedDockState) -> AppSettings {
    let (primary_rect, scale) = {
        let guard = shared.lock().unwrap();
        (guard.primary_rect_phys, guard.scale_factor)
    };
    let (px, py, pw, ph) = primary_rect;

    if let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) {
        let cx = pos.x as f64 + size.width as f64 * 0.5;
        let cy = pos.y as f64 + size.height as f64 * 0.5;

        let d_left = (cx - px as f64).abs();
        let d_right = ((px + pw) as f64 - cx).abs();
        let d_top = (cy - py as f64).abs();
        let d_bottom = ((py + ph) as f64 - cy).abs();

        let min_d = d_left.min(d_right).min(d_top).min(d_bottom);
        let new_edge = if (min_d - d_left).abs() < 1.0 {
            DockEdge::Left
        } else if (min_d - d_right).abs() < 1.0 {
            DockEdge::Right
        } else if (min_d - d_top).abs() < 1.0 {
            DockEdge::Top
        } else {
            DockEdge::Bottom
        };

        let new_ratio = match new_edge {
            DockEdge::Left | DockEdge::Right => {
                ((cy - py as f64) / (ph as f64).max(1.0)).clamp(0.05, 0.95)
            }
            DockEdge::Top | DockEdge::Bottom => {
                ((cx - px as f64) / (pw as f64).max(1.0)).clamp(0.05, 0.95)
            }
        };

        let _ = scale;
        {
            let mut guard = shared.lock().unwrap();
            guard.data.settings.edge = new_edge;
            guard.data.settings.edge_offset_ratio = new_ratio;
            guard.is_dragging = false;
            let _ = storage::save_data(&guard.app_data_dir, &guard.data);
        }
    }

    apply_dock_layout(window, shared);

    let settings = {
        let guard = shared.lock().unwrap();
        guard.data.settings.clone()
    };
    let _ = window.emit("settings-updated", &settings);
    settings
}

/// Adaptive low-overhead monitor loop for:
/// 1. Fullscreen detection (completely hide window when fullscreen, restore when exiting)
/// 2. Primary-monitor edge hotzone hover detection (with debounce)
/// 3. Smooth leave-to-hide detection (paused while dragging or settings open)
pub fn start_monitor_loop(app: AppHandle, shared: SharedDockState) {
    thread::spawn(move || {
        let mut hover_enter_since: Option<Instant> = None;
        let mut hover_leave_since: Option<Instant> = None;
        let mut pending_ignore_at: Option<Instant> = None;

        loop {
            let Some(window) = app.get_webview_window("main") else {
                thread::sleep(Duration::from_millis(200));
                continue;
            };

            let (
                settings,
                is_visible,
                was_fullscreen,
                settings_open,
                is_dragging,
                win_rect,
                primary_rect,
                scale,
                self_hwnd,
            ) = {
                let g = shared.lock().unwrap();
                (
                    g.data.settings.clone(),
                    g.is_visible,
                    g.is_fullscreen,
                    g.settings_open,
                    g.is_dragging,
                    g.window_rect_phys,
                    g.primary_rect_phys,
                    g.scale_factor,
                    g.self_hwnd,
                )
            };

            // ----------------------------------------------------------------
            // 1. Fullscreen check (primary monitor)
            // ----------------------------------------------------------------
            let (px, py, pw, ph) = primary_rect;
            #[cfg(target_os = "macos")]
            let fs_w = (pw as f64 / scale).round() as i32;
            #[cfg(target_os = "macos")]
            let fs_h = (ph as f64 / scale).round() as i32;
            #[cfg(not(target_os = "macos"))]
            let (fs_w, fs_h) = (pw, ph);

            let now_fullscreen = if settings.hide_in_fullscreen {
                platform::is_primary_fullscreen(px, py, fs_w, fs_h, self_hwnd)
            } else {
                false
            };

            if now_fullscreen != was_fullscreen {
                {
                    let mut g = shared.lock().unwrap();
                    g.is_fullscreen = now_fullscreen;
                    if now_fullscreen {
                        g.is_visible = false;
                    }
                }
                if now_fullscreen {
                    hover_enter_since = None;
                    hover_leave_since = None;
                    pending_ignore_at = None;
                    let _ = window.emit("dock-visibility", false);
                    let _ = window.hide();
                } else {
                    let _ = window.show();
                    if settings.auto_hide {
                        let _ = window.set_ignore_cursor_events(true);
                    } else {
                        {
                            let mut g = shared.lock().unwrap();
                            g.is_visible = true;
                        }
                        let _ = window.set_ignore_cursor_events(false);
                        let _ = window.emit("dock-visibility", true);
                    }
                }
                let _ = window.emit("fullscreen-changed", now_fullscreen);
            }

            if now_fullscreen {
                thread::sleep(Duration::from_millis(300));
                continue;
            }

            // Apply delayed click-through after slide-out animation finishes
            if let Some(at) = pending_ignore_at {
                if Instant::now() >= at {
                    pending_ignore_at = None;
                    if !is_visible && settings.auto_hide {
                        let _ = window.set_ignore_cursor_events(true);
                    }
                }
            }

            // If auto_hide is disabled, ensure panel stays visible and interactive
            if !settings.auto_hide {
                if !is_visible {
                    {
                        let mut g = shared.lock().unwrap();
                        g.is_visible = true;
                    }
                    let _ = window.set_ignore_cursor_events(false);
                    let _ = window.emit("dock-visibility", true);
                }
                thread::sleep(Duration::from_millis(120));
                continue;
            }

            // ----------------------------------------------------------------
            // 2. Cursor hotzone & leave detection (primary monitor only)
            // ----------------------------------------------------------------
            let primary_h_logical = ph as f64 / scale;
            if let Some((cx, cy)) = platform::get_cursor_pos(primary_h_logical, scale) {
                let on_primary = cx >= px as f64
                    && cx <= (px + pw) as f64
                    && cy >= py as f64
                    && cy <= (py + ph) as f64;

                let (wx, wy, ww, wh) = win_rect;
                let hot_thickness = (6.0 * scale).max(4.0);
                let pad = 8.0 * scale;

                if !is_visible {
                    let in_hotzone = on_primary
                        && match settings.edge {
                            DockEdge::Left => {
                                cx <= px as f64 + hot_thickness
                                    && cy >= wy - pad
                                    && cy <= wy + wh + pad
                            }
                            DockEdge::Right => {
                                cx >= (px + pw) as f64 - hot_thickness
                                    && cy >= wy - pad
                                    && cy <= wy + wh + pad
                            }
                            DockEdge::Top => {
                                cy <= py as f64 + hot_thickness
                                    && cx >= wx - pad
                                    && cx <= wx + ww + pad
                            }
                            DockEdge::Bottom => {
                                cy >= (py + ph) as f64 - hot_thickness
                                    && cx >= wx - pad
                                    && cx <= wx + ww + pad
                            }
                        };

                    if in_hotzone {
                        let since = hover_enter_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_millis(settings.hover_delay_ms) {
                            hover_enter_since = None;
                            hover_leave_since = None;
                            pending_ignore_at = None;
                            {
                                let mut g = shared.lock().unwrap();
                                g.is_visible = true;
                            }
                            let _ = window.set_ignore_cursor_events(false);
                            let _ = window.emit("dock-visibility", true);
                        }
                    } else {
                        hover_enter_since = None;
                    }
                } else if !settings_open && !is_dragging {
                    let margin = 10.0 * scale;
                    let inside_panel = cx >= wx - margin
                        && cx <= wx + ww + margin
                        && cy >= wy - margin
                        && cy <= wy + wh + margin;

                    if !inside_panel {
                        let since = hover_leave_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_millis(260) {
                            hover_leave_since = None;
                            {
                                let mut g = shared.lock().unwrap();
                                g.is_visible = false;
                            }
                            let _ = window.emit("dock-visibility", false);
                            // Wait for 200ms CSS slide-out transition before enabling click-through
                            pending_ignore_at = Some(Instant::now() + Duration::from_millis(220));
                        }
                    } else {
                        hover_leave_since = None;
                    }
                }
            }

            let sleep_ms = if is_visible { 40 } else { 60 };
            thread::sleep(Duration::from_millis(sleep_ms));
        }
    });
}
