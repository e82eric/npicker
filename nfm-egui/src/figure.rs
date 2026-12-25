//! Pictures in a styled document, such as a markdown page's diagrams. A
//! figure is one line of its document, laid out over as many rows of text as
//! it is tall, so a viewport scrolls through it as it does through text and
//! can show part of it.
//!
//! What draws a figure is the document's maker's: see [`Drawing`]. It is
//! asked for the size the figure has on screen, on a thread of its own, and
//! what it drew is kept for as long as that size is in use, and there is room
//! for it: see `MOST_KEPT`.
use egui::{Color32, ColorImage, Context, TextureHandle, TextureId, Vec2};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

/// Draws a figure's picture at the size it is shown.
pub trait Drawing: Send + Sync + 'static {
    /// The picture, `size` pixels across and down, or why there is none: red,
    /// green, blue and alpha of each pixel, the colors not multiplied by the
    /// alpha. Called on a thread of its own.
    fn draw(&self, size: [usize; 2]) -> Result<Vec<u8>, String>;
}

/// What was drawn of a figure at one size. Its pixels never change.
pub struct Picture {
    id: u64,
    size: [usize; 2],
    rgba: Vec<u8>,
    refused: OnceLock<String>,
}
impl Picture {
    /// `rgba` is as [`Drawing::draw`] gives it.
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
    /// Its pixels, as [`Drawing::draw`] gives them.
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

/// The most bytes that are kept of pictures that nothing shows, of all figures
/// there are. One that is let go of is drawn again when it is next looked at,
/// which for a large diagram takes 30 to 60 ms.
const MOST_KEPT: usize = 128 * 1024 * 1024;

/// The most pixels a picture is drawn with, and the most along a side: one
/// shown larger is stretched.
const MOST_PIXELS: f32 = 32.0 * 1024.0 * 1024.0;
const LONGEST_SIDE: f32 = 8192.0;

pub struct Figure {
    size: Vec2,
    description: String,
    source: String,
    drawing: Arc<dyn Drawing>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// What was drawn, the last one last. A document can be shown at several
    /// sizes at once.
    pictures: Vec<Drawn>,
    /// One that was drawn since it was last looked at.
    drawn: Option<([usize; 2], Result<Arc<Picture>, String>)>,
    /// Why there is none at the size it was asked for at.
    failed: Option<([usize; 2], String)>,
    /// A thread is drawing it.
    drawing: bool,
    looked: Looked,
}

struct Drawn {
    picture: Arc<Picture>,
    /// It was looked at since the last one was drawn.
    used: bool,
    looked: Looked,
    /// The same for egui, once it was asked for.
    texture: Option<TextureHandle>,
}

/// When something was last looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Looked {
    /// It only goes up, over all figures.
    turn: u64,
    pass: u64,
}

/// What there is of a figure's picture.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    Ready(Arc<Picture>),
    /// It is being drawn, and none was drawn before.
    Waiting,
    Failed(String),
}

