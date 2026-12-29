use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use tracing::info;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, IDC_ARROW, IDC_CROSS, IDC_HAND, KillTimer,
    LoadCursorW, RegisterClassW, SW_SHOW, SetCursor, SetForegroundWindow, SetTimer, ShowWindow,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, ScreenshotFormat};
use crate::platform::dpi::{dip_to_px, px_to_dip};
use crate::platform::monitors::MonitorInfo;

use super::super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::super::theme::{
    ColorRgba, FluentTokens, RADIUS_CONTROL, RADIUS_WINDOW, apply_dwm_surface_style,
    paint_glass_frame,
};
use super::capture::{
    CapturedImage, copy_image_to_clipboard, crop_captured_image, open_folder_in_explorer,
    reveal_in_explorer, save_captured_image,
};

const TOOLBAR_H_DIP: f32 = 52.0;
const CANVAS_PAD_DIP: f32 = 16.0;
const MARKUP_ANIM_TIMER_ID: usize = 89;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkupTool {
    Arrow,
    Rect,
    Pen,
    Highlight,
    Blur,
    Redact,
    Callout,
    Text,
    Crop,
}

#[derive(Debug, Clone)]
enum Annotation {
    Arrow {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [u8; 4], // BGRA
        stroke_px: f32,
    },
    Rect {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [u8; 4],
        stroke_px: f32,
    },
    Pen {
        points: Vec<(f32, f32)>,
        color: [u8; 4],
        stroke_px: f32,
    },
    Highlight {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [u8; 4],
    },
    Blur {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    Redact {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    Callout {
        x: f32,
        y: f32,
        number: u32,
        color: [u8; 4],
        radius_px: f32,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        color: [u8; 4],
        scale: u32,
    },
}

const SWATCHES: [[u8; 4]; 6] = [
    [0x44, 0x3B, 0xEF, 0xFF], // Red (#EF3B44)
    [0x0B, 0x9E, 0xF5, 0xFF], // Amber (#F59E0B)
    [0xF6, 0x82, 0x3B, 0xFF], // Blue (#3B82F6)
    [0x81, 0xB9, 0x10, 0xFF], // Emerald (#10B981)
    [0xFF, 0xFF, 0xFF, 0xFF], // White
    [0x24, 0x1F, 0x1C, 0xFF], // Charcoal
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarHit {
    Tool(MarkupTool),
    Color(usize),
    Undo,
    Copy,
    Save,
    Reveal,
    Delete,
    ConfirmDeleteYes,
    ConfirmDeleteCancel,
    Close,
}

struct MarkupState {
    hwnd: HWND,
    label_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    bitmap: Option<ID2D1Bitmap>,
    dpi: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    image: CapturedImage,
    saved_path: Option<PathBuf>,
    save_dir: PathBuf,
    format: ScreenshotFormat,
    annotations: Vec<Annotation>,
    active_tool: MarkupTool,
    active_color_idx: usize,
    dragging: bool,
    drag_start_img: (f32, f32),
    drag_cur_img: (f32, f32),
    pen_points: Vec<(f32, f32)>,
    next_callout_num: u32,
    active_text_pos: Option<(f32, f32)>,
    active_text_buf: String,
    hovered_btn: Option<ToolbarHit>,
    hover_anim: f32,
    confirm_delete: bool,
    status_toast: Option<String>,
    toolbar_hits: Vec<(D2D_RECT_F, ToolbarHit)>,
    canvas_rect_dip: D2D_RECT_F,
}

thread_local! {
    static MARKUP_STATE: RefCell<Option<MarkupState>> = const { RefCell::new(None) };
}

/// Opens (or replaces) the lazy-allocated Quick Markup editor window.
/// Destroyed completely on close so it adds 0 MB idle RAM.
pub fn open_markup_editor(
    d2d: D2dContext,
    image: CapturedImage,
    saved_path: Option<PathBuf>,
    save_dir: PathBuf,
    format: ScreenshotFormat,
    monitor: &MonitorInfo,
    tokens: FluentTokens,
    backdrop: BackdropMode,
) {
    close_markup_editor();

    let dpi = monitor.dpi.max(96);
    let mon_w_dip = px_to_dip(monitor.work_area.width(), dpi);
    let mon_h_dip = px_to_dip(monitor.work_area.height(), dpi);

    let max_w_dip = (mon_w_dip * 0.82).clamp(640.0, 1280.0);
    let max_h_dip = (mon_h_dip * 0.82).clamp(440.0, 860.0);

    let img_w_dip = px_to_dip(image.width as i32, dpi);
    let img_h_dip = px_to_dip(image.height as i32, dpi);

    let avail_w = (max_w_dip - CANVAS_PAD_DIP * 2.0).max(320.0);
    let avail_h = (max_h_dip - TOOLBAR_H_DIP - CANVAS_PAD_DIP * 2.0).max(240.0);
    let fit_scale = (avail_w / img_w_dip.max(1.0))
        .min(avail_h / img_h_dip.max(1.0))
        .min(1.0);

    let win_w_dip = (img_w_dip * fit_scale + CANVAS_PAD_DIP * 2.0).clamp(660.0, max_w_dip);
    let win_h_dip =
        (img_h_dip * fit_scale + TOOLBAR_H_DIP + CANVAS_PAD_DIP * 2.0).clamp(420.0, max_h_dip);

    let win_w_px = dip_to_px(win_w_dip.round() as i32, dpi);
    let win_h_px = dip_to_px(win_h_dip.round() as i32, dpi);
    let left_px = monitor.work_area.left + (monitor.work_area.width() - win_w_px) / 2;
    let top_px = monitor.work_area.top + (monitor.work_area.height() - win_h_px) / 2;

    let label_fmt = match d2d.create_text_format_weighted(11.5, true) {
        Ok(f) => f,
        Err(_) => return,
    };
    let icon_fmt = match d2d.create_icon_format(15.0) {
        Ok(f) => f,
        Err(_) => return,
    };
    unsafe {
        let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    let hwnd = match unsafe {
        let hinstance = GetModuleHandleW(None).ok();
        let class_name = w!("HazelDeck_ScreenshotMarkup");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(markup_wndproc),
            hInstance: hinstance.unwrap_or_default().into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        CreateWindowExW(
            WS_EX_TOPMOST,
            class_name,
            w!("HazelDeck Quick Markup"),
            WS_POPUP,
            left_px,
            top_px,
            win_w_px,
            win_h_px,
            HWND::default(),
            None,
            hinstance.unwrap_or_default(),
            None,
        )
    } {
        Ok(h) => h,
        Err(_) => return,
    };

    apply_dwm_surface_style(hwnd, tokens.is_dark, backdrop);
    let target = d2d
        .create_hwnd_target(hwnd, win_w_px as u32, win_h_px as u32, dpi)
        .ok();

    let state = MarkupState {
        hwnd,
        label_fmt,
        icon_fmt,
        target,
        bitmap: None,
        dpi,
        width_dip: win_w_dip,
        height_dip: win_h_dip,
        tokens,
        image,
        saved_path,
        save_dir,
        format,
        annotations: Vec::new(),
        active_tool: MarkupTool::Arrow,
        active_color_idx: 0,
        dragging: false,
        drag_start_img: (0.0, 0.0),
        drag_cur_img: (0.0, 0.0),
        pen_points: Vec::new(),
        next_callout_num: 1,
        active_text_pos: None,
        active_text_buf: String::new(),
        hovered_btn: None,
        hover_anim: 0.0,
        confirm_delete: false,
        status_toast: None,
        toolbar_hits: Vec::new(),
        canvas_rect_dip: D2D_RECT_F::default(),
    };

    MARKUP_STATE.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
    info!("opened lazy Quick Markup screenshot editor");
}

pub fn close_markup_editor() {
    let hwnd = MARKUP_STATE.with(|cell| cell.borrow_mut().take().map(|s| s.hwnd));
    if let Some(h) = hwnd {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

impl MarkupState {
    fn compute_canvas_rect(&self) -> D2D_RECT_F {
        let avail_left = CANVAS_PAD_DIP;
        let avail_top = TOOLBAR_H_DIP + CANVAS_PAD_DIP * 0.6;
        let avail_w = (self.width_dip - CANVAS_PAD_DIP * 2.0).max(100.0);
        let avail_h = (self.height_dip - TOOLBAR_H_DIP - CANVAS_PAD_DIP * 1.6).max(100.0);

        let iw = self.image.width.max(1) as f32;
        let ih = self.image.height.max(1) as f32;
        let scale = (avail_w / iw).min(avail_h / ih);
        let draw_w = iw * scale;
        let draw_h = ih * scale;
        let left = avail_left + (avail_w - draw_w) * 0.5;
        let top = avail_top + (avail_h - draw_h) * 0.5;
        D2D_RECT_F {
            left,
            top,
            right: left + draw_w,
            bottom: top + draw_h,
        }
    }

    fn dip_to_image(&self, x_dip: f32, y_dip: f32) -> (f32, f32) {
        let c = self.canvas_rect_dip;
        let cw = (c.right - c.left).max(1.0);
        let ch = (c.bottom - c.top).max(1.0);
        let u = ((x_dip - c.left) / cw).clamp(0.0, 1.0);
        let v = ((y_dip - c.top) / ch).clamp(0.0, 1.0);
        (u * self.image.width as f32, v * self.image.height as f32)
    }

    fn image_to_dip(&self, ix: f32, iy: f32) -> (f32, f32) {
        let c = self.canvas_rect_dip;
        let cw = (c.right - c.left).max(1.0);
        let ch = (c.bottom - c.top).max(1.0);
        let x = c.left + (ix / self.image.width.max(1) as f32) * cw;
        let y = c.top + (iy / self.image.height.max(1) as f32) * ch;
        (x, y)
    }

    fn baked_image(&self) -> CapturedImage {
        let mut out = self.image.clone();
        for ann in &self.annotations {
            bake_annotation(&mut out, ann);
        }
        out
    }

    fn apply_crop(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let lx = x0.min(x1).max(0.0) as u32;
        let ty = y0.min(y1).max(0.0) as u32;
        let rx = x0.max(x1).min(self.image.width as f32) as u32;
        let by = y0.max(y1).min(self.image.height as f32) as u32;
        if rx.saturating_sub(lx) < 8 || by.saturating_sub(ty) < 8 {
            return;
        }
        let baked = self.baked_image();
        if let Some(cropped) = crop_captured_image(&baked, lx, ty, rx - lx, by - ty) {
            self.image = cropped;
            self.annotations.clear();
            self.bitmap = None;
            self.status_toast = Some(format!("Cropped {} × {}", self.image.width, self.image.height));
        }
    }

    fn do_copy(&mut self) {
        let baked = self.baked_image();
        if copy_image_to_clipboard(&baked) {
            self.status_toast = Some("Copied to clipboard".to_string());
        }
    }

    fn do_save(&mut self) {
        let baked = self.baked_image();
        if let Some(path) = self.saved_path.clone() {
            if save_captured_image(&baked, &path, self.format).is_ok() {
                self.status_toast = Some("Saved changes".to_string());
            }
        }
    }

    fn do_delete(&mut self) -> bool {
        if let Some(path) = self.saved_path.take() {
            let _ = fs::remove_file(path);
        }
        true
    }

    fn ensure_bitmap(&mut self) {
        if self.bitmap.is_some() {
            return;
        }
        if let Some(rt) = &self.target {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let size = D2D_SIZE_U {
                width: self.image.width.max(1),
                height: self.image.height.max(1),
            };
            unsafe {
                if let Ok(bmp) = rt.CreateBitmap(
                    size,
                    Some(self.image.bgra.as_ptr() as *const _),
                    self.image.width * 4,
                    &props,
                ) {
                    self.bitmap = Some(bmp);
                }
            }
        }
    }

    fn paint(&mut self) {
        self.ensure_bitmap();
        self.canvas_rect_dip = self.compute_canvas_rect();
        self.toolbar_hits.clear();

        let Some(rt) = self.target.as_ref() else {
            return;
        };

        let w = self.width_dip;
        let h = self.height_dip;
        let tokens = self.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })));

            paint_glass_frame(rt, w, h, RADIUS_WINDOW, tokens);

            // Top toolbar divider
            if let Ok(div_brush) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.divider), None)
            {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: 12.0,
                        y: TOOLBAR_H_DIP,
                    },
                    D2D_POINT_2F {
                        x: w - 12.0,
                        y: TOOLBAR_H_DIP,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
            }

            // Left: Annotation tool buttons
            let tools = [
                (MarkupTool::Arrow, '\u{E72A}', "Arrow"),
                (MarkupTool::Rect, '\u{F16B}', "Box"),
                (MarkupTool::Pen, '\u{ED63}', "Pen"),
                (MarkupTool::Highlight, '\u{E7E6}', "Highlight"),
                (MarkupTool::Blur, '\u{E890}', "Blur"),
                (MarkupTool::Redact, '\u{ED1A}', "Redact"),
                (MarkupTool::Callout, '\u{E8EC}', "Step"),
                (MarkupTool::Text, '\u{E8D2}', "Text"),
                (MarkupTool::Crop, '\u{E7A8}', "Crop"),
            ];
            let mut x = 14.0f32;
            let btn_y = 10.0f32;
            let btn_h = 32.0f32;
            for (tool, glyph, _name) in tools {
                let r = D2D_RECT_F {
                    left: x,
                    top: btn_y,
                    right: x + 32.0,
                    bottom: btn_y + btn_h,
                };
                let active = self.active_tool == tool;
                let hovered = self.hovered_btn == Some(ToolbarHit::Tool(tool));
                self.paint_icon_btn(rt, r, glyph, active, hovered, false);
                self.toolbar_hits.push((r, ToolbarHit::Tool(tool)));
                x += 35.0;
            }

            // Color swatches
            x += 10.0;
            for (idx, bgra) in SWATCHES.iter().enumerate() {
                let r = D2D_RECT_F {
                    left: x,
                    top: btn_y + 6.0,
                    right: x + 20.0,
                    bottom: btn_y + 26.0,
                };
                let c = ColorRgba {
                    r: bgra[2] as f32 / 255.0,
                    g: bgra[1] as f32 / 255.0,
                    b: bgra[0] as f32 / 255.0,
                    a: 1.0,
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(c), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 10.0,
                            radiusY: 10.0,
                        },
                        &b,
                    );
                }
                if self.active_color_idx == idx {
                    if let Ok(ring) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None) {
                        rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: r.left - 2.0,
                                    top: r.top - 2.0,
                                    right: r.right + 2.0,
                                    bottom: r.bottom + 2.0,
                                },
                                radiusX: 12.0,
                                radiusY: 12.0,
                            },
                            &ring,
                            2.0,
                            None,
                        );
                    }
                }
                self.toolbar_hits.push((r, ToolbarHit::Color(idx)));
                x += 26.0;
            }

            // Right: Either Delete Confirmation bar or normal Action buttons
            let mut rx = w - 14.0;
            if self.confirm_delete {
                let del_r = D2D_RECT_F {
                    left: rx - 66.0,
                    top: btn_y + 2.0,
                    right: rx,
                    bottom: btn_y + btn_h - 2.0,
                };
                let del_hov = self.hovered_btn == Some(ToolbarHit::ConfirmDeleteYes);
                let del_bg = if del_hov {
                    tokens.danger
                } else {
                    tokens.danger.with_alpha(0.84)
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(del_bg), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: del_r,
                            radiusX: RADIUS_CONTROL,
                            radiusY: RADIUS_CONTROL,
                        },
                        &b,
                    );
                }
                if let Ok(fg) = rt.CreateSolidColorBrush(
                    &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255)),
                    None,
                ) {
                    let wide: Vec<u16> = "Delete".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &del_r,
                        &fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.toolbar_hits.push((del_r, ToolbarHit::ConfirmDeleteYes));
                rx -= 72.0;

                let can_r = D2D_RECT_F {
                    left: rx - 64.0,
                    top: btn_y + 2.0,
                    right: rx,
                    bottom: btn_y + btn_h - 2.0,
                };
                let can_hov = self.hovered_btn == Some(ToolbarHit::ConfirmDeleteCancel);
                let can_bg = if can_hov {
                    tokens.hover_fill
                } else {
                    tokens.card_bg
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(can_bg), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: can_r,
                            radiusX: RADIUS_CONTROL,
                            radiusY: RADIUS_CONTROL,
                        },
                        &b,
                    );
                }
                if let Ok(fg) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                {
                    let wide: Vec<u16> = "Cancel".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &can_r,
                        &fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.toolbar_hits
                    .push((can_r, ToolbarHit::ConfirmDeleteCancel));
                rx -= 72.0;

                let prompt_r = D2D_RECT_F {
                    left: (rx - 130.0).max(x + 6.0),
                    top: btn_y,
                    right: rx,
                    bottom: btn_y + btn_h,
                };
                if let Ok(pb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.danger), None) {
                    let wide: Vec<u16> = "Delete screenshot?".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &prompt_r,
                        &pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            } else {
                let actions = [
                    (ToolbarHit::Close, '\u{E8BB}', false),
                    (ToolbarHit::Delete, '\u{E74D}', true),
                    (ToolbarHit::Reveal, '\u{E8B7}', false),
                    (ToolbarHit::Save, '\u{E74E}', false),
                    (ToolbarHit::Copy, '\u{E8C8}', false),
                    (ToolbarHit::Undo, '\u{E7A7}', false),
                ];
                for (hit, glyph, danger) in actions {
                    let r = D2D_RECT_F {
                        left: rx - 34.0,
                        top: btn_y,
                        right: rx,
                        bottom: btn_y + btn_h,
                    };
                    let hovered = self.hovered_btn == Some(hit);
                    self.paint_icon_btn(rt, r, glyph, false, hovered, danger);
                    self.toolbar_hits.push((r, hit));
                    rx -= 38.0;
                }

                // Status toast in center of toolbar
                if let Some(msg) = &self.status_toast {
                    let text_rect = D2D_RECT_F {
                        left: x + 8.0,
                        top: btn_y,
                        right: (rx - 8.0).max(x + 20.0),
                        bottom: btn_y + btn_h,
                    };
                    if let Ok(tb) =
                        rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                    {
                        let wide: Vec<u16> = msg.encode_utf16().collect();
                        rt.DrawText(
                            &wide,
                            &self.label_fmt,
                            &text_rect,
                            &tb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            // Draw captured image on canvas
            let c = self.canvas_rect_dip;
            if let Some(bmp) = &self.bitmap {
                rt.DrawBitmap(
                    bmp,
                    Some(&c),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            if let Ok(border) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
            {
                rt.DrawRectangle(&c, &border, 1.0, None);
            }

            // Draw existing annotations
            for ann in &self.annotations {
                self.paint_annotation(rt, ann);
            }

            // Draw active in-progress drag preview
            if self.dragging {
                let (sx, sy) = self.drag_start_img;
                let (cx, cy) = self.drag_cur_img;
                match self.active_tool {
                    MarkupTool::Crop => {
                        let (dx0, dy0) = self.image_to_dip(sx.min(cx), sy.min(cy));
                        let (dx1, dy1) = self.image_to_dip(sx.max(cx), sy.max(cy));
                        if let Ok(b) = rt.CreateSolidColorBrush(
                            &to_d2d_color(ColorRgba {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 0.95,
                            }),
                            None,
                        ) {
                            rt.DrawRectangle(
                                &D2D_RECT_F {
                                    left: dx0,
                                    top: dy0,
                                    right: dx1,
                                    bottom: dy1,
                                },
                                &b,
                                2.0,
                                None,
                            );
                        }
                    }
                    MarkupTool::Pen => {
                        if self.pen_points.len() >= 2 {
                            let color = SWATCHES[self.active_color_idx % SWATCHES.len()];
                            let stroke = (self.image.width.max(self.image.height) as f32 / 260.0)
                                .clamp(3.0, 10.0);
                            let preview = Annotation::Pen {
                                points: self.pen_points.clone(),
                                color,
                                stroke_px: stroke,
                            };
                            self.paint_annotation(rt, &preview);
                        }
                    }
                    other => {
                        if let Some(preview) = self.make_annotation(other, sx, sy, cx, cy) {
                            self.paint_annotation(rt, &preview);
                        }
                    }
                }
            }

            // Draw active in-progress text entry preview
            if let Some((tx, ty)) = self.active_text_pos {
                let color = SWATCHES[self.active_color_idx % SWATCHES.len()];
                let preview_text = format!("{}|", self.active_text_buf);
                let scale = (self.image.width.max(self.image.height) / 480).clamp(2, 5);
                let preview = Annotation::Text {
                    x: tx,
                    y: ty,
                    text: preview_text,
                    color,
                    scale,
                };
                self.paint_annotation(rt, &preview);
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    self.target = None;
                    self.bitmap = None;
                }
            }
        }
    }

    unsafe fn paint_icon_btn(
        &self,
        rt: &ID2D1HwndRenderTarget,
        rect: D2D_RECT_F,
        glyph: char,
        active: bool,
        hovered: bool,
        danger: bool,
    ) {
        let bg = if active {
            self.tokens.accent.with_alpha(0.28)
        } else if hovered && danger {
            self.tokens.danger_soft
        } else if hovered {
            self.tokens.hover_fill
        } else {
            ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }
        };
        let lift = if hovered { self.hover_anim * 1.6 } else { 0.0 };
        let anim_rect = D2D_RECT_F {
            left: rect.left - lift * 0.5,
            top: rect.top - lift,
            right: rect.right + lift * 0.5,
            bottom: rect.bottom - lift * 0.2,
        };
        if bg.a > 0.01 {
            if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(bg), None) } {
                unsafe {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: anim_rect,
                            radiusX: RADIUS_CONTROL,
                            radiusY: RADIUS_CONTROL,
                        },
                        &b,
                    );
                }
            }
        }
        let fg = if active {
            self.tokens.accent
        } else if danger && hovered {
            self.tokens.danger
        } else {
            self.tokens.text_primary
        };
        if let Ok(fb) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(fg), None) } {
            unsafe {
                draw_fluent_glyph(rt, &self.icon_fmt, &fb, glyph, anim_rect);
            }
        }
    }

    fn make_annotation(
        &self,
        tool: MarkupTool,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    ) -> Option<Annotation> {
        let color = SWATCHES[self.active_color_idx % SWATCHES.len()];
        let stroke = (self.image.width.max(self.image.height) as f32 / 260.0).clamp(3.0, 10.0);
        match tool {
            MarkupTool::Arrow => Some(Annotation::Arrow {
                x0,
                y0,
                x1,
                y1,
                color,
                stroke_px: stroke,
            }),
            MarkupTool::Rect => Some(Annotation::Rect {
                x0,
                y0,
                x1,
                y1,
                color,
                stroke_px: stroke,
            }),
            MarkupTool::Highlight => Some(Annotation::Highlight {
                x0,
                y0,
                x1,
                y1,
                color,
            }),
            MarkupTool::Blur => Some(Annotation::Blur { x0, y0, x1, y1 }),
            MarkupTool::Redact => Some(Annotation::Redact { x0, y0, x1, y1 }),
            MarkupTool::Pen | MarkupTool::Callout | MarkupTool::Text | MarkupTool::Crop => None,
        }
    }

    unsafe fn paint_annotation(&self, rt: &ID2D1HwndRenderTarget, ann: &Annotation) {
        let scale = (self.canvas_rect_dip.right - self.canvas_rect_dip.left)
            / self.image.width.max(1) as f32;
        match ann {
            Annotation::Arrow {
                x0,
                y0,
                x1,
                y1,
                color,
                stroke_px,
            } => {
                let (x0, y0, x1, y1, color, stroke_px) = (*x0, *y0, *x1, *y1, *color, *stroke_px);
                let (dx0, dy0) = self.image_to_dip(x0, y0);
                let (dx1, dy1) = self.image_to_dip(x1, y1);
                let c = bgra_to_rgba(color, 1.0);
                if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    let sw = (stroke_px * scale).clamp(2.0, 8.0);
                    unsafe {
                        rt.DrawLine(
                            D2D_POINT_2F { x: dx0, y: dy0 },
                            D2D_POINT_2F { x: dx1, y: dy1 },
                            &b,
                            sw,
                            None,
                        );
                    }
                    let angle = (dy1 - dy0).atan2(dx1 - dx0);
                    let head = (sw * 4.2).max(12.0);
                    let a1 = angle + 2.6;
                    let a2 = angle - 2.6;
                    unsafe {
                        rt.DrawLine(
                            D2D_POINT_2F { x: dx1, y: dy1 },
                            D2D_POINT_2F {
                                x: dx1 + head * a1.cos(),
                                y: dy1 + head * a1.sin(),
                            },
                            &b,
                            sw,
                            None,
                        );
                        rt.DrawLine(
                            D2D_POINT_2F { x: dx1, y: dy1 },
                            D2D_POINT_2F {
                                x: dx1 + head * a2.cos(),
                                y: dy1 + head * a2.sin(),
                            },
                            &b,
                            sw,
                            None,
                        );
                    }
                }
            }
            Annotation::Rect {
                x0,
                y0,
                x1,
                y1,
                color,
                stroke_px,
            } => {
                let (x0, y0, x1, y1, color, stroke_px) = (*x0, *y0, *x1, *y1, *color, *stroke_px);
                let (dx0, dy0) = self.image_to_dip(x0.min(x1), y0.min(y1));
                let (dx1, dy1) = self.image_to_dip(x0.max(x1), y0.max(y1));
                let c = bgra_to_rgba(color, 1.0);
                if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    let sw = (stroke_px * scale).clamp(2.0, 8.0);
                    unsafe {
                        rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: dx0,
                                    top: dy0,
                                    right: dx1,
                                    bottom: dy1,
                                },
                                radiusX: 4.0,
                                radiusY: 4.0,
                            },
                            &b,
                            sw,
                            None,
                        );
                    }
                }
            }
            Annotation::Highlight {
                x0,
                y0,
                x1,
                y1,
                color,
            } => {
                let (x0, y0, x1, y1, color) = (*x0, *y0, *x1, *y1, *color);
                let (dx0, dy0) = self.image_to_dip(x0.min(x1), y0.min(y1));
                let (dx1, dy1) = self.image_to_dip(x0.max(x1), y0.max(y1));
                let c = bgra_to_rgba(color, 0.34);
                if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: dx0,
                                    top: dy0,
                                    right: dx1,
                                    bottom: dy1,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &b,
                        );
                    }
                }
            }
            Annotation::Pen {
                points,
                color,
                stroke_px,
            } => {
                let c = bgra_to_rgba(*color, 1.0);
                if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    let sw = (*stroke_px * scale).clamp(2.0, 8.0);
                    for pair in points.windows(2) {
                        let (dx0, dy0) = self.image_to_dip(pair[0].0, pair[0].1);
                        let (dx1, dy1) = self.image_to_dip(pair[1].0, pair[1].1);
                        unsafe {
                            rt.DrawLine(
                                D2D_POINT_2F { x: dx0, y: dy0 },
                                D2D_POINT_2F { x: dx1, y: dy1 },
                                &b,
                                sw,
                                None,
                            );
                        }
                    }
                }
            }
            Annotation::Blur { x0, y0, x1, y1 } => {
                let (dx0, dy0) = self.image_to_dip(x0.min(*x1), y0.min(*y1));
                let (dx1, dy1) = self.image_to_dip(x0.max(*x1), y0.max(*y1));
                let c = ColorRgba {
                    r: 0.72,
                    g: 0.78,
                    b: 0.88,
                    a: 0.42,
                };
                if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: dx0,
                                    top: dy0,
                                    right: dx1,
                                    bottom: dy1,
                                },
                                radiusX: 4.0,
                                radiusY: 4.0,
                            },
                            &b,
                        );
                    }
                }
            }
            Annotation::Redact { x0, y0, x1, y1 } => {
                let (dx0, dy0) = self.image_to_dip(x0.min(*x1), y0.min(*y1));
                let (dx1, dy1) = self.image_to_dip(x0.max(*x1), y0.max(*y1));
                let c = ColorRgba {
                    r: 0.08,
                    g: 0.09,
                    b: 0.11,
                    a: 0.92,
                };
                if let Ok(b) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    unsafe {
                        rt.FillRectangle(
                            &D2D_RECT_F {
                                left: dx0,
                                top: dy0,
                                right: dx1,
                                bottom: dy1,
                            },
                            &b,
                        );
                    }
                }
            }
            Annotation::Callout {
                x,
                y,
                number,
                color,
                radius_px,
            } => {
                let (dx, dy) = self.image_to_dip(*x, *y);
                let r = (*radius_px * scale).clamp(11.0, 22.0);
                let c = bgra_to_rgba(*color, 1.0);
                if let Ok(bg) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    unsafe {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: dx, y: dy },
                                radiusX: r,
                                radiusY: r,
                            },
                            &bg,
                        );
                    }
                }
                if let Ok(wb) = unsafe {
                    rt.CreateSolidColorBrush(
                        &to_d2d_color(ColorRgba::from_argb(0xFFFFFFFF)),
                        None,
                    )
                } {
                    unsafe {
                        rt.DrawEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: dx, y: dy },
                                radiusX: r,
                                radiusY: r,
                            },
                            &wb,
                            1.8,
                            None,
                        );
                        let num_w: Vec<u16> = number.to_string().encode_utf16().collect();
                        rt.DrawText(
                            &num_w,
                            &self.label_fmt,
                            &D2D_RECT_F {
                                left: dx - r,
                                top: dy - r,
                                right: dx + r,
                                bottom: dy + r,
                            },
                            &wb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
            Annotation::Text {
                x,
                y,
                text,
                color,
                scale: txt_scale,
            } => {
                let (dx, dy) = self.image_to_dip(*x, *y);
                let est_w = (text.chars().count() as f32 * (*txt_scale as f32 * 5.8 * scale)
                    + 18.0)
                    .max(44.0);
                let est_h = (*txt_scale as f32 * 9.0 * scale + 10.0).max(24.0);
                if let Ok(bg) = unsafe {
                    rt.CreateSolidColorBrush(
                        &to_d2d_color(ColorRgba {
                            r: 0.06,
                            g: 0.07,
                            b: 0.09,
                            a: 0.78,
                        }),
                        None,
                    )
                } {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: dx - 6.0,
                                    top: dy - 4.0,
                                    right: dx + est_w,
                                    bottom: dy + est_h,
                                },
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &bg,
                        );
                    }
                }
                let c = bgra_to_rgba(*color, 1.0);
                if let Ok(fg) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(c), None) } {
                    let txt_w: Vec<u16> = text.encode_utf16().collect();
                    unsafe {
                        rt.DrawText(
                            &txt_w,
                            &self.label_fmt,
                            &D2D_RECT_F {
                                left: dx,
                                top: dy - 2.0,
                                right: dx + est_w - 6.0,
                                bottom: dy + est_h,
                            },
                            &fg,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
        }
    }
}

