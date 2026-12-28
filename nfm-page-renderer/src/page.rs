//! Draws one of npicker's pages in the font of its host: see `nfm_egui::PagePainter`.
//!
//! npicker asks for the page every pass. One that is as it was is neither
//! made into rows nor drawn again, and is painted by the same callback, by
//! which the window knows that nothing changed. Any other is drawn by a
//! thread of the page's own (`thread`). It mostly has it in the same pass,
//! which waits for it a little. If not, the last frame shows on, and the window
//! is woken once there is another.
use crate::Picture;
use crate::thread::{Drawing, Job, Threads};
use nfm_egui::GridPage;
use nfm_line_renderer::{Context, Drawer};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long one pass of a window's UI waits, for all its pages together, for
/// the frames it has asked for. A page that differs by a line or by all of its
/// text takes 1 to 3 ms, up to the size of a whole screen, and one with many
/// characters that nothing has drawn before takes tens of them, which is not
/// worth waiting for: nterm's `page_timing` measures it.
pub(crate) const WAIT: Duration = Duration::from_millis(4);

/// The program that shows the pages, which all of them are drawn for alike.
pub trait Host {
    /// The width and the height of a cell at `scale` pixels to a point, in pixels. None if
    /// there is no font.
    fn cell(&self, scale: f32) -> Option<[u32; 2]>;

    /// What draws a page at `scale` pixels to a point, with cells of that size and nothing
    /// around them. Those of one scale should share a `Sheet`.
    fn bare_drawer(&self, context: &Context, scale: f32) -> Result<Drawer, String>;

    /// Another number once what `bare_drawer` gives draws otherwise, as with another font or
    /// other colors. It is asked for every pass.
    fn settings(&self) -> u64;

    /// Where the threads that draw pages are started.
    fn threads(&self) -> &Threads;

    /// A page cannot be drawn, for this reason, and npicker draws it instead.
    fn report(&self, error: &str);

    /// What has the windows drawn again, from any thread, once a page is drawn that was
    /// late.
    fn wake(&self) -> fn(&egui::Context) {
        egui::Context::request_repaint
    }
}

/// Draws one page. Another page needs one of its own.
pub struct Painter {
    state: RefCell<State>,
    context: Context,
    host: Rc<dyn Host>,
}

struct State {
    /// From the first page on.
    drawing: Option<Drawing>,
    /// The scale and the settings of the renderer that the thread was last given,
    /// unless it could not draw with it.
    made: Option<(f32, u64)>,
    /// The page last asked for.
    asked: Option<Asked>,
    /// The number of times the thread was asked for one, which is that page's.
    turn: u64,
    /// The thread has yet to answer that.
    waits: bool,
    /// The window's pass in which a page was last asked for.
    pass: u64,
    /// What the frame in `picture` was made from.
    shown: Option<Asked>,
    picture: Picture,
    /// The last page that was tried could not be drawn: npicker draws until
    /// there is a frame again.
    failed: bool,
    /// The error last reported.
    said: String,
}

/// A page, and what else its looks depend on.
#[derive(Clone)]
pub(crate) struct Asked {
    pub(crate) page: Arc<GridPage>,
    /// In pixels.
    pub(crate) size: [u32; 2],
    scale: f32,
    settings: u64,
}

impl Asked {
    /// Whether it is drawn as `other` is.
    fn looks_as(&self, other: &Self) -> bool {
        let (page, theirs) = (&self.page, &other.page);
        (self.size, self.scale, self.settings) == (other.size, other.scale, other.settings)
            && (page.columns, page.rows, page.cell) == (theirs.columns, theirs.rows, theirs.cell)
            && (page.background, page.foreground) == (theirs.background, theirs.foreground)
            && page.cells == theirs.cells
    }
}

impl State {
    /// Wait no more for what was asked of the thread.
    fn forget(&mut self) {
        if let Some(drawing) = self.drawing.as_ref().filter(|_| self.waits) {
            drawing.forget(self.turn);
        }
        self.waits = false;
    }
}

