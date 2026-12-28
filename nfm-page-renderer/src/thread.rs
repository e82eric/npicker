//! The thread that draws a page, and what it and the main thread hand each
//! other: pages one way, of which only the latest is drawn, and frames the
//! other.
//!
//! A page has a thread of its own, from the first time it is drawn until it is
//! closed. Nothing waits for one that is closed: it ends once it has drawn
//! what it is drawing.
use crate::cells;
use crate::page::Asked;
use nfm_line_renderer::{Drawer, Frame};
use std::cell::RefCell;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Every thread that draws a page, and those that a host starts here to draw what is its
/// own. It is the main thread's, and waits for them when it goes: none is to draw while the
/// program ends.
#[derive(Default)]
pub struct Threads(RefCell<Vec<JoinHandle<()>>>);

impl Threads {
    /// Start one that does `work`, called `name` in a debugger.
    pub fn start(&self, name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), String> {
        let thread = std::thread::Builder::new()
            .name(name.into())
            // Little of it is used, and Windows is asked for all of it at once.
            .stack_size(2 << 20)
            .spawn(work)
            .map_err(|error| format!("start a thread to draw a {name}: {error}"))?;
        let mut running = self.0.borrow_mut();
        running.retain(|thread| !thread.is_finished());
        running.push(thread);
        Ok(())
    }

    /// Wait for the threads to end, once every page is closed.
    pub fn finish(&self) {
        for thread in self.0.take() {
            let _ = thread.join();
        }
    }

    #[cfg(any(test, feature = "inspect"))]
    pub fn running(&self) -> usize {
        self.0.borrow().iter().filter(|thread| !thread.is_finished()).count()
    }
}

impl Drop for Threads {
    fn drop(&mut self) {
        self.finish();
    }
}

/// The main thread's end of a thread that draws a page.
pub(crate) struct Drawing {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    /// Something is asked of the thread.
    asked: Condvar,
    /// The thread has an answer.
    answered: Condvar,
    #[cfg(any(test, feature = "inspect"))]
    test: Test,
}

#[derive(Default)]
struct Slot {
    /// The page to draw next. One it takes the place of is never drawn.
    next: Option<Job>,
    /// What to draw it and the following ones with, in place of what there is.
    renderer: Option<Drawer>,
    /// The frame drawn last, until it is taken. One that is not is released.
    drawn: Option<Drawn>,
    /// The turn that could not be drawn, and why. The thread has nothing to
    /// draw with after that, until it is given something.
    failed: Option<(u64, String)>,
    /// A frame of an earlier turn is not wanted.
    wanted_from: u64,
    /// Wake the window with the next answer: not while the main thread waits.
    wake: bool,
    closing: bool,
}

/// A page to draw. Turns only go up.
pub(crate) struct Job {
    pub(crate) turn: u64,
    pub(crate) asked: Asked,
}

/// The frame of a page, and what it was made from.
pub(crate) struct Drawn {
    pub(crate) turn: u64,
    pub(crate) asked: Asked,
    pub(crate) frame: Frame,
}

/// What there is of the thread's since it was last asked.
#[derive(Default)]
pub(crate) struct Answer {
    pub(crate) drawn: Option<Drawn>,
    pub(crate) failed: Option<(u64, String)>,
}

impl Shared {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drawing {
    /// `wake` is called with `ctx` for what the thread has when nothing waits for it.
    pub(crate) fn start(threads: &Threads, ctx: &egui::Context, wake: fn(&egui::Context)) -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        let (theirs, waker) = (shared.clone(), ctx.clone());
        threads.start("page", move || run(&theirs, || wake(&waker)))?;
        Ok(Self { shared })
    }

    /// Draw `job` next, and with `renderer` from it on if there is one. The two
    /// go together: an earlier page is never drawn with a later one's.
    pub(crate) fn ask(&self, job: Job, renderer: Option<Drawer>) {
        let mut slot = self.shared.slot();
        slot.next = Some(job);
        if renderer.is_some() {
            slot.renderer = renderer;
        }
        drop(slot);
        self.shared.asked.notify_one();
    }

    /// Draw nothing that was asked for up to `turn`, and leave what is being
    /// drawn of it.
    pub(crate) fn forget(&self, turn: u64) {
        let mut slot = self.shared.slot();
        slot.wanted_from = turn + 1;
        slot.wake = false;
        (slot.next, slot.drawn) = (None, None);
    }

    /// What it has drawn, once it is done with `turn`, or after `limit`. If it
    /// is not done by then it wakes the window when it is.
    pub(crate) fn answer(&self, turn: u64, limit: Duration) -> Answer {
        let until = Instant::now() + limit;
        let _precise = (!limit.is_zero()).then(PreciseWaits::new);
        let mut slot = self.shared.slot();
        slot.wake = false;
        loop {
            // After a failure there is nothing more to wait for: it may have
            // to be given what to draw `turn` with.
            let done = slot.failed.is_some() || slot.drawn.as_ref().is_some_and(|drawn| drawn.turn >= turn);
            let left = until.saturating_duration_since(Instant::now());
            if done || left.is_zero() {
                slot.wake = !done;
                return Answer { drawn: slot.drawn.take(), failed: slot.failed.take() };
            }
            slot = self.shared.answered.wait_timeout(slot, left).unwrap_or_else(|error| error.into_inner()).0;
        }
    }
}

