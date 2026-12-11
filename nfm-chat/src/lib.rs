//! A chat page: a conversation with an agent, to read and to type in.
//!
//! What was said is one document, drawn as an [`nfm_egui::Output`] draws
//! any: the person's prompts and the agent's replies, and nothing of what
//! the agent did to make them. What it is doing now shows under the last of
//! it for as long as it does it: a tool it runs, an agent of its own, a tool
//! that waits to be let run. Below is the line the person types in.
//!
//! The page is for typing until the person reads: Page Up, the wheel, or
//! whatever key its host gives [`Chat::read`]. Then the keys move a cursor
//! through the conversation, search it and copy from it, as they do in any
//! text an `Output` shows, and the document stays as it was when a
//! selection began. Escape goes back to typing.
//!
//! The page runs nothing. Its host gives it what is said, as the events of
//! `nfm_transcript::claude::stream`, and does what [`Said`] reports.

use nfm_conversation::{Conversation, Look};
use nfm_egui::egui::{self, Context, Event as Input, Key, Rect};
use nfm_egui::{
    Appearance, Output, OutputConfig, OutputEvent, OutputWriter, Placement, Position, Prompt,
    PromptConfig, PromptEvent,
};
use nfm_transcript::claude::stream::{Draft, Event, Part, Session, TaskState};
use nfm_transcript::{Entry, Kind, tool_summary};
use std::time::{Duration, Instant};

/// What the person did that the host answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// Typed and entered: a prompt, or a command that starts with `/`.
    Prompt(String),
    /// Escape while a turn is under way: stop it.
    Interrupt,
    /// Let the tool that asked with `request` run; with `always`, without
    /// asking for the like again.
    Allow { request: String, always: bool },
    /// Refuse it.
    Deny { request: String },
    /// Escape with nothing under way: the page is done with. The chat is
    /// its host's to end or to keep.
    Close,
}

/// A conversation as far as it has been heard: what `Event`s make of it.
#[derive(Default)]
pub struct Heard {
    pub session: Option<Session>,
    pub entries: Vec<Entry>,
    /// What is being written, with what is written of it so far.
    drafts: Vec<Writing>,
    /// The agents at work, by the call that started each, and what at.
    tasks: Vec<(String, String)>,
    /// The tools that wait to be let run: request, tool, what on.
    asks: Vec<(String, String, String)>,
    status: Option<String>,
    pub working: bool,
    /// How the chat ended, once it has: why, if it said.
    pub gone: Option<String>,
}

struct Writing {
    draft: Draft,
    parent: Option<String>,
    part: Part,
    text: String,
}

impl Heard {
    /// Takes what was said. `whole` is all of it from the start, in place
    /// of what was heard before; `working` is whether a turn is under way
    /// after it.
    pub fn hear(&mut self, whole: bool, working: bool, events: Vec<Event>) {
        if whole {
            *self = Self::default();
        }
        for event in events {
            match event {
                Event::Started(session) => self.session = Some(session),
                Event::Began {
                    draft,
                    parent,
                    part,
                } => self.drafts.push(Writing {
                    draft,
                    parent,
                    part,
                    text: String::new(),
                }),
                Event::Wrote { draft, text } => {
                    if let Some(writing) = self.drafts.iter_mut().find(|w| w.draft == draft) {
                        writing.text.push_str(&text);
                    }
                }
                Event::Entry { entry, draft } => {
                    if let Some(draft) = draft {
                        self.drafts.retain(|writing| writing.draft != draft);
                    }
                    self.entries.push(entry);
                }
                Event::Dropped { draft } => self.drafts.retain(|writing| writing.draft != draft),
                Event::Status(status) => self.status = Some(status),
                Event::Task { call, doing, state } => {
                    self.tasks.retain(|(of, _)| *of != call);
                    if !matches!(state, TaskState::Ended(_)) {
                        self.tasks.push((call, doing));
                    }
                }
                Event::Asks {
                    request,
                    tool,
                    description,
                    input,
                    ..
                } => {
                    let on = match description.is_empty() {
                        true => tool_summary(&tool, &input),
                        false => format!("{tool} {description}"),
                    };
                    self.asks.push((request, tool, on));
                }
                Event::Answered { request, .. } => self.asks.retain(|(of, ..)| *of != request),
                Event::Ended(_) => {
                    self.status = None;
                    self.drafts.clear();
                    self.asks.clear();
                }
            }
        }
        self.working = working;
    }

