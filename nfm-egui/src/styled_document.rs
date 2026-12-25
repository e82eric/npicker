//! Compact immutable text and style runs. Layouts retain row boundaries rather
//! than another terminal or a grid of styled cells.
use crate::copy_document::{CopyDocument, DocumentMetadata, DocumentRow};
use crate::copy_mode::{CellPosition, CopySelection, TextRow};
use crate::figure::{Figure, GridFigure};
use crate::{Appearance, Cancellation, Preview, PreviewCell, PreviewProvider, PreviewRequest};
use nfm_search_core::store::{ChunkedSnapshot, ChunkedStorage};
use std::ops::Range;
use std::sync::{Arc, Mutex};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    /// None uses the preview's default color.
    pub foreground: Option<egui::Color32>,
    pub background: Option<egui::Color32>,
    pub underline_color: Option<egui::Color32>,
    /// bold=1, italic=2, strike=4, inverse=8, invisible=16, faint=32.
    pub flags: u8,
    pub underline: bool,
}
#[derive(Clone, Debug)]
pub struct ColumnStyleRun {
    pub columns: Range<u32>,
    pub style: Style,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub byte: usize,
}
#[derive(Clone, Copy, Debug)]
pub struct DocumentRange {
    pub start: Position,
    pub end: Position,
}
struct Run {
    end: usize,
    style: Style,
}
struct SourceRow {
    line: usize,
    start: usize,
    end: usize,
    maps: Range<usize>,
    wraps: bool,
}
struct ColumnMap {
    start: usize,
    end: usize,
    column: u32,
    step: u32,
}
/// How a logical line is laid out, beyond its text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineFormat {
    /// Styles the cells past the end of the line; see `push_row_filled`.
    pub fill: Option<Style>,
    /// The line's size as a multiple of the text size; see
    /// `push_row_scaled`. Zero is the text size.
    pub scale: f32,
    /// Rows break after a space where one is near enough, so words stay
    /// whole. A word longer than a row still breaks inside.
    pub word_wrap: bool,
    /// What every row after the line's first starts with, a cell to each
    /// text, such as a list item's indent or a quote's bar. It is drawn but
    /// is not the line's text: it is neither searched nor copied. A pane too
    /// narrow to leave text room beside it leaves it out.
    pub hang: Vec<(String, Style)>,
    /// What is under the line's last row, as under a heading.
    pub foot: Foot,
}
/// What a row has under its text, as part of the row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Foot {
    /// A thin line in this color across the pane, along the text's bottom. Only
    /// a host that paints pages draws it.
    pub line: Option<egui::Color32>,
    /// The room left below that, as a multiple of a text row's height: the
    /// row is that much taller.
    pub space: f32,
}
/// The start of a line's rows after its first, and how the line wraps.
#[derive(PartialEq)]
struct Hang {
    words: bool,
    /// One cell each.
    cells: Vec<(String, Style)>,
}
/// The cells of text a row keeps beside its hang, at least.
const HANG_TEXT_ROOM: usize = 8;
pub struct DocumentBuilder {
    text: ChunkedStorage<u8>,
    lines: Vec<Range<usize>>,
    runs: Vec<Run>,
    source_rows: Vec<SourceRow>,
    column_maps: Vec<ColumnMap>,
    fills: Vec<Option<Style>>,
    scales: Vec<f32>,
    /// The lines with something under them, in order.
    feet: Vec<(usize, Foot)>,
    /// Each line's hang, one more than its index in `hangs`; zero, or a line
    /// past the end, has none. Only as long as the last line with one.
    line_hangs: Vec<u32>,
    hangs: Vec<Hang>,
    /// The lines that are figures, in order.
    figures: Vec<(usize, Arc<Figure>)>,
    line_start: usize,
    source_origin: usize,
}
/// The cell a document is laid out for when nothing says how large it is, in
/// points: only figures take up more or fewer rows for it.
pub(crate) const USUAL_CELL: egui::Vec2 = egui::vec2(8.5, 20.0);
/// The largest size a line is drawn at, as a multiple of the text size.
pub const MAX_LINE_SCALE: f32 = 4.0;
/// A line's size as layouts use it: at least the text size, and finite.
pub(crate) fn line_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(1.0, MAX_LINE_SCALE)
    } else {
        1.0
    }
}
/// The room under a row's text, as a multiple of a text row's height.
pub(crate) fn row_space(space: f32) -> f32 {
    if space.is_finite() {
        space.clamp(0.0, MAX_LINE_SCALE)
    } else {
        0.0
    }
}
/// The cells a row of a line drawn at `scale` holds, in a pane `columns`
/// cells wide at the text size.
fn scaled_columns(columns: usize, scale: f32) -> usize {
    if scale == 1.0 {
        columns
    } else {
        ((columns as f32 / scale).floor() as usize).max(1)
    }
}
/// Rounding in a sum of row heights never costs a row.
const ROW_SLACK: f32 = 0.001;
/// How many of the rows from `top` are wholly in view in a pane `rows` rows
/// tall at the text size, where row `y` is `height(y)` times as tall. Rows
/// past the last, `total` on, count as text rows, so a pane of text rows
/// holds `rows` wherever it is. At least one.
pub fn rows_in_view(height: impl Fn(u64) -> f32, total: u64, top: u64, rows: usize) -> usize {
    let mut filled = 0.0;
    let mut count = 0;
    while count < rows {
        let y = top.saturating_add(count as u64);
        filled += if y < total { height(y).max(1.0) } else { 1.0 };
        if filled > rows as f32 + ROW_SLACK {
            break;
        }
        count += 1;
    }
    count.max(1)
}
/// The first row of the last page: the earliest row from which every row to
/// the end is wholly in view in a pane `rows` rows tall at the text size.
pub fn last_page_top(height: impl Fn(u64) -> f32, total: u64, rows: usize) -> u64 {
    let mut filled = 0.0;
    let mut top = total;
    while top > 0 {
        filled += height(top - 1).max(1.0);
        // The last row is shown even where it is taller than the pane.
        if filled > rows as f32 + ROW_SLACK && top < total {
            break;
        }
        top -= 1;
    }
    top
}
impl Default for DocumentBuilder {
    fn default() -> Self {
        Self {
            text: ChunkedStorage::new(1024 * 1024),
            lines: Vec::new(),
            runs: Vec::new(),
            source_rows: Vec::new(),
            column_maps: Vec::new(),
            fills: Vec::new(),
            scales: Vec::new(),
            feet: Vec::new(),
            line_hangs: Vec::new(),
            hangs: Vec::new(),
            figures: Vec::new(),
            line_start: 0,
            source_origin: 0,
        }
    }
}
impl DocumentBuilder {
    pub fn with_source_origin(mut self, row: usize) -> Self {
        self.source_origin = row;
        self
    }
    /// Source rows arrive in order. Soft boundaries join into logical lines.
    pub fn push_row(
        &mut self,
        text: &str,
        columns: &[u32],
        wraps: bool,
        styles: &[ColumnStyleRun],
    ) -> Result<(), String> {
        self.push_row_filled(text, columns, wraps, styles, None)
    }
    /// Like `push_row`; `fill` styles the cells past the end of the logical
    /// line up to the layout's right edge (terminal background-color erase).
    /// Only the fill of a line's final row applies.
    pub fn push_row_filled(
        &mut self,
        text: &str,
        columns: &[u32],
        wraps: bool,
        styles: &[ColumnStyleRun],
        fill: Option<Style>,
    ) -> Result<(), String> {
        self.push_row_scaled(text, columns, wraps, styles, fill, 1.0)
    }
    /// Like `push_row_filled`; the logical line is drawn `scale` times the
    /// text size, such as a heading: its rows are that much taller and hold
    /// that many fewer cells. `columns` still counts the line's own cells.
    /// Only the scale of a line's final row applies, and it is kept between
    /// 1 and `MAX_LINE_SCALE`.
    pub fn push_row_scaled(
        &mut self,
        text: &str,
        columns: &[u32],
        wraps: bool,
        styles: &[ColumnStyleRun],
        fill: Option<Style>,
        scale: f32,
    ) -> Result<(), String> {
        self.push(text, columns, wraps, styles, fill, scale, 0)
    }
    /// A whole logical line, laid out as `format` says.
    pub fn push_line(
        &mut self,
        text: &str,
        columns: &[u32],
        styles: &[ColumnStyleRun],
        format: &LineFormat,
    ) -> Result<(), String> {
        let mut hang = 0;
        if format.word_wrap || !format.hang.is_empty() {
            // A hang is a cell to each text, so a row's cells stay in step.
            let cells: Vec<(String, Style)> = format
                .hang
                .iter()
                .flat_map(|(text, style)| {
                    text.graphemes(true).flat_map(move |grapheme| {
                        let width = UnicodeWidthStr::width(grapheme).max(1);
                        let cell = if width == 1 { grapheme } else { " " };
                        std::iter::repeat_n((cell.to_string(), *style), width)
                    })
                })
                .collect();
            let wanted = Hang {
                words: format.word_wrap,
                cells,
            };
            // Lines of a block share theirs.
            if self.hangs.last() != Some(&wanted) {
                self.hangs.push(wanted);
            }
            hang = self.hangs.len() as u32;
        }
        let line = self.lines.len();
        self.push(text, columns, false, styles, format.fill, format.scale, hang)?;
        if format.foot != Foot::default() {
            let space = row_space(format.foot.space);
            self.feet.push((line, Foot { space, ..format.foot }));
        }
        Ok(())
    }
    /// A line that is a figure, in the room its hang leaves. The line has
    /// text as any other has, which a search finds it by, and which is under
    /// the figure: give it an invisible style. It takes as many rows as the
    /// figure is tall, or its text is long.
    pub fn push_figure(
        &mut self,
        text: &str,
        columns: &[u32],
        styles: &[ColumnStyleRun],
        format: &LineFormat,
        figure: Arc<Figure>,
    ) -> Result<(), String> {
        let line = self.lines.len();
        let format = LineFormat {
            scale: 1.0,
            ..format.clone()
        };
        self.push_line(text, columns, styles, &format)?;
        self.figures.push((line, figure));
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        text: &str,
        columns: &[u32],
        wraps: bool,
        styles: &[ColumnStyleRun],
        fill: Option<Style>,
        scale: f32,
        hang: u32,
    ) -> Result<(), String> {
        if columns.len() != text.len() {
            return Err("Invalid document column map".into());
        }
        if columns.windows(2).any(|pair| pair[0] > pair[1])
            || styles
                .windows(2)
                .any(|pair| pair[0].columns.end > pair[1].columns.start)
        {
            return Err("Unsorted document row".into());
        }
        let start = self.text.len();
        let mut end_column = 0;
        let mut style_index = 0;
        for (byte, grapheme) in text.grapheme_indices(true) {
            let x = columns[byte];
            self.append(grapheme, style_at(styles, x, &mut style_index));
            end_column = x + UnicodeWidthStr::width(grapheme).max(1) as u32;
        }
        let source_end = self.text.len();
        // Preserve backgrounds on otherwise empty trailing cells. They are
        // presentation content, excluded from the original searchable row.
        if !wraps {
            let styled_end = styles
                .iter()
                .filter(|r| r.style.background.is_some() || r.style.flags & 8 != 0)
                .map(|r| r.columns.end)
                .max()
                .unwrap_or(end_column);
            while end_column < styled_end {
                self.append(" ", style_at(styles, end_column, &mut style_index));
                end_column += 1;
            }
        }
        let first_map = self.column_maps.len();
        let mut byte = 0;
        while byte < columns.len() {
            let step = columns
                .get(byte + 1)
                .copied()
                .unwrap_or(columns[byte])
                .saturating_sub(columns[byte])
                .min(1);
            let mut end = byte + 1;
            while end < columns.len() && columns[end] == columns[byte] + (end - byte) as u32 * step
            {
                end += 1;
            }
            self.column_maps.push(ColumnMap {
                start: byte,
                end,
                column: columns[byte],
                step,
            });
            byte = end;
        }
        self.source_rows.push(SourceRow {
            line: self.lines.len(),
            start,
            end: source_end,
            maps: first_map..self.column_maps.len(),
            wraps,
        });
        if !wraps {
            if hang != 0 {
                self.line_hangs.resize(self.lines.len(), 0);
                self.line_hangs.push(hang);
            }
            self.lines.push(self.line_start..self.text.len());
            self.fills.push(fill);
            self.scales.push(line_scale(scale));
            self.line_start = self.text.len();
        }
        Ok(())
    }
    fn append(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.extend_from_slice(text.as_bytes());
        if let Some(run) = self.runs.last_mut() {
            if run.end == start && run.style == style {
                run.end = self.text.len();
                return;
            }
        }
        self.runs.push(Run {
            end: self.text.len(),
            style,
        });
    }
    pub fn finish(mut self) -> Arc<StyledDocument> {
        if self.source_rows.last().is_some_and(|r| r.wraps) {
            self.lines.push(self.line_start..self.text.len());
            self.fills.push(None);
            self.scales.push(1.0);
        }
        Arc::new(StyledDocument {
            text: self.text.snapshot(),
            lines: self.lines,
            runs: self.runs,
            source_rows: self.source_rows,
            column_maps: self.column_maps,
            fills: self.fills,
            scales: self.scales,
            feet: self.feet,
            line_hangs: self.line_hangs,
            hangs: self.hangs,
            figures: self.figures,
            source_origin: self.source_origin,
        })
    }
}
fn style_at(runs: &[ColumnStyleRun], column: u32, index: &mut usize) -> Style {
    while *index < runs.len() && runs[*index].columns.end <= column {
        *index += 1;
    }
    runs.get(*index)
        .filter(|r| r.columns.contains(&column))
        .map_or(Style::default(), |r| r.style)
}
pub struct StyledDocument {
    text: ChunkedSnapshot<u8>,
    lines: Vec<Range<usize>>,
    runs: Vec<Run>,
    source_rows: Vec<SourceRow>,
    column_maps: Vec<ColumnMap>,
    fills: Vec<Option<Style>>,
    /// Each line's size, as a multiple of the text size.
    scales: Vec<f32>,
    /// See `DocumentBuilder::feet`.
    feet: Vec<(usize, Foot)>,
    /// See `DocumentBuilder::line_hangs`.
    line_hangs: Vec<u32>,
    hangs: Vec<Hang>,
    /// See `DocumentBuilder::figures`.
    figures: Vec<(usize, Arc<Figure>)>,
    source_origin: usize,
}
impl StyledDocument {
    /// The hang numbered `hang`, one more than its index; zero is none.
    fn hang(&self, hang: u32) -> Option<&Hang> {
        self.hangs.get((hang as usize).checked_sub(1)?)
    }
    /// Parse terminal output (SGR styles, carriage-return overwrite, erase and
    /// relative cursor motion; see `crate::ansi`) into a width-independent
    /// document; `layout` wraps it for display. Output past `max_lines` lines
    /// is dropped.
    pub fn from_ansi(
        bytes: &[u8],
        max_bytes: usize,
        max_lines: usize,
    ) -> Result<Arc<Self>, String> {
        crate::ansi::parse(bytes, max_bytes, max_lines)
    }
    pub fn source_byte_offset(&self, row: usize, column: u32) -> Option<usize> {
        let position = self.source_position(row, column)?;
        Some(self.lines[position.line].start + position.byte)
    }
    fn text(&self, range: Range<usize>) -> String {
        let mut bytes = vec![0; range.len()];
        self.text.copy_range_to(range.start, &mut bytes);
        String::from_utf8(bytes).expect("document contains validated UTF-8")
    }
    pub fn source_row(&self, row: usize) -> Option<TextRow> {
        let source = self.source_rows.get(row.checked_sub(self.source_origin)?)?;
        let text = self.text(source.start..source.end);
        let mut columns = Vec::with_capacity(text.len());
        for run in &self.column_maps[source.maps.clone()] {
            columns.extend(
                (run.start..run.end).map(|byte| run.column + (byte - run.start) as u32 * run.step),
            );
        }
        Some(TextRow {
            text,
            columns,
            wraps_to_next: source.wraps,
        })
    }
    pub fn source_position(&self, row: usize, column: u32) -> Option<Position> {
        let source = self.source_rows.get(row.checked_sub(self.source_origin)?)?;
        let text = self.text(source.start..source.end);
        let maps = &self.column_maps[source.maps.clone()];
        let mut byte = text.len();
        for (offset, grapheme) in text.grapheme_indices(true) {
            let map = &maps[maps.partition_point(|run| run.end <= offset)];
            let x = map.column + (offset - map.start) as u32 * map.step;
            let width = UnicodeWidthStr::width(grapheme).max(1) as u32;
            if column < x + width {
                byte = offset;
                break;
            }
        }
        Some(Position {
            line: source.line,
            byte: source.start + byte - self.lines[source.line].start,
        })
    }
    /// Unstyled text, one logical line per `\n` (a `\r` before it is dropped).
    /// Escape sequences stay literal text. A final line break ends the last
    /// line rather than starting another.
    pub fn from_text(text: &str) -> Arc<Self> {
        let text = text
            .strip_suffix('\n')
            .map_or(text, |text| text.strip_suffix('\r').unwrap_or(text));
        let mut builder = DocumentBuilder::default();
        let mut columns = Vec::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            columns.clear();
            let mut x = 0;
            for grapheme in line.graphemes(true) {
                columns.extend(std::iter::repeat_n(x, grapheme.len()));
                x += UnicodeWidthStr::width(grapheme).max(1) as u32;
            }
            builder
                .push_row(line, &columns, false, &[])
                .expect("plain rows are ordered and unstyled");
        }
        builder.finish()
    }
    /// Layout for plain text: lines up to `max_columns` cells wide never
    /// wrap, so the page scrolls sideways; longer lines wrap at that width.
    /// Copy-mode search reads it on the UI thread, within the same frame.
    pub(crate) fn text_layout(
        self: &Arc<Self>,
        max_columns: usize,
        cancel: &Cancellation,
    ) -> Result<Arc<DocumentLayout>, String> {
        let mut widest = 1;
        for range in &self.lines {
            if cancel.is_cancelled() {
                return Err("preview cancelled".into());
            }
            let width = self
                .text(range.clone())
                .graphemes(true)
                .map(|grapheme| UnicodeWidthStr::width(grapheme).max(1))
                .sum::<usize>();
            widest = widest.max(width.min(max_columns));
        }
        let mut layout = self.build_layout(widest, USUAL_CELL, cancel)?;
        layout.synchronous_search = true;
        Ok(Arc::new(layout))
    }
    pub fn layout(
        self: &Arc<Self>,
        columns: usize,
        cancel: &Cancellation,
    ) -> Result<Arc<DocumentLayout>, String> {
        self.layout_for(columns, USUAL_CELL, cancel)
    }
    /// `layout` for cells `cell` points large, its height that of a row: a
    /// figure takes the rows it needs of those.
    pub fn layout_for(
        self: &Arc<Self>,
        columns: usize,
        cell: egui::Vec2,
        cancel: &Cancellation,
    ) -> Result<Arc<DocumentLayout>, String> {
        self.build_layout(columns, cell, cancel).map(Arc::new)
    }
    fn build_layout(
        self: &Arc<Self>,
        columns: usize,
        cell: egui::Vec2,
        cancel: &Cancellation,
    ) -> Result<DocumentLayout, String> {
        if columns == 0 {
            return Err("Invalid document width".into());
        }
        let mut figures = Vec::with_capacity(self.figures.len());
        let mut next_figure = self.figures.iter().peekable();
        let mut next_foot = self.feet.iter().peekable();
        let mut rows = Vec::new();
        let mut line_rows = Vec::with_capacity(self.lines.len());
        let mut scaled = false;
        for (line, range) in self.lines.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err("preview cancelled".into());
            }
            line_rows.push(rows.len());
            let text = self.text(range.clone());
            let mut start = range.start;
            let mut width = 0;
            // A line drawn larger wraps sooner: its cells are wider.
            let scale = self.scales.get(line).copied().unwrap_or(1.0);
            scaled |= scale != 1.0;
            let columns = scaled_columns(columns, scale);
            let hang_id = self.line_hangs.get(line).copied().unwrap_or(0);
            let words = self.hang(hang_id).is_some_and(|hang| hang.words);
            // The hang of the rows after the first, where there is room.
            let hang_width = self.hang(hang_id).map_or(0, |hang| hang.cells.len());
            let (hang_id, hang_width) = if hang_width + HANG_TEXT_ROOM <= columns {
                (hang_id, hang_width)
            } else {
                (0, 0)
            };
            // The row being filled: its hang, and where it can break after
            // a space, as the byte and the width up to it.
            let mut hang = 0;
            let mut space: Option<(usize, usize)> = None;
            let mut base = 0;
            let mut graphemes = text.grapheme_indices(true);
            while let Some((offset, grapheme)) = graphemes.next() {
                let byte = base + offset;
                if byte % 4096 == 0 && cancel.is_cancelled() {
                    return Err("preview cancelled".into());
                }
                let cells = UnicodeWidthStr::width(grapheme).max(1);
                let mut w = cells.min(columns - if hang == 0 { 0 } else { hang_width });
                if width + w > columns {
                    let (end, row_width) = space.take().unwrap_or((byte, width));
                    rows.push(LayoutRow {
                        start,
                        end: range.start + end,
                        width: row_width,
                        wraps: true,
                        fill: None,
                        scale,
                        hang,
                        blank: false,
                        foot: Foot::default(),
                    });
                    start = range.start + end;
                    hang = hang_id;
                    width = hang_width;
                    if end != byte {
                        // The word broken off starts the next row.
                        base = end;
                        graphemes = text[end..].grapheme_indices(true);
                        continue;
                    }
                    w = cells.min(columns - hang_width);
                }
                width += w;
                if words && grapheme == " " {
                    space = Some((byte + 1, width));
                }
            }
            rows.push(LayoutRow {
                start,
                end: range.end,
                width,
                wraps: false,
                fill: self.fills.get(line).copied().flatten(),
                scale,
                hang,
                blank: false,
                foot: Foot::default(),
            });
            if let Some((_, figure)) = next_figure.next_if(|(at, _)| *at == line) {
                let first = line_rows[line];
                let room = columns - hang_width;
                let wanted = figure.rows(room as f32 * cell.x, cell.y);
                // The line goes on for as many rows as the figure needs.
                while rows.len() - first < wanted {
                    rows.last_mut().expect("the line has a row").wraps = true;
                    rows.push(LayoutRow {
                        start: range.end,
                        end: range.end,
                        width: hang_width,
                        wraps: false,
                        fill: None,
                        scale,
                        hang: hang_id,
                        blank: true,
                        foot: Foot::default(),
                    });
                }
                figures.push(PlacedFigure {
                    figure: figure.clone(),
                    rows: first..rows.len(),
                    columns: hang_width..columns,
                });
            }
            if let Some((_, foot)) = next_foot.next_if(|(at, _)| *at == line) {
                rows.last_mut().expect("the line has a row").foot = *foot;
                scaled |= foot.space != 0.0;
            }
        }
        static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Ok(DocumentLayout {
            document: self.clone(),
            columns,
            cell,
            rows,
            line_rows,
            figures,
            scaled,
            revision: REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            synchronous_search: false,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Item<T: Copy> {
    offset: usize,
    len: usize,
    payload: T,
}
/// Search candidates reference the same text chunks as the preview document.
pub struct DocumentItemStore<T: Copy> {
    document: Arc<StyledDocument>,
    items: ChunkedStorage<Item<T>>,
    version: u64,
}
pub struct DocumentItems<T: Copy> {
    document: Arc<StyledDocument>,
    items: ChunkedSnapshot<Item<T>>,
    len: usize,
    version: u64,
}
impl<T: Copy + Default> DocumentItemStore<T> {
    pub fn new(document: Arc<StyledDocument>) -> Self {
        Self {
            document,
            items: ChunkedStorage::new(64 * 1024),
            version: 0,
        }
    }
    pub fn add(&mut self, offset: usize, len: usize, payload: T) -> Result<(), String> {
        let total = self.document.lines.last().map_or(0, |line| line.end);
        if offset > total || len > total - offset {
            return Err("Invalid document item range".into());
        }
        self.items.push(Item {
            offset,
            len,
            payload,
        });
        Ok(())
    }
    pub fn snapshot(&mut self) -> Arc<DocumentItems<T>> {
        self.version += 1;
        Arc::new(DocumentItems {
            document: self.document.clone(),
            items: self.items.snapshot(),
            len: self.items.len(),
            version: self.version,
        })
    }
}
impl<T: Copy> DocumentItems<T> {
    pub fn payload(&self, index: usize) -> &T {
        &self.items[index].payload
    }
}
impl<T: Copy> crate::ItemsSource for DocumentItems<T> {
    type Item = T;
    fn version(&self) -> u64 {
        self.version
    }
    fn len(&self) -> usize {
        self.len
    }
    fn is_empty(&self) -> bool {
        self.len == 0
    }
    fn get_string<'a>(
        &'a self,
        index: usize,
        stack: &'a mut [u8],
        heap: &'a mut Vec<u8>,
    ) -> &'a [u8] {
        let item = &self.items[index];
        self.document
            .text
            .get_range(item.offset, item.len, stack, heap)
    }
    fn get_string_lossy(&self, index: usize, heap: &mut Vec<u8>) -> String {
        let mut stack = [0; 4096];
        String::from_utf8_lossy(self.get_string(index, &mut stack, heap)).into_owned()
    }
    fn item(&self, index: usize) -> Option<T> {
        (index < self.len).then(|| *self.payload(index))
    }
}
struct LayoutRow {
    start: usize,
    end: usize,
    /// The cells used, the hang's among them.
    width: usize,
    /// What the row starts with before its text; see `StyledDocument::hang`.
    hang: u32,
    wraps: bool,
    /// Style of the padding after the line's text (final row only).
    fill: Option<Style>,
    /// The row's size, as a multiple of the text size.
    scale: f32,
    /// A row a figure's line goes on for, past its text.
    blank: bool,
    /// What is under the row's text, which makes the row taller.
    foot: Foot,
}
/// Where a layout has a figure: its line's rows, and the columns past the
/// line's hang.
struct PlacedFigure {
    figure: Arc<Figure>,
    rows: Range<usize>,
    columns: Range<usize>,
}
pub struct DocumentLayout {
    document: Arc<StyledDocument>,
    columns: usize,
    /// The cell its figures were given their rows for.
    cell: egui::Vec2,
    rows: Vec<LayoutRow>,
    line_rows: Vec<usize>,
    /// From the top down.
    figures: Vec<PlacedFigure>,
    /// Whether any row is taller than a row of text.
    scaled: bool,
    revision: u64,
    /// Set for plain-text layouts; see `StyledDocument::text_layout`.
    synchronous_search: bool,
}
impl DocumentLayout {
    pub fn columns(&self) -> usize {
        self.columns
    }
    pub fn total_rows(&self) -> usize {
        self.rows.len()
    }
    /// First row of a `rows`-tall viewport, clamped to the last full page.
    pub(crate) fn first_row(&self, requested: usize, rows: usize) -> usize {
        requested.min(self.last_page_top(rows))
    }
    /// The first row of the last page of a pane `rows` rows tall at the text
    /// size: with larger rows on it, it holds fewer than `rows`.
    pub fn last_page_top(&self, rows: usize) -> usize {
        if !self.scaled {
            return self.rows.len().saturating_sub(rows);
        }
        last_page_top(|y| self.scale_of(y) + self.space_of(y), self.rows.len() as u64, rows) as usize
    }
    /// How many rows from `top` are wholly in view in a pane `rows` rows tall
    /// at the text size; see `rows_in_view`.
    pub fn rows_in_view(&self, top: usize, rows: usize) -> usize {
        if !self.scaled {
            return rows.max(1);
        }
        rows_in_view(|y| self.scale_of(y) + self.space_of(y), self.rows.len() as u64, top as u64, rows)
    }
    /// The figures of rows `rows`, wholly or in part.
    fn figures_in(&self, rows: Range<usize>) -> &[PlacedFigure] {
        let first = self.figures.partition_point(|figure| figure.rows.end <= rows.start);
        let end = self.figures.partition_point(|figure| figure.rows.start < rows.end);
        &self.figures[first..end.max(first)]
    }
    /// What `row` starts with before its text.
    fn hang_cells(&self, row: &LayoutRow) -> &[(String, Style)] {
        self.document
            .hang(row.hang)
            .map_or(&[], |hang| hang.cells.as_slice())
    }
    fn hang_width(&self, row: &LayoutRow) -> usize {
        self.hang_cells(row).len()
    }
    fn scale_of(&self, row: u64) -> f32 {
        self.rows.get(row as usize).map_or(1.0, |row| row.scale)
    }
    fn space_of(&self, row: u64) -> f32 {
        self.rows.get(row as usize).map_or(0.0, |row| row.foot.space)
    }
    /// The cells row `y` holds: fewer than the layout's where it is larger.
    fn row_columns(&self, y: usize) -> usize {
        self.rows
            .get(y)
            .map_or(self.columns, |row| scaled_columns(self.columns, row.scale))
    }
    /// Where `cell` is in `other`, the same document laid out for another
    /// width: on the row that has what is there, or as far down a figure.
    pub(crate) fn cell_in(&self, cell: CellPosition, other: &DocumentLayout) -> CellPosition {
        let y = (cell.y as usize).min(self.rows.len().saturating_sub(1));
        let Some(row) = self.rows.get(y) else {
            return cell;
        };
        if let Some(at) = self.figures.iter().position(|figure| figure.rows.contains(&y))
            && let Some(there) = other.figures.get(at)
        {
            let (from, to) = (&self.figures[at].rows, &there.rows);
            let down = (y - from.start) * to.len() / from.len().max(1);
            return CellPosition {
                x: cell.x,
                y: (to.start + down) as u64,
            };
        }
        let line = self.line_rows.partition_point(|&first| first <= y) - 1;
        // The row's start, exactly, and how far along it, a byte to a cell.
        let hang = self.hang_width(row);
        let along = (cell.x as usize).saturating_sub(hang);
        let byte = (row.start + along).min(row.end) - self.document.lines[line].start;
        let there = other.cell(Position { line, byte }).unwrap_or(cell);
        CellPosition {
            x: if (cell.x as usize) < hang {
                cell.x
            } else {
                there.x
            },
            y: there.y,
        }
    }
    pub fn cell(&self, position: Position) -> Option<CellPosition> {
        let line = self.document.lines.get(position.line)?;
        let absolute = line.start + position.byte.min(line.len());
        let first = self.line_rows[position.line];
        let end = self
            .line_rows
            .get(position.line + 1)
            .copied()
            .unwrap_or(self.rows.len());
        let y = first
            + self.rows[first..end]
                .partition_point(|r| !r.blank && r.start <= absolute)
                .saturating_sub(1);
        let row = &self.rows[y];
        let text = self.document.text(row.start..row.end);
        let mut boundary = (absolute - row.start).min(text.len());
        while !text.is_char_boundary(boundary) {
            boundary -= 1;
        }
        let width = self.hang_width(row) + UnicodeWidthStr::width(&text[..boundary]);
        Some(CellPosition {
            x: width.min(self.columns - 1) as u32,
            y: y as u64,
        })
    }
    fn row(&self, y: usize) -> Option<DocumentRow> {
        let row = self.rows.get(y)?;
        let mut text = self.document.text(row.start..row.end);
        let mut offsets = Vec::new();
        let mut widths = vec![0; self.columns];
        // The hang's cells are in the row but not in its text.
        let mut x = self.hang_width(row);
        widths[..x].fill(1);
        for grapheme in text.graphemes(true) {
            let width = UnicodeWidthStr::width(grapheme)
                .max(1)
                .min(self.columns - x);
            offsets.extend(std::iter::repeat_n(x as u32, grapheme.len()));
            widths[x] = width as u8;
            x += width;
        }
        while x < self.columns {
            text.push(' ');
            offsets.push(x as u32);
            widths[x] = 1;
            x += 1;
        }
        Some(DocumentRow {
            text: TextRow {
                text,
                columns: offsets,
                wraps_to_next: row.wraps,
            },
            widths,
        })
    }
    pub(crate) fn grid(
        &self,
        first: usize,
        count: usize,
        foreground: egui::Color32,
        background: egui::Color32,
        highlight: Option<(CellPosition, CellPosition, egui::Color32)>,
    ) -> Preview {
        let mut cells = Vec::with_capacity(count.saturating_mul(self.columns));
        for y in first..first.saturating_add(count).min(self.rows.len()) {
            let row = &self.rows[y];
            let text = self.document.text(row.start..row.end);
            let mut run_index = self.document.runs.partition_point(|r| r.end <= row.start);
            let mut x = 0;
            for (text, style) in self.hang_cells(row) {
                let mut cell = styled_cell(*style, text, foreground, background);
                cell.scale = row.scale;
                cell.foot = row.foot;
                apply_highlight(&mut cell, x, y, highlight);
                cells.push(cell);
                x += 1;
            }
            for (byte, grapheme) in text.grapheme_indices(true) {
                let absolute = row.start + byte;
                while run_index < self.document.runs.len()
                    && self.document.runs[run_index].end <= absolute
                {
                    run_index += 1;
                }
                let style = self
                    .document
                    .runs
                    .get(run_index)
                    .map_or(Style::default(), |r| r.style);
                let width = UnicodeWidthStr::width(grapheme)
                    .max(1)
                    .min(self.columns.saturating_sub(x));
                for spacer in 0..width {
                    let mut cell = styled_cell(
                        style,
                        if spacer == 0 { grapheme } else { "" },
                        foreground,
                        background,
                    );
                    cell.scale = row.scale;
                    cell.foot = row.foot;
                    apply_highlight(&mut cell, x + spacer, y, highlight);
                    cells.push(cell);
                }
                x += width;
            }
            let fill = row.fill.unwrap_or_default();
            while x < self.columns {
                let mut cell = styled_cell(fill, " ", foreground, background);
                cell.scale = row.scale;
                cell.foot = row.foot;
                apply_highlight(&mut cell, x, y, highlight);
                cells.push(cell);
                x += 1;
            }
        }
        let last = first.saturating_add(count).min(self.rows.len()).max(first);
        let starts = (first..last)
            .map(|y| {
                self.line_rows
                    .binary_search(&y)
                    .ok()
                    .map(|line| line as u64)
            })
            .collect();
        let figures = self.figures_in(first..last).iter().map(|placed| GridFigure {
            figure: placed.figure.clone(),
            row: placed.rows.start as isize - first as isize,
            rows: placed.rows.len(),
            column: placed.columns.start as isize,
            columns: placed.columns.len(),
            tint: None,
            outline: None,
        });
        Preview::Grid {
            columns: self.columns,
            cells,
            figures: figures.collect(),
            total_rows: self.rows.len(),
            lines: Some(crate::preview::GridLines {
                starts,
                total: self.line_rows.len() as u64,
            }),
        }
    }
}
fn styled_cell(style: Style, text: &str, fg: egui::Color32, bg: egui::Color32) -> PreviewCell {
    PreviewCell {
        text: text.into(),
        foreground: style.foreground.unwrap_or(fg),
        background: style.background.unwrap_or(bg),
        underline_color: style.underline_color.or(style.foreground).unwrap_or(fg),
        bold: style.flags & 1 != 0,
        italic: style.flags & 2 != 0,
        strikethrough: style.flags & 4 != 0,
        inverse: style.flags & 8 != 0,
        invisible: style.flags & 16 != 0,
        faint: style.flags & 32 != 0,
        underline: style.underline,
        scale: 1.0,
        foot: Foot::default(),
    }
}
fn apply_highlight(
    cell: &mut PreviewCell,
    x: usize,
    y: usize,
    highlight: Option<(CellPosition, CellPosition, egui::Color32)>,
) {
    if let Some((start, end, color)) = highlight {
        let point = (y as u64, x as u32);
        if point >= (start.y, start.x) && point <= (end.y, end.x) {
            if cell.inverse {
                cell.foreground = color;
            } else {
                cell.background = color;
            }
        }
    }
}
impl CopyDocument for DocumentLayout {
    fn metadata(&self) -> Result<DocumentMetadata, String> {
        Ok(DocumentMetadata {
            revision: self.revision,
            total_rows: self.rows.len() as u64,
            columns: self.columns as u32,
        })
    }
    fn text_row(&self, row: u64) -> Result<Option<DocumentRow>, String> {
        Ok(self.row(row as usize))
    }
    fn step_row(&self, row: u64) -> Result<Option<DocumentRow>, String> {
        let mut read = self.row(row as usize);
        // Going past a figure in one step would turn a page by as much as
        // the figure is tall.
        if let Some(read) = &mut read
            && self.on_figure(row)
        {
            read.text.wraps_to_next = false;
        }
        Ok(read)
    }
    fn on_figure(&self, row: u64) -> bool {
        !self.figures_in(row as usize..row as usize + 1).is_empty()
    }
    fn line_number(&self, row: u64) -> Option<u64> {
        if row >= self.rows.len() as u64 {
            return None;
        }
        let line = self.line_rows.partition_point(|&first| first as u64 <= row);
        Some(line.checked_sub(1)? as u64)
    }
    fn search_synchronously(&self) -> bool {
        self.synchronous_search
    }
    fn row_scale(&self, row: u64) -> f32 {
        self.scale_of(row)
    }
    fn row_space(&self, row: u64) -> f32 {
        self.space_of(row)
    }
    fn scaled(&self) -> bool {
        self.scaled
    }
    fn resolve_cell(
        &self,
        mut cell: CellPosition,
        snap_right: bool,
    ) -> Result<CellPosition, String> {
        let row = self
            .row(cell.y as usize)
            .ok_or("Document row unavailable")?;
        // A larger row holds fewer cells; the rest of it is out of view.
        let mut x = (cell.x as usize).min(self.row_columns(cell.y as usize) - 1);
        while x > 0 && row.widths[x] == 0 {
            x -= 1;
        }
        cell.x = (x + if snap_right {
            row.widths[x].saturating_sub(1) as usize
        } else {
            0
        }) as u32;
        Ok(cell)
    }
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        let (a, b) = (selection.range.start, selection.range.end);
        let (start, end) = if (a.y, a.x) <= (b.y, b.x) {
            (a, b)
        } else {
            (b, a)
        };
        if end.y as usize >= self.rows.len()
            || start.x as usize >= self.columns
            || end.x as usize >= self.columns
        {
            return Err("Invalid document selection".into());
        }
        let mut result = String::new();
        // A figure is copied as its source, once, however many of its rows
        // are selected and whatever part of them.
        let figures = if selection.rectangle {
            &[][..]
        } else {
            self.figures_in(start.y as usize..end.y as usize + 1)
        };
        for y in start.y..=end.y {
            if let Some(placed) = figures.iter().find(|f| f.rows.contains(&(y as usize))) {
                if y == start.y || y as usize == placed.rows.start {
                    result.push_str(placed.figure.source().trim_end());
                }
                if y < end.y && y as usize + 1 == placed.rows.end {
                    result.push('\n');
                }
                continue;
            }
            let layout_row = &self.rows[y as usize];
            let row = self.row(y as usize).unwrap();
            let left = if selection.linewise {
                0
            } else if selection.rectangle {
                a.x.min(b.x)
            } else if y == start.y {
                start.x
            } else {
                0
            };
            let right = if selection.linewise {
                self.columns as u32 - 1
            } else if selection.rectangle {
                a.x.max(b.x)
            } else if y == end.y {
                end.x
            } else {
                self.columns as u32 - 1
            };
            let mut part = String::new();
            for (byte, grapheme) in row.text.text.grapheme_indices(true) {
                let x = row.text.columns[byte];
                let width = row.widths[x as usize] as u32;
                if x <= right
                    && x + width > left
                    && (selection.rectangle || !layout_row.wraps || (x as usize) < layout_row.width)
                {
                    part.push_str(grapheme);
                }
            }
            if selection.trim && (!layout_row.wraps || y == end.y || selection.rectangle) {
                part.truncate(part.trim_end_matches(' ').len());
            }
            result.push_str(&part);
            if y < end.y && (selection.rectangle || !layout_row.wraps) {
                result.push('\n');
            }
        }
        if selection.linewise {
            result.push('\n');
        }
        Ok(result)
    }
    fn viewport(
        &self,
        first_row: u64,
        rows: usize,
        appearance: &Appearance,
    ) -> Result<Preview, String> {
        Ok(self.grid(
            first_row as usize,
            rows,
            appearance.palette.text,
            appearance.palette.background,
            None,
        ))
    }
}
struct SelectedDocument {
    layout: Arc<DocumentLayout>,
    highlight: Option<(CellPosition, CellPosition, egui::Color32)>,
}
impl CopyDocument for SelectedDocument {
    fn metadata(&self) -> Result<DocumentMetadata, String> {
        self.layout.metadata()
    }
    fn text_row(&self, row: u64) -> Result<Option<DocumentRow>, String> {
        self.layout.text_row(row)
    }
    fn step_row(&self, row: u64) -> Result<Option<DocumentRow>, String> {
        self.layout.step_row(row)
    }
    fn on_figure(&self, row: u64) -> bool {
        self.layout.on_figure(row)
    }
    fn resolve_cell(&self, cell: CellPosition, right: bool) -> Result<CellPosition, String> {
        self.layout.resolve_cell(cell, right)
    }
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        self.layout.selection_text(selection)
    }
    fn viewport(
        &self,
        first_row: u64,
        rows: usize,
        appearance: &Appearance,
    ) -> Result<Preview, String> {
        Ok(self.layout.grid(
            first_row as usize,
            rows,
            appearance.palette.text,
            appearance.palette.background,
            self.highlight,
        ))
    }
    fn anchor(&self) -> Option<CellPosition> {
        self.highlight.map(|(start, _, _)| start)
    }
    fn line_number(&self, row: u64) -> Option<u64> {
        self.layout.line_number(row)
    }
    fn row_scale(&self, row: u64) -> f32 {
        self.layout.scale_of(row)
    }
    fn row_space(&self, row: u64) -> f32 {
        self.layout.space_of(row)
    }
    fn scaled(&self) -> bool {
        self.layout.scaled
    }
}
type Resolver<T> = dyn Fn(&crate::Selection<T>) -> Result<(Arc<StyledDocument>, Option<DocumentRange>), String>
    + Send
    + Sync;
