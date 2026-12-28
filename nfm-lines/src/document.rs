//! A document as it is before it is laid out: lines as long as they are, and how each is
//! taken apart into those of a page.
use crate::{CELL, Span, Style};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub paragraphs: Vec<Paragraph>,
    /// What `Span::style` and `Paragraph::fill` are indices into, as those of a page are.
    pub styles: Vec<Style>,
}

/// A line of the document, which takes as many of a page as it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub spans: Vec<Span>,
    /// Whether a line ends between words, where there is a place for that.
    pub words: bool,
    /// What its lines after the first start with, such as the bar of a quote or the indent
    /// of a list. It is drawn, and is no part of the text.
    pub hang: Vec<Span>,
    /// The style of the cells after its end, or zero.
    pub fill: u16,
    /// How large its text is, in hundredths of the page's.
    pub size: u16,
    /// A thin line across the page under its text.
    pub rule: Option<[u8; 3]>,
    /// The room under its last line, in hundredths of a cell.
    pub space: u16,
    pub figure: Option<Drawing>,
}

/// A picture that is a line. It starts after what else is in that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawing {
    /// As in `Figure`.
    pub number: u64,
    /// How large it is if there is room for it, by a cell that is 20 high. It keeps its shape
    /// where there is not.
    pub size: [f32; 2],
}

impl Default for Paragraph {
    fn default() -> Self {
        Self { spans: Vec::new(), words: false, hang: Vec::new(), fill: 0, size: CELL as u16, rule: None, space: 0, figure: None }
    }
}
