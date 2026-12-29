//! What a page shows while the thread that draws it is behind, what is left of that thread
//! once the page is closed, and what the host hears. That a page looks as it should is for
//! a host with a real font to compare.
use crate::inspect::{Pane, SIZE};
use crate::page::{WAIT, spent};
use crate::{Context, Drawer, Host, Painter, Threads};
use egui::{Shape, epaint::ClippedShape};
use nfm_egui::{GridPage, PagePainter as _};
use nfm_line_renderer::{Char, Face, Fit, Fonts, Glyph, Mark, Placed, Shaped, Sheet, Theme};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

/// The GPU, which one test has at a time: they look at the time that things take.
struct Gpu {
    context: Context,
    _alone: MutexGuard<'static, Option<(wgpu::Device, wgpu::Queue)>>,
}

fn gpu() -> Gpu {
    static DEVICE: Mutex<Option<(wgpu::Device, wgpu::Queue)>> = Mutex::new(None);
    let mut alone = DEVICE.lock().unwrap_or_else(|error| error.into_inner());
    let (device, queue) = alone.get_or_insert_with(|| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        // One that draws in software if there is one.
        let ask = |software| {
            let options = wgpu::RequestAdapterOptions { force_fallback_adapter: software, ..Default::default() };
            pollster::block_on(instance.request_adapter(&options))
        };
        let adapter = ask(true).or_else(|_| ask(false)).unwrap();
        let limits = wgpu::Limits { max_immediate_size: crate::IMMEDIATE_SIZE, ..Default::default() };
        let asked = wgpu::DeviceDescriptor { required_features: wgpu::Features::IMMEDIATES, required_limits: limits, ..Default::default() };
        pollster::block_on(adapter.request_device(&asked)).unwrap()
    });
    let context = Context::readable(device.clone(), queue.clone(), Default::default(), |what, why| panic!("{what}: {why}"));
    Gpu { context, _alone: alone }
}

/// A program with a font that is made up.
#[derive(Default)]
struct App {
    threads: Threads,
    settings: Cell<u64>,
    reported: RefCell<Vec<String>>,
}

impl Host for App {
    fn cell(&self, scale: f32) -> Option<[u32; 2]> {
        Some([(8.0 * scale) as u32, (16.0 * scale) as u32])
    }

    fn bare_drawer(&self, context: &Context, scale: f32) -> Result<Drawer, String> {
        Ok(drawer(context, self.cell(scale).unwrap()))
    }

    fn settings(&self) -> u64 {
        self.settings.get()
    }

    fn threads(&self) -> &Threads {
        &self.threads
    }

    fn report(&self, error: &str) {
        self.reported.borrow_mut().push(error.into());
    }
}

fn drawer(context: &Context, cell: [u32; 2]) -> Drawer {
    let font = Patterns { cell, drawn: Default::default() };
    let colors = nfm_lines::Colors { foreground: [200; 3], background: [20; 3], palette: [[0; 3]; 256] };
    let theme = Theme { colors, cursor: None, cursor_text: None, selection_foreground: None, selection_background: None };
    Drawer::new(context, Arc::new(Sheet::new(Box::new(font), context)), Arc::new(theme), [0, 0])
}

/// A font whose every glyph is dots of its own, in as many cells as it is given.
struct Patterns {
    cell: [u32; 2],
    drawn: Mutex<Dots>,
}

#[derive(Default)]
struct Dots {
    places: HashMap<(u32, u16, u8), [u32; 2]>,
    pixels: Vec<u8>,
}

impl Patterns {
    /// How many pixels a side of its texture has, and of the place of each glyph there.
    const SIDE: u32 = 1024;
    const PLACE: u32 = 32;

    fn dots(&self, number: u32, font: u16, cells: u8) -> Result<Placed, String> {
        let drawn = &mut *self.drawn.lock().unwrap();
        let next = drawn.places.len() as u32;
        let size = [self.cell[0] * u32::from(cells), self.cell[1]];
        let at = *drawn.places.entry((number, font, cells)).or_insert_with(|| {
            let across = Self::SIDE / Self::PLACE;
            let at = [next % across, next / across].map(|place| place * Self::PLACE);
            drawn.pixels.resize((Self::SIDE * Self::SIDE) as usize, 0);
            let mut state = (number << 8 | u32::from(font) << 4 | u32::from(cells)).wrapping_mul(2_654_435_761) | 1;
            for y in at[1]..at[1] + size[1] {
                for x in at[0]..at[0] + size[0] {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    drawn.pixels[(y * Self::SIDE + x) as usize] = (state >> 16) as u8;
                }
            }
            at
        });
        Ok(Placed { at, size, offset: [0, size[1] as i32], colored: false })
    }
}

