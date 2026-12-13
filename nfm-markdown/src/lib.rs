//! Builds styled documents a line at a time, and lays markdown out as them.
//! A preview or an output page wraps the lines to its width, and copy mode
//! and quick select work on them.
use nfm_egui::egui::Color32;
use nfm_egui::styled_document::{
    ColumnStyleRun, DocumentBuilder, DocumentRange, LineFormat, Only, Position, Style,
    StyledDocument,
};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use std::ops::Range;
use std::sync::{Arc, OnceLock};
use two_face::re_exports::syntect::easy::HighlightLines;
use two_face::re_exports::syntect::highlighting::FontStyle;
use two_face::re_exports::syntect::parsing::SyntaxSet;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const STRIKE: u8 = 4;
pub const FAINT: u8 = 32;

/// Colors for markdown; `None` uses the preview's text color.
#[derive(Clone, Debug)]
pub struct Theme {
    pub text: Option<Color32>,
    /// Headings by level, the last repeating for deeper levels.
    pub headings: Vec<Color32>,
    /// Inline code, and fenced code that isn't highlighted.
    pub code: Color32,
    pub code_background: Option<Color32>,
    /// Behind inline code, which fenced code does not share: many to a
    /// paragraph are loud with both a color and a background.
    pub inline_code_background: Option<Color32>,
    /// The bat theme fenced code is highlighted with, such as `gruvbox-dark`; `None`,
    /// an unknown theme, or a language bat doesn't know leaves it in `code`.
    pub code_theme: Option<String>,
    pub link: Color32,
    pub quote: Color32,
    pub marker: Color32,
    /// The bars and titles of alerts: note, tip, important, warning, caution.
    pub alerts: [Color32; 5],
    /// Whether a link's address is shown after its text.
    pub link_destinations: bool,
}
impl Default for Theme {
    fn default() -> Self {
        Self {
            text: None,
            headings: vec![
                Color32::from_rgb(0xfa, 0xbd, 0x2f),
                Color32::from_rgb(0x83, 0xa5, 0x98),
                Color32::from_rgb(0x8e, 0xc0, 0x7c),
            ],
            code: Color32::from_rgb(0xfe, 0x80, 0x19),
            code_background: Some(Color32::from_rgb(0x32, 0x30, 0x2f)),
            inline_code_background: Some(Color32::from_rgb(0x32, 0x30, 0x2f)),
            code_theme: Some("gruvbox-dark".into()),
            link: Color32::from_rgb(0x83, 0xa5, 0x98),
            quote: Color32::from_rgb(0xa8, 0x99, 0x84),
            marker: Color32::from_rgb(0xa8, 0x99, 0x84),
            alerts: [
                Color32::from_rgb(0x83, 0xa5, 0x98),
                Color32::from_rgb(0xb8, 0xbb, 0x26),
                Color32::from_rgb(0xd3, 0x86, 0x9b),
                Color32::from_rgb(0xfa, 0xbd, 0x2f),
                Color32::from_rgb(0xfb, 0x49, 0x34),
            ],
            link_destinations: true,
        }
    }
}

/// Writes a document a line at a time.
#[derive(Default)]
pub struct DocumentWriter {
    builder: DocumentBuilder,
    lines: usize,
    current: Vec<(String, Style)>,
    /// The length in bytes of the last line ended.
    last_len: usize,
    /// Whether the last line ended was empty, so blank lines don't repeat.
    blank: bool,
    /// How the lines being written are laid out.
    format: LineFormat,
    /// Where the markup ends that the last line written from any was
    /// written from: a line that is nothing in the markup, such as the gap
    /// between two blocks, is there.
    markup_end: usize,
    /// The lines ended, for tests: nfm lays documents out only for previews.
    #[cfg(test)]
    rows: Vec<Vec<(String, Style)>>,
}
impl DocumentWriter {
    /// The index of the line being written.
    pub fn line(&self) -> usize {
        self.lines
    }
    /// The length in bytes of the last line ended, for a range ending there.
    pub fn last_line_len(&self) -> usize {
        self.last_len
    }
    /// Each line's text so far.
    #[cfg(test)]
    pub(crate) fn texts(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| row.iter().map(|(text, _)| text.as_str()).collect())
            .collect()
    }
    /// Appends `text` to the current line; tabs become spaces and line breaks are
    /// dropped.
    pub fn push(&mut self, text: &str, style: Style) {
        let text: String = text
            .chars()
            .filter(|c| *c != '\r' && *c != '\n')
            .map(|c| if c == '\t' { ' ' } else { c })
            .collect();
        if text.is_empty() {
            return;
        }
        match self.current.last_mut() {
            Some((last, last_style)) if *last_style == style => last.push_str(&text),
            _ => self.current.push((text, style)),
        }
    }
    /// Ends the current line, empty or not.
    pub fn end_line(&mut self) {
        let mut text = String::new();
        let mut columns = Vec::new();
        let mut styles = Vec::new();
        let mut x = 0;
        #[cfg(test)]
        self.rows.push(self.current.clone());
        for (segment, style) in std::mem::take(&mut self.current) {
            let start = x;
            for grapheme in segment.graphemes(true) {
                columns.extend(std::iter::repeat_n(x, grapheme.len()));
                x += UnicodeWidthStr::width(grapheme).max(1) as u32;
            }
            text.push_str(&segment);
            styles.push(ColumnStyleRun {
                columns: start..x,
                style,
            });
        }
        self.blank = text.is_empty();
        self.last_len = text.len();
        // Every row here is well formed, so this cannot fail.
        let _ = self
            .builder
            .push_line(&text, &columns, &styles, &self.format);
        if let Some(markup) = &self.format.markup {
            self.markup_end = self.markup_end.max(markup.end);
        }
        self.lines += 1;
    }
    /// Whether the lines ended from here break between words rather than
    /// wherever the row ends.
    pub fn set_word_wrap(&mut self, word_wrap: bool) {
        self.format.word_wrap = word_wrap;
    }
    /// What the rows after the first start with, of the lines ended from
    /// here: an indent the line's text hangs under.
    pub fn set_hang(&mut self, hang: Vec<(String, Style)>) {
        self.format.hang = hang;
    }
    /// Styles the cells from the end of the lines ended from here to the
    /// pane's edge.
    pub fn set_fill(&mut self, fill: Option<Style>) {
        self.format.fill = fill;
    }
    /// Ends the current line with a rule in `style` from its end to the
    /// pane's edge.
    pub fn rule(&mut self, style: Style) {
        let fill = self.format.fill.replace(Style {
            flags: style.flags | STRIKE,
            ..style
        });
        self.end_line();
        self.format.fill = fill;
        self.blank = false;
    }
    /// Ends the current line if it has text.
    pub fn finish_line(&mut self) {
        if !self.current.is_empty() {
            self.end_line();
        }
    }
    /// Ends the current line and leaves one blank line, unless the document is
    /// empty or already ends with one.
    pub fn blank_line(&mut self) {
        self.finish_line();
        if self.lines > 0 && !self.blank {
            self.end_line();
        }
    }
    /// A whole line of `text` in `style`.
    pub fn line_of(&mut self, text: &str, style: Style) {
        self.finish_line();
        self.push(text, style);
        self.end_line();
    }
    /// Lays out `markdown` from the start of a line.
    pub fn markdown(&mut self, markdown: &str, theme: &Theme) {
        self.finish_line();
        // Whole lines are copied as the markdown they were written from.
        let base = self.builder.push_markup(markdown);
        self.markup_end = base;
        Markdown::new(self, theme, markdown, base).render();
        self.format.markup = None;
    }
    pub fn finish(mut self) -> Arc<StyledDocument> {
        self.finish_line();
        self.builder.finish()
    }
}

