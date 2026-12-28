use std::mem::size_of;

use tracing::debug;
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;

use crate::config::{BackdropMode, ThemeMode};
use crate::ipc::SystemThemeSnapshot;

use super::d2d::to_d2d_color;

pub const RADIUS_WINDOW: f32 = 14.0;
pub const RADIUS_CARD: f32 = 12.0;
pub const RADIUS_CONTROL: f32 = 8.0;
pub const RADIUS_CHIP: f32 = 7.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorRgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ColorRgba {
    pub const fn from_rgba_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    pub const fn from_argb(argb: u32) -> Self {
        let a = ((argb >> 24) & 0xFF) as u8;
        let r = ((argb >> 16) & 0xFF) as u8;
        let g = ((argb >> 8) & 0xFF) as u8;
        let b = (argb & 0xFF) as u8;
        Self::from_rgba_u8(r, g, b, if a == 0 { 255 } else { a })
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Perceived WCAG 2.1 relative luminance (0.0 = black, 1.0 = white) with sRGB linearization.
    #[inline]
    pub fn luminance(self) -> f32 {
        #[inline]
        fn to_linear(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * to_linear(self.r) + 0.7152 * to_linear(self.g) + 0.0722 * to_linear(self.b)
    }

    /// Returns crisp white or deep charcoal for maximum contrast on top of `self`.
    #[inline]
    pub fn contrasting_fg(self) -> Self {
        if self.luminance() > 0.48 {
            Self::from_rgba_u8(16, 18, 22, 255)
        } else {
            Self::from_rgba_u8(255, 255, 255, 255)
        }
    }

    /// Linearly blends `self` toward `other` by `t` in `[0.0, 1.0]`.
    #[allow(dead_code)]
    #[inline]
    pub fn blend(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }
}

/// Extracts a vibrant, readable dominant accent color from a premultiplied BGRA8 album art buffer.
/// Uses a 12-bin hue histogram weighted by saturation so neutral/black/white backgrounds don't
/// wash out the cover's signature palette.
pub fn extract_album_accent(w: u32, h: u32, bgra: &[u8], fallback: ColorRgba) -> ColorRgba {
    if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
        return fallback;
    }

    let mut bins = [(0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32); 12]; // (weight, r, g, b)
    let step = ((w.max(h) / 48).max(1)) as usize;

    let mut y = 0usize;
    while y < h as usize {
        let mut x = 0usize;
        while x < w as usize {
            let off = (y * w as usize + x) * 4;
            let a = bgra[off + 3] as f32 / 255.0;
            if a > 0.2 {
                let r = (bgra[off + 2] as f32 / 255.0 / a).clamp(0.0, 1.0);
                let g = (bgra[off + 1] as f32 / 255.0 / a).clamp(0.0, 1.0);
                let b = (bgra[off] as f32 / 255.0 / a).clamp(0.0, 1.0);
                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                let delta = max_c - min_c;
                let sat = if max_c > 0.001 { delta / max_c } else { 0.0 };

                if max_c >= 0.14 && !(max_c > 0.94 && sat < 0.14) {
                    let hue = if delta < 0.001 {
                        0.0
                    } else if (max_c - r).abs() < 0.001 {
                        60.0 * (((g - b) / delta).rem_euclid(6.0))
                    } else if (max_c - g).abs() < 0.001 {
                        60.0 * (((b - r) / delta) + 2.0)
                    } else {
                        60.0 * (((r - g) / delta) + 4.0)
                    };
                    let bin = ((hue / 30.0).floor() as usize) % 12;
                    let weight = (sat * sat * (0.35 + 0.65 * max_c)) + 0.03;
                    bins[bin].0 += weight;
                    bins[bin].1 += r * weight;
                    bins[bin].2 += g * weight;
                    bins[bin].3 += b * weight;
                }
            }
            x += step;
        }
        y += step;
    }

    let best = bins
        .iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .copied()
        .unwrap_or((0.0, 0.0, 0.0, 0.0));

    if best.0 <= 0.05 {
        return fallback;
    }

    let mut r = (best.1 / best.0).clamp(0.0, 1.0);
    let mut g = (best.2 / best.0).clamp(0.0, 1.0);
    let mut b = (best.3 / best.0).clamp(0.0, 1.0);

    // Gently lift dark colors so they glow nicely against dark Acrylic glass
    let max_c = r.max(g).max(b);
    if max_c < 0.55 && max_c > 0.01 {
        let lift = 0.58 / max_c;
        r = (r * lift).min(1.0);
        g = (g * lift).min(1.0);
        b = (b * lift).min(1.0);
    }

    // Gently boost vibrancy if muted
    let avg = (r + g + b) / 3.0;
    let boost = 1.22;
    r = (avg + (r - avg) * boost).clamp(0.0, 1.0);
    g = (avg + (g - avg) * boost).clamp(0.0, 1.0);
    b = (avg + (b - avg) * boost).clamp(0.0, 1.0);

    ColorRgba { r, g, b, a: 1.0 }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluentTokens {
    pub is_dark: bool,
    pub surface_bg: ColorRgba,
    /// Translucent tint layered over real Windows 11 DWM Acrylic/Mica blur.
    pub glass_tint: ColorRgba,
    pub glass_sheen_top: ColorRgba,
    pub glass_sheen_bottom: ColorRgba,
    pub card_bg: ColorRgba,
    pub card_bg_elevated: ColorRgba,
    pub card_border: ColorRgba,
    pub surface_border: ColorRgba,
    pub divider: ColorRgba,
    pub input_bg: ColorRgba,
    pub input_border: ColorRgba,
    pub specular_top: ColorRgba,
    pub text_primary: ColorRgba,
    pub text_secondary: ColorRgba,
    pub accent: ColorRgba,
    pub accent_soft: ColorRgba,
    pub accent_fg: ColorRgba,
    pub track_bg: ColorRgba,
    pub hover_fill: ColorRgba,
    pub kbd_bg: ColorRgba,
    pub kbd_border: ColorRgba,
    pub success: ColorRgba,
    pub success_soft: ColorRgba,
    pub warning: ColorRgba,
    pub warning_soft: ColorRgba,
    pub danger: ColorRgba,
    pub danger_soft: ColorRgba,
    pub shadow_color: ColorRgba,
    pub corner_radius_dip: f32,
}

impl FluentTokens {
    pub fn resolve(mode: ThemeMode, system: SystemThemeSnapshot) -> Self {
        Self::resolve_with_theme(mode, system, &crate::config::ThemeConfig::default())
    }

    pub fn resolve_with_theme(
        mode: ThemeMode,
        system: SystemThemeSnapshot,
        theme_cfg: &crate::config::ThemeConfig,
    ) -> Self {
        let is_dark = match mode {
            ThemeMode::System => system.dark_mode,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        // Strip Windows DWM titlebar alpha byte so solid accent fills are rich and opaque.
        // For the signature HazelDeck preset, default to warm hazelnut amber (#E0A552 dark / #B8732E light)
        // unless the user specifies an explicit `accent_override`.
        let mut accent = theme_cfg
            .accent_override
            .as_deref()
            .and_then(parse_hex_color)
            .unwrap_or_else(|| {
                if theme_cfg.preset == crate::config::ThemePreset::HazelDeck {
                    if is_dark {
                        ColorRgba::from_rgba_u8(224, 165, 82, 255)
                    } else {
                        ColorRgba::from_rgba_u8(184, 115, 46, 255)
                    }
                } else {
                    ColorRgba::from_argb(system.accent_argb).with_alpha(1.0)
                }
            });
        if theme_cfg.preset == crate::config::ThemePreset::HighContrastMinimal {
            accent = if is_dark {
                ColorRgba::from_rgba_u8(255, 255, 255, 255)
            } else {
                ColorRgba::from_rgba_u8(0, 0, 0, 255)
            };
        }
        let accent_fg = accent.contrasting_fg();
        let opacity = theme_cfg.opacity.clamp(0.3, 1.0);
        let radius = theme_cfg.corner_radius_dip.clamp(0.0, 24.0);

        let mut tokens = if is_dark {
            Self {
                is_dark: true,
                surface_bg: ColorRgba::from_rgba_u8(18, 20, 26, (248.0 * opacity).round() as u8),
                glass_tint: ColorRgba::from_rgba_u8(14, 17, 24, (92.0 * opacity / 0.86).min(245.0) as u8),
                glass_sheen_top: ColorRgba::from_rgba_u8(255, 255, 255, 22),
                glass_sheen_bottom: ColorRgba::from_rgba_u8(0, 0, 0, 38),
                card_bg: ColorRgba::from_rgba_u8(255, 255, 255, 18),
                card_bg_elevated: ColorRgba::from_rgba_u8(255, 255, 255, 30),
                card_border: ColorRgba::from_rgba_u8(255, 255, 255, 30),
                surface_border: ColorRgba::from_rgba_u8(255, 255, 255, 34),
                divider: ColorRgba::from_rgba_u8(255, 255, 255, 18),
                input_bg: ColorRgba::from_rgba_u8(0, 0, 0, 62),
                input_border: ColorRgba::from_rgba_u8(255, 255, 255, 36),
                specular_top: ColorRgba::from_rgba_u8(255, 255, 255, 86),
                text_primary: ColorRgba::from_rgba_u8(250, 251, 254, 255),
                text_secondary: ColorRgba::from_rgba_u8(174, 182, 198, 255),
                accent,
                accent_soft: accent.with_alpha(0.24),
                accent_fg,
                track_bg: ColorRgba::from_rgba_u8(255, 255, 255, 30),
                hover_fill: ColorRgba::from_rgba_u8(255, 255, 255, 26),
                kbd_bg: ColorRgba::from_rgba_u8(255, 255, 255, 22),
                kbd_border: ColorRgba::from_rgba_u8(255, 255, 255, 42),
                success: ColorRgba::from_rgba_u8(52, 211, 153, 255),
                success_soft: ColorRgba::from_rgba_u8(52, 211, 153, 48),
                warning: ColorRgba::from_rgba_u8(251, 191, 36, 255),
                warning_soft: ColorRgba::from_rgba_u8(251, 191, 36, 46),
                danger: ColorRgba::from_rgba_u8(248, 113, 113, 255),
                danger_soft: ColorRgba::from_rgba_u8(248, 113, 113, 50),
                shadow_color: ColorRgba::from_rgba_u8(0, 0, 0, 96),
                corner_radius_dip: radius,
            }
        } else {
            Self {
                is_dark: false,
                surface_bg: ColorRgba::from_rgba_u8(246, 248, 252, (250.0 * opacity).round() as u8),
                glass_tint: ColorRgba::from_rgba_u8(248, 250, 254, (108.0 * opacity / 0.86).min(245.0) as u8),
                glass_sheen_top: ColorRgba::from_rgba_u8(255, 255, 255, 108),
                glass_sheen_bottom: ColorRgba::from_rgba_u8(15, 23, 42, 14),
                card_bg: ColorRgba::from_rgba_u8(255, 255, 255, 162),
                card_bg_elevated: ColorRgba::from_rgba_u8(255, 255, 255, 212),
                card_border: ColorRgba::from_rgba_u8(15, 23, 42, 20),
                surface_border: ColorRgba::from_rgba_u8(15, 23, 42, 24),
                divider: ColorRgba::from_rgba_u8(15, 23, 42, 16),
                input_bg: ColorRgba::from_rgba_u8(15, 23, 42, 12),
                input_border: ColorRgba::from_rgba_u8(15, 23, 42, 28),
                specular_top: ColorRgba::from_rgba_u8(255, 255, 255, 238),
                text_primary: ColorRgba::from_rgba_u8(15, 18, 26, 255),
                text_secondary: ColorRgba::from_rgba_u8(84, 92, 108, 255),
                accent,
                accent_soft: accent.with_alpha(0.18),
                accent_fg,
                track_bg: ColorRgba::from_rgba_u8(15, 23, 42, 22),
                hover_fill: ColorRgba::from_rgba_u8(15, 23, 42, 15),
                kbd_bg: ColorRgba::from_rgba_u8(15, 23, 42, 14),
                kbd_border: ColorRgba::from_rgba_u8(15, 23, 42, 30),
                success: ColorRgba::from_rgba_u8(16, 185, 129, 255),
                success_soft: ColorRgba::from_rgba_u8(16, 185, 129, 34),
                warning: ColorRgba::from_rgba_u8(217, 119, 6, 255),
                warning_soft: ColorRgba::from_rgba_u8(217, 119, 6, 32),
                danger: ColorRgba::from_rgba_u8(220, 38, 38, 255),
                danger_soft: ColorRgba::from_rgba_u8(220, 38, 38, 32),
                shadow_color: ColorRgba::from_rgba_u8(15, 23, 42, 38),
                corner_radius_dip: radius,
            }
        };

        if theme_cfg.preset == crate::config::ThemePreset::HazelDeck {
            if is_dark {
                // Warm obsidian charcoal glass with subtle champagne-gold specular rims matching the icon
                tokens.surface_bg =
                    ColorRgba::from_rgba_u8(24, 24, 27, (248.0 * opacity).round() as u8);
                tokens.glass_tint =
                    ColorRgba::from_rgba_u8(22, 21, 24, (96.0 * opacity / 0.86).min(245.0) as u8);
                tokens.glass_sheen_top = ColorRgba::from_rgba_u8(255, 236, 204, 24);
                tokens.card_bg = ColorRgba::from_rgba_u8(255, 244, 226, 16);
                tokens.card_bg_elevated = ColorRgba::from_rgba_u8(255, 244, 226, 28);
                tokens.card_border = ColorRgba::from_rgba_u8(245, 216, 170, 30);
                tokens.surface_border = ColorRgba::from_rgba_u8(245, 216, 170, 38);
                tokens.divider = ColorRgba::from_rgba_u8(245, 216, 170, 20);
                tokens.input_border = ColorRgba::from_rgba_u8(245, 216, 170, 38);
                tokens.specular_top = ColorRgba::from_rgba_u8(255, 234, 198, 96);
                tokens.text_primary = ColorRgba::from_rgba_u8(252, 249, 244, 255);
                tokens.text_secondary = ColorRgba::from_rgba_u8(188, 179, 166, 255);
            } else {
                // Warm alabaster & frosted linen with subtle bronze-umber hairlines
                tokens.surface_bg =
                    ColorRgba::from_rgba_u8(250, 247, 242, (250.0 * opacity).round() as u8);
                tokens.glass_tint =
                    ColorRgba::from_rgba_u8(252, 249, 244, (112.0 * opacity / 0.86).min(245.0) as u8);
                tokens.card_border = ColorRgba::from_rgba_u8(62, 44, 24, 22);
                tokens.surface_border = ColorRgba::from_rgba_u8(62, 44, 24, 28);
                tokens.divider = ColorRgba::from_rgba_u8(62, 44, 24, 18);
                tokens.input_border = ColorRgba::from_rgba_u8(62, 44, 24, 30);
                tokens.text_primary = ColorRgba::from_rgba_u8(28, 24, 20, 255);
                tokens.text_secondary = ColorRgba::from_rgba_u8(108, 94, 78, 255);
            }
        }

        if let Some(tint) = theme_cfg
            .surface_tint_override
            .as_deref()
            .and_then(parse_hex_color)
        {
            tokens.glass_tint = tint.with_alpha((0.42 * opacity).clamp(0.15, 0.96));
            tokens.surface_bg = tint.with_alpha(opacity);
        }

        if theme_cfg.preset == crate::config::ThemePreset::HighContrastMinimal {
            tokens.surface_border = if is_dark {
                ColorRgba::from_rgba_u8(255, 255, 255, 180)
            } else {
                ColorRgba::from_rgba_u8(0, 0, 0, 180)
            };
            tokens.card_border = tokens.surface_border;
        }

        tokens
    }

    /// Returns the appropriate background clear color for the configured DWM backdrop mode.
    /// For Mica/Acrylic (without WS_EX_LAYERED), clearing to transparent lets native Windows 11
    /// DWM blur render at 100% sharpness with real GPU compositing and OS shadows.
    #[inline]
    pub fn backdrop_clear_color(&self, backdrop: BackdropMode) -> ColorRgba {
        match backdrop {
            BackdropMode::Solid => self.surface_bg,
            BackdropMode::Mica | BackdropMode::Acrylic => ColorRgba::from_rgba_u8(0, 0, 0, 0),
        }
    }
}

/// Parses `#RRGGBB` or `RRGGBB` hex color strings.
pub fn parse_hex_color(s: &str) -> Option<ColorRgba> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(ColorRgba::from_rgba_u8(r, g, b, 255))
}

/// Applies one of the built-in visual Theme presets to a `Config`.
/// Strictly decoupled from layout dimensions and behavioral preferences (Top Bar height,
/// Dock icon size, Dock spacing, and magnification are configured independently).
pub fn apply_theme_preset(cfg: &mut crate::config::Config, preset: crate::config::ThemePreset) {
    use crate::config::{BackdropMode, ThemePreset};
    cfg.theme.preset = preset;
    match preset {
        ThemePreset::HazelDeck => {
            cfg.general.backdrop = BackdropMode::Acrylic;
            cfg.theme.opacity = 0.86;
            cfg.theme.corner_radius_dip = 16.0;
            cfg.theme.topbar_floating = false;
        }
        ThemePreset::FluentNative => {
            cfg.general.backdrop = BackdropMode::Mica;
            cfg.theme.opacity = 0.86;
            cfg.theme.corner_radius_dip = 14.0;
            cfg.theme.topbar_floating = false;
        }
        ThemePreset::MacosFloatingPill => {
            cfg.general.backdrop = BackdropMode::Acrylic;
            cfg.theme.opacity = 0.78;
            cfg.theme.corner_radius_dip = 18.0;
            cfg.theme.topbar_floating = true;
        }
        ThemePreset::LinuxSlimBar => {
            cfg.general.backdrop = BackdropMode::Solid;
            cfg.theme.opacity = 0.94;
            cfg.theme.corner_radius_dip = 6.0;
            cfg.theme.topbar_floating = false;
        }
        ThemePreset::HighContrastMinimal => {
            cfg.general.backdrop = BackdropMode::Solid;
            cfg.theme.opacity = 0.98;
            cfg.theme.corner_radius_dip = 4.0;
            cfg.theme.topbar_floating = false;
        }
    }
}

/// Exports a shareable `.toml` theme pack file.
#[allow(dead_code)]
pub fn export_theme_pack(
    path: &std::path::Path,
    theme: &crate::config::ThemeConfig,
) -> std::io::Result<()> {
    let raw = toml::to_string_pretty(theme)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, raw)
}

/// Imports a shareable `.toml` theme pack file.
#[allow(dead_code)]
pub fn import_theme_pack(path: &std::path::Path) -> Result<crate::config::ThemeConfig, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut t: crate::config::ThemeConfig = toml::from_str(&raw).map_err(|e| e.to_string())?;
    t.opacity = t.opacity.clamp(0.3, 1.0);
    t.corner_radius_dip = t.corner_radius_dip.clamp(0.0, 24.0);
    t.dock_spacing_dip = t.dock_spacing_dip.clamp(4.0, 24.0);
    Ok(t)
}