impl Fonts for Patterns {
    fn cell(&self) -> [u32; 2] {
        self.cell
    }

    fn shape(&self, text: &[Char], face: Face) -> Result<Vec<Shaped>, String> {
        let font = u16::from(face.bold) | u16::from(face.italic) << 1;
        let shown = text.iter().filter(|character| character.codepoint != u32::from(' '));
        Ok(shown.map(|character| Shaped { glyph: Glyph { number: character.codepoint, font }, cell: character.cell, offset: [0; 2] }).collect())
    }

    fn sized(&self, size: u16) -> Result<Box<dyn Fonts>, String> {
        let cell = self.cell.map(|side| side * u32::from(size) / nfm_lines::CELL);
        Ok(Box::new(Self { cell, drawn: Default::default() }))
    }

    fn width(&self, character: char) -> u8 {
        if character == '猫' { 2 } else { 1 }
    }

    fn find(&self, character: char) -> Option<Glyph> {
        Some(Glyph { number: character.into(), font: 0 })
    }

    fn place(&self, glyph: Glyph, fit: Fit) -> Result<Placed, String> {
        self.dots(glyph.number, glyph.font, fit.cells.max(1))
    }

    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String> {
        self.dots(mark as u32, 9, cells)
    }

    fn texture(&self, _: bool, read: &mut dyn FnMut(u32, &[u8])) {
        read(Self::SIDE, &self.drawn.lock().unwrap().pixels);
    }
}

fn open(gpu: &Gpu, app: &Rc<App>, scale: f32, size: [f32; 2]) -> Pane {
    Pane::new(app.clone(), &gpu.context, scale, size)
}

/// A pass of the page a line further.
fn down(pane: &mut Pane) -> Vec<ClippedShape> {
    pane.top += 1;
    pane.pass()
}

/// How many frames are painted.
fn callbacks(shapes: &[ClippedShape]) -> usize {
    around(shapes).len()
}

/// Where the frame is, which has all of the page.
fn around(shapes: &[ClippedShape]) -> Vec<(egui::Rect, egui::Rect)> {
    let of = |shape: &ClippedShape| match &shape.shape {
        Shape::Callback(callback) => Some(callback.rect),
        _ => None,
    };
    shapes.iter().filter_map(|shape| Some((of(shape)?, shape.clip_rect))).collect()
}

/// A page with a selection and line numbers, of which nothing moves until all of
/// it does.
#[test]
fn a_page_that_is_late_stands_as_it_was() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    for scale in [1.0, 1.5] {
        let mut pane = open(gpu, &app, scale, SIZE);
        let before = pane.frame();
        let shown = pane.painter.shown().unwrap();
        let image = pane.painter.read_frame();

        let holder = pane.painter.hold();
        for _ in 0..3 {
            let shapes = down(&mut pane);
            let page = pane.painter.page().unwrap();
            assert!(page.cells != shown.cells, "the page is further on");
            assert!(shapes == before, "nothing at all is drawn otherwise");
            assert!(Arc::ptr_eq(&pane.painter.shown().unwrap(), &shown));
            assert!(pane.painter.read_frame() == image);
        }
        drop(holder);
        pane.frame();
        assert!(pane.painter.read_frame() != image);

        // As in a page that never waited.
        let mut other = open(gpu, &app, scale, SIZE);
        for _ in 0..3 {
            other.top += 1;
            other.frame();
        }
        assert!(pane.painter.read_frame() == other.painter.read_frame());
    }
}