#[cfg(test)]
mod figure_tests {
    use super::*;
    use crate::copy_mode::CellRange;

    struct Blank;
    impl crate::figure::Drawing for Blank {
        fn draw(&self, size: [usize; 2]) -> Result<Vec<u8>, String> {
            Ok([255, 0, 0, 255].repeat(size[0] * size[1]))
        }
    }
    /// "one", a figure 200 by 90 points with a bar before it, and "two", in
    /// cells of 10 by 20.
    fn layout(columns: usize) -> Arc<DocumentLayout> {
        let mut builder = DocumentBuilder::default();
        builder.push_row("one", &[0, 1, 2], false, &[]).unwrap();
        let figure = Figure::new(egui::vec2(200.0, 90.0), "a map", "<svg/>\n", Blank);
        let format = LineFormat {
            word_wrap: true,
            hang: vec![("| ".into(), Style::default())],
            ..Default::default()
        };
        let text = "| a map";
        let columns_of: Vec<u32> = (0..text.len() as u32).collect();
        builder.push_figure(text, &columns_of, &[], &format, figure).unwrap();
        builder.push_row("two", &[0, 1, 2], false, &[]).unwrap();
        let cell = egui::vec2(10.0, 20.0);
        builder.finish().layout_for(columns, cell, &Cancellation::never()).unwrap()
    }
    fn copied(layout: &DocumentLayout, from: (u32, u64), to: (u32, u64)) -> String {
        let at = |(x, y)| CellPosition { x, y };
        let selection = CopySelection {
            range: CellRange { start: at(from), end: at(to) },
            rectangle: false,
            linewise: false,
            trim: true,
        };
        layout.selection_text(&selection).unwrap()
    }

