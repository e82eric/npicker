//! A conversation with an agent as a styled document: what the person typed
//! under their name, and what the agent said under its own, with its markdown
//! laid out. A preview or an output page wraps the lines to its width, and
//! copy mode and quick select work on them.
//!
//! [`render`] writes the entries of a transcript. A host that reads an
//! agent's records itself writes to a [`Conversation`] a message at a time.
use nfm_egui::egui::Color32;
use nfm_egui::styled_document::{DocumentRange, Position, Style, StyledDocument};
use nfm_markdown::{BOLD, DocumentWriter, FAINT, Theme};
use nfm_transcript::{Entry, Kind, tool_summary};
use std::sync::Arc;

/// Whether what the agent did with its tools is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tools {
    /// Only what was said is shown.
    #[default]
    Hidden,
    /// Each call is one faint line, such as `→ Edit src/bar.rs`.
    Summaries,
}

/// How a conversation is shown.
#[derive(Clone, Debug)]
pub struct Look {
    /// The name over the agent's messages.
    pub agent: String,
    pub agent_color: Color32,
    pub you: Color32,
    /// Lays out the agent's markdown.
    pub theme: Theme,
    /// Behind each prompt, to the pane's edge, so the turns show while the
    /// conversation scrolls by. `None` leaves prompts on the pane's own.
    pub prompt_background: Option<Color32>,
    /// Applies to the entries of a transcript; a host that writes actions
    /// itself has them shown.
    pub tools: Tools,
}
impl Look {
    /// Prompts on a faint band, and no tool calls.
    pub fn new(agent: impl Into<String>, agent_color: Color32, you: Color32, theme: Theme) -> Self {
        Self {
            agent: agent.into(),
            agent_color,
            you,
            theme,
            prompt_background: Some(Color32::from_rgb(0x28, 0x28, 0x28)),
            tools: Tools::Hidden,
        }
    }
}

/// A prompt of a conversation, and where it is in the document.
#[derive(Clone, Debug)]
pub struct Prompt {
    /// Its first line, cut short.
    pub label: String,
    pub range: DocumentRange,
}

/// A conversation as written.
pub struct Written {
    pub document: Arc<StyledDocument>,
    /// The prompts, oldest first.
    pub prompts: Vec<Prompt>,
}

/// The conversation in `entries`, oldest first. What the agent thought and
/// what its tools gave back are not shown.
pub fn render(entries: &[Entry], look: Look) -> Written {
    let mut conversation = Conversation::new(look);
    for entry in entries {
        conversation.entry(entry);
    }
    conversation.finish()
}

/// A conversation being written, oldest message first.
pub struct Conversation {
    out: DocumentWriter,
    prompts: Vec<Prompt>,
    /// Whether the agent spoke last, so its next message goes under the same name.
    agent_spoke: bool,
    /// Whether a prompt was written last, so what is pasted into it, and
    /// what is typed after that, are more of it.
    prompt_open: bool,
    /// The record the prompt written last is of, where it says.
    asked: Option<String>,
    look: Look,
}
impl Conversation {
    pub fn new(look: Look) -> Self {
        Self {
            out: DocumentWriter::default(),
            prompts: Vec::new(),
            agent_spoke: false,
            prompt_open: false,
            asked: None,
            look,
        }
    }

    /// One entry of a transcript, shown or not as the look says.
    pub fn entry(&mut self, entry: &Entry) {
        // An agent's own agents speak to it, not to the person.
        if entry.parent.is_some() {
            return;
        }
        match &entry.kind {
            // A record's prompt is one prompt, whatever was pasted into it.
            Kind::Prompt(text) if self.same_record(entry) => self.prompt_more(text),
            Kind::Prompt(text) => self.prompt(text),
            Kind::Pasted(text) => {
                self.prompt_open &= self.same_record(entry);
                self.pasted(text);
            }
            Kind::Interrupted => self.action("■ Interrupted"),
            Kind::Reply(markdown) => self.reply(markdown),
            Kind::ToolCall { name, input, .. } if self.look.tools == Tools::Summaries => {
                self.action(&format!("→ {}", tool_summary(name, input)));
            }
            Kind::ToolCall { .. } | Kind::ToolResult { .. } | Kind::Thinking(_) => {}
        }
    }

    /// Whether `entry` is of the record the prompt written last is of, which
    /// it then is.
    fn same_record(&mut self, entry: &Entry) -> bool {
        let same = self.prompt_open && entry.id.is_some() && entry.id == self.asked;
        self.asked = entry.id.clone();
        same
    }

    /// What the person typed. Each prompt is one of `Written::prompts`.
    pub fn prompt(&mut self, prompt: &str) {
        self.begin_prompt(prompt);
        self.prompt_more(prompt);
    }

