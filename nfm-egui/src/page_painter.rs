//! Pages drawn by the host: a terminal draws a page with what it draws its own
//! text with, in place of what egui draws here.
//!
//! The page is a preview's or an output page's. Everything marked in its text,
//! the cursor, a selection, matches and labels, is in its cells when the host
//! is given it: nothing is drawn here beside it or over it. A picture is no page:
//! egui draws it.
use crate::preview::{Gutter, PreviewCell};
use egui::{Color32, Rect, Vec2, vec2};
use std::sync::Arc;

/// Draws one page. Each page has one of its own, which can keep what it drew:
/// `set_page_painter` of a `Picker` or an `Output`.
pub trait PagePainter {
    /// Draw `page` at `rect`, whose top left is on a whole pixel and which is
    /// as large as the page's `size`, for a pane that `ctx` draws. It is asked
    /// every pass, also for a page that is as it was. `None` leaves the page
    /// to be drawn as it is without a host.
    fn paint(&self, ctx: &egui::Context, rect: Rect, page: Arc<GridPage>) -> Option<egui::Shape>;
}

/// A page as it is drawn, with everything marked in it.
///
/// Its first columns can have the numbers of its lines. The rest is the text.
#[derive(Clone, Debug)]
pub struct GridPage {
    /// What it is drawn in, in pixels: as wide as its pane, which is mostly
    /// more than its columns are.
    pub size: [u32; 2],
    pub columns: usize,
    /// How many of the columns have line numbers in place of text.
    pub leading: usize,
    /// The rows the pane has. There can be cells for fewer.
    pub rows: usize,
    pub cells: Vec<PreviewCell>,
    /// The size of a cell, in points.
    pub cell: Vec2,
    /// What is behind the page, for cells that have nothing behind them.
    pub background: Color32,
    /// The color of the page's text, for text that has no other.
    pub foreground: Color32,
}

impl Default for GridPage {
    fn default() -> Self {
        Self {
            size: [0; 2],
            columns: 0,
            leading: 0,
            rows: 0,
            cells: Vec::new(),
            cell: Vec2::ZERO,
            background: Color32::TRANSPARENT,
            foreground: Color32::WHITE,
        }
    }
}
impl GridPage {
    /// Put the numbers of `gutter` in columns before the text.
    pub(crate) fn number(&mut self, gutter: &Gutter, palette: &crate::Palette) {
        let columns = self.columns.max(1);
        let lines = self.cells.len().div_ceil(columns).max(gutter.numbers.len());
        let mut text = std::mem::take(&mut self.cells).into_iter();
        let cell = PreviewCell {
            text: " ".into(),
            foreground: self.foreground,
            background: self.background,
            ..Default::default()
        };
        self.cells.reserve(lines.min(self.rows) * (gutter.columns + columns));
        for y in 0..lines.min(self.rows) {
            let mut before = vec![cell.clone(); gutter.columns];
            if let Some(Some(number)) = gutter.numbers.get(y) {
                // The last column is always empty.
                let room = gutter.columns.saturating_sub(1);
                let digits = number.text.len();
                let start = match number.left_aligned {
                    true => 0,
                    false => room.saturating_sub(digits),
                };
                let shown = number.text.chars().skip(digits.saturating_sub(room));
                for (cell, digit) in before[start..].iter_mut().zip(shown) {
                    cell.text = digit.into();
                    (cell.bold, cell.foreground) = match number.current {
                        true => (true, palette.text),
                        false => (false, palette.muted),
                    };
                }
            }
            self.cells.append(&mut before);
            let shown = self.cells.len() + columns;
            self.cells.extend(text.by_ref().take(columns));
            self.cells.resize(shown, cell.clone());
        }
        self.leading = gutter.columns;
        self.columns = gutter.columns + columns;
    }
    /// The cells of its text alone.
    fn text(&self) -> Vec<PreviewCell> {
        let text = self.cells.chunks(self.columns.max(1));
        text.flat_map(|row| row.iter().skip(self.leading).cloned()).collect()
    }
}