    #[test]
    fn a_figure_takes_the_rows_it_is_tall_and_fewer_where_it_is_narrower() {
        // 90 points of rows of 20 are five; half as wide, three.
        assert_eq!(layout(40).total_rows(), 7);
        assert_eq!(layout(12).total_rows(), 5);
        let wide = layout(40);
        // It is one line, which its rows go on.
        let numbers: Vec<_> = (0..7).map(|row| wide.line_number(row).unwrap()).collect();
        assert_eq!(numbers, [0, 1, 1, 1, 1, 1, 2]);
        let wraps = |row| wide.text_row(row).unwrap().unwrap().text.wraps_to_next;
        assert_eq!([1, 4, 5].map(wraps), [true, true, false]);
        // A picker's preview is one with a range marked.
        let marked = SelectedDocument { layout: wide.clone(), highlight: None };
        for document in [&*wide as &dyn CopyDocument, &marked] {
            let on: Vec<_> = (0..8).filter(|&row| document.on_figure(row)).collect();
            assert_eq!(on, [1, 2, 3, 4, 5]);
        }
        // Its text is found where it is, on the first of them.
        let found = wide.cell(Position { line: 1, byte: 7 }).unwrap();
        assert_eq!((found.x, found.y), (7, 1));
    }

    /// `j` and `k` go through it a row at a time, and past a line of text
    /// that wraps in one step.
    #[test]
    fn the_cursor_steps_through_a_figure() {
        let ctx = egui::Context::default();
        let mut copy = crate::preview_copy::PreviewCopyMode::host(layout(40), 0, 7).unwrap();
        let mut typed = |key: egui::Key, times: usize| {
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            copy.input(&ctx, &vec![event; times], 7);
            (copy.mode.cursor.x, copy.mode.cursor.y)
        };
        assert_eq!(typed(egui::Key::J, 1).1, 1);
        assert_eq!(typed(egui::Key::J, 2).1, 3);
        assert_eq!(typed(egui::Key::J, 3), (0, 6));
        assert_eq!(typed(egui::Key::K, 1).1, 5);
        assert_eq!(typed(egui::Key::K, 5).1, 0);
    }

