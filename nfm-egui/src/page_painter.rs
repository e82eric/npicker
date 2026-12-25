//! Pages drawn by the host: a terminal draws a page with what it draws its own
//! text and images with, in place of what egui draws here.
//!
//! The page is a preview's or an output page's. Everything marked in its text,
//! the cursor, a selection, matches and labels, is in its cells when the host
//! is given it, and all else that shows is in its [`Mark`]s: nothing is drawn
//! here beside it or over it.
use crate::preview::{Gutter, PreviewCell, PreviewImage};
use egui::{Color32, Rect, Vec2, vec2};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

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
/// Its first columns can have the numbers of its lines. The rest is the text. A
/// picture's preview has no cells, and the picture for a mark.
///
/// From the bottom up: what is behind the cells, the marks, and what is in the
/// cells.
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
    /// What is drawn between the backgrounds of the cells and their text, in
    /// this order.
    pub marks: Vec<Mark>,
}

/// A rectangle of a page that is not of its cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// Its left and top, in pixels from the page's. It can reach past any side
    /// of the page.
    pub at: [i32; 2],
    /// Its width and height in pixels.
    pub size: [u32; 2],
    pub paint: Paint,
}

/// What a [`Mark`] is filled with.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(Color32),
    /// All of a picture, stretched where it is of another size.
    Picture(Arc<Picture>),
}

/// The pixels of a picture. They never change.
pub struct Picture {
    id: u64,
    size: [usize; 2],
    rgba: Vec<u8>,
    refused: OnceLock<String>,
}
impl Picture {
    /// `rgba` is red, green, blue and alpha of each of the pixels, `size` across
    /// and down, the colors not multiplied by the alpha.
    pub fn new(size: [usize; 2], rgba: Vec<u8>) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        assert_eq!(rgba.len(), size[0] * size[1] * 4, "four bytes a pixel");
        Arc::new(Self { id, size, rgba, refused: OnceLock::new() })
    }
    /// A number that no other picture of this process has, from 1 up.
    pub fn id(&self) -> u64 {
        self.id
    }
    /// Its pixels across and down.
    pub fn size(&self) -> [usize; 2] {
        self.size
    }
    /// Its pixels, as [`Self::new`] is given them.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    /// Say that a host that draws pages cannot show it, and why. Pages from
    /// then on have that in its place, and not the picture.
    pub fn refuse(&self, why: impl Into<String>) {
        let _ = self.refused.set(why.into());
    }
    /// What [`Self::refuse`] was first told.
    pub fn refused(&self) -> Option<&str> {
        self.refused.get().map(String::as_str)
    }
}
impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}, {:?})", self.id, self.size)
    }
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
            marks: Vec::new(),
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
    /// Say `text` in its cells, in place of what they have.
    fn say(&mut self, text: &str, color: Color32) {
        let cell = PreviewCell {
            text: " ".into(),
            foreground: color,
            background: self.background,
            ..Default::default()
        };
        self.cells = vec![cell; self.columns * self.rows];
        let (mut x, mut y) = (0, 0);
        for word in text.split_inclusive(char::is_whitespace) {
            if x > 0 && x + word.trim_end().width() > self.columns {
                (x, y) = (0, y + 1);
            }
            for grapheme in word.trim_end().graphemes(true) {
                let width = grapheme.width().max(1);
                if x > 0 && x + width > self.columns {
                    (x, y) = (0, y + 1);
                }
                if y >= self.rows {
                    return;
                }
                for (i, cell) in self.cells[y * self.columns + x..].iter_mut().take(width).enumerate() {
                    cell.text = if i == 0 { grapheme.into() } else { String::new() };
                }
                x += width;
            }
            x += 1;
        }
    }
    /// Work out the marks. `fills` are placed from the top left of the text.
    fn mark(&mut self, scale: f32, fills: &[(Rect, Color32)]) {
        let pixel = |points: f32| (points * scale).round() as i32;
        let left = self.leading as i32 * pixel(self.cell.x);
        // The cells have it behind them as far as there are any.
        let right = self.columns as i32 * pixel(self.cell.x);
        let marks = fills.iter().filter_map(|(rect, color)| {
            let at = [(left + pixel(rect.left())).max(right), pixel(rect.top())];
            let size = [left + pixel(rect.right()) - at[0], pixel(rect.bottom()) - at[1]];
            let paint = Paint::Color(self.background.blend(*color));
            let shown = size[0] > 0 && size[1] > 0;
            shown.then(|| Mark { at, size: size.map(|side| side as u32), paint })
        });
        self.marks = marks.collect();
    }
}

/// Have `painter` draw `page` where `ui` is, with `fills` behind its cells,
/// placed from the top left of its text. It takes the room it takes when it is
/// drawn without a host. The cells of the text are given back, with nothing
/// drawn and no room taken, if the host leaves it.
pub(crate) fn paint(
    ui: &mut egui::Ui,
    painter: &dyn PagePainter,
    mut page: GridPage,
    fills: &[(Rect, Color32)],
) -> Result<(), Vec<PreviewCell>> {
    let place = Place::of(ui, &mut page);
    page.mark(ui.ctx().pixels_per_point(), fills);
    let page = Arc::new(page);
    if place.paint(ui, painter, &page) {
        return Ok(());
    }
    Err(page.text())
}

