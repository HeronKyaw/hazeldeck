use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender, bounded};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
};
use windows::core::PCWSTR;

use crate::ipc::{EventBus, IconData, IconRequest, ShellEvent};

pub fn dpi_to_bucket(dpi: u32) -> u32 {
    match dpi {
        0..=108 => 96,
        109..=132 => 120,
        133..=156 => 144,
        _ => 192,
    }
}

/// Decodes HazelDeck's own embedded full-color application icon (resource ID 1)
/// into premultiplied BGRA pixels at `size_px × size_px`.
pub fn decode_embedded_app_icon(size_px: i32) -> Option<IconData> {
    unsafe {
        let hinstance = GetModuleHandleW(None).ok()?;
        let handle = LoadImageW(
            hinstance,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            size_px,
            size_px,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        let hicon = HICON(handle.0);
        let data = hicon_to_premultiplied_bgra(hicon, "hazeldeck", 96);
        let _ = DestroyIcon(hicon);
        data
    }
}

/// Bounded LRU cache of decoded premultiplied BGRA icons keyed by `(app_key, dpi_bucket)`.
pub struct IconCache {
    capacity: usize,
    map: HashMap<(String, u32), IconData>,
    order: VecDeque<(String, u32)>,
    pending: HashSet<(String, u32)>,
}

impl IconCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(16),
            map: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
        }
    }

    #[allow(dead_code)]
    pub fn get(&self, app_key: &str, dpi_bucket: u32) -> Option<&IconData> {
        self.map.get(&(app_key.to_string(), dpi_bucket))
    }

    pub fn snapshot_by_key(&self) -> HashMap<String, IconData> {
        let mut out = HashMap::with_capacity(self.map.len());
        for ((k, _), v) in &self.map {
            out.entry(k.clone()).or_insert_with(|| v.clone());
        }
        out
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn memory_bytes(&self) -> usize {
        self.map.values().map(|v| v.bgra.len()).sum()
    }

    /// Returns true if the icon is neither cached nor already in-flight, and marks it pending.
    pub fn mark_pending_if_needed(&mut self, app_key: &str, dpi_bucket: u32) -> bool {
        let key = (app_key.to_string(), dpi_bucket);
        if self.map.contains_key(&key) || self.pending.contains(&key) {
            return false;
        }
        self.pending.insert(key);
        true
    }

    /// Removes a key from `pending` (e.g. if the worker queue was full) so it can be retried.
    pub fn clear_pending(&mut self, app_key: &str, dpi_bucket: u32) {
        self.pending.remove(&(app_key.to_string(), dpi_bucket));
    }

    pub fn insert(&mut self, icon: IconData) {
        let key = (icon.app_key.clone(), icon.dpi_bucket);
        self.pending.remove(&key);
        if !self.map.contains_key(&key) {
            if self.map.len() >= self.capacity {
                if let Some(oldest) = self.order.pop_front() {
                    self.map.remove(&oldest);
                }
            }
            self.order.push_back(key.clone());
        }
        self.map.insert(key, icon);
    }
}

/// Dedicated background thread that extracts and decodes Win32 icons off the UI thread.
pub struct IconWorker {
    tx: Option<Sender<IconRequest>>,
    thread: Option<JoinHandle<()>>,
}

impl IconWorker {
    pub fn start(bus: EventBus) -> Self {
        let (tx, rx) = bounded::<IconRequest>(1024);
        let handle = thread::Builder::new()
            .name("hazeldeck-icon-worker".to_string())
            .spawn(move || icon_worker_loop(rx, bus))
            .expect("failed to spawn icon worker");

        Self {
            tx: Some(tx),
            thread: Some(handle),
        }
    }

    pub fn request(&self, req: IconRequest) -> bool {
        if let Some(tx) = &self.tx {
            tx.try_send(req).is_ok()
        } else {
            false
        }
    }
}

impl Drop for IconWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn icon_worker_loop(rx: Receiver<IconRequest>, bus: EventBus) {
    // COM STA is required by SHGetFileInfoW to resolve .lnk shortcut icons & Shell handlers!
    let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
    while let Ok(req) = rx.recv() {
        if let Some(icon) = extract_exe_icon_bgra(&req.exe_path, &req.app_key, req.dpi_bucket) {
            bus.emit(ShellEvent::IconReady(icon));
        }
    }
    if com_ok {
        unsafe { CoUninitialize() };
    }
}

