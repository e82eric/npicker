//! What was said in a conversation with an agent, apart from how it is shown:
//! the entries of a transcript, oldest first, and readers of the agents' own
//! records of them. Nothing here draws, so a program with no window can hold
//! a conversation as these.
pub mod claude;

pub use serde_json::Value;

/// One thing said or done in a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The record's own name for it, where it has one.
    pub id: Option<String>,
    /// The tool call that started the agent this came from: `None` for what
    /// the conversation's own agent and the person said.
    pub parent: Option<String>,
    /// When, as the record wrote it.
    pub time: Option<String>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// What the person typed.
    Prompt(String),
    /// What the person pasted into a prompt, as it was. It is part of the
    /// prompt of the same record: what was typed before it comes before it,
    /// and what was typed after it after.
    Pasted(String),
    /// The person stopped the turn under way.
    Interrupted,
    /// What the agent said, as markdown.
    Reply(String),
    /// What the agent thought before it answered.
    Thinking(String),
    /// The agent used a tool. `id` is what its result names it by.
    ToolCall {
        id: String,
        name: String,
        input: Value,
    },
    /// What a tool gave back to the call `call`.
    ToolResult {
        call: String,
        text: String,
        failed: bool,
    },
}

impl Entry {
    /// An entry of the conversation's own agent, with no name or time.
    pub fn of(kind: Kind) -> Self {
        Self {
            id: None,
            parent: None,
            time: None,
            kind,
        }
    }
}

/// A tool call in a few words: the tool's name and the first line of what it
/// acted on, such as `Edit src/bar.rs`.
pub fn tool_summary(name: &str, input: &Value) -> String {
    let target = [
        "file_path",
        "command",
        "pattern",
        "path",
        "url",
        "description",
    ]
    .iter()
    .find_map(|key| input[*key].as_str())
    .unwrap_or_default();
    let target = target.lines().next().unwrap_or_default();
    format!("{name} {target}").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_call_is_its_name_and_the_first_line_of_what_it_acted_on() {
        let call =
            |name: &str, json: &str| tool_summary(name, &serde_json::from_str(json).unwrap());
        assert_eq!(
            call("Edit", r#"{"file_path":"src/bar.rs"}"#),
            "Edit src/bar.rs"
        );
        assert_eq!(
            call("Bash", r#"{"command":"cargo test\ncargo fmt"}"#),
            "Bash cargo test"
        );
        assert_eq!(call("Tool", "{}"), "Tool");
    }
}