/// Pages asked for faster than they are drawn. Each frame that is seen is, to
/// the pixel, that of one page: its text, its numbers and what is selected are of
/// the same place.
#[test]
fn no_frame_is_of_two_pages() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    for scale in [1.0, 1.5] {
        let mut pane = open(gpu, &app, scale, SIZE);
        let mut pages = Vec::new();
        for turn in 0..12 {
            // Some have a column more for their numbers.
            (pane.top, pane.leading) = (turn, 5 + turn as usize % 2);
            pages.push(pane.page(scale));
        }
        let selected = nfm_egui::Palette::default().preview_selection_background;
        assert!(pages.iter().all(|page| page.cells.iter().any(|cell| cell.background == selected)));
        let read = |painter: &Painter| painter.read_frame();
        let alone: Vec<_> = pages
            .iter()
            .map(|page| {
                let painter = Painter::new(app.clone(), &gpu.context);
                for _ in 0..2 {
                    drop(painter.paint(&pane.ctx, pane.rect, page.clone()));
                    painter.settle();
                }
                read(&painter).unwrap()
            })
            .collect();
        assert!((1..alone.len()).all(|i| alone[..i].iter().all(|other| *other != alone[i])), "each is another");

        let painter = Painter::new(app.clone(), &gpu.context);
        painter.start(&pane.ctx);
        let (mut late, mut on_time, mut state) = (0, 0, 7_u32);
        let mut holder = None;
        for _ in 0..150 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let asked = (state >> 16) as usize % pages.len();
            match (state >> 8) % 3 {
                0 if holder.is_none() => holder = Some(painter.hold()),
                1 => drop(holder.take()),
                _ => {}
            }
            // This is all one pass to the painter, which waits only once in
            // it: as much time as some frames need, and others not.
            std::thread::sleep(std::time::Duration::from_millis(u64::from(state >> 12) % 12));
            drop(painter.paint(&pane.ctx, pane.rect, pages[asked].clone()));
            let Some(shown) = painter.shown() else { continue };
            let of = pages.iter().position(|page| Arc::ptr_eq(page, &shown)).unwrap();
            assert!(read(&painter).unwrap() == alone[of], "{of} was drawn, {asked} asked for");
            late += usize::from(of != asked);
            on_time += usize::from(of == asked);
        }
        drop(holder);
        println!("{late} of 150 were late at {scale}, and {on_time} on time");
        assert!(late > 20 && on_time > 5);
    }
}

/// However many pages come while one is drawn, only the last is drawn after
/// it, and that is the one that shows.
#[test]
fn many_pages_end_on_the_last_one() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let mut pane = open(gpu, &app, 1.0, SIZE);
    let begun = pane.painter.drawn();
    let holder = pane.painter.hold();
    (0..40).for_each(|_| drop(down(&mut pane)));
    drop(holder);
    pane.frame();
    let drawn = pane.painter.drawn() - begun;
    assert!((1..=2).contains(&drawn), "{drawn} were drawn");

    // And with nothing held, as fast as they come.
    (0..60).for_each(|_| drop(down(&mut pane)));
    pane.frame();
    assert!(pane.painter.page().unwrap().cells == pane.painter.shown().unwrap().cells);
    let mut other = open(gpu, &app, 1.0, SIZE);
    other.top = 100;
    other.frame();
    assert!(pane.painter.read_frame() == other.painter.read_frame());
}

/// A page that is again as the frame shown has it needs no other, and the one
/// that was on its way is not shown.
#[test]
fn a_page_that_is_back_as_it_was_drops_the_frame_it_waited_for() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let mut pane = open(gpu, &app, 1.0, SIZE);
    pane.top += 1;
    pane.frame();
    let before = pane.frame();
    let used = gpu.context.usage().0;
    let holder = pane.painter.hold();
    down(&mut pane);
    pane.top -= 1;
    assert!(pane.pass() == before);
    drop(holder);
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(pane.pass() == before);
    }
    // Nor is it kept.
    assert_eq!(gpu.context.usage().0, used);
    assert!(!pane.painter.settle());
}

#[test]
fn frames_that_are_never_shown_are_released() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let mut pane = open(gpu, &app, 1.0, SIZE);
    // As many textures as a grid ever has at once.
    for _ in 0..30 {
        pane.top += 1;
        pane.frame();
    }
    let used = gpu.context.usage();
    for _ in 0..20 {
        // Drawn, and in no pass taken before the next is.
        let holder = pane.painter.hold();
        down(&mut pane);
        drop(holder);
        pane.painter.settle();
    }
    pane.frame();
    assert_eq!(gpu.context.usage(), used);
    // And one that nobody has taken when the page is closed.
    let holder = pane.painter.hold();
    down(&mut pane);
    drop(holder);
    pane.painter.settle();
    drop((pane, app));
    assert_eq!(gpu.context.usage().0, 0);
}

