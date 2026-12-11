//! What Claude Code prints as it runs without its own window, and what it
//! reads: one JSON object to a line each way
//! (`claude -p --input-format stream-json --output-format stream-json`).
//!
//! A [`Stream`] turns the lines printed into [`Event`]s. The functions that
//! end in `_line` write the lines Claude Code reads. Nothing here starts
//! Claude Code or holds its pipes.
//!
//! The lines are as Claude Code 2.1 writes them. A line this does not know
//! gives no event, so a Claude Code that says more shows less, not an error.
use crate::Entry;
#[cfg(test)]
use crate::Kind;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// How the session is set up, which Claude Code says first.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Session {
    /// What `--resume` takes to go on with the conversation.
    pub id: String,
    pub model: String,
    pub cwd: String,
    /// Who is asked before a tool is used: `default`, `acceptEdits`, ...
    pub permission_mode: String,
    pub tools: Vec<String>,
    /// The commands a prompt can start with `/`, without the `/`.
    pub commands: Vec<String>,
}

/// A part of a message that is still being written: which message, and
/// which of its parts, counted from 0.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    pub message: String,
    pub part: usize,
}

/// What a draft is of.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Part {
    Reply,
    Thinking,
    /// A tool is being called: its input is still being written.
    ToolCall {
        id: String,
        name: String,
    },
}

/// Where an agent Claude started has got to.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TaskState {
    Started,
    Working,
    /// Over, in Claude Code's word for how: `completed`, `failed`, ...
    Ended(String),
}

/// How a turn ended.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Ended {
    /// False when the turn ended in an error.
    pub ok: bool,
    /// Why it ended, in Claude Code's word: `completed`, `interrupted`, ...
    pub why: String,
    /// The last thing said, or the error.
    pub said: String,
    pub milliseconds: u64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Event {
    Started(Session),
    /// A part of a message has begun to be written. `parent` is the tool
    /// call that started the agent writing it, as an entry's is.
    Began {
        draft: Draft,
        parent: Option<String>,
        part: Part,
    },
    /// More of a draft's text: of a reply or of what is thought. A tool
    /// call's input is not given piece by piece.
    Wrote {
        draft: Draft,
        text: String,
    },
    /// Something was said or done, whole. `draft` is the draft it is the
    /// whole of, if it was written piece by piece.
    Entry {
        entry: Entry,
        draft: Option<Draft>,
    },
    /// A draft ended with nothing to show for it, such as thinking that is
    /// not told.
    Dropped {
        draft: Draft,
    },
    /// What Claude Code is doing between messages: `requesting`,
    /// `compacting`, ...
    Status(String),
    /// News of an agent Claude started with the tool call `call`, which may
    /// work on after the turn that started it has ended. `doing` is what it
    /// is for, or what it is at, in a few words.
    Task {
        call: String,
        doing: String,
        state: TaskState,
    },
    /// A tool waits for the person's leave. `request` is what the answer
    /// names: see `allow_line` and `deny_line`.
    Asks {
        request: String,
        tool: String,
        input: Value,
        /// What it would act on, in a few words, where Claude Code says.
        description: String,
        /// The tool call, as its entry names it.
        call: Option<String>,
        parent: Option<String>,
        /// Rules Claude Code offers to add so that the like is not asked
        /// again, as it wrote them: `allow_line` takes them back.
        suggestions: Value,
    },
    /// Claude Code answered something it was asked with a `*_line`, named
    /// by the request given there.
    Answered {
        request: String,
        error: Option<String>,
    },
    Ended(Ended),
}

/// Reads the lines Claude Code prints, in order.
#[derive(Default)]
pub struct Stream {
    /// How many whole parts each message being written has had, which is
    /// the next one's place in it.
    parts: HashMap<String, usize>,
    /// The drafts begun and not yet whole.
    open: HashSet<Draft>,
    /// The tool call that started each agent, by the agent's own name.
    agents: HashMap<String, String>,
}

impl Stream {
    pub fn new() -> Self {
        Self::default()
    }