    /// The tool that has waited longest to be let run: its request, and
    /// what it would do.
    pub fn asks(&self) -> Option<(&str, &str)> {
        self.asks
            .first()
            .map(|(request, _, on)| (request.as_str(), on.as_str()))
    }

    /// A reply is being written: the document changes many times a second.
    fn writing(&self) -> bool {
        self.drafts
            .iter()
            .any(|writing| writing.part == Part::Reply && !writing.text.is_empty())
    }

    /// What the agent is doing now, a line to each thing, for as long as it
    /// does it: none of it is kept.
    pub fn doing(&self) -> Vec<String> {
        let mut lines = Vec::new();
        // The tools called and not yet answered, an agent's own among them.
        let mut calls: Vec<(&str, String)> = Vec::new();
        for entry in &self.entries {
            match &entry.kind {
                Kind::Prompt(_) if entry.parent.is_none() => calls.clear(),
                Kind::ToolCall { id, name, input } => {
                    let indent = if entry.parent.is_some() { "  " } else { "" };
                    calls.push((id, format!("{indent}→ {}", tool_summary(name, input))));
                }
                Kind::ToolResult { call, .. } => calls.retain(|(id, _)| id != call),
                _ => {}
            }
        }
        // An agent is told of by what it is at, not by the call for it.
        calls.retain(|(id, _)| !self.tasks.iter().any(|(call, _)| call == id));
        lines.extend(calls.into_iter().map(|(_, line)| line));
        for (_, doing) in &self.tasks {
            lines.push(format!("◦ {doing}"));
        }
        for writing in &self.drafts {
            let indent = if writing.parent.is_some() { "  " } else { "" };
            match &writing.part {
                Part::Thinking => lines.push(format!("{indent}Thinking…")),
                Part::ToolCall { name, .. } => lines.push(format!("{indent}→ {name}…")),
                Part::Reply => {}
            }
        }
        for (_, _, on) in &self.asks {
            lines.push(format!("? {on}: waits to be let run"));
        }
        if lines.is_empty() && self.working && !self.writing() {
            lines.push("Working…".into());
        }
        lines
    }

    /// The conversation as a document: what was said, the reply being
    /// written as far as it is, and under it what is being done.
    pub fn document(
        &self,
        look: &Look,
    ) -> std::sync::Arc<nfm_egui::styled_document::StyledDocument> {
        let mut conversation = Conversation::new(look.clone());
        for entry in &self.entries {
            conversation.entry(entry);
        }
        for writing in &self.drafts {
            if writing.parent.is_none() && writing.part == Part::Reply && !writing.text.is_empty() {
                conversation.reply(&writing.text);
            }
        }
        for line in self.doing() {
            conversation.action(&line);
        }
        if let Some(why) = &self.gone {
            conversation.action(&match why.is_empty() {
                true => "■ The chat has ended".to_owned(),
                false => format!("■ The chat has ended: {why}"),
            });
        }
        conversation.finish().document
    }
}

/// How often the document is made again while a reply is being written.
const WRITTEN_EVERY: Duration = Duration::from_millis(100);

pub struct ChatConfig {
    /// How the conversation is drawn: its speakers' names and colours.
    pub look: Look,
    /// Muted text in the line while nothing is typed.
    pub placeholder: String,
}

pub struct Chat {
    pub config: ChatConfig,
    heard: Heard,
    writer: OutputWriter,
    output: Output,
    prompt: Prompt,
    /// The keys are for the conversation, not for the line.
    reading: bool,
    /// What was heard since the document was last made, and when it was.
    stale: bool,
    made: Option<Instant>,
}

impl Chat {
    /// Pages made with the same `id` may be alive together.
    pub fn new(id: impl egui::AsId + Copy + std::hash::Hash, config: ChatConfig) -> Self {
        let writer = OutputWriter::new();
        writer.finish();
        let prompt = PromptConfig {
            placeholder: config.placeholder.clone(),
            ..Default::default()
        };
        Self {
            output: Output::new((id, "said"), OutputConfig::default(), writer.clone()),
            prompt: Prompt::new((id, "typed"), prompt),
            config,
            heard: Heard::default(),
            writer,
            reading: false,
            stale: true,
            made: None,
        }
    }

