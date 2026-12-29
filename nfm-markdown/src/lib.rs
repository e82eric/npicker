//! Builds documents a line at a time, and lays markdown out as them. They are plain data:
//! whoever shows one wraps its lines to the page's width.
use nfm_figure::Figure;
use nfm_lines::document::{Document, Drawing, Paragraph};
use nfm_lines::{CELL, Color, Span, Style, Styles, Text, Underline};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use std::sync::OnceLock;
use two_face::re_exports::syntect::easy::HighlightLines;
use two_face::re_exports::syntect::highlighting::FontStyle;
use two_face::re_exports::syntect::parsing::SyntaxSet;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Red, green and blue.
pub type Rgb = [u8; 3];

/// How markdown looks; `None` is the page's own color.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub text: Option<Rgb>,
    /// Headings by level, the last repeating for deeper levels.
    pub headings: Vec<Rgb>,
    /// How large headings are by level, in hundredths of the text. Deeper levels are as
    /// large as that.
    pub heading_sizes: Vec<u16>,
    /// The line across the page under a heading of the first two levels.
    /// `None` underlines the first level's text instead.
    pub heading_line: Option<Rgb>,
    /// The room under a heading, in hundredths of a row, in place of the blank row that
    /// is there with none. It is nearer to what it is the heading of than to what is above.
    pub heading_space: u16,
    /// Inline code, and fenced code that isn't highlighted.
    pub code: Rgb,
    pub code_background: Option<Rgb>,
    /// Behind inline code, which fenced code does not share: many to a
    /// paragraph are loud with both a color and a background.
    pub inline_code_background: Option<Rgb>,
    /// The bat theme fenced code is highlighted with, such as `gruvbox-dark`; `None`,
    /// an unknown theme, or a language bat doesn't know leaves it in `code`.
    pub code_theme: Option<String>,
    pub link: Rgb,
    pub quote: Rgb,
    pub marker: Rgb,
    /// The bars and titles of alerts: note, tip, important, warning, caution.
    pub alerts: [Rgb; 5],
    /// Whether a link's address is shown after its text.
    pub link_destinations: bool,
    /// What diagrams are drawn in. `None` is for who shows no figures: a fence of `svg` is
    /// code then, and a picture its description.
    pub figures: Option<nfm_figure::Colors>,
}

/// The files a document can show pictures from: the bytes of the one a
/// picture's address names, if there is one.
pub type Files<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

impl Default for Theme {
    fn default() -> Self {
        Self {
            text: None,
            headings: vec![[0xfa, 0xbd, 0x2f], [0x83, 0xa5, 0x98], [0x8e, 0xc0, 0x7c]],
            heading_sizes: Vec::new(),
            heading_line: None,
            heading_space: 0,
            code: [0xfe, 0x80, 0x19],
            code_background: Some([0x32, 0x30, 0x2f]),
            inline_code_background: Some([0x32, 0x30, 0x2f]),
            code_theme: Some("gruvbox-dark".into()),
            link: [0x83, 0xa5, 0x98],
            quote: [0xa8, 0x99, 0x84],
            marker: [0xa8, 0x99, 0x84],
            alerts: [
                [0x83, 0xa5, 0x98],
                [0xb8, 0xbb, 0x26],
                [0xd3, 0x86, 0x9b],
                [0xfa, 0xbd, 0x2f],
                [0xfb, 0x49, 0x34],
            ],
            link_destinations: true,
            figures: None,
        }
    }
}

fn of(color: Option<Rgb>) -> Color {
    color.map_or(Color::Default, Color::Rgb)
}

/// How the lines being written are laid out: see `Paragraph`. They break between words
/// unless they are told not to.
#[derive(Clone)]
struct Format {
    words: bool,
    hang: Vec<(String, Style)>,
    fill: Option<Style>,
    size: u16,
    rule: Option<Rgb>,
    space: u16,
}

impl Default for Format {
    fn default() -> Self {
        Self {
            words: true,
            hang: Vec::new(),
            fill: None,
            size: CELL as u16,
            rule: None,
            space: 0,
        }
    }
}

/// About the most bytes of a document with its figures. A short text can be far more when
/// it is laid out: the cells of a table are as wide as its widest.
const MOST: usize = if cfg!(test) { 1 << 20 } else { 64 << 20 };
const TOO_LARGE: &str = "[the rest is not shown: the page is too large]";

/// Writes a document a line at a time, as far as there is room for it.
#[derive(Default)]
pub struct DocumentWriter {
    document: Document,
    styles: Styles,
    figures: Vec<Figure>,
    /// About the bytes of both.
    taken: usize,
    current: Vec<(String, Style)>,
    /// Whether the last line ended was empty, so blank lines don't repeat.
    blank: bool,
    /// The length in bytes of the last line ended.
    last_len: usize,
    format: Format,
    /// The lines ended, for tests.
    #[cfg(test)]
    rows: Vec<Vec<(String, Style)>>,
}

impl DocumentWriter {
    /// The index of the line being written.
    pub fn line(&self) -> usize {
        self.document.paragraphs.len()
    }

    /// The length in bytes of the last line ended, for a range that ends there.
    pub fn last_line_len(&self) -> usize {
        self.last_len
    }