    #[test]
    fn a_page_that_starts_or_ends_in_a_figure_has_the_part_it_shows() {
        let layout = layout(40);
        let on = |first, rows| match layout.viewport(first, rows, &Appearance::default()).unwrap() {
            Preview::Grid { figures, .. } => figures.iter().map(|f| (f.row, f.rows, f.column, f.columns)).collect::<Vec<_>>(),
            _ => panic!("a document is a grid"),
        };
        assert_eq!(on(0, 3), [(1, 5, 2, 38)]);
        assert_eq!(on(4, 3), [(-3, 5, 2, 38)]);
        assert!(on(6, 1).is_empty() && on(0, 1).is_empty());
    }

    /// A place is on the same text in another layout, or as far down the
    /// figure.
    #[test]
    fn a_place_is_the_same_in_a_layout_of_another_width() {
        let (wide, narrow) = (layout(40), layout(12));
        let moved = |from: &DocumentLayout, to: &DocumentLayout, x, y| {
            let there = from.cell_in(CellPosition { x, y }, to);
            (there.x, there.y)
        };
        assert_eq!(moved(&wide, &narrow, 1, 0), (1, 0));
        assert_eq!(moved(&wide, &narrow, 2, 6), (2, 4));
        assert_eq!(moved(&narrow, &wide, 2, 4), (2, 6));
        assert_eq!(moved(&wide, &narrow, 0, 1), (0, 1));
        assert_eq!(moved(&wide, &narrow, 0, 5), (0, 3));
        // A line that wraps where it is narrower.
        let text = |columns| StyledDocument::from_text("a\nfour five six\n\nend").layout(columns, &Cancellation::never()).unwrap();
        let (wide, narrow) = (text(20), text(5));
        let (x, y) = moved(&wide, &narrow, 10, 1);
        assert_eq!((narrow.text_row(y).unwrap().unwrap().text.text.as_bytes()[x as usize], moved(&narrow, &wide, x, y)), (b's', (10, 1)));
        assert_eq!(moved(&wide, &narrow, 0, 3).1, narrow.total_rows() as u64 - 1);
    }