    /// What one line says: nothing, for a line that is not JSON or that
    /// this does not know.
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let parent = record["parent_tool_use_id"].as_str().map(str::to_owned);
        match record["type"].as_str() {
            Some("system") => match record["subtype"].as_str() {
                Some("init") => {
                    let names = |value: &Value| {
                        value
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|name| name.as_str().map(str::to_owned))
                            .collect()
                    };
                    vec![Event::Started(Session {
                        id: text(&record["session_id"]),
                        model: text(&record["model"]),
                        cwd: text(&record["cwd"]),
                        permission_mode: text(&record["permissionMode"]),
                        tools: names(&record["tools"]),
                        commands: names(&record["slash_commands"]),
                    })]
                }
                Some(kind @ ("task_started" | "task_progress" | "task_notification")) => {
                    let Some(call) = record["tool_use_id"].as_str() else {
                        return Vec::new();
                    };
                    if let Some(agent) = record["task_id"].as_str() {
                        self.agents.insert(agent.to_owned(), call.to_owned());
                    }
                    let (state, doing) = match kind {
                        "task_started" => (TaskState::Started, &record["description"]),
                        "task_progress" => (TaskState::Working, &record["description"]),
                        _ => (
                            TaskState::Ended(text(&record["status"])),
                            &record["summary"],
                        ),
                    };
                    vec![Event::Task {
                        call: call.to_owned(),
                        doing: text(doing),
                        state,
                    }]
                }
                Some("status") => record["status"]
                    .as_str()
                    .map(|status| Event::Status(status.to_owned()))
                    .into_iter()
                    .collect(),
                _ => Vec::new(),
            },
            Some("stream_event") => self.partial(&record, parent),
            Some("assistant") => self.whole(&record),
            Some("user") => {
                let mut entries = Vec::new();
                super::message(&record, &mut entries);
                entries
                    .into_iter()
                    .map(|entry| Event::Entry { entry, draft: None })
                    .collect()
            }
            Some("control_request") => {
                let request = &record["request"];
                match request["subtype"].as_str() {
                    Some("can_use_tool") => vec![Event::Asks {
                        request: text(&record["request_id"]),
                        tool: text(&request["tool_name"]),
                        input: request["input"].clone(),
                        description: text(&request["description"]),
                        suggestions: request["permission_suggestions"].clone(),
                        call: request["tool_use_id"].as_str().map(str::to_owned),
                        // An agent's tool is asked for in the agent's name.
                        parent: request["agent_id"]
                            .as_str()
                            .and_then(|agent| self.agents.get(agent).cloned())
                            .or(parent),
                    }],
                    _ => Vec::new(),
                }
            }
            Some("control_response") => {
                let response = &record["response"];
                // An answer of the host's own to a tool, which Claude Code
                // prints back as it takes it.
                if response["response"]["behavior"].is_string() {
                    return Vec::new();
                }
                vec![Event::Answered {
                    request: text(&response["request_id"]),
                    error: (response["subtype"] == "error").then(|| text(&response["error"])),
                }]
            }
            Some("result") => {
                self.parts.clear();
                let mut events: Vec<_> = self
                    .open
                    .drain()
                    .map(|draft| Event::Dropped { draft })
                    .collect();
                let failed = record["is_error"] == true;
                events.push(Event::Ended(Ended {
                    ok: !failed,
                    why: record["terminal_reason"]
                        .as_str()
                        .or(record["subtype"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    said: text(&record["result"]),
                    milliseconds: record["duration_ms"].as_u64().unwrap_or(0),
                    cost_usd: record["total_cost_usd"].as_f64().unwrap_or(0.0),
                }));
                events
            }
            _ => Vec::new(),
        }
    }

