use crate::{
    Appearance, ItemsSource, Outcome, PagePainter, PageStack, Placement, PreviewProvider, PreviewRequest, SearchSnapshotProvider,
    SearchSortMode,
};
use crate::{
    preview::{self, Preview, PreviewWorker},
    session::{Session, Update},
};
use egui::{Context, Id, Key, Modifiers};
use nfm_picker_sources::structured::{StructuredStreamingSnapshot, structured_source};
use crate::icons::{IconCache, IconResolver, paint_icon};
use nfm_search_core::row::{
    RowAlign, RowFields, RowSlot, RowStyle, RowTemplate, SlotKind,
};
use nfm_search_core::search::resolve_match_positions;
use std::{
    borrow::Cow,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const PANEL_RADIUS: u8 = 8;
const PANEL_MARGIN: egui::Margin = egui::Margin::symmetric(18, 10);
const PANEL_BORDER: f32 = 1.0;
const PANEL_INSET_BOTTOM: f32 = PANEL_MARGIN.bottom as f32 + PANEL_BORDER;
pub(crate) const PANEL_FRAME_HEIGHT: f32 =
    (PANEL_MARGIN.top as f32 + PANEL_MARGIN.bottom as f32) + 2.0 * PANEL_BORDER;
pub(crate) const PANEL_FRAME_WIDTH: f32 =
    (PANEL_MARGIN.left as f32 + PANEL_MARGIN.right as f32) + 2.0 * PANEL_BORDER;
pub(crate) const DIVIDER_HEIGHT: f32 = 15.0;
// Existing query sizing allowance, independent of the panel's margins.
pub(crate) const QUERY_HEIGHT_ALLOWANCE: f32 = 4.0;
const RESULTS_OVERHEAD: f32 = PANEL_FRAME_HEIGHT + DIVIDER_HEIGHT + QUERY_HEIGHT_ALLOWANCE;
const PREVIEW_OVERHEAD: f32 = RESULTS_OVERHEAD + DIVIDER_HEIGHT;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    QueryBottom,
    QueryTop,
}
/// An interaction the host can override.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerTrigger {
    Key(Key),
    DoubleClick,
}
/// A picker command. Key bindings, the command palette and
/// [`Picker::execute`] all run commands; `Custom` commands are reported to
/// the host as [`PickerEvent::CustomAction`]. `Menu` and `Ask` commands open
/// a page of the palette that asks one more thing about the selected result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerAction {
    /// Open or close the command palette, which also lists key bindings.
    ToggleCommandPalette,
    /// Open or close the actions list: the command palette showing only the
    /// commands for the selected result.
    ToggleActions,
    TogglePreview,
    /// Enter or leave preview copy mode.
    TogglePreviewFocus,
    QuickSelect,
    /// Ask the host to copy the selected result.
    CopySelection,
    /// Copy the whole preview document.
    CopyPreviewDocument,
    ScrollPreviewPageUp,
    ScrollPreviewPageDown,
    ScrollPreviewLineUp,
    ScrollPreviewLineDown,
    /// Show or hide line numbers, like Vim's `number`. With relative
    /// numbers on, this switches between relative and hybrid.
    TogglePreviewLineNumbers,
    /// Show or hide relative line numbers, like Vim's `relativenumber`.
    /// With line numbers on, this switches between absolute and hybrid.
    ToggleRelativePreviewLineNumbers,
    /// Wrap plain-text previews at the pane width, or scroll them sideways.
    TogglePreviewWrap,
    ToggleFullPane,
    /// Bind a chord to this to remove its default command.
    Unbind,
    Custom(usize),
    /// Open the menu with this index among [`Picker::set_menus`]: a list
    /// of commands for the selected result, as a page of the palette.
    Menu(usize),
    /// Ask the question with this index among [`Picker::set_questions`]:
    /// a line of text about the selected result, as a page of the palette.
    /// What is typed is reported as [`PickerEvent::Answered`].
    Ask(usize),
}
impl PickerAction {
    /// Every built-in command, in command palette order.
    pub const BUILT_IN: [PickerAction; 15] = [
        Self::ToggleCommandPalette,
        Self::ToggleActions,
        Self::TogglePreview,
        Self::TogglePreviewFocus,
        Self::QuickSelect,
        Self::CopySelection,
        Self::CopyPreviewDocument,
        Self::ScrollPreviewPageUp,
        Self::ScrollPreviewPageDown,
        Self::ScrollPreviewLineUp,
        Self::ScrollPreviewLineDown,
        Self::TogglePreviewLineNumbers,
        Self::ToggleRelativePreviewLineNumbers,
        Self::TogglePreviewWrap,
        Self::ToggleFullPane,
    ];
    /// Stable name for host configuration, such as `"TogglePreview"`. `Unbind`
    /// is `"None"`; custom commands have no name.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::ToggleCommandPalette => "ToggleCommandPalette",
            Self::ToggleActions => "ToggleActions",
            Self::TogglePreview => "TogglePreview",
            Self::TogglePreviewFocus => "TogglePreviewFocus",
            Self::QuickSelect => "QuickSelect",
            Self::CopySelection => "CopySelection",
            Self::CopyPreviewDocument => "CopyPreviewDocument",
            Self::ScrollPreviewPageUp => "ScrollPreviewPageUp",
            Self::ScrollPreviewPageDown => "ScrollPreviewPageDown",
            Self::ScrollPreviewLineUp => "ScrollPreviewLineUp",
            Self::ScrollPreviewLineDown => "ScrollPreviewLineDown",
            Self::TogglePreviewLineNumbers => "TogglePreviewLineNumbers",
            Self::ToggleRelativePreviewLineNumbers => "ToggleRelativePreviewLineNumbers",
            Self::TogglePreviewWrap => "TogglePreviewWrap",
            Self::ToggleFullPane => "ToggleFullPane",
            Self::Unbind => "None",
            Self::Custom(_) | Self::Menu(_) | Self::Ask(_) => return None,
        })
    }
    /// The built-in command (or `Unbind`) with this [`name`](Self::name).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::BUILT_IN
            .into_iter()
            .chain([Self::Unbind])
            .find(|action| action.name() == Some(name))
    }
    /// Command palette title; custom commands use their binding's description.
    pub fn title(self) -> Option<&'static str> {
        Some(match self {
            Self::ToggleCommandPalette => "Command palette",
            Self::ToggleActions => "Actions for the selection",
            Self::TogglePreview => "Toggle preview",
            Self::TogglePreviewFocus => "Focus preview / query",
            Self::QuickSelect => "Quick Select preview",
            Self::CopySelection => "Copy selection",
            Self::CopyPreviewDocument => "Copy preview document",
            Self::ScrollPreviewPageUp => "Scroll preview up a page",
            Self::ScrollPreviewPageDown => "Scroll preview down a page",
            Self::ScrollPreviewLineUp => "Scroll preview up a line",
            Self::ScrollPreviewLineDown => "Scroll preview down a line",
            Self::TogglePreviewLineNumbers => "Toggle line numbers",
            Self::ToggleRelativePreviewLineNumbers => "Toggle relative line numbers",
            Self::TogglePreviewWrap => "Toggle preview line wrap",
            Self::ToggleFullPane => "Toggle full-pane picker",
            Self::Unbind | Self::Custom(_) | Self::Menu(_) | Self::Ask(_) => return None,
        })
    }
    /// What a built-in command acts on; a host's command says for itself.
    fn scope(self) -> CommandScope {
        match self {
            Self::ToggleCommandPalette
            | Self::ToggleActions
            | Self::TogglePreview
            | Self::ToggleFullPane
            | Self::Unbind => CommandScope::Picker,
            Self::CopySelection | Self::Custom(_) | Self::Menu(_) | Self::Ask(_) => {
                CommandScope::Selection
            }
            Self::TogglePreviewFocus
            | Self::QuickSelect
            | Self::CopyPreviewDocument
            | Self::ScrollPreviewPageUp
            | Self::ScrollPreviewPageDown
            | Self::ScrollPreviewLineUp
            | Self::ScrollPreviewLineDown
            | Self::TogglePreviewLineNumbers
            | Self::ToggleRelativePreviewLineNumbers
            | Self::TogglePreviewWrap => CommandScope::Preview,
        }
    }
    /// Whether a key repeat runs the command again. Egui also reports a press
    /// as a repeat when it never saw the key's release, so most commands accept
    /// repeats; these run once per physical press.
    fn repeats(self) -> bool {
        !matches!(
            self,
            Self::ToggleFullPane
                | Self::TogglePreviewLineNumbers
                | Self::ToggleRelativePreviewLineNumbers
                | Self::TogglePreviewWrap
                | Self::Unbind
                | Self::Custom(_)
        )
    }
}
#[derive(Clone, Debug)]
pub struct PickerBinding {
    pub trigger: PickerTrigger,
    pub modifiers: Modifiers,
    pub action: PickerAction,
    /// Superseded by [`PickerConfig::commands`], which is where a custom
    /// command's palette title belongs: pass `None`. A title here still lists
    /// a custom command that `commands` does not declare.
    pub description: Option<String>,
}
impl PickerBinding {
    fn key(key: Key, modifiers: Modifiers, action: PickerAction) -> Self {
        Self {
            trigger: PickerTrigger::Key(key),
            modifiers,
            action,
            description: None,
        }
    }
    fn shortcut_label(&self) -> String {
        let mut label = String::new();
        for (enabled, prefix) in [
            (self.modifiers.ctrl, "Ctrl+"),
            (self.modifiers.shift, "Shift+"),
            (self.modifiers.alt, "Alt+"),
            (self.modifiers.mac_cmd, "Cmd+"),
        ] {
            if enabled {
                label.push_str(prefix);
            }
        }
        label.push_str(match self.trigger {
            PickerTrigger::Key(Key::Slash) => "/",
            PickerTrigger::Key(Key::Questionmark) => "?",
            PickerTrigger::Key(Key::ArrowUp) => "Up",
            PickerTrigger::Key(Key::ArrowDown) => "Down",
            PickerTrigger::Key(Key::ArrowLeft) => "Left",
            PickerTrigger::Key(Key::ArrowRight) => "Right",
            PickerTrigger::Key(Key::PageUp) => "Page Up",
            PickerTrigger::Key(Key::PageDown) => "Page Down",
            PickerTrigger::Key(key) => key.name(),
            PickerTrigger::DoubleClick => "Double click",
        });
        label
    }
}
/// The picker's default key bindings. Host bindings replace these by chord;
/// bind a chord to [`PickerAction::Unbind`] to remove one.
pub fn default_bindings() -> Vec<PickerBinding> {
    use PickerAction::*;
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    [
        (Key::Slash, ctrl_shift, ToggleCommandPalette),
        // Shifted slash arrives as a question mark on some layouts.
        (Key::Questionmark, ctrl_shift, ToggleCommandPalette),
        (Key::Enter, Modifiers::CTRL, ToggleActions),
        (Key::P, Modifiers::CTRL, TogglePreview),
        (Key::Space, Modifiers::CTRL, TogglePreview),
        (Key::W, Modifiers::CTRL, TogglePreviewFocus),
        (Key::Space, Modifiers::ALT, QuickSelect),
        (Key::C, Modifiers::CTRL, CopySelection),
        (Key::C, ctrl_shift, CopyPreviewDocument),
        (Key::PageUp, Modifiers::CTRL, ScrollPreviewPageUp),
        (Key::PageDown, Modifiers::CTRL, ScrollPreviewPageDown),
        (Key::ArrowUp, Modifiers::CTRL, ScrollPreviewLineUp),
        (Key::ArrowDown, Modifiers::CTRL, ScrollPreviewLineDown),
        (Key::L, ctrl_shift, TogglePreviewLineNumbers),
        // As in VS Code's word wrap toggle.
        (Key::Z, Modifiers::ALT, TogglePreviewWrap),
        (Key::F, ctrl_shift, ToggleFullPane),
    ]
    .into_iter()
    .map(|(key, modifiers, action)| PickerBinding::key(key, modifiers, action))
    .collect()
}
fn resolved_bindings(bindings: Vec<PickerBinding>) -> Vec<PickerBinding> {
    let mut resolved = default_bindings();
    for binding in bindings {
        if let Some(existing) = resolved.iter_mut().find(|existing| {
            existing.trigger == binding.trigger
                && same_binding_modifiers(existing.modifiers, binding.modifiers)
        }) {
            *existing = binding;
        } else {
            resolved.push(binding);
        }
    }
    resolved.retain(|binding| binding.action != PickerAction::Unbind);
    resolved
}
/// A command palette row: a command, its title and its current keys.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PaletteRow {
    keys: String,
    title: String,
    action: PickerAction,
}
/// A page of the open command palette.
enum PalettePage {
    /// Commands to choose from: a picker over a Command/Keys table, so it
    /// searches, highlights, filters columns and completes like any
    /// structured source. `actions[i]` is the command on row `i`. The
    /// palette's own list is one, and so is a menu a command opens.
    List {
        picker: Box<Picker<StructuredStreamingSnapshot>>,
        actions: Vec<PickerAction>,
    },
    /// A line of text a command asks for: the question `ask`.
    Text { prompt: Box<crate::Prompt>, ask: usize },
}
/// The open command palette: its pages, of which the one on top shows and
/// has the keys. Escape comes back to the one beneath, and from the first
/// to the picker.
struct CommandPalette<T> {
    pages: PageStack<PalettePage>,
    /// The scope it lists, as the actions list; `None` lists every command.
    scope: Option<CommandScope>,
    /// How many of its pages are the palette's own list: one, or none when
    /// a command's page was opened with the palette closed.
    listed: usize,
    /// The result the pages commands opened are about: the one selected
    /// when the first of them opened. None while there are none.
    selection: Option<Selection<T>>,
}
impl<T> CommandPalette<T> {
    /// Take pages away as `outcome` says, and close the pickers among them.
    /// A page left to the palette's own list is about no result.
    fn left(&mut self, outcome: Outcome<PalettePage>) {
        for page in self.pages.apply(outcome) {
            if let PalettePage::List { mut picker, .. } = page {
                picker.close();
            }
        }
        if self.pages.len() <= self.listed {
            self.selection = None;
        }
    }
    /// The picker of the page on top, when that lists commands, with the
    /// command each of its rows is.
    #[cfg(test)]
    fn list(&mut self) -> (&mut Picker<StructuredStreamingSnapshot>, &[PickerAction]) {
        match self.pages.top_mut() {
            Some(PalettePage::List { picker, actions }) => (picker, actions),
            _ => panic!("the page on top lists no commands"),
        }
    }
}
/// What a page of the palette finished with, about the result the page was
/// opened on: reported in the frame it finished.
enum Finished<T> {
    /// A host's command was chosen from a menu.
    Custom { action: usize, selection: Selection<T> },
    /// A question was answered.
    Answered {
        ask: usize,
        text: String,
        selection: Selection<T>,
    },
}

/// A list of commands for the selected result, which a
/// [`PickerAction::Menu`] command opens as a page of the palette. Choosing
/// one runs it as choosing it in the palette does, for the result that was
/// selected when the menu opened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerMenu {
    /// What the commands are for: drawn before what is typed to find one.
    pub title: String,
    pub commands: Vec<PickerCommand>,
}
/// A line of text about the selected result, which a [`PickerAction::Ask`]
/// command asks for as a page of the palette.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerQuestion {
    /// Drawn before the text: what the text is for.
    pub prompt: String,
    /// Muted text in the box while it is empty.
    pub placeholder: String,
    /// The text the box starts with.
    pub initial: String,
}
/// Space between the palette and the edge of the picker it covers.
const PALETTE_MARGIN: f32 = 12.0;
/// Right-align numbers in `rect`, leaving its last cell as a separator;
/// left-aligned numbers start at its left edge.
fn paint_line_numbers(
    ui: &egui::Ui,
    rect: egui::Rect,
    numbers: &[Option<crate::preview_copy::GutterNumber>],
    sizes: &[preview::RowSize],
    appearance: &Appearance,
) {
    let typography = &appearance.typography;
    let row_height = typography.page_row(ui.ctx());
    let right = rect.right() - typography.cell_width.max(1.0);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    // Rows drawn larger than the text, such as headings, are taller: a
    // number is centered beside its row, at the text size.
    let spans = preview::row_spans(ui.ctx(), typography, sizes.iter().copied());
    for (y, number) in numbers.iter().enumerate() {
        let Some(number) = number else {
            continue;
        };
        let (font, color) = if number.current {
            (typography.bold.clone(), appearance.palette.text)
        } else {
            (typography.normal.clone(), appearance.palette.muted)
        };
        let y = match (spans.get(y), spans.last()) {
            (Some(span), _) => rect.top() + span.top + span.text / 2.0,
            // Past the rows whose sizes are known, rows are text-sized.
            (None, Some(last)) => {
                rect.top() + last.top + last.height + (y - spans.len()) as f32 * row_height + row_height / 2.0
            }
            (None, None) => rect.top() + (y as f32 + 0.5) * row_height,
        };
        let (x, align) = if number.left_aligned {
            (rect.left(), egui::Align2::LEFT_CENTER)
        } else {
            (right, egui::Align2::RIGHT_CENTER)
        };
        painter.text(egui::pos2(x, y), align, &number.text, font, color);
    }
}
fn same_binding_modifiers(a: Modifiers, b: Modifiers) -> bool {
    (a.ctrl, a.shift, a.alt, a.mac_cmd) == (b.ctrl, b.shift, b.alt, b.mac_cmd)
}
/// Preview gutter numbering. Numbers count logical lines: soft-wrapped
/// continuation rows are left blank, matching how `j`/`k` counts move.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewLineNumbers {
    #[default]
    Off,
    /// One-based line numbers.
    Absolute,
    /// Distance from the copy cursor's line while the preview is focused;
    /// absolute numbers otherwise. The cursor line shows 0.
    Relative,
    /// Relative numbers with the cursor line's absolute number (Vim's
    /// `number` + `relativenumber`); absolute numbers while unfocused.
    Hybrid,
}
/// Fewest digits the line-number gutter reserves, so that short documents
/// share one content width.
const MIN_LINE_NUMBER_DIGITS: usize = 3;
/// What a command acts on. The actions list shows the commands for the
/// selected result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandScope {
    /// The picker itself, such as showing its preview.
    Picker,
    /// The selected result.
    Selection,
    /// The preview.
    Preview,
}
/// A command as the command palette lists it: what it does, what it is
/// called, and what it acts on. Built-in commands and a host's own are declared alike, the built-in
/// ones by [`default_commands`]. A command needs no key: each binding to its
/// action gives it one, which its palette row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerCommand {
    pub action: PickerAction,
    pub title: String,
    pub scope: CommandScope,
}
impl PickerCommand {
    /// A host's command for the selected result: choosing it reports
    /// [`PickerEvent::CustomAction`] with `id`.
    pub fn custom(id: usize, title: impl Into<String>) -> Self {
        Self {
            action: PickerAction::Custom(id),
            title: title.into(),
            scope: CommandScope::Selection,
        }
    }
}
/// Every built-in command, in command palette order.
pub fn default_commands() -> Vec<PickerCommand> {
    PickerAction::BUILT_IN
        .into_iter()
        .filter_map(|action| {
            Some(PickerCommand {
                action,
                title: action.title()?.into(),
                scope: action.scope(),
            })
        })
        .collect()
}
/// The built-in commands, then the host's: one for an action already listed
/// gives it a new title and scope, where it is.
fn resolved_commands(commands: Vec<PickerCommand>) -> Vec<PickerCommand> {
    let mut resolved = default_commands();
    for command in commands {
        if command.action == PickerAction::Unbind {
            continue;
        }
        match resolved.iter_mut().find(|it| it.action == command.action) {
            Some(existing) => *existing = command,
            None => resolved.push(command),
        }
    }
    resolved
}
#[derive(Clone, Debug)]
pub struct PickerConfig {
    pub layout: Layout,
    /// Host metadata; the Ghostty-style panel has no separate title row.
    pub title: String,
    pub initial_query: String,
    /// The row the selection starts on, by its number in its source (the
    /// first member's, in a picker of several): where the rows found for
    /// `initial_query` have it, and on the first of them where they do not.
    /// A picker shown again is so left on the row it was left on.
    pub initial_row: Option<usize>,
    pub result_rows: usize,
    /// Hosts can enable this for theme/action lists that accept a single click.
    pub accept_on_click: bool,
    /// Override shared defaults with built-in actions or host custom actions.
    pub bindings: Vec<PickerBinding>,
    /// Commands to add to the built-in ones, in command palette order;
    /// `bindings` gives them keys. One for a built-in action retitles it.
    pub commands: Vec<PickerCommand>,
    pub preview_rows: usize,
    pub preview_visible: bool,
    pub preview_line_numbers: PreviewLineNumbers,
    /// Wrap plain-text previews at the pane width. Off, lines up to 4096
    /// cells scroll sideways. Providers that lay out their own pages, such as
    /// terminal output, are unaffected.
    pub preview_wrap: bool,
    pub sort: SearchSortMode,
    /// Drawn before the query.
    pub prompt: String,
    /// Muted text in the query box while it is empty.
    pub placeholder: String,
}
impl Default for PickerConfig {
    fn default() -> Self {
        Self {
            layout: Layout::QueryBottom,
            title: "Picker".into(),
            initial_query: String::new(),
            initial_row: None,
            result_rows: 7,
            accept_on_click: false,
            bindings: Vec::new(),
            commands: Vec::new(),
            preview_rows: 12,
            preview_visible: true,
            preview_line_numbers: PreviewLineNumbers::Off,
            preview_wrap: true,
            sort: SearchSortMode::Score,
            prompt: ">".into(),
            placeholder: String::new(),
        }
    }
}
#[derive(Clone)]
pub struct Selection<T> {
    pub item: T,
    pub text: String,
    /// Where the row is in its source.
    pub index: usize,
    /// Which of the picker's members the row is of: 0 in a picker of one
    /// source.
    pub member: usize,
    pub source_version: u64,
    /// The source the row is of, as it was searched.
    pub snapshot: Arc<dyn std::any::Any + Send + Sync>,
}
impl<T> Selection<T> {
    pub fn source_snapshot<S: Send + Sync + 'static>(&self) -> Option<Arc<S>> {
        self.snapshot.clone().downcast().ok()
    }
}
impl<T: std::fmt::Debug> std::fmt::Debug for Selection<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("item", &self.item)
            .field("text", &self.text)
            .field("index", &self.index)
            .field("member", &self.member)
            .field("source_version", &self.source_version)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Debug)]
pub enum PickerEvent<T> {
    Accepted(Selection<T>),
    CustomAction {
        action: usize,
        selection: Selection<T>,
    },
    /// What was typed for the question `ask`, a [`PickerAction::Ask`]
    /// command's, about the result that was selected when it was asked.
    Answered {
        ask: usize,
        text: String,
        selection: Selection<T>,
    },
    Cancelled,
}
pub struct PickerOutput<T> {
    /// Content paint commands were built this frame; this is not GPU presentation.
    pub preview_rendered: bool,
    /// Document identity of the worker preview drawn this frame.
    pub preview_selection: Option<(u64, usize)>,
    /// Host-rendered preview bounds in egui points; hidden while help is open.
    pub preview_rect: Option<egui::Rect>,
    pub event: Option<PickerEvent<T>>,
    frame_selection: Option<Selection<T>>,
    pub wants_keyboard: bool,
    pub busy: bool,
    pub matched: usize,
    pub total: usize,
    pub rect: egui::Rect,
}

impl<T> PickerOutput<T> {
    /// The event's owned selection, or the current selection captured this frame.
    /// Event selections retain their exact source snapshot after the picker closes.
    pub fn selection(&self) -> Option<&Selection<T>> {
        match &self.event {
            Some(PickerEvent::Accepted(selection))
            | Some(PickerEvent::CustomAction { selection, .. }) => Some(selection),
            _ => self.frame_selection.as_ref(),
        }
    }
}

/// The icon reference for a one-line result, from its item (see
/// [`Picker::set_row_icon`]).
pub type RowIcon<T> = Arc<dyn Fn(&T) -> Option<String> + Send + Sync>;

/// What is copied for a row (see [`Picker::set_copy_text`]).
pub type CopyText<T> = Arc<dyn Fn(&Selection<T>) -> Option<String> + Send + Sync>;

/// The egui id of one live picker or prompt. egui keeps state by id: the query box's
/// cursor and undo history, popups, the picker's area. Pickers made with the
/// same name may be alive together, as pages are, so each takes the lowest
/// slot of that name no live picker holds and gives it back when dropped.
/// The ids in use are as many as were ever alive at once, and a new picker
/// finds the state of the last one in its slot, as it would under one id.
pub(crate) struct IdSlot {
    name: Id,
    slot: usize,
}
static ID_SLOTS: std::sync::Mutex<Vec<(Id, usize)>> = std::sync::Mutex::new(Vec::new());
impl IdSlot {
    pub(crate) fn take(name: Id) -> Self {
        let mut taken = ID_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        let slot = (0..)
            .find(|slot| !taken.contains(&(name, *slot)))
            .expect("a free slot");
        taken.push((name, slot));
        Self { name, slot }
    }
    /// The first picker of a name has the name as its id.
    pub(crate) fn id(&self) -> Id {
        if self.slot == 0 {
            self.name
        } else {
            self.name.with(("picker", self.slot))
        }
    }
}
impl Drop for IdSlot {
    fn drop(&mut self) {
        ID_SLOTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|taken| *taken != (self.name, self.slot));
    }
}

/// A line of the list of results.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// What a group of the rows next to it is called.
    Title(String),
    /// The result of that number.
    Row(usize),
    Blank,
}

/// Where the titles of groups go in a list of `len` results going away from
/// the query, as lines of their own: each the result it is before, and what
/// it says. A group's title is over its rows: before the first with the
/// query at the top, and with it at the bottom, rows going up from it, after
/// the last, which is before the result after that.
///
/// `group(r)` is the group result `r` is in, and `title(r)` what it is
/// called; a group with no title has no line.
fn group_titles<G: PartialEq>(
    len: usize,
    bottom: bool,
    group: impl Fn(usize) -> Option<G>,
    title: impl Fn(usize) -> Option<String>,
) -> Vec<(usize, String)> {
    let mut titles = Vec::new();
    // The group of the rows just before, and the first of them.
    let mut run: Option<(G, usize)> = None;
    for result in 0..=len {
        let key = if result < len { group(result) } else { None };
        if run.as_ref().map(|(key, _)| key) == key.as_ref() {
            continue;
        }
        if let Some((_, first)) = run.take()
            && let Some(text) = title(first)
        {
            titles.push((if bottom { result } else { first }, text));
        }
        run = key.map(|key| (key, result));
    }
    titles
}

/// The line result `result` is on, counting from the query out, in a list
/// with the `titles` of `group_titles`.
fn line_of(result: usize, titles: &[(usize, String)]) -> usize {
    result + titles.partition_point(|(before, _)| *before <= result)
}

/// Whether `line` is one of the `titles` of `group_titles`: title `i` is on
/// the line after the `i` titles and the rows before it.
fn is_title(line: usize, titles: &[(usize, String)]) -> bool {
    titles.iter().enumerate().any(|(i, (before, _))| before + i == line)
}

/// The `slots` lines of a list of `len` results, top to bottom, from line
/// `top` going away from the query: down from a query at the top, up from
/// one at the bottom. A line is a result's row or one of the `titles` of
/// `group_titles`.
fn screen_lines(
    len: usize,
    top: usize,
    slots: usize,
    bottom: bool,
    titles: &[(usize, String)],
) -> Vec<Line> {
    let mut lines = Vec::with_capacity(slots);
    // How many titles are before the line.
    let mut title = (0..titles.len()).take_while(|&i| titles[i].0 + i < top).count();
    for line in top..top + slots {
        if let Some((before, text)) = titles.get(title)
            && before + title == line
        {
            lines.push(Line::Title(text.clone()));
            title += 1;
        } else if line - title < len {
            lines.push(Line::Row(line - title));
        } else {
            break;
        }
    }
    lines.resize(slots, Line::Blank);
    if bottom {
        lines.reverse();
    }
    lines
}

