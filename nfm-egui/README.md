# NFM embedded egui control

Preview selections preserve syntax and ANSI foreground colors and use the warm
gray Gruvbox `bg3` (`#665c54`) `Appearance.palette.preview_selection_background` fill. This is separate
from picker-row `selection_background`/`selection_text` styling. Copy cursors,
active search matches, and yank feedback retain their contrasting overlays.

See [API.md](API.md) for the public API reference, host contracts, and preview lifecycle.
See [Using copy mode](docs/copy-mode/README.md) for preview controls, keybindings, configuration, and host integration.

`nfm-egui` is the shared picker UI for the terminal and SimpleWindowManager.
It owns picker state and widgets, not a native window, event loop, OpenGL context,
clipboard, application actions, or the terminal itself.

The default layout preserves the terminal's bottom query, with rank zero directly
above it and previews above the results. `Layout::QueryTop` provides a top query
and ascending results. The panel uses seven fixed slots by default, rounded
corners, an accent selection marker, Ghostty separators, and a frameless `>`
query/count row. There is no separate title, status, or loading-text row. Bounds and DPI can change each
frame; previews shrink or disappear before consuming the query's available space.

## Embedding in an existing egui host

The host uses the same egui version as this crate (currently 0.36.2), owns the
context, and calls `Picker::show` inside its existing frame. It handles returned
selection and clipboard events. Use a distinct ID for each simultaneous picker.

```rust
use std::sync::Arc;
use nfm_egui::{egui, Appearance, Picker, PickerConfig, PickerEvent, Placement};
use nfm_search_core::{snapshot_store::SnapshotStore, store::FlatSnapshot};

let ctx = egui::Context::default();
let source = Arc::new(SnapshotStore::new());
source.publish(Arc::new(FlatSnapshot::from_items([
    ("First window", 101_u64),
    ("Second window", 202_u64),
])));
source.complete();
let mut picker = Picker::new("windows", &ctx, source, PickerConfig::default());
let appearance = Appearance::default();

// Inside the host frame. Reuse this context and picker on subsequent frames.
let frame = ctx.run_ui(egui::RawInput::default(), |ui| {
    let ctx = ui.ctx();
    let output = picker.show(ctx, Placement::new(ctx.content_rect()), &appearance, false);
    match output.event {
        Some(PickerEvent::Accepted(selection)) => {
            // Host focuses the window identified by selection.item.
            assert!(selection.item == 101 || selection.item == 202);
        }
        Some(PickerEvent::Cancelled)
        | Some(PickerEvent::CustomAction { .. })
        | Some(PickerEvent::Answered { .. })
        | None => {}
    }
});
// A real host paints this output with its existing egui renderer.
frame.drop_without_applying_deltas();
```

The picker reports acceptance and cancellation and stays as it is: ending it is
the host's. Drop it, or call `close` to stop its workers and keep it around
drawing nothing. Handle events inside the UI callback: egui may run multiple
passes, and an event is emitted once.

Ctrl+C copies the selected row and says so over the results, with no event:
the row's text, or what the host gives for the row with `set_copy_text`, such
as the whole path of a file shown by its name. A row it gives `None` for is not
copied.

A host that shows one picker on top of another keeps them in a `PageStack` and
answers each event with an `Outcome`: `Stay`, `Back` to the page beneath as it
was left, `Close`, or `Push` a page on top. `PageStack::apply` does it and hands
back the pages that left.

A page that only asks for a line of text is a `Prompt`: one row, with the same
look and placement as a picker. It reports `PromptEvent::Submitted` with the
text on Enter and `Cancelled` on Escape, stays as it is like a picker, and
shows a message beneath the text with `set_error`. `Prompt::height` is what it
takes now, for a host that sizes a window to it.

A page that shows text as it is produced is an `Output`. The host makes an
`OutputWriter`, gives a clone to whatever produces the text, and that calls
`publish` with each new version of the document and `finish` at the end. The
page follows the end until the reader moves away from it, is read with the
preview's keys (move, search, select, copy), and reports only
`OutputEvent::Cancelled`. Dropping the page closes the writer; a producer
learns of it with `on_close` or `is_closed` and stops. The `nfm-output` crate
is such a producer: `nfm_output::run(spec, writer, format)` runs a program and
publishes what it prints, as a terminal shows it or laid out as markdown (the
`nfm-markdown` crate). With `OutputConfig::from_start` the page is read as a
document is, from its start, and a host that shows it in a pane of its own
draws it there, with no frame, with `Output::keys_in` and `Output::paint_in`.

The host also handles input routing, IME, platform output, repaint wakeups and
buffer presentation. The context's repaint callback wakes the host on background
search/preview updates; `PickerOutput` reports busy state and keyboard ownership.