fn extract_exe_icon_bgra(exe_path: &str, app_key: &str, dpi_bucket: u32) -> Option<IconData> {
    if app_key.eq_ignore_ascii_case("hazeldeck.exe")
        || exe_path.to_ascii_lowercase().ends_with("\\hazeldeck.exe")
        || exe_path.eq_ignore_ascii_case("hazeldeck.exe")
    {
        return load_embedded_hazeldeck_icon_bgra(app_key, dpi_bucket)
            .or_else(|| Some(render_hazeldeck_brand_icon_bgra(app_key, dpi_bucket)));
    }

    // Resolve Steam rungameid:// icons from Steam's local librarycache or fall back to steam.exe
    if let Some(app_id) = exe_path.strip_prefix("steam://rungameid/") {
        if let Some(resolved) = resolve_steam_icon_path(app_id.trim()) {
            let lower = resolved.to_ascii_lowercase();
            let is_image = lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".png");
            if let Some(icon) = extract_shell_icon_for_path(&resolved, app_key, dpi_bucket, is_image)
            {
                return Some(icon);
            }
        }
        return None;
    }

    // For .url Internet/Game shortcuts, check explicit `IconFile=` first
    if exe_path.to_ascii_lowercase().ends_with(".url") {
        if let Some(icon_file) = parse_url_icon_file(exe_path) {
            if let Some(icon) = extract_shell_icon_for_path(&icon_file, app_key, dpi_bucket, false)
            {
                return Some(icon);
            }
        }
    }

    // For MSIX/Store WindowsApps .exe paths (e.g. Phone Link, iCloud, WhatsApp), resolve to
    // their `shell:AppsFolder\<AUMID>` URI first so we extract the crisp packaged app icon
    // instead of hitting WindowsApps ACLs or a generic exe icon.
    if crate::platform::win_events::is_windows_apps_package_path(exe_path) {
        if let Some(shell_uri) =
            crate::platform::win_events::resolve_windows_apps_to_shell_uri(exe_path)
        {
            if let Some(icon) =
                extract_shell_icon_for_path(&shell_uri, app_key, dpi_bucket, true)
            {
                return Some(icon);
            }
        }
    }

    let lower = exe_path.to_ascii_lowercase();
    let is_uwp_or_img = lower.starts_with("shell:appsfolder\\")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".bmp");
    extract_shell_icon_for_path(exe_path, app_key, dpi_bucket, is_uwp_or_img)
}

fn resolve_steam_icon_path(app_id: &str) -> Option<String> {
    let mut steam_roots = Vec::new();
    // Check Steam's real install directory from HKCU\Software\Valve\Steam\SteamPath first
    {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
        use windows::core::w;
        let mut buf = [0u16; 512];
        let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Valve\\Steam"),
                w!("SteamPath"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut bytes),
            )
        };
        if status.0 == 0 && bytes >= 2 {
            let len = (bytes as usize / 2).saturating_sub(1);
            let s = String::from_utf16_lossy(&buf[..len]).trim().replace('/', "\\");
            if !s.is_empty() {
                steam_roots.push(std::path::PathBuf::from(s));
            }
        }
    }
    let default_root = std::env::var("ProgramFiles(x86)")
        .map(|p| std::path::PathBuf::from(p).join("Steam"))
        .unwrap_or_else(|_| std::path::PathBuf::from(r"C:\Program Files (x86)\Steam"));
    if !steam_roots.iter().any(|r| r == &default_root) {
        steam_roots.push(default_root);
    }

    for steam_root in &steam_roots {
        let cache = steam_root.join("appcache").join("librarycache");
        // 1. Classic `<id>_icon.jpg`
        let direct = cache.join(format!("{app_id}_icon.jpg"));
        if direct.exists() {
            return Some(direct.to_string_lossy().into_owned());
        }
        // 2. Modern Steam nested folder `<id>/...`
        let nested = cache.join(app_id);
        if let Ok(entries) = std::fs::read_dir(&nested) {
            let mut hash_icon: Option<std::path::PathBuf> = None;
            let mut logo_fallback: Option<std::path::PathBuf> = None;
            for entry in entries.flatten() {
                let p = entry.path();
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                let is_img = lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".png")
                    || lower.ends_with(".ico");
                if !is_img {
                    continue;
                }
                if lower.contains("icon") {
                    return Some(p.to_string_lossy().into_owned());
                }
                // Modern Steam stores the square game icon as `<40-char-sha1>.jpg`
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if (stem.len() == 40 || stem.len() == 32)
                    && stem.chars().all(|c| c.is_ascii_hexdigit())
                {
                    hash_icon = Some(p);
                } else if logo_fallback.is_none()
                    && (lower.contains("logo") || lower.contains("header"))
                {
                    logo_fallback = Some(p);
                }
            }
            if let Some(p) = hash_icon.or(logo_fallback) {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }

    // 3. Fallback to steam.exe icon so Steam games still look crisp
    for steam_root in &steam_roots {
        let steam_exe = steam_root.join("steam.exe");
        if steam_exe.exists() {
            return Some(steam_exe.to_string_lossy().into_owned());
        }
    }
    None
}