/// Have `painter` draw `page` where `ui` is. It takes the room it takes when it
/// is drawn without a host. The cells of the text are given back, with nothing
/// drawn and no room taken, if the host leaves it.
pub(crate) fn paint(
    ui: &mut egui::Ui,
    painter: &dyn PagePainter,
    mut page: GridPage,
) -> Result<(), Vec<PreviewCell>> {
    let scale = ui.ctx().pixels_per_point();
    let origin = (ui.cursor().min.to_vec2() * scale).round() / scale;
    let text = ui.available_width();
    // Line numbers are to the left of the room there is for the text.
    let left = origin - vec2(page.leading as f32 * page.cell.x, 0.0);
    let pixels = |points: f32| (points * scale).round() as u32;
    let across = page.columns as u32 * pixels(page.cell.x);
    page.size = [
        across.max(pixels(origin.x + text - left.x)),
        page.rows as u32 * pixels(page.cell.y),
    ];
    let size = vec2(page.size[0] as f32, page.size[1] as f32) / scale;
    let rect = Rect::from_min_size(left.to_pos2(), size);
    let page = Arc::new(page);
    let Some(shape) = painter.paint(ui.ctx(), rect, page.clone()) else {
        return Err(page.text());
    };
    for _ in page.cells.chunks(page.columns.max(1)).take(page.rows) {
        ui.allocate_exact_size(vec2(text, page.cell.y), egui::Sense::hover());
    }
    let pane = Rect::from_min_max(rect.min, egui::pos2(origin.x + text, rect.bottom()));
    ui.painter().with_clip_rect(pane.intersect(ui.clip_rect())).add(shape);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, preview};
    use crate::preview::Preview;
    use crate::preview_copy::GutterNumber;
    use egui::{Context, Shape, pos2};
    use std::borrow::Cow;
    use std::cell::RefCell;

    const GRID: Color32 = Color32::from_rgb(1, 2, 3);
    /// As wide and as tall as a cell is in these tests.
    const CELL: Vec2 = vec2(10.0, 20.0);

    /// Fills the page with `GRID`, and keeps what it was asked for. It leaves
    /// the page if `leaves`.
    #[derive(Default)]
    struct Fake {
        asked: RefCell<Vec<(Rect, Arc<GridPage>)>>,
        leaves: bool,
    }
    impl PagePainter for Fake {
        fn paint(&self, _: &Context, rect: Rect, page: Arc<GridPage>) -> Option<Shape> {
            self.asked.borrow_mut().push((rect, page));
            (!self.leaves).then(|| Shape::rect_filled(rect, 0.0, GRID))
        }
    }

    /// Eight cells by three rows: a letter, and in the second row `text`.
    fn page(text: &str) -> Preview {
        let cell = PreviewCell {
            text: " ".into(),
            ..Default::default()
        };
        let mut cells = vec![cell; 24];
        cells[0].text = "H".into();
        for (cell, letter) in cells[8 + 3..].iter_mut().zip(text.chars()) {
            cell.text = letter.into();
        }
        Preview::Grid {
            columns: 8,
            cells,
            total_rows: 3,
            lines: None,
        }
    }
    /// What a host is asked for `page`.
    fn asked(gutter: Option<Gutter>, page: &Preview, scale: f32) -> Arc<GridPage> {
        let painter = Fake::default();
        draw_beside(gutter, page, pos2(50.0, 0.0), scale, Some(&painter));
        let (_, asked) = painter.asked.borrow().last().unwrap().clone();
        asked
    }
    fn appearance() -> Appearance {
        let mut appearance = Appearance::default();
        appearance.typography.cell_width = CELL.x;
        appearance.typography.page_row_height = Some(CELL.y);
        appearance
    }
    /// What is drawn, with its clip, and where the next thing would go.
    fn draw(
        page: &Preview,
        at: egui::Pos2,
        scale: f32,
        painter: Option<&Fake>,
    ) -> (Vec<(Rect, Shape)>, egui::Pos2) {
        draw_beside(None, page, at, scale, painter)
    }
    fn draw_beside(
        gutter: Option<Gutter>,
        page: &Preview,
        at: egui::Pos2,
        scale: f32,
        painter: Option<&Fake>,
    ) -> (Vec<(Rect, Shape)>, egui::Pos2) {
        let ctx = Context::default();
        ctx.set_pixels_per_point(scale);
        let mut next = at;
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            let room = Rect::from_min_size(at, vec2(100.0, 200.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(room), |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let painter = painter.map(|painter| painter as &dyn PagePainter);
                let (page, gutter) = (Cow::Borrowed(page), gutter.clone());
                preview::paint_page(ui, page, &appearance(), 3, gutter, painter);
                next = ui.cursor().min;
            });
        });
        frame.textures_delta.clear();
        let shapes = frame
            .shapes
            .into_iter()
            .map(|shape| (shape.clip_rect, shape.shape));
        (shapes.filter(|(_, shape)| *shape != Shape::Noop).collect(), next)
    }
    /// What each shape is, and how much of it there is to see.
    fn seen(shapes: &[(Rect, Shape)]) -> Vec<(&'static str, Rect)> {
        shapes
            .iter()
            .map(|(clip, shape)| match shape {
                Shape::Rect(rect) if rect.fill == GRID => ("grid", rect.rect.intersect(*clip)),
                other => panic!("{other:?}"),
            })
            .collect()
    }
    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    }

    #[test]
    fn a_host_draws_all_of_a_page() {
        let painter = Fake::default();
        let page = page("ab");
        let (shapes, _) = draw(&page, pos2(0.0, 0.0), 1.0, Some(&painter));
        // As wide as the pane, and nothing else is drawn.
        assert_eq!(seen(&shapes), [("grid", rect(0.0, 0.0, 100.0, 60.0))]);
        let page = asked(None, &page, 1.0);
        assert_eq!((page.columns, page.rows, page.cells.len()), (8, 3, 24));
        assert_eq!((page.cell, page.size), (CELL, [100, 60]));
        let palette = Appearance::default().palette;
        assert_eq!(
            (page.background, page.foreground),
            (palette.background, palette.text)
        );
    }
    /// A line that is not wrapped may be wider than any frame can be.
    #[test]
    fn a_host_is_given_one_column_more_than_are_seen() {
        let columns = 5000;
        let text = |x: usize| match x {
            9 => "猫".to_owned(),
            10 => String::new(),
            _ => (x % 10).to_string(),
        };
        let cells = (0..columns * 3).map(|at| PreviewCell { text: text(at % columns), ..Default::default() });
        let page = Preview::Grid { columns, cells: cells.collect(), total_rows: 3, lines: None };
        // Ten are in the pane, whose text is right of the numbers. A character
        // that begins in the last of them is whole.
        let gutter = Gutter { columns: 4, numbers: Vec::new() };
        for (gutter, leading) in [(None, 0), (Some(gutter), 4)] {
            let page = asked(gutter, &page, 1.0);
            assert_eq!((page.leading, page.columns, page.size), (leading, leading + 11, [(leading as u32 + 11) * 10, 60]));
            for row in page.cells.chunks(page.columns) {
                let shown: Vec<_> = row[leading..].iter().map(|cell| cell.text.clone()).collect();
                assert_eq!(shown, (0..11).map(text).collect::<Vec<_>>());
            }
        }
        // Drawn without the host after all, it is the same.
        let leaves = Fake { leaves: true, ..Default::default() };
        let texts = |painter| {
            let (shapes, next) = draw(&page, pos2(0.0, 0.0), 1.0, painter);
            (shapes.iter().filter(|(_, shape)| matches!(shape, Shape::Text(_))).count(), next)
        };
        assert!(texts(Some(&leaves)).0 > 0);
        assert_eq!(texts(Some(&leaves)).1, texts(None).1);
    }

    #[test]
    fn a_selection_is_in_all_the_whole_cells_of_the_pane_at_any_scale() {
        use crate::copy_mode::{CellPosition, VisualMode};
        // The cells are 10 by 20 pixels at each of them, and there are 7 more.
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let text = Preview::Text("a\nb".into());
            let mut copy = crate::preview_copy::PreviewCopyMode::text(&text, 0, 3).unwrap();
            copy.mode.toggle_visual(VisualMode::Linewise);
            copy.mode.cursor = CellPosition { x: 0, y: 1 };
            let painter = Fake::default();
            let ctx = Context::default();
            ctx.set_pixels_per_point(scale);
            let mut appearance = appearance();
            appearance.typography.cell_width = CELL.x / scale;
            appearance.typography.page_row_height = Some(CELL.y / scale);
            for _ in 0..2 {
                let mut frame = ctx.run_ui(Default::default(), |ui| {
                    let room = Rect::from_min_size(pos2(8.0, 4.0), vec2(107.0, 200.0) / scale);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(room), |ui| {
                        copy.paint_layers(ui, &appearance, 3, true, None, Some(&painter));
                    });
                });
                frame.textures_delta.clear();
            }
            let (_, page) = painter.asked.borrow().last().unwrap().clone();
            assert_eq!((page.size, page.columns, page.cells.len()), ([107, 60], 10, 20), "{scale}");
            let selected = appearance.palette.preview_selection_background;
            // But for the cursor, which is on the second row.
            let all = |cells: &[PreviewCell]| cells.iter().all(|cell| cell.background == selected);
            assert!(all(&page.cells[..10]) && all(&page.cells[11..]), "{scale}");
        }
    }

    /// The host is not asked for a picture, which is drawn as it is without one.
    #[test]
    fn a_picture_preview_is_drawn_by_egui_beside_a_host() {
        let image = egui::ColorImage::filled([30, 20], Color32::RED);
        let page = Preview::Image(Arc::new(preview::PreviewImage::new(image)));
        let painter = Fake::default();
        let (shapes, next) = draw(&page, pos2(3.0, 4.0), 1.0, Some(&painter));
        assert!(painter.asked.borrow().is_empty());
        assert_eq!(shapes.len(), 1);
        assert_eq!(next, draw(&page, pos2(3.0, 4.0), 1.0, None).1);
    }

    #[test]
    fn a_hosts_page_is_on_whole_pixels_and_takes_the_room_it_did() {
        for scale in [1.0, 1.25, 1.33, 1.5, 2.0] {
            let at = pos2(10.3, 7.4);
            let painter = Fake::default();
            let (_, next) = draw(&page("a"), at, scale, Some(&painter));
            assert_eq!(next, draw(&page("a"), at, scale, None).1, "{scale}");
            for (rect, page) in painter.asked.borrow().iter() {
                for side in [rect.left(), rect.top(), page.cell.y] {
                    let pixels = side * scale;
                    assert!((pixels - pixels.round()).abs() < 0.001, "{scale} {side}");
                }
                assert!((rect.min - at).length() <= 1.0 / scale);
                let size = page.size.map(|side| side as f32 / scale);
                assert!((rect.size() - Vec2::from(size)).length() < 0.001);
            }
        }
    }

    #[test]
    fn a_page_the_host_leaves_is_drawn_as_it_is_without_one() {
        let painter = Fake {
            leaves: true,
            ..Default::default()
        };
        let left = draw(&page("ab"), pos2(3.0, 4.0), 1.0, Some(&painter));
        assert!(!painter.asked.borrow().is_empty());
        assert_eq!(left, draw(&page("ab"), pos2(3.0, 4.0), 1.0, None));
        assert!(
            left.0
                .iter()
                .any(|(_, shape)| matches!(shape, Shape::Text(_)))
        );
    }

    /// Numbers for the first and the last of three rows, in `columns` cells.
    fn gutter(columns: usize) -> Gutter {
        let number = |text: &str, current| {
            let text = text.into();
            Some(GutterNumber { text, current, left_aligned: current })
        };
        Gutter { columns, numbers: vec![number("9", false), None, number("10", true)] }
    }

    #[test]
    fn a_host_draws_line_numbers_in_cells_before_the_text() {
        let painter = Fake::default();
        let at = pos2(50.0, 0.0);
        let page = page("ab");
        let (shapes, next) = draw_beside(Some(gutter(4)), &page, at, 1.0, Some(&painter));
        assert_eq!(seen(&shapes), [("grid", rect(10.0, 0.0, 140.0, 60.0))]);
        assert_eq!(next, draw(&page, at, 1.0, None).1);
        let asked = asked(Some(gutter(4)), &page, 1.0);
        assert_eq!((asked.columns, asked.leading, asked.cells.len()), (12, 4, 36));
        let rows: Vec<String> = asked
            .cells
            .chunks(12)
            .map(|row| row[..4].iter().map(|cell| cell.text.as_str()).collect())
            .collect();
        assert_eq!(rows, ["  9 ", "    ", "10  "]);
        let palette = Appearance::default().palette;
        assert_eq!((asked.cells[2].foreground, asked.cells[2].bold), (palette.muted, false));
        assert_eq!((asked.cells[24].foreground, asked.cells[24].bold), (palette.text, true));
        let Preview::Grid { cells, .. } = &page else {
            unreachable!()
        };
        assert_eq!(&asked.text(), cells);

        // One that the host leaves is as it is without a host.
        let leaves = Fake { leaves: true, ..Default::default() };
        let left = draw_beside(Some(gutter(4)), &page, at, 1.0, Some(&leaves));
        assert_eq!(left, draw_beside(Some(gutter(4)), &page, at, 1.0, None));
        let numbers = left.0.iter().filter_map(|(_, shape)| match shape {
            Shape::Text(text) if text.pos.x < 50.0 => Some(text.galley.text()),
            _ => None,
        });
        assert_eq!(numbers.collect::<Vec<_>>(), ["9", "10"]);
    }

    #[test]
    fn numbers_of_a_page_with_fewer_lines_and_too_many_digits_stay_in_their_cells() {
        let mut page = GridPage { columns: 2, rows: 4, cells: vec![PreviewCell::default(); 2], ..Default::default() };
        let mut numbers = gutter(3).numbers;
        numbers[0].as_mut().unwrap().text = "1234".into();
        page.number(&Gutter { columns: 3, numbers }, &Appearance::default().palette);
        assert_eq!((page.columns, page.cells.len()), (5, 15));
        let first: String = page.cells[..3].iter().map(|cell| cell.text.as_str()).collect();
        assert_eq!(first, "34 ");
    }

    /// All of a pane whose page has `size` points of room.
    fn whole_pane(at: egui::Pos2, size: Vec2) -> crate::Placement {
        use crate::picker::{PANEL_FRAME_HEIGHT, PANEL_FRAME_WIDTH};
        let frame = vec2(PANEL_FRAME_WIDTH, PANEL_FRAME_HEIGHT);
        let mut placement = crate::Placement::new(Rect::from_min_size(at, size + frame));
        placement.position = crate::Position::FullPane;
        placement
    }

    /// At a scale that is no whole number a cell of whole pixels is not a
    /// whole number of points, and a pane of exactly so many cells has them
    /// all, wherever it is.
    #[test]
    fn a_pane_has_the_columns_and_rows_it_was_made_for_at_any_scale() {
        use crate::{Output, OutputConfig, OutputWriter};
        use std::rc::Rc;
        for scale in [1.0, 1.1, 1.25, 1.5, 1.75, 2.0] {
            for (width, height) in [(7.0, 15.0), (10.0, 21.0), (13.0, 27.0)] {
                for columns in [20_usize, 41, 83, 100, 119] {
                    let ctx = Context::default();
                    ctx.set_pixels_per_point(scale);
                    let mut appearance = appearance();
                    appearance.typography.cell_width = width / scale;
                    appearance.typography.page_row_height = Some(height / scale);
                    let writer = OutputWriter::new();
                    let text = "y\n".repeat(100) + &"x".repeat(119 * 20);
                    writer.publish(crate::styled_document::StyledDocument::from_text(&text));
                    let mut output = Output::new("scaled", OutputConfig::default(), writer);
                    let painter = Rc::new(Fake::default());
                    output.set_page_painter(Some(painter.clone()));
                    let at = pos2(317.0 / scale, 203.0 / scale);
                    let size = vec2(columns as f32 * width, 17.0 * height) / scale;
                    let placement = whole_pane(at, size);
                    // The scale is that of the frame after it was set.
                    for _ in 0..2 {
                        let mut frame = ctx.run_ui(Default::default(), |ui| {
                            output.show(ui.ctx(), placement, &appearance, false);
                        });
                        frame.textures_delta.clear();
                    }
                    let asked = painter.asked.borrow();
                    let (rect, page) = asked.last().unwrap();
                    let what = format!("{columns} cells of {width} at {scale}");
                    assert_eq!((page.columns, page.rows), (columns, 17), "{what}");
                    // It shows its end, where the last row may not be full.
                    let full = |cell: &PreviewCell| cell.text == "x";
                    assert!(page.cells[..columns].iter().all(full), "{what}");
                    // The host draws it in as many whole pixels.
                    let pixels = [
                        rect.left(),
                        rect.top(),
                        rect.width(),
                        rect.height(),
                        page.cell.x,
                        page.cell.y,
                    ];
                    for side in pixels.map(|side| side * scale) {
                        assert!((side - side.round()).abs() < 0.01, "{what}: {side}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_output_page_gives_the_host_what_is_marked_in_it() {
        use crate::{Output, OutputConfig, OutputWriter};
        use egui::{Event, Key, Modifiers};
        use std::rc::Rc;
        let ctx = Context::default();
        let writer = OutputWriter::new();
        writer.publish(crate::styled_document::StyledDocument::from_text(
            "one\ntwo\nthree",
        ));
        let mut output = Output::new("host", OutputConfig::default(), writer);
        let painter = Rc::new(Fake::default());
        output.set_page_painter(Some(painter.clone()));
        let draw = |keys: &[(Key, bool)], output: &mut Output| {
            let events = keys.iter().map(|&(key, shift)| Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers {
                    shift,
                    ..Default::default()
                },
            });
            let input = egui::RawInput {
                events: events.collect(),
                ..Default::default()
            };
            let placement = whole_pane(pos2(10.0, 10.0), vec2(407.0, 200.0));
            let mut frame = ctx.run_ui(input, |ui| {
                output.show(ui.ctx(), placement, &appearance(), false);
            });
            frame.textures_delta.clear();
            frame
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, Shape::Text(_)))
        };
        // No text of egui's is drawn, nor when lines are selected.
        assert!(!draw(&[], &mut output));
        assert!(!draw(&[(Key::V, true), (Key::K, false)], &mut output));
        let (at, page) = painter.asked.borrow().last().unwrap().clone();
        // Its rows are marked to the last cell, and what is past that is not.
        assert_eq!((page.columns, page.size[0], at.width()), (40, 407, 407.0));
        let palette = appearance().palette;
        let marked = |row: &[PreviewCell]| {
            let of = |color| row.iter().filter(|cell| cell.background == color).count();
            [of(palette.preview_selection_background), of(palette.accent)]
        };
        let marked: Vec<_> = page.cells.chunks(40).map(marked).collect();
        assert_eq!(marked[..3], [[0, 0], [39, 1], [40, 0]]);
        assert_eq!(
            page.cells[..3]
                .iter()
                .map(|cell| cell.text.as_str())
                .collect::<String>(),
            "one"
        );
        output.set_page_painter(None);
        let asked = painter.asked.borrow().len();
        assert!(draw(&[], &mut output));
        assert_eq!(painter.asked.borrow().len(), asked);
    }
}