    /// Takes what was said in the chat: see `Heard::hear`.
    pub fn hear(&mut self, whole: bool, working: bool, events: Vec<Event>) {
        self.heard.hear(whole, working, events);
        self.stale = true;
    }

    /// The chat has ended, and why, if it said.
    pub fn gone(&mut self, why: String) {
        self.heard.gone = Some(why);
        self.heard.working = false;
        self.stale = true;
    }

    pub fn heard(&self) -> &Heard {
        &self.heard
    }

    /// The keys are for the conversation from here on, until Escape.
    pub fn read(&mut self) {
        self.reading = true;
    }

    pub fn is_reading(&self) -> bool {
        self.reading
    }

    /// Makes the document again if what was heard changed it: at once, or
    /// a few times a second while a reply is being written.
    fn publish(&mut self, ctx: &Context) {
        self.writer.set_working(self.heard.working);
        if !self.stale {
            return;
        }
        let since = self.made.map(|made| made.elapsed());
        if self.heard.writing() && since.is_some_and(|since| since < WRITTEN_EVERY) {
            ctx.request_repaint_after(WRITTEN_EVERY - since.unwrap_or_default());
            return;
        }
        self.writer.publish(self.heard.document(&self.config.look));
        self.stale = false;
        self.made = Some(Instant::now());
    }

