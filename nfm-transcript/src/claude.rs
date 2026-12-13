//! Claude Code's record of a session: the file of JSON lines it keeps under
//! `~/.claude/projects`, one line to a message or to a note of its own.
use crate::{Entry, Kind};
use serde_json::Value;

/// The conversation in a session file's text. Lines that are not messages,
/// and messages that are Claude Code's own notes, are left out, as are those
/// of subagents the file marks as such.
pub fn session(text: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        message(&record, &mut entries);
    }
    entries
}

/// Adds what one record of a session says to `entries`: nothing, for a
/// record that is no message of the conversation.
pub fn message(record: &Value, entries: &mut Vec<Entry>) {
    // Not said by either: a subagent's in a session file, Claude Code's notes,
    // and the summary it writes in place of a conversation grown too long.
    let unsaid = ["isSidechain", "isMeta", "isSynthetic", "isCompactSummary"];
    if unsaid.iter().any(|mark| record[*mark] == true) {
        return;
    }
    let entry = |kind| Entry {
        id: record["uuid"].as_str().map(str::to_owned),
        parent: None,
        time: record["timestamp"].as_str().map(str::to_owned),
        kind,
    };
    let content = &record["message"]["content"];
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    match record["type"].as_str() {
        Some("user") => {
            match typed_prompt(record) {
                // Claude Code's note of it, written as if the person had.
                Some(note) if note.starts_with(INTERRUPTED) => {
                    entries.push(entry(Kind::Interrupted));
                }
                Some(prompt) => entries.extend(pieces(&prompt).into_iter().map(entry)),
                None => {}
            }
            for block in blocks.iter().filter(|block| block["type"] == "tool_result") {
                entries.push(entry(Kind::ToolResult {
                    call: block["tool_use_id"].as_str().unwrap_or_default().to_owned(),
                    text: result_text(&block["content"]),
                    failed: block["is_error"] == true,
                }));
            }
        }
        Some("assistant") => {
            for block in blocks {
                let text = |key: &str| {
                    block[key]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .map(str::to_owned)
                };
                let kind = match block["type"].as_str() {
                    Some("text") => text("text").map(Kind::Reply),
                    Some("thinking") => text("thinking").map(Kind::Thinking),
                    Some("tool_use") => Some(Kind::ToolCall {
                        id: block["id"].as_str().unwrap_or_default().to_owned(),
                        name: block["name"].as_str().unwrap_or("Tool").to_owned(),
                        input: block["input"].clone(),
                    }),
                    _ => None,
                };
                entries.extend(kind.map(entry));
            }
        }
        _ => {}
    }
}

/// A prompt as what was typed and what was pasted into it, in order. Claude
/// Code keeps a paste between tags that name it, such as
/// `<pasted_content id="48aa">` and `</pasted_content id="48aa">`.
fn pieces(prompt: &str) -> Vec<Kind> {
    const OPEN: &str = "<pasted_content";
    let mut pieces = Vec::new();
    let typed = |text: &str, pieces: &mut Vec<Kind>| {
        if !text.trim().is_empty() {
            pieces.push(Kind::Prompt(text.trim().to_owned()));
        }
    };
    let mut rest = prompt;
    loop {
        // Where a paste's tag starts, its text starts and ends, and what
        // is after it starts.
        let paste = rest.find(OPEN).and_then(|at| {
            let start = at + rest[at..].find('>')? + 1;
            let close = format!("</pasted_content{}>", &rest[at + OPEN.len()..start - 1]);
            let end = start + rest[start..].find(&close)?;
            Some((at, start, end, end + close.len()))
        });
        let Some((at, start, end, after)) = paste else {
            break;
        };
        typed(&rest[..at], &mut pieces);
        // Its lines keep what they start with.
        let pasted = rest[start..end].trim_matches(['\r', '\n']);
        if !pasted.trim().is_empty() {
            pieces.push(Kind::Pasted(pasted.to_owned()));
        }
        rest = &rest[after..];
    }
    typed(rest, &mut pieces);
    pieces
}

/// How Claude Code's note that the person stopped a turn starts: it goes on
/// `]`, or ` for tool use]`.
const INTERRUPTED: &str = "[Request interrupted by user";

/// What a tool gave back: its text, or the text blocks of it. Pictures and
/// the like are left out.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The prompt in a `user` record, if a person typed it. Claude delivers task
/// notifications as messages too; newer sessions mark who a message came
/// from.
pub fn typed_prompt(record: &Value) -> Option<String> {
    let from_person = record["origin"]["kind"]
        .as_str()
        .is_none_or(|kind| kind == "human");
    prompt(&record["message"]["content"]).filter(|_| from_person)
}

/// The text of a prompt the person typed: a string, or text blocks without tool
/// results. A slash command shows as its name and arguments, and its output and
/// Claude's notes are left out.
fn prompt(content: &Value) -> Option<String> {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            if blocks.iter().any(|block| block["type"] == "tool_result") {
                return None;
            }
            blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    if let Some(command) = tagged(text, "command-name") {
        let args = tagged(text, "command-args").unwrap_or_default();
        return Some(format!("{command} {args}").trim().to_owned());
    }
    if text.is_empty()
        || text.starts_with("<local-command")
        || text.starts_with("<system-reminder>")
    {
        return None;
    }
    Some(text.to_owned())
}

