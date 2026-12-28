//! What drawing asks of a font. Its host answers it.

/// A codepoint of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Char {
    /// A space for a cell with nothing in it.
    pub codepoint: u32,
    /// Counted from where the text starts, and never less than the last. The codepoints
    /// of one character have the same, and after a character of two cells one is left out.
    pub cell: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Face {
    pub bold: bool,
    pub italic: bool,
}

/// A glyph, by its number in a font and the font's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Glyph {
    pub number: u32,
    pub font: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shaped {
    pub glyph: Glyph,
    /// The cell that it is drawn at, counted as in the text.
    pub cell: u16,
    /// How far from its place there, in pixels to the right and up.
    pub offset: [i16; 2],
}

/// How a glyph is fitted into its cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fit {
    /// What it is of: symbols are made as large as they can be. Zero to leave it
    /// as the font has it.
    pub codepoint: u32,
    /// The cells that the character takes, or zero if that is not known.
    pub cells: u8,
    /// The cells that it may be drawn over: one or two.
    pub room: u8,
}

/// In pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placed {
    /// In the texture.
    pub at: [u32; 2],
    /// Zero for a glyph that has no pixels.
    pub size: [u32; 2],
    /// From the left of its cell, and from the bottom of it up to its own top.
    pub offset: [i32; 2],
    /// In the texture of those with colors of their own.
    pub colored: bool,
}

/// What is drawn as part of a font and is no text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    Underline,
    DoubleUnderline,
    CurlyUnderline,
    DottedUnderline,
    DashedUnderline,
    Strikethrough,
    Overline,
    BlockCursor,
    HollowCursor,
    BarCursor,
    UnderlineCursor,
}

/// A font at the size that it is drawn in, with all it falls back to. It is asked for
/// everything once: see `Sheet`.
pub trait Fonts: Send + Sync {
    /// The width and the height of a cell, in pixels.
    fn cell(&self) -> [u32; 2];
    /// The glyphs of a text, from the left. It is of one face, and what joins in it may
    /// be joined: whoever asks takes it apart where that must not be.
    fn shape(&self, text: &[Char], face: Face) -> Result<Vec<Shaped>, String>;
    /// The same fonts for text that is `size` hundredths as large. The cell of that need not
    /// be so much larger to the pixel.
    fn sized(&self, size: u16) -> Result<Box<dyn Fonts>, String>;
    /// How many cells a character takes alone: none for one that goes on another, and at
    /// most two.
    fn width(&self, character: char) -> u8;
    /// The glyph of a character alone, as text and not as an emoji.
    fn find(&self, character: char) -> Option<Glyph>;
    /// Where a glyph is in its texture, which it is put in if it is not there. It stays
    /// there: a texture can grow, but what is in it keeps its place.
    fn place(&self, glyph: Glyph, fit: Fit) -> Result<Placed, String>;
    /// As `place`, for a line or a cursor over so many cells.
    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String>;
    /// Give `read` the pixels of a texture, and how many its side has. Of the one for
    /// glyphs of one color each is a byte, and of the one for those that have their own it
    /// is four: blue, green, red and alpha, in sRGB, with the colors multiplied by the
    /// alpha. Nothing is placed meanwhile.
    fn texture(&self, colored: bool, read: &mut dyn FnMut(u32, &[u8]));
}
