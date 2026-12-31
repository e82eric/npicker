//! Draws rows of styled text with wgpu, and the pictures among them, in a font that its
//! host has. It knows no window and no terminal: a `Page` goes in, and a texture comes out.
//!
//! A host makes one `Context` of its device, a `Sheet` for each font it draws in, and a
//! `Drawer` for each thing that it draws again and again. That keeps the rows of a page as
//! what is drawn for them, and builds those again that changed: see `row`. `cursor` and
//! `pictures` are what is drawn with them. `cells` draws it all.
mod cells;
mod context;
mod cursor;
mod fonts;
mod pictures;
mod row;
mod sheet;
pub use cells::IMMEDIATE_SIZE;
pub use context::{Context, Frame, Report};
pub use fonts::{Char, Face, Fit, Fonts, Glyph, Mark, Placed, Shaped};
pub use pictures::{Album, Figures, Image, completes};
pub use sheet::Sheet;

use cells::{Band, Canvas, Fill, View};
use cursor::Composed;
use nfm_lines::pictures::Pictures;
use nfm_lines::{CELL, Colors, Line, Page};
use row::{Around, Builder, Row};
use std::sync::Arc;

/// The colors of a page that says none, and those that no page says.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub colors: Colors,
    /// The foreground if there is none.
    pub cursor: Option<[u8; 3]>,
    /// Of the text that a block cursor is on: the background if there is none.
    pub cursor_text: Option<[u8; 3]>,
    /// The colors of a page are swapped if there is none for what is selected.
    pub selection_foreground: Option<[u8; 3]>,
    pub selection_background: Option<[u8; 3]>,
}

/// What a picture is of.
pub struct Scene<'a> {
    pub page: &'a Page,
    /// The rows whose text or selection is not that of the page before.
    pub changed: &'a [u16],
    pub pictures: &'a Pictures,
    pub album: &'a Album,
    /// The pixels of the lines that are figures: see `Drawer::figures`.
    pub figures: &'a Figures,
    pub look: &'a Look<'a>,
    /// In pixels.
    pub size: [u32; 2],
}

/// Cells of a row that are underlined as a link is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkCells {
    pub y: u16,
    pub first: u16,
    pub last: u16,
}

/// How a page is drawn, other than what it shows.
pub struct Look<'a> {
    /// For the cursor: hollow without focus, and gone for half of a blink.
    pub focused: bool,
    pub blink_visible: bool,
    /// Text that an input method is composing, which is drawn at the cursor.
    pub composed: &'a str,
    /// What is underlined as a link under the mouse is.
    pub links: &'a [LinkCells],
}

impl Look<'_> {
    /// With nothing composed and nothing pointed at.
    pub fn plain(focused: bool, blink_visible: bool) -> Self {
        Self { focused, blink_visible, composed: "", links: &[] }
    }
}

/// Draws one picture after the other, on any thread.
///
/// It has the font and the colors that there were when it was made: make another
/// after they change.
pub struct Drawer {
    context: Context,
    sheet: Arc<Sheet>,
    theme: Arc<Theme>,
    /// What is left of and above the first cell, in pixels.
    edge: [u32; 2],
    /// The page that `show` had last, to tell which rows of the next differ. None
    /// if the rows may not all be of it.
    shown: Option<Page>,
    canvas: Canvas,
    builder: Builder,
    rows: Vec<Row>,
    /// What else they were built from. None before there are any.
    built: Option<Built>,
    /// What all of them have, one after the other.
    fills: Vec<Fill>,
    glyphs: Vec<cells::Glyph>,
    bands: Vec<Band>,
    /// Which of them has the row that the cursor is on.
    cursor_band: usize,
    /// How large text is that is of another size, by the place in `Canvas::bound` of its
    /// glyphs, less one.
    sizes: Vec<(u16, Arc<Sheet>)>,
}

/// What rows are built from other than their lines.
#[derive(PartialEq)]
struct Built {
    columns: u16,
    rows: u16,
    /// Each row is drawn in one that is its own.
    even: bool,
    colors: Colors,
    /// Text is taken apart where it is.
    cursor: Option<[u16; 2]>,
    composed: String,
    links: Vec<LinkCells>,
}

impl Built {
    /// Whether row `y` is another than it was with `before`, though its line is
    /// the same.
    fn changes(&self, before: &Self, y: u16) -> bool {
        let at = |built: &Self| built.cursor.filter(|at| at[1] == y);
        let links = |built: &Self| built.links.iter().filter(|link| link.y == y).copied().collect::<Vec<_>>();
        at(self) != at(before)
            || (self.composed != before.composed && at(self).is_some())
            || (self.links != before.links && links(self) != links(before))
    }
}

