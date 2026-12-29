#![allow(dead_code)]

use std::f32::consts::PI;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FILL_MODE_ALTERNATE, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};

/// Draws the custom HazelDeck emblem (twin hazelnut leaves, pointed hazelnut with
/// wavy cupule seam cutout, and pixel-snapped dock platform) centered at `(cx, cy)`.
/// Mirrors `assets/hazeldeck-topbar.svg` on a 24×24 coordinate grid using Direct2D Bézier
/// path geometry with physical-pixel snapping so edges stay razor-sharp at 100%–200% DPI.
pub unsafe fn draw_hazeldeck_logo(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let mut dpi_x = 96.0_f32;
    let mut dpi_y = 96.0_f32;
    unsafe {
        rt.GetDpi(&mut dpi_x, &mut dpi_y);
    }
    let px_scale_x = (dpi_x / 96.0).max(1.0);
    let px_scale_y = (dpi_y / 96.0).max(1.0);
    let snap_x = |v: f32| (v * px_scale_x).round() / px_scale_x;
    let snap_y = |v: f32| (v * px_scale_y).round() / px_scale_y;

    let s = snap_y(size.max(12.0));
    let scale = s / 24.0;
    let ox = snap_x(cx - s * 0.5);
    let oy = snap_y(cy - s * 0.5);
    let phys_size = s * px_scale_y;

    let pt = |x: f32, y: f32| D2D_POINT_2F {
        x: ox + x * scale,
        y: oy + y * scale,
    };

    let Ok(factory) = (unsafe { rt.GetFactory() }) else {
        return;
    };
    let Ok(geom) = (unsafe { factory.CreatePathGeometry() }) else {
        return;
    };
    let Ok(sink) = (unsafe { geom.Open() }) else {
        return;
    };

    unsafe {
        sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);

        let bez = |x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32| D2D1_BEZIER_SEGMENT {
            point1: pt(x1, y1),
            point2: pt(x2, y2),
            point3: pt(x3, y3),
        };

        // 1. Right hazelnut leaf (bold silhouette with crisp separation from nut)
        sink.BeginFigure(pt(11.2, 4.6), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&bez(12.6, 2.1, 16.0, 1.0, 19.4, 1.5));
        sink.AddBezier(&bez(20.4, 4.8, 20.1, 8.1, 18.7, 10.2));
        sink.AddBezier(&bez(17.6, 7.4, 15.0, 5.3, 12.4, 4.4));
        sink.AddBezier(&bez(11.9, 4.2, 11.5, 4.3, 11.2, 4.6));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        // 2. Left hazelnut leaf (bold companion leaf with crisp separation)
        sink.BeginFigure(pt(9.5, 5.1), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&bez(8.1, 3.7, 6.2, 3.2, 4.4, 3.6));
        sink.AddBezier(&bez(3.9, 6.1, 4.4, 8.6, 5.5, 10.5));
        sink.AddBezier(&bez(6.3, 8.1, 7.7, 6.4, 9.5, 5.1));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        // 3. Hazelnut upper body
        sink.BeginFigure(pt(12.0, 5.5), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&bez(12.8, 5.5, 13.7, 6.5, 15.1, 7.3));
        sink.AddBezier(&bez(17.6, 8.8, 19.0, 10.8, 19.0, 13.0));
        sink.AddBezier(&bez(19.0, 13.9, 18.7, 14.8, 18.1, 15.5));
        sink.AddBezier(&bez(17.1, 14.8, 16.1, 15.1, 15.2, 15.1));
        sink.AddBezier(&bez(14.1, 15.1, 13.3, 13.9, 12.0, 13.9));
        sink.AddBezier(&bez(10.7, 13.9, 9.9, 15.1, 8.8, 15.1));
        sink.AddBezier(&bez(7.9, 15.1, 6.9, 14.8, 5.9, 15.5));
        sink.AddBezier(&bez(5.3, 14.8, 5.0, 13.9, 5.0, 13.0));
        sink.AddBezier(&bez(5.0, 10.8, 6.4, 8.8, 8.9, 7.3));
        sink.AddBezier(&bez(10.3, 6.5, 11.2, 5.5, 12.0, 5.5));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        // 4. Hazelnut lower cupule base (separated by crisp wavy negative-space seam)
        sink.BeginFigure(pt(7.1, 16.5), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&bez(7.9, 16.0, 8.5, 16.3, 9.3, 16.3));
        sink.AddBezier(&bez(10.3, 16.3, 11.0, 15.3, 12.0, 15.3));
        sink.AddBezier(&bez(13.0, 15.3, 13.7, 16.3, 14.7, 16.3));
        sink.AddBezier(&bez(15.5, 16.3, 16.1, 16.0, 16.9, 16.5));
        sink.AddBezier(&bez(15.6, 17.7, 14.0, 18.2, 12.0, 18.2));
        sink.AddBezier(&bez(10.0, 18.2, 8.4, 17.7, 7.1, 16.5));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        // 5. Pixel-snapped dock platform pill (clean 2px solid pill below 20 physical px;
        //    crisp 3-dot cutout pill at >= 20 physical px for HiDPI / Settings header)
        let with_dots = phys_size >= 19.5;
        let dock_top = snap_y(oy + 19.5 * scale);
        let dock_h_px = if with_dots {
            (3.6 * scale * px_scale_y).round().max(3.0)
        } else {
            (3.0 * scale * px_scale_y).round().max(2.0)
        };
        let dock_h = dock_h_px / px_scale_y;
        let dock_bot = dock_top + dock_h;
        let dock_left = snap_x(ox + 2.5 * scale);
        let dock_right = snap_x(ox + 21.5 * scale);
        let r = dock_h * 0.5;
        let k = r * 0.552_284_8;

        let p = |x: f32, y: f32| D2D_POINT_2F { x, y };
        let b = |x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32| D2D1_BEZIER_SEGMENT {
            point1: p(x1, y1),
            point2: p(x2, y2),
            point3: p(x3, y3),
        };

        sink.BeginFigure(p(dock_left + r, dock_top), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(p(dock_right - r, dock_top));
        sink.AddBezier(&b(
            dock_right - r + k,
            dock_top,
            dock_right,
            dock_top + r - k,
            dock_right,
            dock_top + r,
        ));
        sink.AddBezier(&b(
            dock_right,
            dock_bot - r + k,
            dock_right - r + k,
            dock_bot,
            dock_right - r,
            dock_bot,
        ));
        sink.AddLine(p(dock_left + r, dock_bot));
        sink.AddBezier(&b(
            dock_left + r - k,
            dock_bot,
            dock_left,
            dock_bot - r + k,
            dock_left,
            dock_top + r,
        ));
        sink.AddBezier(&b(
            dock_left,
            dock_top + r - k,
            dock_left + r - k,
            dock_top,
            dock_left + r,
            dock_top,
        ));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        if with_dots {
            let dot_cy = (dock_top + dock_bot) * 0.5;
            let dot_r = (dock_h * 0.24).max(0.65 / px_scale_y);
            let dk = dot_r * 0.552_284_8;
            let dot_step = (3.4 * scale * px_scale_x).round() / px_scale_x;
            let mid_x = (dock_left + dock_right) * 0.5;
            for offset in [-dot_step, 0.0, dot_step] {
                let dx = mid_x + offset;
                sink.BeginFigure(p(dx, dot_cy - dot_r), D2D1_FIGURE_BEGIN_FILLED);
                sink.AddBezier(&b(
                    dx + dk,
                    dot_cy - dot_r,
                    dx + dot_r,
                    dot_cy - dk,
                    dx + dot_r,
                    dot_cy,
                ));
                sink.AddBezier(&b(
                    dx + dot_r,
                    dot_cy + dk,
                    dx + dk,
                    dot_cy + dot_r,
                    dx,
                    dot_cy + dot_r,
                ));
                sink.AddBezier(&b(
                    dx - dk,
                    dot_cy + dot_r,
                    dx - dot_r,
                    dot_cy + dk,
                    dx - dot_r,
                    dot_cy,
                ));
                sink.AddBezier(&b(
                    dx - dot_r,
                    dot_cy - dk,
                    dx - dk,
                    dot_cy - dot_r,
                    dx,
                    dot_cy - dot_r,
                ));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
        }

        if sink.Close().is_ok() {
            rt.FillGeometry(&geom, brush, None);
        }
    }
}

/// Draws a crisp 3x3 App Launcher dot grid centered at `(cx, cy)`.
pub unsafe fn draw_apps_grid(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let step = size * 0.36;
    let r = (size * 0.11).max(1.2);
    for row in -1..=1 {
        for col in -1..=1 {
            let e = D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: cx + (col as f32) * step,
                    y: cy + (row as f32) * step,
                },
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                rt.FillEllipse(&e, brush);
            }
        }
    }
}

