use std::ffi::c_void;
use std::fs;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use tracing::{info, warn};
use windows::Win32::Foundation::{BOOL, GENERIC_WRITE, HANDLE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SRCCOPY,
    SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng,
    GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumWindows, GWL_EXSTYLE, GetCursorInfo,
    GetIconInfo, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, ICONINFO, IsIconic, IsWindowVisible, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TOOLWINDOW,
};
use windows::core::{HSTRING, PCWSTR};

use crate::config::ScreenshotFormat;

/// Captured image in top-down premultiplied BGRA8 format (ready for Direct2D and WIC).
#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Top-level capturable window metadata in Z-order (front-to-back).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct CapturableWindow {
    pub hwnd: isize,
    pub title: String,
    pub rect: RECT,
}

/// Returns the combined virtual desktop bounds across all monitors in physical pixels.
pub fn virtual_screen_rect() -> RECT {
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

/// Captures a rectangle in virtual-screen physical pixel coordinates.
pub fn capture_screen_rect(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    include_cursor: bool,
) -> Option<CapturedImage> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let w = width as u32;
    let h = height as u32;

    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            warn!("capture_screen_rect: GetDC(NULL) failed");
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            ReleaseDC(HWND::default(), screen_dc);
            return None;
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbitmap = match CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bmp) => bmp,
            Err(err) => {
                warn!(error = %err, "CreateDIBSection failed");
                let _ = DeleteDC(mem_dc);
                ReleaseDC(HWND::default(), screen_dc);
                return None;
            }
        };

        let old_obj = SelectObject(mem_dc, hbitmap);
        let blt_res = BitBlt(
            mem_dc,
            0,
            0,
            width,
            height,
            screen_dc,
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        );

        if blt_res.is_ok() && include_cursor {
            let mut ci = CURSORINFO {
                cbSize: size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            if GetCursorInfo(&mut ci).is_ok()
                && (ci.flags.0 & CURSOR_SHOWING.0) != 0
                && !ci.hCursor.0.is_null()
            {
                let mut ii = ICONINFO::default();
                let (hot_x, hot_y) = if GetIconInfo(ci.hCursor, &mut ii).is_ok() {
                    if !ii.hbmColor.0.is_null() {
                        let _ = DeleteObject(ii.hbmColor);
                    }
                    if !ii.hbmMask.0.is_null() {
                        let _ = DeleteObject(ii.hbmMask);
                    }
                    (ii.xHotspot as i32, ii.yHotspot as i32)
                } else {
                    (0, 0)
                };
                let cx = ci.ptScreenPos.x - left - hot_x;
                let cy = ci.ptScreenPos.y - top - hot_y;
                let _ = DrawIconEx(mem_dc, cx, cy, ci.hCursor, 0, 0, 0, None, DI_NORMAL);
            }
        }

        let byte_len = (w as usize) * (h as usize) * 4;
        let mut bgra = vec![0u8; byte_len];
        if blt_res.is_ok() && !bits.is_null() {
            std::ptr::copy_nonoverlapping(bits as *const u8, bgra.as_mut_ptr(), byte_len);
            // GDI BitBlt leaves the alpha channel undefined (often 0). Force opaque 0xFF.
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }

        SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(hbitmap);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);

        if blt_res.is_err() {
            return None;
        }

        Some(CapturedImage {
            width: w,
            height: h,
            bgra,
        })
    }
}