    /// The name over a prompt, which is found by `label`'s first line.
    fn begin_prompt(&mut self, label_of: &str) {
        self.out.blank_line();
        let start = Position {
            line: self.out.line(),
            byte: 0,
        };
        let background = self.look.prompt_background;
        self.out.set_fill(background.map(|_| Style {
            background,
            ..Default::default()
        }));
        speaker(&mut self.out, "You", self.look.you, background);
        self.out.set_fill(None);
        self.prompts.push(Prompt {
            label: label(label_of),
            range: DocumentRange { start, end: start },
        });
        self.agent_spoke = false;
        self.prompt_open = true;
        self.prompt_grew();
    }

    /// The prompt written last ends where the document does.
    fn prompt_grew(&mut self) {
        if let Some(prompt) = self.prompts.last_mut() {
            prompt.range.end = Position {
                line: self.out.line() - 1,
                byte: self.out.last_line_len().saturating_sub(1),
            };
        }
    }

    /// More of the prompt written last, typed after what was pasted into it.
    pub fn prompt_more(&mut self, text: &str) {
        let band = Style {
            background: self.look.prompt_background,
            ..Default::default()
        };
        self.out.set_fill(band.background.map(|_| band));
        self.out.set_word_wrap(true);
        for text in text.lines() {
            self.out.line_of(text, band);
        }
        self.out.set_word_wrap(false);
        self.out.set_fill(None);
        self.prompt_grew();
    }

    /// What the person pasted into the prompt written last, or as a prompt
    /// of its own where none was: under a faint label, on the background of
    /// a code block, its lines as they were. They keep their columns, so
    /// they break where the pane ends.
    pub fn pasted(&mut self, text: &str) {
        if !self.prompt_open {
            self.begin_prompt("pasted");
        }
        let background = self.look.theme.code_background;
        let style = Style {
            background,
            ..Default::default()
        };
        self.out.set_fill(background.map(|_| style));
        self.out.line_of(
            "pasted",
            Style {
                foreground: Some(self.look.theme.marker),
                flags: FAINT,
                ..style
            },
        );
        self.out.set_hang(vec![("  ".into(), style)]);
        for line in text.lines() {
            self.out.push("  ", style);
            self.out.push(line, style);
            self.out.end_line();
        }
        self.out.set_hang(Vec::new());
        self.out.set_fill(None);
        self.prompt_grew();
    }

    /// What the agent said, as markdown. One blank line is between it and
    /// what the agent said before it in the same turn.
    pub fn reply(&mut self, markdown: &str) {
        self.agent_speaks();
        self.out.markdown(markdown, &self.look.theme);
    }

    /// One faint line for something the agent did, such as `→ Edit src/bar.rs`.
    pub fn action(&mut self, text: &str) {
        self.agent_speaks();
        let faint = Style {
            flags: FAINT,
            ..Default::default()
        };
        self.out.line_of(text, faint);
    }

    fn agent_speaks(&mut self) {
        self.prompt_open = false;
        if !self.agent_spoke {
            self.out.blank_line();
            speaker(&mut self.out, &self.look.agent, self.look.agent_color, None);
            self.agent_spoke = true;
        }
    }

    pub fn finish(self) -> Written {
        Written {
            document: self.out.finish(),
            prompts: self.prompts,
        }
    }
}

fn speaker(out: &mut DocumentWriter, name: &str, color: Color32, background: Option<Color32>) {
    out.finish_line();
    let style = Style {
        foreground: Some(color),
        background,
        ..Default::default()
    };
    out.push("▍", style);
    out.push(
        name,
        Style {
            flags: BOLD,
            ..style
        },
    );
    out.end_line();
}

/// A prompt's first line, cut short.
fn label(prompt: &str) -> String {
    first_line(prompt, 200)
}

