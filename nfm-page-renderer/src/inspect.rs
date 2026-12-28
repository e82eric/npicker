//! A page made by hand, for tests here and a host's own.
use crate::{Context, Host, Painter};
use egui::Color32;
use nfm_egui::{GridPage, PagePainter as _, Palette, PreviewCell};
use std::rc::Rc;
use std::sync::Arc;

pub use crate::thread::Holder;

/// The lines that are selected.
pub const SELECTED: std::ops::Range<i32> = 16..18;

/// With room past the last column at any scale that is a quarter of a whole number.
pub const SIZE: [f32; 2] = [623.0, 520.0];

/// A page and what draws it, with no npicker and no window around it. It has lines without
/// end, which are scrolled, with numbers before them, and two that are selected. Its colors
/// are those of `Palette::default`.
pub struct Pane {
    pub painter: Painter,
    pub ctx: egui::Context,
    pub rect: egui::Rect,
    /// The line that its first row has.
    pub top: i32,
    /// The columns its numbers have.
    pub leading: usize,
}

impl Pane {
    /// `size` is in points.
    pub fn new(host: Rc<dyn Host>, context: &Context, scale: f32, size: [f32; 2]) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        // Where a pane may well be: on a whole pixel, at no whole point.
        let at = (egui::vec2(41.0, 33.0) / scale).to_pos2();
        let mut pane = Self { painter: Painter::new(host, context), ctx, rect: egui::Rect::from_min_size(at, size.into()), top: 0, leading: 5 };
        // The scale is that of the frame after it was set.
        pane.frame();
        pane.frame();
        pane
    }

    /// One pass of the window's, which may show an earlier page.
    pub fn pass(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let ctx = self.ctx.clone();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let page = self.page(ui.ctx().pixels_per_point());
            let size = egui::vec2(page.size[0] as f32, page.size[1] as f32) / ui.ctx().pixels_per_point();
            if let Some(shape) = self.painter.paint(ui.ctx(), egui::Rect::from_min_size(self.rect.min, size), page) {
                ui.painter().with_clip_rect(self.rect).add(shape);
            }
        });
        output.textures_delta.clear();
        output.shapes
    }

    /// What a pass shows once the thread that draws the page is done with it.
    pub fn frame(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = self.pass();
        while self.painter.settle() {
            shapes = self.pass();
        }
        shapes
    }

    /// The page as it is now, for `scale`.
    pub fn page(&self, scale: f32) -> Arc<GridPage> {
        let palette = Palette::default();
        let cell = self.painter.cell(scale).unwrap();
        // As much as there is of the pane, in whole rows.
        let [width, height] = [self.rect.width(), self.rect.height()].map(|side| (side * scale).round() as u32);
        let [across, down] = [cell.x, cell.y].map(|side| (side * scale).round() as u32);
        let (columns, rows) = ((width / across) as usize, (height / down) as usize);
        let plain = PreviewCell { text: " ".into(), foreground: palette.text, background: palette.background, ..Default::default() };
        let mut cells = Vec::with_capacity(columns * rows);
        for y in 0..rows as i32 {
            let line = self.top + y;
            let mut row = vec![plain.clone(); columns];
            for (cell, digit) in row.iter_mut().zip(format!("{line:>0$}", self.leading - 1).chars()) {
                cell.text = digit.into();
            }
            // Each is another, and has more than one kind of cell.
            let style = PreviewCell {
                bold: line % 3 == 0,
                italic: line % 4 == 1,
                underline: line % 5 == 2,
                strikethrough: line % 7 == 3,
                inverse: line % 11 == 4,
                faint: line % 6 == 5,
                foreground: [palette.text, palette.accent, Color32::from_rgb(200, 90, 40)][line as usize % 3],
                background: [palette.background, Color32::from_rgb(30, 60, 50)][usize::from(line % 8 == 6)],
                ..plain.clone()
            };
            let mut x = self.leading;
            for character in format!("line {line} => 猫 e\u{301} └─┘ {}", "and more of it ".repeat(line as usize % 9)).chars() {
                match character {
                    '\u{301}' => row[x - 1].text.push(character),
                    // Slanted text reaches out of its cell: nothing is in the last one.
                    '猫' if x + 2 < columns => {
                        row[x] = PreviewCell { text: character.into(), ..style.clone() };
                        row[x + 1] = PreviewCell { text: String::new(), ..style.clone() };
                        x += 2;
                    }
                    _ if x + 1 < columns => {
                        row[x] = PreviewCell { text: character.into(), ..style.clone() };
                        x += 1;
                    }
                    _ => break,
                }
            }
            if SELECTED.contains(&line) {
                row[self.leading..].iter_mut().for_each(|cell| cell.background = palette.preview_selection_background);
            }
            cells.append(&mut row);
        }
        Arc::new(GridPage {
            size: [width, rows as u32 * down],
            columns,
            leading: self.leading,
            rows,
            cells,
            cell,
            background: palette.background,
            foreground: palette.text,
        })
    }
}