## Sources and lifetime

Any existing `ItemsSource + Send + Sync` snapshot with a `Send` item payload and
`SearchSnapshotProvider` can be used, including `SnapshotStore`, structured
streaming snapshots, and filesystem stores. A provider can be a concrete type
or an `Arc<dyn SearchSnapshotProvider<S>>`. The control uses the shared NFM search
incremental `FuzzySearchSession` and its `SearchSortMode`; effective queries, display text
and completions are respected.

Publish an empty snapshot for an empty completed source. Snapshots are immutable
once published and must have different versions when contents or indices change.
Scanning/search cancellation belongs to the host's source adapter; closing the
control cancels its own search and preview work, not another consumer's scanner.

Search results pin the exact snapshot searched, rather than resolving indices
against whatever snapshot the provider publishes next. `Selection` contains an
owned item, text, source index/version, and an owned snapshot reference. Preview
requests and accepted events retain that reference. A host adapter can call
`selection.source_snapshot::<MySnapshot>()` to retrieve the exact typed `Arc`.
Release events after handling them to release the snapshot.

For Ghostty, publish scrollback candidates and range payloads through this store
boundary. The snapshot adapter owns the frozen terminal data/handle. A preview
provider reads styled rows from the request's retained snapshot, and Ghostty
interprets accepted range payloads. NFM does not call terminal application FFI or
hold a borrowed terminal host pointer. Avoid reference cycles: snapshots should
not own the picker that retains them.

Query changes invalidate acceptance immediately; late search results are ignored.
Previously presented rows remain visible and use the query that produced them
until a current update arrives. The query row displays pending/streaming status.
Search/preview mailboxes coalesce updates instead of accumulating them. Search
uses the same incremental session as Ghostty. For append-only streams, construct
`SnapshotStore::new_append_only()` (or implement the provider's `is_append_only`
contract): every publication must preserve existing indices, searchable text and
payloads. This searches only appended candidates and retains the selected item
and its preview across unrelated source publications. Query extensions can use
the search engine's match cache. Keep `SnapshotStore::new()` for sources that
replace or reorder their items; those updates are fully searched safely.

## Previews

Install an `Arc<dyn PreviewProvider<Item>>` using `set_preview_provider`.
Closures implement the trait too. Requests contain the owned selection, viewport
columns/rows, document scroll offset, and default foreground/background colors.
Return `Preview::Text`, `Preview::Grid`, `Preview::Image` or `Preview::Empty`,
or return an error string for presentation. Grid cells support Unicode
graphemes, backgrounds, bold/italic, underline, strike, inverse, invisible and
faint attributes. The worker lays `Preview::Text` out as a `StyledDocument`
(`StyledDocument::from_text`; escape sequences stay literal): lines scroll
sideways rather than wrap, up to 4096 cells, scrolling pages the laid-out
document without calling the provider, and copy mode, search and line numbers
treat it like any other document. Other re-requests for the same item, such as
query edits, resizes or theme changes, run the provider again, so it should be
cheap. Its copy-mode search runs within the
frame. Return styled content as a `Grid` page of a document, as
`DocumentPreviewProvider` and `BytePreviewProvider` do.

A single preview worker processes the latest pending request. New selection,
viewport, appearance or scrolling requests cancel the previous generation and
ignore its late result. Previously presented preview content and its scroll
position remain visible until the replacement is ready. Its viewport reserves
the same row count when empty or loading. First presentation waits for initial
content for at most 100 ms, and sizing changes resolve before presentation.
The provider must check `Cancellation` during long work.
If it launches a process, it owns cancellation, output limits, and process cleanup.
Workers retain only owned data. Closing or dropping a control cancels them without
joining on the UI thread; a provider that ignores cancellation can continue until
its work returns, retaining its owned snapshot safely.

Use `preview::parse_ansi(bytes, &request)` for command/ANSI
previews. Parsing is pure Rust (`vte` plus the line model in `src/ansi.rs`);
`StyledDocument::from_ansi` exposes the same parser for document previews. Raw ANSI is not interpreted
by `Preview::Text`. Native window thumbnails and application-specific preview
content are supplied by host adapters, not a second NFM-owned popup window.

## Card rows and icons

A source that returns a `RowTemplate` from `ItemsSource::row_template` (and
`RowFields` per item) is drawn as multi-line cards; the structured CSV store
builds one with `StructuredSchema::row_template`. Icon slots hold references
(`nfm_search_core::icon::IconRef`): `glyph:TEXT[@COLOR]` or a bare 1–2
character glyph. Glyphs are drawn with the bundled Symbols Nerd Font
(MIT, about 2.5 MB; turn off the default `symbols-font` feature to leave it
out, and glyphs then use the normal font).

