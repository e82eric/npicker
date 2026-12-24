use egui::{Color32, FontDefinitions, FontFamily, FontId};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Palette {
    pub background: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub selection_background: Color32,
    pub selection_text: Color32,
    /// Preview selection fill. Text keeps its syntax/ANSI foreground colors.
    pub preview_selection_background: Color32,
    pub match_highlight: Color32,
    pub divider: Color32,
    pub error: Color32,
    pub accent: Color32,
    /// Copy cursor fill; None uses accent.
    pub copy_cursor_background: Option<Color32>,
    pub success: Color32,
    /// Optional copy-mode colors; None preserves the generic palette defaults.
    pub search_match_background: Option<Color32>,
    pub search_match_text: Option<Color32>,
    pub search_active_background: Option<Color32>,
    pub search_active_text: Option<Color32>,
    /// Peak of the yank pulse; None uses the preview selection pushed toward
    /// the text color. Only the background changes, so text keeps its colors.
    pub yank_background: Option<Color32>,
    /// Line-yank origin row (`Y` hints). None derives a muted bar from the
    /// background and text, with the background color as its text.
    pub cursor_line_background: Option<Color32>,
    pub cursor_line_text: Option<Color32>,
}
impl Palette {
    /// Background and text of the line-yank origin row.
    pub fn cursor_line_colors(&self) -> (Color32, Color32) {
        let background = self
            .cursor_line_background
            .unwrap_or_else(|| blend(self.background, self.text, 0.60));
        (background, self.cursor_line_text.unwrap_or(self.background))
    }
    /// The yank pulse background at `strength`, from the background up to the
    /// peak: lighter than the selection on dark themes and darker on light ones.
    pub fn yank_pulse_background(&self, strength: f32) -> Color32 {
        let peak = self
            .yank_background
            .unwrap_or_else(|| blend(self.preview_selection_background, self.text, 0.30));
        blend(self.background, peak, strength)
    }
    /// Fill under a result row the pointer is over: halfway between the
    /// background and the selection, so the selected row still stands out.
    pub fn hover_background(&self) -> Color32 {
        blend(self.background, self.selection_background, 0.5)
    }
}
pub(crate) fn blend(a: Color32, b: Color32, amount: f32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) * (1.0 - amount) + f32::from(b) * amount).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}
impl Default for Palette {
    fn default() -> Self {
        Self {
            background: Color32::from_rgb(0x1d, 0x20, 0x21),
            text: Color32::from_rgb(235, 219, 178),
            muted: Color32::from_rgb(168, 153, 132),
            selection_background: Color32::from_rgb(0x3d, 0x39, 0x37),
            selection_text: Color32::from_rgb(0xeb, 0xdb, 0xb2),
            preview_selection_background: Color32::from_rgb(0x66, 0x5c, 0x54),
            match_highlight: Color32::from_rgb(0xfb, 0x49, 0x34),
            divider: Color32::from_rgb(0x92, 0x83, 0x74),
            error: Color32::from_rgb(251, 73, 52),
            accent: Color32::from_rgb(250, 189, 47),
            copy_cursor_background: None,
            success: Color32::from_rgb(184, 187, 38),
            search_match_background: None,
            search_match_text: None,
            search_active_background: None,
            search_active_text: None,
            yank_background: None,
            cursor_line_background: None,
            cursor_line_text: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Typography {
    pub normal: FontId,
    pub bold: FontId,
    /// Logical points, not framebuffer pixels.
    pub row_height: f32,
    pub cell_width: f32,
    /// How tall the rows of pages are, of previews and output pages, in
    /// points: a cell of the host's. `None` has them as tall as a picker's.
    pub page_row_height: Option<f32>,
}
impl Default for Typography {
    fn default() -> Self {
        Self {
            normal: FontId::monospace(14.0),
            bold: FontId::monospace(14.0),
            row_height: 20.0,
            cell_width: 8.5,
            page_row_height: None,
        }
    }
}
impl Typography {
    /// Rows of a picker's list and prompt, and those of pages that have no
    /// height of their own, have three logical points of padding on each side.
    pub fn preview_row_height(&self, ctx: &egui::Context) -> f32 {
        let scale = ctx.pixels_per_point().max(0.01);
        ((self.preview_cell_height(ctx) + 6.0) * scale).round() / scale
    }

    /// Height of a row of a page, a preview or an output page, on whole
    /// physical pixels.
    pub fn page_row(&self, ctx: &egui::Context) -> f32 {
        let Some(height) = self.page_row_height else {
            return self.preview_row_height(ctx);
        };
        let scale = ctx.pixels_per_point().max(0.01);
        (height * scale).round().max(1.0) / scale
    }

    /// How many of a page's columns there are in `width` points. A cell of
    /// whole pixels is seldom a whole number of points, so a width that is
    /// exactly so many cells may come out a little less than that.
    pub fn page_columns(&self, width: f32) -> usize {
        (width / self.cell_width.max(1.0) + 0.01)
            .floor()
            .clamp(1.0, 4096.0) as usize
    }

    /// How many of a page's rows there are in `height` points, at least one.
    pub fn page_rows(&self, ctx: &egui::Context, height: f32) -> usize {
        ((height / self.page_row(ctx).max(1.0) + 0.01).floor() as usize).max(1)
    }

    /// Height of a page's row drawn `scale` times the text size, such as a
    /// heading, on whole physical pixels.
    pub fn scaled_preview_row_height(&self, ctx: &egui::Context, scale: f32) -> f32 {
        let height = self.page_row(ctx);
        if scale == 1.0 {
            return height;
        }
        let pixels = ctx.pixels_per_point().max(0.01);
        (height * scale * pixels).round().max(1.0) / pixels
    }

    /// Preview cell height follows the larger of the normal and bold font
    /// metrics, rounded to a whole physical pixel at the current DPI.
    /// Shared row layout adds padding to this font height.
    pub fn preview_cell_height(&self, ctx: &egui::Context) -> f32 {
        let height = ctx.fonts_mut(|fonts| {
            fonts
                .row_height(&self.normal)
                .max(fonts.row_height(&self.bold))
        });
        let scale = ctx.pixels_per_point().max(0.01);
        (height * scale).round().max(1.0) / scale
    }

    /// Use host-provided physical cell metrics at the current DPI.
    pub fn with_cell_metrics(
        mut self,
        width_px: f32,
        height_px: f32,
        pixels_per_point: f32,
    ) -> Self {
        let scale = pixels_per_point.max(0.01);
        self.cell_width = (width_px / scale).max(1.0);
        self.row_height = (height_px / scale).max(1.0);
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Appearance {
    pub palette: Palette,
    pub typography: Typography,
}

/// Owned font data; host FFI buffers can be released immediately after copying.
#[derive(Clone)]
pub struct FontFace {
    pub bytes: Vec<u8>,
    pub face_index: u32,
}
impl FontFace {
    /// Add a named family without removing fonts already registered by the host.
    /// The host calls `Context::set_fonts` once after registering its faces.
    pub fn register(
        self,
        definitions: &mut FontDefinitions,
        name: impl Into<String>,
    ) -> FontFamily {
        let name = name.into();
        let mut data = egui::FontData::from_owned(self.bytes);
        data.index = self.face_index;
        definitions.font_data.insert(name.clone(), Arc::new(data));
        let mut fallback = definitions
            .families
            .get(&FontFamily::Monospace)
            .cloned()
            .unwrap_or_default();
        fallback.insert(0, name.clone());
        let family = FontFamily::Name(name.into());
        definitions.families.insert(family.clone(), fallback);
        family
    }
}