pub struct Picker<S: ItemsSource + Send + Sync + 'static> {
    id: Id,
    /// Holds `id` for as long as the picker lives.
    _id_slot: IdSlot,
    session: Session<S>,
    config: PickerConfig,
    query: String,
    revision: u64,
    transition_pending: bool,
    displayed: Option<Update<S>>,
    completion_snapshot: Option<Arc<crate::session::Joined<S>>>,
    selected: usize,
    /// The row to start on, until it is found or there is no more to find,
    /// or the selection or the query is changed: see
    /// `PickerConfig::initial_row`.
    start: Option<usize>,
    /// The row started on was found, and the list is not yet scrolled to
    /// show as much round it as it can.
    started: bool,
    /// The line of the list nearest the query on screen, counting from the
    /// query out.
    visible_top: usize,
    /// Where the titles of the groups of the rows shown go: see
    /// `group_titles`.
    titles: Vec<(usize, String)>,
    focus_query: bool,
    closed: bool,
    preview: Option<PreviewWorker<S::Item>>,
    preview_key: Option<(u64, usize, u16, u16, usize, u32, u32, [u32; 2])>,
    /// How tall a row of the preview was when the picker was last shown.
    preview_row_height: f32,
    page_painter: Option<Rc<dyn PagePainter>>,
    scroll_offset: usize,
    error: Option<String>,
    visible_result_rows: usize,
    /// Host-resolved icons in card slots.
    icons: IconCache,
    /// Icons beside one-line results.
    row_icon: Option<RowIcon<S::Item>>,
    /// What is copied for a row, where it is not the row's text.
    copy_text: Option<CopyText<S::Item>>,
    visible_preview_rows: usize,
    external_preview: bool,
    preview_rect: Option<egui::Rect>,
    preview_rendered: bool,
    notice_until: Option<Instant>,
    suggestions: Vec<nfm_search_core::store::SearchCompletion>,
    suggestion_selected: usize,
    query_cursor: usize,
    query_rect: egui::Rect,
    query_text_pos: egui::Pos2,
    dismissed_completion: Option<(String, usize)>,
    palette: Option<Box<CommandPalette<S::Item>>>,
    /// The menus and the questions `Menu` and `Ask` commands open.
    menus: Vec<PickerMenu>,
    questions: Vec<PickerQuestion>,
    /// Commands from `execute`, run at the start of the next frame.
    pending_actions: Vec<PickerAction>,
    notice: String,
    preview_viewport: Option<crate::preview_copy::PreviewCopyMode>,
    preview_focus: bool,
    placement_override: Option<crate::Position>,
    /// The full-pane toggle showed a hidden preview; leaving full pane hides
    /// it again unless the user or host changed its visibility meanwhile.
    full_pane_preview: bool,
    result_actions_enabled: bool,
    cursor_scroll_padding: u32,
    /// Logical lines in the last numbered preview; sizes the gutter.
    preview_line_count: u64,
}
impl<S> Picker<S>
where
    S: ItemsSource + Send + Sync + 'static,
    S::Item: Send + 'static,
{
    pub fn new<P: SearchSnapshotProvider<S> + ?Sized>(
        id: impl egui::AsId,
        ctx: &Context,
        provider: Arc<P>,
        config: PickerConfig,
    ) -> Self {
        let session = Session::new(provider, config.initial_query.clone(), config.sort, ctx.clone());
        Self::with_session(id, session, config)
    }
    /// A picker of several sources, its members, shown as one list: the
    /// rows of the first that match, then those of the next. Each member is
    /// searched by itself, with its own ranking and its own limit on how
    /// many matches are kept, and is searched again only when its own
    /// source changes; the selection stays where it is in the list while
    /// any of them does. A [`Selection`] says which member it is of.
    ///
    /// A header is shown for the first member that has one and has a row
    /// on screen. Rows are lines: a member's card template is not used.
    pub fn new_union(
        id: impl egui::AsId,
        ctx: &Context,
        members: Vec<crate::Member<S>>,
        config: PickerConfig,
    ) -> Self {
        let session = Session::of(members, config.initial_query.clone(), config.sort, ctx.clone());
        Self::with_session(id, session, config)
    }
    /// A picker whose rows are found somewhere else, as in another process:
    /// `ask` is told what to find, at once for the query the picker starts
    /// with and then whenever it changes, and what is found is said to the
    /// feed. `ask` is called where the picker is shown and must not wait.
    ///
    /// The picker shows the rows it was last given for the query as it is,
    /// and one can be accepted only then. It has no completions.
    pub fn new_fed(
        id: impl egui::AsId,
        ctx: &Context,
        config: PickerConfig,
        ask: impl Fn(crate::fed::Asked) + Send + Sync + 'static,
    ) -> (Self, crate::fed::Feed<S>) {
        let (session, feed) = Session::fed(config.initial_query.clone(), ctx.clone(), ask);
        (Self::with_session(id, session, config), feed)
    }
    fn with_session(id: impl egui::AsId, session: Session<S>, mut config: PickerConfig) -> Self {
        let id_slot = IdSlot::take(Id::new(id));
        let query = config.initial_query.clone();
        let query_cursor = query.len();
        config.bindings = resolved_bindings(config.bindings);
        config.commands = resolved_commands(config.commands);
        let start = config.initial_row;
        Self {
            id: id_slot.id(),
            _id_slot: id_slot,
            session,
            config,
            query,
            revision: 0,
            transition_pending: false,
            displayed: None,
            completion_snapshot: None,
            selected: 0,
            start,
            started: false,
            visible_top: 0,
            titles: Vec::new(),
            focus_query: true,
            closed: false,
            preview: None,
            preview_key: None,
            preview_row_height: crate::styled_document::USUAL_CELL.y,
            page_painter: None,
            scroll_offset: 0,
            error: None,
            visible_result_rows: 7,
            icons: IconCache::default(),
            row_icon: None,
            copy_text: None,
            visible_preview_rows: 12,
            external_preview: false,
            preview_rect: None,
            preview_rendered: false,
            notice_until: None,
            suggestions: Vec::new(),
            suggestion_selected: 0,
            query_cursor,
            query_rect: egui::Rect::NOTHING,
            query_text_pos: egui::Pos2::ZERO,
            dismissed_completion: None,
            palette: None,
            menus: Vec::new(),
            questions: Vec::new(),
            pending_actions: Vec::new(),
            notice: "Copied".into(),
            preview_viewport: None,
            preview_focus: false,
            placement_override: None,
            full_pane_preview: false,
            result_actions_enabled: true,
            cursor_scroll_padding: crate::copy_mode::SCROLL_PADDING_ROWS,
            preview_line_count: 0,
        }
    }
    /// Change sources without clearing the presented rows or preview. Stale
    /// selections remain disabled until the replacement has results or finishes,
    /// whose first row is then selected: they are another list.
    pub fn replace_source<P: SearchSnapshotProvider<S> + ?Sized>(
        &mut self,
        ctx: &Context,
        provider: Arc<P>,
        query: impl Into<String>,
    ) {
        let query = query.into();
        let session = Session::new(provider, query.clone(), self.config.sort, ctx.clone());
        self.replace_session(ctx, session, query);
    }
    /// As `replace_source`, for the members of a picker of several sources;
    /// see `new_union`.
    pub fn replace_sources(
        &mut self,
        ctx: &Context,
        members: Vec<crate::Member<S>>,
        query: impl Into<String>,
    ) {
        let query = query.into();
        let session = Session::of(members, query.clone(), self.config.sort, ctx.clone());
        self.replace_session(ctx, session, query);
    }
    /// Give one member another source and leave the rest of the picker as
    /// it is: the query, the other members' rows, and where the selection
    /// is in the list. The member's old rows are shown until the new source
    /// has been searched. Nothing is done for a member there is not.
    pub fn replace_member<P: SearchSnapshotProvider<S> + ?Sized>(
        &mut self,
        ctx: &Context,
        member: usize,
        provider: Arc<P>,
    ) {
        self.session.replace_member(member, provider);
        ctx.request_repaint();
    }
    fn replace_session(&mut self, ctx: &Context, session: Session<S>, query: String) {
        self.leave_preview_focus();
        self.session.stop();
        self.query = query;
        self.query_cursor = self.query.len();
        self.session = session;
        self.start = None;
        self.revision = 0;
        self.transition_pending = true;
        if let Some(displayed) = &mut self.displayed {
            displayed.revision = u64::MAX;
        }
        if let Some(preview) = &self.preview {
            self.preview = Some(preview.restart_retaining_document(ctx.clone()));
        }
        self.preview_key = None;
        self.scroll_offset = 0;
        if let Some(preview) = &mut self.preview {
            preview.document_selection = None;
        }
        self.completion_snapshot = None;
        self.suggestions.clear();
        self.suggestion_selected = 0;
        self.dismissed_completion = None;
        self.close_palette();
        self.error = None;
        self.closed = false;
        self.focus_query = true;
        self.notice_until = None;
        self.store_query_cursor(ctx);
        ctx.request_repaint();
    }

    /// Release a retained copy layout so the provider can wrap at the new size.
    pub fn reset_preview_layout(&mut self, ctx: &Context) {
        self.leave_preview_focus();
        self.preview_viewport = None;
        self.preview_key = None;
        self.scroll_offset = 0;
        if let Some(preview) = &mut self.preview {
            // Row offsets belong to the old layout. Request an initial page
            // around the same candidate rather than reusing that offset.
            preview.clear();
        }
        ctx.request_repaint();
    }

    /// Discard old results, selection and preview copy state before a source
    /// reload. The query is retained; call replace_source to restart searching.
    pub fn clear_for_source_reload(&mut self, ctx: &Context) {
        self.leave_preview_focus();
        self.session.stop();
        if let Some(preview) = self.preview.take() {
            preview.stop();
        }
        self.displayed = None;
        self.titles.clear();
        self.revision = self.revision.wrapping_add(1);
        self.selected = 0;
        self.start = None;
        self.visible_top = 0;
        self.preview_key = None;
        self.scroll_offset = 0;
        self.preview_rect = None;
        self.completion_snapshot = None;
        self.suggestions.clear();
        self.suggestion_selected = 0;
        self.dismissed_completion = None;
        self.notice_until = None;
        self.transition_pending = true;
        self.result_actions_enabled = false;
        self.store_query_cursor(ctx);
        ctx.request_repaint();
    }
    /// Have the host draw the cells of previews, or no longer. The painter is
    /// this picker's alone. Previews that are pictures stay as they are.
    pub fn set_page_painter(&mut self, painter: Option<Rc<dyn PagePainter>>) {
        self.page_painter = painter;
    }
    /// Reserve preview space for a native host renderer without a worker.
    pub fn set_external_preview(&mut self, enabled: bool) {
        self.external_preview = enabled;
    }
    pub fn set_preview_provider(
        &mut self,
        ctx: &Context,
        provider: Arc<dyn PreviewProvider<S::Item>>,
    ) {
        self.leave_preview_focus();
        let old = self.preview.take();
        let mut next = PreviewWorker::new(provider, ctx.clone());
        if let Some(old) = old {
            old.stop();
            next.document = old.document.clone();
            next.document_scroll_offset = old.document_scroll_offset;
        }
        self.preview = Some(next);
        self.preview_key = None;
        self.scroll_offset = 0;
        if let Some(preview) = &mut self.preview {
            preview.document_selection = None;
        }
    }
    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }
    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn set_query(&mut self, query: impl Into<String>) {
        let query = query.into();
        if query != self.query {
            self.leave_preview_focus();
            self.query = query;
            self.query_cursor = self.query.len();
            self.suggestion_selected = 0;
            self.dismissed_completion = None;
            self.revision = self.session.set_query(self.query.clone());
            self.selected = 0;
            self.start = None;
            self.visible_top = 0;
            self.scroll_offset = 0;
            if let Some(preview) = &mut self.preview {
                preview.document_selection = None;
            }
            // Clearing the published document identity also invalidates its request key.
            // The same selected item must be republished for copy/quick-select access.
            self.preview_key = None;
            // Keep old rows and preview painted while the new query runs.
            // selection() still rejects acceptance until the revision matches.
        }
    }
    pub fn completions(&self, cursor: usize) -> Vec<nfm_search_core::store::SearchCompletion> {
        if !self.query.is_char_boundary(cursor) {
            return Vec::new();
        }
        self.completion_snapshot
            .as_ref()
            .map_or_else(Vec::new, |snapshot| {
                snapshot.completions(&self.query, cursor)
            })
    }
    pub fn apply_completion(
        &mut self,
        completion: &nfm_search_core::store::SearchCompletion,
    ) -> bool {
        let range = completion.replace.clone();
        if range.start > range.end
            || range.end > self.query.len()
            || !self.query.is_char_boundary(range.start)
            || !self.query.is_char_boundary(range.end)
        {
            return false;
        }
        let mut query = self.query.clone();
        query.replace_range(range.clone(), &completion.replacement);
        self.set_query(query);
        self.query_cursor = range.start + completion.replacement.len();
        self.focus_query = true;
        true
    }
    fn refresh_completions(&mut self) {
        if self
            .dismissed_completion
            .as_ref()
            .is_some_and(|(query, cursor)| query == &self.query && *cursor == self.query_cursor)
        {
            self.suggestions.clear();
            return;
        }
        let suggestions = self.completions(self.query_cursor);
        if suggestions != self.suggestions {
            self.suggestion_selected = self
                .suggestion_selected
                .min(suggestions.len().saturating_sub(1));
            self.suggestions = suggestions;
        }
    }
    fn store_query_cursor(&self, ctx: &Context) {
        let id = self.id.with("query");
        if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) {
            let cursor = self.query[..self.query_cursor.min(self.query.len())]
                .chars()
                .count();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(cursor),
                )));
            state.store(ctx, id);
        }
    }
    fn completion_ui(&mut self, ctx: &Context, bounds: egui::Rect, appearance: &Appearance) {
        if self.suggestions.is_empty() || !self.query_rect.is_positive() {
            return;
        }
        let row_height = appearance.typography.preview_row_height(ctx);
        let visible = self
            .suggestions
            .len()
            .min(6)
            .min(((bounds.height() - 16.0) / row_height).floor().max(1.0) as usize);
        let width = self
            .suggestions
            .iter()
            .map(|s| {
                ctx.fonts_mut(|fonts| {
                    fonts
                        .layout_no_wrap(
                            s.text.clone(),
                            appearance.typography.normal.clone(),
                            appearance.palette.text,
                        )
                        .size()
                        .x
                })
            })
            .fold(0.0_f32, f32::max);
        let width = (width + 24.0)
            .max(280.0)
            .min(self.query_rect.width())
            .min(bounds.width())
            .max(1.0);
        let height = visible as f32 * row_height + 16.0;
        let token_start = self.suggestions[self.suggestion_selected]
            .replace
            .start
            .min(self.query.len());
        let prefix = &self.query[..token_start];
        let prefix_width = ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(
                    prefix.into(),
                    appearance.typography.normal.clone(),
                    appearance.palette.text,
                )
                .size()
                .x
        });
        let x = (self.query_text_pos.x + prefix_width)
            .clamp(bounds.left(), (bounds.right() - width).max(bounds.left()));
        let y = match self.config.layout {
            Layout::QueryBottom => (self.query_rect.top() - height - 4.0).max(bounds.top()),
            Layout::QueryTop => {
                (self.query_rect.bottom() + 4.0).min((bounds.bottom() - height).max(bounds.top()))
            }
        };
        let first = self
            .suggestion_selected
            .saturating_sub(visible - 1)
            .min(self.suggestions.len() - visible);
        let mut chosen = None;
        let popup_id = self.id.with("autocomplete");
        let previous_size = ctx.memory(|memory| memory.area_rect(popup_id).map(|rect| rect.size()));
        let area = egui::Area::new(popup_id)
            .order(egui::Order::Tooltip)
            .fade_in(false)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(bounds));
                egui::Frame::new()
                    .fill(appearance.palette.background)
                    .stroke(egui::Stroke::new(PANEL_BORDER, appearance.palette.divider))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width((width - 24.0).max(1.0));
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for index in first..first + visible {
                            let suggestion = &self.suggestions[index];
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2((width - 24.0).max(1.0), row_height),
                                egui::Sense::click(),
                            );
                            let selected = index == self.suggestion_selected;
                            if selected {
                                ui.painter().rect_filled(
                                    rect,
                                    6,
                                    appearance.palette.selection_background,
                                );
                            }
                            let job = highlighted_layout(
                                &suggestion.text,
                                &suggestion.positions,
                                selected,
                                appearance,
                            );
                            let galley = ui.painter().layout_job(job);
                            ui.painter().with_clip_rect(rect.intersect(bounds)).galley(
                                egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
                                galley,
                                appearance.palette.text,
                            );
                            if response.clicked() {
                                chosen = Some(suggestion.clone());
                            }
                        }
                    });
            });
        if previous_size.is_none_or(|size| {
            (size.x - area.response.rect.width()).abs() > 0.5
                || (size.y - area.response.rect.height()).abs() > 0.5
        }) {
            ctx.request_discard("resolve autocomplete size before presentation");
        }
        if let Some(completion) = chosen {
            if self.apply_completion(&completion) {
                self.store_query_cursor(ctx);
                self.refresh_completions();
                ctx.request_repaint();
            }
        }
    }
    /// Add host actions to the shared keyboard help overlay.
    /// True while keyboard input navigates and selects preview text.
    /// Set the preview cursor scroll margin. Zero disables the margin.
    pub fn set_cursor_scroll_padding(&mut self, rows: u32) {
        self.cursor_scroll_padding = rows;
        if let Some(viewport) = &mut self.preview_viewport {
            viewport.set_scroll_padding(rows);
        }
    }

    /// Add a resolver for icon references other than `glyph:` in card icon
    /// slots (see [`crate::icons`]). Resolvers are asked in the order they
    /// were added. Without any, only glyphs are drawn.
    pub fn add_icon_resolver(&mut self, resolver: Arc<dyn IconResolver>) {
        self.icons.add_resolver(resolver);
    }

    /// Draw an icon at the left of each one-line result. `icon` maps the
    /// result's item to an icon reference (see [`crate::icons`]); items that
    /// return `None` keep the column empty so text stays aligned. Card rows
    /// use their template's icon slots instead. Build references in host
    /// code: a reference taken from item text lets data pick what a host
    /// resolver reads. The function stays until replaced, also across
    /// [`Self::replace_source`].
    pub fn set_row_icon(&mut self, icon: Option<RowIcon<S::Item>>) {
        self.row_icon = icon;
    }

    pub fn has_row_icon(&self) -> bool {
        self.row_icon.is_some()
    }

    /// Say what is copied for a row. The picker copies the selected row
    /// itself, and says so over the results: the row's text, unless `text`
    /// gives something else for it, such as the whole path of a file shown
    /// by its name. Nothing is copied, and nothing said, for a row `text`
    /// gives `None` for. The function stays until replaced, also across
    /// [`Self::replace_source`].
    pub fn set_copy_text(
        &mut self,
        text: impl Fn(&Selection<S::Item>) -> Option<String> + Send + Sync + 'static,
    ) {
        self.copy_text = Some(Arc::new(text));
    }

    /// Copy what is copied for `selection`, and say so.
    fn copy_selection(&mut self, ctx: &Context, selection: &Selection<S::Item>) {
        let text = match &self.copy_text {
            Some(text) => text(selection),
            None => Some(selection.text.clone()),
        };
        if let Some(text) = text {
            self.notify_copied_value(ctx, &text);
            ctx.copy_text(text);
        }
    }

    /// Show line numbers in a gutter left of preview text. Wrapping providers
    /// receive the narrower width, so changing this re-requests the preview.
    pub fn set_preview_line_numbers(&mut self, numbers: PreviewLineNumbers) {
        self.config.preview_line_numbers = numbers;
    }

    /// The current style, which the line-number commands change; hosts can
    /// read it to keep the user's choice.
    pub fn preview_line_numbers(&self) -> PreviewLineNumbers {
        self.config.preview_line_numbers
    }

    /// Wrap plain-text previews at the pane width, or let them scroll sideways.
    /// Changing it lays the preview out again from its first row.
    pub fn set_preview_wrap(&mut self, ctx: &Context, wrap: bool) {
        if self.config.preview_wrap == wrap {
            return;
        }
        self.config.preview_wrap = wrap;
        self.reset_preview_layout(ctx);
    }

    /// Whether plain-text previews wrap; the wrap command changes it.
    pub fn preview_wrap(&self) -> bool {
        self.config.preview_wrap
    }

    /// Gutter width in cells: the widest line number plus a separator column.
    fn preview_gutter_columns(&self) -> usize {
        if self.config.preview_line_numbers == PreviewLineNumbers::Off {
            return 0;
        }
        // Relative distances never exceed the line count, so it sizes every mode.
        let digits = self.preview_line_count.max(1).ilog10() as usize + 1;
        digits.max(MIN_LINE_NUMBER_DIGITS) + 1
    }

    /// Suspend result acceptance while a host is rebuilding positional payloads.
    /// Preview navigation and copying remain available.
    pub fn set_result_actions_enabled(&mut self, enabled: bool) {
        self.result_actions_enabled = enabled;
    }

    pub fn preview_focused(&self) -> bool {
        self.preview_focus
    }

    /// Enter copy mode on the preview, as Ctrl+W does, unless it is already
    /// focused. Its cursor starts at the document's anchor when one is visible.
    /// Returns whether the preview is focused: not while it has nothing to show.
    pub fn focus_preview(&mut self, ctx: &Context) -> bool {
        if !self.preview_focus {
            self.toggle_preview_focus(ctx);
        }
        self.preview_focus
    }

    // Document changes discard the viewport; focus changes keep it in place.
    fn leave_preview_focus(&mut self) {
        self.deactivate_preview_focus();
        self.preview_viewport = None;
    }

    fn deactivate_preview_focus(&mut self) {
        if let Some(viewport) = &mut self.preview_viewport {
            self.scroll_offset = viewport.top as usize;
            viewport.hide_decorations();
        }
        self.preview_focus = false;
        self.focus_query = true;
    }

    fn toggle_preview_focus(&mut self, ctx: &Context) {
        if self.preview_focus {
            self.deactivate_preview_focus();
            return;
        }
        self.ensure_preview_viewport();
        if self.preview_viewport.is_some() {
            self.preview_focus = true;
            self.focus_query = false;
            self.dismissed_completion = Some((self.query.clone(), self.query_cursor));
            self.suggestions.clear();
            ctx.memory_mut(|memory| memory.request_focus(self.id.with("preview-copy")));
        }
    }

    fn ensure_preview_viewport(&mut self) {
        if self.preview_viewport.is_some() {
            return;
        }
        if !self.config.preview_visible
            || self.visible_preview_rows == 0
            || self.palette.is_some()
            || !self.current_results()
        {
            return;
        }
        let Some(worker) = &self.preview else {
            return;
        };
        let Ok(Some(document)) = worker.copy_document() else {
            return;
        };
        let mut copy = crate::preview_copy::PreviewCopyMode::host(
            document,
            worker.document_scroll_offset,
            self.visible_preview_rows,
        );
        if let Some(viewport) = &mut copy {
            viewport.set_scroll_padding(self.cursor_scroll_padding);
            viewport.keep_view(self.visible_preview_rows);
        }
        self.preview_viewport = copy;
    }

    pub fn keybinding_help_visible(&self) -> bool {
        self.palette.is_some()
    }
    pub fn preview_visible(&self) -> bool {
        self.config.preview_visible
    }
    /// Update presentation when the host switches between picker views.
    pub fn set_presentation(
        &mut self,
        result_rows: usize,
        preview_rows: usize,
        preview_visible: bool,
    ) {
        self.config.result_rows = result_rows.clamp(1, 256);
        self.config.preview_rows = preview_rows.clamp(1, 256);
        if !preview_visible {
            self.leave_preview_focus();
        }
        self.config.preview_visible = preview_visible;
        self.full_pane_preview = false;
    }
    /// Has no effect: the command palette lists only commands. Declare a custom
    /// command in `PickerConfig::commands` to list it.
    #[deprecated(
        note = "the command palette lists only commands; declare custom commands in PickerConfig::commands"
    )]
    pub fn set_keybinding_help(&mut self, _bindings: Vec<(String, String)>) {}

    /// Run a command at the start of the next frame, as if its key had been
    /// pressed. A custom command is reported as [`PickerEvent::CustomAction`].
    pub fn execute(&mut self, ctx: &Context, action: PickerAction) {
        self.pending_actions.push(action);
        ctx.request_repaint();
    }

    /// The keys bound to `action`, as a row of the palette shows them.
    fn keys_of(&self, action: PickerAction) -> String {
        self.config
            .bindings
            .iter()
            .filter(|binding| binding.action == action)
            .map(PickerBinding::shortcut_label)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The palette's rows: each command, built-in ones first, then any custom
    /// one that only a binding describes; with a `scope`, only those that act
    /// on it.
    fn palette_rows(&self, scope: Option<CommandScope>) -> Vec<PaletteRow> {
        let keys = |action| self.keys_of(action);
        let mut rows: Vec<PaletteRow> = self
            .config
            .commands
            .iter()
            .filter(|command| scope.is_none_or(|scope| command.scope == scope))
            .map(|command| PaletteRow {
                keys: keys(command.action),
                title: command.title.clone(),
                action: command.action,
            })
            .collect();
        for binding in &self.config.bindings {
            let (PickerAction::Custom(_), Some(title)) = (binding.action, &binding.description)
            else {
                continue;
            };
            // Such a command acts on the selection, as a host's does unless it
            // says otherwise.
            if scope.is_none_or(|scope| scope == CommandScope::Selection)
                && !self.config.commands.iter().any(|it| it.action == binding.action)
                && !rows.iter().any(|row| row.action == binding.action)
            {
                rows.push(PaletteRow {
                    keys: keys(binding.action),
                    title: title.clone(),
                    action: binding.action,
                });
            }
        }
        rows
    }

    /// A page of the palette that lists `rows`. `prompt` is drawn before
    /// what is typed there, to say what the rows are for; `depth` is how
    /// many pages are beneath it.
    fn palette_list(
        &self,
        ctx: &Context,
        title: &str,
        prompt: Option<&str>,
        rows: Vec<PaletteRow>,
        depth: usize,
    ) -> PalettePage {
        let source = structured_source(
            vec!["Command".into(), "Keys".into()],
            rows.iter()
                .map(|row| vec![row.title.clone(), row.keys.clone()])
                .collect(),
        )
        .expect("palette columns are valid");
        // The palette runs no picker commands of its own. This picker's
        // palette keys close it (see `palette_ui`).
        let bindings = default_bindings()
            .into_iter()
            .map(|binding| PickerBinding {
                action: PickerAction::Unbind,
                ..binding
            })
            .collect();
        let mut config = PickerConfig {
            layout: Layout::QueryTop,
            title: title.into(),
            // Every command has a row, so filtering never resizes the palette.
            result_rows: rows.len().max(1),
            bindings,
            preview_visible: false,
            ..PickerConfig::default()
        };
        if let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) {
            config.prompt = prompt.into();
        }
        // A page keeps what is typed in it while another is on top of it.
        let id = match depth {
            0 => self.id.with("command-palette"),
            depth => self.id.with(("command-palette", depth)),
        };
        let mut picker = Picker::new(id, ctx, source, config);
        // A command is run, not copied.
        picker.set_copy_text(|_| None);
        PalettePage::List {
            picker: Box::new(picker),
            actions: rows.into_iter().map(|row| row.action).collect(),
        }
    }

    /// Open the palette on every command, or as the actions list on those of a
    /// `scope`.
    fn open_palette(&mut self, ctx: &Context, scope: Option<CommandScope>) {
        let rows = self.palette_rows(scope);
        let title = if scope.is_some() {
            "Actions"
        } else {
            "Command palette"
        };
        let mut pages = PageStack::new();
        pages.open(self.palette_list(ctx, title, None, rows, 0));
        self.palette = Some(Box::new(CommandPalette {
            pages,
            scope,
            listed: 1,
            selection: None,
        }));
        self.dismissed_completion = Some((self.query.clone(), self.query_cursor));
        self.suggestions.clear();
    }

    /// Open what a [`PickerAction::Menu`] or [`PickerAction::Ask`] command
    /// asks with: a page on top of the palette's, or the palette's only
    /// page when it is closed, as it is for a key bound to the command. The
    /// page is about the selected result, which is kept with the palette
    /// until its answer is reported. Nothing opens with no result selected,
    /// or for a menu or a question the host has not set.
    fn open_asked(&mut self, ctx: &Context, action: PickerAction) {
        let depth = self.palette.as_ref().map_or(0, |palette| palette.pages.len());
        let page = match action {
            PickerAction::Menu(id) => {
                let Some(menu) = self.menus.get(id) else {
                    return;
                };
                let rows = menu
                    .commands
                    .iter()
                    .map(|command| PaletteRow {
                        keys: self.keys_of(command.action),
                        title: command.title.clone(),
                        action: command.action,
                    })
                    .collect();
                self.palette_list(ctx, &menu.title, Some(&menu.title), rows, depth)
            }
            PickerAction::Ask(id) => {
                let Some(question) = self.questions.get(id) else {
                    return;
                };
                let defaults = crate::PromptConfig::default();
                let config = crate::PromptConfig {
                    prompt: if question.prompt.is_empty() {
                        defaults.prompt
                    } else {
                        question.prompt.clone()
                    },
                    placeholder: question.placeholder.clone(),
                    initial_text: question.initial.clone(),
                };
                let prompt = crate::Prompt::new(self.id.with(("command-palette-text", depth)), config);
                PalettePage::Text {
                    prompt: Box::new(prompt),
                    ask: id,
                }
            }
            _ => return,
        };
        let kept = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selection.clone());
        let Some(selection) = kept.or_else(|| self.selection()) else {
            return;
        };
        match &mut self.palette {
            Some(palette) => {
                palette.selection = Some(selection);
                palette.pages.apply(Outcome::Push(page));
            }
            None => {
                let mut pages = PageStack::new();
                pages.open(page);
                self.palette = Some(Box::new(CommandPalette {
                    pages,
                    scope: Some(CommandScope::Selection),
                    listed: 0,
                    selection: Some(selection),
                }));
                self.dismissed_completion = Some((self.query.clone(), self.query_cursor));
                self.suggestions.clear();
            }
        }
        ctx.request_repaint();
    }

    fn close_palette(&mut self) {
        if let Some(mut palette) = self.palette.take() {
            palette.left(Outcome::Close);
            self.focus_query = true;
        }
    }

    /// Show the page of the open palette that is on top, at the top of
    /// `bounds`. A command that is chosen runs on the next frame, as if from
    /// [`Self::execute`], unless it opens a page of the palette: that one
    /// shows in place of this one, which Escape comes back to.
    fn palette_ui(
        &mut self,
        ctx: &Context,
        bounds: egui::Rect,
        appearance: &Appearance,
    ) -> Option<Finished<S::Item>> {
        if self.palette.is_none() {
            return None;
        }
        // This picker's palette and actions keys work whatever the palette
        // shows: the open list's key closes it, and the other's shows that one.
        let bindings = &self.config.bindings;
        let toggled = ctx.input_mut(|input| {
            let mut toggled = None;
            let mut events = std::mem::take(&mut input.events).into_iter().peekable();
            while let Some(event) = events.next() {
                if let egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } = &event
                    && let Some(binding) = bindings.iter().find(|binding| {
                        matches!(
                            binding.action,
                            PickerAction::ToggleCommandPalette | PickerAction::ToggleActions
                        ) && binding.trigger == PickerTrigger::Key(*key)
                            && same_binding_modifiers(binding.modifiers, *modifiers)
                    })
                {
                    if *pressed {
                        toggled = Some(binding.action);
                        if matches!(events.peek(), Some(egui::Event::Text(_))) {
                            events.next();
                        }
                    }
                    continue;
                }
                input.events.push(event);
            }
            toggled
        });
        if let Some(action) = toggled {
            let actions = self.palette.as_ref().is_some_and(|it| it.scope.is_some());
            if actions == (action == PickerAction::ToggleActions) {
                self.close_palette();
            } else {
                // The other list, on the next frame.
                self.execute(ctx, action);
            }
            return None;
        }
        let Some(palette) = &mut self.palette else {
            return None;
        };
        let mut placement = Placement::new(bounds.intersect(ctx.content_rect()));
        placement.position = crate::Position::Top;
        placement.margin = PALETTE_MARGIN;
        /// What the page on top answered.
        enum Answer {
            Back,
            Chose(Option<PickerAction>),
            Typed(usize, String),
        }
        let answer = match palette.pages.top_mut() {
            Some(PalettePage::List { picker, actions }) => {
                let output = picker.show(ctx, placement, appearance, false);
                ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, picker.id));
                match output.event {
                    Some(PickerEvent::Accepted(selection)) => {
                        Answer::Chose(actions.get(selection.index).copied())
                    }
                    Some(PickerEvent::Cancelled) => Answer::Back,
                    _ => return None,
                }
            }
            Some(PalettePage::Text { prompt, ask }) => {
                let output = prompt.show(ctx, placement, appearance, false);
                ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, prompt.id()));
                match output.event {
                    Some(crate::PromptEvent::Submitted(text)) => Answer::Typed(*ask, text),
                    Some(crate::PromptEvent::Cancelled) => Answer::Back,
                    None => return None,
                }
            }
            None => Answer::Back,
        };
        match answer {
            Answer::Back => {
                palette.left(Outcome::Back);
                if palette.pages.is_empty() {
                    self.close_palette();
                } else {
                    ctx.request_repaint();
                }
            }
            Answer::Chose(Some(action @ (PickerAction::Menu(_) | PickerAction::Ask(_)))) => {
                self.open_asked(ctx, action);
            }
            Answer::Chose(chosen) => {
                let selection = palette.selection.take();
                self.close_palette();
                match (chosen, selection) {
                    // A host's command of a page that is about a result
                    // is for that result, whatever is selected by now.
                    (Some(PickerAction::Custom(action)), Some(selection)) => {
                        return Some(Finished::Custom { action, selection });
                    }
                    (Some(action), _) => self.execute(ctx, action),
                    (None, _) => {}
                }
            }
            Answer::Typed(ask, text) => {
                let selection = palette.selection.take();
                self.close_palette();
                return selection.map(|selection| Finished::Answered {
                    ask,
                    text,
                    selection,
                });
            }
        }
        None
    }

    /// Say that `value` was copied: for a host that copies something of its
    /// own. The picker says it itself for a row it copies.
    pub fn notify_copied_value(&mut self, ctx: &Context, value: &str) {
        let notice = if value.is_empty() {
            "Copied".into()
        } else {
            format!(
                "Copied: {}",
                value
                    .replace('\r', "\\r")
                    .replace('\n', "\\n")
                    .replace('\t', "\\t")
            )
        };
        self.notify(ctx, notice);
    }
    /// Say `text` over the results for a moment, as a copy is confirmed:
    /// what an action did that the picker stayed open through. A later
    /// notice takes the place of one still showing.
    pub fn notify(&mut self, ctx: &Context, text: impl Into<String>) {
        self.notice = text.into();
        self.notice_until = Some(Instant::now() + Duration::from_secs(2));
        ctx.request_repaint();
        ctx.request_repaint_after(Duration::from_secs(2));
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    /// Stop searching and previewing, and draw nothing from here on. The
    /// picker never does this itself: it reports what the user did, and its
    /// host decides whether that ends it. A host that drops the picker has
    /// no need to close it first.
    pub fn close(&mut self) {
        self.leave_preview_focus();
        self.closed = true;
        self.session.stop();
        if let Some(preview) = &self.preview {
            preview.stop();
        }
    }
    fn current_results(&self) -> bool {
        self.displayed
            .as_ref()
            .is_some_and(|d| d.revision == self.revision && d.query == self.query)
    }
    fn displayed_selection(&self) -> Option<Selection<S::Item>> {
        let displayed = self.displayed.as_ref()?;
        let result = displayed.output.results.get(self.selected)?;
        let (member, index) = crate::session::place(result.node_index);
        let source = displayed.snapshot.source(result.node_index)?;
        Some(Selection {
            item: displayed.snapshot.item(result.node_index)?,
            // What the row shows, read from the source it was found in.
            text: displayed.snapshot.row_text(result.node_index, &displayed.query)?,
            index,
            member,
            source_version: source.version(),
            snapshot: source,
        })
    }
    /// Monotonic timestamps for the initial search and first nonempty result.
    pub fn search_timings(&self) -> crate::SearchTimings {
        self.session.timings()
    }
    /// Optional host wake path independent of egui's coalesced repaint callback.
    pub fn set_search_wake_callback(
        &self,
        callback: Arc<dyn Fn(crate::SearchTimings) + Send + Sync>,
    ) {
        self.session.set_wake_callback(callback);
    }
    pub fn set_bindings(&mut self, bindings: Vec<PickerBinding>) {
        self.config.bindings = resolved_bindings(bindings);
    }
    /// Replace the commands added to the built-in ones.
    pub fn set_commands(&mut self, commands: Vec<PickerCommand>) {
        self.config.commands = resolved_commands(commands);
    }
    /// Replace the menus [`PickerAction::Menu`] commands open, each by its
    /// index here. One that is open keeps the commands it opened with.
    pub fn set_menus(&mut self, menus: Vec<PickerMenu>) {
        self.menus = menus;
    }
    /// Replace the questions [`PickerAction::Ask`] commands ask, each by
    /// its index here.
    pub fn set_questions(&mut self, questions: Vec<PickerQuestion>) {
        self.questions = questions;
    }
    /// Effective placement after built-in actions, for hosts that resize a native window.
    pub fn effective_position(&self, configured: crate::Position) -> crate::Position {
        self.placement_override.unwrap_or(configured)
    }
    fn double_click_action(&self) -> Option<PickerAction> {
        self.config
            .bindings
            .iter()
            .find(|binding| binding.trigger == PickerTrigger::DoubleClick)
            .map(|binding| binding.action)
    }
    /// Whether a bound key runs `action` now. Commands that would take keys
    /// copy mode uses for itself leave them to copy mode while it is focused.
    fn binding_applies(&self, action: PickerAction) -> bool {
        use PickerAction::*;
        let focused = self.preview_focused();
        match action {
            CopySelection
            | ScrollPreviewPageUp
            | ScrollPreviewPageDown
            | ScrollPreviewLineUp
            | ScrollPreviewLineDown => !focused,
            CopyPreviewDocument => focused,
            // Ctrl+P moves to the previous match while copy-mode search is open.
            TogglePreview => {
                !(focused
                    && self
                        .preview_viewport
                        .as_ref()
                        .is_some_and(|viewport| viewport.search_input_active()))
            }
            _ => true,
        }
    }

    /// Run a command. Returns a custom command's id for the host event, and
    /// sets `copy` for `CopySelection`.
    fn run_action(
        &mut self,
        action: PickerAction,
        ctx: &Context,
        configured: crate::Position,
        copy: &mut bool,
    ) -> Option<usize> {
        use PickerAction::*;
        match action {
            Custom(id) => return Some(id),
            Unbind => {}
            Menu(_) | Ask(_) => self.open_asked(ctx, action),
            ToggleCommandPalette | ToggleActions => {
                let scope = (action == ToggleActions).then_some(CommandScope::Selection);
                let open = self.palette.as_ref().map(|palette| palette.scope);
                self.close_palette();
                // The open list's own command closes it; the other's shows that
                // list instead.
                if open != Some(scope) {
                    self.open_palette(ctx, scope);
                }
            }
            TogglePreview => {
                self.config.preview_visible = !self.config.preview_visible;
                self.full_pane_preview = false;
                if !self.config.preview_visible {
                    self.leave_preview_focus();
                    if let Some(preview) = &mut self.preview {
                        preview.clear();
                    }
                    self.preview_key = None;
                }
            }
            TogglePreviewFocus => self.toggle_preview_focus(ctx),
            QuickSelect => self.quick_select(ctx),
            CopySelection => *copy = true,
            CopyPreviewDocument => {
                self.ensure_preview_viewport();
                if let Some(viewport) = &self.preview_viewport {
                    viewport.copy_all(ctx);
                    // Egui can send Copy with the chord; it must not also
                    // copy the selected result.
                    ctx.input_mut(|input| {
                        input
                            .events
                            .retain(|event| !matches!(event, egui::Event::Copy))
                    });
                }
            }
            ScrollPreviewPageUp => self.scroll_preview(-1),
            ScrollPreviewPageDown => self.scroll_preview(1),
            ScrollPreviewLineUp => self.scroll_preview_rows(-1),
            ScrollPreviewLineDown => self.scroll_preview_rows(1),
            // As in Vim, absolute and relative numbers are independent
            // switches; with both on the gutter is hybrid.
            TogglePreviewLineNumbers | ToggleRelativePreviewLineNumbers => {
                use PreviewLineNumbers as Style;
                let (number, relative) = match self.config.preview_line_numbers {
                    Style::Off => (false, false),
                    Style::Absolute => (true, false),
                    Style::Relative => (false, true),
                    Style::Hybrid => (true, true),
                };
                let (number, relative) = if action == TogglePreviewLineNumbers {
                    (!number, relative)
                } else {
                    (number, !relative)
                };
                self.set_preview_line_numbers(match (number, relative) {
                    (false, false) => Style::Off,
                    (true, false) => Style::Absolute,
                    (false, true) => Style::Relative,
                    (true, true) => Style::Hybrid,
                });
            }
            TogglePreviewWrap => self.set_preview_wrap(ctx, !self.config.preview_wrap),
            ToggleFullPane => {
                self.placement_override = if self.placement_override.is_some() {
                    None
                } else {
                    Some(if configured == crate::Position::FullPane {
                        crate::Position::Center
                    } else {
                        crate::Position::FullPane
                    })
                };
                // Full pane gives its extra height to the preview, so show an
                // available preview that is hidden, and hide it again on exit.
                let has_preview = self.preview.is_some() || self.external_preview;
                if self.effective_position(configured) == crate::Position::FullPane {
                    if has_preview && !self.config.preview_visible {
                        self.config.preview_visible = true;
                        self.full_pane_preview = true;
                    }
                } else if std::mem::take(&mut self.full_pane_preview) {
                    self.config.preview_visible = false;
                }
                self.reset_preview_layout(ctx);
            }
        }
        None
    }

    /// Open Quick Select on the preview, or cancel an open one.
    fn quick_select(&mut self, ctx: &Context) {
        // Some hosts emit a text space alongside Alt+Space. It belongs to the
        // shortcut and must never edit the query on cancellation.
        ctx.input_mut(|input| {
            input
                .events
                .retain(|event| !matches!(event, egui::Event::Text(text) if text == " "))
        });
        self.ensure_preview_viewport();
        let from_copy = self.preview_focus;
        let Some(viewport) = &mut self.preview_viewport else {
            return;
        };
        if viewport.quick_select_active() {
            if viewport.cancel_quick_select() {
                self.deactivate_preview_focus();
            }
        } else if viewport.open_quick_select(from_copy, self.visible_preview_rows) {
            self.preview_focus = true;
            self.focus_query = false;
            self.suggestions.clear();
            ctx.memory_mut(|memory| memory.request_focus(self.id.with("preview-copy")));
        }
    }

    pub fn selection(&self) -> Option<Selection<S::Item>> {
        self.current_results()
            .then(|| self.displayed_selection())
            .flatten()
    }
    fn poll(&mut self) {
        if let Some(update) = self.session.take()
            && update.revision == self.revision
            && update.query == self.query
            && (!self.transition_pending || update.done || !update.output.results.is_empty())
        {
            if self.transition_pending && update.output.results.is_empty() {
                if let Some(preview) = &mut self.preview {
                    preview.clear();
                }
            }
            self.transition_pending = false;
            let same_query = self
                .displayed
                .as_ref()
                .is_some_and(|d| d.revision == update.revision);
            let old_index = self
                .displayed
                .as_ref()
                .and_then(|d| d.output.results.get(self.selected))
                .map(|r| r.node_index);
            // More found for the same search, or the rows of one of its
            // sources given again, keep the selection where it is in the
            // list, whatever row comes to be there; at most on the last.
            // Another search starts at the first.
            let last = update.output.results.len().saturating_sub(1);
            self.selected = if same_query { self.selected.min(last) } else { 0 };
            // The row to start on, once it has been found.
            if let Some(row) = self.start {
                let found = (update.output.results.iter())
                    .position(|result| crate::session::place(result.node_index) == (0, row));
                if let Some(found) = found {
                    self.selected = found;
                    self.started = true;
                }
                if found.is_some() || update.done {
                    self.start = None;
                }
            }
            let new_index = update
                .output
                .results
                .get(self.selected)
                .map(|r| r.node_index);
            // The preview is left when what is selected may be another row:
            // where its source is not the same, or has had more than rows
            // added to it.
            let same_row = old_index.is_some_and(|index| {
                new_index == Some(index)
                    && self
                        .displayed
                        .as_ref()
                        .is_some_and(|d| update.snapshot.keeps(&d.snapshot, index))
            });
            if !same_query || !same_row {
                self.leave_preview_focus();
            }
            self.completion_snapshot = Some(update.snapshot.clone());
            self.displayed = Some(update);
            self.titles = self.find_titles();
            self.keep_selected_visible();
        }
        if let Some(preview) = &mut self.preview {
            let loading = preview.loading;
            preview.poll();
            if loading && !preview.loading && !self.preview_focus {
                self.preview_viewport = None;
            }
            if loading && !preview.loading && preview.document.as_ref().is_some_and(|d| d.is_ok()) {
                self.scroll_offset = preview.document_scroll_offset;
                if let Some(key) = &mut self.preview_key {
                    key.4 = self.scroll_offset;
                }
            }
        }
    }
    /// Scrolls the list as little as shows the selected row's line, and the
    /// title of its group when that is next to it: over the first row with
    /// the query at the top, over the last with it at the bottom.
    fn keep_selected_visible(&mut self) {
        let slots = self.visible_result_rows.max(1);
        let titles = self.titles();
        let line = line_of(self.selected, titles);
        let (first, last) = if self.query_bottom() {
            (line, line + usize::from(is_title(line + 1, titles)))
        } else {
            (line - usize::from(line > 0 && is_title(line - 1, titles)), line)
        };
        if first < self.visible_top {
            self.visible_top = first;
        } else if last >= self.visible_top + slots {
            self.visible_top = last + 1 - slots;
        }
    }
    /// Where the titles go among the lines of the list: none in a list with
    /// no room for a row under one.
    fn titles(&self) -> &[(usize, String)] {
        if self.visible_result_rows < 2 { &[] } else { &self.titles }
    }
    /// Where the titles of the groups of the rows found go, for `titles`:
    /// none for rows of no group, or for cards. Found again each time the
    /// rows are, so the list's lines are known without going through them
    /// each time it is drawn.
    fn find_titles(&self) -> Vec<(usize, String)> {
        let Some(displayed) = &self.displayed else {
            return Vec::new();
        };
        let snapshot = &displayed.snapshot;
        if !snapshot.has_groups() || snapshot.row_template().is_some() {
            return Vec::new();
        }
        let results = &displayed.output.results;
        let row = |result: usize| results[result].node_index;
        group_titles(
            results.len(),
            self.query_bottom(),
            |result| snapshot.group(row(result)),
            |result| snapshot.group_title(row(result)),
        )
    }
    fn query_bottom(&self) -> bool {
        self.config.layout == Layout::QueryBottom
    }
    /// The group result `index` is in, and the group's title. None for a
    /// row of no group or of one with no title, and in a list with no room
    /// for titles or of cards.
    fn group_at(&self, index: usize) -> Option<((usize, u32), String)> {
        let displayed = self.displayed.as_ref()?;
        if self.visible_result_rows < 2 || displayed.snapshot.row_template().is_some() {
            return None;
        }
        let row = displayed.output.results.get(index)?.node_index;
        Some((displayed.snapshot.group(row)?, displayed.snapshot.group_title(row)?))
    }
    /// The lines of the list on screen, top to bottom.
    fn screen_lines(&self) -> Vec<Line> {
        let len = self.displayed.as_ref().map_or(0, |d| d.output.results.len());
        let (top, slots) = (self.visible_top, self.visible_result_rows);
        screen_lines(len, top, slots, self.query_bottom(), self.titles())
    }
    fn move_selection(&mut self, delta: isize) {
        let len = self
            .displayed
            .as_ref()
            .map_or(0, |d| d.output.results.len());
        self.start = None;
        if len > 0 {
            let next = self.selected.saturating_add_signed(delta).min(len - 1);
            if next != self.selected {
                self.leave_preview_focus();
                self.selected = next;
                self.scroll_offset = 0;
                if let Some(preview) = &mut self.preview {
                    preview.document_selection = None;
                }
                self.keep_selected_visible();
            }
        }
    }
    /// Scroll the preview by one page in `direction`.
    fn scroll_preview(&mut self, direction: isize) {
        let rows = self.visible_preview_rows.max(1);
        let step = self.preview.as_ref().map_or(rows, |p| p.page_step(rows));
        self.scroll_preview_rows(direction.saturating_mul(step as isize));
    }
    /// Scroll the preview by `delta` rows, stopping at either end.
    fn scroll_preview_rows(&mut self, delta: isize) {
        let rows = self.visible_preview_rows.max(1);
        if let Some(viewport) = &mut self.preview_viewport {
            viewport.scroll(delta, rows);
            self.scroll_offset = viewport.top as usize;
            return;
        }
        let Some(Ok(Preview::Grid { total_rows, .. })) =
            self.preview.as_ref().and_then(|p| p.document.as_ref())
        else {
            return;
        };
        let total = *total_rows;
        self.scroll_offset = self
            .scroll_offset
            .saturating_add_signed(delta)
            .min(total.saturating_sub(rows));
    }
    fn refresh_preview(&mut self, width: f32, appearance: &Appearance) {
        let cell_width = appearance.typography.cell_width.max(1.0);
        let width = width - self.preview_gutter_columns() as f32 * cell_width;
        let columns = (width / cell_width).floor().clamp(1.0, 4096.0) as u16;
        let rows = self.visible_preview_rows.clamp(1, u16::MAX as usize) as u16;
        let cell = egui::vec2(cell_width, self.preview_row_height);
        let cell_bits = [cell.x.to_bits(), cell.y.to_bits()];
        if self.preview_viewport.is_some() {
            // Passive previews also cache a copy viewport for scrolling. That
            // cache must not suppress width-aware provider requests on resize.
            if self.preview_focus
                || self.preview.is_none()
                || self
                    .preview_key
                    .is_some_and(|key| key.2 == columns && key.3 == rows && key.7 == cell_bits)
            {
                return;
            }
            self.preview_viewport = None;
        }
        if !self.current_results() {
            return;
        }
        let Some(selection) = self.selection() else {
            if self.preview_key.take().is_some()
                && let Some(preview) = &mut self.preview
            {
                preview.clear();
            }
            return;
        };
        let Some(preview) = &mut self.preview else {
            return;
        };
        let foreground = appearance.palette.text;
        let background = appearance.palette.background;
        // Append-only publications do not change an existing selected item's
        // preview. Avoid restarting it for every incoming candidate batch.
        let row = crate::session::row(selection.member, selection.index);
        let version = if self.displayed.as_ref().is_some_and(|d| d.snapshot.append_only(row)) {
            0
        } else {
            selection.source_version
        };
        // Rows of two members can be at the same place in sources of the
        // same version. The member is part of what a preview is of.
        let version = version ^ ((selection.member as u64) << 56);
        let key = (
            version,
            selection.index,
            columns,
            rows,
            self.scroll_offset,
            u32::from_le_bytes(foreground.to_array()),
            u32::from_le_bytes(background.to_array()),
            cell_bits,
        );
        if self.preview_key != Some(key) {
            self.preview_key = Some(key);
            preview.request(PreviewRequest {
                initial_page: preview.document_selection != Some((version, selection.index)),
                document_version: version,
                selection,
                columns,
                rows,
                cell,
                scroll_offset: self.scroll_offset,
                foreground,
                background,
                wrap_text: self.config.preview_wrap,
            });
        }
    }
    fn busy(&self) -> bool {
        !self.closed
            && (!self.current_results()
                || self.displayed.as_ref().is_none_or(|d| !d.done)
                || (self.visible_preview_rows > 0
                    && self.preview.as_ref().is_some_and(|p| p.loading)))
    }
    fn preview_ui(&mut self, ui: &mut egui::Ui, appearance: &Appearance) {
        // Allocate every row, including loading/empty/short documents, so the
        // query and selected row never move when asynchronous content arrives.
        let height =
            self.visible_preview_rows as f32 * appearance.typography.page_row(ui.ctx());
        self.preview_rect = Some(
            egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height))
                .intersect(ui.clip_rect()),
        );
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_min_height(height);
                ui.set_max_height(height);
                self.ensure_preview_viewport();
                let gutter_columns = self.preview_gutter_columns();
                if gutter_columns == 0 || !self.preview_numbered() {
                    self.preview_content_ui(ui, appearance, PreviewLineNumbers::Off);
                    return;
                }
                // The gutter sits outside the content so copy-mode cell
                // coordinates, overlays and yanked text are unaffected.
                let gutter_width =
                    gutter_columns as f32 * appearance.typography.cell_width.max(1.0);
                let origin = ui.cursor().min;
                let content = egui::Rect::from_min_size(
                    origin + egui::vec2(gutter_width, 0.0),
                    egui::vec2((ui.available_width() - gutter_width).max(0.0), height),
                );
                let style = self.config.preview_line_numbers;
                let numbers = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(content)
                            .layout(egui::Layout::top_down(egui::Align::LEFT)),
                        |ui| self.preview_content_ui(ui, appearance, style),
                    )
                    .inner;
                let sizes = self.preview_row_sizes();
                paint_line_numbers(
                    ui,
                    egui::Rect::from_min_size(origin, egui::vec2(gutter_width, height)),
                    &numbers,
                    &sizes,
                    appearance,
                );
                if self.preview_gutter_columns() != gutter_columns {
                    // The next frame requests the preview at the new width.
                    ui.ctx().request_repaint();
                }
            },
        );
    }
    /// Whether the displayed preview takes a line-number gutter: a copy
    /// viewport, or a page that reports its rows' lines.
    fn preview_numbered(&self) -> bool {
        self.preview_viewport.is_some() || self.page_lines().is_some()
    }
    /// Lines of the worker's page, which is painted while there is no viewport.
    fn page_lines(&self) -> Option<&crate::preview::GridLines> {
        match self.preview.as_ref()?.document.as_ref()? {
            Ok(Preview::Grid { lines, .. }) => lines.as_ref(),
            _ => None,
        }
    }
    /// How large each row of the displayed preview is drawn, from its top.
    /// Empty when every row is text-sized.
    fn preview_row_sizes(&self) -> Vec<preview::RowSize> {
        let rows = self.visible_preview_rows;
        if let Some(copy) = &self.preview_viewport {
            return copy.row_sizes(rows);
        }
        match self.preview.as_ref().and_then(|p| p.document.as_ref()) {
            Some(Ok(document)) => {
                let sizes = preview::row_sizes(document, rows);
                if sizes.iter().all(|size| *size == preview::RowSize::TEXT) {
                    Vec::new()
                } else {
                    sizes
                }
            }
            _ => Vec::new(),
        }
    }
    /// Paint the preview document and return its gutter numbers, one per
    /// viewport row, when `numbers` is not `Off`.
    fn preview_content_ui(
        &mut self,
        ui: &mut egui::Ui,
        appearance: &Appearance,
        numbers: PreviewLineNumbers,
    ) -> Vec<Option<crate::preview_copy::GutterNumber>> {
        let rows = self.visible_preview_rows;
        if let Some(copy) = &mut self.preview_viewport {
            self.preview_rendered = true;
            let painter = self.page_painter.as_deref();
            copy.paint_layers(ui, appearance, rows, self.preview_focus, painter);
            self.scroll_offset = copy.top as usize;
            if numbers == PreviewLineNumbers::Off {
                return Vec::new();
            }
            self.preview_line_count = copy.line_count();
            return copy.line_numbers(rows, numbers, self.preview_focus);
        }
        match self
            .preview
            .as_ref()
            .and_then(|worker| worker.document.as_ref())
        {
            Some(Ok(document)) => {
                self.preview_rendered = true;
                let (document, painter) = (Cow::Borrowed(document), self.page_painter.as_deref());
                preview::paint_page(ui, document, Vec::new(), appearance, rows, painter);
            }
            Some(Err(error)) => {
                ui.colored_label(appearance.palette.error, error);
            }
            None => {}
        }
        // Without a viewport the preview is unfocused, so its numbers are the
        // page's absolute lines.
        let Some(lines) = self
            .page_lines()
            .filter(|_| numbers != PreviewLineNumbers::Off)
        else {
            return Vec::new();
        };
        let total = lines.total;
        let gutter = lines
            .starts
            .iter()
            .map(|line| {
                line.map(|line| crate::preview_copy::GutterNumber {
                    text: (line + 1).to_string(),
                    current: false,
                    left_aligned: false,
                })
            })
            .collect();
        self.preview_line_count = total;
        gutter
    }
    /// Height of one result: a line, or a card when the source has a row template.
    fn result_row_height(&self, ctx: &egui::Context, appearance: &Appearance) -> f32 {
        match self
            .displayed
            .as_ref()
            .and_then(|displayed| displayed.snapshot.row_template())
        {
            Some(template) => card_metrics(ctx, appearance, template).height,
            None => appearance.typography.preview_row_height(ctx),
        }
    }
    fn results_ui(
        &mut self,
        ui: &mut egui::Ui,
        appearance: &Appearance,
        accept: &mut bool,
        double_click: &mut bool,
    ) {
        let row_height = appearance.typography.preview_row_height(ui.ctx());
        if let Some(error) = &self.error {
            let height =
                self.visible_result_rows as f32 * self.result_row_height(ui.ctx(), appearance);
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), height),
                egui::Sense::hover(),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(self.id.with("error_message"))
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(error)
                                    .font(appearance.typography.normal.clone())
                                    .color(appearance.palette.error),
                            )
                            .wrap(),
                        );
                    });
            });
            return;
        }
        // Rows are rebuilt every frame. Input lines are capped (16 KiB by
        // default), so text and match positions for the visible rows are
        // cheap enough not to cache. The query is the same for every row.
        let template = self
            .displayed
            .as_ref()
            .and_then(|displayed| displayed.snapshot.row_template().cloned());
        let card = template
            .as_ref()
            .map(|template| card_metrics(ui.ctx(), appearance, template));
        let result_height = card.as_ref().map_or(row_height, |card| card.height);
        self.icons.poll();
        let mut first_rect = None;
        for (slot, line) in self.screen_lines().into_iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), result_height),
                egui::Sense::hover(),
            );
            first_rect.get_or_insert(rect);
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let index = match line {
                Line::Row(index) => index,
                Line::Title(title) => {
                    painter.text(
                        rect.left_center() + egui::vec2(12.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        &title,
                        appearance.typography.bold.clone(),
                        appearance.palette.accent,
                    );
                    continue;
                }
                // No result: a line that may say there are none.
                Line::Blank => usize::MAX,
            };
            if let Some(displayed) = &self.displayed
                && let Some(result) = displayed.output.results.get(index)
            {
                // What of the query this row's own source matches against.
                let effective_query =
                    displayed.snapshot.effective_query(result.node_index, &displayed.query);
                let response =
                    ui.interact(rect, self.id.with(("row", index)), egui::Sense::click());
                let hovered = response.hovered() && index != self.selected;
                if hovered {
                    painter.rect_filled(rect, 4, appearance.palette.hover_background());
                }
                if index == self.selected {
                    painter.rect_filled(rect, 4, appearance.palette.selection_background);
                    painter.rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(rect.left() + 1.5, rect.center().y),
                            egui::vec2(
                                3.0,
                                if card.is_some() {
                                    (rect.height() - 20.0).max(16.0)
                                } else {
                                    16.0
                                },
                            ),
                        ),
                        1.5,
                        appearance.palette.accent,
                    );
                }
                let display = if let (Some(template), Some(card)) = (&template, &card) {
                    let below = if self.config.layout == Layout::QueryBottom {
                        index.checked_sub(1)
                    } else {
                        Some(index + 1)
                    };
                    // The row below this one on screen is the next slot, in
                    // either layout. Its response isn't built yet, so test the
                    // pointer against its rect.
                    let below_rect = rect.translate(egui::vec2(0.0, result_height));
                    let below_hovered = ui.is_enabled() && ui.rect_contains_pointer(below_rect);
                    if slot + 1 < self.visible_result_rows
                        && !hovered
                        && !below_hovered
                        && below.is_some_and(|below| {
                            below < displayed.output.results.len()
                                && below != self.selected
                                && index != self.selected
                        })
                    {
                        let y = rect.bottom() - 0.5;
                        painter.line_segment(
                            [
                                egui::pos2(rect.left() + 12.0, y),
                                egui::pos2(rect.right() - 12.0, y),
                            ],
                            egui::Stroke::new(
                                1.0,
                                crate::appearance::blend(
                                    appearance.palette.background,
                                    appearance.palette.divider,
                                    0.3,
                                ),
                            ),
                        );
                    }
                    let fields = displayed
                        .snapshot
                        .row_fields(result.node_index)
                        .unwrap_or_default();
                    paint_card(
                        ui.ctx(),
                        &painter,
                        rect,
                        template,
                        card,
                        &fields,
                        effective_query.as_deref().unwrap_or(""),
                        index == self.selected,
                        &mut self.icons,
                        appearance,
                    )
                } else {
                    let display = displayed
                        .snapshot
                        .row_text(result.node_index, &displayed.query)
                        .unwrap_or_default();
                    // A row under a title is set in from it.
                    let mut inset =
                        if self.group_at(index).is_some() { GROUP_INDENT } else { 0.0 };
                    if let Some(row_icon) = &self.row_icon {
                        let size = (rect.height() - 2.0).max(1.0);
                        let square = egui::Rect::from_min_size(
                            egui::pos2(rect.left() + 12.0 + inset, rect.center().y - size / 2.0),
                            egui::vec2(size, size),
                        );
                        if let Some(reference) = displayed
                            .snapshot
                            .item(result.node_index)
                            .and_then(|item| row_icon(&item))
                        {
                            paint_icon(
                                ui.ctx(),
                                &painter,
                                square,
                                &reference,
                                &mut self.icons,
                                appearance,
                            );
                        }
                        inset += size + CARD_ICON_GAP;
                    }
                    paint_result_line(
                        ui,
                        &painter,
                        rect,
                        inset,
                        &display,
                        effective_query.as_deref().unwrap_or(""),
                        index == self.selected,
                        appearance,
                    );
                    display
                };
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        index == self.selected,
                        &display,
                    )
                });
                if response.clicked() {
                    self.leave_preview_focus();
                    self.start = None;
                    self.selected = index;
                    self.focus_query = true;
                    self.scroll_offset = 0;
                    if let Some(preview) = &mut self.preview {
                        preview.document_selection = None;
                    }
                    if self.config.accept_on_click && self.double_click_action().is_none() {
                        *accept = true;
                    }
                }
                if response.double_clicked() {
                    self.start = None;
                    self.selected = index;
                    if self.double_click_action().is_some() {
                        *double_click = true;
                    } else {
                        *accept = true;
                    }
                }
            } else if slot == self.visible_result_rows - 1
                && self
                    .displayed
                    .as_ref()
                    .is_none_or(|d| d.output.results.is_empty())
            {
                let text = if self.current_results()
                    && self.displayed.as_ref().is_some_and(|d| d.done)
                {
                        "No matches"
                    } else {
                        " "
                    };
                painter.text(
                    rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    text,
                    appearance.typography.normal.clone(),
                    appearance.palette.muted,
                );
            }
        }
        if self
            .notice_until
            .is_some_and(|until| until > Instant::now())
            && let Some(top) = first_rect
        {
            let results_rect = egui::Rect::from_min_size(
                top.min,
                egui::vec2(top.width(), self.visible_result_rows as f32 * result_height),
            );
            let galley = ui.painter().layout(
                self.notice.clone(),
                appearance.typography.normal.clone(),
                appearance.palette.success,
                (results_rect.width() - 32.0).max(1.0),
            );
            let toast = egui::Rect::from_center_size(
                results_rect.center(),
                galley.size() + egui::vec2(16.0, 6.0),
            );
            let painter = ui
                .painter()
                .with_clip_rect(results_rect.intersect(ui.clip_rect()));
            painter.rect_filled(toast, 3, appearance.palette.selection_background);
            painter.galley(
                toast.min + egui::vec2(8.0, 3.0),
                galley,
                appearance.palette.success,
            );
        }
        let hovered = first_rect.is_some_and(|first| {
            ui.rect_contains_pointer(egui::Rect::from_min_size(
                first.min,
                egui::vec2(
                    first.width(),
                    self.visible_result_rows as f32 * result_height,
                ),
            ))
        });
        let wheel = ui.input(|input| {
            if hovered {
                input.smooth_scroll_delta.y
            } else {
                0.0
            }
        });
        if ui.is_enabled() && wheel.abs() > 0.0 {
            self.move_selection(if wheel > 0.0 { 1 } else { -1 });
        }
    }
    fn query_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &Context,
        input_id: Id,
        appearance: &Appearance,
        complete: bool,
        interactive: bool,
    ) {
        let before = self.query.clone();
        let row_height = appearance.typography.preview_row_height(ctx);
        ui.horizontal(|ui| {
            let total = self.displayed.as_ref().map_or(0, |d| d.output.total);
            let matched = if self.current_results() {
                self.displayed.as_ref().map_or(0, |d| d.output.matched)
            } else {
                0
            };
            // Left-out source records, such as overlong lines, are mentioned
            // so missing results are not a silent surprise.
            let skipped = match self.session.skipped() {
                0 => String::new(),
                skipped => format!(" · {skipped} skipped"),
            };
            let count = format!("{matched}/{total}{skipped}");
            let count_size = ui
                .painter()
                .layout_no_wrap(
                    format!("{total}/{total}{skipped}"),
                    appearance.typography.normal.clone(),
                    appearance.palette.text,
                )
                .size();
            let status_width = count_size.x + 24.0;
            let edit = crate::query_box::QueryBox {
                id: input_id,
                prompt: &self.config.prompt,
                placeholder: &self.config.placeholder,
                interactive: interactive && !self.preview_focused(),
                reserve: status_width + ui.spacing().item_spacing.x,
            }
            .show(ui, appearance, row_height, &mut self.query);
            if interactive && self.focus_query && !self.preview_focused() {
                edit.response.request_focus();
                self.focus_query = false;
            }
            if before != self.query {
                let query = std::mem::replace(&mut self.query, before.clone());
                self.set_query(query);
            }
            self.query_cursor = edit.cursor;
            self.query_rect = edit.response.rect;
            self.query_text_pos = edit.text_pos;
            if !self.preview_focused() {
                self.refresh_completions();
            }
            if complete
                && let Some(completion) = self.suggestions.get(self.suggestion_selected).cloned()
                && self.apply_completion(&completion)
            {
                let cursor = self.query[..completion.replace.start + completion.replacement.len()]
                    .chars()
                    .count();
                let mut state = edit.state.clone();
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(cursor),
                    )));
                state.store(ctx, input_id);
                self.refresh_completions();
            }
            let (status_rect, _) =
                ui.allocate_exact_size(egui::vec2(status_width, row_height), egui::Sense::hover());
            if self.error.is_none() && self.busy() {
                let size = ui
                    .painter()
                    .layout_no_wrap(
                        count.clone(),
                        appearance.typography.normal.clone(),
                        appearance.palette.muted,
                    )
                    .size();
                let center =
                    egui::pos2(status_rect.right() - size.x - 14.0, status_rect.center().y);
                paint_loading_indicator(
                    ui,
                    egui::Rect::from_center_size(center, egui::vec2(12.0, 12.0)),
                    appearance.palette.muted,
                );
            }
            ui.painter().text(
                status_rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                count,
                appearance.typography.normal.clone(),
                appearance.palette.muted,
            );
        });
    }
    /// Draw within an existing host egui pass; no window, GL or platform ownership.
    /// Paint the picker. Disabled controls retain background rendering and
    /// worker updates without consuming input or requesting keyboard focus.
    pub fn show(
        &mut self,
        ctx: &Context,
        placement: Placement,
        appearance: &Appearance,
        disabled: bool,
    ) -> PickerOutput<S::Item> {
        self.show_mode(ctx, placement, appearance, !disabled)
    }
    fn show_mode(
        &mut self,
        ctx: &Context,
        mut placement: Placement,
        appearance: &Appearance,
        interactive: bool,
    ) -> PickerOutput<S::Item> {
        self.poll();
        if self
            .preview_viewport
            .as_ref()
            .is_some_and(|copy| !copy.valid())
        {
            self.leave_preview_focus();
        }
        self.refresh_completions();
        let input_id = self.id.with("query");
        let focus_id = if self.preview_focused() {
            self.id.with("preview-copy")
        } else {
            input_id
        };
        // The host decides which pane is interactive. Restore query focus before
        // processing input, including the first frame after a pane is uncovered.
        // An open palette has focus and takes the input instead.
        let palette_was_open = self.palette.is_some();
        ctx.memory_mut(|memory| {
            if interactive && !self.closed && !palette_was_open {
                memory.request_focus(focus_id);
            } else {
                if memory.has_focus(input_id) {
                    memory.surrender_focus(input_id);
                }
                if memory.has_focus(self.id.with("preview-copy")) {
                    memory.surrender_focus(self.id.with("preview-copy"));
                }
            }
        });
        let focused = ctx.memory(|m| {
            m.has_focus(input_id) || (m.focused().is_none() && m.had_focus_last_frame(input_id))
        }) || self.focus_query
            || self.preview_focused();
        let mut event = None;
        let mut accept = false;
        let mut double_click = false;
        let mut copy = false;
        let mut complete = false;
        let direction = if self.config.layout == Layout::QueryBottom {
            -1
        } else {
            1
        };
        // Commands run in order: those from `execute` and the palette, then
        // bound keys. A bound key is consumed only when its command applies,
        // so copy mode keeps the keys it uses itself.
        let mut actions = std::mem::take(&mut self.pending_actions);
        if interactive && !self.closed && focused {
            if !palette_was_open {
                ctx.input_mut(|input| {
                    let mut events = std::mem::take(&mut input.events).into_iter().peekable();
                    while let Some(event) = events.next() {
                        let binding = if let egui::Event::Key { key, modifiers, .. } = &event {
                            self.config.bindings.iter().find(|binding| {
                                binding.trigger == PickerTrigger::Key(*key)
                                    && same_binding_modifiers(binding.modifiers, *modifiers)
                                    && self.binding_applies(binding.action)
                            })
                        } else {
                            None
                        };
                        if let Some(binding) = binding {
                            let egui::Event::Key {
                                pressed, repeat, ..
                            } = event
                            else {
                                unreachable!()
                            };
                            if pressed && (!repeat || binding.action.repeats()) {
                                actions.push(binding.action);
                            }
                            if pressed && matches!(events.peek(), Some(egui::Event::Text(_))) {
                                events.next();
                            }
                        } else {
                            input.events.push(event);
                        }
                    }
                });
            }
        }
        // Only the first custom command reaches the host this frame.
        let mut custom_action = None;
        if !self.closed {
            for action in actions {
                if let Some(id) = self.run_action(action, ctx, placement.position, &mut copy) {
                    custom_action.get_or_insert(id);
                }
            }
        }
        // The palette takes every key while it is open; keys that arrived
        // with the one that opened it go nowhere.
        let palette_open = self.palette.is_some();
        if palette_open && !palette_was_open {
            ctx.input_mut(|input| input.events.clear());
        }
        let mut preview_handled = palette_open;
        if interactive && !self.closed && focused && !palette_open && self.preview_focused() {
            let events = ctx.input(|input| input.events.clone());
            if let Some(viewport) = &mut self.preview_viewport
                && viewport.input(ctx, &events, self.visible_preview_rows)
            {
                self.deactivate_preview_focus();
            }
            ctx.input_mut(|input| {
                input.events.retain(|event| {
                    !matches!(
                        event,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Copy
                            | egui::Event::Cut
                    )
                })
            });
            preview_handled = true;
        }
        if interactive && !self.closed && focused && !preview_handled {
            ctx.input_mut(|input| {
                // Unbound Ctrl+C chords, such as Ctrl+Shift+C outside copy
                // mode, copy the selected result as they always have.
                if input.consume_key(Modifiers::CTRL, Key::C) {
                    copy = true;
                }
                let suggestions_open = !self.suggestions.is_empty();
                if input.consume_key(Modifiers::NONE, Key::Escape) {
                    if suggestions_open {
                        self.dismissed_completion = Some((self.query.clone(), self.query_cursor));
                        self.suggestions.clear();
                        self.suggestion_selected = 0;
                        self.focus_query = true;
                    } else {
                        event = Some(PickerEvent::Cancelled);
                    }
                }
                if input.consume_key(Modifiers::NONE, Key::Enter) {
                    if suggestions_open {
                        complete = true;
                    } else {
                        accept = true;
                    }
                }
                if input.consume_key(Modifiers::NONE, Key::Tab) {
                    complete = true;
                }
                if suggestions_open {
                    if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                        self.suggestion_selected = self
                            .suggestion_selected
                            .checked_sub(1)
                            .unwrap_or(self.suggestions.len().saturating_sub(1));
                    }
                    if input.consume_key(Modifiers::NONE, Key::ArrowDown)
                        && !self.suggestions.is_empty()
                    {
                        self.suggestion_selected =
                            (self.suggestion_selected + 1) % self.suggestions.len();
                    }
                }
                for (key, modifiers, delta) in [
                    (Key::N, Modifiers::CTRL, 1),
                    (Key::ArrowDown, Modifiers::NONE, direction),
                    (Key::ArrowUp, Modifiers::NONE, -direction),
                    (
                        Key::PageDown,
                        Modifiers::NONE,
                        direction * self.visible_result_rows as isize,
                    ),
                    (
                        Key::PageUp,
                        Modifiers::NONE,
                        -direction * self.visible_result_rows as isize,
                    ),
                ] {
                    if input.consume_key(modifiers, key) {
                        self.move_selection(delta);
                    }
                }

                input.events.retain(|e| {
                    if matches!(e, egui::Event::Copy) {
                        copy = true;
                        false
                    } else {
                        true
                    }
                });
            });
        }
        placement.position = self.effective_position(placement.position);
        let row_height = appearance.typography.preview_row_height(ctx);
        let full_pane = placement.position == crate::Position::FullPane;
        let available = (placement.bounds.height()
            - if full_pane {
                0.0
            } else {
                2.0 * placement.margin.max(0.0)
            })
        .max(0.0);
        let has_header = self
            .displayed
            .as_ref()
            .is_some_and(|displayed| displayed.snapshot.has_header(&self.query));
        let header_height = if has_header { row_height } else { 0.0 };
        let result_height = self.result_row_height(ctx, appearance);
        // Room for the preview's divider only when a preview can show.
        let overhead =
            if (self.preview.is_some() || self.external_preview) && self.config.preview_visible {
                PREVIEW_OVERHEAD
            } else {
                RESULTS_OVERHEAD
            };
        self.visible_result_rows = self.config.result_rows.clamp(1, 256).min(
            rows_below_query(
                available - overhead - header_height,
                row_height,
                result_height,
            )
            .floor()
            .max(1.0) as usize,
        );
        // The header of the rows on screen. With members that have none,
        // its room is kept while their rows are all there is to see, so the
        // list does not move as the selection goes from one member's rows
        // to another's.
        let header = self.displayed.as_ref().filter(|_| has_header).map(|displayed| {
            let results = &displayed.output.results;
            let rows: Vec<usize> = (self.screen_lines().into_iter())
                .filter_map(|line| match line {
                    Line::Row(result) => results.get(result).map(|result| result.node_index),
                    _ => None,
                })
                .collect();
            displayed.snapshot.header(&self.query, rows.iter().copied()).unwrap_or_default()
        });
        let preview_row_height = appearance.typography.page_row(ctx);
        self.preview_row_height = preview_row_height;
        let remaining = (available
            - row_height
            - self.visible_result_rows as f32 * result_height
            - PREVIEW_OVERHEAD
            - header_height)
            .max(0.0);
        self.preview_rect = None;
        self.preview_rendered = false;
        self.visible_preview_rows =
            if (self.preview.is_some() || self.external_preview) && self.config.preview_visible {
                let capacity = (remaining / preview_row_height).floor() as usize;
                if full_pane {
                    capacity.min(u16::MAX as usize)
                } else {
                    self.config.preview_rows.clamp(1, 256).min(capacity)
                }
            } else {
                0
            };
        if full_pane && self.visible_preview_rows == 0 {
            // The pane belongs to results when there is no visible preview.
            // Reserve the query, divider, frame margins, and optional header.
            self.visible_result_rows = rows_below_query(
                available - PANEL_FRAME_HEIGHT - DIVIDER_HEIGHT - header_height,
                row_height,
                result_height,
            )
            .floor()
            .clamp(1.0, u16::MAX as f32) as usize;
        }
        if std::mem::take(&mut self.started) {
            // Started on a row far down the list, before it was known how
            // many lines show: as many of the rows before it are shown as
            // leave no line empty after the last.
            let lines = self.displayed.as_ref().map_or(0, |d| d.output.results.len())
                + self.titles().len();
            self.visible_top =
                self.visible_top.min(lines.saturating_sub(self.visible_result_rows));
        }
        self.keep_selected_visible();
        let has_preview = self.visible_preview_rows > 0;
        if !has_preview {
            self.leave_preview_focus();
        }
        let height = row_height
            + self.visible_result_rows as f32 * result_height
            + self.visible_preview_rows as f32 * preview_row_height
            + if has_preview {
                PREVIEW_OVERHEAD
            } else {
                RESULTS_OVERHEAD
            }
            + header_height;
        let rect = placement.rect(height);
        if has_preview {
            self.refresh_preview((rect.width() - PANEL_FRAME_WIDTH).max(1.0), appearance);
        }
        if !self.closed && rect.is_positive() {
            let previous_size =
                ctx.memory(|memory| memory.area_rect(self.id).map(|rect| rect.size()));
            let area = egui::Area::new(self.id)
                .fade_in(false)
                .order(if interactive {
                    egui::Order::Foreground
                } else {
                    egui::Order::Middle
                })
                .interactable(interactive && !palette_open)
                .fixed_pos(rect.min)
                .show(ctx, |ui| {
                    ui.set_clip_rect(rect.intersect(placement.bounds).intersect(ui.clip_rect()));
                    panel_frame(appearance)
                        .show(ui, |ui| {
                            ui.set_width((rect.width() - PANEL_FRAME_WIDTH).max(1.0));
                            if full_pane {
                                ui.set_min_height((rect.height() - PANEL_FRAME_HEIGHT).max(0.0));
                            }
                            panel_style(ui, appearance);
                            if self.config.layout == Layout::QueryTop {
                                self.query_ui(
                                    ui,
                                    ctx,
                                    input_id,
                                    appearance,
                                    complete,
                                    interactive && !palette_open,
                                );
                                divider(ui, appearance);
                            }
                            if has_preview {
                                self.preview_ui(ui, appearance);
                                divider(ui, appearance);
                            }
                            if full_pane && self.config.layout == Layout::QueryBottom {
                                // Keep results next to the bottom query. Any
                                // unused pane height belongs above this block.
                                let block_height = header_height
                                    + row_height
                                    + self.visible_result_rows as f32 * result_height
                                    + DIVIDER_HEIGHT;
                                let gap = rect.bottom()
                                    - PANEL_INSET_BOTTOM
                                    - ui.cursor().top()
                                    - block_height;
                                ui.add_space(gap.max(0.0));
                            }
                            if let Some(header) = &header {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), row_height),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .with_clip_rect(rect.intersect(ui.clip_rect()))
                                    .text(
                                        rect.left_center() + egui::vec2(12.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        header,
                                        appearance.typography.bold.clone(),
                                        appearance.palette.accent,
                                    );
                                let underline = if header.is_empty() { 0.0 } else { 1.5 };
                                ui.painter()
                                    .with_clip_rect(rect.intersect(ui.clip_rect()))
                                    .line_segment(
                                        [
                                            egui::pos2(rect.left() + 12.0, rect.bottom() - 1.0),
                                            egui::pos2(rect.right() - 12.0, rect.bottom() - 1.0),
                                        ],
                                        egui::Stroke::new(
                                            underline,
                                            egui::Color32::from_rgb(0xd7, 0x99, 0x21),
                                        ),
                                    );
                            }
                            if interactive {
                                self.results_ui(ui, appearance, &mut accept, &mut double_click);
                            } else {
                                ui.scope_builder(egui::UiBuilder::new().disabled(), |ui| {
                                    self.results_ui(ui, appearance, &mut accept, &mut double_click)
                                });
                            }
                            if self.config.layout == Layout::QueryBottom {
                                divider(ui, appearance);
                                self.query_ui(
                                    ui,
                                    ctx,
                                    input_id,
                                    appearance,
                                    complete,
                                    interactive && !palette_open,
                                );
                            }
                        });
                });
            if event.is_none()
                && !accept
                && previous_size.is_none_or(|size| {
                    (size.x - area.response.rect.width()).abs() > 0.5
                        || (size.y - area.response.rect.height()).abs() > 0.5
                })
            {
                ctx.request_discard("resolve shared picker size before presentation");
            }
        }
        let finished = match interactive && !self.closed {
            true => self.palette_ui(ctx, rect, appearance),
            false => None,
        };
        if interactive
            && !self.closed
            && self.palette.is_none()
            && !self.preview_focused()
            && event.is_none()
        {
            self.completion_ui(ctx, placement.bounds, appearance);
        }
        // What a page of the palette finished with is for the result the
        // page was about.
        if event.is_none() && self.result_actions_enabled {
            event = finished.map(|finished| match finished {
                Finished::Custom { action, selection } => {
                    PickerEvent::CustomAction { action, selection }
                }
                Finished::Answered {
                    ask,
                    text,
                    selection,
                } => PickerEvent::Answered {
                    ask,
                    text,
                    selection,
                },
            });
        }
        if event.is_none()
            && self.result_actions_enabled
            && let Some(selection) = self.selection()
        {
            if double_click {
                if let Some(action) = self.double_click_action() {
                    let mut copy = false;
                    if let Some(action) =
                        self.run_action(action, ctx, placement.position, &mut copy)
                    {
                        event = Some(PickerEvent::CustomAction { action, selection });
                    } else if copy {
                        self.copy_selection(ctx, &selection);
                    }
                }
            } else if accept {
                event = Some(PickerEvent::Accepted(selection));
            } else if copy {
                self.copy_selection(ctx, &selection);
            } else if let Some(action) = custom_action {
                event = Some(PickerEvent::CustomAction { action, selection });
            }
        }
        let busy = self.busy();
        if busy {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let frame_selection = match &event {
            Some(PickerEvent::Accepted(_))
            | Some(PickerEvent::CustomAction { .. })
            | Some(PickerEvent::Answered { .. }) => None,
            _ => self.selection(),
        };
        PickerOutput {
            frame_selection,
            preview_rendered: self.preview_rendered,
            preview_selection: self
                .preview
                .as_ref()
                .filter(|worker| !worker.loading)
                .and_then(|worker| worker.document_selection),
            preview_rect: if self.closed || self.palette.is_some() {
                None
            } else {
                self.preview_rect
            },
            event,
            wants_keyboard: interactive
                && !self.closed
                && (self.palette.is_some()
                    || self.preview_focused()
                    || ctx.memory(|m| m.has_focus(input_id))),
            busy,
            matched: if self.current_results() {
                self.displayed.as_ref().map_or(0, |d| d.output.matched)
            } else {
                0
            },
            total: self.displayed.as_ref().map_or(0, |d| d.output.total),
            rect,
        }
    }
}
/// The frame a page is drawn in.
pub(crate) fn panel_frame(appearance: &Appearance) -> egui::Frame {
    egui::Frame::new()
        .fill(appearance.palette.background)
        .stroke(egui::Stroke::new(PANEL_BORDER, appearance.palette.divider))
        .corner_radius(PANEL_RADIUS)
        .inner_margin(PANEL_MARGIN)
}
/// Rows that touch, and the palette's text, cursor and selection colors.
pub(crate) fn panel_style(ui: &mut egui::Ui, appearance: &Appearance) {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.visuals_mut().override_text_color = Some(appearance.palette.text);
    ui.visuals_mut().text_cursor.stroke = egui::Stroke::new(2.0, appearance.palette.text);
    ui.visuals_mut().selection.bg_fill = appearance.palette.selection_background;
    ui.visuals_mut().selection.stroke.color = appearance.palette.selection_text;
}
pub(crate) fn divider(ui: &mut egui::Ui, appearance: &Appearance) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), DIVIDER_HEIGHT),
        egui::Sense::hover(),
    );
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        egui::Stroke::new(1.5, appearance.palette.divider.gamma_multiply(0.8)),
    );
}
pub(crate) fn paint_loading_indicator(ui: &egui::Ui, rect: egui::Rect, color: egui::Color32) {
    let center = rect.center();
    let dot_size = rect.height() / 4.0;
    let dot_step = (rect.height() - dot_size) / 2.0;
    let phase = (ui.input(|input| input.time) * 12.0) as usize % 8;
    for (dot, (x, y)) in [
        (-1.0, -1.0),
        (0.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        let alpha = 1.0 - ((dot + 8 - phase) % 8) as f32 * 0.11;
        ui.painter().rect_filled(
            egui::Rect::from_center_size(
                center + egui::vec2(x * dot_step, y * dot_step),
                egui::vec2(dot_size, dot_size),
            ),
            0.0,
            color.gamma_multiply(alpha),
        );
    }
    ui.ctx().request_repaint_after(Duration::from_millis(80));
}
/// Marks text hidden at either end of a result row.
const RESULT_ELLIPSIS: char = '…';
/// Most characters after the last match kept visible when a row is shifted.
const RESULT_MATCH_CONTEXT: usize = 8;
/// Gap between result text and the row's right edge.
const RESULT_RIGHT_PADDING: f32 = 4.0;

/// The part of a result row's text that is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResultWindow {
    /// Byte range of the visible text.
    start: usize,
    end: usize,
    /// Text is hidden before `start`.
    leading: bool,
    /// Text is hidden after `end`.
    trailing: bool,
}