impl Painter {
    /// For a page that has none yet. It has a thread and a `Drawer` from the first time it
    /// is asked to draw.
    pub fn new(host: Rc<dyn Host>, context: &Context) -> Self {
        let state = State {
            drawing: None,
            made: None,
            asked: None,
            turn: 0,
            waits: false,
            pass: 0,
            shown: None,
            picture: Picture::new(context),
            failed: false,
            said: String::new(),
        };
        Self { state: RefCell::new(state), context: context.clone(), host }
    }

    /// The size of a cell in points, of as many whole pixels as the host's at `scale`.
    pub fn cell(&self, scale: f32) -> Option<egui::Vec2> {
        let [width, height] = self.host.cell(scale)?;
        Some(egui::vec2(width as f32, height as f32) / scale)
    }

    fn start_drawing(&self, ctx: &egui::Context) -> Result<Drawing, String> {
        Drawing::start(self.host.threads(), ctx, self.host.wake())
    }

    /// Ask the thread for a page. It wakes the window for it once `take` has
    /// found that it is not there.
    fn ask(&self, state: &mut State, ctx: &egui::Context, asked: Asked) -> Result<(), String> {
        self.context.fits(asked.size)?;
        let drawing = match &mut state.drawing {
            Some(drawing) => drawing,
            none => none.insert(self.start_drawing(ctx)?),
        };
        // It has the font and the settings that there were when it was made.
        let made = (asked.scale, asked.settings);
        let renderer = match state.made {
            Some(with) if with == made => None,
            _ => Some(self.host.bare_drawer(&self.context, asked.scale)?),
        };
        state.made = Some(made);
        state.turn += 1;
        state.waits = true;
        drawing.ask(Job { turn: state.turn, asked }, renderer);
        Ok(())
    }

    /// Take what the thread has drawn. `waits` for what it was just asked for,
    /// which it was if `asks`.
    fn take(&self, state: &mut State, ctx: &egui::Context, asks: bool, waits: bool) -> Result<(), String> {
        let mut waits_for_it = asks && waits;
        while state.waits {
            let Some(drawing) = &state.drawing else { break };
            let limit = if waits_for_it { left_to_wait(ctx) } else { Duration::ZERO };
            let start = Instant::now();
            let answer = drawing.answer(state.turn, limit);
            if !limit.is_zero() {
                waited(ctx, start.elapsed());
            }
            if let Some(drawn) = answer.drawn {
                state.picture.show(drawn.frame);
                state.picture.set_fill(drawn.asked.page.background);
                state.waits = drawn.turn < state.turn;
                state.shown = Some(drawn.asked);
                state.failed = false;
            }
            let Some((turn, error)) = answer.failed else { break };
            state.made = None;
            if turn == state.turn {
                return Err(error);
            }
            // It was an earlier page. This one has yet to be tried, with
            // another renderer.
            self.say(state, &error);
            let asked = state.asked.clone().expect("it waits for a page");
            self.ask(state, ctx, asked)?;
            waits_for_it = waits;
        }
        Ok(())
    }

    /// Have `now` drawn unless it is, and take what there is. `waits` for it a
    /// little.
    fn update(&self, state: &mut State, ctx: &egui::Context, now: Asked, waits: bool) {
        let same = |other: &Option<Asked>| other.as_ref().is_some_and(|other| other.looks_as(&now));
        let pass = ctx.cumulative_pass_nr();
        if pass > std::mem::replace(&mut state.pass, pass) + 1 && !same(&state.shown) {
            // Something else was in its place since, as an error is among the
            // previews of a picker. The page before that is not to be seen
            // after it: whoever looks has left it.
            state.forget();
            state.picture.clear();
            (state.asked, state.shown) = (None, None);
        }
        let mut result = Ok(());
        let mut asks = false;
        if !same(&state.asked) {
            state.asked = Some(now.clone());
            if !state.failed && same(&state.shown) {
                // It is as it was before what is being drawn.
                state.forget();
            } else {
                asks = true;
                result = self.ask(state, ctx, now);
            }
        }
        if let Err(error) = result.and_then(|()| self.take(state, ctx, asks, waits)) {
            self.failed(state, &error);
        }
    }

    fn failed(&self, state: &mut State, error: &str) {
        self.say(state, error);
        state.forget();
        state.picture.clear();
        (state.shown, state.failed) = (None, true);
    }