/// The first line of `text` with anything on it, cut to `length` characters.
pub fn first_line(text: &str, length: usize) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    match line.char_indices().nth(length) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfm_egui::Cancellation;
    use nfm_egui::copy_document::CopyDocument;

    fn look() -> Look {
        Look::new("Claude", Color32::WHITE, Color32::WHITE, Theme::default())
    }

    /// The rows of `written` in a pane `columns` wide, without the blanks
    /// that pad each to the pane's edge.
    fn rows(written: &Written, columns: usize) -> Vec<String> {
        let layout = written
            .document
            .layout(columns, &Cancellation::never())
            .unwrap();
        (0..layout.total_rows() as u64)
            .map(|row| {
                let row = layout.text_row(row).unwrap().unwrap();
                row.text.text.trim_end().to_owned()
            })
            .collect()
    }

    fn entries(kinds: Vec<Kind>) -> Vec<Entry> {
        kinds.into_iter().map(Entry::of).collect()
    }

    fn turn() -> Vec<Entry> {
        entries(vec![
            Kind::Prompt("fix the bar\nplease".into()),
            Kind::Thinking("Where is it?".into()),
            Kind::Reply("Looking at **it**.".into()),
            Kind::ToolCall {
                id: "t1".into(),
                name: "Edit".into(),
                input: serde_json_value(r#"{"file_path":"src/bar.rs"}"#),
            },
            Kind::ToolResult {
                call: "t1".into(),
                text: "ok".into(),
                failed: false,
            },
            Kind::Reply("Fixed.".into()),
            Kind::Prompt("/clear".into()),
        ])
    }

    fn serde_json_value(json: &str) -> nfm_transcript::Value {
        json.parse().unwrap()
    }

    #[test]
    fn what_was_pasted_is_a_block_of_the_prompt_it_was_pasted_into() {
        let of = |id: &str, kind: Kind| Entry {
            id: Some(id.into()),
            ..Entry::of(kind)
        };
        let look = look();
        let code = look.theme.code_background;
        let written = render(
            &[
                of("u1", Kind::Prompt("what does this do?".into())),
                of("u1", Kind::Pasted("fn a() {\n    b_long_name()\n\n}".into())),
                of("u1", Kind::Prompt("and why".into())),
                of("u2", Kind::Pasted("x".into())),
                of("u2", Kind::Reply("It calls b.".into())),
            ],
            look,
        );
        // Its lines keep their columns: one too long for the pane breaks
        // where the pane ends, and goes on under its own start.
        assert_eq!(
            rows(&written, 16),
            [
                "▍You",
                "what does this",
                "do?",
                "pasted",
                "  fn a() {",
                "      b_long_nam",
                // Under the start of the block, which is drawn but is not its text.
                "e()",
                "",
                "  }",
                "and why",
                "",
                "▍You",
                "pasted",
                "  x",
                "",
                "▍Claude",
                "It calls b.",
                "",
            ]
        );
        // One prompt to a record, with what was pasted into it; a paste
        // with nothing typed is a prompt of its own.
        let found: Vec<_> = written
            .prompts
            .iter()
            .map(|p| (p.label.as_str(), p.range.start.line, p.range.end.line))
            .collect();
        assert_eq!(found, [("what does this do?", 0, 7), ("pasted", 9, 11)]);
        // The block is on the background of code, to the pane's edge.
        let layout = written
            .document
            .layout(16, &Cancellation::never())
            .unwrap();
        let nfm_egui::Preview::Grid { cells, .. } = layout
            .viewport(3, 2, &nfm_egui::Appearance::default())
            .unwrap()
        else {
            panic!("a document is drawn as a grid");
        };
        assert!(cells.iter().all(|cell| Some(cell.background) == code));
    }

    #[test]
    fn labels_are_the_first_line_cut_short() {
        assert_eq!(label("\n  \nfirst\nsecond"), "first");
        let long = "x".repeat(250);
        assert_eq!(label(&long).chars().count(), 201);
    }

    #[test]
    fn only_what_was_said_is_shown_and_each_prompt_is_found() {
        let written = render(&turn(), look());
        assert_eq!(
            rows(&written, 80),
            [
                "▍You",
                "fix the bar",
                "please",
                "",
                "▍Claude",
                "Looking at it.",
                "",
                "Fixed.",
                "",
                "▍You",
                "/clear",
            ]
        );
        let labels: Vec<_> = written.prompts.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["fix the bar", "/clear"]);
        let first = &written.prompts[0].range;
        assert_eq!((first.start.line, first.end.line), (0, 2));
        assert_eq!(first.end.byte, "please".len() - 1);
        let second = &written.prompts[1].range;
        assert_eq!((second.start.line, second.end.line), (9, 10));
    }

    #[test]
    fn tool_calls_are_a_line_each_where_the_look_asks_for_them() {
        let written = render(
            &turn(),
            Look {
                tools: Tools::Summaries,
                ..look()
            },
        );
        let rows = rows(&written, 80);
        assert_eq!(
            &rows[4..9],
            [
                "▍Claude",
                "Looking at it.",
                "",
                "→ Edit src/bar.rs",
                "Fixed."
            ]
        );
    }

    #[test]
    fn the_agents_messages_share_a_name_until_the_next_prompt() {
        let mut conversation = Conversation::new(Look::new(
            "Codex",
            Color32::WHITE,
            Color32::WHITE,
            Theme::default(),
        ));
        conversation.prompt("one");
        conversation.action("→ ran it");
        conversation.reply("done");
        conversation.prompt("two");
        let written = conversation.finish();
        let rows = rows(&written, 80);
        let names: Vec<_> = rows.iter().filter(|row| row.starts_with('▍')).collect();
        assert_eq!(names, ["▍You", "▍Codex", "▍You"]);
        assert_eq!(written.prompts.len(), 2);
    }

    #[test]
    fn what_an_agents_own_agents_said_is_left_out() {
        let mut entries = turn();
        entries[2].parent = Some("t0".into());
        let written = render(&entries, look());
        assert!(!rows(&written, 80).contains(&"Looking at it.".to_owned()));
    }

    #[test]
    fn a_long_prompt_breaks_between_words_and_stays_one_line() {
        let written = render(
            &entries(vec![Kind::Prompt("alpha beta gamma delta".into())]),
            look(),
        );
        assert_eq!(rows(&written, 12), ["▍You", "alpha beta", "gamma delta"]);
        // The prompt is the name's line and one more, however it wraps.
        let range = &written.prompts[0].range;
        assert_eq!((range.start.line, range.end.line), (0, 1));
    }
}