/// All the pages of a pass wait for as long as one would.
#[test]
fn a_pass_waits_once_for_all_its_pages() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let panes: Vec<Pane> = (0..3).map(|_| open(gpu, &app, 1.0, SIZE)).collect();
    let holders: Vec<_> = panes.iter().map(|pane| pane.painter.hold()).collect();
    let ctx = egui::Context::default();
    let mut times = Vec::new();
    for turn in 0..2 {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            assert!(spent(ui.ctx()).is_zero(), "another pass waits anew");
            for pane in &panes {
                let mut page = GridPage::clone(&pane.painter.page().unwrap());
                page.cells[0].text = turn.to_string();
                assert!(pane.painter.paint(ui.ctx(), pane.rect, Arc::new(page)).is_some());
                times.push(spent(ui.ctx()));
            }
        });
        output.textures_delta.clear();
    }
    for times in times.chunks(3) {
        assert!(times[0] >= WAIT, "{times:?}");
        assert!(times.iter().all(|time| *time == times[0]), "{times:?}");
    }
    drop(holders);
}

/// The window's size, its scale and the settings change while a page is drawn.
#[test]
fn what_a_page_is_drawn_for_changes_while_it_is_drawn() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let mut pane = open(gpu, &app, 1.0, SIZE);
    let whole = pane.rect;
    let (size, before) = pane.painter.read_frame().unwrap();
    let shown = pane.painter.shown().unwrap();
    let frame = around(&pane.frame());

    // Another size: what shows is as large as it was, from the top left.
    let holder = pane.painter.hold();
    for shrink in [30.0, 90.0, 60.0] {
        pane.rect.max = whole.max - egui::vec2(shrink, shrink);
        let shapes = around(&pane.pass());
        assert_eq!(shapes[0].0.min, frame[0].0.min);
        // It ends where the pane does.
        assert!(pane.rect.contains_rect(shapes[0].1) && shapes[0].1.height() < size[1] as f32, "{shapes:?} {:?}", pane.rect);
        assert!(pane.painter.read_frame() == Some((size, before.clone())));
    }
    drop(holder);
    pane.frame();
    let page = pane.painter.page().unwrap();
    assert_eq!(pane.painter.read_frame().unwrap().0, page.size);
    assert!(page.columns < shown.columns && page.rows < shown.rows);

    // Another scale: the old frame has the pixels it had, from the same
    // corner.
    pane.rect = whole;
    pane.frame();
    let (_, at_one) = pane.painter.read_frame().unwrap();
    let holder = pane.painter.hold();
    pane.ctx.set_pixels_per_point(1.5);
    for _ in 0..2 {
        let at_more = around(&pane.pass());
        assert_eq!(at_more.len(), 1);
        assert!(pane.painter.read_frame() == Some((size, at_one.clone())));
    }
    drop(holder);
    pane.frame();
    assert!(pane.painter.read_frame() == open(gpu, &app, 1.5, SIZE).painter.read_frame());
    let large = pane.painter.read_frame().unwrap();
    assert!(large.0 != size);

    // Other settings: the last frame stays until there is another.
    let begun = pane.painter.drawn();
    let holder = pane.painter.hold();
    app.settings.set(1);
    assert_eq!(callbacks(&pane.pass()), 1);
    assert!(pane.painter.read_frame() == Some(large.clone()));
    app.settings.set(2);
    pane.pass();
    drop(holder);
    pane.frame();
    assert!(pane.painter.drawn() > begun);
    assert!(pane.painter.read_frame() == Some(large), "the settings are other ones in name only");
}

/// Before the first frame there is what is behind the page, and not npicker's
/// drawing of it for a moment.
#[test]
fn a_page_with_no_frame_yet_shows_its_background() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let pane = open(gpu, &app, 1.0, SIZE);
    // A painter that has drawn nothing, with a thread that is held.
    let painter = Painter::new(app.clone(), &gpu.context);
    let page = pane.page(1.0);
    let paint = || painter.paint(&pane.ctx, pane.rect, page.clone()).unwrap();
    painter.start(&pane.ctx);
    let holder = painter.hold();
    assert!(matches!(paint(), Shape::Rect(rect) if rect.fill == page.background && rect.rect == pane.rect));
    drop(holder);
    painter.settle();
    assert!(matches!(paint(), Shape::Callback(_)) && Arc::ptr_eq(&painter.shown().unwrap(), &page));
}

