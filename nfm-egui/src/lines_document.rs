//! A document of plain data as one that is shown here.
use crate::egui::Color32;
use crate::styled_document::{
    ColumnStyleRun, DocumentBuilder, LineFormat, Style, StyledDocument,
};
use nfm_lines::document::Document;
use nfm_lines::{Color, Span, Style as Plain, Text, Underline};
use std::sync::Arc;

impl StyledDocument {
    /// Its lines are all of one size, and without figures.
    pub fn from_lines(document: &Document) -> Arc<Self> {
        let mut builder = DocumentBuilder::default();
        let style = |place: u16| {
            usize::from(place)
                .checked_sub(1)
                .map_or_else(Style::default, |at| style_of(&document.styles[at]))
        };
        for line in &document.paragraphs {
            let (mut text, mut columns, mut styles) = (String::new(), Vec::new(), Vec::new());
            let mut x = 0;
            for span in &line.spans {
                let start = x;
                let (said, cells) = said(span);
                // One codepoint of a cluster is not in a cell of its own.
                for part in said.chars() {
                    columns.extend(std::iter::repeat_n(x, part.len_utf8()));
                    x += cells;
                }
                if let Text::Cluster { cells, .. } = span.text {
                    x += u32::from(cells);
                }
                text.push_str(&said);
                styles.push(ColumnStyleRun {
                    columns: start..x,
                    style: style(span.style),
                });
            }
            let format = LineFormat {
                fill: (line.fill > 0).then(|| style(line.fill)),
                word_wrap: line.words,
                hang: line
                    .hang
                    .iter()
                    .map(|span| (said(span).0, style(span.style)))
                    .collect(),
            };
            // Every line here is well formed, so this cannot fail.
            let _ = builder.push_line(&text, &columns, &styles, &format);
        }
        builder.finish()
    }
}

/// The text of `span`, and how many cells each of its codepoints takes.
fn said(span: &Span) -> (String, u32) {
    match &span.text {
        Text::Narrow(text) => (text.clone(), 1),
        Text::Wide(text) => (text.clone(), 2),
        Text::Cluster { text, .. } => (text.clone(), 0),
        Text::Blank(cells) => (" ".repeat((*cells).into()), 1),
        Text::Filler => (" ".into(), 1),
    }
}

fn style_of(style: &Plain) -> Style {
    let color = |color| match color {
        Color::Rgb([red, green, blue]) => Some(Color32::from_rgb(red, green, blue)),
        Color::Default | Color::Palette(_) => None,
    };
    let flags = [
        (Plain::BOLD, 1),
        (Plain::ITALIC, 2),
        (Plain::STRIKETHROUGH, 4),
        (Plain::INVERSE, 8),
        (Plain::INVISIBLE, 16),
        (Plain::FAINT, 32),
    ];
    Style {
        foreground: color(style.foreground),
        background: color(style.background),
        underline_color: color(style.underline_color),
        flags: flags
            .iter()
            .filter(|(plain, _)| style.flags & plain != 0)
            .map(|(_, flag)| flag)
            .sum(),
        underline: style.underline != Underline::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy_document::CopyDocument;
    use nfm_markdown::{DocumentWriter, Theme};

    fn written(markdown: &str) -> Arc<StyledDocument> {
        let mut writer = DocumentWriter::default();
        writer.markdown(markdown, &Theme::default(), &|_| None);
        StyledDocument::from_lines(&writer.finish().0)
    }

    /// The rows `markdown` takes in a page `columns` cells wide: where each
    /// row's text starts, and the text.
    fn laid_out(markdown: &str, columns: usize) -> Vec<(u32, String)> {
        let layout = written(markdown)
            .layout(columns, &crate::Cancellation::never())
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
        // What takes two cells does so here too.
        assert_eq!(
            laid_out("中e\u{301}文 ab cd", 9),
            [row(0, "中e\u{301}文 ab"), row(0, "cd"), row(0, "")]
        );
    }

    #[test]
    fn code_and_rules_run_to_the_edge_and_have_their_styles() {
        let theme = Theme::default();
        let layout = written("```\ncode\n```\n\n---\n\n~~end~~")
            .layout(10, &crate::Cancellation::never())
            .unwrap();
        let crate::Preview::Grid { cells, .. } = layout
            .viewport(0, 5, &crate::Appearance::default())
            .unwrap()
        else {
            panic!("layouts page as grids");
        };
        let color = |[red, green, blue]: [u8; 3]| Color32::from_rgb(red, green, blue);
        // The code's background, and the rule, reach the last cell.
        assert_eq!(cells[9].background, color(theme.code_background.unwrap()));
        assert_eq!(cells[2].foreground, color(theme.code));
        assert_ne!(cells[19].background, cells[9].background);
        assert!(cells[20].strikethrough && cells[29].strikethrough);
        assert!(cells[40].strikethrough && !cells[43].strikethrough);
    }
}