/// Draws a crisp vector magnifying glass centered at `(cx, cy)`.
pub unsafe fn draw_search_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let r = size * 0.32;
    let ox = cx - size * 0.08;
    let oy = cy - size * 0.08;
    let stroke = (size * 0.11).clamp(1.2, 2.2);
    let e = D2D1_ELLIPSE {
        point: D2D_POINT_2F { x: ox, y: oy },
        radiusX: r,
        radiusY: r,
    };
    let d = r * 0.72;
    unsafe {
        rt.DrawEllipse(&e, brush, stroke, None);
        rt.DrawLine(
            D2D_POINT_2F { x: ox + d, y: oy + d },
            D2D_POINT_2F {
                x: cx + size * 0.42,
                y: cy + size * 0.42,
            },
            brush,
            stroke,
            None,
        );
    }
}

/// Draws a crisp macOS-style Control Center icon (two stacked pill toggles).
pub unsafe fn draw_control_center_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let w = size * 0.92;
    let h = size * 0.36;
    let gap = size * 0.14;
    let left = cx - w * 0.5;
    let top1 = cy - gap * 0.5 - h;
    let top2 = cy + gap * 0.5;
    let r = h * 0.5;
    let knob_r = (h * 0.34).max(1.2);

    let pill1 = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top: top1,
            right: left + w,
            bottom: top1 + h,
        },
        radiusX: r,
        radiusY: r,
    };
    let pill2 = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top: top2,
            right: left + w,
            bottom: top2 + h,
        },
        radiusX: r,
        radiusY: r,
    };
    unsafe {
        rt.DrawRoundedRectangle(&pill1, brush, 1.2, None);
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: left + r,
                    y: top1 + r,
                },
                radiusX: knob_r,
                radiusY: knob_r,
            },
            brush,
        );
        rt.DrawRoundedRectangle(&pill2, brush, 1.2, None);
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: left + w - r,
                    y: top2 + r,
                },
                radiusX: knob_r,
                radiusY: knob_r,
            },
            brush,
        );
    }
}