/// Character painted for `c`: a row is one line, so control characters
/// cannot be painted as they are.
fn result_display_char(c: char) -> char {
    if c == '\t' {
        ' '
    } else if c.is_control() {
        char::REPLACEMENT_CHARACTER
    } else {
        c
    }
}

/// Choose the part of `text` that fits in `available` points, given each
/// character's width (`matched` characters use the bold font). Text that fits
/// is shown whole. Otherwise the start is kept if the last match is visible
/// there; if not, the text shifts left so the match ends near the right edge
/// with a little following context, as fzf does. Ellipses mark hidden text and
/// their width is reserved. Only characters near the window are measured.
fn result_window(
    text: &str,
    positions: &[usize],
    available: f32,
    mut width: impl FnMut(char, bool) -> f32,
) -> ResultWindow {
    let matched = |offset: usize| positions.binary_search(&offset).is_ok();
    let ellipsis = width(RESULT_ELLIPSIS, false);
    let mut used = 0.0;
    // Longest prefix that leaves room for a trailing ellipsis.
    let mut prefix_end = 0;
    let mut fits = true;
    for (offset, c) in text.char_indices() {
        used += width(result_display_char(c), matched(offset));
        if used > available {
            fits = false;
            break;
        }
        if used <= available - ellipsis {
            prefix_end = offset + c.len_utf8();
        }
    }
    if fits {
        return ResultWindow {
            start: 0,
            end: text.len(),
            leading: false,
            trailing: false,
        };
    }
    let start_kept = ResultWindow {
        start: 0,
        end: prefix_end,
        leading: false,
        trailing: true,
    };
    let Some(&last) = positions
        .last()
        .filter(|&&last| last < text.len() && text.is_char_boundary(last))
    else {
        return start_kept;
    };
    let match_end = last + text[last..].chars().next().map_or(0, char::len_utf8);
    if match_end <= prefix_end {
        return start_kept;
    }
    // Context after the match takes at most a quarter of the row.
    let mut end = match_end;
    let mut context = 0.0;
    for c in text[match_end..].chars().take(RESULT_MATCH_CONTEXT) {
        context += width(result_display_char(c), false);
        if context > available / 4.0 {
            break;
        }
        end += c.len_utf8();
    }
    let trailing = end < text.len();
    let budget = available - ellipsis - if trailing { ellipsis } else { 0.0 };
    let mut start = end;
    let mut used = 0.0;
    for (offset, c) in text[..end].char_indices().rev() {
        used += width(result_display_char(c), matched(offset));
        if used > budget {
            break;
        }
        start = offset;
    }
    ResultWindow {
        start,
        end,
        leading: start > 0,
        trailing,
    }
}