/// Applies Windows 11 Fluent DWM attributes (dark mode, rounded corners, true Mica/Acrylic glass).
/// Extends the DWM glass frame into the full client area when Acrylic/Mica is enabled so
/// Direct2D premultiplied alpha renders crisp translucent glass over live desktop blur.
pub fn apply_dwm_surface_style(hwnd: HWND, is_dark: bool, backdrop: BackdropMode) {
    let dark_val = BOOL::from(is_dark);
    unsafe {
        if let Err(err) = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const BOOL as *const _,
            size_of::<BOOL>() as u32,
        ) {
            debug!(error = %err, "DWMWA_USE_IMMERSIVE_DARK_MODE not applied");
        }

        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        if let Err(err) = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        ) {
            debug!(error = %err, "DWMWA_WINDOW_CORNER_PREFERENCE not applied");
        }

        let margins = match backdrop {
            BackdropMode::Solid => MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            },
            BackdropMode::Mica | BackdropMode::Acrylic => MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            },
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let backdrop_val: DWM_SYSTEMBACKDROP_TYPE = match backdrop {
            BackdropMode::Mica => DWMSBT_MAINWINDOW,
            BackdropMode::Acrylic => DWMSBT_TRANSIENTWINDOW,
            BackdropMode::Solid => DWMSBT_NONE,
        };
        if let Err(err) = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_val as *const _ as *const _,
            size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        ) {
            debug!(error = %err, backdrop = ?backdrop, "DWMWA_SYSTEMBACKDROP_TYPE not supported on this OS build");
        }
    }
}