/// Draws a crisp Wi-Fi signal icon (dot + 3 arcs approximated with smooth segments).
pub unsafe fn draw_wifi_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
    connected: bool,
) {
    let base_y = cy + size * 0.32;
    let dot_r = (size * 0.09).max(1.2);
    unsafe {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: base_y },
                radiusX: dot_r,
                radiusY: dot_r,
            },
            brush,
        );
    }

    let stroke = (size * 0.10).clamp(1.2, 2.0);
    let radii = [size * 0.27, size * 0.46, size * 0.65];
    let arcs = if connected { 3 } else { 1 };
    for &rad in radii.iter().take(arcs) {
        let segs = 10;
        let start_a = -PI * 0.78;
        let end_a = -PI * 0.22;
        for s in 0..segs {
            let a0 = start_a + (end_a - start_a) * (s as f32 / segs as f32);
            let a1 = start_a + (end_a - start_a) * ((s + 1) as f32 / segs as f32);
            unsafe {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: cx + rad * a0.cos(),
                        y: base_y + rad * a0.sin(),
                    },
                    D2D_POINT_2F {
                        x: cx + rad * a1.cos(),
                        y: base_y + rad * a1.sin(),
                    },
                    brush,
                    stroke,
                    None,
                );
            }
        }
    }

    if !connected {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: cx - size * 0.36,
                    y: cy - size * 0.36,
                },
                D2D_POINT_2F {
                    x: cx + size * 0.36,
                    y: cy + size * 0.36,
                },
                brush,
                stroke,
                None,
            );
        }
    }
}

/// Draws a crisp Bluetooth rune icon centered at `(cx, cy)`.
pub unsafe fn draw_bluetooth_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let h = size * 0.44;
    let w = size * 0.26;
    let stroke = (size * 0.10).clamp(1.2, 2.0);
    let pts = [
        (cx - w * 0.85, cy - h * 0.45, cx + w, cy + h * 0.45),
        (cx + w, cy + h * 0.45, cx, cy + h),
        (cx, cy + h, cx, cy - h),
        (cx, cy - h, cx + w, cy - h * 0.45),
        (cx + w, cy - h * 0.45, cx - w * 0.85, cy + h * 0.45),
    ];
    for (x0, y0, x1, y1) in pts {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: x0, y: y0 },
                D2D_POINT_2F { x: x1, y: y1 },
                brush,
                stroke,
                None,
            );
        }
    }
}

