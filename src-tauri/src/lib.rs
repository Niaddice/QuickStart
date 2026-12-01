mod dock;
mod models;
mod platform;
mod storage;

use dock::{
    apply_dock_layout, begin_custom_drag, bring_window_to_front_regardless,
    configure_macos_overlay_window, position_context_menu_window, position_settings_window,
    snap_to_nearest_edge, start_monitor_loop, DockState, SharedDockState,
};
use models::{AppData, AppSettings, ShortcutItem};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{DragDropEvent, Emitter, Manager, State, WindowEvent};

fn load_tray_icon() -> Option<tauri::image::Image<'static>> {
    let bytes = include_bytes!("../icons/tray-icon.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    Some(tauri::image::Image::new_owned(buf, info.width, info.height))
}

fn hydrate_items(items: &[ShortcutItem], icons_dir: &Path) -> Vec<ShortcutItem> {
    items
        .iter()
        .map(|item| {
            let mut cloned = item.clone();
            let target_is_img = platform::is_image_path(Path::new(&cloned.path));
            let icon_path = cloned
                .icon_path
                .clone()
                .filter(|p| {
                    let path_obj = Path::new(p);
                    if !path_obj.exists() {
                        return false;
                    }
                    // Upgrade legacy generic file icons for image files to real thumbnails
                    if target_is_img {
                        path_obj
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with("thumb-"))
                            .unwrap_or(false)
                    } else {
                        true
                    }
                })
                .or_else(|| platform::extract_icon_png(Path::new(&cloned.path), icons_dir));
            cloned.icon_data = icon_path
                .as_deref()
                .and_then(platform::icon_file_to_data_url);
            cloned.icon_path = icon_path;
            cloned
        })
        .collect()
}

#[tauri::command]
fn get_state(state: State<'_, SharedDockState>) -> AppData {
    let g = state.lock().unwrap();
    let icons_dir = storage::icons_dir_path(&g.app_data_dir);
    let mut data = g.data.clone();
    data.items = hydrate_items(&data.items, &icons_dir);
    data
}