Any other `SCHEME:REST` reference paints nothing unless the host installs an
`icons::IconResolver` with `Picker::add_icon_resolver`. Resolvers run on a
worker thread and return a glyph, a `ColorImage`, or a `Painted`
closure drawn each frame (set `animated` to keep repainting). Results are
cached per reference and size. Install resolvers only for references the host
builds itself; data that reaches a resolver chooses what it reads.
Images are drawn at their own pixel size when they fit, on whole pixels, so
resolvers should return them at the requested `size_px`.

One-line results can show an icon too: `Picker::set_row_icon` takes a function
from an item to a reference, and items that return `None` keep an empty column
so text stays aligned. Build the reference in host code from the item, not
from its text.

## Appearance and placement

Pass `Appearance` each frame. It contains an instance palette and normal/bold
font IDs, logical cell width, and row height. Colors do not come from global
terminal state. Hosts can use distinct themes for distinct controls.

Rows of previews and output pages are as tall as a picker's, the font's height and
some padding, unless `Typography::page_row_height` says how tall they are. A
terminal gives its own cell here, so a page has its rows. `PreviewRequest::cell`
tells a provider the cell a preview is drawn in.

Copy exported font bytes and face indices into `FontFace`, register them into the
host's existing `FontDefinitions`, then call `Context::set_fonts`. Registration
adds a family without removing existing host fonts. Do this when fonts change,
not every frame. Choose font IDs/sizes and provide cell metrics; `with_cell_metrics`
converts physical cell sizes into logical points using the current DPI.

`Placement` fills the supplied bounds horizontally by default; an explicit width
can constrain it. It takes logical bounds, width, margin, top/center/bottom/cursor placement,
and an optional logical anchor point. For terminal cursor placement, pass the
point just below the cursor cell. Update bounds, anchor and physical-to-logical
metrics whenever the host resizes or moves across monitors. The UI clips to the
provided bounds. Extremely small bounds still require enough room for an input.

## Pages drawn by the host

A host that draws cells and images of its own, as a terminal does, can draw
previews and output pages with them: implement `PagePainter` and give one
to `Picker::set_page_painter` or `Output::set_page_painter`. Each picker and page
needs its own. `paint` gets a `GridPage` and returns the shape that draws it, such
as a paint callback. npicker draws nothing beside it. A page is its cells, with
everything marked in them, and its `marks`: figures, the lines under headings and
all else that is not of cells, as rectangles in pixels of a color or a `Picture`,
in the order they are drawn, between what is behind the cells and their text. A
picture's preview is a page with no cells and one mark.

Only a host draws figures and the lines under headings. Without one, and in a
page that it leaves, a figure's rows have its description. So a program with no such
host lays its documents out without them: `nfm_markdown::Theme::figures` and
`heading_line` are `None` unless it says otherwise.

A picture has a number of its own and never changes, so keep what was made of it
by that. Call `Picture::refuse` for one that cannot be shown: the next page has
the figure's description in its rows in place of it, or why you refused it. The
pixels of figures out of view are kept, up to 128 MiB of them for the process, and
then those looked at longest ago are let go of and drawn again when they are next
in view. What a page that you hold has stays.

`paint` is asked every pass, so keep the shape of a page that is as it was. A
host that draws on another thread returns the shape of the last page it finished,
and asks for a repaint when the next is ready. `None` leaves the page
to be drawn with egui's text. Rows drawn larger than the text are not larger in
a host's drawing: leave the scales and the room under headings out of the theme.

## Host-owned OpenGL

Hosts with an existing egui painter should reuse it. Do not create a second font
atlas or painter for this control.

Enable `opengl` for `renderer::Renderer` when the host needs an egui painter:

1. Create/make current the host GL context and pass its `Arc<glow::Context>` to
   `Renderer::new`. Keep the context alive through renderer destruction.
2. Run the host egui frame with physical size and pixels-per-point input.
3. Bind the host target framebuffer, then call `Renderer::render` with the full
   framebuffer size in pixels and the complete frame output. Consume every
   texture delta, including frames where the picker is closed.
4. Handle the frame's platform output and viewport commands in the host, then
   swap/present using the host's window integration.
5. Call `Renderer::destroy` exactly once with the context current before context
   destruction. The wrapper does not create or make current a context.

Rendering paints into the currently bound framebuffer without clearing or
swapping. egui_glow changes viewport, scissor, blend, buffers, texture bindings
and program state. Render it last or reestablish the host's GL state afterward.
Graphics resources can be recreated without recreating picker/search state.