/// Draws a crisp VPN lock/shield icon centered at `(cx, cy)`.
pub unsafe fn draw_vpn_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let bw = size * 0.62;
    let bh = size * 0.44;
    let body = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - bw * 0.5,
            top: cy - bh * 0.15,
            right: cx + bw * 0.5,
            bottom: cy + bh * 0.85,
        },
        radiusX: 2.2,
        radiusY: 2.2,
    };
    let shackle = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - bw * 0.30,
            top: cy - bh * 0.85,
            right: cx + bw * 0.30,
            bottom: cy + bh * 0.10,
        },
        radiusX: bw * 0.30,
        radiusY: bw * 0.30,
    };
    let stroke = (size * 0.10).clamp(1.2, 2.0);
    unsafe {
        rt.DrawRoundedRectangle(&shackle, brush, stroke, None);
        rt.FillRoundedRectangle(&body, brush);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryPowerState {
    Battery,
    Charging,
    PluggedNotCharging,
}

/// Draws a crisp macOS-style lightning bolt centered at `(cx, cy)`.
pub unsafe fn draw_lightning_bolt(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cutout_brush: Option<&ID2D1SolidColorBrush>,
    cx: f32,
    cy: f32,
    height: f32,
) {
    let Ok(factory) = (unsafe { rt.GetFactory() }) else {
        return;
    };
    let Ok(geom) = (unsafe { factory.CreatePathGeometry() }) else {
        return;
    };
    let Ok(sink) = (unsafe { geom.Open() }) else {
        return;
    };
    let h = height.max(6.0);
    let w = h * 0.62;
    let pt = |nx: f32, ny: f32| D2D_POINT_2F {
        x: cx + nx * w * 0.5,
        y: cy + ny * h * 0.5,
    };
    unsafe {
        sink.BeginFigure(pt(0.22, -1.0), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(pt(-0.92, 0.14));
        sink.AddLine(pt(-0.08, 0.14));
        sink.AddLine(pt(-0.26, 1.0));
        sink.AddLine(pt(0.92, -0.14));
        sink.AddLine(pt(0.08, -0.14));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        let _ = sink.Close();
        if let Some(cb) = cutout_brush {
            rt.DrawGeometry(&geom, cb, 2.0, None);
        }
        rt.FillGeometry(&geom, brush, None);
    }
}

/// Draws a crisp macOS-style miniature AC plug (prongs + head + cord) centered at `(cx, cy)`.
pub unsafe fn draw_ac_plug(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cutout_brush: Option<&ID2D1SolidColorBrush>,
    cx: f32,
    cy: f32,
    height: f32,
) {
    let h = height.max(6.0);
    let prong_h = h * 0.28;
    let prong_dx = h * 0.16;
    let head_w = h * 0.58;
    let head_h = h * 0.36;
    let head_top = cy - h * 0.16;
    let head = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - head_w * 0.5,
            top: head_top,
            right: cx + head_w * 0.5,
            bottom: head_top + head_h,
        },
        radiusX: head_h * 0.35,
        radiusY: head_h * 0.35,
    };
    let p1_top = D2D_POINT_2F {
        x: cx - prong_dx,
        y: head_top - prong_h,
    };
    let p1_bot = D2D_POINT_2F {
        x: cx - prong_dx,
        y: head_top + 0.5,
    };
    let p2_top = D2D_POINT_2F {
        x: cx + prong_dx,
        y: head_top - prong_h,
    };
    let p2_bot = D2D_POINT_2F {
        x: cx + prong_dx,
        y: head_top + 0.5,
    };
    let cord_top = D2D_POINT_2F {
        x: cx,
        y: head_top + head_h - 0.4,
    };
    let cord_bot = D2D_POINT_2F {
        x: cx,
        y: cy + h * 0.48,
    };
    unsafe {
        if let Some(cb) = cutout_brush {
            rt.DrawLine(p1_top, p1_bot, cb, 2.6, None);
            rt.DrawLine(p2_top, p2_bot, cb, 2.6, None);
            rt.DrawLine(cord_top, cord_bot, cb, 2.6, None);
            rt.DrawRoundedRectangle(&head, cb, 2.0, None);
        }
        rt.DrawLine(p1_top, p1_bot, brush, 1.25, None);
        rt.DrawLine(p2_top, p2_bot, brush, 1.25, None);
        rt.DrawLine(cord_top, cord_bot, brush, 1.25, None);
        rt.FillRoundedRectangle(&head, brush);
    }
}