fn tagged<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = text[start..].find(&format!("</{tag}>"))? + start;
    Some(text[start..end].trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_its_prompts_replies_thoughts_and_tool_calls_in_order() {
        let text = [
            r#"{"type":"user","uuid":"u1","timestamp":"2026-11-12T05:45:25.100Z","message":{"content":"fix the bar\nplease"}}"#,
            r#"{"type":"assistant","uuid":"a1","message":{"content":[{"type":"thinking","thinking":"Where is it?"},{"type":"text","text":"Looking at **it**."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"src/bar.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"ok"}]}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"no such file","is_error":true}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"subagent"}]}}"#,
            r#"{"type":"user","isMeta":true,"message":{"content":"caveat"}}"#,
            r#"{"type":"user","origin":{"kind":"task-notification"},"message":{"content":"<task-notification>done</task-notification>"}}"#,
            r#"{"type":"user","message":{"content":"<command-name>/clear</command-name><command-args></command-args>"}}"#,
            r#"{"type":"mode","mode":"normal"}"#,
            "{",
        ]
        .join("\n");
        let entries = session(&text);
        let kinds: Vec<_> = entries.iter().map(|entry| entry.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                Kind::Prompt("fix the bar\nplease".into()),
                Kind::Thinking("Where is it?".into()),
                Kind::Reply("Looking at **it**.".into()),
                Kind::ToolCall {
                    id: "t1".into(),
                    name: "Edit".into(),
                    input: serde_json::json!({"file_path": "src/bar.rs"}),
                },
                Kind::ToolResult {
                    call: "t1".into(),
                    text: "ok".into(),
                    failed: false,
                },
                Kind::ToolResult {
                    call: "t2".into(),
                    text: "no such file".into(),
                    failed: true,
                },
                Kind::Prompt("/clear".into()),
            ]
        );
        assert_eq!(entries[0].id.as_deref(), Some("u1"));
        assert_eq!(entries[0].time.as_deref(), Some("2026-11-12T05:45:25.100Z"));
        assert_eq!(entries[2].id.as_deref(), Some("a1"));
        assert!(entries.iter().all(|entry| entry.parent.is_none()));
    }

    #[test]
    fn the_summary_of_a_conversation_grown_too_long_is_left_out() {
        let text = [
            r#"{"type":"user","uuid":"u1","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"content":"This session is being continued from a previous conversation."}}"#,
            r#"{"type":"user","uuid":"u2","message":{"content":"[Request interrupted by user]"}}"#,
            r#"{"type":"user","uuid":"u3","message":{"content":"carry on"}}"#,
        ]
        .join("\n");
        let kinds: Vec<Kind> = session(&text).into_iter().map(|entry| entry.kind).collect();
        assert_eq!(kinds, [Kind::Interrupted, Kind::Prompt("carry on".into())]);
    }

    #[test]
    fn what_was_pasted_into_a_prompt_is_apart_from_what_was_typed() {
        let record = serde_json::json!({
            "type": "user",
            "uuid": "u1",
            "message": {"content": "what does this do?\n\n<pasted_content id=\"48aa\">\n    fn a() {\n        b()\n    }\n</pasted_content id=\"48aa\">\n\nand this\n<pasted_content id=\"9c\">x</pasted_content id=\"9c\">"}
        });
        let mut entries = Vec::new();
        message(&record, &mut entries);
        // Every piece is of the one record.
        assert!(entries.iter().all(|entry| entry.id.as_deref() == Some("u1")));
        let kinds: Vec<Kind> = entries.into_iter().map(|entry| entry.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Prompt("what does this do?".into()),
                Kind::Pasted("    fn a() {\n        b()\n    }".into()),
                Kind::Prompt("and this".into()),
                Kind::Pasted("x".into()),
            ]
        );
        // A tag that is only spoken of is typed like the rest.
        assert_eq!(
            pieces("what is a <pasted_content> tag?"),
            [Kind::Prompt("what is a <pasted_content> tag?".into())]
        );
    }

    #[test]
    fn notes_and_command_output_are_not_prompts() {
        let string = |text: &str| Value::String(text.into());
        assert_eq!(
            prompt(&string("<local-command-stdout>x</local-command-stdout>")),
            None
        );
        assert_eq!(
            prompt(&string("<system-reminder>x</system-reminder>")),
            None
        );
        assert_eq!(prompt(&string("  ")), None);
        assert_eq!(
            prompt(&string(
                "<command-name>/model</command-name><command-args>opus</command-args>"
            )),
            Some("/model opus".into())
        );
        let blocks =
            serde_json::json!([{"type": "text", "text": "one"}, {"type": "text", "text": "two"}]);
        assert_eq!(prompt(&blocks), Some("one\ntwo".into()));
    }
}