fn result_format(matched: bool, selected: bool, appearance: &Appearance) -> egui::TextFormat {
    egui::TextFormat {
        font_id: if matched {
            appearance.typography.bold.clone()
        } else {
            appearance.typography.normal.clone()
        },
        color: if matched {
            appearance.palette.match_highlight
        } else if selected {
            appearance.palette.selection_text
        } else {
            appearance.palette.text
        },
        ..Default::default()
    }
}

/// Vertical padding above the first and below the last line of a card.
const CARD_PADDING_Y: f32 = 6.0;
/// Space between card lines.
const CARD_LINE_GAP: f32 = 1.0;
/// Space between an icon and what follows it.
const CARD_ICON_GAP: f32 = 6.0;
/// How far a row under a group's title is set in from it.
const GROUP_INDENT: f32 = 16.0;
/// Space between slots on a card line.
const CARD_SLOT_GAP: f32 = 16.0;
/// The share of a line that right-aligned slots may take.
const CARD_RIGHT_SHARE: f32 = 0.6;

/// Line heights, the leading icon's column and the total height of every
/// card in a template.
#[derive(Clone, Debug, PartialEq)]
struct CardMetrics {
    line_heights: Vec<f32>,
    /// Width of the leading icon's column, its gap included; 0 without one.
    leading: f32,
    height: f32,
}

fn card_font(style: RowStyle, matched: bool, appearance: &Appearance) -> egui::FontId {
    let base = if matched {
        &appearance.typography.bold
    } else {
        &appearance.typography.normal
    };
    if style == RowStyle::Title {
        egui::FontId::new((base.size * 1.15).round(), base.family.clone())
    } else {
        base.clone()
    }
}

fn card_color(style: RowStyle, selected: bool, appearance: &Appearance) -> egui::Color32 {
    let palette = &appearance.palette;
    match style {
        RowStyle::Muted => palette.muted,
        RowStyle::Accent => palette.accent,
        RowStyle::Normal | RowStyle::Title if selected => palette.selection_text,
        RowStyle::Normal | RowStyle::Title => palette.text,
    }
}

/// The height, in points, of a picker showing `rows` results without a preview
/// or column header: as cards when `template` is set, else as lines. Hosts that
/// size a window to its results can call it before any results arrive, and add
/// the placement's margins.
pub fn results_height(
    ctx: &egui::Context,
    appearance: &Appearance,
    template: Option<&RowTemplate>,
    rows: usize,
) -> f32 {
    let row_height = appearance.typography.preview_row_height(ctx);
    let result_height = template.map_or(row_height, |template| {
        card_metrics(ctx, appearance, template).height
    });
    row_height + rows.clamp(1, 256) as f32 * result_height + RESULTS_OVERHEAD
}

/// Each line is as tall as its tallest font; the card height is rounded to a
/// whole physical pixel so stacked cards stay aligned. The leading icon is a
/// square as tall as the title line.
fn card_metrics(
    ctx: &egui::Context,
    appearance: &Appearance,
    template: &RowTemplate,
) -> CardMetrics {
    let line_heights: Vec<f32> = ctx.fonts_mut(|fonts| {
        template
            .lines
            .iter()
            .map(|line| {
                let styles = line.slots.iter().map(|slot| slot.style);
                styles
                    .chain(std::iter::once(RowStyle::Normal))
                    .map(|style| {
                        fonts
                            .row_height(&card_font(style, false, appearance))
                            .max(fonts.row_height(&card_font(style, true, appearance)))
                    })
                    .fold(0.0, f32::max)
            })
            .collect()
    });
    let content: f32 = line_heights.iter().sum::<f32>()
        + CARD_LINE_GAP * line_heights.len().saturating_sub(1) as f32;
    let scale = ctx.pixels_per_point().max(0.01);
    let height = ((content + 2.0 * CARD_PADDING_Y) * scale).round() / scale;
    let leading = match template.leading {
        Some(_) => {
            line_heights.get(template.title_line()).copied().unwrap_or(0.0) + CARD_ICON_GAP
        }
        None => 0.0,
    };
    CardMetrics {
        line_heights,
        leading,
        height,
    }
}

/// Match positions per field. The highlighted fields are joined in template
/// order and matched once, so a query whose terms fall in different fields
/// still highlights each of them; positions are mapped back to each field.
fn card_match_positions(
    template: &RowTemplate,
    fields: &RowFields,
    query: &str,
) -> std::collections::HashMap<usize, Vec<usize>> {
    let mut positions = std::collections::HashMap::new();
    if query.is_empty() {
        return positions;
    }
    let mut joined = String::new();
    let mut ranges: Vec<(usize, usize, usize)> = Vec::new();
    for slot in template.lines.iter().flat_map(|line| &line.slots) {
        if !slot.highlight || ranges.iter().any(|&(field, ..)| field == slot.field) {
            continue;
        }
        if !joined.is_empty() {
            joined.push_str("  ");
        }
        let start = joined.len();
        joined.push_str(fields.get(slot.field));
        ranges.push((slot.field, start, joined.len()));
    }
    let mut matched = resolve_match_positions(query, &joined);
    matched.sort_unstable();
    matched.dedup();
    for (field, start, end) in ranges {
        let local: Vec<usize> = matched
            .iter()
            .filter(|&&p| p >= start && p < end)
            .map(|&p| p - start)
            .collect();
        if !local.is_empty() {
            positions.insert(field, local);
        }
    }
    positions
}

/// Paint one card in `rect` and return its accessible label: the text slots'
/// values (icon references are not words, so icons are left out).
#[allow(clippy::too_many_arguments)]
fn paint_card(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: egui::Rect,
    template: &RowTemplate,
    metrics: &CardMetrics,
    fields: &RowFields,
    query: &str,
    selected: bool,
    icons: &mut IconCache,
    appearance: &Appearance,
) -> String {
    let positions = card_match_positions(template, fields, query);
    let no_positions = Vec::new();
    let text_left = rect.left() + 12.0 + metrics.leading;
    let text_right = rect.right() - RESULT_RIGHT_PADDING - 8.0;
    let mut label = Vec::new();
    let mut y = rect.top() + CARD_PADDING_Y;
    let title_line = template.title_line();
    for (line_index, (line, &height)) in
        template.lines.iter().zip(&metrics.line_heights).enumerate()
    {
        let center_y = y + height / 2.0;
        if line_index == title_line
            && let Some(leading) = &template.leading
        {
            let size = metrics.leading - CARD_ICON_GAP;
            let square = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 12.0, center_y - size / 2.0),
                egui::vec2(size, size),
            );
            paint_icon(ctx, painter, square, fields.get(leading.field), icons, appearance);
        }
        let mut left = text_left;
        let mut right = text_right;
        let mut paint_slot = |slot: &RowSlot, available: f32, anchor: f32, align: RowAlign| -> f32 {
            let text = fields.get(slot.field);
            if text.is_empty() || available <= 0.0 {
                return 0.0;
            }
            if slot.kind == SlotKind::Icon {
                if available < height {
                    return 0.0;
                }
                let x = match align {
                    RowAlign::Left => anchor,
                    RowAlign::Right => anchor - height,
                };
                let square = egui::Rect::from_min_size(
                    egui::pos2(x, center_y - height / 2.0),
                    egui::vec2(height, height),
                );
                let painted = paint_icon(ctx, painter, square, text, icons, appearance);
                return if painted { height } else { 0.0 };
            }
            let slot_positions = if slot.highlight {
                positions.get(&slot.field).unwrap_or(&no_positions)
            } else {
                &no_positions
            };
            let window = ctx.fonts_mut(|fonts| {
                result_window(text, slot_positions, available, |c, matched| {
                    fonts.glyph_width(&card_font(slot.style, matched, appearance), c)
                })
            });
            let ellipsis = egui::TextFormat {
                font_id: card_font(slot.style, false, appearance),
                color: appearance.palette.muted,
                ..Default::default()
            };
            let job = window_layout(text, window, slot_positions, ellipsis, |matched| {
                egui::TextFormat {
                    font_id: card_font(slot.style, matched, appearance),
                    color: if matched {
                        appearance.palette.match_highlight
                    } else {
                        card_color(slot.style, selected, appearance)
                    },
                    ..Default::default()
                }
            });
            let galley = painter.layout_job(job);
            let width = galley.size().x;
            let x = match align {
                RowAlign::Left => anchor,
                RowAlign::Right => anchor - width,
            };
            painter.galley(
                egui::pos2(x, center_y - galley.size().y / 2.0),
                galley,
                appearance.palette.text,
            );
            width
        };
        let gap = |slot: &RowSlot| match slot.kind {
            SlotKind::Icon => CARD_ICON_GAP,
            SlotKind::Text => CARD_SLOT_GAP,
        };
        // Right slots first, from the right edge inward, so they keep their
        // width; left slots then share what is left, in order.
        let line_width = (right - left).max(0.0);
        for slot in line
            .slots
            .iter()
            .rev()
            .filter(|s| s.align == RowAlign::Right)
        {
            let budget = (line_width * CARD_RIGHT_SHARE - (text_right - right)).min(right - left);
            let width = paint_slot(slot, budget, right, RowAlign::Right);
            if width > 0.0 {
                right -= width + gap(slot);
            }
        }
        for slot in line.slots.iter().filter(|s| s.align == RowAlign::Left) {
            let width = paint_slot(slot, right - left, left, RowAlign::Left);
            if width > 0.0 {
                left += width + gap(slot);
            }
        }
        for slot in line.slots.iter().filter(|s| s.kind == SlotKind::Text) {
            let text = fields.get(slot.field);
            if !text.is_empty() {
                label.push(text);
            }
        }
        y += height + CARD_LINE_GAP;
    }
    label.join(" — ")
}

/// Paint a one-line result: `display` with query matches highlighted, shifted
/// so the last match stays visible.
fn paint_result_line(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    inset: f32,
    display: &str,
    query: &str,
    selected: bool,
    appearance: &Appearance,
) {
    let mut positions = resolve_match_positions(query, display);
    positions.sort_unstable();
    positions.dedup();
    let text_left = rect.left() + 12.0 + inset;
    let available = (rect.right() - text_left - RESULT_RIGHT_PADDING).max(0.0);
    let typography = &appearance.typography;
    let window = ui.fonts_mut(|fonts| {
        result_window(display, &positions, available, |c, matched| {
            let font = if matched {
                &typography.bold
            } else {
                &typography.normal
            };
            fonts.glyph_width(font, c)
        })
    });
    let job = result_window_layout(display, window, &positions, selected, appearance);
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
        galley,
        appearance.palette.text,
    );
}

/// Rows that fit in `space` below a query row of `row_height`, each
/// `result_height` tall. One-line results keep the original arithmetic.
fn rows_below_query(space: f32, row_height: f32, result_height: f32) -> f32 {
    if result_height == row_height {
        space / row_height - 1.0
    } else {
        (space - row_height) / result_height
    }
}

/// Lay out `window` of `text`, one section per run of matched or unmatched
/// characters. `positions` must be sorted.
fn result_window_layout(
    text: &str,
    window: ResultWindow,
    positions: &[usize],
    selected: bool,
    appearance: &Appearance,
) -> egui::text::LayoutJob {
    let ellipsis = egui::TextFormat {
        font_id: appearance.typography.normal.clone(),
        color: appearance.palette.muted,
        ..Default::default()
    };
    window_layout(text, window, positions, ellipsis, |matched| {
        result_format(matched, selected, appearance)
    })
}

/// Lay out `window` of `text` with `format(matched)` for each run and
/// `ellipsis` for the markers of hidden text. `positions` must be sorted.
fn window_layout(
    text: &str,
    window: ResultWindow,
    positions: &[usize],
    ellipsis: egui::TextFormat,
    format: impl Fn(bool) -> egui::TextFormat,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    if window.leading {
        job.append(&RESULT_ELLIPSIS.to_string(), 0.0, ellipsis.clone());
    }
    let mut next = positions.partition_point(|&p| p < window.start);
    let mut run = String::new();
    let mut run_matched = false;
    for (offset, c) in text[window.start..window.end].char_indices() {
        let offset = window.start + offset;
        while positions.get(next).is_some_and(|&p| p < offset) {
            next += 1;
        }
        let matched = positions.get(next) == Some(&offset);
        if matched != run_matched && !run.is_empty() {
            job.append(&run, 0.0, format(run_matched));
            run.clear();
        }
        run_matched = matched;
        run.push(result_display_char(c));
    }
    if !run.is_empty() {
        job.append(&run, 0.0, format(run_matched));
    }
    if window.trailing {
        job.append(&RESULT_ELLIPSIS.to_string(), 0.0, ellipsis);
    }
    job
}

fn highlighted_layout(
    text: &str,
    positions: &[usize],
    selected: bool,
    appearance: &Appearance,
) -> egui::text::LayoutJob {
    let mut positions = positions.to_vec();
    positions.sort_unstable();
    positions.dedup();
    let whole = ResultWindow {
        start: 0,
        end: text.len(),
        leading: false,
        trailing: false,
    };
    result_window_layout(text, whole, &positions, selected, appearance)
}
#[cfg(test)]
mod query_parity_tests {
    use super::*;
    use nfm_picker_sources::structured::{
        StructuredSchema, StructuredStreamingSnapshot, StructuredStreamingStore,
    };
    use nfm_search_core::snapshot_store::SnapshotStore;
    fn make() -> (Context, Picker<StructuredStreamingSnapshot>) {
        let ctx = Context::default();
        let mut rows = StructuredStreamingStore::new(
            StructuredSchema::new(vec!["Name".into(), "Status".into(), "CPU".into()]).unwrap(),
        );
        for row in [
            ["alpha one", "Running", "10"],
            ["beta", "Stopped", "20"],
            ["猫 server", "Running", "30"],
        ] {
            rows.add_record(&csv::StringRecord::from(row.to_vec()))
                .unwrap();
        }
        let store = Arc::new(SnapshotStore::new());
        store.publish(rows.snapshot());
        store.complete();
        (
            ctx.clone(),
            Picker::new(
                "query-parity",
                &ctx,
                store,
                PickerConfig {
                    preview_visible: false,
                    ..Default::default()
                },
            ),
        )
    }
    fn wait(picker: &mut Picker<StructuredStreamingSnapshot>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !picker.current_results() {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_host_says_what_an_action_did_as_a_copy_is_confirmed() {
        let (ctx, mut picker) = make();
        picker.notify(&ctx, "Closed workspace 2");
        assert_eq!(picker.notice, "Closed workspace 2");
        assert!(picker.notice_until.is_some_and(|until| until > Instant::now()));
        // A copy after it says so in the notice's place, as before.
        picker.notify_copied_value(&ctx, "a\tb");
        assert_eq!(picker.notice, "Copied: a\\tb");
        picker.notify_copied_value(&ctx, "");
        assert_eq!(picker.notice, "Copied");
    }

    #[test]
    fn hosts_focus_the_preview_without_toggling_it_back_off() {
        let (ctx, mut picker) = make();
        picker.set_query("a");
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "preview");
        assert!(!picker.preview_focused());
        assert!(picker.focus_preview(&ctx));
        assert!(picker.focus_preview(&ctx));
        assert!(picker.preview_focused());
    }

    #[test]
    fn full_pane_shortcut_retains_selection_restores_placement_and_resets_copy() {
        let (ctx, mut picker) = make();
        picker.set_query("a");
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "preview");
        picker.toggle_preview_focus(&ctx);
        picker.preview_viewport.as_mut().unwrap().mode.cursor.x = 3;
        let selected = picker.selection().unwrap().index;
        let shortcut = || modified_key(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
        draw(
            &ctx,
            &mut picker,
            vec![shortcut(), egui::Event::Text("F".into())],
        );
        assert_eq!(picker.placement_override, Some(crate::Position::FullPane));
        assert_eq!(picker.query(), "a");
        assert_eq!(
            picker.effective_position(crate::Position::Center),
            crate::Position::FullPane
        );
        assert_eq!(picker.selection().unwrap().index, selected);
        assert!(!picker.preview_focused());
        // The preview reloads at the new size; any viewport is a fresh one.
        assert!(
            picker
                .preview_viewport
                .as_ref()
                .is_none_or(|copy| copy.mode.cursor.x == 0)
        );
        let mut repeat = shortcut();
        if let egui::Event::Key { repeat, .. } = &mut repeat {
            *repeat = true;
        }
        draw(&ctx, &mut picker, vec![repeat]);
        assert_eq!(picker.placement_override, Some(crate::Position::FullPane));
        let mut release = shortcut();
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        draw(&ctx, &mut picker, vec![release]);
        draw(&ctx, &mut picker, vec![shortcut()]);
        assert_eq!(picker.placement_override, None);
        assert_eq!(picker.selection().unwrap().index, selected);
        assert_eq!(
            picker.effective_position(crate::Position::Center),
            crate::Position::Center
        );
    }

    #[test]
    fn full_pane_shortcut_restores_host_geometry_including_full_pane_default() {
        for configured in [crate::Position::Cursor, crate::Position::FullPane] {
            let (ctx, mut picker) = make();
            wait(&mut picker);
            picker.set_external_preview(true);
            let bounds =
                egui::Rect::from_min_size(egui::pos2(20.0, 30.0), egui::vec2(800.0, 700.0));
            let mut placement = Placement::new(bounds);
            placement.position = configured;
            placement.width = 400.0;
            placement.anchor = Some(egui::pos2(100.0, 150.0));
            let mut original = None;
            for step in 0..5 {
                let events = if step == 1 || step == 3 {
                    vec![modified_key(Key::F, Modifiers::CTRL | Modifiers::SHIFT)]
                } else if step == 2 {
                    let mut release = modified_key(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
                    if let egui::Event::Key { pressed, .. } = &mut release {
                        *pressed = false;
                    }
                    vec![release]
                } else {
                    vec![]
                };
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000.0, 900.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let output =
                            picker.show(ui.ctx(), placement, &Appearance::default(), false);
                        if step == 0 {
                            original = Some(output.rect);
                        }
                        if step == 1 {
                            if configured == crate::Position::FullPane {
                                assert_ne!(output.rect, bounds);
                            } else {
                                assert_eq!(output.rect, bounds);
                            }
                        }
                        if step >= 3 {
                            assert_eq!(output.rect, original.unwrap());
                        }
                    },
                )
                .drop_without_applying_deltas();
            }
        }
    }

    #[test]
    fn palette_lists_commands_with_their_current_keys() {
        let (_, mut picker) = make();
        picker.set_bindings(vec![
            PickerBinding {
                trigger: PickerTrigger::Key(Key::F),
                modifiers: Modifiers::CTRL | Modifiers::SHIFT,
                action: PickerAction::Custom(5),
                description: Some("Custom command".into()),
            },
            PickerBinding {
                trigger: PickerTrigger::DoubleClick,
                modifiers: Modifiers::ALT,
                action: PickerAction::Custom(6),
                description: Some("Open clicked item".into()),
            },
            PickerBinding {
                trigger: PickerTrigger::Key(Key::G),
                modifiers: Modifiers::CTRL,
                action: PickerAction::ToggleFullPane,
                description: None,
            },
            // Undescribed custom commands stay out of the palette.
            PickerBinding {
                trigger: PickerTrigger::Key(Key::H),
                modifiers: Modifiers::CTRL,
                action: PickerAction::Custom(7),
                description: None,
            },
            PickerBinding {
                trigger: PickerTrigger::Key(Key::L),
                modifiers: Modifiers::CTRL | Modifiers::SHIFT,
                action: PickerAction::Unbind,
                description: None,
            },
        ]);
        // Commands need no binding; one that is bound too is listed once, with
        // the title it was declared with.
        picker.set_commands(vec![
            PickerCommand::custom(8, "Unbound command"),
            PickerCommand::custom(5, "Declared and bound"),
        ]);
        let rows = picker.palette_rows(None);
        let row = |title: &str| rows.iter().find(|row| row.title == title).unwrap();
        // Built-in commands come first, in order, with their current keys,
        // then declared commands, then those only a binding describes.
        let actions: Vec<_> = rows.iter().map(|row| row.action).collect();
        assert_eq!(
            actions[..PickerAction::BUILT_IN.len()],
            PickerAction::BUILT_IN
        );
        assert_eq!(
            actions[PickerAction::BUILT_IN.len()..],
            [
                PickerAction::Custom(8),
                PickerAction::Custom(5),
                PickerAction::Custom(6)
            ]
        );
        assert_eq!(row("Unbound command").keys, "");
        assert_eq!(row("Toggle full-pane picker").keys, "Ctrl+G");
        assert_eq!(row("Toggle preview").keys, "Ctrl+P, Ctrl+Space");
        assert_eq!(row("Command palette").keys, "Ctrl+Shift+/, Ctrl+Shift+?");
        assert_eq!(row("Scroll preview up a line").keys, "Ctrl+Up");
        // Unbound commands stay runnable from the palette.
        assert_eq!(row("Toggle line numbers").keys, "");
        assert_eq!(row("Toggle relative line numbers").keys, "");
        assert_eq!(row("Declared and bound").keys, "Ctrl+Shift+F");
        assert!(rows.iter().all(|row| row.title != "Custom command"));
        assert_eq!(row("Open clicked item").keys, "Alt+Double click");
    }