/// The range covering line `line`, `len` bytes long.
pub fn line_range(line: usize, len: usize) -> DocumentRange {
    DocumentRange {
        start: Position { line, byte: 0 },
        end: Position {
            line,
            byte: len.saturating_sub(1),
        },
    }
}

/// bat's syntaxes, loaded the first time code is highlighted.
fn syntaxes() -> &'static SyntaxSet {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAXES.get_or_init(two_face::syntax::extra_newlines)
}

/// A highlighter for code fenced as `language`, such as `rust`, `rs` or
/// `rust,ignore`, in the bat theme `theme`.
fn highlighter(language: &str, theme: Option<&str>) -> Option<HighlightLines<'static>> {
    let theme = theme?;
    static THEMES: OnceLock<two_face::theme::EmbeddedLazyThemeSet> = OnceLock::new();
    let token = language
        .split(|c: char| c == ',' || c.is_whitespace())
        .next()?;
    let syntax = syntaxes().find_syntax_by_token(token)?;
    let name = two_face::theme::EmbeddedLazyThemeSet::theme_names()
        .iter()
        .find(|candidate| candidate.as_name().eq_ignore_ascii_case(theme))?;
    let theme = THEMES.get_or_init(two_face::theme::extra).get(*name);
    Some(HighlightLines::new(syntax, theme))
}

/// What the lines inside a block start with.
enum Block {
    /// A bar down the side. A plain quote's text is in the quote color; an
    /// alert's is not.
    Quote { bar: Color32, plain: bool },
    /// A list: its next number if it is numbered, and the width of the
    /// current item's marker, which the item's other lines are indented by.
    List { next: Option<u64>, width: usize },
    /// Lines indented under a marker or a term, as a footnote's are.
    Indent { width: usize },
}

/// The bullets of lists by depth, repeating.
const BULLETS: [&str; 3] = ["• ", "◦ ", "▪ "];
/// Fences that say only that the code is no language.
const PLAIN_LANGUAGES: [&str; 4] = ["text", "txt", "plain", "plaintext"];

struct Link {
    destination: String,
    /// The text shown for it so far.
    text: String,
    image: bool,
}

struct Markdown<'a> {
    out: &'a mut DocumentWriter,
    theme: &'a Theme,
    flags: u8,
    heading: Option<HeadingLevel>,
    links: Vec<Link>,
    code_block: bool,
    /// The fenced code block's highlighter, if its language is known.
    highlighter: Option<HighlightLines<'static>>,
    blocks: Vec<Block>,
    /// The marker of a list item or footnote whose first line has not started.
    marker: Option<String>,
    table: Option<Table>,
    /// A blank line is owed before the next line, with the bars of the
    /// quotes that line is in.
    gap: bool,
    /// Inside an HTML comment, which can end in a later piece of HTML.
    comment: bool,
    /// Inside a front matter block.
    metadata: bool,
    /// Inside a definition list's term.
    term: bool,
    /// The markdown being laid out, and where it starts in the document's
    /// markup.
    source: &'a str,
    base: usize,
    /// The bytes of `source` the event being handled is.
    at: Range<usize>,
    /// The bytes of `source` the line being written is from, so far. With
    /// none, the line is nothing in the markdown, as a gap is.
    span: Option<Range<usize>>,
}
/// What an event is to the line being written.
enum Mark {
    /// Part of it.
    Extend,
    /// The start of a block: its lines are from here.
    Begin(Option<Range<usize>>),
    Keep,
}
#[derive(Default)]
struct Table {
    alignments: Vec<Alignment>,
    /// Rows of cells of styled text.
    rows: Vec<Vec<Vec<(String, Style)>>>,
    head_rows: usize,
    /// The bytes of the markdown each row is.
    sources: Vec<Range<usize>>,
}

