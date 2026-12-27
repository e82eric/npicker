//! What is typed, as copy mode takes it.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// A key was pressed, or repeats. Letting go of one says nothing, nor does
    /// a key that only modifies others.
    Key { key: Key, modifiers: Modifiers },
    /// What the key before it typed, or what was typed without one.
    Text(String),
}

/// What is held while a key is pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    /// The Command key of a Mac.
    pub mac_cmd: bool,
}

impl Modifiers {
    pub const NONE: Self = Self { alt: false, ctrl: false, shift: false, mac_cmd: false };
    pub const ALT: Self = Self { alt: true, ..Self::NONE };
    pub const CTRL: Self = Self { ctrl: true, ..Self::NONE };
    pub const SHIFT: Self = Self { shift: true, ..Self::NONE };
}

/// A key by what it types, or else by where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    /// A letter, in upper case.
    Letter(char),
    /// Zero to nine.
    Digit(u8),
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    PageDown,
    PageUp,
    Enter,
    Escape,
    Backtick,
    CloseBracket,
    CloseCurlyBracket,
    Comma,
    Equals,
    Minus,
    OpenBracket,
    OpenCurlyBracket,
    Period,
    Plus,
    Questionmark,
    Quote,
    Semicolon,
    Slash,
    /// One that copy mode has no use for.
    Other,
}