    #[test]
    fn built_in_and_host_commands_are_declared_alike() {
        let built_in: Vec<_> = default_commands().iter().map(|it| it.action).collect();
        assert_eq!(built_in, PickerAction::BUILT_IN);
        let commands = resolved_commands(vec![
            PickerCommand::custom(1, "Mine"),
            // A built-in action keeps its place and takes the new title.
            PickerCommand {
                action: PickerAction::TogglePreviewWrap,
                title: "Wrap".into(),
                scope: CommandScope::Preview,
            },
            PickerCommand {
                action: PickerAction::Unbind,
                title: "Not a command".into(),
                scope: CommandScope::Picker,
            },
        ]);
        assert_eq!(commands.len(), PickerAction::BUILT_IN.len() + 1);
        assert_eq!(commands.last(), Some(&PickerCommand::custom(1, "Mine")));
        let wrap = commands
            .iter()
            .position(|it| it.action == PickerAction::TogglePreviewWrap);
        assert_eq!(wrap, built_in.iter().position(|it| *it == PickerAction::TogglePreviewWrap));
        assert_eq!(commands[wrap.unwrap()].title, "Wrap");
    }

    #[test]
    fn the_actions_list_has_the_commands_for_the_selection() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_commands(vec![
            PickerCommand::custom(3, "Mine"),
            PickerCommand {
                scope: CommandScope::Picker,
                ..PickerCommand::custom(4, "About the picker")
            },
        ]);
        picker.set_bindings(vec![PickerBinding {
            trigger: PickerTrigger::Key(Key::L),
            modifiers: Modifiers::CTRL,
            action: PickerAction::Custom(5),
            description: Some("Described by its key".into()),
        }]);
        let titles = |picker: &Picker<StructuredStreamingSnapshot>, scope| {
            picker
                .palette_rows(scope)
                .into_iter()
                .map(|row| row.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(&picker, Some(CommandScope::Selection)),
            ["Copy selection", "Mine", "Described by its key"]
        );
        assert_eq!(
            titles(&picker, None).len(),
            PickerAction::BUILT_IN.len() + 3
        );
        let open = |picker: &Picker<StructuredStreamingSnapshot>| {
            picker.palette.as_ref().map(|palette| palette.scope)
        };
        // Ctrl+Enter opens it and closes it; the palette's key swaps the lists.
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        assert_eq!(open(&picker), Some(Some(CommandScope::Selection)));
        let palette = Modifiers::CTRL | Modifiers::SHIFT;
        tap(&ctx, &mut picker, Key::Slash, palette);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(open(&picker), Some(None));
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(open(&picker), Some(Some(CommandScope::Selection)));
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(open(&picker), None);
        // Choosing a row runs its command: the second is the host's.
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        // The list is searched on a thread of its own, and has no rows to
        // choose from until that has answered.
        assert_eq!(palette_matches(&mut picker)[1], PickerAction::Custom(3));
        draw(&ctx, &mut picker, vec![key(Key::ArrowDown), key(Key::Enter)]);
        let (_, event) = draw(&ctx, &mut picker, vec![]);
        assert!(matches!(
            event,
            Some(PickerEvent::CustomAction { action: 3, .. })
        ));
        assert_eq!(open(&picker), None);
    }

    #[test]
    fn command_names_round_trip() {
        for action in PickerAction::BUILT_IN
            .into_iter()
            .chain([PickerAction::Unbind])
        {
            assert_eq!(
                PickerAction::from_name(action.name().unwrap()),
                Some(action)
            );
        }
        assert_eq!(PickerAction::from_name("None"), Some(PickerAction::Unbind));
        assert_eq!(PickerAction::Custom(3).name(), None);
        assert_eq!(PickerAction::from_name("Missing"), None);
    }

    /// Press and release a chord, so egui does not report the next press of
    /// the same key as a repeat.
    fn tap(
        ctx: &Context,
        picker: &mut Picker<StructuredStreamingSnapshot>,
        key: Key,
        modifiers: Modifiers,
    ) -> Option<PickerEvent<nfm_picker_sources::structured::StructuredPickerItem>> {
        let (_, event) = draw(ctx, picker, vec![modified_key(key, modifiers)]);
        let mut release = modified_key(key, modifiers);
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        draw(ctx, picker, vec![release]);
        event
    }

    #[test]
    fn line_number_toggles_combine_like_vim_and_work_in_copy_mode() {
        use PickerAction::{
            TogglePreviewLineNumbers as Number, ToggleRelativePreviewLineNumbers as Relative,
        };
        use PreviewLineNumbers as Style;
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "one\ntwo");
        let wide = picker.preview_key.unwrap().2;

        tap(&ctx, &mut picker, Key::L, ctrl_shift);
        assert_eq!(picker.preview_line_numbers(), Style::Absolute);
        // The gutter takes columns, so the preview is requested narrower.
        assert!(picker.preview_key.unwrap().2 < wide);

        load_preview(&mut picker);
        tap(&ctx, &mut picker, Key::W, Modifiers::CTRL);
        assert!(picker.preview_focused());
        tap(&ctx, &mut picker, Key::L, ctrl_shift);
        assert_eq!(picker.preview_line_numbers(), Style::Off);
        assert!(picker.preview_focused());

