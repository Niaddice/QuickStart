use crate::models::{AppData, AppSettings, DockEdge, PanelStyle};
use crate::platform;
use crate::storage;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

/// Active custom drag session (tracks grab offset & square drag canvas so the panel
/// can rotate smoothly 90deg around the mouse grab point without window clipping).
#[derive(Clone, Copy)]
pub struct DragSession {
    pub origin_edge: DockEdge,
    pub panel_main_phys: f64,
    pub panel_cross_phys: f64,
    pub canvas_side_logical: f64,
    pub canvas_side_phys: f64,
    /// Cursor offset from panel center at drag start (physical pixels)
    pub grab_dx_phys: f64,
    pub grab_dy_phys: f64,
    /// Latest panel center in physical screen coordinates
    pub cur_cx_phys: f64,
    pub cur_cy_phys: f64,
    /// Currently previewed rotated edge (with enter/exit hysteresis)
    pub preview_edge: Option<DockEdge>,
}

/// Shared runtime state protected by a lightweight mutex.
pub struct DockState {
    pub data: AppData,
    pub app_data_dir: PathBuf,
    pub is_visible: bool,
    pub is_fullscreen: bool,
    pub settings_open: bool,
    pub settings_opened_at: Option<Instant>,
    /// Visible settings card rectangle in physical pixels: (x, y, w, h)
    pub settings_rect_phys: (f64, f64, f64, f64),
    pub is_dragging: bool,
    pub drag_session: Option<DragSession>,
    pub is_file_dragging: bool,
    pub menu_open: bool,
    pub menu_opened_at: Option<Instant>,
    /// Visible styled context-menu card rectangle in physical pixels: (x, y, w, h)
    pub menu_rect_phys: (f64, f64, f64, f64),
    /// Last position reported by native WindowEvent::Moved (avoids polling window.outer_position())
    pub last_moved_pos: Option<(i32, i32)>,
    /// Current docked window rectangle in physical pixels: (x, y, w, h)
    pub window_rect_phys: (f64, f64, f64, f64),
    /// Primary monitor bounds in physical pixels: (x, y, w, h)
    pub primary_rect_phys: (i32, i32, i32, i32),
    pub scale_factor: f64,
    pub self_hwnd: Option<isize>,
}

pub type SharedDockState = Arc<Mutex<DockState>>;

