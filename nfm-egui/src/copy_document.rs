//! Host-backed immutable documents for preview copy mode.
use crate::copy_mode::{CellPosition, CopySelection, TextRow};
use crate::{Appearance, Preview};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentMetadata {
    pub revision: u64,
    pub total_rows: u64,
    pub columns: u32,
}
pub struct DocumentRow {
    pub text: TextRow,
    /// Physical cell widths; wide-glyph continuation cells have width zero.
    pub widths: Vec<u8>,
}
/// Implementations own data or a closable lease that serializes close with reads.
/// Metadata must stay fixed while valid. Reads must return owned data and fail
/// after invalidation; an Arc around an unguarded native pointer is insufficient.
pub trait CopyDocument: Send + Sync + 'static {
    fn metadata(&self) -> Result<DocumentMetadata, String>;
    fn text_row(&self, row: u64) -> Result<Option<DocumentRow>, String>;
    /// `text_row` as `j` and `k` go by it: they move by lines, and so past
    /// every row of one that wraps. A row that says here that it does not
    /// wrap is a step of its own, as each row of a figure is.
    fn step_row(&self, row: u64) -> Result<Option<DocumentRow>, String> {
        self.text_row(row)
    }
    /// Whether `row` is a figure's. Its text is the figure's description, which
    /// is not seen, so quick select has no labels there.
    fn on_figure(&self, _row: u64) -> bool {
        false
    }
    fn resolve_cell(&self, cell: CellPosition, snap_right: bool) -> Result<CellPosition, String>;
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String>;
    /// Return physical cells at precisely first_row (no centering/reflow).
    fn viewport(
        &self,
        first_row: u64,
        rows: usize,
        appearance: &Appearance,
    ) -> Result<Preview, String>;
    /// Where copy mode starts its cursor while it is visible, such as the start of
    /// a highlighted range. None starts it at the viewport's top-left.
    fn anchor(&self) -> Option<CellPosition> {
        None
    }
    /// Zero-based logical line containing `row`; soft-wrapped rows share their
    /// line's number. None for rows past the end.
    fn line_number(&self, row: u64) -> Option<u64>;
    /// Whether copy-mode search may read the whole document on the UI thread,
    /// giving results in the same frame. Only small in-memory documents should.
    fn search_synchronously(&self) -> bool {
        false
    }
    /// How large `row` is drawn, as a multiple of the text size: a row at 2
    /// is twice as tall, its cells twice as wide, and it holds half as many
    /// of them. Rows are text-sized unless a document says otherwise.
    fn row_scale(&self, _row: u64) -> f32 {
        1.0
    }
    /// The room under `row`'s text, which is part of the row, as a multiple of
    /// a text row's height.
    fn row_space(&self, _row: u64) -> f32 {
        0.0
    }
    /// How tall `row` is, as a multiple of a text row's height.
    fn row_height(&self, row: u64) -> f32 {
        self.row_scale(row).max(1.0) + self.row_space(row).max(0.0)
    }
    /// Whether any row is taller than a row of text. A document whose
    /// `row_height` is not always 1 must say so: only then is it asked.
    fn scaled(&self) -> bool {
        false
    }
}