## Keyboard and mouse

- Enter accepts; Escape cancels; double-click accepts a result.
- Up/Down navigate in visual order; Ctrl+N advances search rank.
- PageUp/PageDown move a result page; Ctrl+Home/End select first/last search rank.
- Ctrl+C copies the selected candidate: its text, or what `set_copy_text` gives.
- Ctrl+P (as in Ghostty) or Ctrl+Space toggles the preview; Ctrl+PageUp/PageDown scroll its document by a page and Ctrl+Up/Down by a line.
- Ctrl+Shift+F toggles full-pane placement for all pickers, retaining
  the query and result selection. Toggle again to restore the host placement;
  a picker configured as FullPane temporarily switches to Center. Preview copy
  mode resets so the provider can rewrap and recenter. Custom picker bindings
  take precedence over this default shortcut.
  With the preview hidden, FullPane uses the remaining height for result rows;
  showing the preview restores the configured result count.
  Native window hosts can read `picker.effective_position(configured_position)`
  after `show` to resize their window when the placement changes. The host owns
  monitor/work-area bounds and restores its popup geometry when FullPane ends.
- Ctrl+Shift+L shows or hides preview line numbers.
- Ctrl+Shift+/ opens the command palette (see Commands below).
- Ctrl+Enter opens the actions list: the commands for the selected result.
- Tab applies the first source completion at the query caret. The query displays
  no additional completion row, matching the Ghostty panel. Hosts can also use `completions` and `apply_completion`.

### Commands

Every picker shortcut above except Enter, Escape, Tab, result navigation and
query editing runs a `PickerAction` command, and so can be rebound, removed,
run from the command palette, or run by the host:

| Command | Default keys |
|---|---|
| `ToggleCommandPalette` | Ctrl+Shift+/ (or Ctrl+Shift+?) |
| `ToggleActions` | Ctrl+Enter |
| `TogglePreview` | Ctrl+P, Ctrl+Space |
| `TogglePreviewFocus` | Ctrl+W |
| `QuickSelect` | Alt+Space |
| `CopySelection` | Ctrl+C |
| `CopyPreviewDocument` | Ctrl+Shift+C (in copy mode) |
| `ScrollPreviewPageUp` / `ScrollPreviewPageDown` | Ctrl+Page Up / Page Down |
| `ScrollPreviewLineUp` / `ScrollPreviewLineDown` | Ctrl+Up / Down |
| `TogglePreviewLineNumbers` | Ctrl+Shift+L |
| `ToggleRelativePreviewLineNumbers` | none |
| `ToggleFullPane` | Ctrl+Shift+F |

The two line-number commands are independent switches, like Vim's `number` and
`relativenumber`: line numbers alone are absolute, relative numbers alone are
relative, and both together are hybrid.

`default_bindings()` returns these. Construction and `set_bindings` merge host
bindings over them by chord: a host binding with the same trigger and modifiers
replaces the default, and binding a chord to `PickerAction::Unbind` removes it.
`PickerAction::Custom(id)` bindings are reported as
`PickerEvent::CustomAction { action: id, .. }`; only the first custom command
in a frame is reported. `PickerAction::name` and `from_name` give each built-in
command a stable name (the variant's, such as `"TogglePreviewLineNumbers"`;
`Unbind` is `"None"`) for host configuration files.

While copy mode is focused, the scrolling and `CopySelection` chords belong to
copy mode (Ctrl+C yanks, Ctrl+Page Up/Down page), and Ctrl+P moves to the
previous match while copy-mode search is open. A command whose key is held
repeats, except for `ToggleFullPane`, the line-number commands and custom
commands.

`Picker::execute(ctx, action)` runs a command at the start of the next frame,
as if its key had been pressed, so hosts can offer picker commands in their own
menus or remote-control interfaces.

The command palette (Ctrl+Shift+/) is a list of commands: every built-in
command, then each custom command in `PickerConfig::commands`, each with
its current keys. It is a picker over a structured source with Command and Keys
columns, so it searches like any structured picker: fuzzy text (matching either
column) ranks commands and highlights the matched characters, and structured
expressions such as `/:Keys=~Shift` filter, sort or choose columns with the
usual completions. Up/Down and Page Up/Down select; Enter runs the selected
command on the next frame, as `execute` does; Escape or the palette key closes
it without cancelling the picker.
Commands without a key, such as `ToggleRelativePreviewLineNumbers`, run from
here. The palette opens at the top of the picker, sized for the whole list or
the space available, and keeps that size while filtering. Built-in and custom
commands are declared the same way, as a `PickerCommand { action, title, scope }`:
`default_commands()` declares the built-in ones, and `PickerConfig::commands`
(or `set_commands`) adds the host's after them, such as
`PickerCommand::custom(id, "Copy resume command")`. No command needs a key: a
binding to its action gives it one. Choosing a custom command reports
`PickerEvent::CustomAction` with its id. A command declared for a built-in
action gives that action a new title and scope. `PickerBinding::description` is
the older way to title a command and still lists one that is not declared.