/// Compute compact logical window size + anchored physical position for the main dock window.
/// Note: Settings uses its own dedicated pre-created window so opening/closing settings NEVER
/// resizes or moves the main dock window (0px movement, 0-frame WebKit resize flicker).
pub fn compute_window_geometry(
    settings: &AppSettings,
    item_count: usize,
    primary_rect_phys: (i32, i32, i32, i32),
    scale: f64,
) -> (LogicalSize<f64>, PhysicalPosition<i32>) {
    let (px, py, pw, ph) = primary_rect_phys;
    let max_logical_w = (pw as f64 / scale) * 0.88;
    let max_logical_h = (ph as f64 / scale) * 0.88;

    let is_vertical = matches!(settings.edge, DockEdge::Left | DockEdge::Right);

    let item_size = 40.0_f64;
    let (gap, panel_pad, edge_gap) = match settings.style {
        PanelStyle::Glass => (8.0_f64, 8.0_f64, 0.0_f64),
        PanelStyle::Pill => (6.0_f64, 6.0_f64, 8.0_f64),
    };

    let per_line = (settings.cols as usize).max(1);
    let max_lines = (settings.rows as usize).max(1);

    let main_slots = if item_count == 0 {
        0
    } else {
        item_count.min(per_line)
    };
    let cross_lines = if item_count == 0 {
        1
    } else {
        ((item_count + per_line - 1) / per_line).min(max_lines)
    };

    let items_span = if main_slots > 0 {
        main_slots as f64 * item_size + (main_slots.saturating_sub(1) as f64) * gap + gap
    } else {
        0.0
    };
    let divider_span = if matches!(settings.style, PanelStyle::Glass) && main_slots > 0 {
        1.0 + gap
    } else {
        0.0
    };
    let controls_span = 12.0 + gap + 32.0 + gap + 24.0;
    let panel_main = panel_pad * 2.0 + items_span + divider_span + controls_span;
    let panel_cross =
        panel_pad * 2.0 + cross_lines as f64 * item_size + (cross_lines.saturating_sub(1) as f64) * gap;

    let shadow_pad = 24.0_f64;
    let tooltip_pad = if is_vertical { 136.0_f64 } else { 44.0_f64 };

    let (win_w, win_h) = if is_vertical {
        (
            (panel_cross + edge_gap + tooltip_pad).clamp(76.0, max_logical_w),
            (panel_main + shadow_pad * 2.0).clamp(76.0, max_logical_h),
        )
    } else {
        (
            (panel_main + shadow_pad * 2.0).clamp(76.0, max_logical_w),
            (panel_cross + edge_gap + tooltip_pad).clamp(76.0, max_logical_h),
        )
    };

    let win_w_phys = (win_w * scale).round() as i32;
    let win_h_phys = (win_h * scale).round() as i32;
    let ratio = settings.edge_offset_ratio.clamp(0.02, 0.98);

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

/// Position the dedicated pre-created `settings` window right beside the visible dock capsule:
/// - Left edge  -> attached on the RIGHT of dock
/// - Right edge -> attached on the LEFT of dock
/// - Top edge   -> attached BELOW dock
pub fn position_settings_window(settings_win: &WebviewWindow, shared: &SharedDockState) {
    let (settings, item_count, win_rect, primary_rect, scale) = {
        let g = shared.lock().unwrap();
        (
            g.data.settings.clone(),
            g.data.items.len(),
            g.window_rect_phys,
            g.primary_rect_phys,
            g.scale_factor,
        )
    };
    let (px, py, pw, ph) = primary_rect;
    let (wx, wy, ww, wh) = win_rect;

    let item_size = 40.0_f64;
    let (gap, panel_pad, edge_gap) = match settings.style {
        PanelStyle::Glass => (8.0_f64, 8.0_f64, 0.0_f64),
        PanelStyle::Pill => (6.0_f64, 6.0_f64, 8.0_f64),
    };
    let per_line = (settings.cols as usize).max(1);
    let max_lines = (settings.rows as usize).max(1);
    let cross_lines = if item_count == 0 {
        1
    } else {
        ((item_count + per_line - 1) / per_line).min(max_lines)
    };
    let panel_cross =
        panel_pad * 2.0 + cross_lines as f64 * item_size + (cross_lines.saturating_sub(1) as f64) * gap;
    let panel_footprint_phys = (panel_cross + edge_gap) * scale;

    // Settings window logical size is fixed 384x348 with 20px transparent shadow pad around the 344x308 card
    let sw_logical = 384.0_f64;
    let sh_logical = 348.0_f64;
    let sw_phys = sw_logical * scale;
    let sh_phys = sh_logical * scale;
    let card_pad_phys = 20.0 * scale;
    let attach_gap_phys = 10.0 * scale;

    let (sx, sy) = match settings.edge {
        DockEdge::Right => {
            let dock_left_phys = (px + pw) as f64 - panel_footprint_phys;
            let x = dock_left_phys - attach_gap_phys - sw_phys + card_pad_phys;
            let dock_cy = wy + wh * 0.5;
            let y = (dock_cy - sh_phys * 0.5).clamp(py as f64, (py + ph) as f64 - sh_phys);
            (x, y)
        }
        DockEdge::Left => {
            let dock_right_phys = px as f64 + panel_footprint_phys;
            let x = dock_right_phys + attach_gap_phys - card_pad_phys;
            let dock_cy = wy + wh * 0.5;
            let y = (dock_cy - sh_phys * 0.5).clamp(py as f64, (py + ph) as f64 - sh_phys);
            (x, y)
        }
        DockEdge::Top | DockEdge::Bottom => {
            let dock_bottom_phys = wy + panel_footprint_phys;
            let y = dock_bottom_phys + attach_gap_phys - card_pad_phys;
            let dock_cx = wx + ww * 0.5;
            let x = (dock_cx - sw_phys * 0.5).clamp(px as f64, (px + pw) as f64 - sw_phys);
            (x, y)
        }
    };

    let pos = PhysicalPosition::new(sx.round() as i32, sy.round() as i32);
    let size = LogicalSize::new(sw_logical, sh_logical);

    // Record exact visible settings card bounds (excluding 20px transparent shadow pad)
    {
        let mut g = shared.lock().unwrap();
        g.settings_rect_phys = (
            sx + card_pad_phys,
            sy + card_pad_phys,
            sw_phys - card_pad_phys * 2.0,
            sh_phys - card_pad_phys * 2.0,
        );
    }

    #[cfg(target_os = "macos")]
    {
        if !set_window_frame_atomic(settings_win, size, pos, primary_rect.3, scale) {
            let _ = settings_win.set_position(pos);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = settings_win.set_size(size);
        let _ = settings_win.set_position(pos);
    }
}

/// Position the dedicated pre-created `context-menu` window right beside the cursor,
/// clamped cleanly inside the primary monitor bounds.
pub fn position_context_menu_window(
    menu_win: &WebviewWindow,
    cursor_x_phys: f64,
    cursor_y_phys: f64,
    shared: &SharedDockState,
) {
    let (settings, primary_rect, scale) = {
        let g = shared.lock().unwrap();
        (g.data.settings.clone(), g.primary_rect_phys, g.scale_factor)
    };
    let (px, py, pw, ph) = primary_rect;

    let mw_logical = 156.0_f64;
    let mh_logical = 152.0_f64;
    let mw_phys = mw_logical * scale;
    let mh_phys = mh_logical * scale;
    let pad_phys = 14.0 * scale;
    let offset_phys = 8.0 * scale;

    let raw_x = match settings.edge {
        DockEdge::Right => cursor_x_phys - mw_phys + pad_phys - offset_phys,
        DockEdge::Left => cursor_x_phys - pad_phys + offset_phys,
        DockEdge::Top | DockEdge::Bottom => cursor_x_phys - mw_phys * 0.5,
    };
    let raw_y = match settings.edge {
        DockEdge::Top => cursor_y_phys - pad_phys + offset_phys,
        _ => cursor_y_phys - mh_phys * 0.35,
    };

    let mx = raw_x.clamp(px as f64, (px + pw) as f64 - mw_phys);
    let my = raw_y.clamp(py as f64, (py + ph) as f64 - mh_phys);

    {
        let mut g = shared.lock().unwrap();
        g.menu_rect_phys = (
            mx + pad_phys,
            my + pad_phys,
            mw_phys - pad_phys * 2.0,
            mh_phys - pad_phys * 2.0,
        );
    }

    let pos = PhysicalPosition::new(mx.round() as i32, my.round() as i32);
    let size = LogicalSize::new(mw_logical, mh_logical);

    #[cfg(target_os = "macos")]
    {
        if !set_window_frame_atomic(menu_win, size, pos, primary_rect.3, scale) {
            let _ = menu_win.set_position(pos);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = menu_win.set_size(size);
        let _ = menu_win.set_position(pos);
    }
}

#[cfg(target_os = "macos")]
pub fn configure_macos_overlay_window(window: &WebviewWindow, level: isize) {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    let Ok(ns_win_ptr) = window.ns_window() else {
        return;
    };
    let ptr_addr = ns_win_ptr as usize;

    let apply_fn = move || unsafe {
        let ns_win = ptr_addr as *mut AnyObject;
        if !ns_win.is_null() {
            let _: () = msg_send![ns_win, setLevel: level];
            let _: () = msg_send![ns_win, setHidesOnDeactivate: Bool::NO];
            let _: () = msg_send![ns_win, setAcceptsMouseMovedEvents: Bool::YES];
            // CanJoinAllSpaces (1) | Stationary (16) | IgnoresCycle (64) | FullScreenAuxiliary (256)
            let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
            let _: () = msg_send![ns_win, setCollectionBehavior: behavior];
        }
    };

    let is_main = unsafe {
        AnyClass::get("NSThread")
            .map(|cls| {
                let b: Bool = msg_send![cls, isMainThread];
                b.as_bool()
            })
            .unwrap_or(false)
    };

    if is_main {
        apply_fn();
    } else {
        let _ = window.run_on_main_thread(apply_fn);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn configure_macos_overlay_window(_window: &WebviewWindow, _level: isize) {}

#[cfg(target_os = "macos")]
pub fn bring_window_to_front_regardless(window: &WebviewWindow, level: isize) {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    let Ok(ns_win_ptr) = window.ns_window() else {
        return;
    };
    let ptr_addr = ns_win_ptr as usize;

    let apply_fn = move || unsafe {
        let ns_win = ptr_addr as *mut AnyObject;
        if !ns_win.is_null() {
            let _: () = msg_send![ns_win, setIgnoresMouseEvents: Bool::NO];
            let _: () = msg_send![ns_win, setAcceptsMouseMovedEvents: Bool::YES];
            let _: () = msg_send![ns_win, setLevel: level];
            let _: () = msg_send![ns_win, setHidesOnDeactivate: Bool::NO];
            let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
            let _: () = msg_send![ns_win, setCollectionBehavior: behavior];
            let _: () = msg_send![ns_win, orderFrontRegardless];
        }
    };

    let is_main = unsafe {
        AnyClass::get("NSThread")
            .map(|cls| {
                let b: Bool = msg_send![cls, isMainThread];
                b.as_bool()
            })
            .unwrap_or(false)
    };

    if is_main {
        apply_fn();
    } else {
        let _ = window.run_on_main_thread(apply_fn);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn bring_window_to_front_regardless(window: &WebviewWindow, _level: isize) {
    let _ = window.set_always_on_top(true);
}

/// Ultra-fast async window move for 120Hz dragging on macOS:
/// uses `setFrameOrigin:` without `display:YES` and without blocking the worker thread,
/// so WindowServer composites the move purely on the GPU with zero WebView redraw jitter.
#[cfg(target_os = "macos")]
fn set_window_origin_fast(
    window: &WebviewWindow,
    x_logical: f64,
    y_logical: f64,
    win_h_logical: f64,
    primary_h_phys: i32,
    scale: f64,
) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSPoint;

    let screen_h_logical = primary_h_phys as f64 / scale;
    // Align to Retina physical pixels for crisp rendering without subpixel shimmer
    let lx = (x_logical * scale).round() / scale;
    let ly = (y_logical * scale).round() / scale;
    let cocoa_y = screen_h_logical - ly - win_h_logical;
    let origin = NSPoint::new(lx, cocoa_y);

    let Ok(ns_win_ptr) = window.ns_window() else {
        return;
    };
    let ptr_addr = ns_win_ptr as usize;

    let _ = window.run_on_main_thread(move || unsafe {
        let ns_win = ptr_addr as *mut AnyObject;
        if !ns_win.is_null() {
            let _: () = msg_send![ns_win, setFrameOrigin: origin];
        }
    });
}

#[cfg(target_os = "macos")]
fn set_window_frame_atomic(
    window: &WebviewWindow,
    size: LogicalSize<f64>,
    pos: PhysicalPosition<i32>,
    primary_h_phys: i32,
    scale: f64,
) -> bool {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let screen_h_logical = primary_h_phys as f64 / scale;
    let lx = pos.x as f64 / scale;
    let ly = pos.y as f64 / scale;
    let lw = size.width;
    let lh = size.height;
    let cocoa_y = screen_h_logical - ly - lh;
    let frame = NSRect::new(NSPoint::new(lx, cocoa_y), NSSize::new(lw, lh));

    let Ok(ns_win_ptr) = window.ns_window() else {
        return false;
    };
    let ptr_addr = ns_win_ptr as usize;

    let apply_fn = move || unsafe {
        let ns_win = ptr_addr as *mut AnyObject;
        if !ns_win.is_null() {
            let _: () = msg_send![ns_win, setFrame: frame, display: Bool::YES, animate: Bool::NO];
        }
    };

    let is_main = unsafe {
        AnyClass::get("NSThread")
            .map(|cls| {
                let b: Bool = msg_send![cls, isMainThread];
                b.as_bool()
            })
            .unwrap_or(false)
    };

    if is_main {
        apply_fn();
        true
    } else {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        if window
            .run_on_main_thread(move || {
                apply_fn();
                let _ = tx.send(());
            })
            .is_ok()
        {
            let _ = rx.recv_timeout(Duration::from_millis(250));
            true
        } else {
            false
        }
    }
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
            guard.data.items.len(),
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

    #[cfg(target_os = "macos")]
    {
        if !set_window_frame_atomic(window, size, pos, primary_rect.3, scale) {
            let _ = window.set_size(size);
            let _ = window.set_position(pos);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window.set_size(size);
        let _ = window.set_position(pos);
    }

    // Read back actual OS-clamped outer_position/size (e.g. macOS menu bar on Top edge)
    // so hotzone & leave detection always match the real visible window rect.
    if let (Ok(actual_pos), Ok(actual_size)) = (window.outer_position(), window.outer_size()) {
        let mut guard = shared.lock().unwrap();
        guard.window_rect_phys = (
            actual_pos.x as f64,
            actual_pos.y as f64,
            actual_size.width as f64,
            actual_size.height as f64,
        );
        guard.last_moved_pos = None;
    } else {
        let mut guard = shared.lock().unwrap();
        guard.last_moved_pos = None;
    }
}

/// Helper: compute visible `.dock-panel` logical dimensions `(panel_main, panel_cross, edge_gap)`.
fn compute_panel_dimensions(settings: &AppSettings, item_count: usize) -> (f64, f64, f64) {
    let item_size = 40.0_f64;
    let (gap, panel_pad, edge_gap) = match settings.style {
        PanelStyle::Glass => (8.0_f64, 8.0_f64, 0.0_f64),
        PanelStyle::Pill => (6.0_f64, 6.0_f64, 8.0_f64),
    };
    let per_line = (settings.cols as usize).max(1);
    let max_lines = (settings.rows as usize).max(1);
    let main_slots = if item_count == 0 {
        0
    } else {
        item_count.min(per_line)
    };
    let cross_lines = if item_count == 0 {
        1
    } else {
        ((item_count + per_line - 1) / per_line).min(max_lines)
    };
    let items_span = if main_slots > 0 {
        main_slots as f64 * item_size + (main_slots.saturating_sub(1) as f64) * gap + gap
    } else {
        0.0
    };
    let divider_span = if matches!(settings.style, PanelStyle::Glass) && main_slots > 0 {
        1.0 + gap
    } else {
        0.0
    };
    let controls_span = 12.0 + gap + 32.0 + gap + 24.0;
    let panel_main = panel_pad * 2.0 + items_span + divider_span + controls_span;
    let panel_cross =
        panel_pad * 2.0 + cross_lines as f64 * item_size + (cross_lines.saturating_sub(1) as f64) * gap;
    (panel_main, panel_cross, edge_gap)
}

/// Begin a custom 60Hz drag session: expands the transparent window into a square canvas
/// centered on the panel's exact current screen position (0px jump) so it can freely rotate
/// 90deg around the mouse grab point when approaching perpendicular edges.
pub fn begin_custom_drag(window: &WebviewWindow, shared: &SharedDockState) {
    let (settings, item_count, win_rect, primary_rect, scale) = {
        let g = shared.lock().unwrap();
        (
            g.data.settings.clone(),
            g.data.items.len(),
            g.window_rect_phys,
            g.primary_rect_phys,
            g.scale_factor,
        )
    };
    let (px, py, pw, ph) = primary_rect;
    let (wx, wy, ww, wh) = win_rect;
    let (panel_main, panel_cross, edge_gap) = compute_panel_dimensions(&settings, item_count);

    // Exact visible panel center in physical screen coordinates before dragging
    let (panel_cx, panel_cy) = match settings.edge {
        DockEdge::Right => (
            (px + pw) as f64 - (edge_gap + panel_cross * 0.5) * scale,
            wy + wh * 0.5,
        ),
        DockEdge::Left => (
            px as f64 + (edge_gap + panel_cross * 0.5) * scale,
            wy + wh * 0.5,
        ),
        DockEdge::Top => (
            wx + ww * 0.5,
            wy + (edge_gap + panel_cross * 0.5) * scale,
        ),
        DockEdge::Bottom => (
            wx + ww * 0.5,
            (py + ph) as f64 - (edge_gap + panel_cross * 0.5) * scale,
        ),
    };

    let primary_h_logical = ph as f64 / scale;
    let (cx, cy) = platform::get_cursor_pos(primary_h_logical, scale).unwrap_or((panel_cx, panel_cy));

    // Square drag canvas with radius >= panel_main + 50px in every direction so rotating +/-90deg
    // around any grab point (even the very end of the grip) can never clip the far end.
    let canvas_side_logical = (panel_main.max(panel_cross) * 2.0 + 100.0).max(320.0);
    let canvas_side_phys = canvas_side_logical * scale;

    let session = DragSession {
        origin_edge: settings.edge,
        panel_main_phys: panel_main * scale,
        panel_cross_phys: panel_cross * scale,
        canvas_side_logical,
        canvas_side_phys,
        grab_dx_phys: cx - panel_cx,
        grab_dy_phys: cy - panel_cy,
        cur_cx_phys: panel_cx,
        cur_cy_phys: panel_cy,
        preview_edge: None,
    };

    {
        let mut g = shared.lock().unwrap();
        g.is_dragging = true;
        g.drag_session = Some(session);
        g.last_moved_pos = None;
    }

    let pos = PhysicalPosition::new(
        (panel_cx - canvas_side_phys * 0.5).round() as i32,
        (panel_cy - canvas_side_phys * 0.5).round() as i32,
    );
    let size = LogicalSize::new(canvas_side_logical, canvas_side_logical);

    #[cfg(target_os = "macos")]
    {
        if !set_window_frame_atomic(window, size, pos, primary_rect.3, scale) {
            let _ = window.set_size(size);
            let _ = window.set_position(pos);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window.set_size(size);
        let _ = window.set_position(pos);
    }
    bring_window_to_front_regardless(window, 101);
}

/// Finish a custom drag session using the panel's exact physical center `(cur_cx, cur_cy)`.
/// Snaps to Left/Right/Top if within threshold; otherwise cancels and restores original edge.
pub fn finish_custom_drag(
    window: &WebviewWindow,
    shared: &SharedDockState,
    session: DragSession,
) -> AppSettings {
    let (primary_rect, scale) = {
        let g = shared.lock().unwrap();
        (g.primary_rect_phys, g.scale_factor)
    };
    let (px, py, pw, ph) = primary_rect;

    let eff_edge = session.preview_edge.unwrap_or(session.origin_edge);
    let is_vert = matches!(eff_edge, DockEdge::Left | DockEdge::Right);
    let half_w = if is_vert {
        session.panel_cross_phys * 0.5
    } else {
        session.panel_main_phys * 0.5
    };
    let half_h = if is_vert {
        session.panel_main_phys * 0.5
    } else {
        session.panel_cross_phys * 0.5
    };

    let d_left = (session.cur_cx_phys - half_w - px as f64).max(0.0);
    let d_right = ((px + pw) as f64 - (session.cur_cx_phys + half_w)).max(0.0);
    let d_top = (session.cur_cy_phys - half_h - py as f64).max(0.0);

    let min_d = d_left.min(d_right).min(d_top);
    let snap_threshold = 95.0 * scale;

    if min_d <= snap_threshold {
        let new_edge = if (min_d - d_left).abs() < 1.0 {
            DockEdge::Left
        } else if (min_d - d_right).abs() < 1.0 {
            DockEdge::Right
        } else {
            DockEdge::Top
        };

        let (new_w_phys, new_h_phys) = {
            let guard = shared.lock().unwrap();
            let mut preview_settings = guard.data.settings.clone();
            preview_settings.edge = new_edge;
            let (s, _) = compute_window_geometry(
                &preview_settings,
                guard.data.items.len(),
                primary_rect,
                scale,
            );
            ((s.width * scale).round(), (s.height * scale).round())
        };

        let new_ratio = match new_edge {
            DockEdge::Left | DockEdge::Right => {
                let y_range = (ph as f64 - new_h_phys).max(1.0);
                ((session.cur_cy_phys - py as f64 - new_h_phys * 0.5) / y_range).clamp(0.02, 0.98)
            }
            DockEdge::Top | DockEdge::Bottom => {
                let x_range = (pw as f64 - new_w_phys).max(1.0);
                ((session.cur_cx_phys - px as f64 - new_w_phys * 0.5) / x_range).clamp(0.02, 0.98)
            }
        };

        {
            let mut guard = shared.lock().unwrap();
            guard.data.settings.edge = new_edge;
            guard.data.settings.edge_offset_ratio = new_ratio;
            let _ = storage::save_data(&guard.app_data_dir, &guard.data);
        }
    }

    {
        let mut guard = shared.lock().unwrap();
        guard.is_dragging = false;
        guard.drag_session = None;
        guard.is_visible = true;
    }

    apply_dock_layout(window, shared);
    let _ = window.set_ignore_cursor_events(false);
    bring_window_to_front_regardless(window, 101);
    let _ = window.emit("dock-visibility", true);

    let settings = {
        let guard = shared.lock().unwrap();
        guard.data.settings.clone()
    };
    let _ = window.emit("settings-updated", &settings);
    let _ = window.emit("dock-snapped", settings.edge);
    settings
}

/// Snap the window to the nearest of the 4 edges on the primary monitor after user drag.
/// If released away from all screen edges, cancel the drag and restore the original edge/position.
pub fn snap_to_nearest_edge(window: &WebviewWindow, shared: &SharedDockState) -> AppSettings {
    let (primary_rect, scale) = {
        let guard = shared.lock().unwrap();
        (guard.primary_rect_phys, guard.scale_factor)
    };
    let (px, py, pw, ph) = primary_rect;

    if let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) {
        let cx = pos.x as f64 + size.width as f64 * 0.5;
        let cy = pos.y as f64 + size.height as f64 * 0.5;

        // Distance from the window's outer edges to the allowed screen edges (Left, Right, Top only; Bottom disallowed)
        let d_left = (pos.x - px).max(0) as f64;
        let d_right = ((px + pw) - (pos.x + size.width as i32)).max(0) as f64;
        let d_top = (pos.y - py).max(0) as f64;

        let min_d = d_left.min(d_right).min(d_top);
        // Edge snap zone (~90pt, covers macOS menu bar while canceling drops in center or bottom)
        let snap_threshold = 90.0 * scale;

        if min_d <= snap_threshold {
            let new_edge = if (min_d - d_left).abs() < 1.0 {
                DockEdge::Left
            } else if (min_d - d_right).abs() < 1.0 {
                DockEdge::Right
            } else {
                DockEdge::Top
            };

            let (new_w_phys, new_h_phys) = {
                let guard = shared.lock().unwrap();
                let mut preview_settings = guard.data.settings.clone();
                preview_settings.edge = new_edge;
                let (s, _) = compute_window_geometry(
                    &preview_settings,
                    guard.data.items.len(),
                    primary_rect,
                    scale,
                );
                ((s.width * scale).round(), (s.height * scale).round())
            };

            let new_ratio = match new_edge {
                DockEdge::Left | DockEdge::Right => {
                    let y_range = (ph as f64 - new_h_phys).max(1.0);
                    ((cy - py as f64 - new_h_phys * 0.5) / y_range).clamp(0.02, 0.98)
                }
                DockEdge::Top | DockEdge::Bottom => {
                    let x_range = (pw as f64 - new_w_phys).max(1.0);
                    ((cx - px as f64 - new_w_phys * 0.5) / x_range).clamp(0.02, 0.98)
                }
            };

            {
                let mut guard = shared.lock().unwrap();
                guard.data.settings.edge = new_edge;
                guard.data.settings.edge_offset_ratio = new_ratio;
                let _ = storage::save_data(&guard.app_data_dir, &guard.data);
            }
        }
    }

    {
        let mut guard = shared.lock().unwrap();
        guard.is_dragging = false;
        guard.is_visible = true;
    }

    apply_dock_layout(window, shared);
    let _ = window.set_ignore_cursor_events(false);
    bring_window_to_front_regardless(window, 101);
    let _ = window.emit("dock-visibility", true);

    let settings = {
        let guard = shared.lock().unwrap();
        guard.data.settings.clone()
    };
    let _ = window.emit("settings-updated", &settings);
    let _ = window.emit("dock-snapped", settings.edge);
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
        let mut last_fs_check = Instant::now() - Duration::from_secs(1);
        let mut last_monitor_check = Instant::now() - Duration::from_secs(5);
        let mut cached_fullscreen = false;
        let mut prev_mouse_down = false;
        let mut settings_close_sent = false;
        let mut menu_close_sent = false;
        let mut last_hover_cursor: Option<(i32, i32)> = None;
        let mut last_tension: (Option<DockEdge>, i32) = (None, 0);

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
                settings_opened_at,
                settings_rect,
                is_dragging,
                is_file_dragging,
                menu_open,
                menu_opened_at,
                menu_rect,
                last_moved_pos,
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
                    g.settings_opened_at,
                    g.settings_rect_phys,
                    g.is_dragging,
                    g.is_file_dragging,
                    g.menu_open,
                    g.menu_opened_at,
                    g.menu_rect_phys,
                    g.last_moved_pos,
                    g.window_rect_phys,
                    g.primary_rect_phys,
                    g.scale_factor,
                    g.self_hwnd,
                )
            };

            if !settings_open {
                settings_close_sent = false;
            }
            if !menu_open {
                menu_close_sent = false;
            }

            let mouse_down = platform::is_left_mouse_down();
            let mouse_just_pressed = mouse_down && !prev_mouse_down;
            prev_mouse_down = mouse_down;

            // While custom context menu or modal picker is open: allow click-outside to close custom menu,
            // and skip any other window IPC / auto-hide.
            if menu_open {
                if mouse_just_pressed && !menu_close_sent {
                    if let Some(opened_at) = menu_opened_at {
                        if opened_at.elapsed() >= Duration::from_millis(160) {
                            let (_, _, _, ph_cur) = primary_rect;
                            let primary_h_logical = ph_cur as f64 / scale;
                            if let Some((cx, cy)) = platform::get_cursor_pos(primary_h_logical, scale) {
                                let (mx, my, mw, mh) = menu_rect;
                                let pad = 6.0 * scale;
                                let inside_menu = cx >= mx - pad
                                    && cx <= mx + mw + pad
                                    && cy >= my - pad
                                    && cy <= my + mh + pad;
                                if !inside_menu {
                                    menu_close_sent = true;
                                    if let Some(mwin) = app.get_webview_window("context-menu") {
                                        let _ = mwin.emit("context-menu-close", true);
                                    } else {
                                        let mut g = shared.lock().unwrap();
                                        g.menu_open = false;
                                    }
                                }
                            }
                        }
                    }
                }
                thread::sleep(Duration::from_millis(24));
                continue;
            }

            // ----------------------------------------------------------------
            // 0. Finish drag-to-snap reliably when left mouse button is released,
            //    using event-driven last_moved_pos (zero main-thread polling!).
            // ----------------------------------------------------------------

            // Click-outside auto-close for the attached settings window
            if settings_open && mouse_just_pressed && !settings_close_sent {
                let ready = settings_opened_at
                    .map(|t| t.elapsed() >= Duration::from_millis(220))
                    .unwrap_or(true);
                if ready {
                    let (_, _, _, ph_cur) = primary_rect;
                    let primary_h_logical = ph_cur as f64 / scale;
                    if let Some((cx, cy)) = platform::get_cursor_pos(primary_h_logical, scale) {
                        let (sx, sy, sw, sh) = settings_rect;
                        let pad = 6.0 * scale;
                        let inside_settings = cx >= sx - pad
                            && cx <= sx + sw + pad
                            && cy >= sy - pad
                            && cy <= sy + sh + pad;

                        let (wx, wy, ww, wh) = win_rect;
                        let is_vert = matches!(settings.edge, DockEdge::Left | DockEdge::Right);
                        let extra_inward = ((if is_vert { 136.0 } else { 44.0 }) - 24.0) * scale;
                        let (px0, py0, px1, py1) = match settings.edge {
                            DockEdge::Right => (wx + extra_inward, wy, wx + ww, wy + wh),
                            DockEdge::Left => (wx, wy, wx + ww - extra_inward, wy + wh),
                            DockEdge::Top => (wx, wy, wx + ww, wy + wh - extra_inward),
                            DockEdge::Bottom => (wx, wy + extra_inward, wx + ww, wy + wh),
                        };
                        let inside_dock = cx >= px0 - pad
                            && cx <= px1 + pad
                            && cy >= py0 - pad
                            && cy <= py1 + pad;

                        if !inside_settings && !inside_dock {
                            settings_close_sent = true;
                            let _ = window.emit("settings-open-changed", false);
                            if let Some(swin) = app.get_webview_window("settings") {
                                let _ = swin.emit("settings-panel-open", false);
                            } else {
                                let mut g = shared.lock().unwrap();
                                g.settings_open = false;
                            }
                        }
                    }
                }
            }
            if is_dragging {
                #[derive(Clone, serde::Serialize)]
                #[serde(rename_all = "camelCase")]
                struct DragTensionPayload {
                    edge: Option<DockEdge>,
                    strength: f64,
                    rotate_deg: i32,
                }

                let active_session = { shared.lock().unwrap().drag_session };

                if !mouse_down {
                    if last_tension.0.is_some() || last_tension.1 != 0 {
                        last_tension = (None, 0);
                    }
                    let _ = window.emit(
                        "drag-tension",
                        DragTensionPayload {
                            edge: None,
                            strength: 0.0,
                            rotate_deg: 0,
                        },
                    );
                    hover_enter_since = None;
                    hover_leave_since = None;
                    pending_ignore_at = None;
                    if let Some(session) = active_session {
                        finish_custom_drag(&window, &shared, session);
                    } else {
                        snap_to_nearest_edge(&window, &shared);
                    }
                } else if let Some(mut session) = active_session {
                    let (px, py, pw, ph) = primary_rect;
                    let primary_h_logical = ph as f64 / scale;
                    if let Some((cx, cy)) = platform::get_cursor_pos(primary_h_logical, scale) {
                        let cur_cx = cx - session.grab_dx_phys;
                        let cur_cy = cy - session.grab_dy_phys;

                        if (cur_cx - session.cur_cx_phys).abs() >= 0.5
                            || (cur_cy - session.cur_cy_phys).abs() >= 0.5
                        {
                            session.cur_cx_phys = cur_cx;
                            session.cur_cy_phys = cur_cy;
                            let x_logical = (cur_cx - session.canvas_side_phys * 0.5) / scale;
                            let y_logical = (cur_cy - session.canvas_side_phys * 0.5) / scale;
                            #[cfg(target_os = "macos")]
                            {
                                set_window_origin_fast(
                                    &window,
                                    x_logical,
                                    y_logical,
                                    session.canvas_side_logical,
                                    primary_rect.3,
                                    scale,
                                );
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                let pos = PhysicalPosition::new(
                                    (cur_cx - session.canvas_side_phys * 0.5).round() as i32,
                                    (cur_cy - session.canvas_side_phys * 0.5).round() as i32,
                                );
                                let _ = window.set_position(pos);
                            }
                        }

                        // Measure distances from panel bounds (using original orientation extents for stable enter/exit)
                        let orig_vert =
                            matches!(session.origin_edge, DockEdge::Left | DockEdge::Right);
                        let half_w = if orig_vert {
                            session.panel_cross_phys * 0.5
                        } else {
                            session.panel_main_phys * 0.5
                        };
                        let half_h = if orig_vert {
                            session.panel_main_phys * 0.5
                        } else {
                            session.panel_cross_phys * 0.5
                        };

                        let d_left = (cur_cx - half_w - px as f64).max(0.0);
                        let d_right = ((px + pw) as f64 - (cur_cx + half_w)).max(0.0);
                        let d_top = (cur_cy - half_h - py as f64).max(0.0);

                        let min_d = d_left.min(d_right).min(d_top);
                        let nearest = if (min_d - d_left).abs() < 1.0 {
                            DockEdge::Left
                        } else if (min_d - d_right).abs() < 1.0 {
                            DockEdge::Right
                        } else {
                            DockEdge::Top
                        };

                        // Hysteresis for smooth orientation preview rotation:
                        // Enter rotation zone at <= 145pt, restore when pulled past > 180pt
                        let enter_zone = 145.0 * scale;
                        let exit_zone = 180.0 * scale;
                        let next_preview = match session.preview_edge {
                            Some(prev_e) => {
                                let prev_d = match prev_e {
                                    DockEdge::Left => d_left,
                                    DockEdge::Right => d_right,
                                    DockEdge::Top | DockEdge::Bottom => d_top,
                                };
                                if min_d <= enter_zone && nearest != prev_e {
                                    Some(nearest)
                                } else if prev_d <= exit_zone {
                                    Some(prev_e)
                                } else {
                                    None
                                }
                            }
                            None => {
                                if min_d <= enter_zone {
                                    Some(nearest)
                                } else {
                                    None
                                }
                            }
                        };
                        session.preview_edge = next_preview;

                        {
                            let mut g = shared.lock().unwrap();
                            g.drag_session = Some(session);
                        }

                        // Rotate so icon order matches final docked layout 1:1 on release:
                        // - Horizontal (Top: grip->gear = right) -> Vertical (Left/Right: grip->gear = down): +90deg
                        // - Vertical (Left/Right: grip->gear = down) -> Horizontal (Top: grip->gear = right): -90deg
                        let rotate_deg: i32 = match (session.origin_edge, next_preview) {
                            (DockEdge::Top, Some(DockEdge::Left | DockEdge::Right)) => 90,
                            (DockEdge::Left | DockEdge::Right, Some(DockEdge::Top)) => -90,
                            _ => 0,
                        };

                        let tension_zone = 135.0 * scale;
                        let (near_edge, strength) = if min_d <= tension_zone {
                            let t = (1.0 - min_d / tension_zone).clamp(0.0, 1.0);
                            (Some(nearest), t * t)
                        } else {
                            (None, 0.0)
                        };

                        let quantized = (strength * 50.0).round() as i32 * 1000 + rotate_deg;
                        if last_tension != (near_edge, quantized) {
                            last_tension = (near_edge, quantized);
                            let _ = window.emit(
                                "drag-tension",
                                DragTensionPayload {
                                    edge: near_edge,
                                    strength,
                                    rotate_deg,
                                },
                            );
                        }
                    }
                }
                thread::sleep(Duration::from_millis(8));
                continue;
            } else if !mouse_down && !was_fullscreen {
                if let Some((mx, my)) = last_moved_pos {
                    let drift = (mx as f64 - win_rect.0)
                        .abs()
                        .max((my as f64 - win_rect.1).abs());
                    if drift > (12.0 * scale) {
                        hover_enter_since = None;
                        hover_leave_since = None;
                        pending_ignore_at = None;
                        snap_to_nearest_edge(&window, &shared);
                        thread::sleep(Duration::from_millis(24));
                        continue;
                    } else {
                        let mut g = shared.lock().unwrap();
                        g.last_moved_pos = None;
                    }
                }
            }

            // ----------------------------------------------------------------
            // 0b. Re-sync dock geometry if display resolution / monitor layout changed (every 5s when idle)
            // ----------------------------------------------------------------
            if !mouse_down && !settings_open && last_monitor_check.elapsed() >= Duration::from_secs(5) {
                last_monitor_check = Instant::now();
                if let Ok(Some(m)) = window.primary_monitor() {
                    let mp = m.position();
                    let ms = m.size();
                    let sc = m.scale_factor();
                    let live_rect = (mp.x, mp.y, ms.width as i32, ms.height as i32);
                    if live_rect != primary_rect || (sc - scale).abs() > 0.01 {
                        apply_dock_layout(&window, &shared);
                    }
                }
            }

            // ----------------------------------------------------------------
            // 1. Fullscreen check (throttled to every 600ms to avoid WindowServer contention)
            // ----------------------------------------------------------------
            let (px, py, pw, ph) = primary_rect;
            if last_fs_check.elapsed() >= Duration::from_millis(600) {
                last_fs_check = Instant::now();
                #[cfg(target_os = "macos")]
                let fs_w = (pw as f64 / scale).round() as i32;
                #[cfg(target_os = "macos")]
                let fs_h = (ph as f64 / scale).round() as i32;
                #[cfg(not(target_os = "macos"))]
                let (fs_w, fs_h) = (pw, ph);

                cached_fullscreen = if settings.hide_in_fullscreen {
                    platform::is_primary_fullscreen(px, py, fs_w, fs_h, self_hwnd)
                } else {
                    false
                };
            }
            let now_fullscreen = cached_fullscreen;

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
                        bring_window_to_front_regardless(&window, 101);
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
                    bring_window_to_front_regardless(&window, 101);
                    let _ = window.emit("dock-visibility", true);
                }
                // Still forward relative cursor coords for hover & tooltip even when another app is active
                let primary_h_logical = ph as f64 / scale;
                if let Some((cx, cy)) = platform::get_cursor_pos(primary_h_logical, scale) {
                    let (wx, wy, ww, wh) = win_rect;
                    if cx >= wx && cx <= wx + ww && cy >= wy && cy <= wy + wh && !settings_open && !menu_open {
                        let rx = ((cx - wx) / scale).round() as i32;
                        let ry = ((cy - wy) / scale).round() as i32;
                        if last_hover_cursor != Some((rx, ry)) {
                            last_hover_cursor = Some((rx, ry));
                            let _ = window.emit("dock-cursor", Some((rx, ry)));
                        }
                    } else if last_hover_cursor.is_some() {
                        last_hover_cursor = None;
                        let _ = window.emit("dock-cursor", None::<(i32, i32)>);
                    }
                }
                thread::sleep(Duration::from_millis(if last_hover_cursor.is_some() { 16 } else { 40 }));
                continue;
            }

            // ----------------------------------------------------------------
            // 2. Cursor hotzone & leave detection (primary monitor only)
            // ----------------------------------------------------------------
            let primary_h_logical = ph as f64 / scale;
            if let Some((cx, cy)) = platform::get_cursor_pos(primary_h_logical, scale) {
                let edge_eps = 4.0 * scale;
                let on_primary = cx >= px as f64 - edge_eps
                    && cx <= (px + pw) as f64 + edge_eps
                    && cy >= py as f64 - edge_eps
                    && cy <= (py + ph) as f64 + edge_eps;

                let (wx, wy, ww, wh) = win_rect;
                let hot_thickness = (12.0 * scale).max(8.0);
                let pad = 12.0 * scale;

                if !is_visible {
                    let in_hotzone = on_primary
                        && match settings.edge {
                            DockEdge::Left => {
                                (cx <= px as f64 + hot_thickness || cx <= wx + hot_thickness)
                                    && cy >= wy - pad
                                    && cy <= wy + wh + pad
                            }
                            DockEdge::Right => {
                                (cx >= (px + pw) as f64 - hot_thickness
                                    || cx >= wx + ww - hot_thickness)
                                    && cy >= wy - pad
                                    && cy <= wy + wh + pad
                            }
                            DockEdge::Top => {
                                (cy <= py as f64 + hot_thickness
                                    || (cy >= wy - edge_eps && cy <= wy + hot_thickness))
                                    && cx >= wx - pad
                                    && cx <= wx + ww + pad
                            }
                            DockEdge::Bottom => {
                                (cy >= (py + ph) as f64 - hot_thickness
                                    || (cy >= wy + wh - hot_thickness && cy <= wy + wh + edge_eps))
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
                            bring_window_to_front_regardless(&window, 101);
                            let _ = window.emit("dock-visibility", true);
                        }
                    } else {
                        hover_enter_since = None;
                    }
                } else if !settings_open && !is_dragging && !is_file_dragging && !menu_open {
                    // Trim extra transparent tooltip room from the inward-facing side
                    // so auto-hide triggers promptly when cursor leaves the actual dock panel.
                    let margin = 10.0 * scale;
                    let is_vert = matches!(settings.edge, DockEdge::Left | DockEdge::Right);
                    let extra_inward = ((if is_vert { 136.0 } else { 44.0 }) - 24.0) * scale;
                    let (px0, py0, px1, py1) = match settings.edge {
                        DockEdge::Right => (wx + extra_inward, wy, wx + ww, wy + wh),
                        DockEdge::Left => (wx, wy, wx + ww - extra_inward, wy + wh),
                        DockEdge::Top => (wx, wy, wx + ww, wy + wh - extra_inward),
                        DockEdge::Bottom => (wx, wy + extra_inward, wx + ww, wy + wh),
                    };
                    let inside_panel = cx >= px0 - margin
                        && cx <= px1 + margin
                        && cy >= py0 - margin
                        && cy <= py1 + margin;

                    // Forward relative cursor coordinates so hover zoom & name tooltips work
                    // reliably even when another macOS app is active/focused.
                    if inside_panel {
                        let rx = ((cx - wx) / scale).round() as i32;
                        let ry = ((cy - wy) / scale).round() as i32;
                        if last_hover_cursor != Some((rx, ry)) {
                            last_hover_cursor = Some((rx, ry));
                            let _ = window.emit("dock-cursor", Some((rx, ry)));
                        }
                    } else if last_hover_cursor.is_some() {
                        last_hover_cursor = None;
                        let _ = window.emit("dock-cursor", None::<(i32, i32)>);
                    }

                    if !inside_panel {
                        let since = hover_leave_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_millis(260) {
                            hover_leave_since = None;
                            last_hover_cursor = None;
                            {
                                let mut g = shared.lock().unwrap();
                                g.is_visible = false;
                            }
                            let _ = window.emit("dock-cursor", None::<(i32, i32)>);
                            let _ = window.emit("dock-visibility", false);
                            // Wait for 200ms CSS slide-out transition before enabling click-through
                            pending_ignore_at = Some(Instant::now() + Duration::from_millis(220));
                        }
                    } else {
                        hover_leave_since = None;
                    }
                } else if last_hover_cursor.is_some() {
                    last_hover_cursor = None;
                    let _ = window.emit("dock-cursor", None::<(i32, i32)>);
                }
            }

            // Adaptive polling: 16ms (60Hz) when visible or cursor near hotzone, 36ms when idle
            let sleep_ms = if is_visible || hover_enter_since.is_some() {
                16
            } else {
                32
            };
            thread::sleep(Duration::from_millis(sleep_ms));
        }
    });
}