fn bgra_to_rgba(bgra: [u8; 4], alpha: f32) -> ColorRgba {
    ColorRgba {
        r: bgra[2] as f32 / 255.0,
        g: bgra[1] as f32 / 255.0,
        b: bgra[0] as f32 / 255.0,
        a: alpha,
    }
}

/// Software-bakes an annotation directly onto `img.bgra` (premultiplied BGRA8) for lossless
/// clipboard & PNG/JPEG export.
fn bake_annotation(img: &mut CapturedImage, ann: &Annotation) {
    match ann {
        Annotation::Arrow {
            x0,
            y0,
            x1,
            y1,
            color,
            stroke_px,
        } => {
            let (x0, y0, x1, y1, color, stroke_px) = (*x0, *y0, *x1, *y1, *color, *stroke_px);
            draw_thick_line(img, x0, y0, x1, y1, stroke_px, color);
            let angle = (y1 - y0).atan2(x1 - x0);
            let head = (stroke_px * 4.5).max(16.0);
            let a1 = angle + 2.6;
            let a2 = angle - 2.6;
            draw_thick_line(
                img,
                x1,
                y1,
                x1 + head * a1.cos(),
                y1 + head * a1.sin(),
                stroke_px,
                color,
            );
            draw_thick_line(
                img,
                x1,
                y1,
                x1 + head * a2.cos(),
                y1 + head * a2.sin(),
                stroke_px,
                color,
            );
        }
        Annotation::Rect {
            x0,
            y0,
            x1,
            y1,
            color,
            stroke_px,
        } => {
            let (x0, y0, x1, y1, color, stroke_px) = (*x0, *y0, *x1, *y1, *color, *stroke_px);
            let lx = x0.min(x1);
            let rx = x0.max(x1);
            let ty = y0.min(y1);
            let by = y0.max(y1);
            draw_thick_line(img, lx, ty, rx, ty, stroke_px, color);
            draw_thick_line(img, lx, by, rx, by, stroke_px, color);
            draw_thick_line(img, lx, ty, lx, by, stroke_px, color);
            draw_thick_line(img, rx, ty, rx, by, stroke_px, color);
        }
        Annotation::Pen {
            points,
            color,
            stroke_px,
        } => {
            for pair in points.windows(2) {
                draw_thick_line(
                    img,
                    pair[0].0,
                    pair[0].1,
                    pair[1].0,
                    pair[1].1,
                    *stroke_px,
                    *color,
                );
            }
        }
        Annotation::Highlight {
            x0,
            y0,
            x1,
            y1,
            color,
        } => {
            let (x0, y0, x1, y1, color) = (*x0, *y0, *x1, *y1, *color);
            let lx = x0.min(x1).max(0.0) as u32;
            let rx = x0.max(x1).min(img.width as f32) as u32;
            let ty = y0.min(y1).max(0.0) as u32;
            let by = y0.max(y1).min(img.height as f32) as u32;
            let alpha = 0.34f32;
            for py in ty..by {
                for px in lx..rx {
                    let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                    for c in 0..3 {
                        let dst = img.bgra[idx + c] as f32;
                        let src = color[c] as f32;
                        img.bgra[idx + c] = (dst * (1.0 - alpha) + src * alpha).round() as u8;
                    }
                }
            }
        }
        Annotation::Blur { x0, y0, x1, y1 } => {
            let lx = x0.min(*x1).max(0.0) as u32;
            let rx = x0.max(*x1).min(img.width as f32) as u32;
            let ty = y0.min(*y1).max(0.0) as u32;
            let by = y0.max(*y1).min(img.height as f32) as u32;
            bake_box_blur(img, lx, ty, rx, by, 8);
        }
        Annotation::Callout {
            x,
            y,
            number,
            color,
            radius_px,
        } => {
            bake_callout_badge(img, *x, *y, *number, *color, *radius_px);
        }
        Annotation::Text {
            x,
            y,
            text,
            color,
            scale,
        } => {
            bake_bitmap_text(img, *x as i32, *y as i32, text, *color, (*scale).max(2));
        }
        Annotation::Redact { x0, y0, x1, y1 } => {
            let (x0, y0, x1, y1) = (*x0, *y0, *x1, *y1);
            let lx = x0.min(x1).max(0.0) as u32;
            let rx = x0.max(x1).min(img.width as f32) as u32;
            let ty = y0.min(y1).max(0.0) as u32;
            let by = y0.max(y1).min(img.height as f32) as u32;
            let block = 14u32;
            let mut by_y = ty;
            while by_y < by {
                let y_end = (by_y + block).min(by);
                let mut bx_x = lx;
                while bx_x < rx {
                    let x_end = (bx_x + block).min(rx);
                    let mut sum = [0u64; 3];
                    let mut cnt = 0u64;
                    for py in by_y..y_end {
                        for px in bx_x..x_end {
                            let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                            sum[0] += img.bgra[idx] as u64;
                            sum[1] += img.bgra[idx + 1] as u64;
                            sum[2] += img.bgra[idx + 2] as u64;
                            cnt += 1;
                        }
                    }
                    if cnt > 0 {
                        let avg = [(sum[0] / cnt) as u8, (sum[1] / cnt) as u8, (sum[2] / cnt) as u8];
                        for py in by_y..y_end {
                            for px in bx_x..x_end {
                                let idx =
                                    ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                                img.bgra[idx] = avg[0];
                                img.bgra[idx + 1] = avg[1];
                                img.bgra[idx + 2] = avg[2];
                            }
                        }
                    }
                    bx_x = x_end;
                }
                by_y = y_end;
            }
        }
    }
}