A command's `scope` is what it acts on: `CommandScope::Picker`, `Selection` or
`Preview`. `PickerCommand::custom` makes a `Selection` command, as a host's
usually is. The actions list (Ctrl+Enter, `ToggleActions`) is the palette
showing only the `Selection` commands: Copy selection, then the host's. Its key
closes it, and the palette's key shows every command instead, as the actions
key does from the palette.
`set_keybinding_help` is
deprecated and has no effect.

A command can ask one more thing about the selected result before it is
done, in the palette itself: what it asks with is a page on top of the list,
and Escape comes back to the list as it was left.
`PickerAction::Menu(index)` opens the `PickerMenu { title, commands }` at that
index among `set_menus`: a list of commands like the palette's own, searched
the same way, with its title before what is typed. Choosing one runs it as
choosing it in the palette does, and a custom command is reported for the
result that was selected when the menu opened, whatever is selected by then. A
menu's command can open another menu.
`PickerAction::Ask(index)` asks the `PickerQuestion { prompt, placeholder,
initial }` at that index among `set_questions`: a line of text. Enter reports
`PickerEvent::Answered { ask, text, selection }` and closes the palette.
A key bound to either opens its page with no list beneath it, and Escape then
goes back to the picker. Neither opens with no result selected.

## Demo and checks

The separate `nfm-egui-demo` package is the example host: eframe owns its window, input and GL context. The shared `nfm-egui` crate has no eframe or winit dependency, including optional features.
It shows 5000 candidates with owned payloads, previews, placement changes,
accept/cancel/copy events and adjustable row height.

```powershell
cargo run -p nfm-egui-demo
Get-ChildItem G:\src -Recurse -File | ForEach-Object FullName |
    cargo run -p nfm-egui-demo -- --stdin
cargo test -p nfm-egui
cargo check -p nfm-egui --features opengl
```

The default control needs no native VT build. Demo window/input dependencies live
only in the separate demo package and do not enter shared-control builds.

For an OpenGL screenshot after the stream settles, pass `--screenshot target/picker.png`.
The demo captures its framebuffer and closes automatically.

`Preview::Image` takes an `Arc<preview::PreviewImage>` made of the pixels of a
decoded picture, red, green, blue and alpha, not multiplied by the alpha. The
control fits it to the preview area. A host's painter draws it, if there is one;
otherwise its texture is uploaded once, for the egui context that paints it.

[`nfm-preview`](../nfm-preview/README.md) provides
`nfm_preview::file_preview_provider()`, the ffmpeg/ffprobe and highlighted-text
file preview used by the filesystem picker. Hosts do not need to duplicate media
detection.

Structured queries share one parser and source completions:
`/:Column==value` filters (also `!=`, `=~`, `!~`, `>`, `>=`, `<`, `<=`),
`/!Ascending==Column` or `/!Descending==Column` sorts, and
`/#Display==Column,OtherColumn` selects/reorders displayed columns. Quoted values,
comma-separated alternatives, repeated expressions and fuzzy text can be combined.
These expressions are available on structured sources, such as processes.
Sorting and comparisons follow each column's type
(`StructuredSchema::with_types`, such as `size:bytes=KB,took:duration`): values
are parsed once per cell, filter values are read the same way
(`/:WorkingSet>500MB`), and cells a type cannot parse sort last. Number, size
and duration columns are right-aligned, and `StructuredSchema::with_formats`
(such as `size:bytes`) or `with_formatter` (a host function, such as one that
words a timestamp as "9 minutes ago") shows a column formatted in the table and
on cards; fuzzy search reads the formatted text, everything else the raw value.
Typed `datetime`, `duration` and `bytes` columns default to their type's format. `with_default_sort`
(`/!Descending==CPU /!Descending==PrivateBytes`) orders rows until the query has
fuzzy text or `/!` sorts of its own; sorts without fuzzy text order every row.

Typing `/` opens a six-row completion popup at the active token.
Up/Down selects a suggestion, Enter or Tab applies it, and Escape dismisses the
popup before closing the picker. Suggestions include actions, columns, operators
and values, with match highlighting and mouse selection. Completion retains the
surrounding query and cursor position. Headers and row display use the source's
selected columns; header text is yellow with a gold separator.
Keyboard parity: Ctrl+C copies the selected item; Preview copying requires Ctrl+W preview focus; Ctrl+Shift+C then copies the complete document. Results-pane copy commands apply to the selected item. Ctrl+Shift+/ opens the command palette; Escape closes it without cancelling the picker. Hosts should check `keybinding_help_visible` (true while the palette is open) before consuming custom keys.

