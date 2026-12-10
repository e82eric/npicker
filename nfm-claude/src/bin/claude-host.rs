//! Tries a `Host` from a terminal: what is typed is said to Claude Code, and
//! what it says is printed an event to a line. For seeing what Claude Code
//! does, not for use.
//!
//!   claude-host [--model M] [--cwd DIR] [--resume ID] [--mode MODE]
//!               [--record FILE] [-- more arguments for claude]
//!
//! A line typed is a prompt, unless it is one of:
//!
//!   :i            stop the turn under way
//!   :y            let the tool that last asked run
//!   :Y            let it run, and add the rules Claude Code offered with it
//!   :n [why]      refuse it
//!   :wait WHAT    read no more lines until WHAT is heard: `asks`, `ended`,
//!                 `began`, or `started`. For lines that come from a file.
//!   :sleep MS     read no more lines for that long
//!   :q            end Claude Code and leave
//!
//! At the end of what is typed, Claude Code is left to finish its turn.
use nfm_claude::{Event, Heard, Host, Kind, Options, Value};
use std::io::BufRead;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

/// A line of `text` no longer than fits a terminal, with its line breaks shown.
fn short(text: &str) -> String {
    let text = text.replace('\n', "\\n");
    match text.char_indices().nth(140) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

/// What kind of event `:wait` names, and prints an event.
fn show(event: &Event) -> &'static str {
    match event {
        Event::Started(session) => {
            println!(
                "started  session {} model {} mode {} ({} tools, {} commands)",
                session.id,
                session.model,
                session.permission_mode,
                session.tools.len(),
                session.commands.len()
            );
            "started"
        }
        Event::Began {
            draft,
            parent,
            part,
        } => {
            println!(
                "began    {}#{} {:?} parent {:?}",
                draft.message, draft.part, part, parent
            );
            "began"
        }
        Event::Wrote { draft, text } => {
            println!("wrote    {}#{} {}", draft.message, draft.part, short(text));
            "wrote"
        }
        Event::Entry { entry, draft } => {
            let what = match &entry.kind {
                Kind::Prompt(text) => format!("prompt   {}", short(text)),
                Kind::Reply(text) => format!("reply    {}", short(text)),
                Kind::Thinking(text) => format!("thinking {}", short(text)),
                Kind::Interrupted => "interrupted".to_owned(),
                Kind::ToolCall { id, name, input } => {
                    format!("call     {name} {id} {}", short(&input.to_string()))
                }
                Kind::ToolResult { call, text, failed } => {
                    format!("result   {call} failed {failed} {}", short(text))
                }
            };
            let of = draft
                .as_ref()
                .map(|draft| format!(" (of {}#{})", draft.message, draft.part))
                .unwrap_or_default();
            println!("entry    {what} parent {:?}{of}", entry.parent);
            "entry"
        }
        Event::Dropped { draft } => {
            println!("dropped  {}#{}", draft.message, draft.part);
            "dropped"
        }
        Event::Task { call, doing, state } => {
            println!("task     {call} {state:?} {}", short(doing));
            "task"
        }
        Event::Status(status) => {
            println!("status   {status}");
            "status"
        }
        Event::Asks {
            request,
            tool,
            input,
            description,
            call,
            parent,
            suggestions,
        } => {
            println!(
                "asks     {request} {tool} ({description}) {} call {call:?} parent {parent:?} offers {}",
                short(&input.to_string()),
                short(&suggestions.to_string())
            );
            "asks"
        }
        Event::Answered { request, error } => {
            println!("answered {request} error {error:?}");
            "answered"
        }
        Event::Ended(ended) => {
            println!(
                "ended    ok {} why {} in {} ms, ${:.4}: {}",
                ended.ok,
                ended.why,
                ended.milliseconds,
                ended.cost_usd,
                short(&ended.said)
            );
            "ended"
        }
    }
}

fn main() {
    let mut options = Options::default();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().expect("a value after the option");
        match argument.as_str() {
            "--model" => options.model = Some(value()),
            "--cwd" => options.cwd = Some(value().into()),
            "--resume" => options.resume = Some(value()),
            "--mode" => options.permission_mode = Some(value()),
            "--record" => options.record = Some(value().into()),
            "--" => options.arguments.extend(arguments.by_ref()),
            other => panic!("unknown option {other}"),
        }
    }
    let (host, heard) = Host::start(options).expect("starting claude");

    // Events are printed as they come; the lines typed sometimes wait for one.
    let (kinds, heard_kinds) = channel::<&'static str>();
    let asked: Arc<Mutex<Option<(String, Value, Value)>>> = Arc::default();
    let asks = asked.clone();
    let printer = std::thread::spawn(move || {
        for heard in heard {
            match heard {
                Heard::Event(event) => {
                    if let Event::Asks {
                        request,
                        input,
                        suggestions,
                        ..
                    } = &event
                    {
                        *asks.lock().unwrap() =
                            Some((request.clone(), input.clone(), suggestions.clone()));
                    }
                    let _ = kinds.send(show(&event));
                }
                Heard::Gone { code, errors } => {
                    println!("gone     code {code:?} {}", short(&errors));
                    break;
                }
            }
        }
    });
    let wait = |heard: &Receiver<&'static str>, what: &str| {
        while let Ok(kind) = heard.recv() {
            if kind == what {
                break;
            }
        }
    };

    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let line = line.trim_end();
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        let said = match command {
            "" => Ok(()),
            ":q" => std::process::exit(0),
            ":i" => host
                .interrupt()
                .map(|request| println!("(interrupt is {request})")),
            ":y" | ":Y" | ":n" => match asked.lock().unwrap().take() {
                Some((request, input, _)) if command == ":y" => {
                    host.allow(&request, &input, &Value::Null)
                }
                Some((request, input, rules)) if command == ":Y" => {
                    host.allow(&request, &input, &rules)
                }
                Some((request, _, _)) => {
                    host.deny(&request, if rest.is_empty() { "No." } else { rest })
                }
                None => {
                    println!("(nothing has asked)");
                    Ok(())
                }
            },
            ":wait" => {
                wait(&heard_kinds, rest);
                Ok(())
            }
            ":sleep" => {
                std::thread::sleep(std::time::Duration::from_millis(rest.parse().unwrap_or(0)));
                Ok(())
            }
            _ => host.prompt(line),
        };
        if let Err(error) = said {
            println!("(not said: {error})");
        }
    }
    host.finish();
    let _ = printer.join();
}
