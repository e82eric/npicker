//! Host-backed immutable documents for preview copy mode.
use crate::copy_mode::{CellPosition, CopySelection, TextRow};
use crate::{Appearance, Preview};
use nfm_copy_mode::copy_controller::CopyNavigationDocument;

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
}

impl CopyNavigationDocument for dyn CopyDocument {
    fn text_row(&self, row: u64) -> Result<Option<TextRow>, String> {
        CopyDocument::text_row(self, row).map(|row| row.map(|row| row.text))
    }
    fn resolve_cell(&self, cell: CellPosition, right: bool) -> Result<CellPosition, String> {
        CopyDocument::resolve_cell(self, cell, right)
    }
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        CopyDocument::selection_text(self, selection)
    }
}