Hosts can call `set_external_preview(true)` to reserve preview space without a
preview worker. `PickerOutput.preview_rect` supplies the clipped bounds in egui
points, and is absent when preview is hidden, help is open, or the picker closes.
The host owns native preview handles and must hide/release them when absent.

`show(ctx, placement, appearance, disabled)` lets the host mark an inactive pane
as disabled. Pass `true` to paint without taking focus or consuming input; pass
`false` for an interactive picker. Disabled controls use the middle layer and
disabled result widgets, preserving the previous background rendering behavior.


### Complete bytes and paged host snapshots

Install `byte_preview::BytePreviewProvider` with
`set_preview_provider`. Its resolver receives an owned `Selection` and a
`Cancellation` token on the preview worker. It returns a `ByteDocument`:

- `ByteDocument::complete(bytes)` retains the entire ANSI document in an
  `Arc<[u8]>`; NFM parses requested pages without calling the resolver again.
- `ByteSource::Paged { columns, total_rows, read }` retains immutable snapshot
  metadata and an owned callback. NFM calls `read(PageRequest, Cancellation)`
  for only the requested physical rows. Return `BytePage { bytes, first_row }`;
  the actual origin may differ from the request. Each page must establish its
  own ANSI styles and preserve the source's physical row boundaries.
- `ByteSource::Reflowable { center, read }` supports width-dependent host
  layouts. `read(ReflowRequest, Cancellation)` returns a `ReflowPage` containing
  bounded ANSI bytes, the actual first row and total layout rows, a stable top
  position, and an optional highlight in the new layout's coordinates.
  `StablePosition { row_id, cell_offset }` has provider-defined meaning and must
  survive width changes. `PageOrigin` requests a physical row, stable anchor,
  centered stable position, or a row in the previous layout. NFM preserves the
  top anchor on resize; providers translate previous rows before reflowing.
  Keep soft wraps distinct from hard newlines when building the layout.

`ByteDocument.center_row` centers the initial page on a selected row.
`highlight` uses inclusive document row/column coordinates. NFM owns half-page
keyboard scrolling, clamping, parsing, highlight application and clipping.
Paged previews parse at the original source width before clipping to the UI;
resizing cannot reflow terminal coordinates. LF and CRLF are equivalent.
`BytePreviewProvider::with_limits` bounds input bytes and retained lines.
Complete documents are parsed once and re-wrapped at the requested UI width.

The resolver is cached by selected source index, text and version. Append-only
sources use version zero for previews because existing payloads cannot change.
Replace the provider to invalidate a changed document. Pending work retains the
last presented page; cancellation and generation checks prevent stale results
from replacing it. Existing `PreviewProvider` implementations retain their
scrolling behavior; byte providers use half-page steps.

Callbacks must own their data or an explicitly closable host lease. Cancelling
does not join a thread or extend a native pointer's lifetime. Before releasing
a native snapshot, close its lease: block new reads and wait for active reads
to finish. Subsequent parsing uses owned bytes and requires no host handle.
Ghostty's `SnapshotPreview` implements this contract with a mutex around reads
and closure, so a detached NFM worker cannot access a released terminal host.


Command previews can return `command_document(&CommandSpec, center_row,
success_exit_codes, cancel)` from a `BytePreviewProvider` resolver. Execution
uses the shared `nfm-preview-command` crate on the existing preview worker;
output is retained as a complete document, so paging and resizing do not spawn
the command again. Errors preserve the executable, working directory, exit
status and bounded stderr. Truncated output is shown as a bounded preview.
When a host replaces a resolved command provider, `set_preview_provider`
cancels the old worker and retains its displayed document until the new one is
ready, resetting the new document's requested offset. Resolve host-thread-only
callbacks before installing the provider, and reject requests for a selection
that has not yet had its callback resolved.
## Preview copy mode

Document motions use shared logical-line traversal over `TextRow.wraps_to_next`.
Only soft-wrapped physical rows are joined. `h/l` cross soft wraps, `j/k` count
logical lines and preserve the logical column through short lines, and `0/^/$`,
`+/-/Enter`, character jumps, and counted `gg/G` use the same line boundaries.
Page/viewport motions remain based on screen rows. Plain-text previews report
hard breaks, so ordinary preview lines stay independent. Hosts evaluate motions
with `CopyMode::evaluate_motion` and commit them with `moved_with_rows`; the
coordinate-only `move_to` primitive does not supply document semantics.