    /// Draw over `bounds` within an existing host egui pass. A disabled
    /// page is drawn and takes no input. Returns what the person did.
    pub fn show(
        &mut self,
        ctx: &Context,
        bounds: Rect,
        appearance: &Appearance,
        disabled: bool,
    ) -> Vec<Said> {
        self.publish(ctx);
        let mut said = Vec::new();
        let asks = self
            .heard
            .asks()
            .map(|(request, on)| (request.to_owned(), on.to_owned()));
        if !disabled && !self.reading {
            // Reading starts with what moves the view.
            let (wheel, pointer) =
                ctx.input(|input| (input.smooth_scroll_delta.y, input.pointer.hover_pos()));
            let over = pointer.is_some_and(|at| bounds.contains(at));
            let up = ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::PageUp));
            if up || (over && wheel > 0.0) {
                self.reading = true;
            }
        }
        if !disabled && !self.reading && self.prompt.text().is_empty() {
            // A tool that waits is answered with one key, typed in place of
            // a prompt.
            if let Some((request, _)) = &asks {
                let answer = ctx.input_mut(|input| {
                    let typed = input.events.iter().find_map(|event| match event {
                        Input::Text(text) => match text.as_str() {
                            "y" | "Y" => Some(Said::Allow {
                                request: request.clone(),
                                always: false,
                            }),
                            "a" | "A" => Some(Said::Allow {
                                request: request.clone(),
                                always: true,
                            }),
                            "n" | "N" => Some(Said::Deny {
                                request: request.clone(),
                            }),
                            _ => None,
                        },
                        _ => None,
                    });
                    if typed.is_some() {
                        input
                            .events
                            .retain(|event| !matches!(event, Input::Text(_)));
                    }
                    typed
                });
                said.extend(answer);
            }
        }
        self.prompt.set_error(asks.map(|(_, on)| {
            format!("{on}?\ny  let it run    a  always let the like run    n  refuse")
        }));

        let mut line = Placement::new(bounds);
        line.position = Position::Bottom;
        line.margin = 0.0;
        let typed = self
            .prompt
            .show(ctx, line, appearance, disabled || self.reading);
        match typed.event {
            Some(PromptEvent::Submitted(text)) if !text.trim().is_empty() => {
                self.prompt.set_text("");
                said.push(Said::Prompt(text));
            }
            Some(PromptEvent::Submitted(_)) => {}
            Some(PromptEvent::Cancelled) if self.heard.working => said.push(Said::Interrupt),
            Some(PromptEvent::Cancelled) => said.push(Said::Close),
            None => {}
        }

        let mut above = Placement::new(Rect::from_min_max(
            bounds.min,
            egui::pos2(bounds.max.x, typed.rect.top()),
        ));
        above.position = Position::FullPane;
        let reading = self.reading && !disabled;
        if self.output.show(ctx, above, appearance, !reading) == Some(OutputEvent::Cancelled) {
            self.reading = false;
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfm_egui::copy_document::CopyDocument;

    fn look() -> Look {
        Look::new(
            "Claude",
            egui::Color32::RED,
            egui::Color32::GREEN,
            Default::default(),
        )
    }

    fn draft(part: usize) -> Draft {
        Draft {
            message: "m1".into(),
            part,
        }
    }

    fn entry(kind: Kind) -> Event {
        Event::Entry {
            entry: Entry::of(kind),
            draft: None,
        }
    }

    fn lines(heard: &Heard) -> Vec<String> {
        let layout = heard
            .document(&look())
            .layout(200, &nfm_egui::Cancellation::never())
            .unwrap();
        (0..layout.total_rows() as u64)
            .map(|y| {
                layout
                    .text_row(y)
                    .unwrap()
                    .unwrap()
                    .text
                    .text
                    .trim_end()
                    .to_owned()
            })
            .filter(|line| !line.is_empty())
            .collect()
    }

    #[test]
    fn what_is_being_done_shows_only_while_it_is() {
        let mut heard = Heard::default();
        let call = |id: &str, file: &str| {
            entry(Kind::ToolCall {
                id: id.into(),
                name: "Read".into(),
                input: serde_json_value(file),
            })
        };
        heard.hear(false, true, vec![entry(Kind::Prompt("look".into()))]);
        assert_eq!(lines(&heard), ["▍You", "look", "▍Claude", "Working…"]);

        heard.hear(
            false,
            true,
            vec![Event::Began {
                draft: draft(0),
                parent: None,
                part: Part::Thinking,
            }],
        );
        assert_eq!(lines(&heard)[3..], ["Thinking…"]);

        let began = Event::Began {
            draft: draft(1),
            parent: None,
            part: Part::ToolCall {
                id: "t1".into(),
                name: "Read".into(),
            },
        };
        heard.hear(false, true, vec![Event::Dropped { draft: draft(0) }, began]);
        assert_eq!(lines(&heard)[3..], ["→ Read…"]);

        let whole = Event::Entry {
            entry: Entry::of(Kind::ToolCall {
                id: "t1".into(),
                name: "Read".into(),
                input: serde_json_value("a.rs"),
            }),
            draft: Some(draft(1)),
        };
        heard.hear(false, true, vec![whole, call("t2", "b.rs")]);
        assert_eq!(lines(&heard)[3..], ["→ Read a.rs", "→ Read b.rs"]);

        let result = |call: &str| {
            entry(Kind::ToolResult {
                call: call.into(),
                text: "…".into(),
                failed: false,
            })
        };
        heard.hear(false, true, vec![result("t1")]);
        assert_eq!(lines(&heard)[3..], ["→ Read b.rs"]);

        // The reply is there as it is written, and what was done is not.
        let writes = vec![
            result("t2"),
            Event::Began {
                draft: draft(0),
                parent: None,
                part: Part::Reply,
            },
            Event::Wrote {
                draft: draft(0),
                text: "Two fi".into(),
            },
        ];
        heard.hear(false, true, writes);
        assert_eq!(lines(&heard), ["▍You", "look", "▍Claude", "Two fi"]);
        let reply = Event::Entry {
            entry: Entry::of(Kind::Reply("Two files.".into())),
            draft: Some(draft(0)),
        };
        heard.hear(false, false, vec![reply, Event::Ended(Default::default())]);
        assert_eq!(lines(&heard), ["▍You", "look", "▍Claude", "Two files."]);
        assert!(heard.doing().is_empty());
    }

    fn serde_json_value(file: &str) -> nfm_transcript::Value {
        let mut input = nfm_transcript::Value::Object(Default::default());
        input["file_path"] = file.into();
        input
    }

    #[test]
    fn an_agent_and_a_tool_that_waits_are_told_of_until_they_are_over() {
        let mut heard = Heard::default();
        let task = |doing: &str, state| Event::Task {
            call: "t9".into(),
            doing: doing.into(),
            state,
        };
        let asks = Event::Asks {
            request: "r1".into(),
            tool: "Write".into(),
            input: nfm_transcript::Value::Null,
            description: "c.txt".into(),
            call: Some("t10".into()),
            parent: Some("t9".into()),
            suggestions: nfm_transcript::Value::Null,
        };
        let call = entry(Kind::ToolCall {
            id: "t9".into(),
            name: "Agent".into(),
            input: nfm_transcript::Value::Null,
        });
        heard.hear(
            false,
            true,
            vec![
                call,
                task("Create c.txt", TaskState::Started),
                task("Writing c.txt", TaskState::Working),
                asks,
            ],
        );
        assert_eq!(
            heard.doing(),
            ["◦ Writing c.txt", "? Write c.txt: waits to be let run"]
        );
        assert_eq!(heard.asks(), Some(("r1", "Write c.txt")));
        heard.hear(
            false,
            true,
            vec![Event::Answered {
                request: "r1".into(),
                error: None,
            }],
        );
        heard.hear(
            false,
            false,
            vec![task("done", TaskState::Ended("completed".into()))],
        );
        assert_eq!(heard.asks(), None);
        // All of it again, for a page that joins late, starts from nothing.
        heard.hear(true, false, vec![entry(Kind::Prompt("again".into()))]);
        assert_eq!(lines(&heard), ["▍You", "again"]);
    }

    fn draw(ctx: &Context, chat: &mut Chat, events: Vec<Input>) -> Vec<Said> {
        let mut said = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            said.extend(chat.show(&ctx, ctx.content_rect(), &Appearance::default(), false));
        });
        frame.textures_delta.clear();
        said
    }

    fn key(key: Key) -> Input {
        Input::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn chat() -> Chat {
        Chat::new(
            "test-chat",
            ChatConfig {
                look: look(),
                placeholder: String::new(),
            },
        )
    }

    #[test]
    fn what_is_typed_is_a_prompt_and_escape_stops_a_turn_or_closes() {
        let ctx = Context::default();
        let mut chat = chat();
        draw(&ctx, &mut chat, vec![]);
        draw(&ctx, &mut chat, vec![Input::Text("hello".into())]);
        assert_eq!(
            draw(&ctx, &mut chat, vec![key(Key::Enter)]),
            [Said::Prompt("hello".into())]
        );
        // Entered, it is gone from the line: Enter again says nothing.
        assert_eq!(draw(&ctx, &mut chat, vec![key(Key::Enter)]), []);

        chat.hear(false, true, vec![entry(Kind::Prompt("hello".into()))]);
        assert_eq!(
            draw(&ctx, &mut chat, vec![key(Key::Escape)]),
            [Said::Interrupt]
        );
        chat.hear(false, false, vec![Event::Ended(Default::default())]);
        assert_eq!(draw(&ctx, &mut chat, vec![key(Key::Escape)]), [Said::Close]);
    }

    #[test]
    fn a_tool_that_waits_is_answered_with_a_key_unless_something_is_typed() {
        let ctx = Context::default();
        let mut chat = chat();
        let asks = Event::Asks {
            request: "r1".into(),
            tool: "Write".into(),
            input: nfm_transcript::Value::Null,
            description: "a.txt".into(),
            call: None,
            parent: None,
            suggestions: nfm_transcript::Value::Null,
        };
        chat.hear(false, true, vec![asks]);
        draw(&ctx, &mut chat, vec![]);
        let allowed = Said::Allow {
            request: "r1".into(),
            always: true,
        };
        assert_eq!(
            draw(&ctx, &mut chat, vec![Input::Text("a".into())]),
            [allowed]
        );
        // The key is the answer, and is not typed.
        assert_eq!(chat.prompt.text(), "");
        // With something typed, the same key is a letter of it.
        draw(&ctx, &mut chat, vec![Input::Text("w".into())]);
        assert_eq!(draw(&ctx, &mut chat, vec![Input::Text("a".into())]), []);
        assert_eq!(chat.prompt.text(), "wa");
    }

    #[test]
    fn page_up_reads_the_conversation_and_escape_goes_back_to_typing() {
        let ctx = Context::default();
        let mut chat = chat();
        chat.hear(
            false,
            false,
            vec![
                entry(Kind::Prompt("hello".into())),
                entry(Kind::Reply("Hi.".into())),
            ],
        );
        draw(&ctx, &mut chat, vec![]);
        assert!(!chat.is_reading());
        draw(&ctx, &mut chat, vec![key(Key::PageUp)]);
        assert!(chat.is_reading());
        // What is typed while reading moves the cursor, and is no prompt.
        draw(&ctx, &mut chat, vec![Input::Text("k".into()), key(Key::K)]);
        assert_eq!(chat.prompt.text(), "");
        assert_eq!(draw(&ctx, &mut chat, vec![key(Key::Escape)]), []);
        assert!(!chat.is_reading());
    }
}
