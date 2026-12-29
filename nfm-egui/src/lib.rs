#![doc = include_str!("../README.md")]
//! Embedded picker UI. Hosts own windows, input, egui/GL contexts and actions.
//! See the crate README for the embedding and lifetime contracts.
mod ansi;
mod appearance;
pub mod copy_document;
pub mod fed;
pub mod icons;
pub mod keys;
mod lines_document;
mod output;
mod page_painter;
mod pages;
mod picker;
mod placement;
pub mod preview;
mod preview_copy;
mod prompt;
mod query_box;
pub mod quick_select;
#[cfg(feature = "opengl")]
pub mod renderer;
mod session;
pub mod shared;

pub use appearance::{Appearance, FontFace, Palette, Typography};
pub use egui;
#[doc = include_str!("../docs/copy-mode/README.md")]
pub use nfm_copy_mode::copy_mode;
pub use nfm_copy_mode::{copy_controller, document_search, search_service};
pub use nfm_search_core::search::SearchSortMode;
pub use nfm_search_core::{fuzzy_search_session::SearchSnapshotProvider, store::ItemsSource};
pub use output::{
    OUTPUT_FRAME_HEIGHT, Output, OutputConfig, OutputEvent, OutputWriter,
};
pub use page_painter::{GridPage, PagePainter};
pub use pages::{Outcome, PageStack};
pub use picker::{
    CommandScope, Layout, Picker, PickerAction, PickerBinding, PickerCommand, PickerConfig,
    PickerEvent, PickerMenu, PickerOutput, PickerQuestion, PickerTrigger, PreviewLineNumbers,
    RowIcon, Selection,
    default_bindings, default_commands, results_height,
};
pub use placement::{Placement, Position};
pub use prompt::{
    PROMPT_FRAME_HEIGHT, Prompt, PromptConfig, PromptEvent, PromptOutput, prompt_height,
};
pub use preview::{Cancellation, GridLines, Preview, PreviewCell, PreviewProvider, PreviewRequest};
pub use session::{MAX_MEMBERS, Member, SearchTimings};
pub mod byte_preview;
pub mod styled_document;