Press **Ctrl+W** to switch between the picker query and a text preview. While
the preview has focus, input goes to the copy-mode cursor and leaves the query
and selected result unchanged. Ctrl+W returns to the query. Escape cancels a
pending command, visual selection, or search first, then returns query focus.

The preview and Ghostty terminal share the engine exported as
`nfm_egui::copy_mode`.

- `h/j/k/l` or arrow keys move the cursor; counts, word motions, `gg`, `G`,
  page motions, `f/t`, bracket matching, and `z` viewport positioning work.
- `v`, Shift+V, and Ctrl+Q select characters, lines, and rectangles.
- `y` copies a visual selection; `yy`, `yw`, `yiw`, and other yank motions
  or text objects copy without exiting preview focus. Ctrl+C copies the
  selection or current logical line; Ctrl+Shift+C copies the document.
- `/` and `?` enter a forward/backward regex search that highlights and scrolls
  as you type, paste, or delete text. Enter accepts the current search without
  advancing again; Escape restores the previous cursor, viewport, and search.
  Empty or invalid patterns clear live matches and restore the starting position.
  `n` and
  Shift+N navigate matches. Word searches also use the copied engine bindings.
- Ctrl+P hides the preview and returns to the query.

Plain and styled text previews and complete ANSI byte previews use a retained
document adapter exposed by `PreviewProvider::copy_document`; complete ANSI
previews hand out their `DocumentLayout`, preserving full graphemes, wide-cell
widths, and soft wraps. Layout stays fixed during preview focus, including resize;
returning to the query allows the next preview request to re-wrap at the new
width. `BytePreviewProvider::document_layout` returns the current layout.
`Picker::preview_focused()` lets hosts inspect focus.

Images and cell-only/paged previews without a copy document handle do not take
copy-mode focus. Ghostty's host-specific line-split and hint-picker actions
remain host integration points in the engine rather than preview shortcuts.

### Host-backed copy documents

`PreviewProvider::copy_document(version, index)` returns
`Result<Option<Arc<dyn copy_document::CopyDocument>>, String>` with no feature flags. The handle must match the displayed item and version.
`CopyDocument` supplies fixed revision/row/column metadata, physical text rows
with byte-to-cell mappings and widths, cell resolution, selection extraction,
and an exact styled viewport. No full-history byte export is required.

Implementations must own their data or hold a closable lease whose closure
serializes with active reads. Reads return owned data and fail after closure;
metadata changes invalidate preview focus. Ghostty's scrollback provider uses
its native snapshot APIs through such a lease. Its ANSI page parsing is only
for display; copy motions and extraction use original snapshot coordinates,
graphemes, and soft-wrap information.

Host-backed regex search runs on a cancellable worker and wakes the egui host
when ready. Leaving focus or replacing a search cancels it without joining the
UI thread. Search bounds each logical line to 4 MiB and matches to 200,000;
exceeding either bound reports a search error. Preview painting reads only
the visible physical rows.

Preview search opens with `/` or `?` and defaults to case-insensitive literal
matching. `Ctrl+R` toggles case-sensitive regex matching; inline `(?i)` enables
case-insensitive regex. `Ctrl+N` / `Ctrl+P` navigate matches while the prompt is
open; `n` / `N` navigate after accepting. Terminal and preview search share
the same `document_search::LineScanner`, pattern compiler, and match navigation. The scanner accepts UTF-8 chunks with a cell position per byte, preserves soft wraps, and returns ranges in newest-first order. `SearchSession` owns revision checking and navigation queued while results are pending; `CopyMode` delegates to it. Hosts retain document access, worker scheduling, and UI integration. Invalid regex is indicated in the preview prompt.

Quick Select uses the shared `quick_select` engine. `Alt+Space` from results
or preview focus labels visible preview words. Type a label to move the copy
cursor and stay in preview focus. `Escape` or `Alt+Space` cancels and restores
the previous focus and viewport. `PageUp` / `PageDown` page the hints, and
`Backspace` removes a typed prefix. `Shift+Y` in preview copy mode uses the
same hints to yank logical lines through the selected word. Labels respect
Unicode cell mappings and soft wraps. Ghostty retains terminal paste and native
decoration adapters; hint discovery and input are shared with NFM.

The cursor scroll margin defaults to two rows. Hosts can set it with
`Picker::set_cursor_scroll_padding(rows)`; zero disables the margin. The same
setting on `CopyMode` controls viewport positioning and scrolling. Ghostty
applies its top-level Lua `cursor_scroll_padding` value to both terminal copy
mode and NFM previews, including after config reload.