/// Draws a crisp macOS-style Battery vector icon with proportional charge fill and power overlay.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw_battery_icon(
    rt: &ID2D1HwndRenderTarget,
    outline_brush: &ID2D1SolidColorBrush,
    fill_brush: &ID2D1SolidColorBrush,
    glyph_brush: &ID2D1SolidColorBrush,
    cutout_brush: Option<&ID2D1SolidColorBrush>,
    left: f32,
    cy: f32,
    width: f32,
    height: f32,
    percent: u8,
    power: BatteryPowerState,
) {
    let body_w = width - 2.8;
    let top = cy - height * 0.5;
    let bottom = cy + height * 0.5;
    let body = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top,
            right: left + body_w,
            bottom,
        },
        radiusX: 3.0,
        radiusY: 3.0,
    };
    let nub = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: left + body_w + 1.0,
            top: cy - height * 0.21,
            right: left + width,
            bottom: cy + height * 0.21,
        },
        radiusX: 0.9,
        radiusY: 0.9,
    };
    let frac = (percent.min(100) as f32) / 100.0;
    let inner_w = ((body_w - 3.6) * frac).max(0.0);
    unsafe {
        rt.DrawRoundedRectangle(&body, outline_brush, 1.15, None);
        rt.FillRoundedRectangle(&nub, outline_brush);
        if inner_w > 0.5 {
            let fill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: left + 1.8,
                    top: top + 1.8,
                    right: left + 1.8 + inner_w,
                    bottom: bottom - 1.8,
                },
                radiusX: 1.5,
                radiusY: 1.5,
            };
            rt.FillRoundedRectangle(&fill, fill_brush);
        }
        let body_cx = left + body_w * 0.5;
        match power {
            BatteryPowerState::Charging => {
                draw_lightning_bolt(rt, glyph_brush, cutout_brush, body_cx, cy, height + 2.5);
            }
            BatteryPowerState::PluggedNotCharging => {
                draw_ac_plug(rt, glyph_brush, cutout_brush, body_cx, cy, height + 1.5);
            }
            BatteryPowerState::Battery => {}
        }
    }
}

/// Draws a crisp speaker / volume icon centered at `(cx, cy)`.
pub unsafe fn draw_volume_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
    level: f32,
    muted: bool,
) {
    let s = size * 0.5;
    let stroke = (size * 0.10).clamp(1.2, 2.0);
    // Speaker body box + cone lines
    let box_r = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - s * 0.85,
            top: cy - s * 0.32,
            right: cx - s * 0.35,
            bottom: cy + s * 0.32,
        },
        radiusX: 1.2,
        radiusY: 1.2,
    };
    unsafe {
        rt.FillRoundedRectangle(&box_r, brush);
        rt.DrawLine(
            D2D_POINT_2F { x: cx - s * 0.38, y: cy - s * 0.32 },
            D2D_POINT_2F { x: cx + s * 0.05, y: cy - s * 0.65 },
            brush,
            stroke,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx + s * 0.05, y: cy - s * 0.65 },
            D2D_POINT_2F { x: cx + s * 0.05, y: cy + s * 0.65 },
            brush,
            stroke,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx + s * 0.05, y: cy + s * 0.65 },
            D2D_POINT_2F { x: cx - s * 0.38, y: cy + s * 0.32 },
            brush,
            stroke,
            None,
        );

        if muted || level <= 0.01 {
            rt.DrawLine(
                D2D_POINT_2F { x: cx + s * 0.32, y: cy - s * 0.32 },
                D2D_POINT_2F { x: cx + s * 0.85, y: cy + s * 0.32 },
                brush,
                stroke,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx + s * 0.85, y: cy - s * 0.32 },
                D2D_POINT_2F { x: cx + s * 0.32, y: cy + s * 0.32 },
                brush,
                stroke,
                None,
            );
        } else {
            let waves = if level > 0.55 { 2 } else { 1 };
            for i in 0..waves {
                let x = cx + s * (0.38 + i as f32 * 0.28);
                let hh = s * (0.28 + i as f32 * 0.22);
                rt.DrawLine(
                    D2D_POINT_2F { x, y: cy - hh },
                    D2D_POINT_2F { x, y: cy + hh },
                    brush,
                    stroke,
                    None,
                );
            }
        }
    }
}