    /// Each line's text so far.
    #[cfg(test)]
    pub(crate) fn texts(&self) -> Vec<String> {
        let text = |row: &Vec<(String, Style)>| row.iter().map(|(text, _)| text.as_str()).collect();
        self.rows.iter().map(text).collect()
    }

    /// Has the lines ended from here this large, in hundredths of the text.
    fn set_size(&mut self, size: u16) {
        self.format.size = size;
    }

    /// What the lines ended from here have under them: a line across the page, and room.
    fn set_foot(&mut self, rule: Option<Rgb>, space: u16) {
        (self.format.rule, self.format.space) = (rule, space);
    }

    /// Whether the lines ended from here break between words rather than
    /// wherever the row ends.
    fn set_word_wrap(&mut self, words: bool) {
        self.format.words = words;
    }

    /// What the rows after the first start with, of the lines ended from
    /// here: an indent the line's text hangs under.
    fn set_hang(&mut self, hang: Vec<(String, Style)>) {
        self.format.hang = hang;
    }

    /// Styles the cells from the end of the lines ended from here to the
    /// page's edge.
    fn set_fill(&mut self, fill: Option<Style>) {
        self.format.fill = fill;
    }

    /// Appends `text` to the current line; tabs become spaces, and what is no text is
    /// dropped, line breaks too.
    pub fn push(&mut self, text: &str, style: Style) {
        let text: String = text
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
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
        self.end_line_with(None);
    }

    fn end_line_with(&mut self, figure: Option<Drawing>) {
        let line = std::mem::take(&mut self.current);
        if self.is_full() {
            return;
        }
        #[cfg(test)]
        self.rows.push(line.clone());
        self.blank = line.is_empty() && figure.is_none();
        self.last_len = line.iter().map(|(text, _)| text.len()).sum();
        let Format {
            words,
            hang,
            fill,
            size,
            rule,
            space,
        } = self.format.clone();
        let paragraph = Paragraph {
            spans: self.spans(&line),
            words,
            hang: self.spans(&hang),
            fill: fill.map_or(0, |fill| self.styles.place(fill)),
            size,
            rule,
            space,
            figure,
        };
        let text = |span: &Span| match &span.text {
            Text::Narrow(text) | Text::Wide(text) | Text::Cluster { text, .. } => text.len(),
            Text::Blank(_) | Text::Filler => 0,
        };
        let spans = paragraph.spans.iter().chain(&paragraph.hang);
        let bytes = spans.map(|span| size_of::<Span>() + text(span));
        let bytes = size_of::<Paragraph>() + bytes.sum::<usize>();
        self.document.paragraphs.push(paragraph);
        self.takes(bytes);
    }

    /// Counts so many bytes more. When they are too many the document ends there, and
    /// says so.
    fn takes(&mut self, bytes: usize) {
        self.taken += bytes;
        if self.is_full() {
            let spans = self.spans(&[(TOO_LARGE.into(), Style::default())]);
            self.document.paragraphs.push(Paragraph {
                spans,
                words: true,
                ..Paragraph::default()
            });
        }
    }

    /// Whether nothing more is written.
    fn is_full(&self) -> bool {
        self.taken > MOST
    }

    fn spans(&mut self, text: &[(String, Style)]) -> Vec<Span> {
        let mut spans = Vec::new();
        for (text, style) in text {
            let style = self.styles.place(*style);
            for grapheme in text.graphemes(true) {
                let single = grapheme.chars().nth(1).is_none();
                let text = match (UnicodeWidthStr::width(grapheme).clamp(1, 2), single) {
                    (1, true) => Text::Narrow(grapheme.into()),
                    (_, true) => Text::Wide(grapheme.into()),
                    (cells, false) => Text::Cluster {
                        text: grapheme.into(),
                        cells: cells as u8,
                    },
                };
                nfm_lines::push(
                    &mut spans,
                    Span {
                        style,
                        link: 0,
                        text,
                    },
                );
            }
        }
        spans
    }

    /// Ends the current line as `figure`, after what the line starts with.
    fn figure(&mut self, figure: Figure) {
        self.takes(figure.bytes());
        if self.is_full() {
            return;
        }
        let drawing = Drawing {
            number: self.figures.len() as u64,
            size: figure.size,
        };
        self.figures.push(figure);
        self.end_line_with(Some(drawing));
    }

    /// Ends the current line with a rule in `style` from its end to the
    /// page's edge.
    fn rule(&mut self, style: Style) {
        let fill = Style {
            flags: style.flags | Style::STRIKETHROUGH,
            ..style
        };
        let fill = self.format.fill.replace(fill);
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
        if !self.document.paragraphs.is_empty() && !self.blank {
            self.end_line();
        }
    }

    /// A whole line of `text` in `style`.
    pub fn line_of(&mut self, text: &str, style: Style) {
        self.finish_line();
        self.push(text, style);
        self.end_line();
    }

    /// Lays out `markdown` from the start of a line. The pictures in it are those of
    /// `files`. One that is not there, or is no picture, is its description.
    pub fn markdown(&mut self, markdown: &str, theme: &Theme, files: Files<'_>) {
        self.finish_line();
        Markdown::new(self, theme, files).render(markdown);
    }

