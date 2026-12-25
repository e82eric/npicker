//! Pages drawn by the host: a terminal draws a page with what it draws its own
//! text and images with, in place of what egui draws here.
//!
//! The page is a preview's or an output page's. Everything marked in its text,
//! the cursor, a selection, matches and labels, is in its cells when the host
//! is given it, and all else that shows is in its [`Mark`]s: nothing is drawn
//! here beside it or over it.
use crate::figure::{GridFigure, Look, Picture};
use crate::preview::{Gutter, PreviewCell, PreviewImage};
use egui::{Color32, Rect, Vec2, vec2};
use std::sync::Arc;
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
/// cells. Rows are all of one height: a host does not draw larger ones larger,
/// nor what a [`Foot`](crate::styled_document::Foot) has room for.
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
    fn text(&self) -> Vec<PreviewCell> {
        let text = self.cells.chunks(self.columns.max(1));
        text.flat_map(|row| row.iter().skip(self.leading).cloned()).collect()
    }
    /// Runs of cells that have text on `figure`, such as labels: their row,
    /// first and last column but one, and what is behind them. Columns are
    /// those of the text.
    fn text_on(&self, figure: &GridFigure) -> Vec<(usize, [usize; 2], Color32)> {
        let mut found: Vec<(usize, [usize; 2], Color32)> = Vec::new();
        for (y, row) in self.lines().filter(|(y, _)| figure.has_row(*y)) {
            let row = row.get(self.leading..).unwrap_or_default();
            let first = figure.column.max(0) as usize;
            let end = (figure.column + figure.columns as isize).clamp(0, row.len() as isize);
            for (x, cell) in row.iter().enumerate().take(end as usize).skip(first) {
                let beside = found.last_mut().filter(|(of, [_, end], _)| (*of, *end) == (y, x));
                let behind = if cell.inverse { cell.foreground } else { cell.background };
                let behind = self.background.blend(behind);
                match (cell.text.as_str(), beside) {
                    // The rest of a wide character goes with it.
                    ("", Some((_, [_, end], _))) => *end += 1,
                    ("", None) => {}
                    (text, _) if cell.invisible || text.trim().is_empty() => {}
                    (_, Some((_, [_, end], color))) if *color == behind => *end += 1,
                    _ => found.push((y, [x, x + 1], behind)),
                }
            }
        }
        found
    }
    /// Say `text` in `rows` rows and `columns` columns from the place `from` of
    /// the text, for a figure that has no picture, in cells that show nothing:
    /// what is marked in the others, such as a label, stays. Gives the cells it
    /// took the place of, and where they are.
    fn say(
        &mut self,
        from: [isize; 2],
        [columns, rows]: [usize; 2],
        text: &str,
        color: Color32,
    ) -> Vec<(usize, PreviewCell)> {
        let mut replaced = Vec::new();
        let (mut x, mut y) = (0, 0);
        for (i, line) in text.lines().enumerate() {
            if i > 0 {
                (x, y) = (0, y + 1);
            }
            for word in line.split_inclusive(' ') {
                if x > 0 && x + word.trim_end().width() > columns {
                    (x, y) = (0, y + 1);
                }
                for grapheme in word.graphemes(true) {
                    let width = grapheme.width().max(1);
                    if x > 0 && x + width > columns {
                        (x, y) = (0, y + 1);
                    }
                    if y >= rows {
                        return replaced;
                    }
                    let place = |x: usize| {
                        let column = usize::try_from(from[0] + x as isize).ok()? + self.leading;
                        let row = usize::try_from(from[1] + y as isize).ok()?;
                        let at = row * self.columns + column;
                        let free = |cell: &PreviewCell| cell.invisible || cell.text.trim().is_empty();
                        let within = column < self.columns && self.cells.get(at).is_some_and(free);
                        within.then_some(at)
                    };
                    let places: Option<Vec<usize>> = (x..x + width).map(place).collect();
                    for (i, at) in places.into_iter().flatten().enumerate() {
                        let cell = PreviewCell {
                            text: if i == 0 { grapheme.into() } else { String::new() },
                            foreground: color,
                            background: self.cells[at].background,
                            scale: self.cells[at].scale,
                            foot: self.cells[at].foot,
                            ..Default::default()
                        };
                        replaced.push((at, std::mem::replace(&mut self.cells[at], cell)));
                    }
                    x += width;
                }
            }
        }
        replaced
    }
    /// Work out the marks. `fills` and `figures` are placed from the top left
    /// of the text. A figure with no picture says so in its cells, in `muted`:
    /// gives those as they were.
    fn mark(
        &mut self,
        ctx: &egui::Context,
        figures: &[GridFigure],
        fills: &[(Rect, Color32)],
        muted: Color32,
    ) -> Vec<(usize, PreviewCell)> {
        let mut replaced = Vec::new();
        let scale = ctx.pixels_per_point();
        let [width, height] = [self.cell.x, self.cell.y].map(|side| (side * scale).round() as i32);
        let left = self.leading as i32 * width;
        let right = self.columns as i32 * width;
        let pixel = |points: f32| (points * scale).round() as i32;
        let mut marks = Vec::new();
        // From one corner to the other.
        let mut add = |[left, top]: [i32; 2], [right, bottom]: [i32; 2], paint: Paint| {
            if right > left && bottom > top {
                let size = [(right - left) as u32, (bottom - top) as u32];
                marks.push(Mark { at: [left, top], size, paint });
            }
        };
        // The cells have it behind them as far as there are any.
        for (rect, color) in fills {
            let from = [(left + pixel(rect.left())).max(right), pixel(rect.top())];
            let to = [left + pixel(rect.right()), pixel(rect.bottom())];
            add(from, to, Paint::Color(self.background.blend(*color)));
        }
        let page = Rect::from_min_size(egui::Pos2::ZERO, self.cell);
        let places = figures.iter().map(|figure| {
            let target = figure.target(page, 0, self.cell, scale);
            let [x, y] = [left + pixel(target.left()), pixel(target.top())];
            (figure, target.size(), [x, y], [x + pixel(target.width()), y + pixel(target.height())])
        });
        let places: Vec<_> = places.collect();
        let mut drawn = Vec::new();
        for (figure, size, from, to) in &places {
            let why = match figure.figure.look(ctx, *size) {
                Look::Ready(picture) => match picture.refused() {
                    None => {
                        add(*from, *to, Paint::Picture(picture));
                        None
                    }
                    Some(why) => Some(why.to_owned()),
                },
                // It is there in a moment: say nothing for so short a time.
                Look::Waiting => None,
                Look::Failed(why) => Some(why),
            };
            let Some(why) = why else {
                drawn.push(*figure);
                continue;
            };
            let text = match figure.figure.description() {
                "" => why,
                description if figure.rows == 1 => format!("{description}: {why}"),
                description => format!("{description}\n{why}"),
            };
            let (from, room) = ([figure.column, figure.row], [figure.columns, figure.rows]);
            replaced.extend(self.say(from, room, &text, muted));
        }
        // The line under a heading is along the bottom of its text.
        let line = pixel(1.0).max(1);
        for (y, row) in self.lines() {
            if let Some(color) = row.get(self.leading).and_then(|cell| cell.foot.line) {
                let bottom = (y as i32 + 1) * height;
                add([left, bottom - line], [right, bottom], Paint::Color(color));
            }
        }
        for (figure, _, from, to) in &places {
            if let Some(tint) = figure.tint {
                add(*from, *to, Paint::Color(tint.gamma_multiply(0.4)));
            }
        }
        for (figure, _, [left, top], [right, bottom]) in &places {
            let (left, top, right, bottom) = (*left, *top, *right, *bottom);
            let Some(color) = figure.outline.map(Paint::Color) else { continue };
            let wide = pixel(1.5).max(1);
            let inner = [top + wide, bottom - wide];
            add([left, top], [right, inner[0]], color.clone());
            add([left, inner[1]], [right, bottom], color.clone());
            add([left, inner[0]], [left + wide, inner[1]], color.clone());
            add([right - wide, inner[0]], [right, inner[1]], color);
        }
        for (y, [first, end], color) in drawn.iter().flat_map(|figure| self.text_on(figure)) {
            let [top, first, end] = [y as i32 * height, left + first as i32 * width, left + end as i32 * width];
            add([first, top], [end, top + height], Paint::Color(color));
        }
        // A page that was moved sideways has figures that begin left of it.
        if left > 0 && places.iter().any(|(_, _, from, _)| from[0] < left) {
            add([0, 0], [left, self.rows as i32 * height], Paint::Color(self.background));
        }
        self.marks = marks;
        replaced
    }
}