fn parse_url_icon_file(url_path: &str) -> Option<String> {
    let content = std::fs::read_to_string(url_path).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("IconFile=")
            .or_else(|| trimmed.strip_prefix("iconfile="))
        {
            let clean = rest.trim().trim_matches('"');
            if !clean.is_empty() && std::path::Path::new(clean).exists() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn extract_shell_icon_for_path(
    exe_path: &str,
    app_key: &str,
    dpi_bucket: u32,
    prefer_tile_image: bool,
) -> Option<IconData> {
    let path_w: Vec<u16> = OsStr::new(exe_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // 1. Primary path: modern Windows Shell IShellItemImageFactory (64x64 crisp high-DPI icons
    //    for .lnk shortcuts, MSIX/Store apps, .exe, folders, images, and .url files).
    //    For UWP/MSIX `shell:AppsFolder\...` apps, SIIGBF_ICONONLY often fails or returns
    //    empty because Store apps use tile assets, so we try SIIGBF_BIGGERSIZEOK first.
    if let Ok(factory) = unsafe {
        SHCreateItemFromParsingName::<PCWSTR, _, IShellItemImageFactory>(
            PCWSTR(path_w.as_ptr()),
            None,
        )
    } {
        let flag_attempts = if prefer_tile_image {
            [
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
                SIIGBF_BIGGERSIZEOK,
                SIIGBF_RESIZETOFIT,
            ]
        } else {
            [
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                SIIGBF_BIGGERSIZEOK,
                SIIGBF_RESIZETOFIT,
            ]
        };
        for flags in flag_attempts {
            if let Ok(hbmp) = unsafe { factory.GetImage(SIZE { cx: 64, cy: 64 }, flags) } {
                let decoded = hbitmap_to_premultiplied_bgra(hbmp, app_key, dpi_bucket);
                unsafe {
                    let _ = DeleteObject(hbmp);
                }
                if decoded.is_some() {
                    return decoded;
                }
            }
        }
    }

    if prefer_tile_image {
        // SHGetFileInfoW cannot resolve `shell:AppsFolder\...` paths and would return a generic blank icon.
        return None;
    }

    // 2. Fallback: classic SHGetFileInfoW
    let mut shfi = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(path_w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut shfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res != 0 && !shfi.hIcon.0.is_null() {
        let decoded = hicon_to_premultiplied_bgra(shfi.hIcon, app_key, dpi_bucket);
        unsafe {
            let _ = DestroyIcon(shfi.hIcon);
        }
        if decoded.is_some() {
            return decoded;
        }
    }

    // 3. Final fallback for restricted/virtual paths: extension-based file icon
    let mut shfi_attr = SHFILEINFOW::default();
    let res_attr = unsafe {
        SHGetFileInfoW(
            PCWSTR(path_w.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut shfi_attr),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if res_attr != 0 && !shfi_attr.hIcon.0.is_null() {
        let decoded = hicon_to_premultiplied_bgra(shfi_attr.hIcon, app_key, dpi_bucket);
        unsafe {
            let _ = DestroyIcon(shfi_attr.hIcon);
        }
        return decoded;
    }

    None
}

fn hbitmap_to_premultiplied_bgra(hbmp: HBITMAP, app_key: &str, dpi_bucket: u32) -> Option<IconData> {
    if hbmp.0.is_null() {
        return None;
    }
    unsafe {
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            hbmp,
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut BITMAP as *mut _),
        );
        if got <= 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return None;
        }
        let w = bm.bmWidth as u32;
        let h = bm.bmHeight as u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        bmi.bmiHeader.biHeight = -(h as i32); // top-down DIB
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let hdc = CreateCompatibleDC(None);
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            h,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(hdc);
        if lines <= 0 {
            return None;
        }

        let has_any_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
        if !has_any_alpha {
            // Legacy 24-bit bitmap with zero alpha channel: make opaque so it stays visible.
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
        } else {
            // Premultiply straight alpha for Direct2D.
            for px in bgra.chunks_exact_mut(4) {
                let a = px[3] as u16;
                if a < 255 {
                    px[0] = ((px[0] as u16 * a) / 255) as u8;
                    px[1] = ((px[1] as u16 * a) / 255) as u8;
                    px[2] = ((px[2] as u16 * a) / 255) as u8;
                }
            }
        }

        let (tw, th, tbgra) = trim_transparent_icon_margin(w, h, bgra);
        Some(IconData {
            app_key: app_key.to_string(),
            dpi_bucket,
            width: tw,
            height: th,
            bgra: tbgra,
        })
    }
}

fn hicon_to_premultiplied_bgra(hicon: HICON, app_key: &str, dpi_bucket: u32) -> Option<IconData> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;

        let color_bmp = info.hbmColor;
        let mask_bmp = info.hbmMask;

        let result = if !color_bmp.0.is_null() {
            let mut bm = BITMAP::default();
            let got = GetObjectW(
                color_bmp,
                size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut _),
            );
            if got > 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                let w = bm.bmWidth as u32;
                let h = bm.bmHeight as u32;
                let mut bgra = vec![0u8; (w * h * 4) as usize];

                let mut bmi = BITMAPINFO::default();
                bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = w as i32;
                bmi.bmiHeader.biHeight = -(h as i32); // top-down DIB
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB.0;

                let hdc = CreateCompatibleDC(None);
                let lines = GetDIBits(
                    hdc,
                    color_bmp,
                    0,
                    h,
                    Some(bgra.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                let _ = DeleteDC(hdc);

                if lines > 0 {
                    // Legacy non-alpha icons have a == 0 on every pixel; derive alpha from mask_bmp
                    // so they don't get premultiplied into invisible pixels.
                    let has_any_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
                    if !has_any_alpha && !mask_bmp.0.is_null() {
                        let mut mask_buf = vec![0u8; (w * h * 4) as usize];
                        let hdc_m = CreateCompatibleDC(None);
                        let m_lines = GetDIBits(
                            hdc_m,
                            mask_bmp,
                            0,
                            h,
                            Some(mask_buf.as_mut_ptr() as *mut _),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        let _ = DeleteDC(hdc_m);
                        if m_lines > 0 {
                            for (px, mpx) in bgra.chunks_exact_mut(4).zip(mask_buf.chunks_exact(4)) {
                                px[3] = if mpx[0] == 0 { 255 } else { 0 };
                            }
                        } else {
                            for px in bgra.chunks_exact_mut(4) {
                                px[3] = 255;
                            }
                        }
                    }

                    // Premultiply RGB by alpha for Direct2D compatibility.
                    for px in bgra.chunks_exact_mut(4) {
                        let a = px[3] as u16;
                        if a < 255 {
                            px[0] = ((px[0] as u16 * a) / 255) as u8;
                            px[1] = ((px[1] as u16 * a) / 255) as u8;
                            px[2] = ((px[2] as u16 * a) / 255) as u8;
                        }
                    }
                    let (tw, th, tbgra) = trim_transparent_icon_margin(w, h, bgra);
                    Some(IconData {
                        app_key: app_key.to_string(),
                        dpi_bucket,
                        width: tw,
                        height: th,
                        bgra: tbgra,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if !color_bmp.0.is_null() {
            let _ = DeleteObject(color_bmp);
        }
        if !mask_bmp.0.is_null() {
            let _ = DeleteObject(mask_bmp);
        }
        result
    }
}

/// Crops excess uniform transparent padding around square icons (such as macOS-style squircle
/// `.ico`/`.png` artwork that ships with a ~10% outer shadow margin) so they fill their Dock
/// tile crisply at full size without looking shrunken inside a second box.
fn trim_transparent_icon_margin(w: u32, h: u32, bgra: Vec<u8>) -> (u32, u32, Vec<u8>) {
    if w < 16 || h < 16 || bgra.len() < (w as usize) * (h as usize) * 4 {
        return (w, h, bgra);
    }
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;

    for y in 0..h {
        let row_off = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let a = bgra[row_off + (x as usize) * 4 + 3];
            if a >= 18 {
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
            }
        }
    }

    if min_x > max_x || min_y > max_y {
        return (w, h, bgra);
    }

    let content_w = max_x - min_x + 1;
    let content_h = max_y - min_y + 1;
    let max_dim = content_w.max(content_h);

    // Only trim if there is meaningful transparent padding (> 6% of image size)
    let margin_x = w.saturating_sub(max_dim);
    let margin_y = h.saturating_sub(max_dim);
    if margin_x.min(margin_y) < (w.min(h) / 16).max(2) {
        return (w, h, bgra);
    }

    // Center a square crop around the opaque content with a 1px anti-alias rim
    let side = (max_dim + 2).min(w).min(h);
    let cx = (min_x + max_x) / 2;
    let cy = (min_y + max_y) / 2;
    let x0 = cx.saturating_sub(side / 2).min(w - side);
    let y0 = cy.saturating_sub(side / 2).min(h - side);

    let mut out = vec![0u8; (side as usize) * (side as usize) * 4];
    let src_stride = (w as usize) * 4;
    let dst_stride = (side as usize) * 4;
    for row in 0..side as usize {
        let s = (y0 as usize + row) * src_stride + (x0 as usize) * 4;
        let d = row * dst_stride;
        out[d..d + dst_stride].copy_from_slice(&bgra[s..s + dst_stride]);
    }
    (side, side, out)
}

/// Loads the embedded multi-resolution HazelDeck icon (resource ID 1) directly from the executable.
fn load_embedded_hazeldeck_icon_bgra(app_key: &str, dpi_bucket: u32) -> Option<IconData> {
    unsafe {
        let hinstance = GetModuleHandleW(None).ok()?;
        let sz = if dpi_bucket >= 144 { 128 } else { 64 };
        let handle = LoadImageW(
            hinstance,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            sz,
            sz,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        let hicon = HICON(handle.0);
        let data = hicon_to_premultiplied_bgra(hicon, app_key, dpi_bucket);
        let _ = DestroyIcon(hicon);
        data
    }
}

/// Fallback: synthesizes a 64x64 premultiplied BGRA8 HazelDeck squircle app icon
/// (obsidian charcoal + warm hazelnut gold) if the embedded `.ico` resource is unavailable.
fn render_hazeldeck_brand_icon_bgra(app_key: &str, dpi_bucket: u32) -> IconData {
    const SZ: usize = 64;
    let mut bgra = vec![0u8; SZ * SZ * 4];

    // Rounded-rect SDF centered at (0, 0) with half-extents (hx, hy) and corner radius r
    let sd_rrect = |px: f32, py: f32, hx: f32, hy: f32, r: f32| -> f32 {
        let qx = px.abs() - hx + r;
        let qy = py.abs() - hy + r;
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        outside + inside - r
    };

    for y in 0..SZ {
        for x in 0..SZ {
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = (x as f32 + (sx as f32 + 0.5) * 0.25) / (SZ as f32) * 2.0 - 1.0;
                    let fy = (y as f32 + (sy as f32 + 0.5) * 0.25) / (SZ as f32) * 2.0 - 1.0;

                    let d_outer = sd_rrect(fx, fy, 0.88, 0.88, 0.36);
                    if d_outer > 0.0 {
                        continue;
                    }

                    // Warm obsidian charcoal gradient matching the HazelDeck icon
                    let t = ((fx + fy) * 0.35 + 0.5).clamp(0.0, 1.0);
                    let mut r = 42.0 + (24.0 - 42.0) * t;
                    let mut g = 44.0 + (25.0 - 44.0) * t;
                    let mut b = 49.0 + (29.0 - 49.0) * t;

                    // Subtle warm champagne glass sheen
                    let sheen = ((0.65 - (fx * 0.4 + fy * 0.85)) * 0.40).clamp(0.0, 1.0);
                    r += sheen * 44.0;
                    g += sheen * 36.0;
                    b += sheen * 24.0;

                    // Crisp 1px champagne-gold inner border rim
                    if d_outer > -0.055 {
                        r = r * 0.55 + 224.0 * 0.45;
                        g = g * 0.55 + 178.0 * 0.45;
                        b = b * 0.55 + 118.0 * 0.45;
                    }

                    // Stylized HazelDeck emblem: 3 warm gold tiles above a dock pill bar
                    let d_dock_pill = sd_rrect(fx, fy - 0.38, 0.52, 0.11, 0.09);
                    let d_tile_l = sd_rrect(fx + 0.32, fy + 0.10, 0.14, 0.14, 0.05);
                    let d_tile_c = sd_rrect(fx, fy + 0.14, 0.16, 0.16, 0.06);
                    let d_tile_r = sd_rrect(fx - 0.32, fy + 0.10, 0.14, 0.14, 0.05);

                    let glyph = d_dock_pill.min(d_tile_l).min(d_tile_c).min(d_tile_r);
                    if glyph <= 0.0 {
                        r = 224.0;
                        g = 165.0;
                        b = 82.0;
                    }

                    acc_r += r.clamp(0.0, 255.0);
                    acc_g += g.clamp(0.0, 255.0);
                    acc_b += b.clamp(0.0, 255.0);
                    acc_a += 1.0;
                }
            }

            let a_norm = acc_a / 16.0;
            if a_norm > 0.001 {
                let inv = 1.0 / acc_a;
                let r = (acc_r * inv * a_norm).round().clamp(0.0, 255.0) as u8;
                let g = (acc_g * inv * a_norm).round().clamp(0.0, 255.0) as u8;
                let b = (acc_b * inv * a_norm).round().clamp(0.0, 255.0) as u8;
                let a = (a_norm * 255.0).round().clamp(0.0, 255.0) as u8;
                let off = (y * SZ + x) * 4;
                bgra[off] = b;
                bgra[off + 1] = g;
                bgra[off + 2] = r;
                bgra[off + 3] = a;
            }
        }
    }

    IconData {
        app_key: app_key.to_string(),
        dpi_bucket,
        width: SZ as u32,
        height: SZ as u32,
        bgra,
    }
}

/// Synthesizes a crisp 64x64 4x4-supersampled macOS/Fluent glass Recycle Bin icon
/// Renders a crisp, transparent-background Fluent/macOS-style Recycle Bin glyph
/// with distinct Empty vs Full visual states so it seats cleanly inside the Dock's
/// Adaptive Tinted squircle tile without double-boxing.
pub fn render_recycle_bin_icon_bgra(full: bool, dpi_bucket: u32) -> IconData {
    const SZ: usize = 64;
    let mut bgra = vec![0u8; SZ * SZ * 4];

    let sd_rrect = |px: f32, py: f32, hx: f32, hy: f32, r: f32| -> f32 {
        let qx = px.abs() - hx + r;
        let qy = py.abs() - hy + r;
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        outside + inside - r
    };

    for y in 0..SZ {
        for x in 0..SZ {
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = (x as f32 + (sx as f32 + 0.5) * 0.25) / (SZ as f32) * 2.0 - 1.0;
                    let fy = (y as f32 + (sy as f32 + 0.5) * 0.25) / (SZ as f32) * 2.0 - 1.0;

                    // Tapered bin body + lid + handle sized to fill the icon canvas cleanly
                    let taper = ((fy + 0.45) * 0.14).clamp(0.0, 0.19);
                    let bin_half_w = 0.58 - taper;
                    let d_body = sd_rrect(fx, fy - 0.16, bin_half_w, 0.58, 0.12);
                    let in_body = d_body <= 0.0 && fy >= -0.34;
                    let d_lid = sd_rrect(fx, fy + 0.48, 0.66, 0.085, 0.055);
                    let d_handle = sd_rrect(fx, fy + 0.65, 0.24, 0.07, 0.045);

                    let mut hit = false;
                    let mut r = 0.0_f32;
                    let mut g = 0.0_f32;
                    let mut b = 0.0_f32;

                    if full {
                        // Crumpled paper peeking above the bin rim when non-empty
                        let p1 = ((fx + 0.18).powi(2) + (fy + 0.34).powi(2)).sqrt() - 0.23;
                        let p2 = ((fx - 0.16).powi(2) + (fy + 0.28).powi(2)).sqrt() - 0.21;
                        if (p1 <= 0.0 || p2 <= 0.0) && fy <= 0.05 {
                            let shade = ((fy + 0.55) * 0.6).clamp(0.0, 1.0);
                            r = 236.0 - shade * 24.0;
                            g = 242.0 - shade * 20.0;
                            b = 250.0 - shade * 14.0;
                            hit = true;
                        }
                    }

                    if in_body {
                        // Subtle horizontal metallic sheen + 3 crisp vertical ribs
                        let horiz = 1.0 - (fx.abs() / bin_half_w.max(0.01)).powi(2) * 0.16;
                        let vert = ((fy + 0.34) / 1.08).clamp(0.0, 1.0);
                        let on_rib = (fx.abs() < 0.045
                            || (fx - 0.23).abs() < 0.04
                            || (fx + 0.23).abs() < 0.04)
                            && fy >= -0.18
                            && fy <= 0.56;
                        let on_rim = d_body > -0.045 || (fy >= -0.34 && fy <= -0.29);
                        if on_rib {
                            r = 96.0;
                            g = 108.0;
                            b = 124.0;
                        } else if on_rim {
                            r = 126.0;
                            g = 138.0;
                            b = 154.0;
                        } else if full {
                            r = (212.0 - vert * 34.0) * horiz;
                            g = (222.0 - vert * 32.0) * horiz;
                            b = (234.0 - vert * 28.0) * horiz;
                        } else {
                            r = (196.0 - vert * 36.0) * horiz;
                            g = (206.0 - vert * 34.0) * horiz;
                            b = (218.0 - vert * 30.0) * horiz;
                        }
                        hit = true;
                    } else if d_lid <= 0.0 || d_handle <= 0.0 {
                        let on_edge = (d_lid <= 0.0 && d_lid > -0.03)
                            || (d_handle <= 0.0 && d_handle > -0.03);
                        if on_edge {
                            r = 132.0;
                            g = 144.0;
                            b = 160.0;
                        } else {
                            r = 226.0;
                            g = 234.0;
                            b = 244.0;
                        }
                        hit = true;
                    }

                    if hit {
                        acc_r += r.clamp(0.0, 255.0);
                        acc_g += g.clamp(0.0, 255.0);
                        acc_b += b.clamp(0.0, 255.0);
                        acc_a += 1.0;
                    }
                }
            }

            let a_norm = acc_a / 16.0;
            if a_norm > 0.001 {
                let inv = 1.0 / acc_a;
                let r = (acc_r * inv * a_norm).round().clamp(0.0, 255.0) as u8;
                let g = (acc_g * inv * a_norm).round().clamp(0.0, 255.0) as u8;
                let b = (acc_b * inv * a_norm).round().clamp(0.0, 255.0) as u8;
                let a = (a_norm * 255.0).round().clamp(0.0, 255.0) as u8;
                let off = (y * SZ + x) * 4;
                bgra[off] = b;
                bgra[off + 1] = g;
                bgra[off + 2] = r;
                bgra[off + 3] = a;
            }
        }
    }

    IconData {
        app_key: if full {
            "__recycle_bin_full__".to_string()
        } else {
            "__recycle_bin_empty__".to_string()
        },
        dpi_bucket,
        width: SZ as u32,
        height: SZ as u32,
        bgra,
    }
}