        // Each command flips one switch: number, relativenumber.
        for (action, expected) in [
            (Relative, Style::Relative),
            (Number, Style::Hybrid),
            (Relative, Style::Absolute),
            (Relative, Style::Hybrid),
            (Number, Style::Relative),
            (Relative, Style::Off),
        ] {
            picker.execute(&ctx, action);
            draw(&ctx, &mut picker, vec![]);
            assert_eq!(picker.preview_line_numbers(), expected, "after {action:?}");
        }
    }

    #[test]
    fn unbound_default_chords_do_nothing() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_bindings(vec![PickerBinding {
            trigger: PickerTrigger::Key(Key::L),
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
            action: PickerAction::Unbind,
            description: None,
        }]);
        tap(
            &ctx,
            &mut picker,
            Key::L,
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        assert_eq!(picker.preview_line_numbers(), PreviewLineNumbers::Off);
        assert!(!picker.config.bindings.iter().any(|binding| {
            binding.action == PickerAction::TogglePreviewLineNumbers
                || binding.action == PickerAction::Unbind
        }));
    }

    /// The open palette's matching commands, once its search has caught up
    /// with its query.
    fn palette_matches(picker: &mut Picker<StructuredStreamingSnapshot>) -> Vec<PickerAction> {
        let palette = picker.palette.as_mut().expect("palette is open");
        let (list, actions) = palette.list();
        wait(list);
        list.displayed
            .as_ref()
            .unwrap()
            .output
            .results
            .iter()
            .map(|result| actions[result.node_index])
            .collect()
    }

    #[test]
    fn palette_searches_highlights_runs_built_in_and_custom_commands_and_closes() {
        let (ctx, mut picker) = make();
        picker.set_query("a");
        wait(&mut picker);
        picker.set_bindings(vec![PickerBinding {
            trigger: PickerTrigger::Key(Key::K),
            modifiers: Modifiers::CTRL,
            action: PickerAction::Custom(9),
            description: Some("Open in editor".into()),
        }]);
        draw(&ctx, &mut picker, vec![]);
        let open = |picker: &mut Picker<_>| {
            tap(&ctx, picker, Key::Slash, Modifiers::CTRL | Modifiers::SHIFT);
            assert!(picker.keybinding_help_visible());
            assert_eq!(picker.palette.as_mut().unwrap().list().0.query(), "");
        };

        // Fuzzy search ranks the closest command first.
        open(&mut picker);
        draw(&ctx, &mut picker, vec![egui::Event::Text("tgrel".into())]);
        assert_eq!(
            palette_matches(&mut picker)[0],
            PickerAction::ToggleRelativePreviewLineNumbers
        );
        // Matched characters are highlighted.
        let (output, _) = draw(&ctx, &mut picker, vec![]);
        let highlight = Appearance::default().palette.match_highlight;
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(text) if text.galley.job.text.contains("Toggle relative line numbers")
                && text.galley.job.sections.iter().any(|section| section.format.color == highlight)
        )));
        draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(!picker.keybinding_help_visible());
        // The chosen command runs on the next frame.
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(picker.preview_line_numbers(), PreviewLineNumbers::Relative);
        // Typing went to the palette, not the query.
        assert_eq!(picker.query(), "a");

        // Arrows choose among the matches.
        open(&mut picker);
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("line num".into())],
        );
        let matches = palette_matches(&mut picker);
        assert_eq!(matches.len(), 2, "{matches:?}");
        assert!(matches.contains(&PickerAction::TogglePreviewLineNumbers));
        let relative = matches
            .iter()
            .position(|action| *action == PickerAction::ToggleRelativePreviewLineNumbers)
            .unwrap();
        let mut keys = vec![key(Key::ArrowDown); relative];
        keys.push(key(Key::Enter));
        draw(&ctx, &mut picker, keys);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(picker.preview_line_numbers(), PreviewLineNumbers::Off);

        // Structured filters work on the Keys column.
        open(&mut picker);
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("/:Keys==Ctrl+K".into())],
        );
        assert_eq!(palette_matches(&mut picker), [PickerAction::Custom(9)]);
        // Close the completion popup so Enter runs the command.
        draw(&ctx, &mut picker, vec![]);
        if !picker
            .palette
            .as_mut()
            .unwrap()
            .list()
            .0
            .suggestions
            .is_empty()
        {
            draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        }
        assert!(picker.keybinding_help_visible());
        draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        let (_, event) = draw(&ctx, &mut picker, vec![]);
        assert!(matches!(
            event,
            Some(PickerEvent::CustomAction { action: 9, .. })
        ));

        // A query with no match runs nothing; the palette key still closes it.
        open(&mut picker);
        draw(&ctx, &mut picker, vec![egui::Event::Text("zzz".into())]);
        assert!(palette_matches(&mut picker).is_empty());
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(event.is_none());
        assert!(picker.keybinding_help_visible());
        tap(
            &ctx,
            &mut picker,
            Key::Slash,
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        assert!(!picker.keybinding_help_visible());

        // Escape closes the palette only.
        open(&mut picker);
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(event.is_none());
        assert!(!picker.keybinding_help_visible());
        assert!(!picker.is_closed());
        assert_eq!(picker.query(), "a");
    }

    /// A picker whose actions list has a command that opens a menu of two
    /// commands, and one that asks for a name.
    fn asking() -> (Context, Picker<StructuredStreamingSnapshot>) {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        let command = |action, title: &str| PickerCommand {
            action,
            title: title.into(),
            scope: CommandScope::Selection,
        };
        picker.set_commands(vec![
            command(PickerAction::Menu(0), "Send to"),
            command(PickerAction::Ask(0), "Rename"),
        ]);
        picker.set_menus(vec![PickerMenu {
            title: "Send to".into(),
            commands: vec![
                PickerCommand::custom(41, "First"),
                PickerCommand::custom(42, "Second"),
            ],
        }]);
        picker.set_questions(vec![PickerQuestion {
            prompt: "Name:".into(),
            placeholder: String::new(),
            initial: "old".into(),
        }]);
        draw(&ctx, &mut picker, vec![]);
        (ctx, picker)
    }
    /// How many pages the palette has; none while it is closed.
    fn palette_pages(picker: &Picker<StructuredStreamingSnapshot>) -> usize {
        picker.palette.as_ref().map_or(0, |palette| palette.pages.len())
    }
    /// Choose `action` among the commands the page on top lists.
    fn choose(
        ctx: &Context,
        picker: &mut Picker<StructuredStreamingSnapshot>,
        action: PickerAction,
    ) -> Option<PickerEvent<nfm_picker_sources::structured::StructuredPickerItem>> {
        draw(ctx, picker, vec![]);
        let at = palette_matches(picker)
            .iter()
            .position(|listed| *listed == action)
            .expect("the command is listed");
        let mut keys = vec![key(Key::ArrowDown); at];
        keys.push(key(Key::Enter));
        draw(ctx, picker, keys).1
    }

    #[test]
    fn a_menu_is_a_page_of_the_palette_and_its_command_is_for_the_result_it_opened_on() {
        let (ctx, mut picker) = asking();
        let selected = picker.selection().unwrap().text;
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        assert_eq!(palette_pages(&picker), 1);
        draw(&ctx, &mut picker, vec![egui::Event::Text("send".into())]);
        // The menu opens on top of the list, and nothing is reported.
        assert!(choose(&ctx, &mut picker, PickerAction::Menu(0)).is_none());
        assert_eq!(palette_pages(&picker), 2);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(
            palette_matches(&mut picker),
            [PickerAction::Custom(41), PickerAction::Custom(42)]
        );
        // Escape comes back to the list as it was left, and the picker
        // beneath them is not closed.
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(event.is_none());
        assert_eq!(palette_pages(&picker), 1);
        assert_eq!(picker.palette.as_mut().unwrap().list().0.query(), "send");
        assert!(!picker.is_closed());
        // The list opens it again. What is typed there finds its commands.
        choose(&ctx, &mut picker, PickerAction::Menu(0));
        assert_eq!(palette_pages(&picker), 2);
        draw(&ctx, &mut picker, vec![egui::Event::Text("sec".into())]);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(palette_matches(&mut picker), [PickerAction::Custom(42)]);
        // Another result is selected by the time one is chosen: the command
        // is still for the one the menu opened on.
        picker.set_query("beta");
        wait(&mut picker);
        assert_ne!(picker.selection().unwrap().text, selected);
        // It is reported as it is chosen, and once.
        match choose(&ctx, &mut picker, PickerAction::Custom(42)) {
            Some(PickerEvent::CustomAction { action, selection }) => {
                assert_eq!((action, selection.text), (42, selected));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(palette_pages(&picker), 0);
        assert!(draw(&ctx, &mut picker, vec![]).1.is_none());
        // A command of the list itself is for what is selected then.
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        choose(&ctx, &mut picker, PickerAction::Menu(0));
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(picker.palette.as_ref().unwrap().selection.is_none());
    }

    #[test]
    fn a_question_is_a_page_of_the_palette_and_what_is_typed_is_reported_with_its_result() {
        let (ctx, mut picker) = asking();
        let selected = picker.selection().unwrap().text;
        tap(&ctx, &mut picker, Key::Enter, Modifiers::CTRL);
        assert!(choose(&ctx, &mut picker, PickerAction::Ask(0)).is_none());
        assert_eq!(palette_pages(&picker), 2);
        // Escape comes back to the list, and again closes the palette.
        draw(&ctx, &mut picker, vec![]);
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert_eq!(palette_pages(&picker), 1);
        choose(&ctx, &mut picker, PickerAction::Ask(0));
        draw(&ctx, &mut picker, vec![]);
        // It starts with the text the question has, and what is typed is
        // added to it: none of it goes to the picker's query.
        draw(&ctx, &mut picker, vec![egui::Event::Text("er".into())]);
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        match event {
            Some(PickerEvent::Answered {
                ask,
                text,
                selection,
            }) => assert_eq!((ask, text.as_str(), selection.text), (0, "older", selected)),
            other => panic!("{other:?}"),
        }
        assert_eq!(palette_pages(&picker), 0);
        assert_eq!(picker.query(), "");
        assert!(!picker.is_closed());
    }

    #[test]
    fn a_key_opens_a_menu_alone_and_nothing_opens_with_no_result() {
        let (ctx, mut picker) = asking();
        picker.set_bindings(vec![PickerBinding {
            trigger: PickerTrigger::Key(Key::K),
            modifiers: Modifiers::CTRL,
            action: PickerAction::Menu(0),
            description: None,
        }]);
        tap(&ctx, &mut picker, Key::K, Modifiers::CTRL);
        assert_eq!(palette_pages(&picker), 1);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(
            palette_matches(&mut picker),
            [PickerAction::Custom(41), PickerAction::Custom(42)]
        );
        // There is no list beneath it: Escape goes back to the picker.
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert_eq!(palette_pages(&picker), 0);
        assert!(!picker.is_closed());
        // A menu the host has not set opens nothing, and nor does one
        // asked for with no result to be about.
        picker.execute(&ctx, PickerAction::Menu(7));
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(palette_pages(&picker), 0);
        picker.set_query("zzzz");
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        assert!(picker.selection().is_none());
        tap(&ctx, &mut picker, Key::K, Modifiers::CTRL);
        assert_eq!(palette_pages(&picker), 0);
    }

    #[test]
    fn executed_commands_run_on_the_next_frame() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        picker.execute(&ctx, PickerAction::TogglePreviewLineNumbers);
        assert_eq!(picker.preview_line_numbers(), PreviewLineNumbers::Off);
        let (_, event) = draw(&ctx, &mut picker, vec![]);
        assert!(event.is_none());
        assert_eq!(picker.preview_line_numbers(), PreviewLineNumbers::Absolute);
        picker.execute(&ctx, PickerAction::Custom(4));
        let (_, event) = draw(&ctx, &mut picker, vec![]);
        assert!(matches!(
            event,
            Some(PickerEvent::CustomAction { action: 4, .. })
        ));
    }

    #[test]
    fn alt_z_toggles_preview_wrap_and_requests_the_preview_again() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        assert!(picker.preview_wrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        picker.set_preview_provider(
            &ctx,
            Arc::new(
                move |request: PreviewRequest<nfm_picker_sources::structured::StructuredPickerItem>,
                      _: crate::Cancellation| {
                    record.lock().unwrap().push(request.wrap_text);
                    Ok(Preview::Text("one\ntwo".into()))
                },
            ),
        );
        draw(&ctx, &mut picker, vec![]);
        load_preview(&mut picker);
        assert_eq!(seen.lock().unwrap().last(), Some(&true));
        tap(&ctx, &mut picker, Key::Z, Modifiers::ALT);
        assert!(!picker.preview_wrap());
        // The toggle drops the old layout; the preview is asked for again unwrapped.
        draw(&ctx, &mut picker, vec![]);
        load_preview(&mut picker);
        assert_eq!(seen.lock().unwrap().last(), Some(&false));
        tap(&ctx, &mut picker, Key::Z, Modifiers::ALT);
        assert!(picker.preview_wrap());
    }

    #[test]
    fn ctrl_p_moves_between_matches_while_copy_search_is_open() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "foo\nbar\nfoo\nbar");
        tap(&ctx, &mut picker, Key::W, Modifiers::CTRL);
        assert!(picker.preview_focused());
        draw(
            &ctx,
            &mut picker,
            vec![key(Key::Slash), egui::Event::Text("/".into())],
        );
        draw(&ctx, &mut picker, vec![egui::Event::Text("foo".into())]);
        let viewport = picker.preview_viewport.as_ref().unwrap();
        assert!(viewport.search_input_active());
        let before = viewport.mode.cursor;
        tap(&ctx, &mut picker, Key::P, Modifiers::CTRL);
        assert!(picker.preview_visible());
        assert!(picker.preview_focused());
        assert_ne!(
            picker.preview_viewport.as_ref().unwrap().mode.cursor,
            before
        );
    }

    #[test]
    fn binding_updates_merge_defaults_replace_chords_and_allow_builtin_remapping() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_external_preview(true);
        for _ in 0..3 {
            picker.set_bindings(Vec::new());
        }
        let defaults = default_bindings().len();
        assert_eq!(picker.config.bindings.len(), defaults);
        let chord = |picker: &Picker<_>, key| {
            picker
                .config
                .bindings
                .iter()
                .find(|binding| binding.trigger == PickerTrigger::Key(key))
                .map(|binding| binding.action)
        };
        assert_eq!(chord(&picker, Key::F), Some(PickerAction::ToggleFullPane));
        let mut modifiers = Modifiers::CTRL | Modifiers::SHIFT;
        modifiers.command = true;
        picker.set_bindings(vec![
            PickerBinding {
                trigger: PickerTrigger::Key(Key::F),
                modifiers,
                action: PickerAction::Custom(1),
                description: None,
            },
            PickerBinding {
                trigger: PickerTrigger::Key(Key::F),
                modifiers,
                action: PickerAction::Custom(2),
                description: None,
            },
            PickerBinding {
                trigger: PickerTrigger::Key(Key::G),
                modifiers: Modifiers::CTRL,
                action: PickerAction::ToggleFullPane,
                description: None,
            },
        ]);
        assert_eq!(picker.config.bindings.len(), defaults + 1);
        assert_eq!(chord(&picker, Key::F), Some(PickerAction::Custom(2)));
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::G, Modifiers::CTRL)],
        );
        assert_eq!(picker.placement_override, Some(crate::Position::FullPane));
    }

    #[test]
    fn full_pane_shortcut_works_without_preview_and_respects_custom_binding() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        let shortcut = || modified_key(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
        let selected = picker.selection().unwrap().index;
        assert!(picker.preview.is_none() && !picker.external_preview);
        draw(&ctx, &mut picker, vec![shortcut()]);
        assert_eq!(picker.placement_override, Some(crate::Position::FullPane));
        assert_eq!(picker.selection().unwrap().index, selected);
        assert!(picker.visible_result_rows > picker.config.result_rows);
        let mut release = shortcut();
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        draw(&ctx, &mut picker, vec![release]);
        picker.set_bindings(vec![PickerBinding {
            trigger: PickerTrigger::Key(Key::F),
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
            action: PickerAction::Custom(42),
            description: None,
        }]);
        let (_, event) = draw(&ctx, &mut picker, vec![shortcut()]);
        assert!(matches!(
            event,
            Some(PickerEvent::CustomAction { action: 42, .. })
        ));
        assert_eq!(picker.placement_override, Some(crate::Position::FullPane));
    }

    /// Press and release the default full-pane chord.
    fn toggle_full_pane(ctx: &Context, picker: &mut Picker<StructuredStreamingSnapshot>) {
        let shortcut = modified_key(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
        let mut release = shortcut.clone();
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        draw(ctx, picker, vec![shortcut]);
        draw(ctx, picker, vec![release]);
    }

    #[test]
    fn full_pane_shows_a_hidden_preview_and_hides_it_again_on_exit() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_external_preview(true);
        picker.config.preview_visible = false;
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(picker.visible_preview_rows, 0);

        toggle_full_pane(&ctx, &mut picker);
        assert_eq!(picker.placement_override, Some(crate::Position::FullPane));
        assert!(picker.preview_visible());
        assert!(picker.visible_preview_rows > 0);

        toggle_full_pane(&ctx, &mut picker);
        assert_eq!(picker.placement_override, None);
        assert!(!picker.preview_visible());
        assert_eq!(picker.visible_preview_rows, 0);
    }

    #[test]
    fn full_pane_keeps_preview_visibility_chosen_outside_the_toggle() {
        // Ctrl+P inside full pane is the user's choice; leaving keeps it.
        for presses in [1, 2] {
            let (ctx, mut picker) = make();
            wait(&mut picker);
            picker.set_external_preview(true);
            picker.config.preview_visible = false;
            toggle_full_pane(&ctx, &mut picker);
            for _ in 0..presses {
                draw(
                    &ctx,
                    &mut picker,
                    vec![modified_key(Key::P, Modifiers::CTRL)],
                );
            }
            let chosen = presses == 2;
            assert_eq!(picker.preview_visible(), chosen);
            toggle_full_pane(&ctx, &mut picker);
            assert_eq!(picker.placement_override, None);
            assert_eq!(picker.preview_visible(), chosen, "after {presses} Ctrl+P");
        }

        // A preview that was already visible stays visible after full pane.
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_external_preview(true);
        picker.config.preview_visible = true;
        toggle_full_pane(&ctx, &mut picker);
        toggle_full_pane(&ctx, &mut picker);
        assert!(picker.preview_visible());

        // Without a preview there is nothing to show.
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = false;
        toggle_full_pane(&ctx, &mut picker);
        assert!(!picker.preview_visible());
    }

    #[test]
    fn preview_layout_reset_retains_results_and_exits_copy_focus() {
        let (ctx, mut picker) = make();
        picker.set_query("a");
        wait(&mut picker);
        picker.selected = 1;
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "one\ntwo\nthree");
        picker.toggle_preview_focus(&ctx);
        assert!(picker.preview_focused());
        let selected = picker.selection().unwrap().index;

        picker.reset_preview_layout(&ctx);
        assert_eq!(picker.query(), "a");
        assert_eq!(picker.selection().unwrap().index, selected);
        assert!(!picker.preview_focused());
        assert!(picker.preview_viewport.is_none());
        assert!(picker.preview.as_ref().unwrap().document.is_none());
        assert!(picker.preview_key.is_none());
        assert!(picker.result_actions_enabled);
    }

    #[test]
    fn source_reload_discards_selection_and_focused_preview_but_keeps_query() {
        let (ctx, mut picker) = make();
        picker.set_query("a");
        wait(&mut picker);
        picker.selected = 1;
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "one\ntwo\nthree");
        picker.toggle_preview_focus(&ctx);
        assert!(picker.preview_focused());
        assert!(picker.selection().is_some());

        picker.clear_for_source_reload(&ctx);
        assert_eq!(picker.query(), "a");
        assert!(picker.selection().is_none());
        assert!(!picker.preview_focused());
        assert!(picker.preview_viewport.is_none());
        assert!(picker.preview.is_none());
        assert!(!picker.result_actions_enabled);
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.scroll_offset, 0);
        picker.poll();
        assert!(picker.selection().is_none());

        let mut rows = StructuredStreamingStore::new(
            StructuredSchema::new(vec!["Name".into(), "Status".into(), "CPU".into()]).unwrap(),
        );
        rows.add_record(&csv::StringRecord::from(vec![
            "alpha reset",
            "Running",
            "1",
        ]))
        .unwrap();
        let store = Arc::new(SnapshotStore::new());
        store.publish(rows.snapshot());
        store.complete();
        picker.replace_source(&ctx, store, picker.query().to_owned());
        picker.set_result_actions_enabled(true);
        wait(&mut picker);
        assert_eq!(picker.query(), "a");
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.selection().unwrap().index, 0);
    }
    fn draw(
        ctx: &Context,
        picker: &mut Picker<StructuredStreamingSnapshot>,
        events: Vec<egui::Event>,
    ) -> (
        egui::FullOutput,
        Option<PickerEvent<nfm_picker_sources::structured::StructuredPickerItem>>,
    ) {
        let mut event = None;
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let output = picker.show(
                    ui.ctx(),
                    Placement::new(ui.ctx().content_rect()),
                    &Appearance::default(),
                    false,
                );
                if output.event.is_some() {
                    event = output.event;
                }
            },
        );
        frame.textures_delta.clear();
        (frame, event)
    }
    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }
    fn modified_key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }
    fn shows_text(frame: &egui::FullOutput, needle: &str) -> bool {
        frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains(needle))
        })
    }
    #[test]
    fn a_page_shown_again_types_at_its_own_cursor() {
        let (ctx, mut under) = make();
        wait(&mut under);
        draw(&ctx, &mut under, vec![]);
        draw(&ctx, &mut under, vec![egui::Event::Text("abc".into())]);
        // A page on top, made with the same name, keeps its own cursor.
        let store = Arc::new(SnapshotStore::new());
        store.publish(StructuredStreamingSnapshot::from_rows(vec!["Name".into()], vec![]).unwrap());
        store.complete();
        let mut top = Picker::new("query-parity", &ctx, store, PickerConfig::default());
        draw(&ctx, &mut top, vec![]);
        draw(&ctx, &mut top, vec![egui::Event::Text("x".into())]);
        draw(&ctx, &mut top, vec![]);
        assert_eq!(top.query(), "x");
        assert_ne!(top.id, under.id);
        drop(top);
        // Typed as the page comes back, and once it has the focus again.
        draw(&ctx, &mut under, vec![egui::Event::Text("d".into())]);
        assert_eq!(under.query(), "abcd");
        draw(&ctx, &mut under, vec![]);
        draw(&ctx, &mut under, vec![egui::Event::Text("e".into())]);
        assert_eq!(under.query(), "abcde");
    }
    #[test]
    fn live_pickers_of_one_name_have_their_own_ids_and_a_dropped_one_gives_its_back() {
        let ctx = egui::Context::default();
        let new = || {
            let store = Arc::new(SnapshotStore::new());
            store.publish(StructuredStreamingSnapshot::from_rows(vec!["Name".into()], vec![]).unwrap());
            store.complete();
            Picker::new("id-slots", &ctx, store, PickerConfig::default())
        };
        let first = new();
        assert_eq!(first.id, Id::new("id-slots"), "one picker has the name as its id");
        let second = new();
        let third = new();
        let ids = [first.id, second.id, third.id];
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]);
        // The ids in use are as many as the pickers alive at once.
        drop(second);
        assert_eq!(new().id, ids[1]);
        drop(first);
        assert_eq!(new().id, ids[0]);
        drop(third);
        assert_eq!(new().id, ids[0], "the lowest free one");
    }
    #[test]
    fn a_picker_reports_what_the_user_did_and_leaves_closing_to_its_host() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        // Accepted, with a page shown on top and then left: the picker is as
        // it was, and accepts again.
        for _ in 0..2 {
            let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
            assert!(matches!(event, Some(PickerEvent::Accepted(_))));
            assert!(!picker.is_closed());
        }
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(matches!(event, Some(PickerEvent::Cancelled)));
        assert!(!picker.is_closed());
        // Its host closes it, and it takes no more input.
        picker.close();
        assert!(picker.is_closed());
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(event.is_none());
    }
    #[test]
    fn a_chord_with_alt_that_nothing_takes_types_nothing() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        // The frame that gives the query the keys.
        draw(&ctx, &mut picker, Vec::new());
        let text = |text: &str| egui::Event::Text(text.into());
        draw(&ctx, &mut picker, vec![modified_key(Key::R, Modifiers::ALT), text("r")]);
        assert_eq!(picker.query(), "");
        // The next key's text is typed, and so is what is typed alone.
        draw(
            &ctx,
            &mut picker,
            vec![
                modified_key(Key::R, Modifiers::ALT | Modifiers::SHIFT),
                text("R"),
                key(Key::S),
                text("s"),
            ],
        );
        assert_eq!(picker.query(), "s");
        // AltGr, as winit gives it on Windows: with neither Alt nor Ctrl.
        draw(&ctx, &mut picker, vec![key(Key::Q), text("@")]);
        assert_eq!(picker.query(), "s@");
        // With Ctrl too the text is egui's not to give: none is taken here.
        let both = Modifiers::ALT | Modifiers::CTRL;
        draw(&ctx, &mut picker, vec![modified_key(Key::Q, both), text("q")]);
        assert_eq!(picker.query(), "s@q");
    }
    #[test]
    fn alt_space_quick_select_restores_focus_and_selects_without_accepting() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        let text: String = (0..60)
            .map(|row| format!("first{row} second{row}\n"))
            .collect();
        show_text(&ctx, &mut picker, text);
        let selected = picker.selected;
        let (_, event) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Space, Modifiers::ALT)],
        );
        assert!(event.is_none());
        assert!(picker.preview_focused());
        assert!(
            picker
                .preview_viewport
                .as_ref()
                .unwrap()
                .quick_select_active()
        );
        draw(&ctx, &mut picker, vec![key(Key::PageDown)]);
        assert!(picker.preview_viewport.as_ref().unwrap().top > 0);
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(!picker.preview_focused());
        assert_eq!(picker.preview_viewport.as_ref().unwrap().top, 0);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Space, Modifiers::ALT)],
        );
        let (label, target) = picker
            .preview_viewport
            .as_ref()
            .unwrap()
            .first_quick_hint()
            .unwrap();
        let (_, event) = draw(&ctx, &mut picker, vec![egui::Event::Text(label)]);
        assert!(event.is_none());
        assert!(picker.preview_focused());
        assert!(
            !picker
                .preview_viewport
                .as_ref()
                .unwrap()
                .quick_select_active()
        );
        assert_eq!(
            picker.preview_viewport.as_ref().unwrap().mode.cursor,
            target
        );
        assert_eq!(picker.query(), "");
        assert_eq!(picker.selected, selected);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Space, Modifiers::ALT)],
        );
        assert!(
            picker
                .preview_viewport
                .as_ref()
                .unwrap()
                .quick_select_active()
        );
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(picker.preview_focused());
        assert_eq!(
            picker.preview_viewport.as_ref().unwrap().mode.cursor,
            target
        );
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(!picker.preview_focused());
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Space, Modifiers::ALT)],
        );
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Space, Modifiers::ALT)],
        );
        assert!(!picker.preview_focused());
    }

    #[test]
    fn host_can_suspend_result_acceptance_without_closing_the_picker() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_result_actions_enabled(false);
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(event.is_none());
        assert!(!picker.is_closed());
        picker.set_result_actions_enabled(true);
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(matches!(event, Some(PickerEvent::Accepted(_))));
    }

    #[test]
    fn leaving_preview_focus_keeps_viewport_and_results_paging_uses_it() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        let text: String = (0..100).map(|row| format!("row{row:03}\n")).collect();
        show_text(&ctx, &mut picker, text);
        draw(&ctx, &mut picker, vec![]);
        assert!(!picker.preview_focused());
        assert!(picker.preview_viewport.is_some());
        picker.toggle_preview_focus(&ctx);
        picker.preview_viewport.as_mut().unwrap().top = 40;
        picker.preview_viewport.as_mut().unwrap().mode.cursor.y = 40;
        let document = picker.preview_viewport.as_ref().unwrap() as *const _;
        picker.toggle_preview_focus(&ctx);
        assert!(!picker.preview_focused());
        assert_eq!(picker.scroll_offset, 40);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(picker.preview_viewport.as_ref().unwrap().top, 40);
        assert_eq!(
            picker.preview_viewport.as_ref().unwrap() as *const _,
            document
        );
        picker.scroll_preview(1);
        let top = picker.preview_viewport.as_ref().unwrap().top;
        assert!(top > 40);
        picker.toggle_preview_focus(&ctx);
        draw(&ctx, &mut picker, vec![]);
        assert!(picker.preview_focused());
        assert_eq!(picker.preview_viewport.as_ref().unwrap().top, top);
    }

    #[test]
    fn ctrl_w_toggles_only_once_when_egui_repeats_a_layout_pass() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "preview text");
        for focused in [true, false] {
            let mut passes = 0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1600.0, 900.0),
                    )),
                    events: vec![modified_key(Key::W, Modifiers::CTRL)],
                    ..Default::default()
                },
                |ui| {
                    picker.show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &Appearance::default(),
                        false,
                    );
                    passes += 1;
                    if passes == 1 {
                        ui.ctx().request_discard("focus regression test");
                    }
                },
            );
            output.textures_delta.clear();
            assert!(passes >= 2);
            assert_eq!(picker.preview_focused(), focused);
        }
    }

    #[test]
    fn ctrl_w_focuses_preview_yanks_and_returns_to_query_without_accepting() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "alpha beta\nsecond line\nlast");
        let selected = picker.selected;
        let (_, event) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(picker.preview_focused());
        assert!(event.is_none());
        draw(
            &ctx,
            &mut picker,
            vec![key(Key::W), egui::Event::Text("w".into())],
        );
        assert_eq!(picker.preview_viewport.as_ref().unwrap().mode.cursor.x, 6);
        assert_eq!(picker.query(), "");
        assert_eq!(picker.selected, selected);
        let (frame, event) = draw(
            &ctx,
            &mut picker,
            vec![key(Key::Y), key(Key::I), key(Key::W)],
        );
        assert!(event.is_none());
        assert!(
            frame
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText("beta".into()))
        );
        draw(&ctx, &mut picker, vec![key(Key::V), key(Key::ArrowRight)]);
        let (frame, _) = draw(&ctx, &mut picker, vec![key(Key::Y)]);
        assert!(
            frame
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText("be".into()))
        );
        // Enter while preview-focused never accepts the picker item.
        assert!(draw(&ctx, &mut picker, vec![key(Key::Enter)]).1.is_none());
        assert!(!picker.is_closed());
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(!picker.preview_focused());
        draw(&ctx, &mut picker, vec![egui::Event::Text("typed".into())]);
        assert_eq!(picker.query(), "typed");
        assert!(!picker.is_closed());
    }

    /// A preview is laid out for the cells it is drawn in, and again when
    /// they change; the host is given its page, focused or not.
    #[test]
    fn a_preview_is_laid_out_for_its_cells_and_painted_by_the_host() {
        #[derive(Default)]
        struct Host(std::cell::RefCell<Vec<Arc<crate::GridPage>>>);
        impl PagePainter for Host {
            fn paint(&self, _: &Context, _: egui::Rect, page: Arc<crate::GridPage>) -> Option<crate::PaintedPage> {
                self.0.borrow_mut().push(page.clone());
                Some(crate::PaintedPage { shape: egui::Shape::Noop, page })
            }
        }
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        let cells = Arc::new(std::sync::Mutex::new(Vec::new()));
        let asked = cells.clone();
        let provider = move |request: PreviewRequest<nfm_picker_sources::structured::StructuredPickerItem>,
                             _: crate::Cancellation| {
            asked.lock().unwrap().push(request.cell);
            Ok(Preview::Text("one §".into()))
        };
        picker.set_preview_provider(&ctx, Arc::new(provider));
        let host = Rc::new(Host::default());
        picker.set_page_painter(Some(host.clone()));
        let mut appearance = Appearance::default();
        let show = |picker: &mut Picker<StructuredStreamingSnapshot>, appearance: &Appearance| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))),
                ..Default::default()
            };
            let frame = ctx.run_ui(input, |ui| {
                picker.show(ui.ctx(), Placement::new(ui.ctx().content_rect()), appearance, false);
            });
            let text = shows_text(&frame, "§");
            frame.drop_without_applying_deltas();
            text
        };
        for height in [20.0, 17.0, 17.0] {
            appearance.typography.page_row_height = Some(height);
            show(&mut picker, &appearance);
            load_preview(&mut picker);
            assert!(!show(&mut picker, &appearance));
            assert_eq!(host.0.borrow().last().unwrap().cell, egui::vec2(8.5, height));
        }
        assert_eq!(*cells.lock().unwrap(), [egui::vec2(8.5, 20.0), egui::vec2(8.5, 17.0)]);
        assert!(picker.focus_preview(&ctx));
        let asked = host.0.borrow().len();
        assert!(!show(&mut picker, &appearance));
        assert!(host.0.borrow().len() > asked);
        picker.set_page_painter(None);
        assert!(show(&mut picker, &appearance));
    }

    #[test]
    fn results_query_and_preview_share_padded_font_height() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "one\ntwo");
        let mut appearance = Appearance::default();
        appearance.typography.normal = egui::FontId::monospace(15.0);
        appearance.typography.bold = egui::FontId::monospace(15.0);
        appearance.typography.row_height = 30.0;
        let mut bounds = None;
        let mut line_height = 0.0;
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                line_height = ui.fonts_mut(|fonts| fonts.row_height(&appearance.typography.normal));
                bounds = picker
                    .show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &appearance,
                        false,
                    )
                    .preview_rect;
            },
        );
        frame.textures_delta.clear();
        let height = bounds.unwrap().height();
        assert!(
            (height / picker.visible_preview_rows as f32 - (line_height + 6.0)).abs()
                <= 0.51 / ctx.pixels_per_point(),
            "preview height={height}, rows={}, font height={line_height}",
            picker.visible_preview_rows
        );
        assert!(height < picker.visible_preview_rows as f32 * 30.0);
        assert!(
            (picker.query_rect.height() - height / picker.visible_preview_rows as f32).abs() < 1.0
        );
    }

    #[test]
    fn preview_search_escape_hide_and_missing_preview_preserve_picker_focus() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(!picker.preview_focused());
        picker.config.preview_visible = true;
        show_text(&ctx, &mut picker, "one two\nthree two");
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        draw(
            &ctx,
            &mut picker,
            vec![key(Key::Slash), egui::Event::Text("/".into())],
        );
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("two".into()), key(Key::Enter)],
        );
        assert_eq!(
            picker.preview_viewport.as_ref().unwrap().mode.cursor,
            crate::copy_mode::CellPosition { x: 4, y: 0 }
        );
        draw(&ctx, &mut picker, vec![key(Key::N)]);
        assert_eq!(
            picker.preview_viewport.as_ref().unwrap().mode.cursor,
            crate::copy_mode::CellPosition { x: 6, y: 1 }
        );
        assert_eq!(picker.query(), "");
        draw(&ctx, &mut picker, vec![key(Key::Escape)]); // Clear search.
        assert!(picker.preview_focused());
        draw(&ctx, &mut picker, vec![key(Key::Escape)]); // Return to query.
        assert!(!picker.preview_focused());
        assert!(!picker.is_closed());
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::P, Modifiers::CTRL)],
        );
        assert!(!picker.preview_focused());
        assert!(!picker.preview_visible());
        assert!(!picker.is_closed());
    }
    #[test]
    fn query_edit_keeps_preview_shortcuts_working_when_selected_item_is_unchanged() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        let resolutions = Arc::new(AtomicUsize::new(0));
        let calls = resolutions.clone();
        picker.set_preview_provider(
            &ctx,
            Arc::new(crate::byte_preview::BytePreviewProvider::new(
                move |_: &Selection<nfm_picker_sources::structured::StructuredPickerItem>, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(crate::byte_preview::ByteDocument::complete(
                        b"preview words\nsecond line".to_vec(),
                    ))
                },
            )),
        );
        let settle = |picker: &mut Picker<StructuredStreamingSnapshot>| {
            wait(picker);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                draw(&ctx, picker, vec![]);
                if !picker.preview.as_ref().unwrap().loading {
                    break;
                }
                assert!(Instant::now() < deadline, "preview did not finish");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        draw(&ctx, &mut picker, vec![egui::Event::Text("a".into())]);
        settle(&mut picker);
        let selected = picker.selection().unwrap().index;
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(picker.preview_focused());
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(!picker.preview_focused());

        draw(&ctx, &mut picker, vec![egui::Event::Text("l".into())]);
        assert_eq!(picker.query(), "al");
        settle(&mut picker);
        assert_eq!(picker.selection().unwrap().index, selected);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(
            picker.preview_focused(),
            "Ctrl+W stopped reopening the unchanged preview"
        );
        draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(!picker.preview_focused());
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Space, Modifiers::ALT)],
        );
        assert!(
            picker.preview_focused(),
            "Alt+Space stopped opening quick select"
        );
        assert!(
            picker
                .preview_viewport
                .as_ref()
                .unwrap()
                .quick_select_active()
        );
        assert_eq!(picker.selection().unwrap().index, selected);
        assert_eq!(
            resolutions.load(Ordering::SeqCst),
            1,
            "query edits reran the selected item's preview source"
        );
    }
    #[test]
    fn passive_copy_viewport_does_not_block_resize_for_current_selection() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        picker.visible_preview_rows = 4;
        let provider = Arc::new(crate::byte_preview::BytePreviewProvider::new(
            |_: &Selection<nfm_picker_sources::structured::StructuredPickerItem>, _| {
                Ok(crate::byte_preview::ByteDocument::complete(
                    "a".repeat(200).into_bytes(),
                ))
            },
        ));
        picker.set_preview_provider(&ctx, provider.clone());
        let appearance = Appearance::default();
        picker.refresh_preview(400.0, &appearance);
        let deadline = Instant::now() + Duration::from_secs(5);
        while picker.preview.as_ref().unwrap().loading {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        picker.ensure_preview_viewport();
        assert!(picker.preview_viewport.is_some());
        assert!(!picker.preview_focused());
        let selection = picker.preview.as_ref().unwrap().document_selection.unwrap();
        let old_columns = picker.preview_key.unwrap().2;
        picker.toggle_preview_focus(&ctx);
        assert!(picker.preview_focused());
        picker.scroll_offset = 40;
        picker.reset_preview_layout(&ctx);
        assert!(!picker.preview_focused());
        assert_eq!(picker.scroll_offset, 0);
        assert!(
            picker
                .preview
                .as_ref()
                .unwrap()
                .document_selection
                .is_none()
        );
        assert!(picker.preview.as_ref().unwrap().document.is_none());
        picker.refresh_preview(800.0, &appearance);
        assert!(picker.preview_viewport.is_none());
        assert!(picker.preview.as_ref().unwrap().loading);
        let new_columns = picker.preview_key.unwrap().2;
        assert!(new_columns > old_columns);
        while picker.preview.as_ref().unwrap().loading {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            picker.preview.as_ref().unwrap().document_selection,
            Some(selection)
        );
        assert_eq!(
            provider
                .document_layout(selection.0, selection.1)
                .map(|layout| layout.map(|layout| layout.columns() as u16))
                .unwrap(),
            Some(new_columns)
        );
        picker.ensure_preview_viewport();
        assert!(picker.preview_viewport.is_some());
        picker.toggle_preview_focus(&ctx);
        picker.refresh_preview(400.0, &appearance);
        assert!(picker.preview_viewport.is_some());
        assert!(!picker.preview.as_ref().unwrap().loading);
    }

    fn load_preview(picker: &mut Picker<StructuredStreamingSnapshot>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while picker.preview.as_ref().unwrap().loading {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Preview every item as `text`, drawn once the selected item's page loads.
    fn show_text(
        ctx: &Context,
        picker: &mut Picker<StructuredStreamingSnapshot>,
        text: impl Into<String>,
    ) {
        let text = text.into();
        picker.set_preview_provider(
            ctx,
            Arc::new(
                move |_: PreviewRequest<nfm_picker_sources::structured::StructuredPickerItem>,
                      _: crate::Cancellation| Ok(Preview::Text(text.clone())),
            ),
        );
        draw(ctx, picker, vec![]);
        load_preview(picker);
        draw(ctx, picker, vec![]);
    }

    /// Paint the preview; return muted gutter numbers as (top, right, text)
    /// sorted by row, and the leftmost content glyph origin.
    fn paint_preview_gutter(
        ctx: &Context,
        picker: &mut Picker<StructuredStreamingSnapshot>,
        appearance: &Appearance,
    ) -> (Vec<(f32, f32, String)>, f32) {
        let frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            picker.preview_ui(ui, appearance)
        });
        let muted = |text: &egui::epaint::TextShape| {
            text.galley.job.sections[0].format.color == appearance.palette.muted
        };
        let mut numbers: Vec<(f32, f32, String)> = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if muted(text) => {
                    let rect = text.visual_bounding_rect();
                    Some((rect.top(), rect.right(), text.galley.text().to_owned()))
                }
                _ => None,
            })
            .collect();
        numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
        let content_left = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if !muted(text) => Some(text.pos.x),
                _ => None,
            })
            .fold(f32::INFINITY, f32::min);
        frame.drop_without_applying_deltas();
        (numbers, content_left)
    }

    #[test]
    fn changing_selection_keeps_the_gutter_while_the_next_preview_loads() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        picker.visible_preview_rows = 6;
        picker.set_preview_line_numbers(PreviewLineNumbers::Absolute);
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate = released.clone();
        let provider = Arc::new(crate::byte_preview::BytePreviewProvider::new(
            move |selection: &Selection<nfm_picker_sources::structured::StructuredPickerItem>,
                  _| {
                while selection.index == 1 && !gate.load(std::sync::atomic::Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let text: String = (0..40)
                    .map(|row| format!("{} {row}\n", selection.text))
                    .collect();
                Ok(crate::byte_preview::ByteDocument::complete(
                    text.into_bytes(),
                ))
            },
        ));
        picker.set_preview_provider(&ctx, provider);
        let appearance = Appearance::default();
        picker.refresh_preview(400.0, &appearance);
        load_preview(&mut picker);
        let (shown, content_left) = paint_preview_gutter(&ctx, &mut picker, &appearance);
        assert_eq!(shown.len(), 6);

        picker.move_selection(1);
        picker.refresh_preview(400.0, &appearance);
        assert!(picker.preview.as_ref().unwrap().loading);
        // The previous page stays put with its numbers until the next arrives.
        for _ in 0..3 {
            let (numbers, left) = paint_preview_gutter(&ctx, &mut picker, &appearance);
            assert_eq!(numbers, shown);
            assert_eq!(left, content_left);
        }
        released.store(true, std::sync::atomic::Ordering::Release);
        load_preview(&mut picker);
        let (numbers, left) = paint_preview_gutter(&ctx, &mut picker, &appearance);
        assert_eq!(numbers, shown);
        assert_eq!(left, content_left);
    }

    #[test]
    fn line_number_gutter_narrows_preview_requests_and_numbers_logical_lines() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        picker.visible_preview_rows = 6;
        let mut text = format!("first\n{}\n", "a".repeat(100));
        for line in 3..=1200 {
            text.push_str(&format!("line {line}\n"));
        }
        let provider = Arc::new(crate::byte_preview::BytePreviewProvider::new(
            move |_: &Selection<nfm_picker_sources::structured::StructuredPickerItem>, _| {
                Ok(crate::byte_preview::ByteDocument::complete(
                    text.clone().into_bytes(),
                ))
            },
        ));
        picker.set_preview_provider(&ctx, provider);
        let appearance = Appearance::default();
        let cell = appearance.typography.cell_width;
        let width = 400.0;
        let columns = |gutter: usize| ((width - gutter as f32 * cell) / cell).floor() as u16;
        let paint = |picker: &mut Picker<StructuredStreamingSnapshot>| {
            paint_preview_gutter(&ctx, picker, &appearance)
        };

        picker.refresh_preview(width, &appearance);
        assert_eq!(picker.preview_key.unwrap().2, columns(0));
        picker.set_preview_line_numbers(PreviewLineNumbers::Absolute);
        picker.refresh_preview(width, &appearance);
        // Three digits and a separator before the line count is known.
        assert_eq!(picker.preview_key.unwrap().2, columns(4));
        load_preview(&mut picker);
        let (numbers, _) = paint(&mut picker);
        let texts: Vec<&str> = numbers.iter().map(|(_, _, text)| text.as_str()).collect();
        // Line 2 wraps over three rows; its continuations are unnumbered.
        assert_eq!(texts, ["1", "2", "3", "4"]);

        // 1200 lines need four digits; the next request uses the wider gutter.
        assert_eq!(picker.preview_gutter_columns(), 5);
        picker.refresh_preview(width, &appearance);
        assert_eq!(picker.preview_key.unwrap().2, columns(5));
        assert!(picker.preview_viewport.is_none());
        // While reloading, the same page keeps its numbers.
        let (numbers, _) = paint(&mut picker);
        assert_eq!(numbers.len(), 4);
        load_preview(&mut picker);
        let (numbers, content_left) = paint(&mut picker);
        for (_, right, _) in &numbers {
            assert!(*right <= 4.0 * cell + 0.5, "number overlaps separator");
        }
        assert!(content_left >= 5.0 * cell - 0.5, "content overlaps gutter");

        picker.set_preview_line_numbers(PreviewLineNumbers::Off);
        picker.refresh_preview(width, &appearance);
        assert_eq!(picker.preview_key.unwrap().2, columns(0));
        load_preview(&mut picker);
        let (numbers, content_left) = paint(&mut picker);
        assert!(numbers.is_empty());
        assert!(content_left < cell);
    }

    #[test]
    fn ansi_preview_copy_focus_pins_document_yanks_soft_wraps_and_survives_resize() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        let provider = Arc::new(crate::byte_preview::BytePreviewProvider::new(
            |_: &Selection<nfm_picker_sources::structured::StructuredPickerItem>, _| {
                Ok(crate::byte_preview::ByteDocument::complete(
                    format!("{}猫e\u{301}tail\nlast", "a".repeat(130)).into_bytes(),
                ))
            },
        ));
        picker.set_preview_provider(&ctx, provider.clone());
        let deadline = Instant::now() + Duration::from_secs(5);
        while picker.preview.as_ref().unwrap().document.is_none() {
            draw(&ctx, &mut picker, vec![]);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let (version, index) = picker.preview.as_ref().unwrap().document_selection.unwrap();
        let revision = provider
            .document_layout(version, index)
            .map(|layout| {
                layout.map(|layout| {
                    crate::copy_document::CopyDocument::metadata(&*layout)
                        .unwrap()
                        .revision
                })
            })
            .unwrap()
            .unwrap();
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        assert!(picker.preview_focused());
        let (frame, _) = draw(&ctx, &mut picker, vec![key(Key::Y), key(Key::Y)]);
        assert!(
            frame
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(format!(
                    "{}猫e\u{301}tail\n",
                    "a".repeat(130)
                )))
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(650.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                picker.show(
                    ui.ctx(),
                    Placement::new(ui.ctx().content_rect()),
                    &Appearance::default(),
                    false,
                );
            },
        );
        assert!(picker.preview_focused());
        assert_eq!(
            provider
                .document_layout(version, index)
                .map(
                    |layout| layout.map(|layout| crate::copy_document::CopyDocument::metadata(
                        &*layout
                    )
                    .unwrap()
                    .revision)
                )
                .unwrap(),
            Some(revision)
        );
        let (frame, _) = draw(&ctx, &mut picker, vec![key(Key::Y), key(Key::Y)]);
        assert!(
            frame
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(format!(
                    "{}猫e\u{301}tail\n",
                    "a".repeat(130)
                )))
        );
        picker.set_query("changed");
        assert!(!picker.preview_focused());
    }

    #[test]
    fn source_transition_retains_rows_and_preview_but_blocks_stale_acceptance() {
        let (ctx, mut picker) = make();
        picker.config.preview_visible = true;
        picker.set_preview_provider(
            &ctx,
            Arc::new(
                |request: PreviewRequest<nfm_picker_sources::structured::StructuredPickerItem>,
                 _: crate::Cancellation| {
                    Ok(Preview::Text(request.selection.item.fields["Name"].clone()))
                },
            ),
        );
        wait(&mut picker);
        let deadline = Instant::now() + Duration::from_secs(5);
        while picker.preview.as_ref().unwrap().document.is_none() {
            draw(&ctx, &mut picker, vec![]);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let old_preview = picker
            .preview
            .as_ref()
            .unwrap()
            .document
            .clone()
            .unwrap()
            .unwrap();
        let old_text = picker.displayed_selection().unwrap().text;
        // Enter closes the worker; replacing its source must reopen safely.
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(matches!(event, Some(PickerEvent::Accepted(_))));
        let store = Arc::new(SnapshotStore::new());
        store.publish(StructuredStreamingSnapshot::from_rows(vec!["Name".into()], vec![]).unwrap());
        picker.replace_source(&ctx, store.clone(), "");
        draw(&ctx, &mut picker, vec![]);
        assert!(picker.selection().is_none());
        assert_eq!(picker.displayed_selection().unwrap().text, old_text);
        assert_eq!(
            preview::plain_text(
                picker
                    .preview
                    .as_ref()
                    .unwrap()
                    .document
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
            ),
            preview::plain_text(&old_preview)
        );
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(event.is_none());
        assert!(!picker.is_closed());
        store.publish(
            StructuredStreamingSnapshot::from_rows(
                vec!["Name".into()],
                vec![vec!["replacement".into()]],
            )
            .unwrap(),
        );
        store.complete();
        wait(&mut picker);
        assert_eq!(
            picker.selection().unwrap().item.fields["Name"],
            "replacement"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            draw(&ctx, &mut picker, vec![]);
            if picker
                .preview
                .as_ref()
                .unwrap()
                .document
                .as_ref()
                .and_then(|d| d.as_ref().ok())
                .and_then(preview::plain_text)
                .as_deref()
                == Some("replacement")
            {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        // An empty completed directory must eventually remove retained content.
        let empty = Arc::new(SnapshotStore::new());
        empty.publish(StructuredStreamingSnapshot::from_rows(vec!["Name".into()], vec![]).unwrap());
        empty.complete();
        picker.replace_source(&ctx, empty, "");
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        assert!(picker.selection().is_none());
        assert!(picker.displayed.as_ref().unwrap().output.results.is_empty());
        assert!(picker.preview.as_ref().unwrap().document.is_none());
    }
    #[test]
    fn shifted_slash_opens_help_without_editing_or_cancelling_the_query() {
        let (ctx, mut picker) = make();
        picker.set_query("beta");
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        let shifted_slash = egui::Event::Key {
            key: Key::Questionmark,
            physical_key: Some(Key::Slash),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        };
        let (_, event) = draw(&ctx, &mut picker, vec![shifted_slash.clone()]);
        assert!(event.is_none());
        assert!(picker.keybinding_help_visible());
        assert_eq!(picker.query(), "beta");
        let (_, event) = draw(&ctx, &mut picker, vec![shifted_slash]);
        assert!(event.is_none());
        assert!(!picker.keybinding_help_visible());
        assert_eq!(picker.query(), "beta");
        assert!(!picker.is_closed());
    }
    /// Add forty described custom commands, enough to scroll the palette.
    fn add_host_commands(picker: &mut Picker<StructuredStreamingSnapshot>) {
        picker.set_bindings(
            Key::ALL
                .iter()
                .take(40)
                .enumerate()
                .map(|(index, key)| PickerBinding {
                    trigger: PickerTrigger::Key(*key),
                    modifiers: Modifiers::ALT | Modifiers::SHIFT,
                    action: PickerAction::Custom(index),
                    description: Some(format!("Host action {index}")),
                })
                .collect(),
        );
    }
    #[test]
    fn palette_fits_and_keeps_its_size_and_top_while_filtering() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        let mut appearance = Appearance::default();
        appearance.typography.normal = egui::FontId::monospace(15.0);
        appearance.typography.bold = egui::FontId::monospace(15.0);
        appearance.typography.row_height = 30.0;
        add_host_commands(&mut picker);
        picker.execute(&ctx, PickerAction::ToggleCommandPalette);
        for (width, height) in [
            (1600.0, 900.0),
            (1600.0, 296.0),
            (600.0, 296.0),
            (1600.0, 900.0),
        ] {
            let bounds = egui::Rect::from_min_size(egui::pos2(8.0, 8.0), egui::vec2(width, height));
            let frame = |picker: &mut Picker<StructuredStreamingSnapshot>| {
                let mut outer = egui::Rect::NOTHING;
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            bounds.max.to_vec2() + egui::vec2(8.0, 8.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        outer = picker
                            .show(ui.ctx(), Placement::new(bounds), &appearance, false)
                            .rect;
                    },
                )
                .drop_without_applying_deltas();
                outer
            };
            let mut panels = Vec::new();
            for filter in ["", "host action 3", "zzz"] {
                frame(&mut picker);
                picker.palette.as_mut().unwrap().list().0.set_query(filter);
                palette_matches(&mut picker);
                frame(&mut picker);
                let outer = frame(&mut picker);
                let palette_id = picker.palette.as_mut().unwrap().list().0.id;
                let panel = ctx.memory(|memory| memory.area_rect(palette_id)).unwrap();
                // The palette sits at the top of the picker, inside it.
                assert!(outer.contains_rect(panel), "{outer:?} {panel:?}");
                assert_eq!(panel.top(), outer.top() + PALETTE_MARGIN);
                panels.push(panel);
            }
            assert!(panels.iter().all(|panel| *panel == panels[0]), "{panels:?}");
        }
    }
    #[test]
    fn preview_copy_and_help_shortcuts_preserve_the_menu_and_selection() {
        let (ctx, mut picker) = make();
        picker.config.preview_visible = true;
        picker.set_preview_provider(
            &ctx,
            Arc::new(
                |_: PreviewRequest<nfm_picker_sources::structured::StructuredPickerItem>,
                 _: crate::Cancellation| {
                    Ok(Preview::Text("colored 猫\nsecond line".into()))
                },
            ),
        );
        wait(&mut picker);
        let deadline = Instant::now() + Duration::from_secs(5);
        while picker.preview.as_ref().unwrap().document.is_none() {
            draw(&ctx, &mut picker, vec![]);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        add_host_commands(&mut picker);
        let selection = picker.selection().unwrap().index;
        let row = picker.selection().unwrap().text;
        let (output, event) = draw(
            &ctx,
            &mut picker,
            vec![
                modified_key(Key::C, Modifiers::CTRL | Modifiers::SHIFT),
                egui::Event::Copy,
            ],
        );
        // With no preview focused the chord copies the row, once, and the
        // picker says so itself: the host is told nothing.
        assert!(event.is_none());
        assert_eq!(output.platform_output.commands, [egui::OutputCommand::CopyText(row.clone())]);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        let (output, event) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::C, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert!(event.is_none());
        assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == "colored 猫\nsecond line")));
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        let (output, event) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::C, Modifiers::CTRL)],
        );
        assert!(event.is_none());
        assert!(output.platform_output.commands.contains(&egui::OutputCommand::CopyText(row)));
        let (output, event) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::Slash, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert!(event.is_none());
        assert!(picker.keybinding_help_visible());
        assert!(!output.shapes.is_empty());
        // Keys go to the palette, not the picker under it.
        draw(
            &ctx,
            &mut picker,
            vec![
                key(Key::PageDown),
                key(Key::ArrowDown),
                egui::Event::Text("zzz ignored".into()),
            ],
        );
        assert!(palette_matches(&mut picker).is_empty());
        draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(picker.keybinding_help_visible());
        assert_eq!(picker.selection().unwrap().index, selection);
        assert_eq!(picker.query, "");
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(event.is_none());
        assert!(!picker.keybinding_help_visible());
        assert!(!picker.is_closed());
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        assert!(matches!(event, Some(PickerEvent::Cancelled)));
    }
    #[test]
    fn typed_command_filter_accepts_the_command_name() {
        let ctx = Context::default();
        let snapshot = StructuredStreamingSnapshot::from_rows(
            ["Name", "Type", "KeyBinding", "Description"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            vec![
                vec![
                    "fixture_first".into(),
                    "Action".into(),
                    "Ctrl+A".into(),
                    "First fixture".into(),
                ],
                vec![
                    "fixture_selected".into(),
                    "Action".into(),
                    "Ctrl+B".into(),
                    "Selected fixture".into(),
                ],
            ],
        )
        .unwrap();
        let store = Arc::new(SnapshotStore::new());
        store.publish(snapshot);
        store.complete();
        let mut picker = Picker::new(
            "swm-commands-test",
            &ctx,
            store,
            PickerConfig {
                preview_visible: false,
                ..Default::default()
            },
        );
        draw(&ctx, &mut picker, vec![]);
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("/:Name==fixture_selected ".into())],
        );
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        assert_eq!(picker.query, "/:Name==fixture_selected ");
        assert!(
            picker.suggestions.is_empty(),
            "suggestions {:?}",
            picker.suggestions
        );
        let (_, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(
            matches!(event, Some(PickerEvent::Accepted(selection)) if selection.item.fields["Name"] == "fixture_selected")
        );
    }
    #[test]
    fn text_preview_paints_numbers_and_copies_as_a_document() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.config.preview_visible = true;
        picker.set_preview_line_numbers(PreviewLineNumbers::Absolute);
        show_text(&ctx, &mut picker, "host preview fixture\nsecond");
        let (frame, _) = draw(&ctx, &mut picker, vec![]);
        let painted: String = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert!(painted.contains("host preview fixture"));
        let muted = Appearance::default().palette.muted;
        let numbers: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.sections[0].format.color == muted => {
                    Some(text.galley.text().to_owned())
                }
                _ => None,
            })
            // Other muted text, such as the match count, is not a line number.
            .filter(|text: &String| text.chars().all(|ch| ch.is_ascii_digit()))
            .collect();
        assert_eq!(numbers, ["1", "2"]);
        // Unfocused, the chord copies the row and not the document.
        let row = picker.selection().unwrap().text;
        let (unfocused, _) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::C, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert_eq!(unfocused.platform_output.commands, [egui::OutputCommand::CopyText(row)]);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::W, Modifiers::CTRL)],
        );
        let (frame, _) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::C, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        assert!(
            frame
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(
                    "host preview fixture\nsecond".into()
                ))
        );
    }
    #[test]
    fn external_preview_bounds_follow_toggle_help_and_close_without_a_worker() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        picker.set_external_preview(true);
        picker.config.preview_visible = true;
        draw(&ctx, &mut picker, vec![]);
        assert!(picker.preview.is_none());
        assert!(picker.preview_rect.unwrap().is_positive());
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::P, Modifiers::CTRL)],
        );
        assert!(picker.preview_rect.is_none());
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::P, Modifiers::CTRL)],
        );
        assert!(picker.preview_rect.unwrap().is_positive());
        picker.open_palette(&ctx, None);
        let mut bounds = Some(egui::Rect::EVERYTHING);
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                bounds = picker
                    .show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &Appearance::default(),
                        false,
                    )
                    .preview_rect;
            },
        );
        frame.textures_delta.clear();
        assert!(bounds.is_none(), "native preview must not cover help");
        picker.close();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            bounds = picker
                .show(
                    ui.ctx(),
                    Placement::new(ui.ctx().content_rect()),
                    &Appearance::default(),
                    false,
                )
                .preview_rect;
        });
        frame.textures_delta.clear();
        assert!(bounds.is_none());
    }
    #[test]
    fn a_host_says_what_is_copied_for_a_row_or_that_nothing_is() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        let row = picker.selection().unwrap().text;
        // With nothing said, the row's text, and the picker says so.
        let (output, event) = draw(&ctx, &mut picker, vec![egui::Event::Copy]);
        assert!(event.is_none());
        assert_eq!(output.platform_output.commands, [egui::OutputCommand::CopyText(row.clone())]);
        assert_eq!(picker.notice, format!("Copied: {row}"));
        assert!(picker.notice_until.is_some());
        // What the host gives for the row, and that is what is said.
        picker.set_copy_text(|selection| Some(format!("value of {}", selection.text)));
        let (output, event) = draw(&ctx, &mut picker, vec![egui::Event::Copy]);
        assert!(event.is_none());
        let value = format!("value of {row}");
        assert_eq!(output.platform_output.commands, [egui::OutputCommand::CopyText(value.clone())]);
        assert_eq!(picker.notice, format!("Copied: {value}"));
        // A row the host gives nothing for is not copied, and nothing is said.
        picker.notice_until = None;
        picker.set_copy_text(|_| None);
        let (output, event) = draw(&ctx, &mut picker, vec![egui::Event::Copy]);
        assert!(event.is_none());
        assert!(output.platform_output.commands.is_empty());
        assert!(picker.notice_until.is_none());
        assert_eq!(picker.selection().unwrap().text, row);
    }
    #[test]
    fn preview_toggle_scroll_and_missing_preview_copy_match_skia() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![]);
        let (output, event) = draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::C, Modifiers::CTRL | Modifiers::SHIFT)],
        );
        // With no preview to copy, the chord copies the row.
        let row = picker.selection().unwrap().text;
        assert!(event.is_none());
        assert_eq!(output.platform_output.commands, [egui::OutputCommand::CopyText(row)]);
        picker.set_preview_provider(
            &ctx,
            Arc::new(
                |_: PreviewRequest<nfm_picker_sources::structured::StructuredPickerItem>,
                 _: crate::Cancellation| {
                    Ok(Preview::Text(
                        (0..100).map(|row| format!("line {row}\n")).collect(),
                    ))
                },
            ),
        );
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::P, Modifiers::CTRL)],
        );
        assert!(picker.config.preview_visible);
        let deadline = Instant::now() + Duration::from_secs(5);
        while picker.preview.as_ref().unwrap().document.is_none() {
            draw(&ctx, &mut picker, vec![]);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::PageDown, Modifiers::CTRL)],
        );
        assert_eq!(
            picker.scroll_offset,
            picker.visible_preview_rows.saturating_sub(1).max(1)
        );
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::PageUp, Modifiers::CTRL)],
        );
        assert_eq!(picker.scroll_offset, 0);
        let selected = picker.selection().map(|s| s.index);
        draw(
            &ctx,
            &mut picker,
            vec![
                modified_key(Key::ArrowDown, Modifiers::CTRL),
                modified_key(Key::ArrowDown, Modifiers::CTRL),
            ],
        );
        assert_eq!(picker.scroll_offset, 2);
        assert_eq!(picker.selection().map(|s| s.index), selected);
        draw(
            &ctx,
            &mut picker,
            vec![
                modified_key(Key::ArrowUp, Modifiers::CTRL),
                modified_key(Key::ArrowUp, Modifiers::CTRL),
                modified_key(Key::ArrowUp, Modifiers::CTRL),
            ],
        );
        assert_eq!(picker.scroll_offset, 0);
        draw(
            &ctx,
            &mut picker,
            vec![modified_key(Key::P, Modifiers::CTRL)],
        );
        assert!(!picker.config.preview_visible);
    }
    #[test]
    fn all_skia_expression_operators_sorts_display_and_quoted_values_use_shared_parser() {
        let (_, mut picker) = make();
        for (query, expected) in [
            ("/:Status==Running ", 2),
            ("/:Status!=Stopped ", 2),
            ("/:Name=~^beta ", 1),
            ("/:Name!~^beta ", 2),
            ("/:CPU>20 ", 1),
            ("/:CPU>=20 ", 2),
            ("/:CPU<20 ", 1),
            ("/:CPU<=20 ", 2),
            ("/:Status==Running,Stopped ", 3),
            ("/:Name==\"猫 server\" ", 1),
            ("/:Status==Running /:CPU>=20 ", 1),
            ("server /:Status==Running ", 1),
        ] {
            picker.set_query(query);
            wait(&mut picker);
            assert_eq!(
                picker.displayed.as_ref().unwrap().output.matched,
                expected,
                "{query}"
            );
        }
        for (query, expected) in [("/!Ascending==CPU ", "10"), ("/!Descending==CPU ", "30")] {
            picker.set_query(query);
            wait(&mut picker);
            assert_eq!(picker.selection().unwrap().item.fields["CPU"], expected);
        }
        picker.set_query("/#Display==PID,CPU /!Descending==CPU ");
        wait(&mut picker);
        // Unknown display columns are ignored by the shared parser.
        let displayed = picker.displayed.as_ref().unwrap();
        assert!(displayed.snapshot.header(&picker.query, std::iter::empty()).unwrap().contains("CPU"));
        assert!(!displayed.snapshot.header(&picker.query, std::iter::empty()).unwrap().contains("Status"));
    }
    #[test]
    fn popup_navigation_enter_tab_and_escape_match_skia() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![])
            .0
            .drop_without_applying_deltas();
        let (frame, _) = draw(&ctx, &mut picker, vec![egui::Event::Text("/".into())]);
        assert_eq!(picker.suggestions.len(), 3);
        assert!(frame.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains("Display columns"))));
        frame.drop_without_applying_deltas();
        draw(&ctx, &mut picker, vec![key(Key::ArrowDown)])
            .0
            .drop_without_applying_deltas();
        assert_eq!(picker.suggestion_selected, 1);
        let (frame, event) = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        frame.drop_without_applying_deltas();
        assert!(event.is_none());
        assert_eq!(picker.query(), "/!");
        assert!(!picker.is_closed());
        draw(&ctx, &mut picker, vec![key(Key::ArrowDown)])
            .0
            .drop_without_applying_deltas();
        draw(&ctx, &mut picker, vec![key(Key::Tab)])
            .0
            .drop_without_applying_deltas();
        assert_eq!(picker.query(), "/!Descending==");
        let (frame, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        frame.drop_without_applying_deltas();
        assert!(event.is_none());
        assert!(picker.suggestions.is_empty());
        assert!(!picker.is_closed());
        let (frame, event) = draw(&ctx, &mut picker, vec![key(Key::Escape)]);
        frame.drop_without_applying_deltas();
        assert!(matches!(event, Some(PickerEvent::Cancelled)));
    }
    #[test]
    fn mouse_completion_and_six_row_popup_match_skia() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![])
            .0
            .drop_without_applying_deltas();
        draw(&ctx, &mut picker, vec![egui::Event::Text("/".into())])
            .0
            .drop_without_applying_deltas();
        let rect = ctx
            .memory(|memory| memory.area_rect(picker.id.with("autocomplete")))
            .unwrap();
        let pos = rect.min
            + egui::vec2(
                30.0,
                8.0 + 1.5 * Appearance::default().typography.row_height,
            );
        draw(&ctx, &mut picker, vec![egui::Event::PointerMoved(pos)])
            .0
            .drop_without_applying_deltas();
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        )
        .0
        .drop_without_applying_deltas();
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        )
        .0
        .drop_without_applying_deltas();
        assert_eq!(picker.query(), "/!");
        let (_, mut picker) = make();
        wait(&mut picker);
        let ctx = Context::default();
        draw(&ctx, &mut picker, vec![])
            .0
            .drop_without_applying_deltas();
        draw(&ctx, &mut picker, vec![egui::Event::Text("/:Name=".into())])
            .0
            .drop_without_applying_deltas();
        assert_eq!(picker.suggestions.len(), 8);
        let rect = ctx
            .memory(|memory| memory.area_rect(picker.id.with("autocomplete")))
            .unwrap();
        assert!(
            rect.height() <= 6.0 * Appearance::default().typography.preview_row_height(&ctx) + 20.0
        );
        for _ in 0..7 {
            draw(&ctx, &mut picker, vec![key(Key::ArrowDown)])
                .0
                .drop_without_applying_deltas();
        }
        assert_eq!(picker.suggestion_selected, 7);
        draw(&ctx, &mut picker, vec![key(Key::Enter)])
            .0
            .drop_without_applying_deltas();
        assert_eq!(picker.query(), "/:Name<");
    }
    #[test]
    fn completing_in_middle_of_unicode_query_preserves_suffix_and_cursor() {
        let (ctx, mut picker) = make();
        wait(&mut picker);
        draw(&ctx, &mut picker, vec![])
            .0
            .drop_without_applying_deltas();
        draw(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("猫 /:Sta tail".into())],
        )
        .0
        .drop_without_applying_deltas();
        for _ in 0..5 {
            draw(&ctx, &mut picker, vec![key(Key::ArrowLeft)])
                .0
                .drop_without_applying_deltas();
        }
        assert_eq!(picker.suggestions[0].text, "Status");
        draw(&ctx, &mut picker, vec![key(Key::Tab)])
            .0
            .drop_without_applying_deltas();
        assert_eq!(picker.query(), "猫 /:Status= tail");
        assert_eq!(picker.query_cursor, "猫 /:Status=".len());
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use nfm_search_core::{snapshot_store::SnapshotStore, store::FlatSnapshot};
    use std::time::{Duration, Instant};

    struct Versioned {
        version: u64,
        data: FlatSnapshot<u64>,
    }
    impl ItemsSource for Versioned {
        type Item = u64;
        fn version(&self) -> u64 {
            self.version
        }
        fn len(&self) -> usize {
            self.data.len()
        }
        fn is_empty(&self) -> bool {
            self.data.is_empty()
        }
        fn get_string<'a>(
            &'a self,
            index: usize,
            stack: &'a mut [u8],
            heap: &'a mut Vec<u8>,
        ) -> &'a [u8] {
            self.data.get_string(index, stack, heap)
        }
        fn get_string_lossy(&self, index: usize, out: &mut Vec<u8>) -> String {
            self.data.get_string_lossy(index, out)
        }
        fn item(&self, index: usize) -> Option<u64> {
            self.data.item(index)
        }
    }
    fn snapshot(version: u64, text: &str, payload: u64) -> Arc<Versioned> {
        Arc::new(Versioned {
            version,
            data: FlatSnapshot::from_items([(text, payload)]),
        })
    }
    fn wait(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "worker timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn make() -> (Context, Arc<SnapshotStore<Versioned>>, Picker<Versioned>) {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        store.publish(snapshot(1, "alpha", 42));
        store.complete();
        let picker = Picker::new("test", &ctx, store.clone(), PickerConfig::default());
        (ctx, store, picker)
    }
    #[test]
    fn skipped_source_records_reach_the_counter() {
        let (ctx, store, mut picker) = make();
        assert_eq!(picker.session.skipped(), 0);
        store.add_skipped(3);
        assert_eq!(picker.session.skipped(), 3);
        // The counter is painted with the note.
        let frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            picker.show(
                ui.ctx(),
                crate::Placement::new(ui.ctx().content_rect()),
                &crate::Appearance::default(),
                false,
            );
        });
        let mut frame = frame;
        frame.textures_delta.clear();
        let painted = format!("{:?}", frame.shapes);
        assert!(painted.contains("3 skipped"));
    }
    #[test]
    fn results_retain_payloads_from_their_actual_snapshot() {
        let (_, store, mut picker) = make();
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        let old = Arc::downgrade(&picker.displayed.as_ref().unwrap().snapshot);
        store.publish(snapshot(2, "beta", 99));
        // Before the UI receives a new result, alpha still belongs to snapshot 1.
        assert_eq!(picker.selection().unwrap().item, 42);
        assert!(old.upgrade().is_some());
        wait(|| {
            picker.poll();
            picker.selection().is_some_and(|s| s.source_version == 2)
        });
        assert_eq!(picker.selection().unwrap().item, 99);
        picker.close();
    }
    #[test]
    fn edits_invalidate_selection_and_reject_stale_updates() {
        let (_, _, mut picker) = make();
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        let stale = picker.displayed.take().unwrap();
        picker.set_query("beta");
        assert!(picker.selection().is_none());
        picker.displayed = Some(stale);
        assert!(picker.selection().is_none());
        wait(|| {
            picker.poll();
            picker
                .displayed
                .as_ref()
                .is_some_and(|d| d.revision == picker.revision)
        });
        assert!(picker.selection().is_none());
    }
    fn draw(
        ctx: &Context,
        picker: &mut Picker<Versioned>,
        events: Vec<egui::Event>,
    ) -> PickerOutput<u64> {
        let mut result = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx();
                let output = picker.show(
                    ctx,
                    Placement::new(ctx.content_rect()),
                    &Appearance::default(),
                    false,
                );
                if result
                    .as_ref()
                    .is_none_or(|old: &PickerOutput<u64>| old.event.is_none())
                {
                    result = Some(output);
                }
            },
        );
        output.drop_without_applying_deltas();
        result.unwrap()
    }
    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }
    #[test]
    fn keyboard_accept_returns_payload_and_a_closed_picker_accepts_nothing() {
        let (ctx, _, mut picker) = make();
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        draw(&ctx, &mut picker, vec![]);
        let output = draw(&ctx, &mut picker, vec![key(Key::Enter)]);
        assert!(matches!(
            output.event,
            Some(PickerEvent::Accepted(Selection { item: 42, .. }))
        ));
        assert!(!picker.is_closed(), "the host says whether that ends it");
        picker.close();
        assert!(
            draw(&ctx, &mut picker, vec![key(Key::Enter)])
                .event
                .is_none()
        );
    }
    #[test]
    fn escape_wins_over_enter_and_query_edits_cannot_accept_old_results() {
        let (ctx, _, mut picker) = make();
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        draw(&ctx, &mut picker, vec![]);
        let output = draw(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("zz".into()), key(Key::Enter)],
        );
        assert!(output.event.is_none());
        assert!(!picker.is_closed());
        assert!(picker.selection().is_none());
        assert!(matches!(
            draw(&ctx, &mut picker, vec![key(Key::Escape), key(Key::Enter)]).event,
            Some(PickerEvent::Cancelled)
        ));
    }
}