/// Have `painter` draw `page` where `ui` is, with `figures` and with `fills`
/// behind its cells, both placed from the top left of its text. It takes the
/// room it takes when it is drawn without a host. The cells of the text are
/// given back, with nothing drawn and no room taken, if the host leaves it.
pub(crate) fn paint(
    ui: &mut egui::Ui,
    painter: &dyn PagePainter,
    mut page: GridPage,
    figures: &[GridFigure],
    fills: &[(Rect, Color32)],
    muted: Color32,
) -> Result<(), Vec<PreviewCell>> {
    let place = Place::of(ui, &mut page);
    let replaced = page.mark(ui.ctx(), figures, fills, muted);
    let page = Arc::new(page);
    if place.paint(ui, painter, &page) {
        return Ok(());
    }
    let mut page = GridPage::clone(&page);
    for (at, cell) in replaced {
        page.cells[at] = cell;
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
        page.cells = vec![PreviewCell { background: page.background, ..Default::default() }; page.columns * page.rows];
        let room = [page.columns, page.rows];
        page.say([0, 0], room, why, muted);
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
            false => page.lines().count(),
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
    use crate::figure::{Drawing, Figure};
    use crate::preview::Preview;
    use crate::preview_copy::GutterNumber;
    use crate::styled_document::Foot;
    use egui::{Context, Shape, pos2};
    use std::borrow::Cow;
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    const GRID: Color32 = Color32::from_rgb(1, 2, 3);
    const FILL: Color32 = Color32::from_rgb(4, 5, 6);
    const LINE: Color32 = Color32::from_rgb(7, 8, 9);
    const TINT: Color32 = Color32::from_rgb(200, 0, 0);
    const OUTLINE: Color32 = Color32::from_rgb(10, 11, 12);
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

    struct Blank;
    impl Drawing for Blank {
        fn draw(&self, size: [usize; 2]) -> Result<Vec<u8>, String> {
            Ok(vec![200; size[0] * size[1] * 4])
        }
    }
    struct Broken;
    impl Drawing for Broken {
        fn draw(&self, _: [usize; 2]) -> Result<Vec<u8>, String> {
            Err("no such thing".into())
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
    /// The figure of `page`.
    fn figure(page: &mut Preview) -> &mut GridFigure {
        let Preview::Grid { figures, .. } = page else {
            unreachable!()
        };
        &mut figures[0]
    }
    /// What a host is asked for `page` once its figure is drawn, or is known
    /// not to be.
    fn asked(gutter: Option<Gutter>, page: &Preview, scale: f32) -> Arc<GridPage> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let painter = Fake::default();
            draw_beside(gutter.clone(), page, pos2(50.0, 0.0), scale, Some(&painter));
            let (_, asked) = painter.asked.borrow().last().unwrap().clone();
            let Preview::Grid { figures, .. } = page else {
                unreachable!()
            };
            if figures.iter().all(|figure| figure.figure.is_settled()) {
                return asked;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    /// What each mark is, and its left, top, width and height.
    fn marks(page: &GridPage) -> Vec<(&'static str, [i32; 4])> {
        let mark = |mark: &Mark| {
            let what = match &mark.paint {
                Paint::Picture(_) => "picture",
                Paint::Color(FILL) => "fill",
                Paint::Color(LINE) => "line",
                Paint::Color(OUTLINE) => "outline",
                Paint::Color(color) if *color == TINT.gamma_multiply(0.4) => "tint",
                Paint::Color(color) if *color == page.background => "blank",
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
            let seen = |cell: &PreviewCell| if cell.invisible { " ".into() } else { cell.text.clone() };
            row[page.leading..].iter().map(seen).collect()
        };
        page.cells.chunks(page.columns).map(|row| text(row).trim_end().to_owned()).collect()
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
    fn a_host_draws_all_of_a_page_in_its_order() {
        let painter = Fake::default();
        let mut page = page("a|b");
        figure(&mut page).outline = Some(OUTLINE);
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
        assert_eq!(
            marks(&page),
            [
                // The rest of it is behind the cells.
                ("fill", [80, 20, 20, 20]),
                ("picture", [20, 20, 60, 40]),
                ("line", [0, 19, 80, 1]),
                ("tint", [20, 20, 60, 40]),
                ("outline", [20, 20, 60, 2]),
                ("outline", [20, 58, 60, 2]),
                ("outline", [20, 22, 2, 36]),
                ("outline", [78, 22, 2, 36]),
                // The label, which is read on the figure.
                ("blank", [30, 20, 20, 20]),
            ]
        );
    }

    #[test]
    fn marks_are_on_the_pixels_of_the_cells_at_any_scale() {
        // The cells are 10 by 20 pixels at each of them.
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut page = page("a");
            // As wide in pixels as six cells, and as tall as two rows.
            figure(&mut page).figure = Figure::new(vec2(60.0, 40.0) / scale, "", "", Blank);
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
                        preview::paint_page(ui, Cow::Borrowed(&page), Vec::new(), &appearance, 3, None, Some(&painter));
                    });
                });
                frame.textures_delta.clear();
            }
            let (_, page) = painter.asked.borrow().last().unwrap().clone();
            assert_eq!(page.size, [107, 60], "{scale}");
            let line = scale.round() as i32;
            let mut marks = marks(&page);
            marks.retain(|(what, _)| *what != "picture");
            assert_eq!(
                marks,
                [
                    ("line", [0, 20 - line, 80, line]),
                    ("tint", [20, 20, 60, 40]),
                    ("blank", [30, 20, 10, 20]),
                ],
                "{scale}"
            );
        }
    }

    #[test]
    fn only_cells_that_show_have_a_background_on_a_figure() {
        let labels = |page: &Preview| {
            let labels = marks(&asked(None, page, 1.0));
            let cells = labels.into_iter().filter(|(what, _)| matches!(*what, "blank" | "other"));
            cells.map(|(_, at)| (at[0] / 10, at[2] / 10)).collect::<Vec<_>>()
        };
        let again = |label: &str| labels(&page(label));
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
        assert_eq!(labels(&hidden), [(4, 1)]);
        // Each is of what is behind it.
        let mut marked = page("a|b|c");
        let Preview::Grid { cells, .. } = &mut marked else {
            unreachable!()
        };
        cells[12].background = Color32::GREEN;
        (cells[13].inverse, cells[13].foreground) = (true, Color32::BLUE);
        let page = asked(None, &marked, 1.0);
        let colors: Vec<_> = page.marks.iter().rev().take(3).rev().map(|mark| mark.paint.clone()).collect();
        assert_eq!(colors, [page.background, Color32::GREEN, Color32::BLUE].map(Paint::Color));
    }

    #[test]
    fn a_figure_with_no_picture_says_why_in_its_rows() {
        let muted = Appearance::default().palette.muted;
        let broken = |description: &str| Figure::new(vec2(60.0, 40.0), description, "", Broken);
        let mut page = page(" ");
        figure(&mut page).figure = broken("map");
        let said = asked(None, &page, 1.0);
        // As many cells as it has room in, and rows.
        assert_eq!(rows(&said), ["H", "  map", "  no"]);
        assert_eq!(said.cells[8 + 2].foreground, muted);
        // Its marks stay, and none is behind the text.
        let kinds: Vec<_> = marks(&said).into_iter().map(|(what, _)| what).collect();
        assert_eq!(kinds, ["fill", "line", "tint"]);

        figure(&mut page).figure = broken("");
        assert_eq!(rows(&asked(None, &page, 1.0)), ["H", "  no", "  such"]);
        // A word that is longer than a row is cut, and so is what has no row.
        figure(&mut page).figure = broken("abcdefgh 猫");
        assert_eq!(rows(&asked(None, &page, 1.0)), ["H", "  abcdef", "  gh 猫"]);
        // Partly above the page and left of it.
        figure(&mut page).figure = broken("one two");
        (figure(&mut page).row, figure(&mut page).column) = (0, -2);
        assert_eq!(rows(&asked(None, &page, 1.0)), ["H", "o", ""]);
        figure(&mut page).rows = 1;
        (figure(&mut page).row, figure(&mut page).columns) = (2, 30);
        assert_eq!(rows(&asked(Some(gutter(4)), &page, 1.0)), ["H", "", "e two: n"]);
        // What marks its cells is left.
        let mut labeled = self::page("X");
        figure(&mut labeled).figure = broken("abcd");
        assert_eq!(rows(&asked(None, &labeled, 1.0))[1], "  aXcd");
    }

    #[test]
    fn a_picture_the_host_refuses_is_said_and_not_shown() {
        let page = page(" ");
        let shown = asked(None, &page, 1.0);
        let picture = shown.marks.iter().find_map(|mark| match &mark.paint {
            Paint::Picture(picture) => Some(picture.clone()),
            Paint::Color(_) => None,
        });
        picture.unwrap().refuse("too much");
        let without = asked(None, &page, 1.0);
        assert!(!marks(&without).iter().any(|(what, _)| *what == "picture"));
        assert_eq!(rows(&without), ["H", "  too", "  much"]);
        // At another size it is another picture.
        assert!(marks(&asked(None, &page, 2.0)).iter().any(|(what, _)| *what == "picture"));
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
        let left = draw(&page("a|b"), pos2(3.0, 4.0), 1.0, Some(&painter));
        assert!(!painter.asked.borrow().is_empty());
        assert_eq!(left, draw(&page("a|b"), pos2(3.0, 4.0), 1.0, None));
        assert!(
            left.0
                .iter()
                .any(|(_, shape)| matches!(shape, Shape::Text(_)))
        );
        // Nor is what was said in cells for the host left in them.
        let mut broken = page(" ");
        figure(&mut broken).figure = Figure::new(vec2(60.0, 40.0), "map", "", Broken);
        assert_eq!(rows(&asked(None, &broken, 1.0))[1], "  map");
        let left = draw(&broken, pos2(3.0, 4.0), 1.0, Some(&painter));
        assert_eq!(left, draw(&broken, pos2(3.0, 4.0), 1.0, None));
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

    /// A page that is moved sideways has its figures begin before its text.
    #[test]
    fn a_figure_is_not_seen_behind_line_numbers() {
        let mut page = page("a");
        figure(&mut page).column = -1;
        let marks = marks(&asked(Some(gutter(4)), &page, 1.0));
        assert!(marks.contains(&("picture", [30, 20, 60, 40])));
        assert_eq!(marks.last(), Some(&("blank", [0, 0, 40, 60])));
        // Without numbers there is nothing to keep free.
        figure(&mut page).figure = Figure::new(vec2(60.0, 40.0), "", "", Blank);
        let marks = self::marks(&asked(None, &page, 1.0));
        assert_eq!(marks.last().unwrap().1, [30, 20, 10, 20]);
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
            let at = rect(10.0, 10.0, 407.0, 200.0);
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
        assert!(painter.asked.borrow().last().unwrap().1.marks.is_empty());
        assert!(!draw(&[(Key::V, true), (Key::J, false)], &mut output));
        let (at, page) = painter.asked.borrow().last().unwrap().clone();
        // Its rows are marked to the pane's edge, past the last column.
        assert_eq!((page.columns, page.size[0], at.width()), (40, 407, 407.0));
        let selected = Paint::Color(appearance().palette.preview_selection_background);
        let past = |y| Mark { at: [400, y], size: [7, 20], paint: selected.clone() };
        assert_eq!(page.marks, [past(0), past(20)]);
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