#[tauri::command]
fn update_settings(
    mut settings: AppSettings,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<AppSettings, String> {
    settings.clamp();
    {
        let mut g = state.lock().unwrap();
        g.data.settings = settings.clone();
        storage::save_data(&g.app_data_dir, &g.data)?;
    }

    if let Some(win) = app.get_webview_window("main") {
        apply_dock_layout(&win, state.inner());
        let _ = win.emit("settings-updated", &settings);
    }
    if let Some(swin) = app.get_webview_window("settings") {
        let is_open = state.lock().unwrap().settings_open;
        if is_open {
            position_settings_window(&swin, state.inner());
        }
        let _ = swin.emit("settings-updated", &settings);
    }
    Ok(settings)
}

#[tauri::command]
async fn pick_and_add_targets(
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<Vec<ShortcutItem>, String> {
    {
        let mut g = state.lock().unwrap();
        g.menu_open = true;
    }

    let paths = {
        #[cfg(target_os = "macos")]
        {
            let (tx, rx) = std::sync::mpsc::channel::<Vec<String>>();
            let _ = app.run_on_main_thread(move || {
                let picked = platform::pick_targets_dialog();
                let _ = tx.send(picked);
            });
            tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or_default())
                .await
                .unwrap_or_default()
        }
        #[cfg(not(target_os = "macos"))]
        {
            tauri::async_runtime::spawn_blocking(platform::pick_targets_dialog)
                .await
                .unwrap_or_default()
        }
    };

    {
        let mut g = state.lock().unwrap();
        g.menu_open = false;
    }

    if paths.is_empty() {
        let g = state.lock().unwrap();
        return Ok(g.data.items.clone());
    }

    add_paths(paths, app, state)
}

#[tauri::command]
fn add_paths(
    paths: Vec<String>,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<Vec<ShortcutItem>, String> {
    let icons_dir = {
        let g = state.lock().unwrap();
        storage::icons_dir_path(&g.app_data_dir)
    };

    let mut added = Vec::new();
    for raw in paths {
        let p = Path::new(&raw);
        if !p.exists() {
            continue;
        }
        let item = platform::resolve_dropped_path(p, &icons_dir);
        added.push(item);
    }

    let all_items = {
        let mut g = state.lock().unwrap();
        for item in added {
            if !g.data.items.iter().any(|existing| existing.path == item.path) {
                g.data.items.push(item);
            }
        }
        storage::save_data(&g.app_data_dir, &g.data)?;
        hydrate_items(&g.data.items, &icons_dir)
    };

    if let Some(win) = app.get_webview_window("main") {
        apply_dock_layout(&win, state.inner());
        let _ = win.emit("items-updated", &all_items);
    }
    Ok(all_items)
}

#[tauri::command]
fn remove_item(
    id: String,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<Vec<ShortcutItem>, String> {
    let all_items = {
        let mut g = state.lock().unwrap();
        g.data.items.retain(|item| item.id != id);
        storage::save_data(&g.app_data_dir, &g.data)?;
        let icons_dir = storage::icons_dir_path(&g.app_data_dir);
        hydrate_items(&g.data.items, &icons_dir)
    };
    if let Some(win) = app.get_webview_window("main") {
        apply_dock_layout(&win, state.inner());
        let _ = win.emit("items-updated", &all_items);
    }
    Ok(all_items)
}

#[tauri::command]
fn reorder_items(
    ids: Vec<String>,
    state: State<'_, SharedDockState>,
) -> Result<Vec<ShortcutItem>, String> {
    let mut g = state.lock().unwrap();
    let mut reordered = Vec::with_capacity(g.data.items.len());
    for id in &ids {
        if let Some(item) = g.data.items.iter().find(|i| &i.id == id) {
            reordered.push(item.clone());
        }
    }
    for item in &g.data.items {
        if !ids.contains(&item.id) {
            reordered.push(item.clone());
        }
    }
    g.data.items = reordered;
    storage::save_data(&g.app_data_dir, &g.data)?;
    let icons_dir = storage::icons_dir_path(&g.app_data_dir);
    Ok(hydrate_items(&g.data.items, &icons_dir))
}

#[tauri::command]
fn launch_shortcut(
    id: String,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<(), String> {
    let (item, auto_hide) = {
        let g = state.lock().unwrap();
        let found = g.data.items.iter().find(|i| i.id == id).cloned();
        (found, g.data.settings.auto_hide)
    };

    let item = item.ok_or_else(|| "未找到该快捷项".to_string())?;
    platform::launch_item(&item)?;

    if auto_hide {
        {
            let mut g = state.lock().unwrap();
            g.is_visible = false;
        }
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.emit("dock-visibility", false);
            let win_clone = win.clone();
            let state_clone = state.inner().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(220));
                let should_ignore = {
                    let g = state_clone.lock().unwrap();
                    !g.is_visible && g.data.settings.auto_hide && !g.settings_open
                };
                if should_ignore {
                    let _ = win_clone.set_ignore_cursor_events(true);
                }
            });
        }
    }
    Ok(())
}

#[tauri::command]
fn set_settings_open(
    open: bool,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) {
    if open {
        let current_settings = {
            let mut g = state.lock().unwrap();
            g.settings_open = true;
            g.settings_opened_at = Some(std::time::Instant::now());
            g.is_visible = true;
            g.data.settings.clone()
        };
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.set_ignore_cursor_events(false);
            bring_window_to_front_regardless(&main_win, 101);
            let _ = main_win.emit("dock-visibility", true);
            let _ = main_win.emit("settings-open-changed", true);
        }
        if let Some(swin) = app.get_webview_window("settings") {
            position_settings_window(&swin, state.inner());
            let _ = swin.emit("settings-updated", &current_settings);
            let _ = swin.emit("settings-panel-open", true);
            let _ = swin.show();
            bring_window_to_front_regardless(&swin, 102);
        }
    } else {
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.emit("settings-open-changed", false);
        }
        if let Some(swin) = app.get_webview_window("settings") {
            let _ = swin.emit("settings-panel-open", false);
        } else {
            let mut g = state.lock().unwrap();
            g.settings_open = false;
        }
    }
}

#[tauri::command]
fn finish_close_settings(app: tauri::AppHandle, state: State<'_, SharedDockState>) {
    {
        let mut g = state.lock().unwrap();
        g.settings_open = false;
    }
    if let Some(swin) = app.get_webview_window("settings") {
        let _ = swin.hide();
    }
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.emit("settings-open-changed", false);
    }
}