/// Crops a sub-rectangle `(x, y, w, h)` from an existing `CapturedImage` (pixel coordinates
/// relative to the source image's top-left corner).
pub fn crop_captured_image(
    src: &CapturedImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> Option<CapturedImage> {
    if src.width == 0 || src.height == 0 || w == 0 || h == 0 {
        return None;
    }
    let x0 = x.min(src.width.saturating_sub(1));
    let y0 = y.min(src.height.saturating_sub(1));
    let cw = w.min(src.width - x0);
    let ch = h.min(src.height - y0);
    if cw == 0 || ch == 0 {
        return None;
    }

    let mut out = vec![0u8; (cw as usize) * (ch as usize) * 4];
    let src_stride = (src.width as usize) * 4;
    let dst_stride = (cw as usize) * 4;
    for row in 0..ch as usize {
        let s_off = (y0 as usize + row) * src_stride + (x0 as usize) * 4;
        let d_off = row * dst_stride;
        out[d_off..d_off + dst_stride].copy_from_slice(&src.bgra[s_off..s_off + dst_stride]);
    }
    Some(CapturedImage {
        width: cw,
        height: ch,
        bgra: out,
    })
}

/// Wraps a captured window image in a macOS-style transparent canvas with soft drop shadow
/// and subtle rounded corners.
pub fn apply_macos_window_shadow(
    img: &CapturedImage,
    padding_px: u32,
    corner_radius_px: f32,
) -> CapturedImage {
    if padding_px == 0 || img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let pad = padding_px;
    let out_w = img.width + pad * 2;
    let out_h = img.height + pad * 2;
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];

    // Shadow parameters (macOS-like soft ambient + key shadow shifted slightly down)
    let shadow_offset_y = (pad as f32 * 0.28).max(4.0);
    let shadow_spread = (pad as f32 * 0.72).max(10.0);
    let max_shadow_alpha = 0.44f32;

    let win_left = pad as f32;
    let win_top = pad as f32;
    let win_right = (pad + img.width) as f32;
    let win_bottom = (pad + img.height) as f32;
    let radius = corner_radius_px
        .min(img.width as f32 * 0.25)
        .min(img.height as f32 * 0.25);

    for py in 0..out_h {
        let fy = py as f32 + 0.5;
        for px in 0..out_w {
            let fx = px as f32 + 0.5;
            let idx = ((py as usize) * (out_w as usize) + (px as usize)) * 4;

            // Signed distance to the rounded window rectangle
            let sd_win = rounded_rect_sdf(fx, fy, win_left, win_top, win_right, win_bottom, radius);

            // Soft drop shadow evaluated slightly below the window
            let sd_shadow = rounded_rect_sdf(
                fx,
                fy - shadow_offset_y,
                win_left,
                win_top,
                win_right,
                win_bottom,
                radius,
            );

            let shadow_a = if sd_shadow <= 0.0 {
                max_shadow_alpha
            } else if sd_shadow < shadow_spread {
                let t = 1.0 - (sd_shadow / shadow_spread);
                // Smooth cubic falloff for natural Gaussian-like penumbra
                max_shadow_alpha * t * t * (3.0 - 2.0 * t)
            } else {
                0.0
            };

            // Window foreground coverage (1px anti-aliased edge)
            let win_cov = (0.5 - sd_win).clamp(0.0, 1.0);
            if win_cov > 0.0
                && px >= pad
                && px < pad + img.width
                && py >= pad
                && py < pad + img.height
            {
                let sx = px - pad;
                let sy = py - pad;
                let s_idx = ((sy as usize) * (img.width as usize) + (sx as usize)) * 4;
                let sb = img.bgra[s_idx] as f32 / 255.0;
                let sg = img.bgra[s_idx + 1] as f32 / 255.0;
                let sr = img.bgra[s_idx + 2] as f32 / 255.0;

                // Subtle 1px hairline border on the rounded edge
                let border_mix = if sd_win > -1.1 && sd_win <= 0.2 {
                    0.18
                } else {
                    0.0
                };
                let fb = sb * (1.0 - border_mix) + border_mix;
                let fg = sg * (1.0 - border_mix) + border_mix;
                let fr = sr * (1.0 - border_mix) + border_mix;

                // Premultiplied source-over shadow (shadow color is black: 0,0,0,shadow_a)
                let final_a = win_cov + shadow_a * (1.0 - win_cov);
                out[idx] = ((fb * win_cov).clamp(0.0, 1.0) * 255.0).round() as u8;
                out[idx + 1] = ((fg * win_cov).clamp(0.0, 1.0) * 255.0).round() as u8;
                out[idx + 2] = ((fr * win_cov).clamp(0.0, 1.0) * 255.0).round() as u8;
                out[idx + 3] = (final_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            } else if shadow_a > 0.001 {
                // Pure black premultiplied shadow
                out[idx] = 0;
                out[idx + 1] = 0;
                out[idx + 2] = 0;
                out[idx + 3] = (shadow_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    CapturedImage {
        width: out_w,
        height: out_h,
        bgra: out,
    }
}

#[inline]
fn rounded_rect_sdf(
    px: f32,
    py: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> f32 {
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let hw = (right - left) * 0.5 - radius;
    let hh = (bottom - top) * 0.5 - radius;
    let qx = (px - cx).abs() - hw;
    let qy = (py - cy).abs() - hh;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - radius
}

/// Enumerates visible, non-cloaked top-level windows in Z-order (front-to-back),
/// excluding any HWND in `exclude_hwnds`.
pub fn enumerate_capturable_windows(exclude_hwnds: &[isize]) -> Vec<CapturableWindow> {
    struct EnumCtx<'a> {
        exclude: &'a [isize],
        out: Vec<CapturableWindow>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx<'_>) };
        let raw = hwnd.0 as isize;
        if ctx.exclude.contains(&raw) {
            return BOOL(1);
        }
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL(1);
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return BOOL(1);
            }

            let mut rect = RECT::default();
            let got_dwm = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rect as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
            .is_ok();
            if !got_dwm && GetWindowRect(hwnd, &mut rect).is_err() {
                return BOOL(1);
            }
            if rect.right - rect.left < 40 || rect.bottom - rect.top < 40 {
                return BOOL(1);
            }

            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return BOOL(1);
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = GetWindowTextW(hwnd, &mut buf);
            let title = String::from_utf16_lossy(&buf[..copied as usize]);
            if title == "Program Manager" || title == "Windows Input Experience" {
                return BOOL(1);
            }

            ctx.out.push(CapturableWindow {
                hwnd: raw,
                title,
                rect,
            });
        }
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        exclude: exclude_hwnds,
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.out
}

/// Resolves the screenshot output directory (expanding `%USERPROFILE%`, etc. or falling back
/// to Windows Pictures\Screenshots).
pub fn resolve_save_dir(configured: &str) -> PathBuf {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let expanded = expand_env_vars(trimmed);
        return PathBuf::from(expanded);
    }
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
            if let Some(pics) = s {
                return PathBuf::from(pics).join("Screenshots");
            }
        }
    }
    std::env::temp_dir().join("HazelDeck Screenshots")
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var = &after[..end];
            if let Ok(val) = std::env::var(var) {
                out.push_str(&val);
            } else {
                out.push('%');
                out.push_str(var);
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Generates a macOS-style timestamped screenshot filename (`Screenshot 2026-12-29 at 02.35.10.png`).
pub fn build_screenshot_path(dir: &Path, format: ScreenshotFormat) -> PathBuf {
    let st = unsafe { GetLocalTime() };
    let ext = match format {
        ScreenshotFormat::Png => "png",
        ScreenshotFormat::Jpeg => "jpg",
    };
    let base = format!(
        "Screenshot {:04}-{:02}-{:02} at {:02}.{:02}.{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    let mut candidate = dir.join(format!("{base}.{ext}"));
    let mut suffix = 2u32;
    while candidate.exists() && suffix < 1000 {
        candidate = dir.join(format!("{base} ({suffix}).{ext}"));
        suffix += 1;
    }
    candidate
}

/// Generates a macOS-style timestamped screen recording filename
/// (`Screen Recording 2026-12-29 at 02.35.10.mp4`).
pub fn build_recording_path(dir: &Path) -> PathBuf {
    let st = unsafe { GetLocalTime() };
    let base = format!(
        "Screen Recording {:04}-{:02}-{:02} at {:02}.{:02}.{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    let mut candidate = dir.join(format!("{base}.mp4"));
    let mut suffix = 2u32;
    while candidate.exists() && suffix < 1000 {
        candidate = dir.join(format!("{base} ({suffix}).mp4"));
        suffix += 1;
    }
    candidate
}

/// Encodes and saves a `CapturedImage` to disk using Windows Imaging Component (WIC).
pub fn save_captured_image(
    img: &CapturedImage,
    path: &Path,
    format: ScreenshotFormat,
) -> Result<(), String> {
    if img.width == 0 || img.height == 0 {
        return Err("cannot save empty image".to_string());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }

    // Un-premultiply alpha for clean PNG encoding (or composite onto white for JPEG).
    let mut encoded_bgra = img.bgra.clone();
    match format {
        ScreenshotFormat::Png => {
            for px in encoded_bgra.chunks_exact_mut(4) {
                let a = px[3];
                if a > 0 && a < 255 {
                    let af = a as f32 / 255.0;
                    px[0] = ((px[0] as f32 / af).clamp(0.0, 255.0)).round() as u8;
                    px[1] = ((px[1] as f32 / af).clamp(0.0, 255.0)).round() as u8;
                    px[2] = ((px[2] as f32 / af).clamp(0.0, 255.0)).round() as u8;
                }
            }
        }
        ScreenshotFormat::Jpeg => {
            // Composite premultiplied BGRA over solid white for opaque JPEG.
            for px in encoded_bgra.chunks_exact_mut(4) {
                let inv_a = 255u16 - px[3] as u16;
                px[0] = (px[0] as u16 + inv_a).min(255) as u8;
                px[1] = (px[1] as u16 + inv_a).min(255) as u8;
                px[2] = (px[2] as u16 + inv_a).min(255) as u8;
                px[3] = 255;
            }
        }
    }

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC CoCreateInstance failed: {e}"))?;

        let stream = factory
            .CreateStream()
            .map_err(|e| format!("WIC CreateStream failed: {e}"))?;
        let path_h = HSTRING::from(path.as_os_str());
        stream
            .InitializeFromFilename(PCWSTR(path_h.as_ptr()), GENERIC_WRITE.0)
            .map_err(|e| format!("WIC InitializeFromFilename failed: {e}"))?;

        let container = match format {
            ScreenshotFormat::Png => &GUID_ContainerFormatPng,
            ScreenshotFormat::Jpeg => &GUID_ContainerFormatJpeg,
        };
        let encoder = factory
            .CreateEncoder(container, std::ptr::null())
            .map_err(|e| format!("WIC CreateEncoder failed: {e}"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| format!("WIC encoder Initialize failed: {e}"))?;

        let mut frame = None;
        let mut props = None;
        encoder
            .CreateNewFrame(&mut frame, &mut props)
            .map_err(|e| format!("WIC CreateNewFrame failed: {e}"))?;
        let frame = frame.ok_or_else(|| "WIC CreateNewFrame returned None".to_string())?;
        frame
            .Initialize(props.as_ref())
            .map_err(|e| format!("WIC frame Initialize failed: {e}"))?;
        frame
            .SetSize(img.width, img.height)
            .map_err(|e| format!("WIC SetSize failed: {e}"))?;

        let mut pix_fmt = GUID_WICPixelFormat32bppBGRA;
        frame
            .SetPixelFormat(&mut pix_fmt)
            .map_err(|e| format!("WIC SetPixelFormat failed: {e}"))?;

        let stride = img.width * 4;
        frame
            .WritePixels(img.height, stride, &encoded_bgra)
            .map_err(|e| format!("WIC WritePixels failed: {e}"))?;
        frame
            .Commit()
            .map_err(|e| format!("WIC frame Commit failed: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("WIC encoder Commit failed: {e}"))?;
    }

    info!(path = %path.display(), w = img.width, h = img.height, "saved screenshot");
    Ok(())
}

/// Copies a `CapturedImage` onto the Windows clipboard as a standard `CF_DIB` bitmap so it
/// pastes cleanly into browsers, Discord, Slack, Word, Paint, etc.
pub fn copy_image_to_clipboard(img: &CapturedImage) -> bool {
    if img.width == 0 || img.height == 0 {
        return false;
    }

    const CF_DIB: u32 = 8;
    let header_size = size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = (img.width as usize) * (img.height as usize) * 4;
    let total_size = header_size + pixel_bytes;

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            warn!("copy_image_to_clipboard: OpenClipboard failed");
            return false;
        }
        let _ = EmptyClipboard();

        let hmem = match GlobalAlloc(GMEM_MOVEABLE, total_size) {
            Ok(h) => h,
            Err(err) => {
                warn!(error = %err, "GlobalAlloc failed for CF_DIB");
                let _ = CloseClipboard();
                return false;
            }
        };

        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }

        let header = BITMAPINFOHEADER {
            biSize: header_size as u32,
            biWidth: img.width as i32,
            biHeight: img.height as i32, // bottom-up DIB for maximum app compatibility
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: pixel_bytes as u32,
            ..Default::default()
        };
        std::ptr::copy_nonoverlapping(
            &header as *const BITMAPINFOHEADER as *const u8,
            ptr,
            header_size,
        );

        let dst_pixels = ptr.add(header_size);
        let stride = (img.width as usize) * 4;
        // Write bottom-up rows, compositing transparent shadow pixels onto white for apps that ignore alpha
        for y in 0..img.height as usize {
            let src_row = (img.height as usize - 1 - y) * stride;
            let dst_row = y * stride;
            for x in 0..img.width as usize {
                let s = src_row + x * 4;
                let d = dst_row + x * 4;
                let b = img.bgra[s];
                let g = img.bgra[s + 1];
                let r = img.bgra[s + 2];
                let a = img.bgra[s + 3];
                if a == 255 {
                    *dst_pixels.add(d) = b;
                    *dst_pixels.add(d + 1) = g;
                    *dst_pixels.add(d + 2) = r;
                    *dst_pixels.add(d + 3) = 255;
                } else {
                    let inv = 255u16 - a as u16;
                    *dst_pixels.add(d) = (b as u16 + inv).min(255) as u8;
                    *dst_pixels.add(d + 1) = (g as u16 + inv).min(255) as u8;
                    *dst_pixels.add(d + 2) = (r as u16 + inv).min(255) as u8;
                    *dst_pixels.add(d + 3) = 255;
                }
            }
        }

        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_DIB, HANDLE(hmem.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

/// Opens Windows File Explorer with the given screenshot file selected.
/// Uses `raw_arg` so Windows Explorer receives `/select,"<path>"` without extra escaping
/// around spaces in the filename, and falls back to opening the parent directory if needed.
pub fn reveal_in_explorer(path: &Path) {
    if path.exists() {
        let raw = format!("/select,\"{}\"", path.display());
        if Command::new("explorer.exe").raw_arg(&raw).spawn().is_ok() {
            return;
        }
    }
    if let Some(parent) = path.parent() {
        open_folder_in_explorer(parent);
    }
}

/// Opens the screenshots directory in Windows File Explorer.
pub fn open_folder_in_explorer(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    let _ = Command::new("explorer.exe").arg(dir).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_and_shadow_preserve_dimensions() {
        let img = CapturedImage {
            width: 40,
            height: 30,
            bgra: vec![200u8; 40 * 30 * 4],
        };
        let cropped = crop_captured_image(&img, 10, 5, 20, 15).expect("crop should succeed");
        assert_eq!(cropped.width, 20);
        assert_eq!(cropped.height, 15);

        let shadowed = apply_macos_window_shadow(&cropped, 12, 8.0);
        assert_eq!(shadowed.width, 44);
        assert_eq!(shadowed.height, 39);
        // Outer corner should be transparent, center should be opaque
        assert_eq!(shadowed.bgra[3], 0);
        let center_idx = ((19 * 44) + 22) * 4;
        assert_eq!(shadowed.bgra[center_idx + 3], 255);
    }

    #[test]
    fn expand_env_vars_replaces_known_keys() {
        let expanded = expand_env_vars("%USERPROFILE%\\Pictures\\Screenshots");
        assert!(expanded.ends_with("\\Pictures\\Screenshots"));
    }
}