Preview line numbers are off by default. Set `PickerConfig::preview_line_numbers`
or call `Picker::set_preview_line_numbers` with `PreviewLineNumbers::Absolute`,
`Relative` or `Hybrid` (Vim's `number` + `relativenumber`). Users can change
them with Ctrl+Shift+L and the palette's line-number commands;
`Picker::preview_line_numbers` reads the current style so hosts can keep it.
Toggling while copy mode is focused keeps the focused layout, so the gutter
narrows its visible width until copy mode is left and the preview rewraps. Numbers count
logical lines, so soft-wrapped continuation rows are blank and a relative
number is the count `j`/`k` needs to reach that line. Relative numbers follow
the copy cursor only while the preview is focused; unfocused previews show
absolute numbers. The gutter is painted beside the content rather than in it,
so copying, search and Quick Select never see it. It reserves at least three
digits plus a separator, and widens for longer documents; the provider is
asked for correspondingly fewer columns. Host `CopyDocument`s number their
rows with the required `line_number(row)`. Providers that return `Preview::Grid` pages fill
its `lines` (`GridLines`: the logical line each row starts, and the document's
line count) so the page is numbered while no copy viewport exists, such as
while the next selection's preview loads. `None` leaves the page unnumbered.

Host-backed preview search and terminal search use `search_service::SearchService`.
Hosts implement `SearchDocument::visit_text`, supplying UTF-8 chunks with a cell
position for each byte and a flag for hard line endings. This permits efficient
native batch reads as well as row-backed preview documents. `submit` receives the
document revision, document handle, query, and literal/regex mode; it returns a
`SearchTicket` which must stay alive until the result is accepted or cancelled.
`take_latest_result` returns correlated document/query revisions, cell ranges,
and any error. Dropping the ticket cancels its query; newer submissions supersede
older ones. The wake callback signals completion or worker failure to the host.

The worker starts on demand and is reused for subsequent host-document searches.
Small in-memory previews use the same `search_document` operation synchronously.
SearchService owns scheduling, cancellation, stale-result filtering, and recovery
from worker failure. Dropping it cancels without joining the UI thread. Native
hosts must call `cancel_and_wait` before destroying a borrowed snapshot resource;
its acknowledgement arrives only after all earlier worker document handles have
been released. Documents must own their data or guard their native lease, and
serialize invalidation with reads. A cancelled or closed document cannot publish
stale search results.

For the public search API, method mechanics, and runnable examples, see
[SEARCH-API.md](SEARCH-API.md) and the `search_service` / `document_search` rustdoc.

## Reusing a picker across source types

`nfm_egui::shared` provides `SharedPicker`, `provider`, and `replace` for hosts
that switch between different typed sources while retaining the same UI control.
Pass a typed snapshot provider to `shared::replace(ctx, source, config, previous)`;
no host item enum or mapping functions are required. Item payloads are owned by
`SharedItem` and can be read with `downcast_ref::<T>()` at the selection boundary.
Search plans, display/header semantics, completions, versions, append-only status,
and update subscriptions are delegated to the original source. Retained rows
remain visible during loading, while old selections cannot trigger actions.
Replacement clears the previous preview provider, external preview mode, help,
and bindings. Hosts set the new preview provider after replacement.

The NFM file, process, and window egui components expose `with_shared_picker`
constructors. Pass `into_picker()` from the previous workflow to switch types;
the specialized components supply their own shared adapters, previews, and actions.
Native windows, event loops, focus policy, and selection actions remain host-owned.
The generic sharing layer adds no native-enumeration or specialized-picker dependency.

## Compact styled document previews

`styled_document::DocumentBuilder` stores source text in NFM's shared chunked
byte storage, coalesces styles into runs, and records hard versus soft line
boundaries. Source column maps are compact runs, preserving the host's original
cell coordinates. `DocumentItemStore<T>` publishes search candidates as ranges
into those same bytes, with generic copyable payloads; it does not duplicate
candidate text. Hosts publish its snapshots through `SnapshotStore` as usual.

Install `DocumentPreviewProvider<T>` with a resolver returning the shared
`StyledDocument` and optional `DocumentRange` in logical-line byte coordinates.
The worker builds a row-layout map for the requested width and reuses it across
selections. Viewport painting expands only visible text/styles into grid cells.
The provider supplies an immutable `CopyDocument` for navigation, search,
selections, and yank, including text outside the displayed viewport. Old copy
documents retain their width and highlights when another result is selected.

No terminal or host callback is needed after loading. The UI's copy-document
lookup uses a short publication lock; worker layout and resolver work run outside
that lock. Hosts replace the provider and source to reload changed content.