/// The whole lines of `source` that `range` is in, without the break that
/// ends the last.
fn whole_lines(source: &str, range: Range<usize>) -> Range<usize> {
    let bytes = source.as_bytes();
    let mut end = range.end.min(source.len());
    let start = range.start.min(end);
    while end > start && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    let start = bytes[..start]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let mut end = bytes[end..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(source.len(), |at| end + at);
    if end > start && bytes[end - 1] == b'\r' {
        end -= 1;
    }
    start..end
}

fn cell_width(cell: &[(String, Style)]) -> usize {
    cell.iter()
        .map(|(text, _)| UnicodeWidthStr::width(text.as_str()))
        .sum()
}

impl<'a> Markdown<'a> {
    fn new(out: &'a mut DocumentWriter, theme: &'a Theme, source: &'a str, base: usize) -> Self {
        Self {
            out,
            theme,
            flags: 0,
            heading: None,
            links: Vec::new(),
            code_block: false,
            highlighter: None,
            blocks: Vec::new(),
            marker: None,
            table: None,
            gap: false,
            comment: false,
            metadata: false,
            term: false,
            source,
            base,
            at: 0..0,
            span: None,
        }
    }

    /// Says what the line being written is written from.
    fn sync(&mut self) {
        let range = match &self.span {
            Some(span) => {
                let lines = whole_lines(self.source, span.clone());
                self.base + lines.start..self.base + lines.end
            }
            None => self.out.markup_end..self.out.markup_end,
        };
        self.out.format.markup = Some(range);
    }

    /// The line being written is from `span`.
    fn from(&mut self, span: Option<Range<usize>>) {
        self.span = span;
        self.sync();
    }

    fn mark(&self, event: &Event<'_>, range: &Range<usize>) -> Mark {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => Mark::Begin(Some(range.clone())),
                // The line an item starts on has its marker.
                Tag::Item | Tag::FootnoteDefinition(_) | Tag::DefinitionListDefinition => {
                    Mark::Begin(Some(range.start..range.start))
                }
                Tag::BlockQuote(_)
                | Tag::CodeBlock(_)
                | Tag::List(_)
                | Tag::Table(_)
                | Tag::MetadataBlock(_)
                | Tag::HtmlBlock
                | Tag::DefinitionList
                | Tag::DefinitionListTitle => Mark::Begin(None),
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. } => Mark::Extend,
                _ => Mark::Keep,
            },
            Event::End(tag) => match tag {
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image => Mark::Extend,
                _ => Mark::Keep,
            },
            // These say line by line what they are from.
            Event::Text(_) if self.code_block || self.metadata => Mark::Keep,
            Event::Rule => Mark::Keep,
            _ => Mark::Extend,
        }
    }

    /// The bytes of the markdown each line of `text` is, which the event
    /// being handled is all of.
    fn line_spans(&self, text: &str) -> Vec<Range<usize>> {
        let at = self.at.clone();
        let written = self.source.get(at.clone()).unwrap_or_default();
        let lines = text.split_inclusive('\n').count();
        if written.split_inclusive('\n').count() != lines {
            return vec![at; lines];
        }
        let mut start = at.start;
        written
            .split_inclusive('\n')
            .map(|line| {
                let span = start..start + line.len();
                start = span.end;
                span
            })
            .collect()
    }

    fn render(mut self) {
        let options = Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_GFM
            | Options::ENABLE_MATH
            | Options::ENABLE_DEFINITION_LIST
            | Options::ENABLE_HEADING_ATTRIBUTES
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        for (event, range) in Parser::new_ext(self.source, options).into_offset_iter() {
            let lines = self.out.lines;
            let mark = self.mark(&event, &range);
            self.at = range.clone();
            if matches!(mark, Mark::Extend) {
                let span = match self.span.take() {
                    Some(span) => span.start.min(range.start)..span.end.max(range.end),
                    None => range,
                };
                self.from(Some(span));
            }
            self.event(event);
            match mark {
                Mark::Begin(span) => self.from(span),
                // The line ended: the next is from what comes next.
                _ if self.out.lines != lines && self.out.current.is_empty() => self.from(None),
                _ => {}
            }
        }
        self.out.finish_line();
        self.out.set_hang(Vec::new());
        self.out.set_word_wrap(false);
        self.out.set_fill(None);
        if self.gap {
            self.out.blank_line();
        }
    }

    fn style(&self) -> Style {
        let mut style = Style {
            foreground: self.theme.text,
            flags: self.flags,
            ..Default::default()
        };
        if let Some(level) = self.heading {
            let index = level as usize - 1;
            style.foreground = self
                .theme
                .headings
                .get(index)
                .or(self.theme.headings.last())
                .copied();
            // The levels past the sizes and colors are told apart by weight.
            style.flags |= match level {
                HeadingLevel::H5 => BOLD | ITALIC,
                HeadingLevel::H6 => BOLD | FAINT,
                _ => BOLD,
            };
            style.underline = level == HeadingLevel::H1;
        } else if !self.links.is_empty() {
            style.foreground = Some(self.theme.link);
            style.underline = true;
        } else if self
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Quote { plain: true, .. }))
        {
            style.foreground = Some(self.theme.quote);
        }
        if self.term {
            style.flags |= BOLD;
        }
        style
    }

    fn marker_style(&self) -> Style {
        Style {
            foreground: Some(self.theme.marker),
            ..Default::default()
        }
    }

    fn code_style(&self) -> Style {
        Style {
            foreground: Some(self.theme.code),
            background: self.theme.code_background,
            ..Default::default()
        }
    }

    /// The background of a code block's rows, out to the pane's edge.
    fn code_fill(&self) -> Option<Style> {
        self.theme.code_background.map(|background| Style {
            background: Some(background),
            ..Default::default()
        })
    }

    /// What a line inside the open blocks starts with when it is not the
    /// first of a list item: the quotes' bars and the lists' indents. A
    /// line's later rows hang under it.
    fn indent(&self) -> Vec<(String, Style)> {
        self.blocks
            .iter()
            .map(|block| match block {
                Block::Quote { bar, .. } => (
                    "│ ".to_string(),
                    Style {
                        foreground: Some(*bar),
                        ..Default::default()
                    },
                ),
                Block::List { width, .. } | Block::Indent { width } => {
                    (" ".repeat(*width), Style::default())
                }
            })
            .collect()
    }

    /// Starts a line with the quote bars and list indentation it needs,
    /// after the blank line owed before it.
    fn begin_line(&mut self) {
        if !self.out.current.is_empty() {
            return;
        }
        let mut indent = self.indent();
        // The gap is plain, whatever the block before it was.
        self.out.set_hang(Vec::new());
        self.out.set_word_wrap(true);
        self.out.set_fill(None);
        if std::mem::take(&mut self.gap) && self.out.lines > 0 {
            // A gap is nothing in the markdown: it is between the lines
            // around it.
            let between = self.out.markup_end;
            self.out.format.markup = Some(between..between);
            let quoted = self
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Quote { .. }));
            if quoted {
                // The quote's bar runs through the gap.
                for (text, style) in &indent {
                    self.out.push(text, *style);
                }
                self.out.end_line();
            } else {
                self.out.blank_line();
            }
            self.sync();
        }
        self.out.set_hang(indent.clone());
        // The innermost list or footnote takes the marker.
        if let Some(marker) = self.marker.take() {
            let marked = self
                .blocks
                .iter()
                .rposition(|block| !matches!(block, Block::Quote { .. }));
            if let Some(index) = marked {
                indent[index] = (marker, self.marker_style());
            }
        }
        for (text, style) in &indent {
            self.out.push(text, *style);
        }
    }

    /// Text in the line being written, or in the table cell being read.
    fn inline(&mut self, text: &str, style: Style) {
        if let Some(table) = &mut self.table {
            if let Some(cell) = table.rows.last_mut().and_then(|row| row.last_mut()) {
                match cell.last_mut() {
                    Some((last, last_style)) if *last_style == style => last.push_str(text),
                    _ => cell.push((text.to_string(), style)),
                }
            }
            return;
        }
        self.begin_line();
        self.out.push(text, style);
    }

    /// Text a reader sees, which a link around it is shown for.
    fn shown(&mut self, text: &str, style: Style) {
        for link in &mut self.links {
            link.text.push_str(text);
        }
        self.inline(text, style);
    }

    fn text(&mut self, text: &str) {
        let style = self.style();
        self.shown(text, style);
    }

    /// Ends the block being written, leaving a blank line before the next.
    fn end_block(&mut self) {
        self.out.finish_line();
        self.gap = true;
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) if self.code_block => self.code_lines(&text),
            Event::Text(text) if self.metadata => self.metadata_lines(&text),
            Event::Text(text) => self.text(&text),
            Event::Code(code) | Event::InlineMath(code) | Event::DisplayMath(code) => {
                let style = Style {
                    background: self.theme.inline_code_background,
                    ..self.code_style()
                };
                self.shown(&code, style);
            }
            Event::Html(html) => self.html(&html, true),
            Event::InlineHtml(html) => self.html(&html, false),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak if self.table.is_some() => self.text(" "),
            Event::HardBreak => {
                self.begin_line();
                self.out.end_line();
            }
            Event::Rule => {
                self.out.finish_line();
                self.from(Some(self.at.clone()));
                self.begin_line();
                let style = self.marker_style();
                self.out.rule(style);
                self.gap = true;
            }
            Event::TaskListMarker(done) => {
                let box_ = if done { "[x] " } else { "[ ] " };
                if self.marker.is_some() {
                    // The box stands in for the item's bullet.
                    self.marker = Some(box_.into());
                    if let Some(Block::List { width, .. }) = self
                        .blocks
                        .iter_mut()
                        .rev()
                        .find(|block| matches!(block, Block::List { .. }))
                    {
                        *width = box_.len();
                    }
                } else {
                    let style = self.marker_style();
                    self.inline(box_, style);
                }
            }
            Event::FootnoteReference(name) => {
                let style = Style {
                    foreground: Some(self.theme.link),
                    ..Default::default()
                };
                self.shown(&format!("[{name}]"), style);
            }
        }
    }

    fn code_lines(&mut self, text: &str) {
        let style = self.code_style();
        let spans = self.line_spans(text);
        for (index, line) in text.split_inclusive('\n').enumerate() {
            self.from(spans.get(index).cloned());
            self.begin_code_line();
            let pieces = self
                .highlighter
                .as_mut()
                .and_then(|highlighter| highlighter.highlight_line(line, syntaxes()).ok());
            match pieces {
                Some(pieces) => {
                    for (highlight, piece) in pieces {
                        let font = highlight.font_style;
                        let color = highlight.foreground;
                        let style = Style {
                            foreground: Some(Color32::from_rgb(color.r, color.g, color.b)),
                            flags: if font.contains(FontStyle::BOLD) {
                                BOLD
                            } else {
                                0
                            } | if font.contains(FontStyle::ITALIC) {
                                ITALIC
                            } else {
                                0
                            },
                            underline: font.contains(FontStyle::UNDERLINE),
                            ..style
                        };
                        self.out.push(piece, style);
                    }
                }
                None => self.out.push(line, style),
            }
            if line.ends_with('\n') {
                self.out.end_line();
            }
        }
    }

    /// Starts a line of a code block, unless it has started: code keeps its
    /// columns, so it breaks where the row ends, and its background runs to
    /// the pane's edge.
    fn begin_code_line(&mut self) {
        if !self.out.current.is_empty() {
            return;
        }
        self.begin_line();
        let style = self.code_style();
        let mut hang = self.indent();
        hang.push(("  ".into(), style));
        self.out.set_hang(hang);
        self.out.set_word_wrap(false);
        let fill = self.code_fill();
        self.out.set_fill(fill);
        self.out.push("  ", style);
    }

    /// Front matter, shown as it is written.
    fn metadata_lines(&mut self, text: &str) {
        let style = Style {
            flags: FAINT,
            ..self.marker_style()
        };
        let spans = self.line_spans(text);
        for (index, line) in text.lines().enumerate() {
            self.from(spans.get(index).cloned().or(Some(self.at.clone())));
            self.begin_line();
            self.out.set_word_wrap(false);
            self.out.push(line, style);
            self.out.end_line();
        }
    }

    /// `html` without the comments in it; one can end in a later piece.
    fn without_comments(&mut self, html: &str) -> String {
        let mut shown = String::new();
        let mut rest = html;
        loop {
            let (mark, keep) = if self.comment {
                ("-->", false)
            } else {
                ("<!--", true)
            };
            let Some(at) = rest.find(mark) else {
                if keep {
                    shown.push_str(rest);
                }
                return shown;
            };
            if keep {
                shown.push_str(&rest[..at]);
            }
            rest = &rest[at + mark.len()..];
            self.comment = !self.comment;
        }
    }

    /// HTML is shown as it is written, faint, but for comments, which are
    /// left out, and line breaks, which break the line.
    fn html(&mut self, html: &str, block: bool) {
        let shown = self.without_comments(html);
        let style = Style {
            flags: FAINT,
            ..self.style()
        };
        if block {
            for line in shown.lines().filter(|line| !line.trim().is_empty()) {
                self.begin_line();
                self.out.push(line, style);
                self.out.end_line();
            }
            return;
        }
        let tag: String = shown
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase();
        if tag == "<br>" || tag == "<br/>" {
            if self.table.is_some() {
                self.inline(" ", style);
            } else {
                self.begin_line();
                self.out.end_line();
            }
        } else if !shown.is_empty() {
            self.inline(&shown, style);
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { level, .. } => {
                // A heading stands apart from what is above it.
                self.end_block();
                self.heading = Some(level);
                self.begin_line();
            }
            Tag::BlockQuote(kind) => {
                self.out.finish_line();
                let alert = kind.map(|kind| match kind {
                    BlockQuoteKind::Note => ("Note", 0),
                    BlockQuoteKind::Tip => ("Tip", 1),
                    BlockQuoteKind::Important => ("Important", 2),
                    BlockQuoteKind::Warning => ("Warning", 3),
                    BlockQuoteKind::Caution => ("Caution", 4),
                });
                let Some((title, index)) = alert else {
                    self.blocks.push(Block::Quote {
                        bar: self.theme.marker,
                        plain: true,
                    });
                    return;
                };
                let color = self.theme.alerts[index];
                self.blocks.push(Block::Quote {
                    bar: color,
                    plain: false,
                });
                // The title is the line the alert is named on.
                self.from(Some(self.at.start..self.at.start));
                self.begin_line();
                let style = Style {
                    foreground: Some(color),
                    flags: BOLD,
                    ..Default::default()
                };
                self.out.push(title, style);
                self.out.end_line();
            }
            Tag::CodeBlock(kind) => {
                self.out.finish_line();
                if let CodeBlockKind::Fenced(language) = kind
                    && !language.is_empty()
                {
                    if !PLAIN_LANGUAGES.contains(&language.as_ref()) {
                        // The label is the fence the code opens with.
                        self.from(Some(self.at.start..self.at.start));
                        self.begin_line();
                        let style = Style {
                            flags: FAINT,
                            background: self.theme.code_background,
                            ..self.marker_style()
                        };
                        let fill = self.code_fill();
                        self.out.set_fill(fill);
                        self.out.push(&language, style);
                        self.out.end_line();
                    }
                    self.highlighter = highlighter(&language, self.theme.code_theme.as_deref());
                }
                self.code_block = true;
            }
            Tag::List(start) => {
                self.out.finish_line();
                self.blocks.push(Block::List {
                    next: start,
                    width: 2,
                });
            }
            Tag::Item => {
                self.out.finish_line();
                let depth = self
                    .blocks
                    .iter()
                    .filter(|block| matches!(block, Block::List { .. }))
                    .count();
                if let Some(Block::List { next, width }) = self
                    .blocks
                    .iter_mut()
                    .rev()
                    .find(|block| matches!(block, Block::List { .. }))
                {
                    let marker = match next {
                        Some(number) => {
                            *number += 1;
                            format!("{}. ", *number - 1)
                        }
                        None => BULLETS[(depth - 1) % BULLETS.len()].into(),
                    };
                    *width = UnicodeWidthStr::width(marker.as_str());
                    self.marker = Some(marker);
                }
            }
            Tag::FootnoteDefinition(name) => {
                self.out.finish_line();
                let marker = format!("[{name}] ");
                self.blocks.push(Block::Indent {
                    width: UnicodeWidthStr::width(marker.as_str()),
                });
                self.marker = Some(marker);
            }
            Tag::DefinitionListTitle => {
                self.out.finish_line();
                self.term = true;
            }
            Tag::DefinitionListDefinition => {
                self.out.finish_line();
                self.blocks.push(Block::Indent { width: 2 });
            }
            Tag::MetadataBlock(_) => {
                self.out.finish_line();
                self.metadata = true;
            }
            Tag::Emphasis => self.flags |= ITALIC,
            Tag::Strong => self.flags |= BOLD,
            Tag::Strikethrough => self.flags |= STRIKE,
            Tag::Link { dest_url, .. } => self.links.push(Link {
                destination: dest_url.to_string(),
                text: String::new(),
                image: false,
            }),
            Tag::Image { dest_url, .. } => {
                let style = self.marker_style();
                self.inline("[image: ", style);
                self.links.push(Link {
                    destination: dest_url.to_string(),
                    text: String::new(),
                    image: true,
                });
            }
            Tag::Table(alignments) => {
                self.out.finish_line();
                self.table = Some(Table {
                    alignments,
                    ..Table::default()
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(Vec::new());
                    table.sources.push(self.at.clone());
                }
            }
            Tag::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(Vec::new());
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.end_block(),
            TagEnd::Heading(_) => {
                self.heading = None;
                self.end_block();
            }
            TagEnd::BlockQuote(_) => {
                self.out.finish_line();
                self.blocks.pop();
                self.gap = true;
            }
            TagEnd::CodeBlock => {
                self.code_block = false;
                self.highlighter = None;
                self.end_block();
            }
            TagEnd::List(_) => {
                self.out.finish_line();
                self.blocks.pop();
                // A list inside another's item ends without a gap.
                self.gap = !self
                    .blocks
                    .iter()
                    .any(|block| matches!(block, Block::List { .. }));
            }
            TagEnd::Item => {
                // An item with no text still shows its marker.
                if self.marker.is_some() {
                    self.begin_line();
                }
                self.out.finish_line();
            }
            TagEnd::FootnoteDefinition => {
                if self.marker.is_some() {
                    self.begin_line();
                }
                self.out.finish_line();
                self.blocks.pop();
                self.gap = true;
            }
            TagEnd::DefinitionListTitle => {
                self.out.finish_line();
                self.term = false;
                self.gap = false;
            }
            TagEnd::DefinitionListDefinition => {
                self.out.finish_line();
                self.blocks.pop();
                self.gap = false;
            }
            TagEnd::DefinitionList => self.end_block(),
            TagEnd::MetadataBlock(_) => {
                self.metadata = false;
                self.end_block();
            }
            TagEnd::Emphasis => self.flags &= !ITALIC,
            TagEnd::Strong => self.flags &= !BOLD,
            TagEnd::Strikethrough => self.flags &= !STRIKE,
            TagEnd::Link | TagEnd::Image => self.end_link(),
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    table.head_rows = table.rows.len();
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.table_lines(table);
                }
                self.end_block();
            }
            _ => {}
        }
    }

    /// After a link's text, where it goes, unless the text says so. An
    /// image is its description, or its address where it has none.
    fn end_link(&mut self) {
        let Some(link) = self.links.pop() else {
            return;
        };
        let style = Style {
            flags: FAINT,
            ..self.marker_style()
        };
        if link.image {
            if link.text.is_empty() {
                let address = self.style();
                self.inline(&link.destination, address);
            }
            let style = self.marker_style();
            self.inline("]", style);
            return;
        }
        let destination = link.destination.as_str();
        let said = destination == link.text
            || destination.strip_prefix("mailto:") == Some(link.text.as_str());
        // A link to a place in the document goes nowhere a reader can follow.
        if self.theme.link_destinations
            && !destination.is_empty()
            && !destination.starts_with('#')
            && !said
            && self.heading.is_none()
        {
            self.inline(&format!(" ({destination})"), style);
        }
    }

    /// A table in two forms, of which a pane shows the one for its width.
    /// Where it fits, a grid in a frame: cells padded to their column's
    /// widest, between bars and with a line between rows, each column aligned
    /// as the table says. In a narrower pane the rows
    /// one under another: see `stacked_rows`.
    fn table_lines(&mut self, table: Table) {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|column| {
                table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|cell| cell_width(cell))
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let bar = self.marker_style();
        let plain = self.style();
        // The cells the table takes as a grid, with what its lines start with.
        let indent: usize = self
            .indent()
            .iter()
            .map(|(text, _)| UnicodeWidthStr::width(text.as_str()))
            .sum();
        // Its frame is a bar and a space at each side.
        let wide = indent + widths.iter().sum::<usize>() + 3 * columns.saturating_sub(1) + 4;
        // Rows one under another need a head to name their cells by and a
        // second column to name.
        let stacks = columns > 1 && table.head_rows > 0 && table.rows.len() > table.head_rows;
        // A line of the frame: a corner or a joint at each bar.
        let frame = |left: &str, joint: &str, right: &str| {
            let spans: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
            format!("{left}{}{right}", spans.join(joint))
        };
        for (index, row) in table.rows.iter().enumerate() {
            if index == 0 {
                // The frame's top is copied with the head it is over.
                self.from(table.sources.first().cloned());
                self.begin_line();
                // The gap before the table is there in either form.
                self.out.format.only = stacks.then_some(Only::From(wide));
                self.out.set_word_wrap(false);
                self.out.push(&frame("┌", "┬", "┐"), bar);
                self.out.end_line();
            }
            self.from(table.sources.get(index).cloned());
            self.begin_line();
            // A row keeps its columns, so it breaks where the pane ends.
            self.out.set_word_wrap(false);
            self.out.push("│ ", bar);
            for (column, width) in widths.iter().enumerate() {
                if column > 0 {
                    self.out.push(" │ ", bar);
                }
                let cell = row.get(column).map_or(&[][..], Vec::as_slice);
                let pad = width - cell_width(cell);
                let head = index < table.head_rows;
                let (before, after) = match table.alignments.get(column) {
                    Some(Alignment::Right) => (pad, 0),
                    Some(Alignment::Left) => (0, pad),
                    Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                    // A head is over the middle of a column that says nothing.
                    _ if head => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                self.out.push(&" ".repeat(before), plain);
                for (text, style) in cell {
                    let style = Style {
                        flags: style.flags | if head { BOLD } else { 0 },
                        ..*style
                    };
                    self.out.push(text, style);
                }
                self.out.push(&" ".repeat(after), plain);
            }
            self.out.push(" │", bar);
            self.out.end_line();
            let last = index + 1 == table.rows.len();
            if index + 1 == table.head_rows && !last {
                // The line under the head is the one that rules it off.
                let under = table.sources.get(index).map(|head| {
                    let end = whole_lines(self.source, head.clone()).end;
                    let next = self.source[end..].find('\n').map_or(end, |at| end + at + 1);
                    next..next
                });
                self.from(under);
            } else {
                // The others are nothing in the markdown.
                self.from(None);
            }
            self.begin_line();
            self.out.set_word_wrap(false);
            let line = if last {
                frame("└", "┴", "┘")
            } else {
                frame("├", "┼", "┤")
            };
            self.out.push(&line, bar);
            self.out.end_line();
        }
        if stacks {
            self.out.format.only = Some(Only::Under(wide));
            self.stacked_rows(&table);
        }
        self.out.format.only = None;
    }

    /// The rows of a table too wide for the pane, one under another: a
    /// row's first cell, then each of its others on a line of its own after
    /// what the head names its column. The lines break between words.
    fn stacked_rows(&mut self, table: &Table) {
        let label = self.marker_style();
        let plain = self.style();
        let head = &table.rows[table.head_rows - 1];
        for (index, row) in table.rows.iter().enumerate().skip(table.head_rows) {
            let first = index == table.head_rows;
            if !first {
                // A gap between one row and the next.
                self.from(None);
                self.begin_line();
                self.out.end_line();
            }
            // The first row is copied with the head, which no line here is.
            let source = table.sources.get(index).cloned().map(|source| {
                let head = table.sources.first().filter(|_| first);
                head.map_or(source.start, |head| head.start)..source.end
            });
            self.from(source);
            let mut cells = row.iter();
            if let Some(cell) = cells.next().filter(|cell| cell_width(cell) > 0) {
                self.begin_line();
                for (text, style) in cell {
                    let style = Style {
                        flags: style.flags | BOLD,
                        ..*style
                    };
                    self.out.push(text, style);
                }
                self.out.end_line();
            }
            for (column, cell) in row.iter().enumerate().skip(1) {
                if cell_width(cell) == 0 {
                    continue;
                }
                self.begin_line();
                // What goes on from a cell is further in than what names it.
                let mut hang = self.indent();
                hang.push(("    ".into(), plain));
                self.out.set_hang(hang);
                self.out.push("  ", plain);
                let named = head.get(column).filter(|name| cell_width(name) > 0);
                if let Some(name) = named {
                    for (text, style) in name {
                        let style = Style {
                            foreground: label.foreground,
                            ..*style
                        };
                        self.out.push(text, style);
                    }
                    self.out.push(": ", label);
                }
                for (text, style) in cell {
                    self.out.push(text, *style);
                }
                self.out.end_line();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(markdown: &str) -> DocumentWriter {
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &Theme::default());
        writer.finish_line();
        writer
    }
    /// Each line's text.
    fn lines(markdown: &str) -> Vec<String> {
        written(markdown).texts()
    }

    #[test]
    fn blocks_are_separated_and_inline_text_joins() {
        assert_eq!(
            lines("# Title\n\nSome *text*\nwrapped `code`.\n\nNext."),
            ["Title", "", "Some text wrapped code.", "", "Next.", ""]
        );
    }

    #[test]
    fn lists_nest_with_markers_and_continuations() {
        assert_eq!(
            lines("- one\n- two\n  - inner\n3. three\n4. four"),
            ["• one", "• two", "  ◦ inner", "", "3. three", "4. four", ""]
        );
    }

    #[test]
    fn code_blocks_keep_their_lines_and_language() {
        assert_eq!(
            lines("```rust\nfn main() {\n    run();\n}\n```\nAfter"),
            [
                "rust",
                "  fn main() {",
                "      run();",
                "  }",
                "",
                "After",
                ""
            ]
        );
    }

    #[test]
    fn quotes_and_tables_are_drawn() {
        assert_eq!(lines("> quoted\n> more"), ["│ quoted more", ""]);
        // In a pane wide enough for it, a table is a grid in a frame.
        let grid: Vec<String> = laid_out("| a | bee |\n|---|---|\n| cc | d |", 40)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert_eq!(
            grid,
            [
                "┌────┬─────┐",
                "│ a  │ bee │",
                "├────┼─────┤",
                "│ cc │ d   │",
                "└────┴─────┘",
                ""
            ]
        );
    }

    #[test]
    fn styles_follow_emphasis_headings_and_code() {
        let theme = Theme::default();
        let rows = written("## Head\n\n**bold** `x` [link](u)").rows;
        let (heading, style) = &rows[0][0];
        assert_eq!(heading, "Head");
        assert_eq!(style.foreground, Some(theme.headings[1]));
        assert_eq!(style.flags, BOLD);
        let body: Vec<_> = rows[2]
            .iter()
            .map(|(text, style)| (text.as_str(), style.flags, style.foreground))
            .collect();
        assert_eq!(
            body,
            [
                ("bold", BOLD, None),
                (" ", 0, None),
                ("x", 0, Some(theme.code)),
                (" ", 0, None),
                ("link", 0, Some(theme.link)),
                (" (u)", FAINT, Some(theme.marker)),
            ]
        );
    }

    /// The distinct colors on the code line `fn main() {}` fenced as `fence`.
    fn code_colors(fence: &str, theme: Theme) -> Vec<Option<Color32>> {
        let mut writer = DocumentWriter::default();
        writer.markdown(&format!("```{fence}\nfn main() {{}}\n```"), &theme);
        // A fence without a language has no label line above the code.
        let code = writer
            .rows
            .iter()
            .find(|row| row.iter().any(|(text, _)| text.contains("main")));
        let mut colors: Vec<_> = code.unwrap().iter().map(|(_, s)| s.foreground).collect();
        colors.dedup();
        colors
    }

    #[test]
    fn known_languages_are_highlighted_in_the_theme() {
        let theme = Theme::default();
        let plain = Some(theme.code);
        assert!(code_colors("rust", theme.clone()).len() > 2);
        assert!(code_colors("rs,ignore", theme.clone()).len() > 2);
        assert_eq!(code_colors("not-a-language", theme.clone()), [plain]);
        assert_eq!(code_colors("", theme.clone()), [plain]);
        let without = Theme {
            code_theme: None,
            ..theme.clone()
        };
        assert_eq!(code_colors("rust", without), [plain]);
        let unknown = Theme {
            code_theme: Some("no-such-theme".into()),
            ..theme
        };
        assert_eq!(code_colors("rust", unknown), [plain]);
    }

    #[test]
    fn highlighted_code_keeps_the_block_background_and_text() {
        let theme = Theme::default();
        let mut writer = DocumentWriter::default();
        writer.markdown("```rust\nlet x = 1;\n```", &theme);
        let line = &writer.rows[1];
        let text: String = line.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(text, "  let x = 1;");
        assert!(
            line.iter()
                .all(|(_, s)| s.background == theme.code_background)
        );
    }

    /// The rows `markdown` takes in a pane `columns` cells wide: where each
    /// row's text starts, and the text.
    fn laid_out(markdown: &str, columns: usize) -> Vec<(u32, String)> {
        use nfm_egui::copy_document::CopyDocument;
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &Theme::default());
        let layout = writer
            .finish()
            .layout(columns, &nfm_egui::Cancellation::never())
            .unwrap();
        (0..layout.total_rows() as u64)
            .map(|y| {
                let row = layout.text_row(y).unwrap().unwrap().text;
                (row.columns[0], row.text.trim_end().to_string())
            })
            .collect()
    }
    fn row(start: u32, text: &str) -> (u32, String) {
        (start, text.to_string())
    }

    #[test]
    fn long_lines_break_between_words_and_hang_under_their_block() {
        assert_eq!(
            laid_out("- one two three four\n  - five six seven eight", 12),
            [
                row(0, "• one two"),
                row(2, "three four"),
                // A row keeps a cell for the space its last word ends with.
                row(0, "  ◦ five"),
                row(4, "six"),
                row(4, "seven"),
                row(4, "eight"),
                row(0, ""),
            ]
        );
        assert_eq!(
            laid_out("> quoted words go on\n\n1. numbered item text", 15),
            [
                row(0, "│ quoted words"),
                row(2, "go on"),
                row(0, ""),
                row(0, "1. numbered"),
                row(3, "item text"),
                row(0, ""),
            ]
        );
        // Code and tables keep their columns: they break where the row ends.
        assert_eq!(
            laid_out("```\nlet value = compute();\n```", 14),
            [row(0, "  let value ="), row(2, "compute();"), row(0, "")]
        );
    }

    #[test]
    fn blocks_inside_quotes_and_lists_keep_their_gaps() {
        assert_eq!(
            lines("> one\n>\n> two\n\nafter"),
            ["│ one", "│ ", "│ two", "", "after", ""]
        );
        assert_eq!(
            lines("- one\n\n  more\n\n- two"),
            ["• one", "", "  more", "", "• two", ""]
        );
        assert_eq!(
            lines("- [x] done\n- [ ] open\n- plain"),
            ["[x] done", "[ ] open", "• plain", ""]
        );
        assert_eq!(
            lines("- a\n  - b\n    - c\n      - d"),
            ["• a", "  ◦ b", "    ▪ c", "      • d", ""]
        );
    }

    #[test]
    fn table_cells_keep_their_styles_and_columns_their_alignment() {
        let theme = Theme::default();
        let writer = written("| name | n | mid |\n|:--|--:|:-:|\n| `a` | 1 | x |\n| bb | 22 | yyy |");
        // The grid; the rows one under another, for a narrower pane, follow.
        assert_eq!(
            writer.texts()[..7],
            [
                "┌──────┬────┬─────┐",
                "│ name │  n │ mid │",
                "├──────┼────┼─────┤",
                "│ a    │  1 │  x  │",
                "├──────┼────┼─────┤",
                "│ bb   │ 22 │ yyy │",
                "└──────┴────┴─────┘",
            ]
        );
        // Each row starts with the frame's bar.
        let head = &writer.rows[1][1];
        assert_eq!((head.0.as_str(), head.1.flags), ("name", BOLD));
        let code = &writer.rows[3][1];
        assert_eq!((code.0.as_str(), code.1.foreground), ("a", Some(theme.code)));
    }

    #[test]
    fn links_say_where_they_go_and_images_what_they_are() {
        assert_eq!(
            lines("[site](https://x.test) <https://y.test> [top](#top)"),
            ["site (https://x.test) https://y.test top", ""]
        );
        assert_eq!(
            lines("![a chart](c.png) ![](d.png)"),
            ["[image: a chart] [image: d.png]", ""]
        );
        let quiet = Theme {
            link_destinations: false,
            ..Theme::default()
        };
        let mut writer = DocumentWriter::default();
        writer.markdown("[site](https://x.test)", &quiet);
        assert_eq!(writer.texts(), ["site", ""]);
    }

    #[test]
    fn footnotes_alerts_terms_and_front_matter_are_laid_out() {
        assert_eq!(
            lines("Text[^1].\n\n[^1]: The note."),
            ["Text[1].", "", "[1] The note.", ""]
        );
        let theme = Theme::default();
        let alert = written("> [!WARNING]\n> Careful.");
        assert_eq!(alert.texts(), ["│ Warning", "│ Careful.", ""]);
        assert_eq!(alert.rows[0][0].1.foreground, Some(theme.alerts[3]));
        assert_eq!(alert.rows[0][1].1.flags, BOLD);
        // An alert's text is the text color, not a quote's.
        assert_eq!(alert.rows[1][1].1.foreground, None);
        assert_eq!(
            lines("Term\n: What it means.\n\nAfter"),
            ["Term", "  What it means.", "", "After", ""]
        );
        assert_eq!(
            lines("---\ntitle: T\n---\n\n# Head {#id}"),
            ["title: T", "", "Head", ""]
        );
        assert_eq!(lines("Cost $x^2$ here"), ["Cost x^2 here", ""]);
    }

    #[test]
    fn html_comments_are_left_out_and_breaks_break() {
        assert_eq!(
            lines("<!-- hidden\nover lines -->\n\none<br>two <!-- no --> three\n\n<div>\nkept\n</div>"),
            ["one", "two  three", "", "<div>", "kept", "</div>", ""]
        );
    }

    #[test]
    fn code_and_rules_run_to_the_edge_and_plain_fences_have_no_label() {
        use nfm_egui::copy_document::CopyDocument;
        use nfm_egui::egui::Color32;
        assert_eq!(lines("```text\nplain\n```"), ["  plain", ""]);
        let theme = Theme::default();
        let mut writer = DocumentWriter::default();
        writer.markdown("```\ncode\n```\n\n---\n\nend", &theme);
        assert_eq!(writer.texts(), ["  code", "", "", "", "end", ""]);
        let layout = writer
            .finish()
            .layout(10, &nfm_egui::Cancellation::never())
            .unwrap();
        let appearance = nfm_egui::Appearance::default();
        let nfm_egui::Preview::Grid { cells, .. } = layout.viewport(0, 3, &appearance).unwrap()
        else {
            panic!("layouts page as grids");
        };
        // The code's background, and the rule, reach the last cell.
        assert_eq!(cells[9].background, theme.code_background.unwrap());
        assert_ne!(cells[19].background, theme.code_background.unwrap());
        assert!(cells[20].strikethrough && cells[29].strikethrough);
        assert_ne!(cells[29].foreground, Color32::TRANSPARENT);
    }

    #[test]
    fn inline_code_has_a_background_of_its_own() {
        let theme = Theme {
            inline_code_background: None,
            ..Theme::default()
        };
        let mut writer = DocumentWriter::default();
        writer.markdown("a `b` c\n\n```\nd\n```\n", &theme);
        let inline = &writer.rows[0][1];
        assert_eq!((inline.0.as_str(), inline.1.foreground), ("b", Some(theme.code)));
        assert_eq!(inline.1.background, None);
        // Fenced code keeps the background the theme gives code.
        let fenced = writer.rows.iter().flatten().find(|(text, _)| text.contains('d'));
        assert_eq!(fenced.unwrap().1.background, theme.code_background);
    }

    #[test]
    fn deeper_headings_differ_by_weight() {
        let flags = |markdown: &str| written(markdown).rows[0][0].1.flags;
        assert_eq!(flags("#### Four"), BOLD);
        assert_eq!(flags("##### Five"), BOLD | ITALIC);
        assert_eq!(flags("###### Six"), BOLD | FAINT);
    }

    #[test]
    fn line_ranges_cover_their_line() {
        let range = line_range(3, 10);
        assert_eq!((range.start.line, range.start.byte), (3, 0));
        assert_eq!((range.end.line, range.end.byte), (3, 9));
    }

    /// What copying rows `first..=last` of `writer`'s document gives, laid
    /// out `columns` wide: whole lines, or from the first cell of the first
    /// row to cell `to` of the last.
    fn copied(writer: DocumentWriter, columns: usize, first: u64, last: u64, to: Option<u32>) -> String {
        use nfm_egui::copy_document::CopyDocument;
        use nfm_egui::copy_mode::{CellPosition, CellRange, CopySelection};
        let layout = writer
            .finish()
            .layout(columns, &nfm_egui::Cancellation::never())
            .unwrap();
        layout
            .selection_text(&CopySelection {
                range: CellRange {
                    start: CellPosition { x: 0, y: first },
                    end: CellPosition { x: to.unwrap_or(0), y: last },
                },
                linewise: to.is_none(),
                trim: true,
                rectangle: false,
            })
            .unwrap()
    }
    fn copied_lines(markdown: &str, columns: usize, first: u64, last: u64) -> String {
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &Theme::default());
        copied(writer, columns, first, last, None)
    }

    #[test]
    fn whole_lines_are_copied_as_the_markdown_they_were_written_from() {
        let markdown = "# Title\n\nSome *text* and\nmore **text**.\n\n- one two three four\n  - inner\n- [x] done\n\n> quoted\n> words\n\nlast";
        // Rows at 12 wide: Title, a gap, the paragraph in three, a gap, the
        // first item in two, the inner one, the task, a gap, the quote in
        // two, a gap, and the last line.
        assert_eq!(
            laid_out(markdown, 12)
                .into_iter()
                .map(|(_, text)| text)
                .collect::<Vec<_>>(),
            [
                "Title",
                "",
                "Some text",
                "and more",
                "text.",
                "",
                "• one two",
                "three four",
                "  ◦ inner",
                "[x] done",
                // The bar of a quote runs through the gap before it.
                "│",
                "│ quoted",
                "words",
                "",
                "last",
                ""
            ]
        );
        let copy = |first, last| copied_lines(markdown, 12, first, last);
        assert_eq!(copy(0, 0), "# Title\n");
        // Any row of a paragraph is the paragraph, with its emphasis.
        assert_eq!(copy(3, 3), "Some *text* and\nmore **text**.\n");
        // A row that hangs is its line, once, with the marker it was given.
        assert_eq!(copy(7, 7), "- one two three four\n");
        assert_eq!(copy(8, 9), "  - inner\n- [x] done\n");
        assert_eq!(copy(11, 12), "> quoted\n> words\n");
        // Lines copied together come with what is between them.
        assert_eq!(copy(0, 4), "# Title\n\nSome *text* and\nmore **text**.\n");
        assert_eq!(copy(0, 15), format!("{markdown}\n"));
        // A gap alone is an empty line.
        assert_eq!(copy(1, 1), "\n");
    }

    #[test]
    fn part_of_a_line_is_copied_as_it_is_shown_and_lines_from_two_as_markdown() {
        let markdown = "Some **bold** text\n\n- item";
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &Theme::default());
        assert_eq!(copied(writer, 40, 0, 0, Some(8)), "Some bold");
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &Theme::default());
        // From one line into another: both, whole.
        assert_eq!(copied(writer, 40, 0, 2, Some(0)), "Some **bold** text\n\n- item");
    }

    #[test]
    fn tables_code_and_alerts_are_copied_as_they_were_written() {
        let table = "| name | n |\n|:--|--:|\n| `a` | 1 |\n| bb | 22 |";
        // The rows of its frame: the top, the head, the line under it, a
        // row, a line between, a row, the bottom.
        assert_eq!(copied_lines(table, 40, 0, 6), format!("{table}\n"));
        assert_eq!(copied_lines(table, 40, 1, 5), format!("{table}\n"));
        assert_eq!(copied_lines(table, 40, 2, 2), "|:--|--:|\n");
        assert_eq!(copied_lines(table, 40, 3, 3), "| `a` | 1 |\n");
        // A line between two rows is nothing in the markdown.
        assert_eq!(copied_lines(table, 40, 4, 4), "\n");
        assert_eq!(copied_lines(table, 40, 3, 5), "| `a` | 1 |\n| bb | 22 |\n");
        // In a pane too narrow for it the rows are one under another: a,
        // n: 1, a gap, bb, n: 22. Each is still the row it was written as,
        // and the first comes with the head.
        assert_eq!(copied_lines(table, 6, 3, 4), "| bb | 22 |\n");
        assert_eq!(
            copied_lines(table, 6, 0, 1),
            "| name | n |\n|:--|--:|\n| `a` | 1 |\n"
        );
        assert_eq!(copied_lines(table, 6, 0, 4), format!("{table}\n"));

        let code = "```rust\nlet a = 1;\n\nlet b = 2;\n```\n\nafter";
        assert_eq!(copied_lines(code, 40, 0, 0), "```rust\n");
        // Code is copied a line at a time, without its fences.
        assert_eq!(copied_lines(code, 40, 1, 1), "let a = 1;\n");
        assert_eq!(copied_lines(code, 40, 1, 3), "let a = 1;\n\nlet b = 2;\n");
        assert_eq!(copied_lines(code, 40, 0, 5), format!("{code}\n"));

        let alert = "> [!NOTE]\n> Take care.\n\n---\n\nTerm\n: Meaning";
        assert_eq!(copied_lines(alert, 40, 0, 0), "> [!NOTE]\n");
        assert_eq!(copied_lines(alert, 40, 0, 1), "> [!NOTE]\n> Take care.\n");
        assert_eq!(copied_lines(alert, 40, 3, 3), "---\n");
        assert_eq!(copied_lines(alert, 40, 5, 6), "Term\n: Meaning\n");
    }

    #[test]
    fn lines_a_host_writes_are_copied_as_shown_between_the_markdown() {
        let mut writer = DocumentWriter::default();
        writer.line_of("You", Style::default());
        writer.markdown("a *question*", &Theme::default());
        writer.line_of("Claude", Style::default());
        writer.markdown("- an\n- answer", &Theme::default());
        // You, the question, a gap, Claude, two items, a gap.
        assert_eq!(
            copied(writer, 40, 0, 5, None),
            "You\na *question*\nClaude\n- an\n- answer\n"
        );
    }

    #[test]
    fn a_table_too_wide_for_the_pane_is_its_rows_one_under_another() {
        let table = "| | first way | second |\n|--|--|--|\n| How | one two three four five | `x` |\n| Size | | big |";
        let text = |columns| laid_out(table, columns);
        // The grid is 43 cells wide in its frame, and a pane that wide shows
        // it. A head is over the middle of its column.
        assert_eq!(
            text(43),
            [
                row(0, &format!("┌──────┬{}┬────────┐", "─".repeat(25))),
                row(0, "│      │        first way        │ second │"),
                row(0, &format!("├──────┼{}┼────────┤", "─".repeat(25))),
                row(0, "│ How  │ one two three four five │ x      │"),
                row(0, &format!("├──────┼{}┼────────┤", "─".repeat(25))),
                row(0, &format!("│ Size │ {} │ big    │", " ".repeat(23))),
                row(0, &format!("└──────┴{}┴────────┘", "─".repeat(25))),
                row(0, ""),
            ]
        );
        // One narrower shows each row's first cell, then its others after
        // what the head names them, in lines that break between words. A
        // cell with nothing in it is left out.
        assert_eq!(
            text(24),
            [
                row(0, "How"),
                row(0, "  first way: one two"),
                row(4, "three four five"),
                row(0, "  second: x"),
                row(0, ""),
                row(0, "Size"),
                row(0, "  second: big"),
                row(0, ""),
            ]
        );
        assert_eq!(text(42).len(), 7);
        // A table with one column, or with no rows under its head, has
        // nothing to put under another.
        assert_eq!(
            lines("| a |\n|--|\n| b |"),
            ["┌───┐", "│ a │", "├───┤", "│ b │", "└───┘", ""]
        );
        assert_eq!(
            lines("| a | b |\n|--|--|"),
            ["┌───┬───┐", "│ a │ b │", "└───┴───┘", ""]
        );
    }
}