/// Paints a soft, atmospheric radial accent reflection across a glass surface
/// (the signature Liquid Glass lighting language from Now Playing, generalized for all surfaces).
pub unsafe fn paint_ambient_glow(
    rt: &ID2D1HwndRenderTarget,
    w: f32,
    h: f32,
    origin_x: f32,
    origin_y: f32,
    color: ColorRgba,
    intensity: f32,
    is_dark: bool,
) {
    let peak = (intensity * if is_dark { 1.0 } else { 0.72 }).clamp(0.0, 0.48);
    if peak <= 0.004 {
        return;
    }
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: to_d2d_color(color.with_alpha(peak)),
        },
        D2D1_GRADIENT_STOP {
            position: 0.45,
            color: to_d2d_color(color.with_alpha(peak * 0.36)),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: to_d2d_color(color.with_alpha(0.0)),
        },
    ];
    unsafe {
        if let Ok(col) = rt.CreateGradientStopCollection(
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let rprops = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F {
                    x: origin_x,
                    y: origin_y,
                },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: (w * 0.92).max(160.0),
                radiusY: (h * 0.88).max(160.0),
            };
            if let Ok(rad) = rt.CreateRadialGradientBrush(&rprops, None, &col) {
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: w,
                        bottom: h,
                    },
                    &rad,
                );
            }
        }
    }
}