impl Drawer {
    /// One that draws with the font of `sheet`, whose cells are `edge` pixels from the left
    /// and the top. What a picture has past the last of them is the background.
    pub fn new(context: &Context, sheet: Arc<Sheet>, theme: Arc<Theme>, edge: [u32; 2]) -> Self {
        Self {
            context: context.clone(),
            sheet,
            theme,
            edge,
            shown: None,
            canvas: Canvas::new(context),
            builder: Default::default(),
            rows: Default::default(),
            built: None,
            fills: Default::default(),
            glyphs: Default::default(),
            bands: Default::default(),
            cursor_band: 0,
            sizes: Default::default(),
        }
    }

    /// How far the first cell is from the left and the top, in pixels.
    pub fn edges(&self) -> [u32; 2] {
        self.edge
    }

    /// The figures of `page` by their numbers, and how large each is drawn, in pixels. One
    /// that has pixels of another size is stretched, and one without any is left out.
    pub fn figures(&self, page: &Page) -> Vec<(u64, [u32; 2])> {
        let figures = page.lines.iter().filter_map(|line| line.form?.figure);
        figures.map(|figure| (figure.number, pixels(figure.size, self.sheet.cell))).collect()
    }

    /// Draw `page`, which has no pictures, by who does not know what of it is another
    /// than of the one before.
    pub fn show(&mut self, page: Page, size: [u32; 2]) -> Result<Frame, String> {
        let shown = self.shown.take().filter(|shown| (shown.columns, shown.rows) == (page.columns, page.rows));
        let changed: Vec<u16> = (0..page.rows)
            .filter(|y| shown.as_ref().is_none_or(|shown| !page.draws_as(shown, usize::from(*y))))
            .collect();
        let (pictures, album, figures) = Default::default();
        let look = Look::plain(true, true);
        let frame = self.draw(&Scene { page: &page, changed: &changed, pictures: &pictures, album: &album, figures: &figures, look: &look, size })?;
        self.shown = Some(page);
        Ok(frame)
    }

    pub fn draw(&mut self, scene: &Scene<'_>) -> Result<Frame, String> {
        let Scene { page, look, .. } = *scene;
        self.context.fits(scene.size)?;
        if page.columns == 0 || page.rows == 0 {
            return Err(format!("A page of {} columns and {} rows", page.columns, page.rows));
        }
        if let Some([x, y]) = page.cursor.at.filter(|[x, y]| *x >= page.columns || *y >= page.rows) {
            return Err(format!("A cursor at column {x} of {} and row {y} of {}", page.columns, page.rows));
        }
        let theme = self.theme.clone();
        let colors = page.colors.as_ref().unwrap_or(&theme.colors);
        let composed = Composed::new(look.composed, page, &self.sheet);
        self.build(scene, colors, composed.as_ref());
        let cursor = page.cursor.at.filter(|_| composed.is_none()).and_then(|[_, y]| {
            let sheet = match self.bands[self.cursor_band].bound {
                0 => &self.sheet,
                other => &self.sizes[other - 1].1,
            };
            let at = if page.is_even() { y } else { 0 };
            cursor::cursor(page, colors, &theme, look, &self.rows, (self.cursor_band, at), &mut sheet.read())
        });
        pictures::place(&mut self.canvas, &self.context, self.sheet.cell, scene);
        self.canvas.bound.resize_with(1 + self.sizes.len(), Default::default);
        for (sheet, bound) in [&self.sheet].into_iter().chain(self.sizes.iter().map(|(_, sheet)| sheet)).zip(&mut self.canvas.bound) {
            sheet.bind(bound);
        }
        let clip = (!page.is_even()).then(|| u32::from(page.rows) * self.sheet.cell[1]);
        Ok(self.canvas.draw(&View { size: scene.size, cell: self.sheet.cell, edge: self.edge, bands: &self.bands, clip, background: colors.background, cursor }))
    }

    /// Nothing is drawn for a while: keep no texture but those of the frames there are.
    /// The next frame makes another.
    pub fn rest(&mut self) {
        self.canvas.rest();
    }