/// Draws a crisp sun / brightness icon centered at `(cx, cy)`.
pub unsafe fn draw_brightness_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let r = size * 0.22;
    let r_in = size * 0.33;
    let r_out = size * 0.46;
    let stroke = (size * 0.10).clamp(1.2, 2.0);
    unsafe {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r,
                radiusY: r,
            },
            brush,
        );
        for i in 0..8 {
            let a = (i as f32) * (PI / 4.0);
            rt.DrawLine(
                D2D_POINT_2F {
                    x: cx + r_in * a.cos(),
                    y: cy + r_in * a.sin(),
                },
                D2D_POINT_2F {
                    x: cx + r_out * a.cos(),
                    y: cy + r_out * a.sin(),
                },
                brush,
                stroke,
                None,
            );
        }
    }
}

/// Draws a crisp music note icon centered at `(cx, cy)`.
pub unsafe fn draw_music_note_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let s = size * 0.5;
    let stroke = (size * 0.11).clamp(1.2, 2.0);
    unsafe {
        // Vertical stem + top beam + note head
        rt.DrawLine(
            D2D_POINT_2F { x: cx - s * 0.15, y: cy + s * 0.55 },
            D2D_POINT_2F { x: cx - s * 0.15, y: cy - s * 0.60 },
            brush,
            stroke,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx - s * 0.15, y: cy - s * 0.60 },
            D2D_POINT_2F { x: cx + s * 0.55, y: cy - s * 0.78 },
            brush,
            stroke * 1.2,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx + s * 0.55, y: cy - s * 0.78 },
            D2D_POINT_2F { x: cx + s * 0.55, y: cy + s * 0.35 },
            brush,
            stroke,
            None,
        );
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx - s * 0.38, y: cy + s * 0.55 },
                radiusX: s * 0.28,
                radiusY: s * 0.22,
            },
            brush,
        );
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx + s * 0.32, y: cy + s * 0.38 },
                radiusX: s * 0.28,
                radiusY: s * 0.22,
            },
            brush,
        );
    }
}

/// Draws Play (triangle) or Pause (two bars) centered at `(cx, cy)`.
pub unsafe fn draw_play_pause_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
    is_playing: bool,
) {
    let s = size * 0.42;
    if is_playing {
        let bar_w = (size * 0.20).max(2.2);
        let gap = (size * 0.18).max(2.0);
        let left_bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx - gap * 0.5 - bar_w,
                top: cy - s,
                right: cx - gap * 0.5,
                bottom: cy + s,
            },
            radiusX: 1.2,
            radiusY: 1.2,
        };
        let right_bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx + gap * 0.5,
                top: cy - s,
                right: cx + gap * 0.5 + bar_w,
                bottom: cy + s,
            },
            radiusX: 1.2,
            radiusY: 1.2,
        };
        unsafe {
            rt.FillRoundedRectangle(&left_bar, brush);
            rt.FillRoundedRectangle(&right_bar, brush);
        }
    } else {
        // Crisp Play chevron/triangle
        let stroke = (size * 0.14).clamp(1.6, 2.4);
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: cx - s * 0.55, y: cy - s * 0.85 },
                D2D_POINT_2F { x: cx + s * 0.80, y: cy },
                brush,
                stroke,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx + s * 0.80, y: cy },
                D2D_POINT_2F { x: cx - s * 0.55, y: cy + s * 0.85 },
                brush,
                stroke,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx - s * 0.55, y: cy + s * 0.85 },
                D2D_POINT_2F { x: cx - s * 0.55, y: cy - s * 0.85 },
                brush,
                stroke,
                None,
            );
        }
    }
}

/// Draws Previous (`|<`) or Next (`>|`) media skip icon centered at `(cx, cy)`.
pub unsafe fn draw_skip_icon(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
    next: bool,
) {
    let s = size * 0.40;
    let dir = if next { 1.0 } else { -1.0 };
    let stroke = (size * 0.13).clamp(1.4, 2.2);
    unsafe {
        rt.DrawLine(
            D2D_POINT_2F { x: cx - dir * s * 0.65, y: cy - s * 0.75 },
            D2D_POINT_2F { x: cx + dir * s * 0.35, y: cy },
            brush,
            stroke,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx + dir * s * 0.35, y: cy },
            D2D_POINT_2F { x: cx - dir * s * 0.65, y: cy + s * 0.75 },
            brush,
            stroke,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx + dir * s * 0.68, y: cy - s * 0.75 },
            D2D_POINT_2F { x: cx + dir * s * 0.68, y: cy + s * 0.75 },
            brush,
            stroke,
            None,
        );
    }
}