/// Paints a modern Liquid Glass / Fluent 2 surface sheen:
/// 1. Velvety translucent glass wash so DWM Acrylic/Mica has rich depth instead of flat gray.
/// 2. Subtle vertical luminance gradient (soft overhead light falloff + bottom depth).
/// 3. Tapered 1px top specular highlight that fades smoothly toward the corners.
/// Windows 11 `DWMWCP_ROUND` already renders the native rounded border and drop shadow,
/// so we intentionally avoid drawing a second outer `DrawRoundedRectangle` (which causes
/// visible double corner curves).
pub unsafe fn paint_glass_frame(
    rt: &ID2D1HwndRenderTarget,
    w: f32,
    h: f32,
    radius: f32,
    tokens: FluentTokens,
) {
    unsafe {
        // 1. Subtle velvety tint wash + overhead glass sheen gradient
        let base_wash = tokens.glass_tint.with_alpha(if tokens.is_dark { 0.24 } else { 0.26 });
        if let Ok(wb) = rt.CreateSolidColorBrush(&to_d2d_color(base_wash), None) {
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: w,
                    bottom: h,
                },
                &wb,
            );
        }

        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(tokens.glass_sheen_top),
            },
            D2D1_GRADIENT_STOP {
                position: 0.36,
                color: to_d2d_color(tokens.glass_sheen_top.with_alpha(0.0)),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(tokens.glass_sheen_bottom),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &sheen_stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
                endPoint: D2D_POINT_2F { x: 0.0, y: h.max(1.0) },
            };
            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: w,
                        bottom: h,
                    },
                    &grad,
                );
            }
        }

        // 2. Tapered horizontal 1px top specular rim
        let inset = radius.max(8.0).min(w * 0.20);
        let rim_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(tokens.specular_top.with_alpha(0.0)),
            },
            D2D1_GRADIENT_STOP {
                position: 0.16,
                color: to_d2d_color(tokens.specular_top.with_alpha(tokens.specular_top.a * 0.88)),
            },
            D2D1_GRADIENT_STOP {
                position: 0.50,
                color: to_d2d_color(tokens.specular_top),
            },
            D2D1_GRADIENT_STOP {
                position: 0.84,
                color: to_d2d_color(tokens.specular_top.with_alpha(tokens.specular_top.a * 0.88)),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(tokens.specular_top.with_alpha(0.0)),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &rim_stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: inset, y: 0.75 },
                endPoint: D2D_POINT_2F {
                    x: (w - inset).max(inset + 1.0),
                    y: 0.75,
                },
            };
            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                rt.DrawLine(
                    D2D_POINT_2F { x: inset, y: 0.75 },
                    D2D_POINT_2F {
                        x: (w - inset).max(inset + 1.0),
                        y: 0.75,
                    },
                    &grad,
                    1.0,
                    None,
                );
            }
        }
    }
}