#[tauri::command]
fn set_dragging(dragging: bool, state: State<'_, SharedDockState>) {
    let mut g = state.lock().unwrap();
    g.is_dragging = dragging;
    if !dragging {
        g.drag_session = None;
    }
}

#[tauri::command]
fn start_custom_drag(app: tauri::AppHandle, state: State<'_, SharedDockState>) {
    if let Some(win) = app.get_webview_window("main") {
        begin_custom_drag(&win, state.inner());
    }
}

#[tauri::command]
fn snap_window(app: tauri::AppHandle, state: State<'_, SharedDockState>) -> AppSettings {
    if let Some(win) = app.get_webview_window("main") {
        return snap_to_nearest_edge(&win, state.inner());
    }
    state.lock().unwrap().data.settings.clone()
}

#[tauri::command]
fn show_item_context_menu(
    id: String,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<(), String> {
    let Some(mwin) = app.get_webview_window("context-menu") else {
        return Ok(());
    };

    let (primary_rect, scale, style, edge, item_name) = {
        let mut g = state.lock().unwrap();
        let name = g
            .data
            .items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.name.clone())
            .unwrap_or_default();
        g.menu_open = true;
        g.menu_opened_at = Some(std::time::Instant::now());
        (
            g.primary_rect_phys,
            g.scale_factor,
            g.data.settings.style,
            g.data.settings.edge,
            name,
        )
    };

    let primary_h_logical = primary_rect.3 as f64 / scale;
    let (cx, cy) = platform::get_cursor_pos(primary_h_logical, scale)
        .unwrap_or((primary_rect.2 as f64 * 0.5, primary_rect.3 as f64 * 0.5));

    position_context_menu_window(&mwin, cx, cy, state.inner());

    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct ContextMenuPayload {
        id: String,
        name: String,
        style: models::PanelStyle,
        edge: models::DockEdge,
        reveal_label: String,
    }

    let reveal_label = "打开位置".to_string();

    let payload = ContextMenuPayload {
        id,
        name: item_name,
        style,
        edge,
        reveal_label,
    };

    let _ = mwin.emit("context-menu-open", &payload);
    let _ = mwin.show();
    bring_window_to_front_regardless(&mwin, 103);
    Ok(())
}

#[tauri::command]
fn finish_close_context_menu(app: tauri::AppHandle, state: State<'_, SharedDockState>) {
    {
        let mut g = state.lock().unwrap();
        g.menu_open = false;
        g.menu_opened_at = None;
    }
    if let Some(mwin) = app.get_webview_window("context-menu") {
        let _ = mwin.hide();
    }
}