/// Closing waits for nothing: these threads are held until after it.
#[test]
fn pages_that_are_closed_while_they_are_drawn_leave_nothing() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let before = gpu.context.usage();
    assert_eq!(app.threads.running(), 0);
    let mut holders = Vec::new();
    for turn in 0..50 {
        let mut pane = open(gpu, &app, 1.0, SIZE);
        match turn % 5 {
            0 => {}
            1 => {
                pane.top += 1;
                pane.frame();
            }
            // While it draws, with nothing else asked, with another page
            // asked, and with another grid.
            kind => {
                holders.push(pane.painter.hold());
                down(&mut pane);
                if kind == 3 {
                    down(&mut pane);
                }
                if kind == 4 {
                    pane.ctx.set_pixels_per_point(1.5);
                    pane.pass();
                    pane.pass();
                }
            }
        }
    }
    let held = app.threads.running();
    assert!((30..=50).contains(&held), "{held} threads are held");
    assert!(gpu.context.usage().0 > before.0);
    drop(holders);
    app.threads.finish();
    assert_eq!(app.threads.running(), 0);
    assert_eq!(gpu.context.usage(), before);
}

#[test]
fn an_error_is_reported_once_and_npicker_draws() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let mut pane = open(gpu, &app, 1.0, SIZE);
    pane.painter.fail_with("a test has it fail this way");
    for _ in 0..5 {
        pane.top += 1;
        assert_eq!(callbacks(&pane.frame()), 0);
        assert!(pane.painter.read_frame().is_none());
    }
    assert_eq!(*app.reported.borrow(), ["a test has it fail this way"]);
    // An error of a page that another has taken the place of since is no
    // reason not to draw that.
    pane.painter.fail(false);
    pane.top += 1;
    assert_eq!(callbacks(&pane.frame()), 1);
    let holder = pane.painter.hold();
    pane.painter.fail(true);
    down(&mut pane);
    down(&mut pane);
    drop(holder);
    while !pane.painter.has_failed() {
        std::thread::yield_now();
    }
    pane.painter.fail(false);
    assert_eq!(callbacks(&pane.frame()), 1);
    assert!(pane.painter.page().unwrap().cells == pane.painter.shown().unwrap().cells);
    drop(pane);
    app.threads.finish();
}

/// A page is drawn again by the next grid that can, once the page changes.
#[test]
fn a_page_that_failed_is_tried_again_with_the_next_change() {
    let gpu = &gpu();
    let mut pane = open(gpu, &Rc::new(App::default()), 1.0, SIZE);
    let drawn = pane.painter.drawn();
    pane.painter.fail(true);
    pane.top += 1;
    assert_eq!(callbacks(&pane.frame()), 0);
    pane.frame();
    // The same page is not tried twice.
    assert_eq!(pane.painter.drawn(), drawn + 1);
    pane.painter.fail(false);
    pane.top += 1;
    assert_eq!(callbacks(&pane.frame()), 1);
}

/// wgpu would only log it, and nothing in the window would be drawn.
#[test]
fn a_page_larger_than_a_frame_can_be_is_left_to_npicker() {
    let gpu = &gpu();
    let limit = gpu.context.device().limits().max_texture_dimension_2d;
    let mut pane = open(gpu, &Rc::new(App::default()), 1.0, [limit as f32, 60.0]);
    assert_eq!(callbacks(&pane.frame()), 1);
    pane.rect.set_width(limit as f32 + 1.0);
    assert_eq!(callbacks(&pane.frame()), 0);
    pane.rect.set_width(600.0);
    assert_eq!(callbacks(&pane.frame()), 1);
}

#[test]
fn a_page_that_is_closed_leaves_nothing_on_the_gpu() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    drop(open(gpu, &app, 1.0, SIZE));
    app.threads.finish();
    let before = gpu.context.usage();
    for _ in 0..10 {
        let mut pane = open(gpu, &app, 1.0, SIZE);
        assert!(gpu.context.usage().0 > before.0);
        pane.rect = pane.rect.shrink(40.0);
        pane.frame();
    }
    app.threads.finish();
    assert_eq!(gpu.context.usage(), before);
}

/// The thread that draws wakes the window for a frame that is late, and not for
/// one that the window had at once.
#[test]
fn the_window_is_woken_for_a_frame_that_is_late() {
    let gpu = &gpu();
    let app = Rc::new(App::default());
    let painter = Painter::new(app.clone(), &gpu.context);
    let ctx = egui::Context::default();
    let cell = painter.cell(1.0).unwrap();
    let pass = |page: Option<&Arc<GridPage>>| {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            if let Some(page) = page {
                drop(painter.paint(ui.ctx(), egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0)), page.clone()));
            }
        });
        output.textures_delta.clear();
    };
    // The thread wakes it right after it has handed the frame over.
    let woken = |limit: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(limit);
        while !ctx.has_requested_repaint() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        ctx.has_requested_repaint()
    };
    painter.start(&ctx);
    let mut on_time = 0;
    for turn in 0..100 {
        let text = nfm_egui::PreviewCell { text: (turn % 10).to_string(), ..Default::default() };
        let page = Arc::new(GridPage {
            size: [4 * cell.x as u32, 2 * cell.y as u32],
            columns: 4,
            rows: 2,
            cells: vec![text; 8],
            cell,
            ..Default::default()
        });
        (0..100).take_while(|_| ctx.has_requested_repaint()).for_each(|_| pass(None));
        assert!(!ctx.has_requested_repaint());
        let holder = (turn % 2 == 1).then(|| painter.hold());
        pass(Some(&page));
        if holder.is_none() && painter.is_shown() {
            on_time += 1;
            assert!(!woken(3), "it has the frame");
        } else {
            assert!(!painter.is_shown());
            drop(holder);
            assert!(woken(5000), "it was late");
        }
    }
    assert!(on_time > 10, "{on_time}");
}