/// Have `painter` draw `image` where `ui` is, in the middle of `page`, which has
/// nothing else, and as large as it is without a host. False if the host leaves
/// it: nothing is drawn, and no room taken.
pub(crate) fn paint_picture(
    ui: &mut egui::Ui,
    painter: &dyn PagePainter,
    mut page: GridPage,
    image: &PreviewImage,
    muted: Color32,
) -> bool {
    let scale = ui.ctx().pixels_per_point();
    // As many columns as a text has there, for the host to keep what it has.
    let [across, cell] = [ui.available_width(), page.cell.x].map(|side| (side * scale).round());
    page.columns = ((across / cell) as usize).max(1);
    let place = Place::of(ui, &mut page);
    if let Some(why) = image.picture().refused() {
        page.say(why, muted);
    } else {
        let room = page.size.map(|side| side as f32);
        let size = image.size_within(Vec2::from(room) / scale) * scale;
        let [from, to] = [-0.5, 0.5].map(|side| {
            [room[0] / 2.0 + size.x * side, room[1] / 2.0 + size.y * side].map(|at| at.round() as i32)
        });
        let size = [0, 1].map(|i| (to[i] - from[i]).max(1) as u32);
        page.marks = vec![Mark { at: from, size, paint: Paint::Picture(image.picture().clone()) }];
    }
    place.paint(ui, painter, &Arc::new(page))
}

/// Where a page is drawn.
struct Place {
    left_top: egui::Pos2,
    /// The room there is for the text, which is right of the line numbers.
    text: f32,
    right: f32,
}
impl Place {
    /// Where `ui` is, on whole pixels. Says how large that is in `page`.
    fn of(ui: &egui::Ui, page: &mut GridPage) -> Self {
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
        Self { left_top: left.to_pos2(), text, right: origin.x + text }
    }
    /// Have `painter` draw `page` there, and take the room it takes without a
    /// host. False if the host leaves it.
    fn paint(&self, ui: &mut egui::Ui, painter: &dyn PagePainter, page: &Arc<GridPage>) -> bool {
        let scale = ui.ctx().pixels_per_point();
        let rect = Rect::from_min_size(self.left_top, vec2(page.size[0] as f32, page.size[1] as f32) / scale);
        let Some(shape) = painter.paint(ui.ctx(), rect, page.clone()) else {
            return false;
        };
        let rows = match page.cells.is_empty() {
            true => page.rows,
            false => page.cells.chunks(page.columns.max(1)).take(page.rows).count(),
        };
        for _ in 0..rows {
            ui.allocate_exact_size(vec2(self.text, page.cell.y), egui::Sense::hover());
        }
        let pane = Rect::from_min_max(self.left_top, egui::pos2(self.right, rect.bottom()));
        ui.painter().with_clip_rect(pane.intersect(ui.clip_rect())).add(shape);
        true
    }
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
    const FILL: Color32 = Color32::from_rgb(4, 5, 6);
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
    /// What each mark is, and its left, top, width and height.
    fn marks(page: &GridPage) -> Vec<(&'static str, [i32; 4])> {
        let mark = |mark: &Mark| {
            let what = match &mark.paint {
                Paint::Picture(_) => "picture",
                Paint::Color(FILL) => "fill",
                Paint::Color(_) => "other",
            };
            let [width, height] = mark.size.map(|side| side as i32);
            (what, [mark.at[0], mark.at[1], width, height])
        };
        page.marks.iter().map(mark).collect()
    }
    /// The rows of the text, without the blanks after them.
    fn rows(page: &GridPage) -> Vec<String> {
        let text = |row: &[PreviewCell]| -> String {
            row[page.leading..].iter().map(|cell| cell.text.as_str()).collect()
        };
        page.cells.chunks(page.columns).map(|row| text(row).trim_end().to_owned()).collect()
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
        // The rest of it is behind the cells.
        assert_eq!(marks(&page), [("fill", [80, 20, 20, 20])]);
    }