#[cfg(test)]
mod extension_tests {
    use super::*;
    use nfm_picker_sources::structured::{StructuredSchema, StructuredStreamingStore};
    use nfm_search_core::{snapshot_store::SnapshotStore, store::FlatSnapshot};
    use std::time::{Duration, Instant};
    fn wait(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn structured_sources_supply_headers_completions_and_owned_payloads() {
        let mut data = StructuredStreamingStore::new(
            StructuredSchema::new(vec!["Name".into(), "Status".into()]).unwrap(),
        );
        data.add_record(&csv::StringRecord::from(vec!["alpha", "Running"]))
            .unwrap();
        let store = Arc::new(SnapshotStore::new());
        store.publish(data.snapshot());
        store.complete();
        let mut picker = Picker::new(
            "structured",
            &Context::default(),
            store,
            PickerConfig::default(),
        );
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        picker.set_query("/:Status==Run");
        let completion = picker.completions(picker.query().len()).remove(0);
        assert!(picker.apply_completion(&completion));
        assert_eq!(picker.query(), "/:Status==Running ");
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        assert_eq!(picker.selection().unwrap().item.fields["Name"], "alpha");
        let invalid = nfm_search_core::store::SearchCompletion {
            text: String::new(),
            positions: vec![],
            replacement: "bad".into(),
            replace: 1..usize::MAX,
        };
        assert!(!picker.apply_completion(&invalid));
    }
    #[test]
    fn preview_owns_searched_snapshot_after_picker_and_store_drop() {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        store.publish(Arc::new(FlatSnapshot::from_items([("alpha", 42u64)])));
        store.complete();
        let (started, rx) = crossbeam_channel::bounded(1);
        let (release, gate) = crossbeam_channel::bounded(1);
        let mut picker = Picker::new("owned", &ctx, store.clone(), PickerConfig::default());
        picker.set_preview_provider(
            &ctx,
            Arc::new(
                move |request: PreviewRequest<u64>, cancel: crate::Cancellation| {
                    let snapshot = request
                        .selection
                        .source_snapshot::<FlatSnapshot<u64>>()
                        .unwrap();
                    started
                        .send((Arc::downgrade(&snapshot), cancel.clone()))
                        .unwrap();
                    gate.recv().unwrap();
                    assert_eq!(snapshot.item(request.selection.index), Some(42));
                    Ok(Preview::Empty)
                },
            ),
        );
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        picker.refresh_preview(400.0, &Appearance::default());
        let (snapshot, token) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(store);
        drop(picker);
        assert!(token.is_cancelled());
        assert!(snapshot.upgrade().is_some());
        release.send(()).unwrap();
        wait(|| snapshot.upgrade().is_none());
    }
    #[test]
    fn small_viewports_reduce_rows_and_hide_preview_before_query() {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        store.publish(Arc::new(FlatSnapshot::from_items([("alpha", 42u64)])));
        store.complete();
        let mut picker = Picker::new("resize", &ctx, store, PickerConfig::default());
        picker.set_preview_provider(
            &ctx,
            Arc::new(|_: PreviewRequest<u64>, _: crate::Cancellation| Ok(Preview::Empty)),
        );
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ui| {
                let response = picker.show(
                    ui.ctx(),
                    Placement::new(bounds),
                    &Appearance::default(),
                    false,
                );
                assert!(bounds.contains_rect(response.rect));
            },
        );
        output.drop_without_applying_deltas();
        assert_eq!(picker.visible_preview_rows, 0);
        assert!(picker.visible_result_rows < 7);
    }

    #[test]
    fn full_pane_reserves_result_rows_and_fills_preview_on_resize_and_toggle() {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        store.publish(Arc::new(FlatSnapshot::from_items([("alpha", 42u64)])));
        store.complete();
        let mut picker = Picker::new(
            "full-pane",
            &ctx,
            store,
            PickerConfig {
                result_rows: 5,
                preview_rows: 1,
                ..Default::default()
            },
        );
        picker.set_external_preview(true);
        let appearance = Appearance::default();
        let mut previous_rows = 0;
        for (height, visible) in [
            (600.0, true),
            (900.0, true),
            (900.0, false),
            (600.0, true),
            (150.0, true),
        ] {
            picker.config.preview_visible = visible;
            let bounds =
                egui::Rect::from_min_size(egui::pos2(30.0, 40.0), egui::vec2(800.0, height));
            let mut placement = Placement::new(bounds);
            placement.position = crate::Position::FullPane;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 1100.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let result = picker.show(ui.ctx(), placement, &appearance, false);
                    assert_eq!(result.rect, bounds);
                    assert!(
                        (picker.query_rect.bottom() - (bounds.bottom() - PANEL_INSET_BOTTOM)).abs()
                            < 1.0,
                        "query must stay at the bottom with preview visible or hidden: {:?}",
                        picker.query_rect
                    );
                    if height >= 600.0 {
                        if visible {
                            assert_eq!(picker.visible_result_rows, 5);
                            let row_height = appearance.typography.preview_row_height(ui.ctx());
                            let expected = ((height - 6.0 * row_height - PREVIEW_OVERHEAD)
                                / row_height)
                                .floor() as usize;
                            assert_eq!(picker.visible_preview_rows, expected);
                            if height == 900.0 {
                                assert!(picker.visible_preview_rows > previous_rows);
                            }
                            let preview = result.preview_rect.unwrap();
                            assert!(bounds.contains_rect(preview));
                            assert!((preview.height() - expected as f32 * row_height).abs() < 1.0);
                        } else {
                            let row_height = appearance.typography.preview_row_height(ui.ctx());
                            let expected =
                                ((height - PANEL_FRAME_HEIGHT - DIVIDER_HEIGHT) / row_height - 1.0)
                                    .floor() as usize;
                            assert_eq!(picker.visible_result_rows, expected);
                            assert!(picker.visible_result_rows > 5);
                            assert_eq!(picker.visible_preview_rows, 0);
                            assert!(result.preview_rect.is_none());
                        }
                    } else {
                        assert!(picker.visible_result_rows < 5);
                        assert_eq!(picker.visible_preview_rows, 0);
                    }
                },
            );
            output.drop_without_applying_deltas();
            if visible && height >= 600.0 {
                previous_rows = picker.visible_preview_rows;
            }
        }
    }
}

#[cfg(test)]
mod streaming_presentation_tests {
    use super::*;
    use nfm_search_core::{snapshot_store::SnapshotStore, store::FlatSnapshot};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counted {
        version: u64,
        data: FlatSnapshot<u64>,
        reads: Arc<AtomicUsize>,
    }
    impl ItemsSource for Counted {
        type Item = u64;
        fn version(&self) -> u64 {
            self.version
        }
        fn len(&self) -> usize {
            self.data.len()
        }
        fn is_empty(&self) -> bool {
            self.data.is_empty()
        }
        fn get_string<'a>(
            &'a self,
            index: usize,
            stack: &'a mut [u8],
            heap: &'a mut Vec<u8>,
        ) -> &'a [u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.data.get_string(index, stack, heap)
        }
        fn get_string_lossy(&self, index: usize, out: &mut Vec<u8>) -> String {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.data.get_string_lossy(index, out)
        }
        fn item(&self, index: usize) -> Option<u64> {
            self.data.item(index)
        }
    }
    fn snapshot(version: u64, len: u64, reads: &Arc<AtomicUsize>) -> Arc<Counted> {
        Arc::new(Counted {
            version,
            data: FlatSnapshot::from_items((0..len).map(|i| (format!("item {i:03}"), i))),
            reads: reads.clone(),
        })
    }
    fn wait(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "worker timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn draw(ctx: &Context, picker: &mut Picker<Counted>) -> (egui::Rect, egui::Rect) {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ui| {
                picker.show(
                    ui.ctx(),
                    Placement::new(bounds),
                    &Appearance::default(),
                    false,
                );
            },
        );
        frame.drop_without_applying_deltas();
        (
            ctx.memory(|m| m.area_rect(picker.id)).unwrap(),
            ctx.read_response(picker.id.with("query")).unwrap().rect,
        )
    }
    #[test]
    fn streams_before_completion_searches_only_delta_and_keeps_selection_preview() {
        let ctx = Context::default();
        let reads = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(SnapshotStore::new_append_only());
        store.publish(snapshot(1, 100, &reads));
        let mut picker = Picker::new(
            "stream",
            &ctx,
            store.clone(),
            PickerConfig {
                initial_query: "item".into(),
                ..Default::default()
            },
        );
        let previews = Arc::new(AtomicUsize::new(0));
        let calls = previews.clone();
        picker.set_preview_provider(
            &ctx,
            Arc::new(
                move |request: PreviewRequest<u64>, _: crate::Cancellation| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(Preview::Text(request.selection.text))
                },
            ),
        );
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        assert!(!picker.displayed.as_ref().unwrap().done);
        picker.move_selection(50);
        picker.refresh_preview(600.0, &Appearance::default());
        wait(|| {
            picker.poll();
            !picker.preview.as_ref().unwrap().loading
        });
        let geometry = draw(&ctx, &mut picker);
        // Draw may resize the initial preview request to the actual viewport.
        wait(|| {
            picker.poll();
            !picker.preview.as_ref().unwrap().loading
        });
        let initial_calls = previews.load(Ordering::SeqCst);
        reads.store(0, Ordering::SeqCst);
        store.publish(snapshot(2, 101, &reads));
        wait(|| {
            picker.poll();
            picker
                .displayed
                .as_ref()
                .is_some_and(|d| d.snapshot.source(0).unwrap().version() == 2)
        });
        assert_eq!(picker.selection().unwrap().item, 50);
        assert_eq!(picker.displayed.as_ref().unwrap().output.matched, 101);
        assert!(
            reads.load(Ordering::SeqCst) < 10,
            "stream append rescanned previous items"
        );
        let next_geometry = draw(&ctx, &mut picker);
        assert_eq!(geometry.0, next_geometry.0);
        assert_eq!(geometry.1.min.y, next_geometry.1.min.y);
        wait(|| {
            picker.poll();
            !picker.preview.as_ref().unwrap().loading
        });
        assert_eq!(
            previews.load(Ordering::SeqCst),
            initial_calls,
            "unrelated appended candidates restarted the selected preview"
        );
        store.complete();
        wait(|| {
            picker.poll();
            picker.displayed.as_ref().is_some_and(|d| d.done)
        });
        assert_eq!(picker.selection().unwrap().item, 50);
    }
    #[test]
    fn members_are_searched_apart_and_a_row_stays_selected_while_another_member_changes() {
        let ctx = Context::default();
        let reads = Arc::new(AtomicUsize::new(0));
        // A few rows that are given again whole, then many that are only
        // added to.
        let few = Arc::new(SnapshotStore::new());
        few.publish(snapshot(1, 3, &reads));
        few.complete();
        let many = Arc::new(SnapshotStore::new_append_only());
        many.publish(snapshot(1, 2000, &reads));
        let members: Vec<crate::Member<Counted>> = vec![few.clone(), many.clone()];
        let config = PickerConfig {
            initial_query: "item".into(),
            ..Default::default()
        };
        let mut picker = Picker::new_union("union", &ctx, members, config);
        let mut shows = |picker: &mut Picker<Counted>, total: usize| {
            wait(|| {
                picker.poll();
                picker.displayed.as_ref().is_some_and(|d| d.output.total == total)
            });
        };
        let selected = |picker: &Picker<Counted>| {
            let selection = picker.selection().unwrap();
            (selection.member, selection.index, selection.item)
        };
        shows(&mut picker, 2003);
        let displayed = picker.displayed.as_ref().unwrap();
        // Each member keeps its own best, and all that matched are counted.
        let limit = nfm_search_core::search::RESULT_LIMIT;
        assert_eq!(displayed.output.results.len(), 3 + limit);
        assert_eq!(displayed.output.matched, 2003);
        assert!(!displayed.done);
        // The first member's rows come first, then the next's.
        assert_eq!(selected(&picker), (0, 0, 0));
        picker.move_selection(2);
        assert_eq!(selected(&picker), (0, 2, 2));
        // The selection stays where it is in the list while rows are given
        // again whole.
        few.publish(snapshot(2, 5, &reads));
        shows(&mut picker, 2005);
        assert_eq!(selected(&picker), (0, 2, 2));
        // A row of the second member is where it is in its own source.
        picker.move_selection(3 + 40);
        assert_eq!(selected(&picker), (1, 40, 40));
        // Where it is in the list, it is another row once the first
        // member's rows given again are one fewer,
        reads.store(0, Ordering::SeqCst);
        few.publish(snapshot(3, 4, &reads));
        shows(&mut picker, 2004);
        assert_eq!(selected(&picker), (1, 41, 41));
        // which does not search its own member again;
        assert!(reads.load(Ordering::SeqCst) < 100, "the other member was searched again");
        // the same row while its own source is added to;
        many.publish(snapshot(2, 2100, &reads));
        shows(&mut picker, 2104);
        assert_eq!(selected(&picker), (1, 41, 41));
        // and another once the first member is given a source of one row.
        let other = Arc::new(SnapshotStore::new());
        other.publish(snapshot(1, 1, &reads));
        other.complete();
        picker.replace_member(&ctx, 0, other);
        shows(&mut picker, 2101);
        assert_eq!(selected(&picker), (1, 44, 44));
        // A query is every member's: no rows are shown for it until each
        // has been searched for it.
        picker.set_query("item 04");
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        let displayed = picker.displayed.as_ref().unwrap();
        assert_eq!(displayed.query, "item 04");
        // Another query is another search: its first row is selected.
        assert_eq!(picker.selected, 0);
        assert!(displayed.output.matched < 2101);
        assert_eq!(displayed.output.total, 2101);
        // Done when every member is.
        many.complete();
        wait(|| {
            picker.poll();
            picker.displayed.as_ref().is_some_and(|d| d.done)
        });
    }
    #[test]
    fn another_source_starts_at_its_first_row_whatever_the_query() {
        let ctx = Context::default();
        let reads = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(SnapshotStore::new());
        store.publish(snapshot(1, 5, &reads));
        store.complete();
        let config = PickerConfig {
            initial_query: "item".into(),
            ..Default::default()
        };
        let mut picker = Picker::new("another", &ctx, store, config);
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        picker.move_selection(3);
        assert_eq!(picker.selected, 3);
        // The same query, of another list.
        let other = Arc::new(SnapshotStore::new());
        other.publish(snapshot(1, 5, &reads));
        other.complete();
        picker.replace_source(&ctx, other, "item");
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        assert_eq!(picker.selected, 0);
    }
    #[test]
    fn pending_query_retains_rows_and_geometry_but_blocks_acceptance() {
        let ctx = Context::default();
        let reads = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(SnapshotStore::new_append_only());
        store.publish(snapshot(1, 3, &reads));
        store.complete();
        let mut picker = Picker::new("pending", &ctx, store, PickerConfig::default());
        wait(|| {
            picker.poll();
            picker.selection().is_some()
        });
        let before = draw(&ctx, &mut picker);
        picker.set_query("does-not-match");
        assert_eq!(picker.displayed.as_ref().unwrap().output.results.len(), 3);
        assert!(picker.selection().is_none());
        assert!(picker.busy());
        wait(|| {
            picker.poll();
            picker.current_results()
        });
        assert!(picker.displayed.as_ref().unwrap().output.results.is_empty());
        let after = draw(&ctx, &mut picker);
        assert_eq!(before.0, after.0);
        assert_eq!(before.1.min.y, after.1.min.y);
    }
}

#[cfg(test)]
mod output_selection_tests {
    use super::*;

    fn selection(item: usize) -> Selection<usize> {
        Selection {
            item,
            text: item.to_string(),
            index: item,
            member: 0,
            source_version: item as u64,
            snapshot: Arc::new(item),
        }
    }
    fn output(event: Option<PickerEvent<usize>>) -> PickerOutput<usize> {
        PickerOutput {
            event,
            frame_selection: Some(selection(1)),
            preview_rendered: false,
            preview_selection: None,
            preview_rect: None,
            wants_keyboard: false,
            busy: false,
            matched: 0,
            total: 0,
            rect: egui::Rect::NOTHING,
        }
    }
    #[test]
    fn selection_prefers_event_snapshot_and_borrows_without_cloning() {
        for event in [
            PickerEvent::Accepted(selection(2)),
            PickerEvent::CustomAction {
                action: 42,
                selection: selection(2),
            },
        ] {
            let output = output(Some(event));
            let selected = output.selection().unwrap();
            let event_selection = match output.event.as_ref().unwrap() {
                PickerEvent::Accepted(s) | PickerEvent::CustomAction { selection: s, .. } => s,
                _ => unreachable!(),
            };
            assert!(std::ptr::eq(selected, event_selection));
            assert_eq!(*selected.source_snapshot::<usize>().unwrap(), 2);
        }
    }
    #[test]
    fn selection_uses_frame_snapshot_without_a_selection_event() {
        for event in [None, Some(PickerEvent::Cancelled)] {
            let mut output = output(event);
            assert_eq!(output.selection().unwrap().item, 1);
            output.frame_selection = None;
            assert!(output.selection().is_none());
        }
    }
}

#[cfg(test)]
mod long_result_tests {
    use super::*;
    use nfm_search_core::{snapshot_store::SnapshotStore, store::FlatSnapshot};

    /// One point per character; wide CJK characters take two.
    fn cells(c: char, _matched: bool) -> f32 {
        if c == '猫' { 2.0 } else { 1.0 }
    }

    fn window(start: usize, end: usize, leading: bool, trailing: bool) -> ResultWindow {
        ResultWindow {
            start,
            end,
            leading,
            trailing,
        }
    }

    #[test]
    fn short_text_and_matches_near_the_start_keep_the_start() {
        assert_eq!(
            result_window("abc", &[], 3.0, cells),
            window(0, 3, false, false)
        );
        // One cell is reserved for the trailing ellipsis.
        assert_eq!(
            result_window("abcdefghij", &[], 5.0, cells),
            window(0, 4, false, true)
        );
        assert_eq!(
            result_window("abcdefghij", &[1, 3], 5.0, cells),
            window(0, 4, false, true)
        );
    }

    #[test]
    fn matches_past_the_edge_shift_the_text_and_keep_some_context() {
        let text = format!("{}X{}", "a".repeat(20), "b".repeat(20));
        let shifted = result_window(&text, &[20], 12.0, cells);
        // Context is at most a quarter of the row: three cells here.
        assert_eq!(shifted, window(14, 24, true, true));
        assert_eq!(&text[shifted.start..shifted.end], "aaaaaaXbbb");

        // A match at the very end needs no trailing ellipsis.
        let text = format!("{}X", "a".repeat(20));
        assert_eq!(
            result_window(&text, &[20], 12.0, cells),
            window(10, 21, true, false)
        );

        // Wide characters are measured in their own width.
        let text = format!("{}X", "猫".repeat(10));
        let wide = result_window(&text, &[30], 9.0, cells);
        assert_eq!(wide, window(21, 31, true, false));
        assert_eq!(&text[wide.start..wide.end], "猫猫猫X");
    }

    #[test]
    fn positions_outside_the_text_fall_back_to_the_start() {
        assert_eq!(
            result_window("abcdefghij", &[99], 5.0, cells),
            window(0, 4, false, true)
        );
    }

    fn sections(job: &egui::text::LayoutJob) -> Vec<(&str, bool)> {
        let appearance = Appearance::default();
        job.sections
            .iter()
            .map(|section| {
                (
                    &job.text[section.byte_range.start.0..section.byte_range.end.0],
                    section.format.color == appearance.palette.match_highlight,
                )
            })
            .collect()
    }

    #[test]
    fn layout_groups_matched_runs_and_marks_hidden_text() {
        let appearance = Appearance::default();
        let whole = highlighted_layout("abcdef", &[2, 1, 2], false, &appearance);
        assert_eq!(
            sections(&whole),
            [("a", false), ("bc", true), ("def", false)]
        );
        let partial = result_window_layout(
            "abcdef",
            window(1, 4, true, true),
            &[1, 2],
            false,
            &appearance,
        );
        assert_eq!(
            sections(&partial),
            [("…", false), ("bc", true), ("d", false), ("…", false)]
        );
        assert_eq!(partial.sections[0].format.color, appearance.palette.muted);
    }

    #[test]
    fn control_characters_are_painted_on_one_line() {
        let job = highlighted_layout("a\tb\u{7}\nc", &[], false, &Appearance::default());
        assert_eq!(job.text, "a b\u{FFFD}\u{FFFD}c");
    }

    #[test]
    fn long_results_show_their_match_between_ellipses() {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        let long = format!("{}needle{}", "x".repeat(400), "y".repeat(50));
        store.publish(Arc::new(FlatSnapshot::from_items([(long.as_str(), 1u64)])));
        store.complete();
        let mut picker = Picker::new(
            "long-results",
            &ctx,
            store,
            PickerConfig {
                preview_visible: false,
                ..Default::default()
            },
        );
        picker.set_query("needle");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(picker.current_results() && picker.selection().is_some()) {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let appearance = Appearance::default();
        let width = 600.0;
        let mut paint = || {
            let frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    picker.show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &appearance,
                        false,
                    );
                },
            );
            let row = frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text().contains("needle") => {
                        Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .expect("painted result row");
            frame.drop_without_applying_deltas();
            row
        };
        let (text, rect) = paint();
        assert!(text.starts_with('…'), "{text}");
        assert!(text.ends_with('…'), "{text}");
        assert!(text.len() < long.len());
        assert!(rect.right() <= width, "row overflows: {rect:?}");
        // Later frames rebuild the row and paint the same text.
        assert_eq!(paint().0, text);
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;
    use nfm_picker_sources::structured::{
        StructuredSchema, StructuredStreamingSnapshot, StructuredStreamingStore,
    };
    use nfm_search_core::{snapshot_store::SnapshotStore, store::FlatSnapshot};

    fn make(rows: &[[&str; 4]]) -> (Context, Picker<StructuredStreamingSnapshot>) {
        let ctx = Context::default();
        // `updated` holds seconds ago; the host words them.
        let schema = StructuredSchema::new(
            ["project", "updated", "title", "status"]
                .map(String::from)
                .to_vec(),
        )
        .unwrap()
        .with_formatter("updated", |raw| match raw.parse::<u64>() {
            Ok(seconds) if seconds < 3600 => format!("{} minutes ago", seconds / 60),
            Ok(seconds) => format!("{} hours ago", seconds / 3600),
            Err(_) => raw.into(),
        })
        .unwrap();
        let template = schema
            .row_template("project:muted|updated:right;title:title", None)
            .unwrap();
        let mut store = StructuredStreamingStore::new(schema)
            .with_row_template(template)
            .unwrap();
        for row in rows {
            store
                .add_record(&csv::StringRecord::from(row.to_vec()))
                .unwrap();
        }
        let source = Arc::new(SnapshotStore::new());
        source.publish(store.snapshot());
        source.complete();
        let picker = Picker::new(
            "cards",
            &ctx,
            source,
            PickerConfig {
                preview_visible: false,
                result_rows: 3,
                ..Default::default()
            },
        );
        (ctx, picker)
    }