    /// A piece of a message as it is written.
    fn partial(&mut self, record: &Value, parent: Option<String>) -> Vec<Event> {
        let event = &record["event"];
        let Some(message) = record["api_message_id"].as_str() else {
            return Vec::new();
        };
        let draft = || Draft {
            message: message.to_owned(),
            part: event["index"].as_u64().unwrap_or(0) as usize,
        };
        match event["type"].as_str() {
            Some("content_block_start") => {
                let block = &event["content_block"];
                let part = match block["type"].as_str() {
                    Some("text") => Part::Reply,
                    Some("thinking") => Part::Thinking,
                    Some("tool_use") => Part::ToolCall {
                        id: block["id"].as_str().unwrap_or_default().to_owned(),
                        name: block["name"].as_str().unwrap_or("Tool").to_owned(),
                    },
                    _ => return Vec::new(),
                };
                self.open.insert(draft());
                vec![Event::Began {
                    draft: draft(),
                    parent,
                    part,
                }]
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                let text = match delta["type"].as_str() {
                    Some("text_delta") => delta["text"].as_str(),
                    Some("thinking_delta") => delta["thinking"].as_str(),
                    _ => None,
                };
                match text {
                    Some(text) if !text.is_empty() && self.open.contains(&draft()) => {
                        vec![Event::Wrote {
                            draft: draft(),
                            text: text.to_owned(),
                        }]
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// A whole part of a message of Claude's. Claude Code prints a message a
    /// part at a time, in the order the parts were begun, so the part's
    /// place is how many the message has had.
    fn whole(&mut self, record: &Value) -> Vec<Event> {
        let draft = record["message"]["id"].as_str().map(|message| {
            let part = self.parts.entry(message.to_owned()).or_insert(0);
            let draft = Draft {
                message: message.to_owned(),
                part: *part,
            };
            *part += 1;
            draft
        });
        // A part never begun piece by piece completes no draft.
        let draft = draft.filter(|draft| self.open.remove(draft));
        let mut entries = Vec::new();
        super::message(record, &mut entries);
        match (entries.pop(), draft) {
            (Some(entry), draft) => vec![Event::Entry { entry, draft }],
            (None, Some(draft)) => vec![Event::Dropped { draft }],
            (None, None) => Vec::new(),
        }
    }
}

/// The line that says `text` as the person: a prompt, or a command that
/// starts with `/`.
pub fn prompt_line(text: &str) -> String {
    json!({"type": "user", "message": {"role": "user", "content": text}}).to_string()
}

/// The line that stops the turn under way. `request` is any name of the
/// caller's: Claude Code's answer names it.
pub fn interrupt_line(request: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": request,
        "request": {"subtype": "interrupt"},
    })
    .to_string()
}

/// The line that lets the tool of `Event::Asks` run, with the input it
/// asked for, or another the person changed it to. `rules` are those of the
/// event's `suggestions` to add, so that the like is not asked again: null
/// or an empty list for none.
pub fn allow_line(request: &str, input: &Value, rules: &Value) -> String {
    let mut response = json!({"behavior": "allow", "updatedInput": input});
    if rules.as_array().is_some_and(|rules| !rules.is_empty()) {
        response["updatedPermissions"] = rules.clone();
    }
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request,
            "response": response,
        },
    })
    .to_string()
}

/// The line that refuses the tool of `Event::Asks`. Claude is told `why`.
pub fn deny_line(request: &str, why: &str) -> String {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request,
            "response": {"behavior": "deny", "message": why},
        },
    })
    .to_string()
}

/// The kinds of the entries among `events`, for tests.
#[cfg(test)]
pub(crate) fn kinds(events: &[Event]) -> Vec<Kind> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Entry { entry, .. } => Some(entry.kind.clone()),
            _ => None,
        })
        .collect()
}

/// The lines here are Claude Code 2.1's, cut down to what is read of them.
#[cfg(test)]
mod tests {
    use super::*;

    fn heard(stream: &mut Stream, lines: &[&str]) -> Vec<Event> {
        lines.iter().flat_map(|line| stream.line(line)).collect()
    }

    fn draft(message: &str, part: usize) -> Draft {
        Draft {
            message: message.into(),
            part,
        }
    }