/// While there is one, a wait with a limit ends a millisecond after that at the
/// most. Windows ends waits at a tick of its clock, which comes 64 times a
/// second otherwise: one of 4 ms takes up to 16.
struct PreciseWaits;

impl PreciseWaits {
    fn new() -> Self {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for PreciseWaits {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::timeEndPeriod(1);
        }
    }
}

impl Drop for Drawing {
    /// The page is closed. The thread is not waited for.
    fn drop(&mut self) {
        let mut slot = self.shared.slot();
        slot.closing = true;
        (slot.next, slot.drawn) = (None, None);
        drop(slot);
        self.shared.asked.notify_one();
    }
}

/// What the thread does.
fn run(shared: &Shared, wake_window: impl Fn()) {
    let mut renderer: Option<Drawer> = None;
    loop {
        let (job, new) = {
            let mut slot = shared.slot();
            loop {
                if slot.closing {
                    return;
                }
                if let Some(job) = slot.next.take() {
                    break (job, slot.renderer.take());
                }
                slot = shared.asked.wait(slot).unwrap_or_else(|error| error.into_inner());
            }
        };
        if new.is_some() {
            renderer = new;
        }
        // It could not draw with what it had. The main thread asks again once
        // it has read so.
        let Some(with) = &mut renderer else { continue };
        #[cfg(any(test, feature = "inspect"))]
        shared.test.before_drawing();
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(shared, with, &job)))
            .unwrap_or_else(|panic| Err(said(panic.as_ref())));

        let mut slot = shared.slot();
        match drawn {
            // A frame that is not wanted is released here, as one is that
            // nobody has taken: no egui frame has sampled either.
            Ok(frame) if !slot.closing && job.turn >= slot.wanted_from => {
                slot.drawn = Some(Drawn { turn: job.turn, asked: job.asked, frame });
            }
            Ok(_) => {}
            Err(error) => slot.failed = Some((job.turn, error)),
        }
        let failed = slot.failed.is_some();
        let wake = std::mem::take(&mut slot.wake);
        drop(slot);
        shared.answered.notify_one();
        if wake {
            wake_window();
        }
        if failed {
            renderer = None;
        }
    }
}

/// What a panic says.
fn said(panic: &(dyn std::any::Any + Send)) -> String {
    let text = panic.downcast_ref::<String>().map(String::as_str).or_else(|| panic.downcast_ref::<&str>().copied());
    text.unwrap_or("An internal failure occurred without a text diagnostic").to_owned()
}

/// Draw a page.
fn draw(shared: &Shared, renderer: &mut Drawer, job: &Job) -> Result<Frame, String> {
    #[cfg(any(test, feature = "inspect"))]
    shared.test.fails()?;
    let _ = shared;
    renderer.show(cells::rows(&job.asked.page), job.asked.size)
}

/// What a test has the thread do, and hears of it.
#[cfg(any(test, feature = "inspect"))]
#[derive(Default)]
struct Test {
    drawn: std::sync::atomic::AtomicUsize,
    fails: Mutex<Option<String>>,
    held: Mutex<bool>,
    let_go: Condvar,
}

#[cfg(any(test, feature = "inspect"))]
impl Test {
    fn before_drawing(&self) {
        self.drawn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(self.let_go.wait_while(self.held.lock().unwrap(), |held| *held).unwrap());
    }

    fn fails(&self) -> Result<(), String> {
        self.fails.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}

#[cfg(any(test, feature = "inspect"))]
impl Drawing {
    /// How many pages it has begun to draw.
    pub(crate) fn drawn(&self) -> usize {
        self.shared.test.drawn.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Have it fail with this from the next page on, or no longer.
    pub(crate) fn fail(&self, error: Option<String>) {
        *self.shared.test.fails.lock().unwrap() = error;
    }

    /// Whether there is a failure that has yet to be read.
    pub(crate) fn has_failed(&self) -> bool {
        self.shared.slot().failed.is_some()
    }

    /// What holds it before it draws its next page, until that is told to let
    /// go. It does so also once the page is closed.
    pub(crate) fn holder(&self) -> Holder {
        *self.shared.test.held.lock().unwrap() = true;
        Holder(self.shared.clone())
    }

    /// Wait until it has answered `turn`, and leave the answer.
    pub(crate) fn settle(&self, turn: u64) {
        let slot = self.shared.slot();
        let waits = |slot: &mut Slot| slot.failed.is_none() && slot.drawn.as_ref().is_none_or(|drawn| drawn.turn < turn);
        let (_slot, late) = self.shared.answered.wait_timeout_while(slot, Duration::from_secs(20), waits).unwrap();
        assert!(!late.timed_out(), "a page is never drawn");
    }
}

#[cfg(any(test, feature = "inspect"))]
pub struct Holder(Arc<Shared>);

#[cfg(any(test, feature = "inspect"))]
impl Drop for Holder {
    fn drop(&mut self) {
        *self.0.test.held.lock().unwrap() = false;
        self.0.test.let_go.notify_all();
    }
}