impl Figure {
    /// A figure of `size` points, shown smaller where the pane is narrower.
    /// `description` is what a search finds it by, and `source` what copying
    /// it copies.
    pub fn new(
        size: Vec2,
        description: impl Into<String>,
        source: impl Into<String>,
        drawing: impl Drawing,
    ) -> Arc<Self> {
        Arc::new(Self {
            size: size.max(Vec2::splat(1.0)),
            description: description.into(),
            source: source.into(),
            drawing: Arc::new(drawing),
            state: Arc::default(),
        })
    }
    pub fn size(&self) -> Vec2 {
        self.size
    }
    pub fn description(&self) -> &str {
        &self.description
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    /// Its size in a pane with `width` points of room for it.
    pub fn size_within(&self, width: f32) -> Vec2 {
        self.size * (width.max(1.0) / self.size.x).min(1.0)
    }
    /// The rows it takes in a pane with `width` points of room, of rows
    /// `row_height` tall.
    pub(crate) fn rows(&self, width: f32, row_height: f32) -> usize {
        // Not a row more for what rounding adds.
        let rows = (self.size_within(width).y / row_height.max(1.0) - 0.01).ceil();
        rows.clamp(1.0, 10_000.0) as usize
    }
    /// Its picture for a place `size` points large. One of another size is
    /// shown until this one is drawn, and `ctx` is repainted when it is.
    pub fn look(&self, ctx: &Context, size: Vec2) -> Look {
        let pixels = size * ctx.pixels_per_point();
        let longest = LONGEST_SIDE.min(ctx.input(|input| input.max_texture_side) as f32);
        let fit = (longest / pixels.max_elem())
            .min((MOST_PIXELS / (pixels.x * pixels.y)).sqrt())
            .min(1.0);
        let wanted = [pixels.x, pixels.y].map(|side| ((side * fit).round() as usize).max(1));

        let pass = ctx.cumulative_pass_nr();
        let looked = Looked { turn: LOOKS.fetch_add(1, Ordering::Relaxed), pass };
        let mut begun = false;
        let mut state = lock(&self.state);
        state.looked = looked;
        if let Some((size, drawn)) = state.drawn.take() {
            match drawn {
                Ok(picture) => {
                    // Those of sizes that nothing has any more go.
                    state.pictures.retain_mut(|drawn| std::mem::take(&mut drawn.used));
                    state.pictures.push(Drawn { picture, used: false, looked, texture: None });
                    state.failed = None;
                }
                Err(error) => {
                    state.pictures.clear();
                    state.failed = Some((size, error));
                }
            }
        }
        let exact = state.pictures.iter().position(|drawn| drawn.picture.size == wanted);
        if let Some(at) = exact {
            state.pictures[at].used = true;
        }
        if let Some(at) = exact.or(state.pictures.len().checked_sub(1)) {
            state.pictures[at].looked = looked;
        }
        let have = exact.is_some() || state.failed.as_ref().is_some_and(|(size, _)| *size == wanted);
        // One at a time: where the size changes while one is drawn, as a
        // pane is resized, the next is drawn at the size it has then.
        if !have && !state.drawing {
            match self.draw(ctx.clone(), wanted) {
                Ok(()) => (state.drawing, begun) = (true, true),
                Err(error) => {
                    state.failed = Some((wanted, format!("no thread to draw it on: {error}")));
                }
            }
        }
        let shown = exact.map_or(state.pictures.last(), |at| state.pictures.get(at));
        let look = match (shown, &state.failed) {
            (Some(drawn), _) => Look::Ready(drawn.picture.clone()),
            (None, Some((_, error))) => Look::Failed(error.clone()),
            (None, None) => Look::Waiting,
        };
        drop(state);
        if begun {
            let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            kept.retain(|other| other.strong_count() > 0);
            let ours = Arc::downgrade(&self.state);
            if !kept.iter().any(|other| other.ptr_eq(&ours)) {
                kept.push(ours);
            }
            let states: Vec<_> = kept.iter().filter_map(Weak::upgrade).collect();
            drop(kept);
            let room = MOST_KEPT.saturating_sub(wanted[0] * wanted[1] * 4);
            let_go(&states, pass, room);
        }
        look
    }
    /// The texture of `picture`, which [`Self::look`] just gave.
    fn texture(&self, ctx: &Context, picture: &Picture) -> Option<TextureId> {
        let mut state = lock(&self.state);
        let drawn = state.pictures.iter_mut().find(|drawn| *drawn.picture == *picture)?;
        let texture = drawn.texture.get_or_insert_with(|| {
            let image = ColorImage::from_rgba_unmultiplied(picture.size, &picture.rgba);
            ctx.load_texture("nfm-figure", image, egui::TextureOptions::LINEAR)
        });
        Some(texture.id())
    }
    /// Whether there is nothing of it being drawn.
    #[cfg(test)]
    pub(crate) fn is_settled(&self) -> bool {
        let state = lock(&self.state);
        !state.drawing && state.drawn.is_none()
    }
    /// Start drawing the picture. What is drawn waits for the state's lock,
    /// which the caller has.
    fn draw(&self, ctx: Context, size: [usize; 2]) -> std::io::Result<()> {
        let (drawing, state) = (self.drawing.clone(), self.state.clone());
        let drawer = std::thread::Builder::new().name("nfm-figure".into());
        drawer.spawn(move || {
            // What is drawn can be anyone's file: one that upsets what draws
            // it is a figure that has no picture, and no more than that.
            let draw = std::panic::AssertUnwindSafe(|| drawing.draw(size));
            let drawn = std::panic::catch_unwind(draw)
                .unwrap_or_else(|_| Err("it could not be drawn".into()))
                .map(|rgba| Picture::new(size, rgba));
            {
                let mut state = lock(&state);
                state.drawn = Some((size, drawn));
                state.drawing = false;
            }
            ctx.request_repaint();
        })?;
        Ok(())
    }
}
/// How often any figure was looked at.
static LOOKS: AtomicU64 = AtomicU64::new(0);
/// The figures that were ever drawn.
static KEPT: Mutex<Vec<Weak<Mutex<State>>>> = Mutex::new(Vec::new());

/// Let go of the pictures of `states` that were looked at longest ago, until
/// those that nothing shows have no more than `most` bytes. A host shows those
/// that its pages have. Without one, those are shown that were looked at in
/// this `pass`, which may not have come to all of them yet, or the last one.
fn let_go(states: &[Arc<Mutex<State>>], pass: u64, most: usize) {
    let mut unseen = Vec::new();
    for owner in states {
        let state = lock(owner);
        let kept = state.pictures.iter().map(|drawn| (&drawn.picture, drawn.looked));
        // One that was out of view by the time it was drawn waits there.
        let waits = state.drawn.iter().filter_map(|(_, drawn)| Some((drawn.as_ref().ok()?, state.looked)));
        for (picture, looked) in kept.chain(waits) {
            if Arc::strong_count(picture) == 1 && looked.pass + 1 < pass {
                unseen.push((looked, owner, picture.id, picture.rgba.len()));
            }
        }
    }
    unseen.sort_by_key(|(looked, ..)| std::cmp::Reverse(*looked));
    let mut bytes = 0;
    for (_, owner, id, size) in unseen {
        bytes += size;
        if bytes > most {
            let mut state = lock(owner);
            state.pictures.retain(|drawn| drawn.picture.id != id);
            if state.drawn.as_ref().is_some_and(|(_, drawn)| drawn.as_ref().is_ok_and(|picture| picture.id == id)) {
                state.drawn = None;
            }
        }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
impl std::fmt::Debug for Figure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Figure")
            .field("size", &self.size)
            .field("description", &self.description)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Tells what size it is asked for, and draws when it is told to.
    struct Slow(
        mpsc::SyncSender<[usize; 2]>,
        Mutex<mpsc::Receiver<Result<(), String>>>,
    );
    impl Drawing for Slow {
        fn draw(&self, size: [usize; 2]) -> Result<Vec<u8>, String> {
            self.0.send(size).unwrap();
            self.1.lock().unwrap().recv().unwrap()?;
            assert!(size != [13, 13], "a drawing that goes wrong");
            Ok([255, 0, 0, 255].repeat(size[0] * size[1]))
        }
    }
    #[test]
    fn a_picture_is_drawn_once_a_size_and_the_last_shows_until_the_next_is() {
        let (asked, asks) = mpsc::sync_channel(8);
        let (tell, told) = mpsc::channel();
        let figure = Figure::new(
            egui::vec2(20.0, 10.0),
            "",
            "",
            Slow(asked, Mutex::new(told)),
        );
        let ctx = Context::default();
        let wait = Duration::from_secs(10);
        let until = |size: Vec2, wanted: &dyn Fn(&Look) -> bool| {
            let start = std::time::Instant::now();
            loop {
                let look = figure.look(&ctx, size);
                if wanted(&look) {
                    return look;
                }
                assert!(start.elapsed() < wait, "{look:?}");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let ready = |look: &Look| matches!(look, Look::Ready(_));
        let size = egui::vec2(20.0, 10.0);
        assert_eq!(figure.look(&ctx, size), Look::Waiting);
        assert_eq!(asks.recv_timeout(wait), Ok([20, 10]));
        // It is asked for once, however often it is looked at meanwhile.
        assert_eq!(figure.look(&ctx, size), Look::Waiting);
        tell.send(Ok(())).unwrap();
        let first = until(size, &ready);
        assert!(asks.try_recv().is_err());
        // At another size, what there is shows until that is drawn.
        let larger = egui::vec2(40.0, 20.0);
        assert_eq!(figure.look(&ctx, larger), first);
        assert_eq!(asks.recv_timeout(wait), Ok([40, 20]));
        tell.send(Ok(())).unwrap();
        until(larger, &|look| ready(look) && *look != first);
        // One that fails, or goes wrong, says so, and is not asked again.
        let failed = |look: &Look| matches!(look, Look::Failed(_));
        figure.look(&ctx, egui::vec2(9.0, 9.0));
        tell.send(Err("no".into())).unwrap();
        assert_eq!(
            until(egui::vec2(9.0, 9.0), &failed),
            Look::Failed("no".into())
        );
        figure.look(&ctx, egui::vec2(13.0, 13.0));
        tell.send(Ok(())).unwrap();
        until(
            egui::vec2(13.0, 13.0),
            &|look| matches!(look, Look::Failed(why) if why != "no"),
        );
    }
    /// The room is for pictures out of view. Those in view stay, whatever they
    /// take, and one that is gone is drawn again.
    #[test]
    fn pictures_looked_at_longest_ago_are_let_go_of() {
        struct Large;
        impl Drawing for Large {
            fn draw(&self, size: [usize; 2]) -> Result<Vec<u8>, String> {
                Ok(vec![9; size[0] * size[1] * 4])
            }
        }
        let size = egui::vec2(2048.0, 2048.0);
        let bytes = 16 * 1024 * 1024;
        let room = MOST_KEPT / bytes;
        let figures: Vec<_> = (0..room + 6).map(|_| Figure::new(size, "", "", Large)).collect();
        let ctx = Context::default();
        let mut input = egui::RawInput::default();
        input.max_texture_side = Some(8192);
        let pass = |look: &mut dyn FnMut()| {
            ctx.run_ui(input.clone(), |_| look()).drop_without_applying_deltas();
        };
        let has = |figure: &Arc<Figure>| {
            let state = lock(&figure.state);
            state.pictures.len() + usize::from(state.drawn.is_some())
        };
        let is_drawn = |figure: &Arc<Figure>| {
            let end = std::time::Instant::now() + Duration::from_secs(20);
            while lock(&figure.state).drawing {
                assert!(std::time::Instant::now() < end);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let show = |shown: &[&Arc<Figure>]| {
            let look = || shown.iter().filter(|figure| matches!(figure.look(&ctx, size), Look::Ready(_))).count();
            pass(&mut || drop(look()));
            shown.iter().for_each(|figure| is_drawn(figure));
            pass(&mut || assert_eq!(look(), shown.len()));
        };
        // A page of a host's has the first one all along.
        show(&[&figures[0]]);
        let page = figures[0].look(&ctx, size);
        assert!(matches!(page, Look::Ready(_)));
        // Every other one is out of view by the time it is drawn.
        for (i, figure) in figures.iter().enumerate().skip(1) {
            if i % 2 == 0 {
                show(&[figure]);
            } else {
                pass(&mut || drop(figure.look(&ctx, size)));
                is_drawn(figure);
            }
            let unseen = figures[1..].iter().filter(|other| has(other) == 1).count();
            // This one, and one that was in view in the last pass.
            assert!(unseen <= room + 2, "{unseen}");
        }
        // The ones before the last have the room there is.
        let kept: Vec<usize> = figures.iter().map(has).collect();
        assert_eq!(kept[0], 1);
        let gone = kept[1..].iter().take_while(|kept| **kept == 0).count();
        assert!((figures.len() - 3 - room..=figures.len() - 1 - room).contains(&gone), "{kept:?}");
        assert!(gone > 0 && kept[gone + 1..].iter().all(|kept| *kept == 1), "{kept:?}");
        // One that is gone is there again.
        assert_eq!(figures[1].look(&ctx, size), Look::Waiting);
        show(&[&figures[1]]);
        drop(page);
        // More in view than there is room for: all of them stay.
        let all: Vec<_> = figures.iter().collect();
        show(&all);
        for _ in 0..5 {
            show(&all);
            assert!(figures.iter().all(|figure| has(figure) == 1));
        }
    }
    /// 165 pixels in the middle of six rows of 32: half a pixel is left over.
    #[test]
    fn every_row_of_a_figure_has_it_in_the_same_place() {
        let figure = Figure::new(
            egui::vec2(260.0, 110.0),
            "",
            "",
            Slow(mpsc::sync_channel(1).0, Mutex::new(mpsc::channel().1)),
        );
        let scale = 1.5;
        let cell = egui::vec2(14.0, 32.0) / scale;
        for first in 0..60 {
            let grid = GridFigure {
                figure: figure.clone(),
                row: first,
                rows: 6,
                column: 0,
                columns: 60,
                tint: None,
                outline: None,
            };
            let mut places = Vec::new();
            // As npicker lays rows out, and beside text that a host draws.
            let mut top = 49.0 / scale;
            for row in 0..first as usize + 6 {
                let other = 49.0 / scale + row as f32 * cell.y;
                for top in [top, other] {
                    let at = egui::pos2(41.0 / scale, top);
                    let rect = egui::Rect::from_min_size(at, egui::vec2(600.0, cell.y));
                    if grid.has_row(row) {
                        let target = grid.target(rect, row, cell, scale);
                        places.push(((target.min.to_vec2() * scale).round(), target.size()));
                    }
                }
                top += cell.y;
            }
            assert_eq!(places.len(), 12);
            assert!(places.iter().all(|place| *place == places[0]), "{places:?}");
        }
    }
    #[test]
    fn a_figure_is_as_large_as_it_is_and_no_wider_than_its_room() {
        let figure = Figure::new(
            egui::vec2(300.0, 100.0),
            "",
            "",
            Slow(mpsc::sync_channel(1).0, Mutex::new(mpsc::channel().1)),
        );
        assert_eq!(figure.size_within(600.0), egui::vec2(300.0, 100.0));
        assert_eq!(figure.size_within(150.0), egui::vec2(150.0, 50.0));
        assert_eq!(
            (
                figure.rows(600.0, 20.0),
                figure.rows(150.0, 20.0),
                figure.rows(600.0, 15.0)
            ),
            (5, 3, 7)
        );
    }
}

/// Where a figure is on a page of rows. Its rows are drawn like any others,
/// under it: they are blank unless something marks them.
#[derive(Clone, Debug)]
pub struct GridFigure {
    pub figure: Arc<Figure>,
    /// The page row it starts at: before the page's first where the page
    /// starts partway through it.
    pub row: isize,
    pub rows: usize,
    /// The columns it has room in.
    pub column: isize,
    pub columns: usize,
    /// Drawn over it, for a selection to show on a picture that covers it.
    pub tint: Option<Color32>,
    /// An outline, for the figure the cursor is in.
    pub outline: Option<Color32>,
}
impl GridFigure {
    pub(crate) fn has_row(&self, row: usize) -> bool {
        let row = row as isize;
        row >= self.row && row < self.row + self.rows as isize
    }
    /// Where the whole of it is drawn, on whole pixels, as each of the rows it
    /// is in works out: `row` is one of them, and `rect` is that row's.
    pub(crate) fn target(&self, rect: egui::Rect, row: usize, cell: Vec2, scale: f32) -> egui::Rect {
        // What is halfway between two pixels, as a middle often is, comes out
        // a little to either side of that. All its rows take the same one.
        let pixel = |point: f32| (point * scale + 0.01).round() / scale;
        let place = egui::Rect::from_min_size(
            rect.min
                + egui::vec2(
                    self.column as f32 * cell.x,
                    (self.row - row as isize) as f32 * cell.y,
                ),
            egui::vec2(self.columns as f32 * cell.x, self.rows as f32 * cell.y),
        );
        // A pane laid out for other cells has other room than it was given.
        let mut size = self.figure.size_within(place.width());
        size *= (place.height() / size.y).min(1.0);
        let size = egui::vec2(pixel(size.x).max(1.0), pixel(size.y).max(1.0));
        let at = egui::pos2(pixel(place.left()), pixel(place.center().y - size.y / 2.0));
        egui::Rect::from_min_size(at, size)
    }

    /// Draw the part of it in page row `row`, which is drawn at `rect`.
    pub(crate) fn paint_row(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        row: usize,
        cell: Vec2,
        appearance: &crate::Appearance,
    ) {
        let ctx = ui.ctx();
        let target = self.target(rect, row, cell, ctx.pixels_per_point());
        let size = target.size();
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let say = |text: String| {
            let palette = &appearance.palette;
            painter.rect_stroke(
                target.shrink(0.5),
                4.0,
                egui::Stroke::new(1.0, palette.divider.gamma_multiply(0.6)),
                egui::StrokeKind::Inside,
            );
            let font = appearance.typography.normal.clone();
            let galley = painter.layout(text, font, palette.muted, (size.x - 16.0).max(1.0));
            painter.galley(target.min + egui::vec2(8.0, 4.0), galley, palette.muted);
        };
        match self.figure.look(ctx, size) {
            Look::Ready(picture) => {
                let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                if let Some(texture) = self.figure.texture(ctx, &picture) {
                    painter.image(texture, target, whole, Color32::WHITE);
                }
            }
            // It is there in a moment: say nothing for so short a time.
            Look::Waiting => {}
            Look::Failed(error) if self.figure.description.is_empty() => say(error),
            Look::Failed(error) => say(format!("{}\n{error}", self.figure.description)),
        }
        if let Some(tint) = self.tint {
            painter.rect_filled(target, 0.0, tint.gamma_multiply(0.4));
        }
        if let Some(outline) = self.outline {
            painter.rect_stroke(
                target,
                4.0,
                egui::Stroke::new(1.5, outline),
                egui::StrokeKind::Inside,
            );
        }
    }
}
