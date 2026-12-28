use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1CreateFactory,
    ID2D1DCRenderTarget, ID2D1Factory1, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Foundation::HWND;
use windows::core::{Result, w};

use super::theme::ColorRgba;

/// Shared single-threaded Direct2D & DirectWrite factories for all HazelDeck UI surfaces.
#[derive(Clone)]
pub struct D2dContext {
    pub d2d_factory: ID2D1Factory1,
    pub dwrite_factory: IDWriteFactory,
}

impl D2dContext {
    pub fn new() -> Result<Self> {
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        Ok(Self {
            d2d_factory,
            dwrite_factory,
        })
    }

    pub fn create_hwnd_target(
        &self,
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        dpi: u32,
    ) -> Result<ID2D1HwndRenderTarget> {
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: width_px.max(1),
                height: height_px.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        unsafe { self.d2d_factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
    }

    /// Creates a Direct2D DC render target with premultiplied alpha for per-pixel transparent
    /// `WS_EX_LAYERED` windows updated via `UpdateLayeredWindow`.
    pub fn create_dc_render_target(&self, dpi: u32) -> Result<ID2D1DCRenderTarget> {
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            ..Default::default()
        };
        unsafe { self.d2d_factory.CreateDCRenderTarget(&rt_props) }
    }

    pub fn create_text_format(&self, size_dip: f32) -> Result<IDWriteTextFormat> {
        self.create_text_format_weighted(size_dip, true)
    }

    pub fn create_text_format_weighted(
        &self,
        size_dip: f32,
        semi_bold: bool,
    ) -> Result<IDWriteTextFormat> {
        unsafe {
            self.dwrite_factory.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                if semi_bold {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip,
                w!("en-us"),
            )
        }
    }

    /// Creates a centered DirectWrite format using Windows 11's native `Segoe Fluent Icons` font
    /// for razor-sharp, subpixel-antialiased Fluent UI glyphs at any DPI.
    pub fn create_icon_format(&self, size_dip: f32) -> Result<IDWriteTextFormat> {
        unsafe {
            let fmt = self
                .dwrite_factory
                .CreateTextFormat(
                    w!("Segoe Fluent Icons"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size_dip,
                    w!("en-us"),
                )
                .or_else(|_| {
                    self.dwrite_factory.CreateTextFormat(
                        w!("Segoe MDL2 Assets"),
                        None,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_dip,
                        w!("en-us"),
                    )
                })?;
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            Ok(fmt)
        }
    }

    /// Configures a text format for crisp single-line rendering with automatic `…` ellipsis trimming
    /// so long titles never wrap vertically or overflow their pill/row bounds.
    pub fn set_single_line_ellipsis(&self, fmt: &IDWriteTextFormat) {
        unsafe {
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            if let Ok(sign) = self.dwrite_factory.CreateEllipsisTrimmingSign(fmt) {
                let _ = fmt.SetTrimming(&trimming, Some(&sign));
            } else {
                let _ = fmt.SetTrimming(&trimming, None);
            }
        }
    }
}

/// Draws a single native `Segoe Fluent Icons` glyph centered inside `rect`.
#[inline]
pub unsafe fn draw_fluent_glyph(
    rt: &ID2D1RenderTarget,
    icon_fmt: &IDWriteTextFormat,
    brush: &ID2D1SolidColorBrush,
    glyph: char,
    rect: D2D_RECT_F,
) {
    let mut buf = [0u16; 2];
    let slice = glyph.encode_utf16(&mut buf);
    unsafe {
        rt.DrawText(
            slice,
            icon_fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

#[inline]
pub fn to_d2d_color(c: ColorRgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}