fn draw_thick_line(
    img: &mut CapturedImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: [u8; 4],
) {
    let r = (thickness * 0.5).max(1.0);
    let min_x = (x0.min(x1) - r - 1.0).max(0.0) as u32;
    let max_x = (x0.max(x1) + r + 1.0).min(img.width.saturating_sub(1) as f32) as u32;
    let min_y = (y0.min(y1) - r - 1.0).max(0.0) as u32;
    let max_y = (y0.max(y1) + r + 1.0).min(img.height.saturating_sub(1) as f32) as u32;

    let dx = x1 - x0;
    let dy = y1 - y0;
    let len_sq = dx * dx + dy * dy;

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let t = if len_sq > 1e-4 {
                (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let nx = x0 + t * dx;
            let ny = y0 + t * dy;
            let dist = ((fx - nx) * (fx - nx) + (fy - ny) * (fy - ny)).sqrt();
            let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                for c in 0..3 {
                    let dst = img.bgra[idx + c] as f32;
                    let src = color[c] as f32;
                    img.bgra[idx + c] = (dst * (1.0 - cov) + src * cov).round() as u8;
                }
                img.bgra[idx + 3] = 255;
            }
        }
    }
}

fn rect_contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

unsafe extern "system" fn markup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            let over_canvas = MARKUP_STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.hovered_btn.is_none())
                    .unwrap_or(false)
            });
            unsafe {
                let cursor_id = if over_canvas { IDC_CROSS } else { IDC_HAND };
                if let Ok(c) = LoadCursorW(None, cursor_id) {
                    SetCursor(c);
                    return LRESULT(1);
                }
                if let Ok(c) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(c);
                }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            MARKUP_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.paint();
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let need_repaint = MARKUP_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return false;
                };
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                if s.dragging {
                    let pt = s.dip_to_image(x, y);
                    s.drag_cur_img = pt;
                    if s.active_tool == MarkupTool::Pen {
                        let push = s
                            .pen_points
                            .last()
                            .map(|last| (pt.0 - last.0).hypot(pt.1 - last.1) >= 2.5)
                            .unwrap_or(true);
                        if push {
                            s.pen_points.push(pt);
                        }
                    }
                    return true;
                }
                let hit = s
                    .toolbar_hits
                    .iter()
                    .find(|(r, _)| rect_contains(*r, x, y))
                    .map(|(_, h)| *h);
                if hit != s.hovered_btn {
                    s.hovered_btn = hit;
                    s.hover_anim = 0.0;
                    unsafe {
                        let _ = SetTimer(hwnd, MARKUP_ANIM_TIMER_ID, 16, None);
                    }
                    return true;
                }
                false
            });
            if need_repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == MARKUP_ANIM_TIMER_ID {
                let keep_going = MARKUP_STATE.with(|cell| {
                    let mut b = cell.borrow_mut();
                    let Some(s) = b.as_mut() else {
                        return false;
                    };
                    let target = if s.hovered_btn.is_some() { 1.0 } else { 0.0 };
                    s.hover_anim += (target - s.hover_anim) * 0.34;
                    if (target - s.hover_anim).abs() < 0.02 {
                        s.hover_anim = target;
                        false
                    } else {
                        true
                    }
                });
                if !keep_going {
                    unsafe {
                        let _ = KillTimer(hwnd, MARKUP_ANIM_TIMER_ID);
                    }
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            enum ClickRes {
                None,
                Repaint,
                StartDrag,
                Close,
            }
            let res = MARKUP_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return ClickRes::None;
                };
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                if let Some((_, hit)) = s.toolbar_hits.iter().find(|(r, _)| rect_contains(*r, x, y))
                {
                    match *hit {
                        ToolbarHit::Tool(t) => {
                            s.active_tool = t;
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Color(idx) => {
                            s.active_color_idx = idx;
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Undo => {
                            s.annotations.pop();
                            s.status_toast = Some("Undid last annotation".to_string());
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Copy => {
                            s.do_copy();
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Save => {
                            s.do_save();
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Reveal => {
                            if let Some(p) = &s.saved_path {
                                reveal_in_explorer(p);
                            } else {
                                open_folder_in_explorer(&s.save_dir);
                            }
                            s.status_toast = Some("Opened folder".to_string());
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Delete => {
                            s.confirm_delete = true;
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::ConfirmDeleteYes => {
                            s.do_delete();
                            return ClickRes::Close;
                        }
                        ToolbarHit::ConfirmDeleteCancel => {
                            s.confirm_delete = false;
                            return ClickRes::Repaint;
                        }
                        ToolbarHit::Close => return ClickRes::Close,
                    }
                }
                if rect_contains(s.canvas_rect_dip, x, y) {
                    let p = s.dip_to_image(x, y);
                    if s.active_tool == MarkupTool::Callout {
                        let color = SWATCHES[s.active_color_idx % SWATCHES.len()];
                        let radius =
                            (s.image.width.max(s.image.height) as f32 / 64.0).clamp(16.0, 32.0);
                        let num = s.next_callout_num;
                        s.next_callout_num += 1;
                        s.annotations.push(Annotation::Callout {
                            x: p.0,
                            y: p.1,
                            number: num,
                            color,
                            radius_px: radius,
                        });
                        return ClickRes::Repaint;
                    }
                    if s.active_tool == MarkupTool::Text {
                        if let Some((old_x, old_y)) = s.active_text_pos.take() {
                            let committed = std::mem::take(&mut s.active_text_buf);
                            if !committed.trim().is_empty() {
                                let color = SWATCHES[s.active_color_idx % SWATCHES.len()];
                                let scale = (s.image.width.max(s.image.height) / 480).clamp(2, 5);
                                s.annotations.push(Annotation::Text {
                                    x: old_x,
                                    y: old_y,
                                    text: committed,
                                    color,
                                    scale,
                                });
                            }
                        }
                        s.active_text_pos = Some(p);
                        s.active_text_buf.clear();
                        return ClickRes::Repaint;
                    }
                    s.dragging = true;
                    s.drag_start_img = p;
                    s.drag_cur_img = p;
                    if s.active_tool == MarkupTool::Pen {
                        s.pen_points.clear();
                        s.pen_points.push(p);
                    }
                    return ClickRes::StartDrag;
                }
                ClickRes::None
            });
            match res {
                ClickRes::StartDrag => unsafe {
                    let _ = SetCapture(hwnd);
                },
                ClickRes::Repaint => unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                },
                ClickRes::Close => close_markup_editor(),
                ClickRes::None => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let finished = MARKUP_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return false;
                };
                if !s.dragging {
                    return false;
                }
                s.dragging = false;
                let (x0, y0) = s.drag_start_img;
                let (x1, y1) = s.drag_cur_img;
                if s.active_tool == MarkupTool::Pen {
                    let pts = std::mem::take(&mut s.pen_points);
                    if pts.len() >= 2 {
                        let color = SWATCHES[s.active_color_idx % SWATCHES.len()];
                        let stroke = (s.image.width.max(s.image.height) as f32 / 260.0)
                            .clamp(3.0, 10.0);
                        s.annotations.push(Annotation::Pen {
                            points: pts,
                            color,
                            stroke_px: stroke,
                        });
                    }
                } else if (x1 - x0).hypot(y1 - y0) >= 4.0 {
                    if s.active_tool == MarkupTool::Crop {
                        s.apply_crop(x0, y0, x1, y1);
                    } else if let Some(ann) = s.make_annotation(s.active_tool, x0, y0, x1, y1) {
                        s.annotations.push(ann);
                    }
                }
                true
            });
            if finished {
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
            if vk == VK_ESCAPE.0 {
                let canceled_inner = MARKUP_STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        if s.active_text_pos.is_some() {
                            s.active_text_pos = None;
                            s.active_text_buf.clear();
                            return true;
                        }
                        if s.confirm_delete {
                            s.confirm_delete = false;
                            return true;
                        }
                    }
                    false
                });
                if canceled_inner {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else {
                    close_markup_editor();
                }
                return LRESULT(0);
            }
            if vk == VK_BACK.0 {
                let handled = MARKUP_STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        if s.active_text_pos.is_some() {
                            s.active_text_buf.pop();
                            return true;
                        }
                    }
                    false
                });
                if handled {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
            }
            if vk == VK_DELETE.0 {
                MARKUP_STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        s.confirm_delete = true;
                    }
                });
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
            let (repaint, should_close) = MARKUP_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return (false, false);
                };
                if s.confirm_delete && vk == VK_RETURN.0 {
                    s.do_delete();
                    return (false, true);
                }
                if ctrl && vk == b'Z' as u16 {
                    s.annotations.pop();
                    s.status_toast = Some("Undid last annotation".to_string());
                    return (true, false);
                }
                if ctrl && vk == b'C' as u16 {
                    s.do_copy();
                    return (true, false);
                }
                if ctrl && vk == b'S' as u16 {
                    s.do_save();
                    return (true, false);
                }
                if vk == VK_RETURN.0 {
                    if let Some((tx, ty)) = s.active_text_pos.take() {
                        let committed = std::mem::take(&mut s.active_text_buf);
                        if !committed.trim().is_empty() {
                            let color = SWATCHES[s.active_color_idx % SWATCHES.len()];
                            let scale = (s.image.width.max(s.image.height) / 480).clamp(2, 5);
                            s.annotations.push(Annotation::Text {
                                x: tx,
                                y: ty,
                                text: committed,
                                color,
                                scale,
                            });
                        }
                        return (true, false);
                    }
                    s.do_save();
                    s.do_copy();
                    return (true, false);
                }
                (false, false)
            });
            if should_close {
                close_markup_editor();
            } else if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch_u32 = wparam.0 as u32;
            if ch_u32 >= 32 && ch_u32 != 127 {
                let repaint = MARKUP_STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        if s.active_text_pos.is_some() && s.active_text_buf.len() < 80 {
                            if let Some(ch) = char::from_u32(ch_u32) {
                                s.active_text_buf.push(ch);
                                return true;
                            }
                        }
                    }
                    false
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close_markup_editor();
            LRESULT(0)
        }
        WM_DESTROY => {
            MARKUP_STATE.with(|cell| {
                let _ = cell.borrow_mut().take();
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}


/// Two-pass separable box blur over `[lx..rx, ty..by)` in BGRA8.
fn bake_box_blur(img: &mut CapturedImage, lx: u32, ty: u32, rx: u32, by: u32, radius: u32) {
    if lx >= rx || ty >= by || radius == 0 {
        return;
    }
    let w = img.width as usize;
    let rw = (rx - lx) as usize;
    let rh = (by - ty) as usize;
    let mut temp = vec![0u8; rw * rh * 4];
    let r = radius as i32;

    // Horizontal pass
    for y in 0..rh {
        let py = ty as usize + y;
        for x in 0..rw {
            let mut sum = [0u32; 4];
            let mut cnt = 0u32;
            for dx in -r..=r {
                let sx = (x as i32 + dx).clamp(0, rw as i32 - 1) as usize;
                let idx = (py * w + (lx as usize + sx)) * 4;
                for c in 0..4 {
                    sum[c] += img.bgra[idx + c] as u32;
                }
                cnt += 1;
            }
            let dst = (y * rw + x) * 4;
            for c in 0..4 {
                temp[dst + c] = (sum[c] / cnt) as u8;
            }
        }
    }

    // Vertical pass
    for y in 0..rh {
        let py = ty as usize + y;
        for x in 0..rw {
            let mut sum = [0u32; 4];
            let mut cnt = 0u32;
            for dy in -r..=r {
                let sy = (y as i32 + dy).clamp(0, rh as i32 - 1) as usize;
                let src = (sy * rw + x) * 4;
                for c in 0..4 {
                    sum[c] += temp[src + c] as u32;
                }
                cnt += 1;
            }
            let idx = (py * w + (lx as usize + x)) * 4;
            for c in 0..4 {
                img.bgra[idx + c] = (sum[c] / cnt) as u8;
            }
        }
    }
}

/// Bakes a numbered step callout circle with white rim and centered digits.
fn bake_callout_badge(
    img: &mut CapturedImage,
    cx: f32,
    cy: f32,
    number: u32,
    color: [u8; 4],
    radius_px: f32,
) {
    let r = radius_px.max(10.0);
    let r_out = r + 2.0;
    let x0 = (cx - r_out - 1.0).floor().max(0.0) as u32;
    let x1 = (cx + r_out + 1.0).ceil().min(img.width as f32) as u32;
    let y0 = (cy - r_out - 1.0).floor().max(0.0) as u32;
    let y1 = (cy + r_out + 1.0).ceil().min(img.height as f32) as u32;
    let white = [255u8, 255u8, 255u8, 255u8];

    for py in y0..y1 {
        for px in x0..x1 {
            let d = ((px as f32 - cx).powi(2) + (py as f32 - cy).powi(2)).sqrt();
            if d <= r_out {
                let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                let px_col = if d >= r - 1.5 { white } else { color };
                img.bgra[idx..idx + 4].copy_from_slice(&px_col);
            }
        }
    }

    let label = number.to_string();
    let scale = ((r / 7.0).round() as u32).clamp(2, 5);
    let char_w = (6 * scale) as i32;
    let text_w = label.len() as i32 * char_w - scale as i32;
    let text_h = (7 * scale) as i32;
    bake_bitmap_text_raw(
        img,
        cx.round() as i32 - text_w / 2,
        cy.round() as i32 - text_h / 2,
        &label,
        white,
        scale,
    );
}

/// Bakes a readable dark pill + 5x7 uppercase/ASCII bitmap text onto `img.bgra`.
fn bake_bitmap_text(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    text: &str,
    color: [u8; 4],
    scale: u32,
) {
    if text.is_empty() {
        return;
    }
    let s = scale.max(1) as i32;
    let pad = s * 3;
    let tw = (text.chars().count() as i32) * 6 * s;
    let th = 7 * s;
    let lx = (x - pad).max(0) as u32;
    let ty = (y - pad).max(0) as u32;
    let rx = (x + tw + pad).min(img.width as i32).max(0) as u32;
    let by = (y + th + pad).min(img.height as i32).max(0) as u32;

    for py in ty..by {
        for px in lx..rx {
            let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
            for c in 0..3 {
                img.bgra[idx + c] = ((img.bgra[idx + c] as f32) * 0.25 + 16.0 * 0.75) as u8;
            }
        }
    }
    bake_bitmap_text_raw(img, x, y, text, color, scale);
}

fn bake_bitmap_text_raw(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    text: &str,
    color: [u8; 4],
    scale: u32,
) {
    let s = scale.max(1) as i32;
    let mut cx = x;
    for ch in text.chars() {
        let rows = glyph_5x7(ch.to_ascii_uppercase());
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    for sy in 0..s {
                        for sx in 0..s {
                            let px = cx + rx * s + sx;
                            let py = y + (ry as i32) * s + sy;
                            if px >= 0
                                && py >= 0
                                && (px as u32) < img.width
                                && (py as u32) < img.height
                            {
                                let idx =
                                    ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                                img.bgra[idx..idx + 4].copy_from_slice(&color);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * s;
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b11100],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        ':' => [0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '?' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b00000, 0b00100],
        '/' => [0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b00000, 0b00000],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bake_pen_blur_callout_and_text_modify_pixels_safely() {
        let mut img = CapturedImage {
            width: 64,
            height: 64,
            bgra: vec![20u8; 64 * 64 * 4],
        };
        let red = [0x44, 0x3B, 0xEF, 0xFF];
        bake_annotation(
            &mut img,
            &Annotation::Pen {
                points: vec![(4.0, 4.0), (20.0, 20.0), (30.0, 10.0)],
                color: red,
                stroke_px: 3.0,
            },
        );
        bake_annotation(
            &mut img,
            &Annotation::Blur {
                x0: 2.0,
                y0: 2.0,
                x1: 32.0,
                y1: 32.0,
            },
        );
        bake_annotation(
            &mut img,
            &Annotation::Callout {
                x: 45.0,
                y: 45.0,
                number: 1,
                color: red,
                radius_px: 12.0,
            },
        );
        bake_annotation(
            &mut img,
            &Annotation::Text {
                x: 6.0,
                y: 44.0,
                text: "HI".to_string(),
                color: [255, 255, 255, 255],
                scale: 2,
            },
        );
        assert!(img.bgra.iter().any(|&b| b != 20));
    }
}
