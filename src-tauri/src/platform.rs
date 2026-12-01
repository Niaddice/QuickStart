use crate::models::ShortcutItem;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png")
            | Some("jpg")
            | Some("jpeg")
            | Some("webp")
            | Some("gif")
            | Some("bmp")
            | Some("heic")
            | Some("heif")
            | Some("tiff")
            | Some("tif")
            | Some("ico")
            | Some("avif")
    )
}

pub fn icon_file_to_data_url(icon_path: &str) -> Option<String> {
    let bytes = std::fs::read(icon_path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(format!("data:image/png;base64,{}", base64_encode(&bytes)))
}

pub fn make_item_id(path: &str) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{:x}", fnv1a_hex(path), ts & 0xffff_ffff)
}

pub fn launch_item(item: &ShortcutItem) -> Result<(), String> {
    if let Some(args) = &item.args {
        let trimmed = args.trim();
        if !trimmed.is_empty() {
            let mut cmd = std::process::Command::new(&item.path);
            for part in trimmed.split_whitespace() {
                cmd.arg(part);
            }
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            cmd.spawn().map_err(|e| format!("启动失败: {}", e))?;
            return Ok(());
        }
    }

    open::that_detached(&item.path).map_err(|e| format!("启动失败: {}", e))
}

pub fn reveal_in_file_manager(path: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map_err(|e| format!("打开所在位置失败: {}", e))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path))
            .spawn()
            .map_err(|e| format!("打开所在位置失败: {}", e))?;
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(parent) = Path::new(path).parent() {
            open::that_detached(parent).map_err(|e| format!("打开所在位置失败: {}", e))?;
        }
        Ok(())
    }
}

pub fn resolve_dropped_path(raw_path: &Path, icons_dir: &Path) -> ShortcutItem {
    // Follow symlinks so shortcuts always point directly to the original file/app (never copied)
    let resolved_path = std::fs::canonicalize(raw_path).unwrap_or_else(|_| raw_path.to_path_buf());
    let effective_path = resolved_path.as_path();
    let raw_str = effective_path.to_string_lossy().to_string();
    let file_name = effective_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            effective_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("未命名")
        })
        .to_string();

    #[allow(unused_mut)]
    let mut target_path = raw_str.clone();
    #[allow(unused_mut)]
    let mut args: Option<String> = None;
    #[allow(unused_mut)]
    let mut kind = if effective_path.is_dir() {
        #[cfg(target_os = "macos")]
        {
            if effective_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("app"))
                .unwrap_or(false)
            {
                "app".to_string()
            } else {
                "folder".to_string()
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            "folder".to_string()
        }
    } else {
        match effective_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("exe") | Some("app") | Some("bat") | Some("cmd") | Some("msi") => {
                "app".to_string()
            }
            Some("lnk") | Some("url") => "shortcut".to_string(),
            _ => "file".to_string(),
        }
    };

    #[cfg(target_os = "windows")]
    {
        if raw_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false)
        {
            if let Ok(shell_link) = lnk::ShellLink::open(raw_path) {
                if let Some(info) = shell_link.link_info() {
                    if let Some(local) = info.local_base_path() {
                        if !local.is_empty() && Path::new(local).exists() {
                            target_path = local.clone();
                            kind = "shortcut".to_string();
                        }
                    }
                }
                if let Some(a) = shell_link.arguments() {
                    if !a.trim().is_empty() {
                        args = Some(a.clone());
                    }
                }
            }
        }
    }

    let icon_source = if Path::new(&target_path).exists() {
        Path::new(&target_path)
    } else {
        raw_path
    };
    let icon_path = extract_icon_png(icon_source, icons_dir);

    ShortcutItem {
        id: make_item_id(&target_path),
        name: file_name,
        path: target_path,
        args,
        icon_path,
        icon_data: None,
        kind,
    }
}

// ============================================================================
// Windows implementation
// ============================================================================
#[cfg(target_os = "windows")]
mod os_impl {
    use super::fnv1a_hex;
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io::BufWriter;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{
        SHGetFileInfoW, SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetClassNameW, GetCursorPos, GetForegroundWindow, GetIconInfo, GetWindowRect,
        ICONINFO,
    };