/// On lines of any height a cursor is as on the line alone, in the font of its size, and
/// the other lines are as without one.
#[test]
fn a_cursor_is_at_the_place_and_of_the_size_of_its_line() {
    use nfm_line_renderer::{Look, Scene};
    use nfm_lines::{Cursor, CursorShape, Form, Line, Page, Span, Text};
    const WIDTH: u32 = 96;
    let gpu = &gpu();
    let draw = |drawer: &mut Drawer, page: &Page, height: u32, focused| {
        page.check().unwrap();
        let every: Vec<u16> = (0..page.rows).collect();
        let (pictures, album, figures) = Default::default();
        let look = Look::plain(focused, true);
        let scene = Scene { page, changed: &every, pictures: &pictures, album: &album, figures: &figures, look: &look, size: [WIDTH, height] };
        gpu.context.read(&drawer.draw(&scene).unwrap())
    };
    let line = |form| {
        let span = |text| Span { style: 0, link: 0, text };
        Line { spans: vec![span(Text::Wide("猫".into())), span(Text::Narrow("same".into()))], form, ..Line::default() }
    };
    let page = |columns, rows, lines| Page { columns, rows, lines, above: 0, styles: Vec::new(), links: Vec::new(), colors: None, cursor: Cursor::default() };
    // The rule is another band between those of the lines.
    let heading = Form { height: 200, size: 150, rule: Some([1, 2, 3]), figure: None };
    let all = page(12, 6, vec![line(Some(heading)), line(None), line(Some(heading)), line(None)]);
    let rows = |image: &[u8], from: u32, to: u32| image[(from * WIDTH * 4) as usize..(to * WIDTH * 4) as usize].to_vec();
    let mut drawers = [drawer(&gpu.context, [8, 16]), drawer(&gpu.context, [12, 24])];
    let plain = draw(&mut drawers[0], &all, 96, true);
    // Each line, where it is, how high its text is, and whose font that is of.
    for (y, top, high, font) in [(0, 0, 24, 1), (1, 32, 16, 0), (2, 48, 24, 1), (3, 80, 16, 0)] {
        // Both cells of the wide character, a letter, and past the text.
        for x in [0, 1, 3, 7] {
            for shape in [CursorShape::Block, CursorShape::HollowBlock, CursorShape::Bar, CursorShape::Underline] {
                for focused in [true, false] {
                    let cursor = |y| Cursor { at: Some([x, y]), shape, visible: true, color: Some([250, 100, 0]), text: Some([0, 90, 250]), ..Cursor::default() };
                    let alone = Page { cursor: cursor(0), ..page((WIDTH / [8, 12][font]) as u16, 1, vec![line(None)]) };
                    let alone = draw(&mut drawers[font], &alone, high, focused);
                    let mut all = Page { cursor: cursor(y), ..all.clone() };
                    let image = draw(&mut drawers[0], &all, 96, focused);
                    let name = format!("{shape:?} at {x} of line {y}, {}", if focused { "with focus" } else { "without" });
                    assert!(rows(&image, top, top + high) == alone, "{name}");
                    assert!(rows(&image, top, top + high) != rows(&plain, top, top + high), "{name}");
                    assert!(rows(&image, 0, top) == rows(&plain, 0, top), "above {name}");
                    assert!(rows(&image, top + high, 96) == rows(&plain, top + high, 96), "under {name}");
                    // With the upper half of the first line out of view.
                    all.above = 1;
                    let cut = draw(&mut drawers[0], &all, 96, focused);
                    assert!(rows(&cut, 0, 80) == rows(&image, 16, 96), "cut, {name}");
                }
            }
        }
    }
}