/// Paints an elevated Liquid Glass / Fluent 2 card with subtle vertical sheen,
/// crisp 1px hairline border, and delicate top inner specular rim.
pub unsafe fn paint_elevated_card(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    fill: ColorRgba,
    border: ColorRgba,
    tokens: FluentTokens,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fill), None) {
            rt.FillRoundedRectangle(&rr, &fb);
        }
        // Subtle vertical glass sheen inside the card for tactile depth
        let sheen_top = if tokens.is_dark {
            ColorRgba::from_rgba_u8(255, 255, 255, 13)
        } else {
            ColorRgba::from_rgba_u8(255, 255, 255, 48)
        };
        let sheen_bot = if tokens.is_dark {
            ColorRgba::from_rgba_u8(0, 0, 0, 14)
        } else {
            ColorRgba::from_rgba_u8(15, 23, 42, 6)
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(sheen_top),
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: to_d2d_color(sheen_top.with_alpha(0.0)),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(sheen_bot),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.bottom.max(rect.top + 1.0),
                },
            };
            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                rt.FillRoundedRectangle(&rr, &grad);
            }
        }
        if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(border), None) {
            rt.DrawRoundedRectangle(&rr, &bb, 0.9, None);
        }
        // Delicate top inner highlight for tactile depth
        let inset = radius.min((rect.right - rect.left) * 0.3);
        if rect.right - rect.left > inset * 2.0 + 4.0 {
            if let Ok(hb) = rt.CreateSolidColorBrush(
                &to_d2d_color(tokens.specular_top.with_alpha(tokens.specular_top.a * 0.48)),
                None,
            ) {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: rect.left + inset,
                        y: rect.top + 0.8,
                    },
                    D2D_POINT_2F {
                        x: rect.right - inset,
                        y: rect.top + 0.8,
                    },
                    &hb,
                    0.8,
                    None,
                );
            }
        }
    }
}