    fn texts(ctx: &Context, picker: &mut Picker<StructuredStreamingSnapshot>) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !picker.current_results() {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                picker.show(
                    ui.ctx(),
                    Placement::new(ui.ctx().content_rect()),
                    &Appearance::default(),
                    false,
                );
            },
        );
        frame.textures_delta.clear();
        frame
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_window_sized_by_results_height_shows_that_many_cards() {
        let rows: Vec<[&str; 4]> = (0..10).map(|_| ["p", "60", "title", "s"]).collect();
        let (ctx, mut picker) = make(&rows);
        // The window, not result_rows, limits the cards.
        picker.config.result_rows = 6;
        texts(&ctx, &mut picker);
        let appearance = Appearance::default();
        let template = picker
            .displayed
            .as_ref()
            .and_then(|displayed| displayed.snapshot.row_template().cloned())
            .unwrap();
        for rows in [1, 4, 6] {
            let placement = Placement::new(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(
                    600.0,
                    results_height(&ctx, &appearance, Some(&template), rows) + 20.0,
                ),
            ));
            let frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(placement.bounds),
                    ..Default::default()
                },
                |ui| {
                    picker.show(ui.ctx(), placement, &appearance, false);
                },
            );
            frame.drop_without_applying_deltas();
            assert_eq!(picker.visible_result_rows, rows);
        }
    }

    #[test]
    fn cards_paint_fields_host_formatted_times_and_size_the_panel_by_card() {
        let nine = (9 * 60).to_string();
        let three = (3 * 3600 + 60).to_string();
        let (ctx, mut picker) = make(&[
            ["src/t3code", nine.as_str(), "/resume", "running"],
            [
                "src/nterm",
                three.as_str(),
                "what worktrees do we have",
                "done",
            ],
        ]);
        let painted = texts(&ctx, &mut picker);
        for expected in [
            "src/t3code",
            "9 minutes ago",
            "/resume",
            "src/nterm",
            "3 hours ago",
        ] {
            assert!(
                painted.iter().any(|text| text == expected),
                "{expected:?} not painted in {painted:?}"
            );
        }
        // Cards have no column header and do not paint the CSV display text.
        assert!(!painted.iter().any(|text| text.contains("project")));
        assert!(!painted.iter().any(|text| text.contains(',')));
        let line = Appearance::default().typography.preview_row_height(&ctx);
        let card = picker.result_row_height(&ctx, &Appearance::default());
        assert!(card > 2.0 * line, "card {card} vs line {line}");
        assert_eq!(picker.visible_result_rows, 3);
    }

    #[test]
    fn matches_across_fields_are_highlighted_in_each_field() {
        let template = RowTemplate::parse("project|updated:right:nohl;title", None, |name| {
            ["project", "updated", "title"]
                .iter()
                .position(|n| *n == name)
        })
        .unwrap();
        let fields = RowFields {
            values: vec![
                "src/t3code".into(),
                "9 minutes ago".into(),
                "/resume".into(),
            ],
        };
        let positions = card_match_positions(&template, &fields, "t3 resume");
        assert_eq!(positions.get(&0), Some(&vec![4, 5]));
        assert_eq!(positions.get(&2), Some(&vec![1, 2, 3, 4, 5, 6]));
        // `nohl` slots are not highlighted.
        assert!(!positions.contains_key(&1));
        assert!(card_match_positions(&template, &fields, "").is_empty());
    }

    #[test]
    fn values_a_formatter_leaves_alone_are_shown_as_they_are() {
        let (ctx, mut picker) = make(&[["p", "sometime", "t", ""]]);
        let painted = texts(&ctx, &mut picker);
        assert!(painted.iter().any(|text| text == "sometime"));
    }

    /// A picker over `columns` with a card `template` and optional leading
    /// icon slot.
    fn make_cards(
        columns: &[&str],
        template: &str,
        leading: Option<&str>,
        rows: &[&[&str]],
    ) -> (Context, Picker<StructuredStreamingSnapshot>) {
        let ctx = Context::default();
        let schema = StructuredSchema::new(columns.iter().map(|c| c.to_string()).collect()).unwrap();
        let template = schema.row_template(template, leading).unwrap();
        let mut store = StructuredStreamingStore::new(schema)
            .with_row_template(template)
            .unwrap();
        for row in rows {
            store
                .add_record(&csv::StringRecord::from(row.to_vec()))
                .unwrap();
        }
        let source = Arc::new(SnapshotStore::new());
        source.publish(store.snapshot());
        source.complete();
        let picker = Picker::new(
            "icon-cards",
            &ctx,
            source,
            PickerConfig {
                preview_visible: false,
                result_rows: 3,
                ..Default::default()
            },
        );
        (ctx, picker)
    }

    /// Run `frames` frames and return the last frame's shapes.
    fn shapes(
        ctx: &Context,
        picker: &mut Picker<StructuredStreamingSnapshot>,
        frames: usize,
    ) -> Vec<egui::Shape> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !picker.current_results() {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut shapes = Vec::new();
        for _ in 0..frames {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    picker.show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &Appearance::default(),
                        false,
                    );
                },
            );
            frame.textures_delta.clear();
            shapes = frame.shapes.into_iter().map(|clipped| clipped.shape).collect();
        }
        shapes
    }

    /// The color of each `glyph` painted in `shapes`.
    fn glyph_colors(shapes: &[egui::Shape], glyph: &str) -> Vec<egui::Color32> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == glyph => text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.color),
                _ => None,
            })
            .collect()
    }

    fn glyph_fonts(shapes: &[egui::Shape], glyph: char) -> Vec<egui::FontFamily> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == glyph.to_string() => text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.font_id.family.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn leading_glyphs_use_their_color_or_the_text_color_and_empty_values_paint_none() {
        let (ctx, mut picker) = make_cards(
            &["name", "icon"],
            "name:title",
            Some("icon"),
            &[&["a", "glyph:●@#ff0000"], &["b", "glyph:●"], &["c", ""]],
        );
        let mut colors = glyph_colors(&shapes(&ctx, &mut picker, 1), "●");
        colors.sort_by_key(|color| color.to_array());
        let mut expected = vec![
            egui::Color32::from_rgb(255, 0, 0),
            Appearance::default().palette.text,
        ];
        expected.sort_by_key(|color| color.to_array());
        assert_eq!(colors, expected);
    }

    #[test]
    fn devicon_glyphs_draw_with_the_bundled_symbols_font() {
        let (ctx, mut picker) = make_cards(
            &["path"],
            "path:icon:devicon|path",
            None,
            &[&["src/main.rs"]],
        );
        let glyph = nfm_picker_sources::devicon::lookup("main.rs").glyph;
        // The font registers on the first frame and is used from the next.
        let families = glyph_fonts(&shapes(&ctx, &mut picker, 3), glyph);
        assert_eq!(
            families,
            vec![egui::FontFamily::Name(crate::icons::SYMBOLS_FONT_FAMILY.into())]
        );
    }

    #[test]
    fn host_references_need_a_resolver_and_resolve_off_the_ui_thread() {
        use crate::icons::IconSource;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let rows: &[&[&str]] = &[&["a", "host:dot"], &["b", "hwnd:0x10"]];
        // Without resolvers, data cannot reach anything but glyphs.
        let (ctx, mut picker) = make_cards(&["name", "icon"], "icon:icon|name", None, rows);
        assert!(glyph_colors(&shapes(&ctx, &mut picker, 2), "H").is_empty());

        let (ctx, mut picker) = make_cards(&["name", "icon"], "icon:icon|name", None, rows);
        let asked = Arc::new(AtomicUsize::new(0));
        let seen = asked.clone();
        let ui_thread = std::thread::current().id();
        picker.add_icon_resolver(Arc::new(move |reference: &str, size: u32| {
            seen.fetch_add(1, Ordering::SeqCst);
            assert_ne!(std::thread::current().id(), ui_thread);
            assert!(size > 0);
            (reference == "host:dot").then(|| IconSource::Glyph {
                text: "H".into(),
                color: Some(egui::Color32::from_rgb(1, 2, 3)),
            })
        }));
        let deadline = Instant::now() + Duration::from_secs(5);
        let fills = loop {
            let fills = glyph_colors(&shapes(&ctx, &mut picker, 1), "H");
            if !fills.is_empty() || Instant::now() > deadline {
                break fills;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(fills, vec![egui::Color32::from_rgb(1, 2, 3)]);
        // Each reference is resolved once, then cached.
        let _ = shapes(&ctx, &mut picker, 3);
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn painted_host_icons_are_drawn_each_frame() {
        use crate::icons::IconSource;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (ctx, mut picker) =
            make_cards(&["name", "state"], "name:title", Some("state"), &[&["a", "swm:running"]]);
        let painted = Arc::new(AtomicUsize::new(0));
        let count = painted.clone();
        picker.add_icon_resolver(Arc::new(move |reference: &str, _: u32| {
            let count = count.clone();
            (reference == "swm:running").then(|| IconSource::Painted {
                paint: Arc::new(move |_: &egui::Painter, rect: egui::Rect, _: f64| {
                    assert!(rect.width() > 0.0 && (rect.width() - rect.height()).abs() < 0.01);
                    count.fetch_add(1, Ordering::SeqCst);
                }),
                animated: false,
            })
        }));
        let deadline = Instant::now() + Duration::from_secs(5);
        while painted.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            let _ = shapes(&ctx, &mut picker, 1);
            std::thread::sleep(Duration::from_millis(5));
        }
        let before = painted.load(Ordering::SeqCst);
        assert!(before > 0);
        let _ = shapes(&ctx, &mut picker, 2);
        assert_eq!(painted.load(Ordering::SeqCst), before + 2);
    }

    /// The last frame's shapes and the x of each result's text, for a picker
    /// over plain `rows`.
    fn plain_rows(
        rows: &[(&str, u32)],
        setup: impl FnOnce(&mut Picker<FlatSnapshot<u32>>),
    ) -> (Vec<egui::Shape>, Vec<(String, f32)>) {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        store.publish(Arc::new(FlatSnapshot::from_items(rows.iter().copied())));
        store.complete();
        let mut picker = Picker::new(
            "row-icons",
            &ctx,
            store,
            PickerConfig {
                preview_visible: false,
                result_rows: rows.len(),
                ..Default::default()
            },
        );
        setup(&mut picker);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !picker.current_results() {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    picker.show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &Appearance::default(),
                        false,
                    );
                },
            );
            frame.textures_delta.clear();
            shapes = frame.shapes.into_iter().map(|clipped| clipped.shape).collect();
        }
        let texts = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text)
                    if rows.iter().any(|(row, _)| *row == text.galley.text()) =>
                {
                    Some((text.galley.text().to_string(), text.pos.x))
                }
                _ => None,
            })
            .collect();
        (shapes, texts)
    }

    #[test]
    fn row_icons_draw_beside_one_line_results_and_keep_text_aligned() {
        let rows = [("alpha", 1u32), ("beta", 2)];
        let (_, plain) = plain_rows(&rows, |_| {});
        let (shapes, iconed) = plain_rows(&rows, |picker| {
            picker.set_row_icon(Some(Arc::new(|item: &u32| {
                (*item == 1).then(|| "glyph:★@#010203".to_string())
            })));
        });
        assert_eq!(
            glyph_colors(&shapes, "★"),
            vec![egui::Color32::from_rgb(1, 2, 3)]
        );
        assert_eq!(plain.len(), 2);
        assert_eq!(iconed.len(), 2);
        // Both rows move right by the same column, with or without an icon.
        let shift: Vec<f32> = plain
            .iter()
            .zip(&iconed)
            .map(|((_, before), (_, after))| after - before)
            .collect();
        assert!(shift[0] > 10.0, "{shift:?}");
        assert_eq!(shift[0], shift[1]);
    }

    #[test]
    fn hovering_an_unselected_result_fills_it_without_moving_the_selection() {
        let ctx = Context::default();
        let store = Arc::new(SnapshotStore::new());
        store.publish(Arc::new(FlatSnapshot::from_items(
            [("alpha", 1u32), ("beta", 2), ("gamma", 3)],
        )));
        store.complete();
        let mut picker = Picker::new(
            "hover",
            &ctx,
            store,
            PickerConfig {
                preview_visible: false,
                result_rows: 3,
                ..Default::default()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !picker.current_results() {
            picker.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let hover = Appearance::default().palette.hover_background();
        let mut frame = |events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    picker.show(
                        ui.ctx(),
                        Placement::new(ui.ctx().content_rect()),
                        &Appearance::default(),
                        false,
                    );
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .map(|clipped| clipped.shape)
                .collect::<Vec<_>>()
        };
        let text_pos = |shapes: &[egui::Shape], wanted: &str| {
            shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == wanted => {
                        Some(text.pos + egui::vec2(2.0, 4.0))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let hover_fills = |shapes: &[egui::Shape]| {
            shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect) if rect.fill == hover => Some(rect.rect),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        frame(vec![]);
        let shapes = frame(vec![]);
        assert!(hover_fills(&shapes).is_empty());
        let beta = text_pos(&shapes, "beta");
        let alpha = text_pos(&shapes, "alpha");

        frame(vec![egui::Event::PointerMoved(beta)]);
        let shapes = frame(vec![]);
        let fills = hover_fills(&shapes);
        assert_eq!(fills.len(), 1, "{fills:?}");
        assert!(fills[0].contains(beta));

        // The selected row keeps its own fill.
        frame(vec![egui::Event::PointerMoved(alpha)]);
        assert!(hover_fills(&frame(vec![])).is_empty());

        frame(vec![egui::Event::PointerGone]);
        assert!(hover_fills(&frame(vec![])).is_empty());
        assert_eq!(picker.selected, 0);
    }
}

#[cfg(test)]
mod fed_tests {
    use super::*;
    use crate::fed::{Asked, FED_ROWS, Feed, Found, Page, Row, Rows};
    use std::sync::Mutex;

    type Asks = Arc<Mutex<Vec<Asked>>>;

    fn make(query: &str) -> (Context, Asks, Picker<Rows>, Feed<Rows>) {
        let ctx = Context::default();
        let asks = Asks::default();
        let said = asks.clone();
        let config = PickerConfig { initial_query: query.to_owned(), ..Default::default() };
        let (picker, feed) =
            Picker::new_fed("fed", &ctx, config, move |asked| said.lock().unwrap().push(asked));
        (ctx, asks, picker, feed)
    }
    /// As `make`, to start on the row `row` of its source.
    fn starting(query: &str, row: usize) -> (Context, Asks, Picker<Rows>, Feed<Rows>) {
        let ctx = Context::default();
        let asks = Asks::default();
        let said = asks.clone();
        let config =
            PickerConfig { initial_query: query.to_owned(), initial_row: Some(row), ..Default::default() };
        let (picker, feed) =
            Picker::new_fed(("fed-starting", row), &ctx, config, move |asked| said.lock().unwrap().push(asked));
        (ctx, asks, picker, feed)
    }
    fn page(rows: &[(usize, &str)]) -> Page {
        Page {
            version: 1,
            rows: rows
                .iter()
                .map(|(index, text)| Row { index: *index, text: (*text).to_owned(), fields: None })
                .collect(),
            ..Default::default()
        }
    }
    /// What was found for `asked`: `rows`, of a source that is only added to.
    fn found(asked: &Asked, page: Page, matched: usize, total: usize, done: bool) -> Found<Rows> {
        let (rows, results) = page.into_rows();
        Found {
            revision: asked.revision,
            query: asked.query.clone(),
            source: Arc::new(rows),
            epoch: 1,
            append_only: true,
            results,
            matched,
            total,
            skipped: 0,
            done,
        }
    }
    fn last(asks: &Asks) -> Asked {
        asks.lock().unwrap().last().unwrap().clone()
    }
    fn painted(ctx: &Context, picker: &mut Picker<Rows>) -> String {
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            picker.show(
                ui.ctx(),
                crate::Placement::new(ui.ctx().content_rect()),
                &crate::Appearance::default(),
                false,
            );
        });
        frame.textures_delta.clear();
        format!("{:?}", frame.shapes)
    }

    #[test]
    fn it_asks_for_the_query_it_starts_with_and_for_each_one_after() {
        let (_, asks, mut picker, _feed) = make("ab");
        assert_eq!(
            *asks.lock().unwrap(),
            [Asked { revision: 0, query: "ab".into(), rows: FED_ROWS }]
        );
        picker.set_query("abc");
        picker.set_query("abc");
        picker.set_query("abcd");
        let asked = asks.lock().unwrap().clone();
        assert_eq!(asked.len(), 3, "the same query is not asked for again");
        assert_eq!(asked[1], Asked { revision: 1, query: "abc".into(), rows: FED_ROWS });
        assert_eq!(asked[2], Asked { revision: 2, query: "abcd".into(), rows: FED_ROWS });
    }

    #[test]
    fn rows_it_is_given_are_shown_and_can_be_selected() {
        let (ctx, asks, mut picker, feed) = make("");
        assert!(picker.selection().is_none());
        let mut given = page(&[(40, "alpha.rs"), (7, "beta.rs")]);
        given.header = Some("Name of file".into());
        feed.found(found(&last(&asks), given, 2, 9, true));
        picker.poll();
        let selection = picker.selection().unwrap();
        assert_eq!((selection.item, selection.index, selection.text.as_str()), (40, 40, "alpha.rs"));
        picker.move_selection(1);
        assert_eq!(picker.selection().unwrap().item, 7);
        let painted = painted(&ctx, &mut picker);
        for shown in ["alpha.rs", "beta.rs", "Name of file", "2/9"] {
            assert!(painted.contains(shown), "{shown} is not painted");
        }
    }

    #[test]
    fn it_starts_on_the_row_it_is_told_to_once_that_row_is_found() {
        let ctx = Context::default();
        let asks = Asks::default();
        let said = asks.clone();
        let config = PickerConfig { initial_row: Some(7), ..Default::default() };
        let (mut picker, feed) =
            Picker::<Rows>::new_fed("fed-start", &ctx, config, move |asked| said.lock().unwrap().push(asked));
        let asked = last(&asks);
        // Not among the first found, of a source with more to come.
        feed.found(found(&asked, page(&[(40, "alpha.rs"), (3, "gamma.rs")]), 2, 9, false));
        picker.poll();
        assert_eq!((picker.selected, picker.selection().unwrap().item), (0, 40));
        // Found: by its number, wherever it is in the list.
        let rows = [(40, "alpha.rs"), (3, "gamma.rs"), (7, "beta.rs")];
        feed.found(found(&asked, page(&rows), 3, 9, false));
        picker.poll();
        assert_eq!((picker.selected, picker.selection().unwrap().item), (2, 7));
        // Once: the selection then stays where it is in the list.
        feed.found(found(&asked, page(&[(9, "nine"), (40, "alpha.rs"), (3, "gamma.rs"), (7, "beta.rs")]), 4, 9, true));
        picker.poll();
        assert_eq!((picker.selected, picker.selection().unwrap().item), (2, 3));

        // A row moved to before it is found is where the selection stays,
        let (_, asks, mut picker, feed) = starting("", 7);
        let asked = last(&asks);
        feed.found(found(&asked, page(&[(40, "alpha.rs"), (3, "gamma.rs")]), 2, 9, false));
        picker.poll();
        picker.move_selection(1);
        feed.found(found(&asked, page(&rows), 3, 9, true));
        picker.poll();
        assert_eq!(picker.selection().unwrap().item, 3);
        // and another query starts on its first row.
        let (_, asks, mut picker, feed) = starting("", 7);
        picker.set_query("a");
        feed.found(found(&last(&asks), page(&rows), 3, 9, true));
        picker.poll();
        assert_eq!(picker.selection().unwrap().item, 40);
        // A row there is not leaves it on the first.
        let (_, asks, mut picker, feed) = starting("", 99);
        feed.found(found(&last(&asks), page(&rows), 3, 9, true));
        picker.poll();
        assert_eq!((picker.selection().unwrap().item, picker.start), (40, None));
    }

    #[test]
    fn a_row_started_on_far_down_the_list_is_shown_with_the_rows_before_it() {
        let (ctx, asks, mut picker, feed) = starting("", 28);
        let names: Vec<String> = (0..30).map(|row| format!("row-{row:02}.rs")).collect();
        let rows: Vec<(usize, &str)> = names.iter().map(|name| name.as_str()).enumerate().collect();
        feed.found(found(&last(&asks), page(&rows), 30, 30, true));
        let painted = painted(&ctx, &mut picker);
        assert_eq!(picker.selection().unwrap().item, 28);
        // No line of the list is left empty after the last row.
        let slots = picker.visible_result_rows;
        assert!(slots > 2 && slots < 30, "{slots} lines");
        let top = picker.visible_top;
        assert!(top + slots <= 30 && top + slots > 28, "from line {top}");
        assert!(painted.contains("row-28.rs") && painted.contains(&format!("row-{top:02}.rs")));
    }

    #[test]
    fn rows_for_a_query_it_no_longer_has_are_not_shown_or_accepted() {
        let (_, asks, mut picker, feed) = make("");
        let first = last(&asks);
        feed.found(found(&first, page(&[(1, "one")]), 1, 1, true));
        picker.poll();
        picker.set_query("t");
        // The rows there were stay painted, and none can be accepted.
        assert!(picker.selection().is_none());
        assert_eq!(picker.displayed.as_ref().unwrap().output.results.len(), 1);
        // An answer to the first query comes late.
        feed.found(found(&first, page(&[(1, "one"), (2, "two")]), 2, 2, true));
        picker.poll();
        assert!(picker.selection().is_none());
        assert_eq!(picker.displayed.as_ref().unwrap().output.results.len(), 1);
        feed.found(found(&last(&asks), page(&[(2, "two")]), 1, 2, true));
        picker.poll();
        assert_eq!(picker.selection().unwrap().item, 2);
    }

    #[test]
    fn the_selection_stays_where_it_is_in_the_list_while_more_is_found_for_the_same_query() {
        let (_, asks, mut picker, feed) = make("");
        let asked = last(&asks);
        feed.found(found(&asked, page(&[(1, "one"), (2, "two")]), 2, 2, false));
        picker.poll();
        picker.move_selection(1);
        assert_eq!(picker.selection().unwrap().item, 2);
        // A better row is found: the selection is still the second row,
        // which is now another.
        feed.found(found(&asked, page(&[(9, "nine"), (1, "one"), (2, "two")]), 3, 3, false));
        picker.poll();
        assert_eq!((picker.selected, picker.selection().unwrap().item), (1, 1));
        // So it is when the source started again,
        picker.move_selection(1);
        let mut again = found(&asked, page(&[(9, "nine"), (1, "one"), (2, "two")]), 3, 3, false);
        again.epoch = 2;
        feed.found(again);
        picker.poll();
        assert_eq!((picker.selected, picker.selection().unwrap().item), (2, 2));
        // and at most on the last row when there come to be fewer.
        let mut fewer = found(&asked, page(&[(9, "nine")]), 1, 1, true);
        fewer.epoch = 3;
        feed.found(fewer);
        picker.poll();
        assert_eq!((picker.selected, picker.selection().unwrap().item), (0, 9));
    }

    #[test]
    fn it_is_busy_until_the_source_is_done_and_counts_what_was_left_out() {
        let (ctx, asks, mut picker, feed) = make("");
        assert!(picker.busy());
        let asked = last(&asks);
        feed.found(found(&asked, page(&[(1, "one")]), 1, 1, false));
        picker.poll();
        assert!(picker.busy());
        let mut done = found(&asked, page(&[(1, "one")]), 1, 1, true);
        done.skipped = 3;
        feed.found(done);
        picker.poll();
        assert!(!picker.busy());
        assert!(painted(&ctx, &mut picker).contains("3 skipped"));
    }

    #[test]
    fn a_row_shows_its_matches_with_what_the_page_says_it_was_matched_against() {
        let (_, asks, mut picker, feed) = make("name /:kind==file");
        let mut given = page(&[(1, "filename")]);
        given.matched_against = "name".into();
        feed.found(found(&last(&asks), given, 1, 1, true));
        picker.poll();
        let displayed = picker.displayed.as_ref().unwrap();
        let against = displayed.snapshot.effective_query(1, &displayed.query).unwrap();
        assert_eq!(against, "name");
        assert_eq!(
            nfm_search_core::search::resolve_match_positions(&against, "filename"),
            [4, 5, 6, 7]
        );
    }

    #[test]
    fn a_page_with_a_template_is_shown_as_cards() {
        let (_, asks, mut picker, feed) = make("");
        let template =
            nfm_search_core::row::RowTemplate::parse("0|1", None, |name| name.parse().ok());
        let mut given = page(&[(5, "main.rs src")]);
        given.rows[0].fields = Some(vec!["main.rs".into(), "src".into()]);
        given.template = Some(template.expect("the template is read"));
        feed.found(found(&last(&asks), given, 1, 1, true));
        picker.poll();
        let displayed = picker.displayed.as_ref().unwrap();
        assert!(displayed.snapshot.row_template().is_some());
        assert_eq!(displayed.snapshot.row_fields(5).unwrap().values, ["main.rs", "src"]);
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;
    use nfm_picker_sources::structured::{StructuredSchema, StructuredStreamingStore};
    use nfm_search_core::snapshot_store::SnapshotStore;
    use std::time::{Duration, Instant};

    fn title(text: &str) -> Line {
        Line::Title(text.into())
    }

    #[test]
    fn a_title_is_a_line_of_the_list_over_its_rows() {
        use Line::{Blank, Row};
        // The group of each result, and its title.
        let groups = [0, 0, 1, 1, 1];
        let titles = |bottom| {
            group_titles(5, bottom, |result| Some(groups[result]), |result| {
                Some(format!("g{}", groups[result]))
            })
        };
        // With the query at the top, a group's title is before its first row.
        let top = titles(false);
        assert_eq!(top, [(0, "g0".to_owned()), (2, "g1".to_owned())]);
        assert_eq!(
            screen_lines(5, 0, 7, false, &top),
            [title("g0"), Row(0), Row(1), title("g1"), Row(2), Row(3), Row(4)]
        );
        // The list scrolls a line at a time, titles and rows alike: a title
        // can be on the last line, its rows past it, or gone up past the top.
        assert_eq!(screen_lines(5, 0, 4, false, &top), [title("g0"), Row(0), Row(1), title("g1")]);
        assert_eq!(screen_lines(5, 3, 3, false, &top), [title("g1"), Row(2), Row(3)]);
        assert_eq!(screen_lines(5, 4, 3, false, &top), [Row(2), Row(3), Row(4)]);
        assert_eq!(screen_lines(5, 5, 3, false, &top), [Row(3), Row(4), Blank]);
        // The line each row is on, and which are titles.
        assert_eq!([0, 2, 4].map(|result| line_of(result, &top)), [1, 4, 6]);
        assert_eq!((0..7).map(|line| is_title(line, &top)).collect::<Vec<_>>(), [
            true, false, false, true, false, false, false
        ]);
        // With the query at the bottom, rows go up from it, and a group's
        // title is over its last row, after it going up.
        let bottom = titles(true);
        assert_eq!(bottom, [(2, "g0".to_owned()), (5, "g1".to_owned())]);
        assert_eq!(
            screen_lines(5, 0, 7, true, &bottom),
            [title("g1"), Row(4), Row(3), Row(2), title("g0"), Row(1), Row(0)]
        );
        assert_eq!(screen_lines(5, 0, 4, true, &bottom), [Row(2), title("g0"), Row(1), Row(0)]);
        assert_eq!(screen_lines(5, 3, 3, true, &bottom), [Row(4), Row(3), Row(2)]);
        assert_eq!(screen_lines(5, 4, 3, true, &bottom), [title("g1"), Row(4), Row(3)]);
        assert_eq!([1, 2, 4].map(|result| line_of(result, &bottom)), [1, 3, 5]);
        // Rows of no group, or of one with no title, have none.
        let none = group_titles(2, false, |_| None::<u32>, |_| Some("none".into()));
        assert_eq!(none, []);
        assert_eq!(screen_lines(2, 0, 3, false, &none), [Row(0), Row(1), Blank]);
        let untitled = group_titles(3, false, |result| [Some(0), Some(0), Some(1)][result], |result| {
            (result == 2).then(|| "g1".to_owned())
        });
        assert_eq!(untitled, [(2, "g1".to_owned())]);
        // Rows of no group after a group's are not of it.
        let then_none =
            group_titles(3, true, |result| [Some(0), Some(0), None][result], |_| Some("g0".into()));
        assert_eq!(then_none, [(2, "g0".to_owned())]);
    }

    /// A table with a column of names, each row in the group given.
    fn table(
        rows: &[(&str, u32)],
        titles: &[&str],
    ) -> Arc<SnapshotStore<StructuredStreamingSnapshot>> {
        let schema = StructuredSchema::new(vec!["Name".into()]).unwrap();
        let mut table = StructuredStreamingStore::new(schema);
        table.set_group_titles(titles.iter().map(|title| title.to_string()).collect());
        for (name, group) in rows {
            let record = csv::StringRecord::from(vec![*name]);
            table.add_record_in_group(&record, *group).unwrap();
        }
        let store = Arc::new(SnapshotStore::new());
        store.publish(table.snapshot());
        store.complete();
        store
    }

    fn draw(ctx: &Context, picker: &mut Picker<StructuredStreamingSnapshot>) {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let input = egui::RawInput {
            screen_rect: Some(bounds),
            ..Default::default()
        };
        let frame = ctx.run_ui(input, |ui| {
            picker.show(ui.ctx(), Placement::new(bounds), &Appearance::default(), false);
        });
        frame.drop_without_applying_deltas();
    }

    /// Draw until the rows found for what is typed are shown.
    fn shown(ctx: &Context, picker: &mut Picker<StructuredStreamingSnapshot>, rows: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            picker.poll();
            draw(ctx, picker);
            let query = picker.query.clone();
            let displayed = picker.displayed.as_ref();
            if displayed
                .is_some_and(|d| d.query == query && d.done && d.output.results.len() == rows)
            {
                return;
            }
            assert!(Instant::now() < deadline, "rows were not found");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// What the lines on screen say, the selected row marked.
    fn lines(picker: &Picker<StructuredStreamingSnapshot>) -> Vec<String> {
        let displayed = picker.displayed.as_ref().unwrap();
        let text = |index: usize| {
            let result = &displayed.output.results[index];
            let text = displayed.snapshot.row_text(result.node_index, "").unwrap_or_default();
            let mark = if index == picker.selected { ">" } else { " " };
            format!("{mark}{}", text.trim())
        };
        picker
            .screen_lines()
            .into_iter()
            .map(|line| match line {
                Line::Title(title) => format!("# {title}"),
                Line::Row(index) => text(index),
                Line::Blank => String::new(),
            })
            .collect()
    }

    #[test]
    fn groups_of_several_sources_have_titles_and_the_selection_steps_over_them() {
        let ctx = Context::default();
        // Out of order: the search puts each group's rows together.
        let rows = table(
            &[("beta", 1), ("alpha", 0), ("gamma", 1), ("ant", 0)],
            &["First", "Second"],
        );
        let more = table(&[("delta", 0)], &["Third"]);
        let members: Vec<crate::Member<StructuredStreamingSnapshot>> = vec![rows, more];
        let config = PickerConfig {
            result_rows: 5,
            preview_visible: false,
            layout: Layout::QueryTop,
            ..Default::default()
        };
        let mut picker = Picker::new_union("groups", &ctx, members, config);
        shown(&ctx, &mut picker, 5);
        assert_eq!(picker.visible_result_rows, 5);
        assert_eq!(lines(&picker), ["# First", ">alpha", " ant", "# Second", " beta"]);

        // Down goes from row to row; the list moves as little as keeps the
        // selected row on screen, titles being lines like the rows.
        picker.move_selection(2);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), ["# First", " alpha", " ant", "# Second", ">beta"]);
        picker.move_selection(1);
        draw(&ctx, &mut picker);
        // One line up: the first group's title has gone, its rows not yet.
        assert_eq!(lines(&picker), [" alpha", " ant", "# Second", " beta", ">gamma"]);
        picker.move_selection(1);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), ["# Second", " beta", " gamma", "# Third", ">delta"]);
        // Back up, the list moves only when the selection reaches the top.
        picker.move_selection(-2);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), ["# Second", ">beta", " gamma", "# Third", " delta"]);
        picker.move_selection(-1);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), [">ant", "# Second", " beta", " gamma", "# Third"]);
        // The first row of a group brings its title, over it, with it.
        picker.move_selection(-1);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), ["# First", ">alpha", " ant", "# Second", " beta"]);

        // A group none of whose rows match has no title.
        picker.set_query("an");
        shown(&ctx, &mut picker, 1);
        assert_eq!(lines(&picker), ["# First", ">ant", "", "", ""]);
        picker.set_query("del");
        shown(&ctx, &mut picker, 1);
        assert_eq!(lines(&picker), ["# Third", ">delta", "", "", ""]);
    }

    #[test]
    fn a_list_with_room_for_one_line_has_no_titles() {
        let ctx = Context::default();
        let rows = table(&[("alpha", 0), ("beta", 1)], &["First", "Second"]);
        let config = PickerConfig {
            result_rows: 1,
            preview_visible: false,
            ..Default::default()
        };
        let mut picker = Picker::new("one", &ctx, rows, config);
        shown(&ctx, &mut picker, 2);
        assert_eq!(lines(&picker), [">alpha"]);
        picker.move_selection(1);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), [">beta"]);
    }

    #[test]
    fn with_the_query_at_the_bottom_titles_are_over_their_rows() {
        let ctx = Context::default();
        let rows = table(
            &[("alpha", 0), ("ant", 0), ("beta", 1), ("bat", 1), ("bee", 1)],
            &["First", "Second"],
        );
        let config = PickerConfig {
            result_rows: 5,
            preview_visible: false,
            layout: Layout::QueryBottom,
            ..Default::default()
        };
        let mut picker = Picker::new("bottom", &ctx, rows, config);
        shown(&ctx, &mut picker, 5);
        // The second group goes on past the top, and so does its title, over
        // its last row.
        assert_eq!(lines(&picker), [" bat", " beta", "# First", " ant", ">alpha"]);
        picker.move_selection(3);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), [">bat", " beta", "# First", " ant", " alpha"]);
        // At the last row, its title comes into view over it, and the list
        // moves those two lines and no more.
        picker.move_selection(1);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), ["# Second", ">bee", " bat", " beta", "# First"]);
        // Back down, the list moves only when the selection reaches the
        // bottom, a line at a time.
        picker.move_selection(-2);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), ["# Second", " bee", " bat", ">beta", "# First"]);
        picker.move_selection(-1);
        draw(&ctx, &mut picker);
        assert_eq!(lines(&picker), [" bee", " bat", " beta", "# First", ">ant"]);
    }
}
