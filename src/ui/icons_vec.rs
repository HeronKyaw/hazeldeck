#![allow(dead_code)]

use std::f32::consts::PI;

use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};

/// Draws the custom HazelDeck emblem (stylized hazelnut crown above a floating dock pill)
/// centered at `(cx, cy)` — crisp at 12–16 DIP in the Top Bar.
pub unsafe fn draw_hazeldeck_logo(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let s = size.max(10.0);
    // 1. Stylized hazelnut body (slightly flattened ellipse with pointed crown cap)
    let nut_cy = cy - s * 0.10;
    let nut_rx = s * 0.34;
    let nut_ry = s * 0.29;
    let nut = D2D1_ELLIPSE {
        point: D2D_POINT_2F { x: cx, y: nut_cy },
        radiusX: nut_rx,
        radiusY: nut_ry,
    };
    unsafe {
        rt.FillEllipse(&nut, brush);
    }

    // Small crown tip at the very top of the hazelnut
    let tip = D2D1_ELLIPSE {
        point: D2D_POINT_2F {
            x: cx,
            y: nut_cy - nut_ry * 0.88,
        },
        radiusX: s * 0.11,
        radiusY: s * 0.12,
    };
    unsafe {
        rt.FillEllipse(&tip, brush);
    }

    // Subtle twin side leaf tips flanking the hazelnut
    let leaf_y = nut_cy - nut_ry * 0.18;
    let leaf_dx = nut_rx * 1.12;
    for dir in [-1.0_f32, 1.0_f32] {
        let leaf = D2D1_ELLIPSE {
            point: D2D_POINT_2F {
                x: cx + dir * leaf_dx,
                y: leaf_y,
            },
            radiusX: s * 0.13,
            radiusY: s * 0.08,
        };
        unsafe {
            rt.FillEllipse(&leaf, brush);
        }
    }

    // 2. Signature floating dock pill underneath the hazelnut
    let dock_w = s * 0.88;
    let dock_h = (s * 0.20).max(2.0);
    let dock_top = cy + s * 0.28;
    let dock_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - dock_w * 0.5,
            top: dock_top,
            right: cx + dock_w * 0.5,
            bottom: dock_top + dock_h,
        },
        radiusX: dock_h * 0.5,
        radiusY: dock_h * 0.5,
    };
    unsafe {
        rt.FillRoundedRectangle(&dock_rr, brush);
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

/// Draws a crisp Battery vector icon with proportional charge fill.
pub unsafe fn draw_battery_icon(
    rt: &ID2D1HwndRenderTarget,
    outline_brush: &ID2D1SolidColorBrush,
    fill_brush: &ID2D1SolidColorBrush,
    left: f32,
    cy: f32,
    width: f32,
    height: f32,
    percent: u8,
) {
    let body_w = width - 3.0;
    let top = cy - height * 0.5;
    let bottom = cy + height * 0.5;
    let body = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top,
            right: left + body_w,
            bottom,
        },
        radiusX: 2.8,
        radiusY: 2.8,
    };
    let nub = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: left + body_w + 1.0,
            top: cy - height * 0.22,
            right: left + width,
            bottom: cy + height * 0.22,
        },
        radiusX: 1.0,
        radiusY: 1.0,
    };
    let frac = (percent.min(100) as f32) / 100.0;
    let inner_w = ((body_w - 4.0) * frac).max(0.0);
    unsafe {
        rt.DrawRoundedRectangle(&body, outline_brush, 1.2, None);
        rt.FillRoundedRectangle(&nub, outline_brush);
        if inner_w > 0.5 {
            let fill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: left + 2.0,
                    top: top + 2.0,
                    right: left + 2.0 + inner_w,
                    bottom: bottom - 2.0,
                },
                radiusX: 1.5,
                radiusY: 1.5,
            };
            rt.FillRoundedRectangle(&fill, fill_brush);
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