    /// Report `error` unless it was the last one that was.
    fn say(&self, state: &mut State, error: &str) {
        if state.said != error {
            self.host.report(error);
            state.said = error.to_owned();
        }
    }
}

/// What is left of `WAIT` in this pass of the window's.
fn left_to_wait(ctx: &egui::Context) -> Duration {
    WAIT.saturating_sub(spent(ctx))
}

fn wait_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new("waited for pages").with(ctx.viewport_id())
}

/// How long this pass has waited.
pub(crate) fn spent(ctx: &egui::Context) -> Duration {
    // Asked before the context is locked for its data: one that is locked twice
    // waits forever once another thread wants to change it in between.
    let (pass, id) = (ctx.cumulative_pass_nr(), wait_id(ctx));
    let known: Option<(u64, Duration)> = ctx.data(|data| data.get_temp(id));
    known.filter(|(of, _)| *of == pass).map_or(Duration::ZERO, |(_, spent)| spent)
}

fn waited(ctx: &egui::Context, time: Duration) {
    let now = (ctx.cumulative_pass_nr(), spent(ctx) + time);
    let id = wait_id(ctx);
    ctx.data_mut(|data| data.insert_temp(id, now));
}

impl nfm_egui::PagePainter for Painter {
    fn paint(&self, ctx: &egui::Context, rect: egui::Rect, page: Arc<GridPage>) -> Option<egui::Shape> {
        let state = &mut *self.state.borrow_mut();
        let background = page.background;
        let size = page.size;
        let now = Asked { page, size, scale: ctx.pixels_per_point(), settings: self.host.settings() };
        self.update(state, ctx, now, true);
        if state.failed {
            return None;
        }
        if state.shown.is_none() {
            // Nothing is drawn yet: only what is behind the page is seen, and
            // not npicker's drawing for a moment.
            return Some(egui::Shape::rect_filled(rect, 0.0, background));
        }
        let callback = state.picture.callback();
        Some(egui::PaintCallback { rect, callback }.into())
    }
}

#[cfg(any(test, feature = "inspect"))]
impl Painter {
    /// How many pages were made into rows and drawn.
    pub fn drawn(&self) -> usize {
        self.state.borrow().drawing.as_ref().map_or(0, Drawing::drawn)
    }

    /// Have it fail from the next page on, or no longer.
    pub fn fail(&self, fails: bool) {
        self.state.borrow().drawing.as_ref().unwrap().fail(fails.then(|| "a test has it fail".into()));
    }

    /// Have it fail with `error` from the next page on.
    pub fn fail_with(&self, error: &str) {
        self.state.borrow().drawing.as_ref().unwrap().fail(Some(error.into()));
    }

    pub fn has_failed(&self) -> bool {
        self.state.borrow().drawing.as_ref().unwrap().has_failed()
    }

    /// Start the thread before there is a page.
    pub fn start(&self, ctx: &egui::Context) {
        self.state.borrow_mut().drawing = Some(self.start_drawing(ctx).unwrap());
    }

    /// Have the thread wait before it draws, until what this gives is dropped.
    pub fn hold(&self) -> crate::thread::Holder {
        self.state.borrow().drawing.as_ref().unwrap().holder()
    }

    /// Wait for the page last asked for. True if there was one to wait for,
    /// which the next pass then shows.
    pub fn settle(&self) -> bool {
        let state = self.state.borrow();
        if let Some(drawing) = state.drawing.as_ref().filter(|_| state.waits) {
            drawing.settle(state.turn);
        }
        state.waits
    }

    /// Whether the frame painted now is of the page last asked for.
    pub fn is_shown(&self) -> bool {
        !self.state.borrow().waits
    }

    /// The frame that is painted now.
    pub fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.state.borrow().picture.read()
    }

    /// The page last asked for.
    pub fn page(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().asked.as_ref().map(|asked| asked.page.clone())
    }

    /// The page that the frame painted now was made from.
    pub fn shown(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().shown.as_ref().map(|asked| asked.page.clone())
    }

    /// The error last reported.
    pub fn said(&self) -> String {
        self.state.borrow().said.clone()
    }
}