    #[test]
    fn marks_are_on_the_pixels_of_the_cells_at_any_scale() {
        // The cells are 10 by 20 pixels at each of them.
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let page = page("a");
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
                        let row = pos2(0.0, 20.0 / scale);
                        let fills = vec![(Rect::from_min_size(row, vec2(107.0, 20.0) / scale), FILL)];
                        preview::paint_page(ui, Cow::Borrowed(&page), fills, &appearance, 3, None, Some(&painter));
                    });
                });
                frame.textures_delta.clear();
            }
            let (_, page) = painter.asked.borrow().last().unwrap().clone();
            assert_eq!(page.size, [107, 60], "{scale}");
            assert_eq!(marks(&page), [("fill", [80, 20, 27, 20])], "{scale}");
        }
    }

    /// A picture's preview is a page that has only that, as large and in the
    /// place that it has without a host.
    #[test]
    fn a_picture_preview_is_a_page_with_one_mark() {
        let image = |size: [usize; 2]| Arc::new(PreviewImage::new(size, vec![200; size[0] * size[1] * 4]));
        for scale in [1.0, 1.25, 1.5, 2.0] {
            // Smaller than the 100 by 60 points there are, wider, and taller.
            for (size, points) in [([30, 20], [30.0, 20.0]), ([400, 40], [100.0, 10.0]), ([90, 240], [22.5, 60.0])] {
                let image = image(size);
                let page = Preview::Image(image.clone());
                let host = Fake::default();
                let (_, next) = draw(&page, pos2(50.0, 0.0), scale, Some(&host));
                assert_eq!(draw(&page, pos2(50.0, 0.0), scale, None).1, next, "it takes the same room");
                let (rect, page) = host.asked.borrow().last().unwrap().clone();
                assert_eq!((page.cells.len(), page.leading, page.rows), (0, 0, 3));
                let cell = (10.0 * scale).round() as u32;
                assert_eq!(page.columns as u32, page.size[0] / cell);
                assert_eq!(page.size, [100.0, 60.0].map(|side: f32| (side * scale).round() as u32));
                assert!((rect.size() - vec2(100.0, 60.0)).length() < 0.01);
                let [Mark { at, size, paint: Paint::Picture(picture) }] = &page.marks[..] else {
                    panic!("{:?}", page.marks)
                };
                assert_eq!(picture, image.picture());
                for i in 0..2 {
                    assert!((size[i] as f32 - points[i] * scale).abs() <= 1.0, "{size:?} {points:?} at {scale}");
                    let beside = [at[i], page.size[i] as i32 - at[i] - size[i] as i32];
                    assert!((beside[0] - beside[1]).abs() <= 1, "in the middle: {beside:?}");
                    assert!(beside[0] >= 0 && beside[1] >= 0, "{beside:?}");
                }
            }
        }
        // One the host cannot show says why, and one it leaves is egui's.
        let image = image([30, 20]);
        let page = Preview::Image(image.clone());
        let count = |painter: Option<&Fake>| {
            let ctx = Context::default();
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                let painter = painter.map(|painter| painter as &dyn PagePainter);
                preview::paint_page(ui, Cow::Borrowed(&page), Vec::new(), &appearance(), 3, None, painter);
            });
            let textures = frame.textures_delta.set.len();
            frame.textures_delta.clear();
            (frame.shapes.len(), textures)
        };
        assert_eq!(count(Some(&Fake::default())), count(Some(&Fake::default())));
        let host = count(Some(&Fake::default()));
        let leaves = Fake { leaves: true, ..Default::default() };
        assert_eq!(count(Some(&leaves)).1, host.1 + 1, "egui is given it only then");
        image.picture().refuse("too much");
        let host = Fake::default();
        draw(&page, pos2(50.0, 0.0), 1.0, Some(&host));
        let (_, asked) = host.asked.borrow().last().unwrap().clone();
        assert_eq!((rows(&asked)[0].as_str(), asked.marks.len()), ("too much", 0));
        assert_eq!(asked.cells[0].foreground, Appearance::default().palette.muted);
    }

    #[test]
    fn what_is_said_is_in_as_many_rows_as_there_are() {
        let said = |text: &str| {
            let mut page = GridPage { columns: 6, rows: 2, ..Default::default() };
            page.say(text, FILL);
            assert_eq!(page.cells.len(), 12);
            rows(&page)
        };
        assert_eq!(said("no such thing"), ["no", "such"]);
        assert_eq!(said("no\nway"), ["no way", ""]);
        // A word that is longer than a row is cut, and so is what has no row.
        assert_eq!(said("abcdefgh 猫"), ["abcdef", "gh 猫"]);
        assert_eq!(said("a 猫猫猫"), ["a", "猫猫猫"]);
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
        // All but the cells is where it is without numbers.
        let without = marks(&asked(None, &page, 1.0));
        let asked = self::asked(Some(gutter(4)), &page, 1.0);
        let moved = marks(&asked).into_iter().map(|(what, [x, y, w, h])| (what, [x - 40, y, w, h]));
        assert_eq!(moved.collect::<Vec<_>>(), without);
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
        assert!(painter.asked.borrow().last().unwrap().1.marks.is_empty());
        assert!(!draw(&[(Key::V, true), (Key::K, false)], &mut output));
        let (at, page) = painter.asked.borrow().last().unwrap().clone();
        // Its rows are marked to the pane's edge, past the last column.
        assert_eq!((page.columns, page.size[0], at.width()), (40, 407, 407.0));
        let selected = Paint::Color(appearance().palette.preview_selection_background);
        let past = |y| Mark { at: [400, y], size: [7, 20], paint: selected.clone() };
        assert_eq!(page.marks, [past(20), past(40)]);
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
