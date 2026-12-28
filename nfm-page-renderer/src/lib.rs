//! Draws NFM's text previews and output pages with `nfm-line-renderer`, for any program
//! that has egui with wgpu.
//!
//! A program that shows them
//!
//! - has a device with `wgpu::Features::IMMEDIATES` and as many bytes of them as
//!   `IMMEDIATE_SIZE` says, and makes one `Context` of it,
//! - puts a `Compositor` into the `callback_resources` of its `egui_wgpu::Renderer`,
//! - is a `Host`, which has the font, the colors and the `Threads`, and
//! - gives each picker and each output page a `Painter` of its own, with
//!   `set_page_painter`, and has them laid out in cells of the size that `Painter::cell`
//!   says.
//!
//! `cells` makes rows of a page, `page` has them drawn by `thread` and shows what there is,
//! and `frame` paints that in egui. A host can also show frames that it draws itself with
//! `frame`, on threads that it starts with `Threads`: nterm's panes are such.
pub mod cells;
mod frame;
#[cfg(any(test, feature = "inspect"))]
pub mod inspect;
mod page;
mod thread;
#[cfg(test)]
mod tests;

pub use frame::{Compositor, FramePainter, IMMEDIATE_SIZE, PaintCallback, Picture, Shrunk, callback, miniature};
pub use nfm_line_renderer::{Context, Drawer, Frame};
pub use page::{Host, Painter};
pub use thread::Threads;