    /// The document, and its figures: `Drawing::number` is the place of one among them.
    pub fn finish(mut self) -> (Document, Vec<Figure>) {
        self.finish_line();
        self.document.styles = self.styles.list;
        (self.document, self.figures)
    }
}

/// What `markdown` is made of, as it is read here.
pub fn events(markdown: &str) -> Parser<'_> {
    let mut options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_HEADING_ATTRIBUTES;
    // The parser would take the text between any two rules for front matter.
    if markdown.starts_with("---") {
        options |= Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    }
    Parser::new_ext(markdown, options)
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
    Quote { bar: Rgb, plain: bool },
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
    /// Where in `Markdown::linked` its text starts.
    from: usize,
    image: bool,
}
/// A picture there is a file for, whose description is being read.
struct Picture<'a> {
    address: String,
    bytes: Vec<u8>,
    description: String,
    colors: &'a nfm_figure::Colors,
}

struct Markdown<'a> {
    out: &'a mut DocumentWriter,
    theme: &'a Theme,
    files: Files<'a>,
    picture: Option<Picture<'a>>,
    /// The fence of `svg` being read, and what it is drawn in.
    svg: Option<(String, &'a nfm_figure::Colors)>,
    flags: u8,
    heading: Option<HeadingLevel>,
    /// Those that are open, one in the other, and the text shown for the outermost so far.
    links: Vec<Link>,
    linked: String,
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
    /// The last line is a heading with its own room under it, which the next
    /// block has in place of the blank line.
    headed: bool,
    /// The last line is a paragraph's or a list's text, which a diagram goes
    /// right under: it has a margin of its own.
    told: bool,
    /// Inside an HTML comment, which can end in a later piece of HTML.
    comment: bool,
    /// Inside a front matter block.
    metadata: bool,
    /// Inside a definition list's term.
    term: bool,
}
#[derive(Default)]
struct Table {
    alignments: Vec<Alignment>,
    /// Rows of cells of styled text.
    rows: Vec<Vec<Vec<(String, Style)>>>,
    head_rows: usize,
}

fn cell_width(cell: &[(String, Style)]) -> usize {
    cell.iter()
        .map(|(text, _)| UnicodeWidthStr::width(text.as_str()))
        .sum()
}

impl<'a> Markdown<'a> {
    fn new(out: &'a mut DocumentWriter, theme: &'a Theme, files: Files<'a>) -> Self {
        Self {
            out,
            theme,
            files,
            picture: None,
            svg: None,
            flags: 0,
            heading: None,
            links: Vec::new(),
            linked: String::new(),
            code_block: false,
            highlighter: None,
            blocks: Vec::new(),
            marker: None,
            table: None,
            gap: false,
            headed: false,
            told: false,
            comment: false,
            metadata: false,
            term: false,
        }
    }

    fn render(mut self, markdown: &str) {
        for event in events(markdown) {
            self.event(event);
            if self.out.is_full() {
                break;
            }
        }
        self.out.finish_line();
        self.out.set_hang(Vec::new());
        self.out.set_word_wrap(true);
        self.out.set_fill(None);
        if self.gap {
            self.out.blank_line();
        }
    }