#[tauri::command]
fn execute_context_menu_action(
    action: String,
    id: String,
    app: tauri::AppHandle,
    state: State<'_, SharedDockState>,
) -> Result<(), String> {
    {
        let mut g = state.lock().unwrap();
        g.menu_open = false;
        g.menu_opened_at = None;
    }
    if let Some(mwin) = app.get_webview_window("context-menu") {
        let _ = mwin.hide();
    }

    match action.as_str() {
        "open" => {
            let item = {
                let g = state.lock().unwrap();
                g.data.items.iter().find(|i| i.id == id).cloned()
            };
            if let Some(item) = item {
                platform::launch_item(&item)?;
            }
        }
        "reveal" => {
            let path = {
                let g = state.lock().unwrap();
                g.data
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.path.clone())
            };
            if let Some(path) = path {
                platform::reveal_in_file_manager(&path)?;
            }
        }
        "remove" => {
            let all_items = {
                let mut g = state.lock().unwrap();
                g.data.items.retain(|i| i.id != id);
                let _ = storage::save_data(&g.app_data_dir, &g.data);
                let icons_dir = storage::icons_dir_path(&g.app_data_dir);
                hydrate_items(&g.data.items, &icons_dir)
            };
            if let Some(win) = app.get_webview_window("main") {
                apply_dock_layout(&win, state.inner());
                let _ = win.emit("items-updated", &all_items);
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let app_data_dir = app
                .path()
                .app_data_dir()
                .expect("failed to resolve app data dir");
            let _ = storage::ensure_dirs(&app_data_dir);
            let data = storage::load_data(&app_data_dir);
            let initial_visible = !data.settings.auto_hide;

            let main_window = app
                .get_webview_window("main")
                .expect("main window not found");
            let _ = main_window.set_visible_on_all_workspaces(true);
            configure_macos_overlay_window(&main_window, 101);
            bring_window_to_front_regardless(&main_window, 101);
            if let Some(settings_window) = app.get_webview_window("settings") {
                let _ = settings_window.set_visible_on_all_workspaces(true);
                configure_macos_overlay_window(&settings_window, 102);
            }
            if let Some(menu_window) = app.get_webview_window("context-menu") {
                let _ = menu_window.set_visible_on_all_workspaces(true);
                configure_macos_overlay_window(&menu_window, 103);
            }

            #[cfg(target_os = "windows")]
            let self_hwnd = main_window.hwnd().ok().map(|h| h.0 as isize);
            #[cfg(not(target_os = "windows"))]
            let self_hwnd: Option<isize> = None;

            let shared_state: SharedDockState = Arc::new(Mutex::new(DockState {
                data,
                app_data_dir,
                is_visible: initial_visible,
                is_fullscreen: false,
                settings_open: false,
                settings_opened_at: None,
                settings_rect_phys: (0.0, 0.0, 344.0, 308.0),
                is_dragging: false,
                drag_session: None,
                is_file_dragging: false,
                menu_open: false,
                menu_opened_at: None,
                menu_rect_phys: (0.0, 0.0, 180.0, 128.0),
                last_moved_pos: None,
                window_rect_phys: (0.0, 0.0, 440.0, 100.0),
                primary_rect_phys: (0, 0, 1920, 1080),
                scale_factor: 1.0,
                self_hwnd,
            }));

            apply_dock_layout(&main_window, &shared_state);

            if !initial_visible {
                let _ = main_window.set_ignore_cursor_events(true);
            }

            // Native OS file drag-and-drop & window move event handler
            let drop_state = shared_state.clone();
            let drop_win = main_window.clone();
            main_window.on_window_event(move |event| {
                if let WindowEvent::Moved(pos) = event {
                    if let Ok(mut g) = drop_state.try_lock() {
                        g.last_moved_pos = Some((pos.x, pos.y));
                    }
                    return;
                }
                if let WindowEvent::DragDrop(drop_event) = event {
                    match drop_event {
                        DragDropEvent::Enter { .. } => {
                            {
                                let mut g = drop_state.lock().unwrap();
                                g.is_file_dragging = true;
                            }
                            let _ = drop_win.emit("drag-hover", true);
                        }
                        DragDropEvent::Leave => {
                            {
                                let mut g = drop_state.lock().unwrap();
                                g.is_file_dragging = false;
                            }
                            let _ = drop_win.emit("drag-hover", false);
                        }
                        DragDropEvent::Drop { paths, .. } => {
                            let icons_dir = {
                                let mut g = drop_state.lock().unwrap();
                                g.is_file_dragging = false;
                                storage::icons_dir_path(&g.app_data_dir)
                            };
                            let _ = drop_win.emit("drag-hover", false);

                            let mut resolved = Vec::new();
                            for p in paths {
                                if p.exists() {
                                    resolved.push(platform::resolve_dropped_path(p, &icons_dir));
                                }
                            }
                            if !resolved.is_empty() {
                                let all_items = {
                                    let mut g = drop_state.lock().unwrap();
                                    for item in resolved {
                                        if !g.data.items.iter().any(|e| e.path == item.path) {
                                            g.data.items.push(item);
                                        }
                                    }
                                    let _ = storage::save_data(&g.app_data_dir, &g.data);
                                    hydrate_items(&g.data.items, &icons_dir)
                                };
                                apply_dock_layout(&drop_win, &drop_state);
                                let _ = drop_win.emit("items-updated", &all_items);
                            }
                        }
                        _ => {}
                    }
                }
            });

            // System tray menu
            let show_i = MenuItem::with_id(app, "toggle", "显示 / 隐藏面板", true, None::<&str>)?;
            let reset_i = MenuItem::with_id(app, "reset-pos", "重置位置到右侧居中", true, None::<&str>)?;
            let settings_i = MenuItem::with_id(app, "settings", "打开设置", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出 QuickStart", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &reset_i, &settings_i, &quit_i])?;

            let tray_state = shared_state.clone();
            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("QuickStart 快捷启动面板")
                .on_menu_event(move |app_handle, event| {
                    let Some(win) = app_handle.get_webview_window("main") else {
                        return;
                    };
                    match event.id.as_ref() {
                        "toggle" => {
                            let next_vis = {
                                let mut g = tray_state.lock().unwrap();
                                g.is_visible = !g.is_visible;
                                g.is_visible
                            };
                            if next_vis {
                                apply_dock_layout(&win, &tray_state);
                                let _ = win.show();
                                bring_window_to_front_regardless(&win, 101);
                            }
                            let _ = win.set_ignore_cursor_events(!next_vis);
                            let _ = win.emit("dock-visibility", next_vis);
                        }
                        "reset-pos" => {
                            let settings = {
                                let mut g = tray_state.lock().unwrap();
                                g.data.settings.edge = models::DockEdge::Right;
                                g.data.settings.edge_offset_ratio = 0.5;
                                g.is_visible = true;
                                g.is_fullscreen = false;
                                g.is_dragging = false;
                                let _ = storage::save_data(&g.app_data_dir, &g.data);
                                g.data.settings.clone()
                            };
                            apply_dock_layout(&win, &tray_state);
                            let _ = win.show();
                            bring_window_to_front_regardless(&win, 101);
                            let _ = win.set_ignore_cursor_events(false);
                            let _ = win.emit("settings-updated", &settings);
                            let _ = win.emit("dock-visibility", true);
                        }
                        "settings" => {
                            let current_settings = {
                                let mut g = tray_state.lock().unwrap();
                                g.is_visible = true;
                                g.settings_open = true;
                                g.settings_opened_at = Some(std::time::Instant::now());
                                g.data.settings.clone()
                            };
                            let _ = win.show();
                            bring_window_to_front_regardless(&win, 101);
                            let _ = win.set_ignore_cursor_events(false);
                            let _ = win.emit("dock-visibility", true);
                            let _ = win.emit("settings-open-changed", true);
                            if let Some(swin) = app_handle.get_webview_window("settings") {
                                position_settings_window(&swin, &tray_state);
                                let _ = swin.emit("settings-updated", &current_settings);
                                let _ = swin.emit("settings-panel-open", true);
                                let _ = swin.show();
                                bring_window_to_front_regardless(&swin, 102);
                            }
                        }
                        "quit" => {
                            app_handle.exit(0);
                        }
                        _ => {}
                    }
                });

            if let Some(icon) = load_tray_icon().or_else(|| app.default_window_icon().cloned()) {
                tray_builder = tray_builder.icon(icon).icon_as_template(false);
            }
            let _ = tray_builder.build(app)?;

            app.manage(shared_state.clone());
            start_monitor_loop(app.handle().clone(), shared_state);

            Ok(())
        })
        .on_menu_event(|app_handle, event| {
            let id_str = event.id.as_ref();
            let state = app_handle.state::<SharedDockState>();
            if let Some(item_id) = id_str.strip_prefix("ctx-open:") {
                let item = {
                    let g = state.lock().unwrap();
                    g.data.items.iter().find(|i| i.id == item_id).cloned()
                };
                if let Some(item) = item {
                    let _ = platform::launch_item(&item);
                }
            } else if let Some(item_id) = id_str.strip_prefix("ctx-reveal:") {
                let path = {
                    let g = state.lock().unwrap();
                    g.data
                        .items
                        .iter()
                        .find(|i| i.id == item_id)
                        .map(|i| i.path.clone())
                };
                if let Some(path) = path {
                    let _ = platform::reveal_in_file_manager(&path);
                }
            } else if let Some(item_id) = id_str.strip_prefix("ctx-remove:") {
                let all_items = {
                    let mut g = state.lock().unwrap();
                    g.data.items.retain(|i| i.id != item_id);
                    let _ = storage::save_data(&g.app_data_dir, &g.data);
                    let icons_dir = storage::icons_dir_path(&g.app_data_dir);
                    hydrate_items(&g.data.items, &icons_dir)
                };
                if let Some(win) = app_handle.get_webview_window("main") {
                    apply_dock_layout(&win, state.inner());
                    let _ = win.emit("items-updated", &all_items);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            update_settings,
            add_paths,
            pick_and_add_targets,
            remove_item,
            reorder_items,
            launch_shortcut,
            set_settings_open,
            finish_close_settings,
            set_dragging,
            start_custom_drag,
            snap_window,
            show_item_context_menu,
            finish_close_context_menu,
            execute_context_menu_action,
        ])
        .run(tauri::generate_context!())
        .expect("error while running QuickStart");
}