/// Paints a luminous Liquid Glass interactive tile/card (replaces flat solid accent blocks).
/// When `active`, renders a rich tinted glass gradient with a soft inner glow and bright rim;
/// when inactive, renders an elevated glass card with smooth hover brightening.
pub unsafe fn paint_tinted_card(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    tint_color: ColorRgba,
    active: bool,
    hovered: bool,
    tokens: FluentTokens,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    if !active {
        let fill = if hovered {
            tokens.card_bg_elevated
        } else {
            tokens.card_bg
        };
        let border = if hovered {
            tokens.surface_border
        } else {
            tokens.card_border
        };
        unsafe {
            paint_elevated_card(rt, rect, radius, fill, border, tokens);
        }
        return;
    }

    // Active state: luminous Liquid Glass gradient + soft glowing halo + specular rim
    let top_col = tint_color
        .blend(ColorRgba::from_rgba_u8(255, 255, 255, 255), if hovered { 0.16 } else { 0.10 })
        .with_alpha(if tokens.is_dark { 0.90 } else { 0.92 });
    let bot_col = tint_color
        .blend(ColorRgba::from_rgba_u8(0, 0, 0, 255), 0.12)
        .with_alpha(if tokens.is_dark { 0.96 } else { 0.96 });
    let border_col = tint_color
        .blend(ColorRgba::from_rgba_u8(255, 255, 255, 255), 0.35)
        .with_alpha(0.65);

    unsafe {
        // Subtle colored ambient halo behind active tile
        if let Ok(halo) = rt.CreateSolidColorBrush(
            &to_d2d_color(tint_color.with_alpha(if tokens.is_dark { 0.22 } else { 0.16 })),
            None,
        ) {
            let halo_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left - 1.5,
                    top: rect.top - 1.5,
                    right: rect.right + 1.5,
                    bottom: rect.bottom + 1.5,
                },
                radiusX: radius + 1.5,
                radiusY: radius + 1.5,
            };
            rt.FillRoundedRectangle(&halo_rr, &halo);
        }

        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(top_col),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(bot_col),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.bottom.max(rect.top + 1.0),
                },
            };
            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                rt.FillRoundedRectangle(&rr, &grad);
            }
        }
        if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(border_col), None) {
            rt.DrawRoundedRectangle(&rr, &bb, 0.9, None);
        }
        let inset = radius.min((rect.right - rect.left) * 0.3);
        if rect.right - rect.left > inset * 2.0 + 4.0 {
            if let Ok(hb) = rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 118)),
                None,
            ) {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: rect.left + inset,
                        y: rect.top + 0.8,
                    },
                    D2D_POINT_2F {
                        x: rect.right - inset,
                        y: rect.top + 0.8,
                    },
                    &hb,
                    0.85,
                    None,
                );
            }
        }
    }
}