    fn style(&self) -> Style {
        let mut style = Style {
            foreground: of(self.theme.text),
            flags: self.flags,
            ..Default::default()
        };
        if let Some(level) = self.heading {
            let index = level as usize - 1;
            style.foreground = of(self
                .theme
                .headings
                .get(index)
                .or(self.theme.headings.last())
                .copied());
            // The levels past the sizes and colors are told apart by weight.
            style.flags |= match level {
                HeadingLevel::H4 => Style::BOLD | Style::ITALIC,
                HeadingLevel::H5 => Style::ITALIC,
                HeadingLevel::H6 => Style::BOLD | Style::FAINT,
                _ => Style::BOLD,
            };
            if level == HeadingLevel::H1 && self.theme.heading_line.is_none() {
                style.underline = Underline::Single;
            }
        } else if !self.links.is_empty() {
            style.foreground = Color::Rgb(self.theme.link);
            style.underline = Underline::Single;
        } else if self
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Quote { plain: true, .. }))
        {
            style.foreground = Color::Rgb(self.theme.quote);
        }
        if self.term {
            style.flags |= Style::BOLD;
        }
        style
    }

    fn marker_style(&self) -> Style {
        Style {
            foreground: Color::Rgb(self.theme.marker),
            ..Default::default()
        }
    }

    fn code_style(&self) -> Style {
        Style {
            foreground: Color::Rgb(self.theme.code),
            background: of(self.theme.code_background),
            ..Default::default()
        }
    }

    /// The background of a code block's rows, out to the pane's edge.
    fn code_fill(&self) -> Option<Style> {
        self.theme.code_background.map(|background| Style {
            background: Color::Rgb(background),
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
                        foreground: Color::Rgb(*bar),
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
        self.told = false;
        let headed = std::mem::take(&mut self.headed);
        if std::mem::take(&mut self.gap) && !headed && !self.out.document.paragraphs.is_empty() {
            if self.quoted() {
                // The quote's bar runs through the gap.
                for (text, style) in &indent {
                    self.out.push(text, *style);
                }
                self.out.end_line();
            } else {
                self.out.blank_line();
            }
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

    fn link_text(&mut self, text: &str) {
        if !self.links.is_empty() {
            self.linked.push_str(text);
        }
    }

    /// Text a reader sees, which a link around it is shown for.
    fn shown(&mut self, text: &str, style: Style) {
        self.link_text(text);
        self.inline(text, style);
    }

    fn text(&mut self, text: &str) {
        let style = self.style();
        self.shown(text, style);
    }

    /// Whether the line being written is in a quote, and starts with its bar.
    fn quoted(&self) -> bool {
        self.blocks
            .iter()
            .any(|block| matches!(block, Block::Quote { .. }))
    }

    /// Ends the block being written, leaving a blank line before the next.
    fn end_block(&mut self) {
        self.out.finish_line();
        self.gap = true;
        self.headed = false;
        self.told = false;
    }

    fn event(&mut self, event: Event<'_>) {
        if let Some(picture) = &mut self.picture {
            match event {
                Event::End(TagEnd::Image) => self.end_picture(),
                Event::Text(text) | Event::Code(text) => picture.description.push_str(&text),
                Event::SoftBreak | Event::HardBreak => picture.description.push(' '),
                _ => {}
            }
            return;
        }
        if let Some((svg, _)) = &mut self.svg {
            match event {
                Event::End(TagEnd::CodeBlock) => self.end_svg(),
                Event::Text(text) => svg.push_str(&text),
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) if self.code_block => self.code_lines(&text),
            Event::Text(text) if self.metadata => self.metadata_lines(&text),
            Event::Text(text) => self.text(&text),
            Event::Code(code) | Event::InlineMath(code) | Event::DisplayMath(code) => {
                let style = Style {
                    background: of(self.theme.inline_code_background),
                    ..self.code_style()
                };
                self.shown(&code, style);
            }
            Event::Html(html) => self.html(&html, true),
            Event::InlineHtml(html) => self.html(&html, false),
            // After a figure, which ended its line.
            Event::SoftBreak if self.table.is_none() && self.out.current.is_empty() => {}
            Event::SoftBreak => self.text(" "),
            Event::HardBreak if self.table.is_some() => self.text(" "),
            Event::HardBreak => {
                self.begin_line();
                self.out.end_line();
            }
            Event::Rule => {
                self.out.finish_line();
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
                    foreground: Color::Rgb(self.theme.link),
                    ..Default::default()
                };
                self.shown(&format!("[{name}]"), style);
            }
        }
    }

    /// A figure on lines of its own, in the blocks it is in.
    fn figure(&mut self, figure: Figure) {
        self.out.finish_line();
        self.begin_line();
        self.out.figure(figure);
    }

    /// The picture whose description was read. What is not one is said as a
    /// picture there is no file for is, with why.
    fn end_picture(&mut self) {
        let Some(picture) = self.picture.take() else {
            return;
        };
        let Picture {
            address,
            bytes,
            description,
            colors,
        } = picture;
        let path = address.split(['?', '#']).next().unwrap_or_default();
        match Figure::file(&bytes, path, colors) {
            Ok(figure) => {
                self.link_text(&description);
                self.figure(figure);
            }
            Err(error) => {
                let style = self.marker_style();
                let said = if description.is_empty() {
                    &address
                } else {
                    &description
                };
                self.inline(&format!("[image: {said}: {error}]"), style);
            }
        }
    }

    /// The fence of `svg` that was read, drawn. One that is not an SVG is
    /// shown as the code it is, after why.
    fn end_svg(&mut self) {
        let Some((source, colors)) = self.svg.take() else {
            return;
        };
        match Figure::svg(&source, colors) {
            Ok(figure) => {
                self.gap &= !self.told;
                self.figure(figure);
            }
            Err(error) => {
                self.begin_line();
                let style = Style {
                    flags: Style::FAINT,
                    ..self.marker_style()
                };
                self.out.push(&format!("svg: {error}"), style);
                self.out.end_line();
                self.highlighter = highlighter("xml", self.theme.code_theme.as_deref());
                self.code_lines(&source);
                self.highlighter = None;
            }
        }
        self.end_block();
    }

    fn code_lines(&mut self, text: &str) {
        let style = self.code_style();
        for line in text.split_inclusive('\n') {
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
                            foreground: Color::Rgb([color.r, color.g, color.b]),
                            flags: if font.contains(FontStyle::BOLD) {
                                Style::BOLD
                            } else {
                                0
                            } | if font.contains(FontStyle::ITALIC) {
                                Style::ITALIC
                            } else {
                                0
                            },
                            underline: if font.contains(FontStyle::UNDERLINE) {
                                Underline::Single
                            } else {
                                Underline::None
                            },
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
            flags: Style::FAINT,
            ..self.marker_style()
        };
        for line in text.lines() {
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
            flags: Style::FAINT,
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
                let size = self.theme.heading_sizes.get(level as usize - 1).copied();
                self.begin_line();
                let line = self
                    .theme
                    .heading_line
                    .filter(|_| matches!(level, HeadingLevel::H1 | HeadingLevel::H2));
                let space = if self.quoted() {
                    0
                } else {
                    self.theme.heading_space
                };
                self.out.set_size(size.unwrap_or(CELL as u16));
                self.out.set_foot(line, space);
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
                self.begin_line();
                let style = Style {
                    foreground: Color::Rgb(color),
                    flags: Style::BOLD,
                    ..Default::default()
                };
                self.out.push(title, style);
                self.out.end_line();
            }
            Tag::CodeBlock(CodeBlockKind::Fenced(language))
                if self.theme.figures.is_some() && language.trim().eq_ignore_ascii_case("svg") =>
            {
                self.out.finish_line();
                self.svg = self
                    .theme
                    .figures
                    .as_ref()
                    .map(|colors| (String::new(), colors));
            }
            Tag::CodeBlock(kind) => {
                self.out.finish_line();
                if let CodeBlockKind::Fenced(language) = kind
                    && !language.is_empty()
                {
                    if !PLAIN_LANGUAGES.contains(&language.as_ref()) {
                        self.begin_line();
                        let style = Style {
                            flags: Style::FAINT,
                            background: of(self.theme.code_background),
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
            Tag::Emphasis => self.flags |= Style::ITALIC,
            Tag::Strong => self.flags |= Style::BOLD,
            Tag::Strikethrough => self.flags |= Style::STRIKETHROUGH,
            Tag::Link { dest_url, .. } => self.links.push(Link {
                destination: dest_url.to_string(),
                from: self.linked.len(),
                image: false,
            }),
            Tag::Image { dest_url, .. } => {
                // A heading or a table's cell has no room for one.
                if self.table.is_none()
                    && self.heading.is_none()
                    && let Some(colors) = &self.theme.figures
                    && let Some(bytes) = (self.files)(&dest_url)
                {
                    self.picture = Some(Picture {
                        address: dest_url.to_string(),
                        bytes,
                        description: String::new(),
                        colors,
                    });
                    return;
                }
                let style = self.marker_style();
                self.inline("[image: ", style);
                self.links.push(Link {
                    destination: dest_url.to_string(),
                    from: self.linked.len(),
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
            TagEnd::Paragraph => {
                // One that ends in a picture has ended its line.
                let told = !self.out.current.is_empty();
                self.end_block();
                self.told = told;
            }
            TagEnd::HtmlBlock => self.end_block(),
            TagEnd::Heading(_) => {
                self.heading = None;
                // Its own room is under it, and no blank row. A quote's bar
                // would have a break in that, and runs through a blank row.
                let roomy =
                    self.theme.heading_space > 0 && !self.out.current.is_empty() && !self.quoted();
                self.end_block();
                self.headed = roomy;
                self.out.set_size(CELL as u16);
                self.out.set_foot(None, 0);
            }
            TagEnd::BlockQuote(_) => {
                self.out.finish_line();
                self.blocks.pop();
                self.gap = true;
                self.told = false;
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
                self.told = true;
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
            TagEnd::Emphasis => self.flags &= !Style::ITALIC,
            TagEnd::Strong => self.flags &= !Style::BOLD,
            TagEnd::Strikethrough => self.flags &= !Style::STRIKETHROUGH,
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
        let text = &self.linked[link.from..];
        let destination = link.destination.as_str();
        let empty = text.is_empty();
        let said = destination == text || destination.strip_prefix("mailto:") == Some(text);
        if self.links.is_empty() {
            self.linked.clear();
        }
        let style = Style {
            flags: Style::FAINT,
            ..self.marker_style()
        };
        if link.image {
            if empty {
                let address = self.style();
                self.inline(&link.destination, address);
            }
            let style = self.marker_style();
            self.inline("]", style);
            return;
        }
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

    /// Cells padded to their column's widest, between bars, each column
    /// aligned as the table says.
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
        for (index, row) in table.rows.iter().enumerate() {
            if self.out.is_full() {
                return;
            }
            self.begin_line();
            // A row keeps its columns, so it breaks where the pane ends.
            self.out.set_word_wrap(false);
            for (column, width) in widths.iter().enumerate() {
                if column > 0 {
                    self.out.push(" │ ", bar);
                }
                let cell = row.get(column).map_or(&[][..], Vec::as_slice);
                let pad = width - cell_width(cell);
                let (before, after) = match table.alignments.get(column) {
                    Some(Alignment::Right) => (pad, 0),
                    Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                self.out.push(&" ".repeat(before), plain);
                for (text, style) in cell {
                    let style = Style {
                        flags: style.flags
                            | if index < table.head_rows {
                                Style::BOLD
                            } else {
                                0
                            },
                        ..*style
                    };
                    self.out.push(text, style);
                }
                if column + 1 < widths.len() {
                    self.out.push(&" ".repeat(after), plain);
                }
            }
            self.out.end_line();
            if index + 1 == table.head_rows {
                self.begin_line();
                self.out.set_word_wrap(false);
                let rule: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
                self.out.push(&rule.join("─┼─"), bar);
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
        writer.markdown(markdown, &Theme::default(), &|_| None);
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
    fn lines_of_no_markdown_are_among_it_and_break_between_words() {
        let mut writer = DocumentWriter::default();
        writer.markdown("```\ncode\n```", &Theme::default(), &|_| None);
        assert_eq!(writer.line(), 2);
        writer.line_of("typed\u{1b} – so", Style::default());
        // What was dropped is not counted.
        assert_eq!((writer.line(), writer.last_line_len()), (3, "typed – so".len()));
        let words: Vec<_> = writer.finish().0.paragraphs.iter().map(|line| line.words).collect();
        assert_eq!(words, [false, true, true]);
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
        assert_eq!(
            lines("| a | bee |\n|---|---|\n| cc | d |"),
            ["a  │ bee", "───┼────", "cc │ d", ""]
        );
    }

    #[test]
    fn styles_follow_emphasis_headings_and_code() {
        let theme = Theme::default();
        let rows = written("## Head\n\n**bold** `x` [link](u)").rows;
        let (heading, style) = &rows[0][0];
        assert_eq!(heading, "Head");
        assert_eq!(style.foreground, Color::Rgb(theme.headings[1]));
        assert_eq!(style.flags, Style::BOLD);
        let body: Vec<_> = rows[2]
            .iter()
            .map(|(text, style)| (text.as_str(), style.flags, style.foreground))
            .collect();
        assert_eq!(
            body,
            [
                ("bold", Style::BOLD, Color::Default),
                (" ", 0, Color::Default),
                ("x", 0, Color::Rgb(theme.code)),
                (" ", 0, Color::Default),
                ("link", 0, Color::Rgb(theme.link)),
                (" (u)", Style::FAINT, Color::Rgb(theme.marker)),
            ]
        );
    }

    /// The distinct colors on the code line `fn main() {}` fenced as `fence`.
    fn code_colors(fence: &str, theme: Theme) -> Vec<Color> {
        let mut writer = DocumentWriter::default();
        writer.markdown(&format!("```{fence}\nfn main() {{}}\n```"), &theme, &|_| {
            None
        });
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
        let plain = Color::Rgb(theme.code);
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
        writer.markdown("```rust\nlet x = 1;\n```", &theme, &|_| None);
        let line = &writer.rows[1];
        let text: String = line.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(text, "  let x = 1;");
        assert!(
            line.iter()
                .all(|(_, s)| s.background == of(theme.code_background))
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
        let writer =
            written("| name | n | mid |\n|:--|--:|:-:|\n| `a` | 1 | x |\n| bb | 22 | yyy |");
        assert_eq!(
            writer.texts(),
            [
                "name │  n │ mid",
                "─────┼────┼────",
                "a    │  1 │  x",
                "bb   │ 22 │ yyy",
                ""
            ]
        );
        let head = &writer.rows[0][0];
        assert_eq!((head.0.as_str(), head.1.flags), ("name", Style::BOLD));
        let code = &writer.rows[2][0];
        assert_eq!(
            (code.0.as_str(), code.1.foreground),
            ("a", Color::Rgb(theme.code))
        );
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
        writer.markdown("[site](https://x.test)", &quiet, &|_| None);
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
        assert_eq!(alert.rows[0][0].1.foreground, Color::Rgb(theme.alerts[3]));
        assert_eq!(alert.rows[0][1].1.flags, Style::BOLD);
        // An alert's text is the text color, not a quote's.
        assert_eq!(alert.rows[1][1].1.foreground, Color::Default);
        assert_eq!(
            lines("Term\n: What it means.\n\nAfter"),
            ["Term", "  What it means.", "", "After", ""]
        );
        assert_eq!(
            lines("---\ntitle: T\n---\n\n# Head {#id}"),
            ["title: T", "", "Head", ""]
        );
        assert_eq!(
            lines("Text\n\n---\n**Files**\n- a\n\n---"),
            ["Text", "", "", "", "Files", "", "• a", "", "", ""]
        );
        assert_eq!(lines("Cost $x^2$ here"), ["Cost x^2 here", ""]);
    }

    #[test]
    fn html_comments_are_left_out_and_breaks_break() {
        assert_eq!(
            lines(
                "<!-- hidden\nover lines -->\n\none<br>two <!-- no --> three\n\n<div>\nkept\n</div>"
            ),
            ["one", "two  three", "", "<div>", "kept", "</div>", ""]
        );
    }

    #[test]
    fn inline_code_has_a_background_of_its_own() {
        let theme = Theme {
            inline_code_background: None,
            ..Theme::default()
        };
        let mut writer = DocumentWriter::default();
        writer.markdown("a `b` c\n\n```\nd\n```\n", &theme, &|_| None);
        let inline = &writer.rows[0][1];
        assert_eq!(
            (inline.0.as_str(), inline.1.foreground),
            ("b", Color::Rgb(theme.code))
        );
        assert_eq!(inline.1.background, Color::Default);
        // Fenced code keeps the background the theme gives code.
        let fenced = writer
            .rows
            .iter()
            .flatten()
            .find(|(text, _)| text.contains('d'));
        assert_eq!(fenced.unwrap().1.background, of(theme.code_background));
    }

    #[test]
    fn deeper_headings_differ_by_weight() {
        let flags = |markdown: &str| written(markdown).rows[0][0].1.flags;
        assert_eq!(flags("### Three"), Style::BOLD);
        assert_eq!(flags("#### Four"), Style::BOLD | Style::ITALIC);
        assert_eq!(flags("##### Five"), Style::ITALIC);
        assert_eq!(flags("###### Six"), Style::BOLD | Style::FAINT);
    }

    /// Of a page that shows figures, as nterm's do.
    fn viewer() -> Theme {
        Theme {
            heading_sizes: vec![150, 120],
            heading_line: Some([1, 2, 3]),
            heading_space: 50,
            figures: Some(nfm_figure::Colors::default()),
            ..Theme::default()
        }
    }
    const SMALL: &str = r#"<svg viewBox="0 0 100 50"/>"#;
    fn files(name: &str) -> Option<Vec<u8>> {
        match name {
            "a.svg" => Some(SMALL.as_bytes().to_vec()),
            "broken.png" => Some(b"nothing".to_vec()),
            _ => None,
        }
    }
    /// Each line's text, with where its figure starts.
    fn shown(markdown: &str) -> Vec<String> {
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &viewer(), &files);
        writer.finish_line();
        let texts = writer.texts();
        let (document, figures) = writer.finish();
        let drawings = document.paragraphs.iter().map(|line| line.figure);
        assert_eq!(drawings.clone().flatten().count(), figures.len());
        let mut number = 0;
        let of = |(text, drawing): (String, Option<Drawing>)| match drawing {
            Some(drawing) => {
                assert_eq!((drawing.number, drawing.size), (number, [100.0, 50.0]));
                number += 1;
                text + "[]"
            }
            None => text,
        };
        texts.into_iter().zip(drawings).map(of).collect()
    }

    #[test]
    fn a_fence_of_svg_is_a_figure_right_under_text() {
        let svg = format!("```svg\n{SMALL}\n```");
        assert_eq!(
            shown(&format!("Before\n\n{svg}\n\nAfter")),
            ["Before", "[]", "", "After", ""]
        );
        for (above, lines) in [
            ("- one\n- two", vec!["• one", "• two", "[]", ""]),
            ("- one\n\n- two", vec!["• one", "", "• two", "[]", ""]),
            ("## Head", vec!["Head", "[]", ""]),
            // A blank line is under what is no text, or is a figure itself.
            ("> quoted", vec!["│ quoted", "", "[]", ""]),
            ("```\ncode\n```", vec!["  code", "", "[]", ""]),
            ("|a|\n|-|", vec!["a", "─", "", "[]", ""]),
            ("![said](a.svg)", vec!["[]", "", "[]", ""]),
            ("<p>html</p>", vec!["<p>html</p>", "", "[]", ""]),
        ] {
            assert_eq!(shown(&format!("{above}\n\n{svg}")), lines, "{above}");
        }
        // One that is none is its code, after why.
        let code = shown("```svg\n<svg>\n```\n");
        assert!(code[0].starts_with("svg: "), "{code:?}");
        assert_eq!(code[1], "  <svg>");
        // Who shows no figures shows what is written.
        assert_eq!(lines("```svg\n<svg/>\n```\n"), ["svg", "  <svg/>", ""]);
    }

    #[test]
    fn a_picture_with_a_file_is_a_figure_where_it_stands() {
        assert_eq!(
            shown("- One\n\n  ![said](a.svg)\n  and more"),
            ["• One", "", "  []", "  and more", ""]
        );
        // With no file, or in a heading or a table, it is its description.
        assert_eq!(shown("![said](b.svg)")[0], "[image: said]");
        assert_eq!(shown("|a|\n|-|\n|![said](a.svg)|")[2], "[image: said]");
        assert_eq!(shown("# ![said](a.svg)")[0], "[image: said]");
        // A file that is no picture says so.
        let broken = &shown("![said](broken.png)")[0];
        assert!(broken.starts_with("[image: said: "), "{broken}");
        let mut writer = DocumentWriter::default();
        writer.markdown("![said](a.svg)", &Theme::default(), &files);
        assert_eq!(writer.texts()[0], "[image: said]");
    }

    #[test]
    fn a_heading_has_its_size_a_line_and_room_under_it() {
        let forms = |markdown: &str| -> Vec<(String, u16, bool, u16)> {
            let mut writer = DocumentWriter::default();
            writer.markdown(markdown, &viewer(), &files);
            writer.finish_line();
            let texts = writer.texts();
            let forms = writer.finish().0.paragraphs.into_iter().zip(texts);
            forms
                .map(|(line, text)| (text, line.size, line.rule.is_some(), line.space))
                .collect()
        };
        let line = |text: &str, size, rule, space| (text.to_owned(), size, rule, space);
        let plain = |text: &str| line(text, 100, false, 0);
        assert_eq!(
            forms("# One\n\n## Two\n\n### Three\n\ntext\n\nnext"),
            [
                line("One", 150, true, 50),
                plain(""),
                line("Two", 120, true, 50),
                plain(""),
                line("Three", 100, false, 50),
                plain("text"),
                plain(""),
                plain("next"),
                plain(""),
            ]
        );
        // A quote's bar runs on through a blank line.
        let quoted = forms("> ## Two\n>\n> below");
        assert_eq!(
            quoted,
            [
                line("│ Two", 120, true, 0),
                plain("│ "),
                plain("│ below"),
                plain("")
            ]
        );
        // Whatever block follows it, there is no blank line.
        for block in [
            "- a",
            "> a",
            "```\na\n```",
            "|a|\n|-|",
            "<b>a</b>",
            "[^1]: a",
            "a\n: b",
        ] {
            assert_ne!(
                forms(&format!("## Two\n\n{block}"))[1],
                plain(""),
                "{block}"
            );
        }
        // One with no text is no line, and what is around it stays apart.
        assert_eq!(
            forms("above\n\n##\n\nbelow"),
            ["above", "", "below", ""].map(plain)
        );
    }

    #[test]
    fn text_is_as_many_cells_as_it_takes() {
        let mut writer = DocumentWriter::default();
        writer.push("a中\u{301}e\u{301}👩‍👩‍👧b\u{1b}\tc", Style::default());
        let (document, _) = writer.finish();
        let texts: Vec<_> = document.paragraphs[0]
            .spans
            .iter()
            .map(|span| span.text.clone())
            .collect();
        let cluster = |text: &str, cells| Text::Cluster {
            text: text.into(),
            cells,
        };
        assert_eq!(
            texts,
            [
                Text::Narrow("a".into()),
                cluster("中\u{301}", 2),
                cluster("e\u{301}", 1),
                cluster("👩‍👩‍👧", 2),
                Text::Narrow("b c".into())
            ]
        );
    }

    #[test]
    fn code_hangs_in_its_background_and_text_ends_between_words() {
        let theme = Theme::default();
        let mut writer = DocumentWriter::default();
        writer.markdown("- some text\n\n```\ncode\n```\n\n---\n", &theme, &files);
        let (document, _) = writer.finish();
        let [text, _, code, _, rule] = &document.paragraphs[..5] else {
            panic!()
        };
        let style = |place: u16| document.styles[usize::from(place) - 1];
        assert_eq!(
            (text.words, &text.hang[0].text, text.fill),
            (true, &Text::Narrow("  ".into()), 0)
        );
        assert_eq!(
            (code.words, &code.hang[0].text),
            (false, &Text::Narrow("  ".into()))
        );
        assert_eq!(style(code.fill).background, of(theme.code_background));
        assert_eq!(
            style(rule.fill),
            Style {
                foreground: Color::Rgb(theme.marker),
                flags: Style::STRIKETHROUGH,
                ..Style::default()
            }
        );
    }

    /// Each is only once in memory, however many it is in.
    #[test]
    fn the_text_of_a_picture_in_a_picture_is_that_of_both() {
        assert_eq!(
            lines("[a ![b ![](c)](d) e](f) ![](g)")[0],
            "a [image: b [image: c]] e (f) [image: g]"
        );
        assert_eq!(lines("[![x](a)y](xy)")[0], "[image: x]y");
        let deep = 20_000;
        let text = format!(
            "{}{}{}",
            "![".repeat(deep),
            "x".repeat(1 << 20),
            "](x)".repeat(deep)
        );
        let mut writer = DocumentWriter::default();
        let theme = Theme::default();
        let mut markdown = Markdown::new(&mut writer, &theme, &|_| None);
        let mut most = 0;
        for event in events(&text) {
            markdown.event(event);
            most = most.max(markdown.linked.capacity());
        }
        assert!((1 << 20..4 << 20).contains(&most), "{most}");
    }

    #[test]
    fn a_page_that_grows_too_large_ends_and_says_so() {
        let texts = |markdown: &str, files: Files<'_>| {
            let theme = Theme {
                figures: Some(nfm_figure::Colors::default()),
                ..Theme::default()
            };
            let mut writer = DocumentWriter::default();
            writer.markdown(markdown, &theme, files);
            assert!(writer.taken < MOST * 2);
            writer.line_of("a note", Style::default());
            let (document, figures) = writer.finish();
            let last = document.paragraphs.last().unwrap().spans[0].text.clone();
            (last, document.paragraphs.len(), figures.len())
        };
        let told = Text::Narrow(TOO_LARGE.into());
        // One wide cell in a table with many rows.
        let table = format!(
            "|a|b|\n|-|-|\n|{}|c|\n{}",
            "x".repeat(1 << 14),
            "|a|b|\n".repeat(1000)
        );
        let (last, lines, _) = texts(&table, &|_| None);
        assert!(last == told && lines < 100, "{lines} lines");
        // Quotes in quotes, whose bars are on each line.
        let (last, ..) = texts(
            &format!("{} {}", ">".repeat(500), "a\\\n".repeat(500)),
            &|_| None,
        );
        assert_eq!(last, told);
        // One picture many times.
        let mut picture = vec![0; 300 << 10];
        picture[..10].copy_from_slice(b"GIF89a\x09\0\x09\0");
        let (last, _, figures) = texts(&"![](a.gif)\n\n".repeat(1000), &|_| Some(picture.clone()));
        assert_eq!((last, figures), (told, 3));
        assert_eq!(
            texts("![](a.gif)", &|_| Some(picture.clone())).0,
            Text::Narrow("a note".into())
        );
    }
}