    /// Build the rows that are not as they were.
    fn build(&mut self, scene: &Scene<'_>, colors: &Colors, composed: Option<&Composed>) {
        let Scene { page, changed, look, .. } = *scene;
        let now = Built {
            columns: page.columns,
            rows: page.rows,
            even: page.is_even(),
            colors: colors.clone(),
            cursor: page.cursor.at,
            composed: look.composed.to_owned(),
            links: look.links.to_vec(),
        };
        let before = self.built.take().filter(|before| (before.columns, before.rows, before.even) == (now.columns, now.rows, now.even) && before.colors == now.colors);
        self.rows.resize_with(page.rows.into(), Row::default);
        let empty = Line::default();
        // Which row of cells one is drawn in, and with what.
        let at = |y| if now.even { y } else { 0 };
        let sized = |y: u16| page.lines.get(usize::from(y)).and_then(|line| line.form).and_then(|form| self.sheet.sized(form.size));
        let mut any = false;
        let mut again = false;
        for (y, row) in (0..page.rows).zip(&mut self.rows) {
            if !changed.contains(&y) && before.as_ref().is_some_and(|before| !now.changes(before, y)) {
                continue;
            }
            any = true;
            let composed = composed.filter(|composed| composed.row == y);
            again |= composed.is_some();
            let around = Around { page, colors, theme: &self.theme, y, at: at(y), links: look.links, composed: composed.map(|composed| composed.columns.clone()) };
            let line = page.lines.get(usize::from(y)).unwrap_or(&empty);
            self.builder.build(row, line, &around, &mut sized(y).as_ref().unwrap_or(&self.sheet).read());
        }
        // After all rows: which fonts are found depends on what was asked before.
        if let Some(composed) = composed.filter(|_| again) {
            let y = composed.row;
            composed.draw(&mut self.rows[usize::from(y)], at(y), page.columns, colors, &mut sized(y).as_ref().unwrap_or(&self.sheet).read());
        }
        let even = now.even;
        self.built = Some(now);
        if any || !even {
            self.gather(page, colors);
            self.canvas.set(&self.fills, &self.glyphs);
        }
    }

    /// Have what all rows have one after the other, and where it is drawn.
    fn gather(&mut self, page: &Page, colors: &Colors) {
        self.fills.clear();
        self.glyphs.clear();
        self.bands.clear();
        self.cursor_band = 0;
        self.sizes.clear();
        let cell = self.sheet.cell.map(|side| side as f32);
        let mut gathered = [0, 0];
        let mut band = |fills: &[Fill], glyphs: &[cells::Glyph], at, cell, bound| {
            let from = std::mem::replace(&mut gathered, [fills.len() as u32, glyphs.len() as u32]);
            Band { at, cell, bound, fills: from[0]..gathered[0], glyphs: from[1]..gathered[1] }
        };
        if page.is_even() {
            for row in &self.rows {
                self.fills.extend_from_slice(&row.fills);
                self.glyphs.extend_from_slice(&row.glyphs);
            }
            self.bands.push(band(&self.fills, &self.glyphs, [0.0; 2], cell, 0));
            return;
        }
        // A line is so thick, and one around a figure is thicker.
        let thin = (cell[1] / 20.0).round().max(1.0);
        let wide = (cell[1] / 12.0).round().max(1.0);
        let down = |place: i64| (place as f32 * cell[1] / CELL as f32).round();
        for (((y, row), line), top) in (0..).zip(&self.rows).zip(page.lines.iter().map(Some).chain(std::iter::repeat(None))).zip(page.tops()) {
            if page.cursor.at.is_some_and(|at| at[1] == y) {
                self.cursor_band = self.bands.len();
            }
            self.fills.extend_from_slice(&row.fills);
            self.glyphs.extend_from_slice(&row.glyphs);
            let form = line.and_then(|line| line.form).unwrap_or_default();
            let size = f32::from(form.size) / CELL as f32;
            let (y, end) = (down(top), down(top + i64::from(form.height)));
            let bound = match self.sheet.sized(form.size) {
                None => 0,
                Some(sheet) => 1 + self.sizes.iter().position(|(size, _)| *size == form.size).unwrap_or_else(|| {
                    self.sizes.push((form.size, sheet));
                    self.sizes.len() - 1
                }),
            };
            self.bands.push(band(&self.fills, &self.glyphs, [0.0, y], cell.map(|side| side * size), bound));
            // What is no text is a cell of its own size.
            let mut put = |[r, g, b]: [u8; 3], at: [f32; 2], size: [f32; 2]| {
                self.fills.push(Fill { cell: [0, 0], cells: 1, color: [r, g, b, 255] });
                self.bands.push(band(&self.fills, &self.glyphs, at, size, 0));
            };
            if let Some(color) = form.rule {
                let y = (y + (cell[1] * size).round()).min(end - thin);
                put(color, [0.0, y], [f32::from(page.columns) * cell[0], thin]);
            }
            if let Some((figure, color)) = form.figure.and_then(|figure| Some((figure, row::resolved(figure.frame?, colors)?))) {
                let [width, height] = pixels(figure.size, self.sheet.cell).map(|side| side as f32);
                let x = f32::from(figure.column) * cell[0];
                put(color, [x, y], [width, wide]);
                put(color, [x, y + height - wide], [width, wide]);
                put(color, [x, y], [wide, height]);
                put(color, [x + width - wide, y], [wide, height]);
            }
        }
    }
}

/// What is so many hundredths of a cell, in pixels.
fn pixels(size: [u32; 2], cell: [u32; 2]) -> [u32; 2] {
    [0, 1].map(|i| ((u64::from(size[i]) * u64::from(cell[i]) + u64::from(CELL) / 2) / u64::from(CELL)).max(1) as u32)
}
