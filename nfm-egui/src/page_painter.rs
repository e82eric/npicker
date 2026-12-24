//! Pages drawn by the host: a terminal draws the cells of a page with what it
//! draws its own with, in place of the text egui lays out here.
//!
//! The page is a preview's or an output page's. Everything marked in it, the
//! cursor, a selection, matches and labels, is in its cells when the host is
//! given it. What is not made of cells is still drawn here, around the host's
//! drawing: see [`GridPage`].
use crate::figure::GridFigure;
use crate::preview::{Gutter, PreviewCell};
use crate::{Appearance, preview};
use egui::{Color32, Rect, Vec2, vec2};
use std::sync::Arc;

/// Draws the cells of one page. Each page has one of its own, which can keep
/// what it drew: `set_page_painter` of a `Picker` or an `Output`.
pub trait PagePainter {
    /// Draw `page` at `rect`, whose top left is on a whole pixel, for a pane
    /// that `ctx` draws. It is asked every pass, also for a page that is as
    /// it was. `None` leaves the page to be drawn as it is without a host.
    fn paint(&self, ctx: &egui::Context, rect: Rect, page: Arc<GridPage>) -> Option<PaintedPage>;
}

/// What a host drew.
pub struct PaintedPage {
    /// Draws the cells, over the page's background and leaving none of it
    /// clear. It is drawn again, clipped to them, for cells that are read on
    /// a figure.
    pub shape: egui::Shape,
    /// The page whose cells those are. It is an earlier one than was asked
    /// for while that is not ready: what is drawn around the cells is this
    /// page's, so that the two go together. An empty one has nothing.
    pub page: Arc<GridPage>,
}

/// A page of cells as it is drawn, with everything marked in it.
///
/// Its first columns can have the numbers of its lines. The rest is the text,
/// and where figures and fills are is counted from the top left of that.
///
/// From the bottom up: `fills`, the cells, which are the host's, the figures
/// and the lines under headings, and then the cells that have text on a
/// figure once more. Rows are all of one height: a host does not draw larger
/// ones larger, nor what a [`Foot`](crate::styled_document::Foot) has room for.
#[derive(Clone, Debug)]
pub struct GridPage {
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
    pub figures: Vec<GridFigure>,
    /// What is filled behind the cells, from the text's top left: a selection
    /// reaches the pane's edge, past the last column.
    pub fills: Vec<(Rect, Color32)>,
}
impl Default for GridPage {
    fn default() -> Self {
        Self {
            columns: 0,
            leading: 0,
            rows: 0,
            cells: Vec::new(),
            cell: Vec2::ZERO,
            background: Color32::TRANSPARENT,
            foreground: Color32::WHITE,
            figures: Vec::new(),
            fills: Vec::new(),
        }
    }
}
impl GridPage {
    /// The rows there are cells for.
    fn lines(&self) -> impl Iterator<Item = (usize, &[PreviewCell])> {
        self.cells
            .chunks(self.columns.max(1))
            .take(self.rows)
            .enumerate()
    }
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
    pub(crate) fn text(&self) -> Vec<PreviewCell> {
        let text = self.cells.chunks(self.columns.max(1));
        text.flat_map(|row| row.iter().skip(self.leading).cloned()).collect()
    }
    /// Where the cells are that have text on a figure, such as labels, from
    /// the text's top left. Those beside each other are one rectangle.
    fn text_on_figures(&self) -> Vec<Rect> {
        let mut found = Vec::new();
        for (y, row) in self.lines() {
            let row = row.get(self.leading..).unwrap_or_default();
            for figure in self.figures.iter().filter(|figure| figure.has_row(y)) {
                let first = figure.column.max(0) as usize;
                let end = (figure.column + figure.columns as isize).clamp(0, row.len() as isize);
                let mut start = None;
                for x in first..=end as usize {
                    let shows = x < end as usize
                        && match row[x].text.as_str() {
                            // The rest of a wide character goes with it.
                            "" => start.is_some(),
                            text => !row[x].invisible && !text.trim().is_empty(),
                        };
                    match (start, shows) {
                        (None, true) => start = Some(x),
                        (Some(from), false) => {
                            let at = vec2(from as f32, y as f32) * self.cell;
                            let size = vec2((x - from) as f32, 1.0) * self.cell;
                            found.push(Rect::from_min_size(at.to_pos2(), size));
                            start = None;
                        }
                        _ => {}
                    }
                }
            }
        }
        found
    }
}