    #[test]
    fn a_reply_is_begun_written_and_then_whole_and_the_turn_ends() {
        let events = heard(
            &mut Stream::new(),
            &[
                r#"{"type":"system","subtype":"init","cwd":"C:\\work","session_id":"s1","tools":["Task","Bash"],"model":"claude-haiku-5-5","permissionMode":"default","slash_commands":["compact","model"]}"#,
                r#"{"type":"system","subtype":"status","status":"requesting","session_id":"s1"}"#,
                r#"{"type":"user","message":{"role":"user","content":"say hello"},"parent_tool_use_id":null,"uuid":"u1","timestamp":"2026-12-10T07:44:17.729Z","isReplay":true}"#,
                r#"{"type":"stream_event","event":{"type":"message_start","message":{}},"api_message_id":"m1","parent_tool_use_id":null}"#,
                r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"api_message_id":"m1","parent_tool_use_id":null}"#,
                r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello "}},"api_message_id":"m1","parent_tool_use_id":null}"#,
                r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"there"}},"api_message_id":"m1","parent_tool_use_id":null}"#,
                r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"hello there"}]},"parent_tool_use_id":null,"uuid":"a1","timestamp":"2026-12-10T07:44:18Z"}"#,
                r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0},"api_message_id":"m1","parent_tool_use_id":null}"#,
                r#"{"type":"rate_limit_event","rate_limit_info":{}}"#,
                r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":2271,"result":"hello there","terminal_reason":"completed","total_cost_usd":0.0032}"#,
                "not json",
            ],
        );
        let said = |text: &str| Event::Wrote {
            draft: draft("m1", 0),
            text: text.into(),
        };
        assert_eq!(
            events,
            [
                Event::Started(Session {
                    id: "s1".into(),
                    model: "claude-haiku-5-5".into(),
                    cwd: "C:\\work".into(),
                    permission_mode: "default".into(),
                    tools: vec!["Task".into(), "Bash".into()],
                    commands: vec!["compact".into(), "model".into()],
                }),
                Event::Status("requesting".into()),
                Event::Entry {
                    entry: Entry {
                        id: Some("u1".into()),
                        parent: None,
                        time: Some("2026-12-10T07:44:17.729Z".into()),
                        kind: Kind::Prompt("say hello".into()),
                    },
                    draft: None,
                },
                Event::Began {
                    draft: draft("m1", 0),
                    parent: None,
                    part: Part::Reply,
                },
                said("hello "),
                said("there"),
                Event::Entry {
                    entry: Entry {
                        id: Some("a1".into()),
                        parent: None,
                        time: Some("2026-12-10T07:44:18Z".into()),
                        kind: Kind::Reply("hello there".into()),
                    },
                    draft: Some(draft("m1", 0)),
                },
                Event::Ended(Ended {
                    ok: true,
                    why: "completed".into(),
                    said: "hello there".into(),
                    milliseconds: 2271,
                    cost_usd: 0.0032,
                }),
            ]
        );
    }

    #[test]
    fn a_messages_parts_are_whole_in_the_order_begun_and_untold_thinking_is_dropped() {
        let mut stream = Stream::new();
        let events = heard(
            &mut stream,
            &[
                r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}},"api_message_id":"m2","parent_tool_use_id":null}"#,
                r#"{"type":"system","subtype":"thinking_tokens","estimated_tokens":50}"#,
                r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"thinking","thinking":"","signature":"CAQS"}]},"parent_tool_use_id":null,"uuid":"a2"}"#,
                r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"Read","input":{}}},"api_message_id":"m2","parent_tool_use_id":null}"#,
                r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file"}},"api_message_id":"m2","parent_tool_use_id":null}"#,
                r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"notes.txt"}}]},"parent_tool_use_id":null,"uuid":"a3"}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"1\talpha"}]},"parent_tool_use_id":null,"uuid":"u2"}"#,
            ],
        );
        assert_eq!(
            events[..4],
            [
                Event::Began {
                    draft: draft("m2", 0),
                    parent: None,
                    part: Part::Thinking,
                },
                Event::Dropped {
                    draft: draft("m2", 0)
                },
                Event::Began {
                    draft: draft("m2", 1),
                    parent: None,
                    part: Part::ToolCall {
                        id: "t1".into(),
                        name: "Read".into(),
                    },
                },
                Event::Entry {
                    entry: Entry {
                        id: Some("a3".into()),
                        parent: None,
                        time: None,
                        kind: Kind::ToolCall {
                            id: "t1".into(),
                            name: "Read".into(),
                            input: json!({"file_path": "notes.txt"}),
                        },
                    },
                    draft: Some(draft("m2", 1)),
                },
            ]
        );
        assert_eq!(
            kinds(&events[4..]),
            [Kind::ToolResult {
                call: "t1".into(),
                text: "1\talpha".into(),
                failed: false,
            }]
        );

        // A turn that ends with a draft begun and never whole drops it.
        let events = heard(
            &mut stream,
            &[
                r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"api_message_id":"m3","parent_tool_use_id":null}"#,
                r#"{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming","result":""}"#,
            ],
        );
        assert_eq!(
            events[1],
            Event::Dropped {
                draft: draft("m3", 0)
            }
        );
        let Event::Ended(ended) = &events[2] else {
            panic!("{events:?}")
        };
        assert_eq!((ended.ok, ended.why.as_str()), (false, "aborted_streaming"));
    }

    #[test]
    fn an_agents_messages_and_what_it_asks_name_the_call_that_started_it() {
        let mut stream = Stream::new();
        let events = heard(
            &mut stream,
            &[
                r#"{"type":"system","subtype":"task_started","task_id":"agent1","tool_use_id":"t9","description":"Create c.txt","subagent_type":"general-purpose","is_backgrounded":true}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"Write c.txt"}]},"parent_tool_use_id":"t9","uuid":"u3"}"#,
                r#"{"type":"assistant","message":{"id":"m4","content":[{"type":"tool_use","id":"t10","name":"Write","input":{"file_path":"c.txt","content":"3"}}]},"parent_tool_use_id":"t9","uuid":"a4"}"#,
                r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","input":{"file_path":"c.txt","content":"3"},"description":"c.txt","permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}],"tool_use_id":"t10","agent_id":"agent1"}}"#,
                r#"{"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{"behavior":"allow","updatedInput":{}}}}"#,
                r#"{"type":"system","subtype":"task_progress","task_id":"agent1","tool_use_id":"t9","description":"Writing c.txt"}"#,
                r#"{"type":"system","subtype":"task_updated","task_id":"agent1","patch":{"status":"completed"}}"#,
                r#"{"type":"system","subtype":"task_notification","task_id":"agent1","tool_use_id":"t9","status":"completed","summary":"done"}"#,
            ],
        );
        let task = |doing: &str, state| Event::Task {
            call: "t9".into(),
            doing: doing.into(),
            state,
        };
        assert_eq!(events[0], task("Create c.txt", TaskState::Started));
        // What the agent was told and what it did are its own, not the person's.
        for event in &events[1..3] {
            let Event::Entry { entry, .. } = event else {
                panic!("{event:?}")
            };
            assert_eq!(entry.parent.as_deref(), Some("t9"));
        }
        assert_eq!(
            events[3],
            Event::Asks {
                request: "r1".into(),
                tool: "Write".into(),
                input: json!({"file_path": "c.txt", "content": "3"}),
                description: "c.txt".into(),
                call: Some("t10".into()),
                parent: Some("t9".into()),
                suggestions: json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]),
            }
        );
        // The host's own answer, printed back, is no news.
        assert_eq!(
            events[4..],
            [
                task("Writing c.txt", TaskState::Working),
                task("done", TaskState::Ended("completed".into())),
            ]
        );
    }

    #[test]
    fn a_stopped_turn_says_so_and_claude_codes_own_notes_are_not_prompts() {
        let mut stream = Stream::new();
        let events = heard(
            &mut stream,
            &[
                r#"{"type":"control_response","response":{"subtype":"success","request_id":"host-1"}}"#,
                r#"{"type":"control_response","response":{"subtype":"error","request_id":"host-2","error":"no turn to stop"}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]},"parent_tool_use_id":null,"uuid":"u4"}"#,
                r#"{"type":"system","subtype":"status","status":"compacting"}"#,
                r#"{"type":"system","subtype":"status","status":null,"compact_result":"success"}"#,
                r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual"}}"#,
                r#"{"type":"user","message":{"role":"user","content":"This session is being continued from a previous conversation."},"parent_tool_use_id":null,"uuid":"u5","isReplay":false,"isSynthetic":true}"#,
                r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Compacted </local-command-stdout>"},"parent_tool_use_id":null,"uuid":"u6","isReplay":true}"#,
            ],
        );
        assert_eq!(
            events[..2],
            [
                Event::Answered {
                    request: "host-1".into(),
                    error: None,
                },
                Event::Answered {
                    request: "host-2".into(),
                    error: Some("no turn to stop".into()),
                },
            ]
        );
        assert_eq!(kinds(&events), [Kind::Interrupted]);
        assert_eq!(events[3], Event::Status("compacting".into()));
        assert_eq!(events.len(), 4);
    }

    #[test]
    fn what_is_said_to_claude_code_is_a_line_of_json_each() {
        let read = |line: String| {
            assert!(!line.contains('\n'));
            serde_json::from_str::<Value>(&line).unwrap()
        };
        assert_eq!(
            read(prompt_line("fix the bar\nplease")),
            json!({"type": "user", "message": {"role": "user", "content": "fix the bar\nplease"}})
        );
        assert_eq!(
            read(interrupt_line("host-1")),
            json!({"type": "control_request", "request_id": "host-1", "request": {"subtype": "interrupt"}})
        );
        let input = json!({"file_path": "a.txt"});
        let allowed = read(allow_line("r1", &input, &Value::Null));
        assert_eq!(
            allowed,
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": "r1",
                "response": {"behavior": "allow", "updatedInput": {"file_path": "a.txt"}}}})
        );
        assert_eq!(read(allow_line("r1", &input, &json!([]))), allowed);
        let rules = json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]);
        assert_eq!(
            read(allow_line("r1", &input, &rules))["response"]["response"]["updatedPermissions"],
            rules
        );
        assert_eq!(
            read(deny_line("r1", "Not now."))["response"]["response"],
            json!({"behavior": "deny", "message": "Not now."})
        );
    }
}