    #[test]
    fn a_figure_is_copied_as_its_source_once_from_any_part_of_it() {
        // As `yy` takes it, whole lines, too.
        let lines = CopySelection {
            range: CellRange { start: CellPosition { x: 0, y: 1 }, end: CellPosition { x: 39, y: 5 } },
            rectangle: false,
            linewise: true,
            trim: true,
        };
        assert_eq!(layout(40).selection_text(&lines).unwrap(), "<svg/>\n");
        let layout = layout(40);
        assert_eq!(copied(&layout, (0, 0), (2, 6)), "one\n<svg/>\ntwo");
        assert_eq!(copied(&layout, (5, 3), (9, 4)), "<svg/>");
        assert_eq!(copied(&layout, (5, 3), (2, 6)), "<svg/>\ntwo");
        assert_eq!(copied(&layout, (0, 0), (0, 2)), "one\n<svg/>");
    }
}
struct Published {
    key: (u64, usize),
    document: Arc<SelectedDocument>,
}
/// Resolve shared content and stable byte coordinates. One width-specific
/// layout is reused across selections. Copy documents retain that layout.
pub struct DocumentPreviewProvider<T> {
    resolve: Arc<Resolver<T>>,
    layout: Mutex<Option<Arc<DocumentLayout>>>,
    published: Mutex<Option<Published>>,
    highlight: egui::Color32,
}
impl<T> DocumentPreviewProvider<T> {
    pub fn new(
        resolve: impl Fn(
            &crate::Selection<T>,
        ) -> Result<(Arc<StyledDocument>, Option<DocumentRange>), String>
        + Send
        + Sync
        + 'static,
        highlight: egui::Color32,
    ) -> Self {
        Self {
            resolve: Arc::new(resolve),
            layout: Mutex::new(None),
            published: Mutex::new(None),
            highlight,
        }
    }
}
impl<T: Clone + Send + 'static> PreviewProvider<T> for DocumentPreviewProvider<T> {
    fn preview(&self, request: PreviewRequest<T>, cancel: Cancellation) -> Result<Preview, String> {
        self.preview_viewport(request, cancel).map(|p| p.document)
    }
    fn preview_viewport(
        &self,
        request: PreviewRequest<T>,
        cancel: Cancellation,
    ) -> Result<crate::preview::PreviewViewport, String> {
        let (document, range) = (self.resolve)(&request.selection)?;
        let cached = self
            .layout
            .lock()
            .map_err(|_| "Document layout poisoned")?
            .clone();
        let layout = if let Some(layout) = cached.filter(|l| {
            l.columns == request.columns as usize
                && l.cell == request.cell
                && Arc::ptr_eq(&l.document, &document)
        }) {
            layout
        } else {
            let layout = document.layout_for(request.columns as usize, request.cell, &cancel)?;
            *self.layout.lock().map_err(|_| "Document layout poisoned")? = Some(layout.clone());
            layout
        };
        let highlight = range.and_then(|r| {
            Some((
                layout.cell(r.start)?,
                layout.resolve_cell(layout.cell(r.end)?, true).ok()?,
                self.highlight,
            ))
        });
        let first = if request.initial_page {
            highlight.map_or(0, |(start, _, _)| {
                (start.y as usize).saturating_sub(request.rows as usize / 2)
            })
        } else {
            request.scroll_offset
        };
        let first = layout.first_row(first, request.rows as usize);
        if cancel.is_cancelled() {
            return Err("preview cancelled".into());
        }
        let preview = layout.grid(
            first,
            request.rows as usize,
            request.foreground,
            request.background,
            highlight,
        );
        *self
            .published
            .lock()
            .map_err(|_| "Document publication poisoned")? = Some(Published {
            key: (request.document_version, request.selection.index),
            document: Arc::new(SelectedDocument { layout, highlight }),
        });
        Ok(crate::preview::PreviewViewport {
            document: preview,
            first_row: first,
        })
    }
    fn copy_document(
        &self,
        version: u64,
        index: usize,
    ) -> Result<Option<Arc<dyn CopyDocument>>, String> {
        // Layout work never holds this short publication lock.
        Ok(self
            .published
            .lock()
            .map_err(|_| "Document publication poisoned")?
            .as_ref()
            .filter(|p| p.key == (version, index))
            .map(|p| p.document.clone() as Arc<dyn CopyDocument>))
    }
    fn page_step(&self, rows: usize) -> usize {
        (rows / 2).max(1)
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn plain_text_scrolls_sideways_keeps_escapes_and_searches_in_frame() {
        let cancel = Cancellation::test();
        let document = StyledDocument::from_text("a猫b\r\n\x1b[31m\n");
        let layout = document.text_layout(4096, &cancel).unwrap();
        // A final line break adds no line; the widest line sets the width.
        assert_eq!(layout.total_rows(), 2);
        assert_eq!(layout.columns(), 5);
        let row = layout.text_row(0).unwrap().unwrap();
        assert_eq!(row.text.text.trim_end(), "a猫b");
        assert_eq!(&row.widths[..4], &[1, 2, 0, 1]);
        // Escape sequences are text, not styles.
        let row = layout.text_row(1).unwrap().unwrap();
        assert!(row.text.text.starts_with("\x1b[31m"));
        assert!(layout.search_synchronously());
        assert!(!document.layout(4, &cancel).unwrap().search_synchronously());

        // Lines wider than the limit wrap at it and share one number.
        let layout = StyledDocument::from_text("abcdef\nxy")
            .text_layout(4, &cancel)
            .unwrap();
        assert_eq!(layout.columns(), 4);
        assert_eq!(layout.total_rows(), 3);
        assert_eq!(
            (0..3)
                .map(|row| layout.line_number(row))
                .collect::<Vec<_>>(),
            [Some(0), Some(0), Some(1)]
        );
        let Preview::Grid { lines, .. } =
            layout.grid(0, 3, egui::Color32::WHITE, egui::Color32::BLACK, None)
        else {
            panic!("layouts page as grids");
        };
        assert_eq!(lines.unwrap().starts, [Some(0), None, Some(1)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn push(builder: &mut DocumentBuilder, text: &str, wraps: bool, style: Style) {
        let mut columns = Vec::new();
        let mut x = 0;
        for grapheme in text.graphemes(true) {
            columns.extend(std::iter::repeat_n(x, grapheme.len()));
            x += UnicodeWidthStr::width(grapheme).max(1) as u32;
        }
        builder
            .push_row(
                text,
                &columns,
                wraps,
                &[ColumnStyleRun {
                    columns: 0..x,
                    style,
                }],
            )
            .unwrap();
    }
    /// A document of ASCII lines, each drawn at its size.
    fn sized(lines: &[(&str, f32)]) -> Arc<StyledDocument> {
        let mut builder = DocumentBuilder::default();
        for (text, scale) in lines {
            let columns: Vec<u32> = (0..text.len() as u32).collect();
            builder
                .push_row_scaled(text, &columns, false, &[], None, *scale)
                .unwrap();
        }
        builder.finish()
    }
    #[test]
    fn larger_lines_wrap_sooner_and_leave_fewer_rows_in_view() {
        let document = sized(&[
            ("abcdefgh", 2.0),
            ("body", 1.0),
            ("more", 1.0),
            ("h2", 1.5),
            ("end", 1.0),
        ]);
        let layout = document.layout(8, &Cancellation::test()).unwrap();
        // Twice the size, the heading holds four cells a row: it takes two.
        assert_eq!(layout.total_rows(), 6);
        let scales: Vec<f32> = (0..6).map(|row| layout.row_scale(row)).collect();
        assert_eq!(scales, [2.0, 2.0, 1.0, 1.0, 1.5, 1.0]);
        assert!(layout.scaled());
        let row = layout.text_row(0).unwrap().unwrap();
        assert_eq!(row.text.text.trim_end(), "abcd");
        assert!(row.text.wraps_to_next);
        assert_eq!(layout.line_number(1), Some(0));
        // Its cells say how large they are drawn; the text's stay at 1.
        let Preview::Grid { cells, .. } =
            layout.grid(1, 2, egui::Color32::WHITE, egui::Color32::BLACK, None)
        else {
            panic!("layouts page as grids");
        };
        assert_eq!((cells[0].text.as_str(), cells[0].scale), ("e", 2.0));
        assert_eq!((cells[8].text.as_str(), cells[8].scale), ("b", 1.0));
        // The cursor stays on the cells the larger row has room for.
        let resolve = |x, y| layout.resolve_cell(CellPosition { x, y }, false).unwrap().x;
        assert_eq!((resolve(7, 0), resolve(7, 2)), (3, 7));
        // What is copied is the text, whatever size it is drawn at.
        let selection = CopySelection {
            range: crate::copy_mode::CellRange {
                start: CellPosition { x: 0, y: 0 },
                end: CellPosition { x: 0, y: 2 },
            },
            linewise: true,
            rectangle: false,
            trim: true,
        };
        assert_eq!(layout.selection_text(&selection).unwrap(), "abcdefgh\nbody\n");
        // A pane four text rows tall holds the heading's two rows and no
        // more; from the text below it, three; past the end, four.
        assert_eq!(layout.rows_in_view(0, 4), 2);
        assert_eq!(layout.rows_in_view(2, 4), 3);
        assert_eq!(layout.rows_in_view(5, 4), 4);
        // The last page starts where everything to the end is in view.
        assert_eq!(layout.last_page_top(4), 3);
        assert_eq!(layout.first_row(usize::MAX, 4), 3);
        assert_eq!(layout.last_page_top(1), 5);

        let plain = sized(&[("a", 1.0), ("b", 1.0), ("c", 1.0)])
            .layout(8, &Cancellation::test())
            .unwrap();
        assert!(!plain.scaled());
        assert_eq!((plain.rows_in_view(2, 2), plain.last_page_top(2)), (2, 1));
    }
    #[test]
    fn the_room_under_a_row_makes_it_taller_and_its_cells_no_wider() {
        let foot = Foot {
            line: None,
            space: 0.5,
        };
        let format = LineFormat {
            foot,
            ..LineFormat::default()
        };
        let mut builder = DocumentBuilder::default();
        for format in [&format, &LineFormat::default(), &format, &LineFormat::default()] {
            builder.push_line("abcdef", &[0, 1, 2, 3, 4, 5], &[], format).unwrap();
        }
        let layout = builder.finish().layout(4, &Cancellation::test()).unwrap();
        // Each line takes two rows, and has its room under the last.
        let heights: Vec<f32> = (0..8).map(|row| layout.row_height(row)).collect();
        assert_eq!(heights, [1.0, 1.5, 1.0, 1.0, 1.0, 1.5, 1.0, 1.0]);
        assert!(layout.scaled());
        assert_eq!((layout.rows_in_view(0, 4), layout.rows_in_view(2, 4)), (3, 3));
        assert_eq!((layout.last_page_top(4), layout.last_page_top(2)), (5, 6));
    }
    #[test]
    fn words_stay_whole_and_later_rows_hang_under_the_first() {
        let bar = Style {
            flags: 32,
            ..Style::default()
        };
        let format = LineFormat {
            word_wrap: true,
            hang: vec![("│ ".into(), bar)],
            ..LineFormat::default()
        };
        let mut builder = DocumentBuilder::default();
        let text = "│ one two three abcdefghijklmnopqrstuvwxyz";
        let columns: Vec<u32> = text
            .char_indices()
            .enumerate()
            .flat_map(|(x, (_, c))| std::iter::repeat_n(x as u32, c.len_utf8()))
            .collect();
        builder.push_line(text, &columns, &[], &format).unwrap();
        builder.push_row("plain words here", &(0..16).collect::<Vec<_>>(), false, &[]).unwrap();
        let document = builder.finish();
        let layout = document.layout(12, &Cancellation::test()).unwrap();
        let rows: Vec<String> = (0..layout.total_rows())
            .map(|y| {
                let Preview::Grid { cells, .. } =
                    layout.grid(y, 1, egui::Color32::WHITE, egui::Color32::BLACK, None)
                else {
                    panic!("layouts page as grids");
                };
                cells.iter().map(|cell| cell.text.as_str()).collect()
            })
            .collect();
        assert_eq!(
            rows,
            [
                "│ one two   ",
                "│ three     ",
                "│ abcdefghij",
                "│ klmnopqrst",
                "│ uvwxyz    ",
                // A line that asks for neither breaks wherever the row ends.
                "plain words ",
                "here        ",
            ]
        );
        // The hang is drawn but is not text: rows after the first start
        // past it, and copying joins the line as it was written.
        let row = layout.text_row(1).unwrap().unwrap();
        assert_eq!(row.text.text.trim_end(), "three");
        assert_eq!(row.text.columns[0], 2);
        assert!(row.text.wraps_to_next);
        let selection = CopySelection {
            range: crate::copy_mode::CellRange {
                start: CellPosition { x: 0, y: 0 },
                end: CellPosition { x: 0, y: 4 },
            },
            linewise: true,
            rectangle: false,
            trim: true,
        };
        assert_eq!(layout.selection_text(&selection).unwrap(), format!("{text}\n"));
        // A place in the line is found past the hang.
        let three = text.find("three").unwrap();
        assert_eq!(
            layout.cell(Position { line: 0, byte: three }),
            Some(CellPosition { x: 2, y: 1 })
        );
        // A pane with no room beside the hang leaves it out.
        let narrow = document.layout(9, &Cancellation::test()).unwrap();
        let row = narrow.text_row(1).unwrap().unwrap();
        assert_eq!((row.text.text.trim_end(), row.text.columns[0]), ("two", 0));
    }
    #[test]
    fn line_sizes_are_kept_between_the_text_size_and_the_largest() {
        let document = sized(&[("a", 0.5), ("b", f32::NAN), ("c", 99.0), ("d", f32::INFINITY)]);
        let layout = document.layout(8, &Cancellation::test()).unwrap();
        let scales: Vec<f32> = (0..4).map(|row| layout.row_scale(row)).collect();
        assert_eq!(scales, [1.0, 1.0, MAX_LINE_SCALE, 1.0]);
        // A row always holds a cell, however large it is drawn.
        let narrow = document.layout(2, &Cancellation::test()).unwrap();
        assert_eq!(narrow.total_rows(), 4);
    }
    fn request(index: usize, columns: u16) -> PreviewRequest<usize> {
        PreviewRequest {
            selection: crate::Selection {
                item: index,
                text: index.to_string(),
                index,
                member: 0,
                source_version: 1,
                snapshot: Arc::new(()),
            },
            document_version: 0,
            initial_page: true,
            columns,
            rows: 3,
            cell: egui::vec2(8.5, 20.0),
            scroll_offset: 0,
            foreground: egui::Color32::WHITE,
            background: egui::Color32::BLACK,
            wrap_text: true,
        }
    }
    #[test]
    fn compact_document_preserves_unicode_styles_and_soft_boundaries() {
        let red = Style {
            foreground: Some(egui::Color32::RED),
            flags: 1 | 2,
            underline: true,
            ..Default::default()
        };
        let mut builder = DocumentBuilder::default();
        push(&mut builder, "ab界", true, red);
        push(&mut builder, "e\u{301}f  ", false, red);
        push(&mut builder, "next", false, Style::default());
        let document = builder.finish();
        assert_eq!(document.lines.len(), 2);
        assert_eq!(document.runs.len(), 2);
        assert_eq!(document.source_row(0).unwrap().columns, vec![0, 1, 2, 2, 2]);
        let stable = document.source_position(1, 1).unwrap();
        for columns in [3, 8, 20] {
            let layout = document.layout(columns, &Cancellation::test()).unwrap();
            let start = layout.cell(Position { line: 0, byte: 0 }).unwrap();
            let end = layout
                .cell(Position {
                    line: 0,
                    byte: "ab界e\u{301}f".len() - 1,
                })
                .unwrap();
            assert_eq!(
                layout
                    .selection_text(&CopySelection {
                        range: crate::copy_mode::CellRange { start, end },
                        linewise: false,
                        rectangle: false,
                        trim: true
                    })
                    .unwrap(),
                "ab界e\u{301}f"
            );
            let cell = layout.cell(stable).unwrap();
            assert!(
                layout
                    .text_row(cell.y)
                    .unwrap()
                    .unwrap()
                    .text
                    .text
                    .contains('f')
            );
            let Preview::Grid { cells, .. } =
                layout.grid(0, 2, egui::Color32::WHITE, egui::Color32::BLACK, None)
            else {
                panic!()
            };
            assert_eq!(cells[0].foreground, egui::Color32::RED);
            assert!(cells[0].bold && cells[0].italic && cells[0].underline);
        }
    }
    #[test]
    fn copy_preserves_wide_glyphs_rectangles_spaces_and_linewise_newlines() {
        let mut builder = DocumentBuilder::default();
        push(&mut builder, "a界b ", false, Style::default());
        push(&mut builder, "12345", false, Style::default());
        let document = builder.finish();
        let layout = document.layout(8, &Cancellation::test()).unwrap();
        assert_eq!(
            layout
                .resolve_cell(CellPosition { x: 2, y: 0 }, false)
                .unwrap()
                .x,
            1
        );
        let mut selection = CopySelection {
            range: crate::copy_mode::CellRange {
                start: CellPosition { x: 2, y: 0 },
                end: CellPosition { x: 2, y: 1 },
            },
            linewise: false,
            rectangle: true,
            trim: false,
        };
        assert_eq!(layout.selection_text(&selection).unwrap(), "界\n3");
        selection.range = crate::copy_mode::CellRange {
            start: CellPosition { x: 0, y: 0 },
            end: CellPosition { x: 4, y: 0 },
        };
        selection.rectangle = false;
        assert_eq!(layout.selection_text(&selection).unwrap(), "a界b ");
        selection.linewise = true;
        selection.trim = true;
        assert_eq!(layout.selection_text(&selection).unwrap(), "a界b\n");
    }
    #[test]
    fn provider_reuses_large_layout_and_retains_copy_document_and_highlights() {
        let mut builder = DocumentBuilder::default();
        for _ in 0..70000 {
            push(&mut builder, "abcdefgh", false, Style::default());
        }
        let document = builder.finish();
        let shared = document.clone();
        let provider = DocumentPreviewProvider::new(
            move |selection: &crate::Selection<usize>| {
                Ok((
                    shared.clone(),
                    Some(DocumentRange {
                        start: Position {
                            line: selection.item,
                            byte: 2,
                        },
                        end: Position {
                            line: selection.item,
                            byte: 4,
                        },
                    }),
                ))
            },
            egui::Color32::YELLOW,
        );
        provider
            .preview_viewport(request(60000, 4), Cancellation::test())
            .unwrap();
        let first_layout = provider.layout.lock().unwrap().clone().unwrap();
        let copy = provider.copy_document(0, 60000).unwrap().unwrap();
        provider
            .preview_viewport(request(60001, 4), Cancellation::test())
            .unwrap();
        assert!(Arc::ptr_eq(
            &first_layout,
            provider.layout.lock().unwrap().as_ref().unwrap()
        ));
        assert!(provider.copy_document(0, 60000).unwrap().is_none());
        assert_eq!(copy.metadata().unwrap().columns, 4);
        let Preview::Grid { cells, .. } = copy.viewport(120000, 2, &Appearance::default()).unwrap()
        else {
            panic!()
        };
        assert_eq!(cells[2].background, egui::Color32::YELLOW);
        assert_eq!(cells[4].background, egui::Color32::YELLOW);
        provider
            .preview_viewport(request(60001, 12), Cancellation::test())
            .unwrap();
        assert_eq!(copy.metadata().unwrap().columns, 4);
        assert_eq!(
            provider
                .copy_document(0, 60001)
                .unwrap()
                .unwrap()
                .metadata()
                .unwrap()
                .columns,
            12
        );
    }
    #[test]
    fn cancelled_layout_does_not_publish_partial_content() {
        let mut builder = DocumentBuilder::default();
        push(&mut builder, "hello", false, Style::default());
        let document = builder.finish();
        let cancel = Cancellation::test();
        cancel.cancel_for_test();
        assert!(document.layout(4, &cancel).is_err());
    }
    #[test]
    fn search_items_share_text_chunks_and_keep_source_column_gaps() {
        use crate::ItemsSource;
        let mut builder = DocumentBuilder::default().with_source_origin(40);
        builder.push_row("abc", &[0, 1, 5], false, &[]).unwrap();
        for _ in 0..140000 {
            push(&mut builder, "abcdefgh", false, Style::default());
        }
        let document = builder.finish();
        assert_eq!(document.source_row(40).unwrap().columns, vec![0, 1, 5]);
        assert_eq!(document.source_position(40, 5).unwrap().byte, 2);
        let mut items = DocumentItemStore::new(document.clone());
        items.add(0, 3, 42u32).unwrap();
        let first = items.snapshot();
        let offset = document.source_byte_offset(131112, 0).unwrap();
        items.add(offset, 8, 43).unwrap();
        let second = items.snapshot();
        assert!(Arc::ptr_eq(&document, &first.document));
        assert!(Arc::ptr_eq(&first.document, &second.document));
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 2);
        let mut bytes = Vec::new();
        assert_eq!(second.get_string_lossy(1, &mut bytes), "abcdefgh");
        assert_eq!(second.item(1), Some(43));
    }
    #[test]
    fn default_background_padding_does_not_wrap_into_blank_rows() {
        let mut builder = DocumentBuilder::default();
        for text in ["abc  ", "def"] {
            builder
                .push_row(
                    text,
                    &(0..text.len() as u32).collect::<Vec<_>>(),
                    false,
                    &[ColumnStyleRun {
                        columns: 0..80,
                        style: Style::default(),
                    }],
                )
                .unwrap();
        }
        let document = builder.finish();
        // Actual spaces in the captured text remain; unused terminal cells do not.
        assert_eq!(document.source_row(0).unwrap().text, "abc  ");
        let layout = document.layout(10, &Cancellation::test()).unwrap();
        assert_eq!(layout.rows.len(), 2);
    }
    #[test]
    fn ansi_documents_rewrap_and_extend_erase_backgrounds_to_the_edge() {
        let document =
            StyledDocument::from_ansi(b"\x1b[41mred\x1b[K\x1b[0m\nplain", 1024, 100).unwrap();
        assert_eq!(document.source_row(0).unwrap().text, "red");
        for columns in [6, 10] {
            let layout = document.layout(columns, &Cancellation::test()).unwrap();
            let Preview::Grid { cells, .. } =
                layout.grid(0, 2, egui::Color32::WHITE, egui::Color32::BLACK, None)
            else {
                panic!()
            };
            let red = cells[0].background;
            assert_ne!(red, egui::Color32::BLACK);
            assert_eq!(cells[columns - 1].background, red);
            assert_eq!(cells[columns].text, "p");
            assert_eq!(cells[2 * columns - 1].background, egui::Color32::BLACK);
        }
        assert_eq!(
            document
                .layout(2, &Cancellation::test())
                .unwrap()
                .total_rows(),
            5
        );
    }
    #[test]
    fn trailing_background_is_rendered_without_changing_searchable_text() {
        let mut builder = DocumentBuilder::default();
        let style = Style {
            background: Some(egui::Color32::RED),
            ..Default::default()
        };
        builder
            .push_row(
                "abc",
                &[0, 1, 2],
                false,
                &[ColumnStyleRun {
                    columns: 3..8,
                    style,
                }],
            )
            .unwrap();
        let document = builder.finish();
        assert_eq!(document.source_row(0).unwrap().text, "abc");
        let layout = document.layout(8, &Cancellation::test()).unwrap();
        let Preview::Grid { cells, .. } =
            layout.grid(0, 1, egui::Color32::WHITE, egui::Color32::BLACK, None)
        else {
            panic!()
        };
        assert_eq!(cells[7].background, egui::Color32::RED);
    }
    #[test]
    fn ui_copy_metadata_does_not_wait_for_worker_resolution() {
        let mut builder = DocumentBuilder::default();
        push(&mut builder, "hello", false, Style::default());
        let document = builder.finish();
        let (started, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = Mutex::new(released);
        let provider = Arc::new(DocumentPreviewProvider::new(
            move |selection: &crate::Selection<usize>| {
                if selection.index == 1 {
                    started.send(()).unwrap();
                    released.lock().unwrap().recv().unwrap();
                }
                Ok((document.clone(), None))
            },
            egui::Color32::YELLOW,
        ));
        provider
            .preview_viewport(request(0, 8), Cancellation::test())
            .unwrap();
        let worker_provider = provider.clone();
        let worker = std::thread::spawn(move || {
            worker_provider.preview_viewport(request(1, 8), Cancellation::test())
        });
        entered
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let ui_provider = provider.clone();
        let (done, finished) = std::sync::mpsc::channel();
        let ui = std::thread::spawn(move || {
            done.send(ui_provider.copy_document(0, 0).unwrap().is_some())
                .unwrap()
        });
        let returned = finished.recv_timeout(std::time::Duration::from_secs(2));
        release.send(()).unwrap();
        worker.join().unwrap().unwrap();
        ui.join().unwrap();
        assert_eq!(returned.unwrap(), true);
    }
}
