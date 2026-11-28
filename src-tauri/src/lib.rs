mod dock;
mod models;
mod platform;
mod storage;

use dock::{apply_dock_layout, snap_to_nearest_edge, start_monitor_loop, DockState, SharedDockState};
use models::{AppData, AppSettings, ShortcutItem};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{DragDropEvent, Emitter, Manager, State, WindowEvent};

#[tauri::command]
fn get_state(state: State<'_, SharedDockState>) -> AppData {
    state.lock().unwrap().data.clone()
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
    Ok(settings)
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
        g.data.items.clone()
    };

    if let Some(win) = app.get_webview_window("main") {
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
        g.data.items.clone()
    };
    if let Some(win) = app.get_webview_window("main") {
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
    Ok(g.data.items.clone())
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
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(220));
                let _ = win_clone.set_ignore_cursor_events(true);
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
    {
        let mut g = state.lock().unwrap();
        g.settings_open = open;
        if open {
            g.is_visible = true;
        }
    }
    if let Some(win) = app.get_webview_window("main") {
        apply_dock_layout(&win, state.inner());
        if open {
            let _ = win.set_ignore_cursor_events(false);
            let _ = win.emit("dock-visibility", true);
        }
    }
}

#[tauri::command]
fn set_dragging(dragging: bool, state: State<'_, SharedDockState>) {
    let mut g = state.lock().unwrap();
    g.is_dragging = dragging;
}

#[tauri::command]
fn snap_window(app: tauri::AppHandle, state: State<'_, SharedDockState>) -> AppSettings {
    if let Some(win) = app.get_webview_window("main") {
        return snap_to_nearest_edge(&win, state.inner());
    }
    state.lock().unwrap().data.settings.clone()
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
                is_dragging: false,
                window_rect_phys: (0.0, 0.0, 440.0, 100.0),
                primary_rect_phys: (0, 0, 1920, 1080),
                scale_factor: 1.0,
                self_hwnd,
            }));

            apply_dock_layout(&main_window, &shared_state);

            if !initial_visible {
                let _ = main_window.set_ignore_cursor_events(true);
            }

            // Native OS file drag-and-drop handler
            let drop_state = shared_state.clone();
            let drop_win = main_window.clone();
            main_window.on_window_event(move |event| {
                if let WindowEvent::DragDrop(drop_event) = event {
                    match drop_event {
                        DragDropEvent::Enter { .. } => {
                            {
                                let mut g = drop_state.lock().unwrap();
                                g.is_dragging = true;
                            }
                            let _ = drop_win.emit("drag-hover", true);
                        }
                        DragDropEvent::Leave => {
                            {
                                let mut g = drop_state.lock().unwrap();
                                g.is_dragging = false;
                            }
                            let _ = drop_win.emit("drag-hover", false);
                        }
                        DragDropEvent::Drop { paths, .. } => {
                            let icons_dir = {
                                let mut g = drop_state.lock().unwrap();
                                g.is_dragging = false;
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
                                    g.data.items.clone()
                                };
                                let _ = drop_win.emit("items-updated", &all_items);
                            }
                        }
                        _ => {}
                    }
                }
            });

            // System tray menu
            let show_i = MenuItem::with_id(app, "toggle", "显示 / 隐藏面板", true, None::<&str>)?;
            let settings_i = MenuItem::with_id(app, "settings", "打开设置", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出 QuickStart", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &settings_i, &quit_i])?;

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
                            let _ = win.set_ignore_cursor_events(!next_vis);
                            let _ = win.emit("dock-visibility", next_vis);
                        }
                        "settings" => {
                            {
                                let mut g = tray_state.lock().unwrap();
                                g.is_visible = true;
                                g.settings_open = true;
                            }
                            apply_dock_layout(&win, &tray_state);
                            let _ = win.set_ignore_cursor_events(false);
                            let _ = win.emit("dock-visibility", true);
                            let _ = win.emit("open-settings", true);
                        }
                        "quit" => {
                            app_handle.exit(0);
                        }
                        _ => {}
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _ = tray_builder.build(app)?;

            app.manage(shared_state.clone());
            start_monitor_loop(app.handle().clone(), shared_state);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            update_settings,
            add_paths,
            remove_item,
            reorder_items,
            launch_shortcut,
            set_settings_open,
            set_dragging,
            snap_window,
        ])
        .run(tauri::generate_context!())
        .expect("error while running QuickStart");
}