    pub fn pick_targets_dialog() -> Vec<String> {
        let script = r#"Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Multiselect = $true; $d.DereferenceLinks = $false; $d.Title = '选择要添加到 QuickStart 的应用或文件'; if ($d.ShowDialog() -eq 'OK') { $d.FileNames -join "`n" }"#;
        let Ok(output) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", script])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }

    pub fn is_left_mouse_down() -> bool {
        unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
    }

    pub fn get_cursor_pos(_primary_h_logical: f64, _scale: f64) -> Option<(f64, f64)> {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                Some((pt.x as f64, pt.y as f64))
            } else {
                None
            }
        }
    }

    pub fn is_primary_fullscreen(
        primary_x: i32,
        primary_y: i32,
        primary_w: i32,
        primary_h: i32,
        self_hwnd: Option<isize>,
    ) -> bool {
        unsafe {
            // 1. Direct3D / presentation fullscreen check
            if let Ok(state) = SHQueryUserNotificationState() {
                if state == QUNS_BUSY
                    || state == QUNS_RUNNING_D3D_FULL_SCREEN
                    || state == QUNS_PRESENTATION_MODE
                {
                    return true;
                }
            }

            // 2. Borderless / F11 fullscreen window covering primary monitor
            let fg: HWND = GetForegroundWindow();
            if fg.0.is_null() {
                return false;
            }
            if let Some(own) = self_hwnd {
                if fg.0 as isize == own {
                    return false;
                }
            }

            let mut class_buf = [0u16; 64];
            let len = GetClassNameW(fg, &mut class_buf);
            if len > 0 {
                let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
                if matches!(
                    class_name.as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                ) {
                    return false;
                }
            }

            let mut rect = RECT::default();
            if GetWindowRect(fg, &mut rect).is_ok() {
                let covers_primary = rect.left <= primary_x
                    && rect.top <= primary_y
                    && rect.right >= primary_x + primary_w
                    && rect.bottom >= primary_y + primary_h;
                return covers_primary;
            }
        }
        false
    }

    pub fn extract_icon_png(path: &Path, icons_dir: &Path) -> Option<String> {
        let _ = std::fs::create_dir_all(icons_dir);
        let key = fnv1a_hex(&path.to_string_lossy());
        let out_path = icons_dir.join(format!("{}.png", key));
        if out_path.exists() {
            return Some(out_path.to_string_lossy().to_string());
        }

        let wide: Vec<u16> = OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let mut shfi = SHFILEINFOW::default();
            let res = SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0),
                Some(&mut shfi),
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            );
            if res == 0 || shfi.hIcon.is_invalid() {
                return None;
            }

            let hicon = shfi.hIcon;
            let mut icon_info = ICONINFO::default();
            if GetIconInfo(hicon, &mut icon_info).is_err() {
                let _ = DestroyIcon(hicon);
                return None;
            }

            let mut bmp = BITMAP::default();
            let got_obj = if !icon_info.hbmColor.is_invalid() {
                GetObjectW(
                    icon_info.hbmColor,
                    size_of::<BITMAP>() as i32,
                    Some(&mut bmp as *mut _ as *mut _),
                )
            } else {
                0
            };

            let result = if got_obj > 0 && bmp.bmWidth > 0 && bmp.bmHeight > 0 {
                let width = bmp.bmWidth as u32;
                let height = bmp.bmHeight as u32;
                let mut bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: bmp.bmWidth,
                        biHeight: -bmp.bmHeight, // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                let mut pixels = vec![0u8; (width * height * 4) as usize];
                let hdc = GetDC(HWND::default());
                let lines = GetDIBits(
                    hdc,
                    icon_info.hbmColor,
                    0,
                    height,
                    Some(pixels.as_mut_ptr() as *mut _),
                    &mut bi,
                    DIB_RGB_COLORS,
                );
                let _ = ReleaseDC(HWND::default(), hdc);

                if lines > 0 {
                    let has_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
                    for px in pixels.chunks_exact_mut(4) {
                        px.swap(0, 2); // BGRA -> RGBA
                        if !has_alpha {
                            px[3] = 255;
                        }
                    }

                    if let Ok(file) = File::create(&out_path) {
                        let w = BufWriter::new(file);
                        let mut encoder = png::Encoder::new(w, width, height);
                        encoder.set_color(png::ColorType::Rgba);
                        encoder.set_depth(png::BitDepth::Eight);
                        if let Ok(mut writer) = encoder.write_header() {
                            if writer.write_image_data(&pixels).is_ok() {
                                Some(out_path.to_string_lossy().to_string())
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            if !icon_info.hbmColor.is_invalid() {
                let _ = DeleteObject(icon_info.hbmColor);
            }
            if !icon_info.hbmMask.is_invalid() {
                let _ = DeleteObject(icon_info.hbmMask);
            }
            let _ = DestroyIcon(hicon);

            result
        }
    }
}

// ============================================================================
// macOS implementation
// ============================================================================
#[cfg(target_os = "macos")]
mod os_impl {
    use super::fnv1a_hex;
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use core_graphics::window::{
        copy_window_info, kCGNullWindowID, kCGWindowListExcludeDesktopElements,
        kCGWindowListOptionOnScreenOnly,
    };
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSString};
    use std::fs;
    use std::path::Path;

    pub fn pick_targets_dialog() -> Vec<String> {
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        use objc2::{msg_send, msg_send_id};

        unsafe {
            let Some(cls) = AnyClass::get("NSOpenPanel") else {
                return Vec::new();
            };
            let panel: Retained<AnyObject> = msg_send_id![cls, openPanel];
            let _: () = msg_send![&panel, setCanChooseFiles: Bool::YES];
            let _: () = msg_send![&panel, setCanChooseDirectories: Bool::YES];
            let _: () = msg_send![&panel, setAllowsMultipleSelection: Bool::YES];
            let _: () = msg_send![&panel, setTreatsFilePackagesAsDirectories: Bool::NO];
            let _: () = msg_send![&panel, setResolvesAliases: Bool::YES];
            let title = NSString::from_str("选择要添加到 QuickStart 的应用、文件或文件夹");
            let _: () = msg_send![&panel, setTitle: &*title];
            let _: () = msg_send![&panel, setLevel: 3isize]; // NSFloatingWindowLevel

            if let Some(app_cls) = AnyClass::get("NSApplication") {
                let shared_app: *mut AnyObject = msg_send![app_cls, sharedApplication];
                if !shared_app.is_null() {
                    let _: () = msg_send![shared_app, activateIgnoringOtherApps: Bool::YES];
                }
            }

            let response: isize = msg_send![&panel, runModal];
            if response != 1 {
                return Vec::new();
            }

            let urls: *mut AnyObject = msg_send![&panel, URLs];
            if urls.is_null() {
                return Vec::new();
            }
            let count: usize = msg_send![urls, count];
            let mut paths = Vec::with_capacity(count);
            for i in 0..count {
                let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
                if url.is_null() {
                    continue;
                }
                let path_obj: *mut NSString = msg_send![url, path];
                if !path_obj.is_null() {
                    let s = (*path_obj).to_string();
                    if !s.is_empty() {
                        paths.push(s);
                    }
                }
            }
            paths
        }
    }

    extern "C" {
        fn CGEventSourceButtonState(state_id: i32, button: u32) -> bool;
    }

    pub fn is_left_mouse_down() -> bool {
        // kCGEventSourceStateCombinedSessionState = 0, kCGMouseButtonLeft = 0
        // Thread-safe real-time HID mouse button state (unlike AppKit NSEvent from a worker thread)
        unsafe { CGEventSourceButtonState(0, 0) }
    }

    pub fn get_cursor_pos(primary_h_logical: f64, scale: f64) -> Option<(f64, f64)> {
        let pt = unsafe { NSEvent::mouseLocation() };
        let x_phys = pt.x * scale;
        let y_phys = (primary_h_logical - pt.y) * scale;
        Some((x_phys, y_phys))
    }

    pub fn is_primary_fullscreen(
        _primary_x: i32,
        _primary_y: i32,
        primary_w: i32,
        primary_h: i32,
        _self_hwnd: Option<isize>,
    ) -> bool {
        let self_pid = std::process::id() as i64;
        let Some(info_array) = copy_window_info(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        ) else {
            return false;
        };

        let array: CFArray<CFDictionary<CFString, CFType>> =
            unsafe { CFArray::wrap_under_get_rule(info_array.as_concrete_TypeRef()) };

        let key_layer = CFString::new("kCGWindowLayer");
        let key_pid = CFString::new("kCGWindowOwnerPID");
        let key_bounds = CFString::new("kCGWindowBounds");
        let key_w = CFString::new("Width");
        let key_h = CFString::new("Height");

        // Compare against logical screen size (CGWindowBounds is in logical points)
        let target_w = primary_w as f64;
        let target_h = primary_h as f64;

        for dict in array.iter() {
            let layer = dict
                .find(&key_layer)
                .and_then(|v| v.downcast::<CFNumber>())
                .and_then(|n| n.to_i64())
                .unwrap_or(-1);
            if layer != 0 {
                continue;
            }

            let pid = dict
                .find(&key_pid)
                .and_then(|v| v.downcast::<CFNumber>())
                .and_then(|n| n.to_i64())
                .unwrap_or(0);
            if pid == self_pid {
                continue;
            }

            if let Some(bounds_raw) = dict
                .find(&key_bounds)
                .and_then(|v| v.downcast::<CFDictionary>())
            {
                let bounds: CFDictionary<CFString, CFType> = unsafe {
                    CFDictionary::wrap_under_get_rule(bounds_raw.as_concrete_TypeRef())
                };
                let w = bounds
                    .find(&key_w)
                    .and_then(|v| v.downcast::<CFNumber>())
                    .and_then(|n| n.to_f64())
                    .unwrap_or(0.0);
                let h = bounds
                    .find(&key_h)
                    .and_then(|v| v.downcast::<CFNumber>())
                    .and_then(|n| n.to_f64())
                    .unwrap_or(0.0);

                // Match both logical and physical tolerances
                if w >= target_w * 0.99 && h >= target_h * 0.99 {
                    return true;
                }
            }
        }
        false
    }

    pub fn extract_icon_png(path: &Path, icons_dir: &Path) -> Option<String> {
        let _ = std::fs::create_dir_all(icons_dir);
        let is_img = super::is_image_path(path);
        let key = fnv1a_hex(&path.to_string_lossy());
        let filename = if is_img {
            format!("thumb-{}.png", key)
        } else {
            format!("{}.png", key)
        };
        let out_path = icons_dir.join(filename);
        if out_path.exists() {
            return Some(out_path.to_string_lossy().to_string());
        }

        // If dropped target is an image file, generate a crisp 128px PNG thumbnail
        if is_img {
            if let Ok(status) = std::process::Command::new("/usr/bin/sips")
                .args(["-Z", "128", "-s", "format", "png"])
                .arg(path)
                .arg("--out")
                .arg(&out_path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() && out_path.exists() {
                    return Some(out_path.to_string_lossy().to_string());
                }
            }
            // Fallback: decode image natively via NSImage if sips doesn't support the format
            unsafe {
                use objc2::ClassType;
                use objc2_app_kit::NSImage;
                let ns_path = NSString::from_str(&path.to_string_lossy());
                if let Some(img) = NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path) {
                    if let Some(tiff_data) = img.TIFFRepresentation() {
                        if let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff_data) {
                            let props = NSDictionary::new();
                            if let Some(png_data) = rep.representationUsingType_properties(
                                NSBitmapImageFileType::PNG,
                                &props,
                            ) {
                                if fs::write(&out_path, png_data.bytes()).is_ok() {
                                    return Some(out_path.to_string_lossy().to_string());
                                }
                            }
                        }
                    }
                }
            }
        }

        unsafe {
            let ws = NSWorkspace::sharedWorkspace();
            let ns_path = NSString::from_str(&path.to_string_lossy());
            let image = ws.iconForFile(&ns_path);
            let tiff_data = image.TIFFRepresentation()?;
            let rep = NSBitmapImageRep::imageRepWithData(&tiff_data)?;
            let props = NSDictionary::new();
            let png_data = rep.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &props,
            )?;
            let bytes = png_data.bytes();
            fs::write(&out_path, bytes).ok()?;
            Some(out_path.to_string_lossy().to_string())
        }
    }
}

// ============================================================================
// Fallback stub (Linux / other targets)
// ============================================================================
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod os_impl {
    use std::path::Path;

    pub fn pick_targets_dialog() -> Vec<String> {
        Vec::new()
    }

    pub fn is_left_mouse_down() -> bool {
        false
    }

    pub fn get_cursor_pos(_primary_h_logical: f64, _scale: f64) -> Option<(f64, f64)> {
        None
    }

    pub fn is_primary_fullscreen(
        _primary_x: i32,
        _primary_y: i32,
        _primary_w: i32,
        _primary_h: i32,
        _self_hwnd: Option<isize>,
    ) -> bool {
        false
    }

    pub fn extract_icon_png(_path: &Path, _icons_dir: &Path) -> Option<String> {
        None
    }
}

pub use os_impl::{
    extract_icon_png, get_cursor_pos, is_left_mouse_down, is_primary_fullscreen,
    pick_targets_dialog,
};