/// Have `painter` draw `page` where `ui` is, and draw the rest of it around
/// that. It takes the room it takes when it is drawn without a host. False,
/// with nothing drawn and no room taken, if the host leaves it.
pub(crate) fn paint(
    ui: &mut egui::Ui,
    painter: &dyn PagePainter,
    page: &Arc<GridPage>,
    appearance: &Appearance,
) -> bool {
    let scale = ui.ctx().pixels_per_point();
    let origin = (ui.cursor().min.to_vec2() * scale).round() / scale;
    // Line numbers are to the left of the room there is for the text.
    let left = origin - vec2(page.leading as f32 * page.cell.x, 0.0);
    let whole = |page: &GridPage| {
        let size = vec2(page.columns as f32, page.rows as f32) * page.cell;
        Rect::from_min_size(left.to_pos2(), size)
    };
    let Some(painted) = painter.paint(ui.ctx(), whole(page), page.clone()) else {
        return false;
    };
    let width = ui.available_width();
    let pane = Rect::from_min_size(origin.to_pos2(), vec2(width, whole(page).height()));
    for _ in page.lines() {
        ui.allocate_exact_size(vec2(width, page.cell.y), egui::Sense::hover());
    }

    let PaintedPage { shape, page } = painted;
    let within = Rect::from_min_max(left.to_pos2(), pane.max).intersect(ui.clip_rect());
    // An earlier page may have had fewer columns of numbers.
    let origin = left + vec2(page.leading as f32 * page.cell.x, 0.0);
    let pane = Rect::from_min_max(origin.to_pos2(), pane.max);
    let clip = pane.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip);
    for (rect, color) in &page.fills {
        painter.rect_filled(rect.translate(origin), 0.0, *color);
    }
    ui.painter().with_clip_rect(within).add(shape.clone());
    for (y, row) in page.lines() {
        let at = origin + vec2(0.0, y as f32 * page.cell.y);
        // A page made for a taller pane ends where this one does.
        let rect = Rect::from_min_size(at.to_pos2(), vec2(pane.width(), page.cell.y)).intersect(pane);
        if !rect.is_positive() {
            break;
        }
        for figure in page.figures.iter().filter(|figure| figure.has_row(y)) {
            figure.paint_row(ui, rect, y, page.cell, appearance);
        }
        let across = (page.columns - page.leading) as f32 * page.cell.x;
        let text = row.get(page.leading..).unwrap_or_default();
        preview::paint_foot(&painter, rect, page.cell.y, across, text);
    }
    for cells in page.text_on_figures() {
        let clip = cells.translate(origin).intersect(clip);
        if clip.is_positive() {
            painter.with_clip_rect(clip).add(shape.clone());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::figure::{Drawing, Figure};
    use crate::preview::Preview;
    use crate::preview_copy::GutterNumber;
    use crate::styled_document::Foot;
    use egui::{Context, Shape, pos2};
    use std::borrow::Cow;
    use std::cell::RefCell;

    const GRID: Color32 = Color32::from_rgb(1, 2, 3);
    const FILL: Color32 = Color32::from_rgb(4, 5, 6);
    const LINE: Color32 = Color32::from_rgb(7, 8, 9);
    const TINT: Color32 = Color32::from_rgb(200, 0, 0);
    /// As wide and as tall as a cell is in these tests.
    const CELL: Vec2 = vec2(10.0, 20.0);

    /// Fills the page with `GRID`, and keeps what it was asked for. It has
    /// drawn `ready` if that is a page, and leaves the page if `leaves`.
    #[derive(Default)]
    struct Fake {
        asked: RefCell<Vec<(Rect, Arc<GridPage>)>>,
        ready: Option<Arc<GridPage>>,
        leaves: bool,
    }
    impl PagePainter for Fake {
        fn paint(&self, _: &Context, rect: Rect, page: Arc<GridPage>) -> Option<PaintedPage> {
            self.asked.borrow_mut().push((rect, page.clone()));
            (!self.leaves).then(|| PaintedPage {
                shape: Shape::rect_filled(rect, 0.0, GRID),
                page: self.ready.clone().unwrap_or(page),
            })
        }
    }

    struct Blank;
    impl Drawing for Blank {
        fn draw(&self, size: [usize; 2]) -> Result<egui::ColorImage, String> {
            Ok(egui::ColorImage::filled(size, TINT))
        }
    }
    /// Eight cells by three rows: a heading, and a figure from the third
    /// column of the second row to the end, over which is `label`.
    fn page(label: &str) -> Preview {
        let mut cells = vec![
            PreviewCell {
                text: " ".into(),
                ..Default::default()
            };
            24
        ];
        cells[0].text = "H".into();
        for cell in &mut cells[..8] {
            cell.foot = Foot {
                line: Some(LINE),
                space: 0.0,
            };
        }
        for (cell, text) in cells[8 + 3..].iter_mut().zip(label.split('|')) {
            cell.text = text.into();
        }
        let figure = GridFigure {
            figure: Figure::new(vec2(60.0, 40.0), "", "", Blank),
            row: 1,
            rows: 2,
            column: 2,
            columns: 6,
            tint: Some(TINT),
            outline: None,
        };
        let figures = vec![figure];
        Preview::Grid {
            columns: 8,
            cells,
            figures,
            total_rows: 3,
            lines: None,
        }
    }
    fn appearance() -> Appearance {
        let mut appearance = Appearance::default();
        appearance.typography.cell_width = CELL.x;
        appearance.typography.page_row_height = Some(CELL.y);
        appearance
    }
    /// What is drawn, with its clip, and where the next thing would go. The
    /// figure's picture, which is there once a thread has drawn it, is left
    /// out: its tint is where it is.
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
                let fills = vec![(
                    Rect::from_min_size(pos2(0.0, 20.0), vec2(100.0, 20.0)),
                    FILL,
                )];
                let painter = painter.map(|painter| painter as &dyn PagePainter);
                let (page, gutter) = (Cow::Borrowed(page), gutter.clone());
                preview::paint_page(ui, page, fills, &appearance(), 3, gutter, painter);
                next = ui.cursor().min;
            });
        });
        frame.textures_delta.clear();
        let shapes = frame
            .shapes
            .into_iter()
            .map(|shape| (shape.clip_rect, shape.shape));
        let picture = |shape: &Shape| match shape {
            Shape::Rect(rect) => rect.brush.is_some(),
            other => matches!(other, Shape::Mesh(_) | Shape::Noop),
        };
        (shapes.filter(|(_, shape)| !picture(shape)).collect(), next)
    }
    /// What each shape is, and how much of it there is to see.
    fn seen(shapes: &[(Rect, Shape)]) -> Vec<(&'static str, Rect)> {
        let tint = TINT.gamma_multiply(0.4);
        shapes
            .iter()
            .map(|(clip, shape)| match shape {
                Shape::Rect(rect) if rect.fill == GRID => ("grid", rect.rect.intersect(*clip)),
                Shape::Rect(rect) if rect.fill == FILL => ("fill", rect.rect.intersect(*clip)),
                Shape::Rect(rect) if rect.fill == tint => ("figure", rect.rect.intersect(*clip)),
                Shape::LineSegment { points, stroke } if stroke.color == LINE => {
                    ("line", Rect::from_two_pos(points[0], points[1]))
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }
    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    }

    #[test]
    fn a_hosts_cells_go_over_the_fills_and_under_what_is_not_cells() {
        let painter = Fake::default();
        let (shapes, _) = draw(&page("a|b"), pos2(0.0, 0.0), 1.0, Some(&painter));
        assert_eq!(
            seen(&shapes),
            [
                ("fill", rect(0.0, 20.0, 100.0, 20.0)),
                ("grid", rect(0.0, 0.0, 80.0, 60.0)),
                ("line", rect(0.0, 19.0, 80.0, 0.0)),
                ("figure", rect(20.0, 20.0, 60.0, 20.0)),
                ("figure", rect(20.0, 40.0, 60.0, 20.0)),
                // The label, which is read on the figure.
                ("grid", rect(30.0, 20.0, 20.0, 20.0)),
            ]
        );
        let asked = painter.asked.borrow();
        let (_, page) = asked.last().unwrap();
        assert_eq!((page.columns, page.rows, page.cells.len()), (8, 3, 24));
        assert_eq!(page.cell, CELL);
        let palette = Appearance::default().palette;
        assert_eq!(
            (page.background, page.foreground),
            (palette.background, palette.text)
        );
    }

    #[test]
    fn only_cells_that_show_are_drawn_again_on_a_figure() {
        let again = |label: &str| {
            let (shapes, _) = draw(&page(label), pos2(0.0, 0.0), 1.0, Some(&Fake::default()));
            let grids = seen(&shapes)
                .into_iter()
                .filter(|(what, _)| *what == "grid");
            let cells = grids
                .skip(1)
                .map(|(_, at)| ((at.left() / 10.0) as usize, (at.width() / 10.0) as usize));
            cells.collect::<Vec<_>>()
        };
        assert_eq!(again(" "), []);
        assert_eq!(again("a| |b"), [(3, 1), (5, 1)]);
        // A wide character is all of its cells, and the page's edge ends it.
        assert_eq!(again("猫||b"), [(3, 3)]);
        assert_eq!(again(" | | | |z"), [(7, 1)]);
        // Half of one, with its start outside the page, has nothing to show.
        assert_eq!(again("|b"), [(4, 1)]);
        // A figure's own text is under it, to be searched, and is not seen.
        let mut hidden = page("a|b");
        let Preview::Grid { cells, .. } = &mut hidden else {
            unreachable!()
        };
        cells[11].invisible = true;
        let (shapes, _) = draw(&hidden, pos2(0.0, 0.0), 1.0, Some(&Fake::default()));
        assert_eq!(
            seen(&shapes).last().unwrap(),
            &("grid", rect(40.0, 20.0, 10.0, 20.0))
        );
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
            }
        }
    }

    #[test]
    fn a_page_the_host_leaves_is_drawn_as_it_is_without_one() {
        let painter = Fake {
            leaves: true,
            ..Default::default()
        };
        let left = draw(&page("a|b"), pos2(3.0, 4.0), 1.0, Some(&painter));
        assert!(!painter.asked.borrow().is_empty());
        assert_eq!(left, draw(&page("a|b"), pos2(3.0, 4.0), 1.0, None));
        assert!(
            left.0
                .iter()
                .any(|(_, shape)| matches!(shape, Shape::Text(_)))
        );
    }

    #[test]
    fn what_is_around_the_cells_is_of_the_page_they_are_of() {
        // The page before: its figure is a row higher, and it has no line.
        let earlier = Fake::default();
        draw(&page("a"), pos2(0.0, 0.0), 1.0, Some(&earlier));
        let mut before = GridPage::clone(&earlier.asked.borrow()[0].1);
        before.figures[0].row = 0;
        before.fills.clear();
        before
            .cells
            .iter_mut()
            .for_each(|cell| cell.foot.line = None);
        let painter = Fake {
            ready: Some(Arc::new(before)),
            ..Default::default()
        };
        let (shapes, next) = draw(&page(" "), pos2(0.0, 0.0), 1.0, Some(&painter));
        assert_eq!(
            seen(&shapes),
            [
                ("grid", rect(0.0, 0.0, 80.0, 60.0)),
                ("figure", rect(20.0, 0.0, 60.0, 20.0)),
                ("figure", rect(20.0, 20.0, 60.0, 20.0)),
                ("grid", rect(30.0, 20.0, 10.0, 20.0)),
            ]
        );
        assert_eq!(next.y, 60.0);
        // None was ready yet: its room is taken, and nothing is drawn in it
        // but what the host has for that.
        let painter = Fake {
            ready: Some(Default::default()),
            ..Default::default()
        };
        let (shapes, next) = draw(&page("a"), pos2(0.0, 0.0), 1.0, Some(&painter));
        assert_eq!(seen(&shapes), [("grid", rect(0.0, 0.0, 80.0, 60.0))]);
        assert_eq!(next.y, 60.0);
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
        let page = page("a|b");
        let (shapes, next) = draw_beside(Some(gutter(4)), &page, at, 1.0, Some(&painter));
        // All but the cells is where it is without numbers.
        assert_eq!(
            seen(&shapes),
            [
                ("fill", rect(50.0, 20.0, 100.0, 20.0)),
                ("grid", rect(10.0, 0.0, 120.0, 60.0)),
                ("line", rect(50.0, 19.0, 80.0, 0.0)),
                ("figure", rect(70.0, 20.0, 60.0, 20.0)),
                ("figure", rect(70.0, 40.0, 60.0, 20.0)),
                ("grid", rect(80.0, 20.0, 20.0, 20.0)),
            ]
        );
        assert_eq!(next, draw(&page, at, 1.0, None).1);
        let asked = painter.asked.borrow().last().unwrap().1.clone();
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
    fn a_page_with_fewer_columns_of_numbers_keeps_its_own() {
        let earlier = Fake::default();
        draw_beside(Some(gutter(3)), &page("a"), pos2(50.0, 0.0), 1.0, Some(&earlier));
        let ready = Some(earlier.asked.borrow()[0].1.clone());
        let painter = Fake { ready, ..Default::default() };
        let (shapes, _) = draw_beside(Some(gutter(4)), &page(" "), pos2(60.0, 0.0), 1.0, Some(&painter));
        // Both start at the left edge, at 20.
        assert_eq!(
            seen(&shapes)[1..3],
            [("grid", rect(20.0, 0.0, 120.0, 60.0)), ("line", rect(50.0, 19.0, 80.0, 0.0))]
        );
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

    #[test]
    fn a_page_made_for_a_taller_pane_ends_where_the_pane_does() {
        let taller = GridPage {
            columns: 1,
            rows: 6,
            cell: CELL,
            cells: vec![
                PreviewCell {
                    foot: Foot {
                        line: Some(LINE),
                        space: 0.0
                    },
                    ..Default::default()
                };
                6
            ],
            ..Default::default()
        };
        let painter = Fake {
            ready: Some(Arc::new(taller)),
            ..Default::default()
        };
        let (shapes, _) = draw(&page("a"), pos2(0.0, 0.0), 1.0, Some(&painter));
        let lines = seen(&shapes)
            .into_iter()
            .filter(|(what, _)| *what == "line");
        assert_eq!(
            lines.map(|(_, at)| at.top()).collect::<Vec<_>>(),
            [19.0, 39.0, 59.0]
        );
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
                    let text = "x".repeat(1000) + &"\ny".repeat(100);
                    writer.publish(crate::styled_document::StyledDocument::from_text(&text));
                    let config = OutputConfig {
                        from_start: true,
                        ..Default::default()
                    };
                    let mut output = Output::new("scaled", config, writer);
                    let painter = Rc::new(Fake::default());
                    output.set_page_painter(Some(painter.clone()));
                    let at = pos2(317.0 / scale, 203.0 / scale);
                    let size = vec2(columns as f32 * width, 17.0 * height) / scale;
                    let mut frame = ctx.run_ui(Default::default(), |ui| {
                        let at = Rect::from_min_size(at, size);
                        output.paint_in(ui, at, &appearance, true, true);
                    });
                    frame.textures_delta.clear();
                    let asked = painter.asked.borrow();
                    let (rect, page) = asked.last().unwrap();
                    let what = format!("{columns} cells of {width} at {scale}");
                    assert_eq!((page.columns, page.rows), (columns, 17), "{what}");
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
        let config = OutputConfig {
            from_start: true,
            ..Default::default()
        };
        let mut output = Output::new("host", config, writer);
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
            let at = rect(10.0, 10.0, 400.0, 200.0);
            let mut frame = ctx.run_ui(input, |ui| {
                output.keys_in(&ctx, at, &appearance());
                output.paint_in(ui, at, &appearance(), true, true);
            });
            frame.textures_delta.clear();
            frame
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, Shape::Text(_)))
        };
        // No text of egui's is drawn, nor when lines are selected.
        assert!(!draw(&[], &mut output));
        assert!(painter.asked.borrow().last().unwrap().1.fills.is_empty());
        assert!(!draw(&[(Key::V, true), (Key::J, false)], &mut output));
        let (at, page) = painter.asked.borrow().last().unwrap().clone();
        assert_eq!(page.fills.len(), 2);
        assert_eq!(page.fills[0].0.min, pos2(0.0, 0.0));
        assert_eq!(page.fills[1].0.min, pos2(0.0, CELL.y));
        assert!(page.fills[0].0.width() >= at.width());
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