/// Paints a tactile circular badge/button with an optional soft colored halo when active.
pub unsafe fn paint_glowing_circle(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    cy: f32,
    radius: f32,
    fill: ColorRgba,
    halo_color: Option<ColorRgba>,
    is_dark: bool,
) {
    unsafe {
        if let Some(hc) = halo_color {
            if let Ok(hb) = rt.CreateSolidColorBrush(
                &to_d2d_color(hc.with_alpha(if is_dark { 0.28 } else { 0.20 })),
                None,
            ) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: radius + 2.5,
                        radiusY: radius + 2.5,
                    },
                    &hb,
                );
            }
        }
        if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fill), None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &fb,
            );
        }
    }
}

/// Paints a sleek pill badge (used for keyboard shortcut hints, category tags, and status pills).
pub unsafe fn paint_badge_pill(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    fill: ColorRgba,
    border: Option<ColorRgba>,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fill), None) {
            rt.FillRoundedRectangle(&rr, &fb);
        }
        if let Some(bc) = border {
            if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(bc), None) {
                rt.DrawRoundedRectangle(&rr, &bb, 0.85, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_resolution_honors_mode_and_accent() {
        let sys = SystemThemeSnapshot {
            dark_mode: true,
            accent_argb: 0xFF0078D4,
        };
        // Default HazelDeck signature theme uses warm hazelnut amber (#E0A552) on dark obsidian
        let hazel = FluentTokens::resolve(ThemeMode::System, sys);
        assert!(hazel.is_dark);
        assert!(hazel.accent.r > 0.8 && hazel.accent.g > 0.6 && hazel.accent.b < 0.4);
        assert!(hazel.glass_tint.a < hazel.surface_bg.a);

        // FluentNative follows Windows system accent
        let mut fluent_cfg = crate::config::ThemeConfig::default();
        fluent_cfg.preset = crate::config::ThemePreset::FluentNative;
        let dark = FluentTokens::resolve_with_theme(ThemeMode::System, sys, &fluent_cfg);
        assert!(dark.is_dark);
        assert!(dark.accent.b > 0.8);
        assert!(dark.accent_fg.r > 0.9); // white text on blue accent

        let forced_light = FluentTokens::resolve(ThemeMode::Light, sys);
        assert!(!forced_light.is_dark);
    }
}
