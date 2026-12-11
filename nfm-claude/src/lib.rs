//! Runs Claude Code without its own window, for a program that shows the
//! conversation itself. A [`Host`] starts `claude`, says what the person
//! types to it, and gives what it says back as the events of
//! `nfm_transcript::claude::stream`. It has no window and draws nothing.
//!
//! ```no_run
//! use nfm_claude::{Heard, Host, Options};
//! let (host, heard) = Host::start(Options::default()).unwrap();
//! host.prompt("What is in this folder?").unwrap();
//! for heard in heard {
//!     match heard {
//!         Heard::Event(event) => println!("{event:?}"),
//!         Heard::Gone { .. } => break,
//!     }
//! }
//! ```
//!
//! Dropping the host ends Claude Code and what Claude Code itself started,
//! such as a command it left running.
mod tree;

pub use nfm_transcript::claude::stream::{Draft, Ended, Event, Part, Session, TaskState};
pub use nfm_transcript::{Entry, Kind, Value};

use nfm_transcript::claude::stream::{self, Stream};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// How Claude Code is started.
#[derive(Clone, Debug)]
pub struct Options {
    /// The program: `claude` unless told.
    pub program: String,
    /// The folder it works in; this program's own unless told.
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    /// The session to go on with, by `Session::id`.
    pub resume: Option<String>,
    /// Added to the end of what Claude is told it is.
    pub append_system_prompt: Option<String>,
    /// Who is asked before a tool is used: `default`, `acceptEdits`, `plan`,
    /// ... Claude Code's own unless told.
    pub permission_mode: Option<String>,
    /// A settings file, or settings as JSON.
    pub settings: Option<String>,
    /// Files, or JSON, that say the MCP servers Claude has.
    pub mcp_config: Vec<String>,
    /// More arguments, after the others.
    pub arguments: Vec<String>,
    /// Every line said to Claude Code and heard from it is added to this
    /// file as it passes: `> ` before one said, `< ` before one heard.
    pub record: Option<PathBuf>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            program: "claude".into(),
            cwd: None,
            model: None,
            resume: None,
            append_system_prompt: None,
            permission_mode: None,
            settings: None,
            mcp_config: Vec::new(),
            arguments: Vec::new(),
            record: None,
        }
    }
}
impl Options {
    /// The arguments Claude Code is started with.
    pub fn command_line(&self) -> Vec<String> {
        let mut arguments: Vec<String> = [
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            // Messages as they are written, not only once whole.
            "--include-partial-messages",
            // What the person said comes back in its place among the rest,
            // with the name Claude Code gave it.
            "--replay-user-messages",
            // A tool that needs the person's leave asks for it here; without
            // this it is refused at once.
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(str::to_owned)
        .into();
        let mut option = |name: &str, value: &Option<String>| {
            if let Some(value) = value {
                arguments.extend([name.to_owned(), value.clone()]);
            }
        };
        option("--model", &self.model);
        option("--resume", &self.resume);
        option("--append-system-prompt", &self.append_system_prompt);
        option("--permission-mode", &self.permission_mode);
        option("--settings", &self.settings);
        for config in &self.mcp_config {
            arguments.extend(["--mcp-config".to_owned(), config.clone()]);
        }
        arguments.extend(self.arguments.iter().cloned());
        arguments
    }
}

/// What a host hears.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    Event(Event),
    /// Claude Code has ended, and nothing more is heard. `code` is what it
    /// ended with, if it said; `errors` is the last it wrote besides its
    /// events, which says why when it ended on its own.
    Gone {
        code: Option<i32>,
        errors: String,
    },
}

/// The file every line is added to: see `Options::record`.
type Record = Arc<Mutex<Option<std::fs::File>>>;

fn record(record: &Record, mark: &str, line: &str) {
    if let Ok(mut file) = record.lock()
        && let Some(file) = file.as_mut()
    {
        let _ = writeln!(file, "{mark}{line}");
    }
}

/// A Claude Code that is running.
pub struct Host {
    child: Arc<Mutex<Child>>,
    /// Gone once nothing more is to be said: see `finish`.
    said: Mutex<Option<ChildStdin>>,
    record: Record,
    next_request: AtomicU64,
    /// Claude Code with what it started, where the system let them be
    /// kept together: ended when the host is dropped.
    _tree: Option<tree::Tree>,
}

/// How much of what Claude Code writes besides its events is kept, in bytes.
const ERRORS_KEPT: usize = 4096;

impl Host {
    /// Starts Claude Code. With the host comes what it says, in order,
    /// ending with `Heard::Gone`: the host can be shared among threads and
    /// what it says read on one of them.
    pub fn start(options: Options) -> std::io::Result<(Self, Receiver<Heard>)> {
        let mut command = Command::new(&options.program);
        command
            .args(options.command_line())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &options.cwd {
            command.current_dir(cwd);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window of its own, for a host that has none.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let file = match &options.record {
            Some(path) => Some(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)?,
            ),
            None => None,
        };
        let record: Record = Arc::new(Mutex::new(file));
        tree::apart(&mut command);
        let mut child = command.spawn()?;
        let tree = tree::Tree::of(&child).ok();
        let said = child.stdin.take().expect("stdin is piped");
        let printed = child.stdout.take().expect("stdout is piped");
        let errors = child.stderr.take().expect("stderr is piped");
        let child = Arc::new(Mutex::new(child));
        let (sender, heard) = channel();

        let kept = Arc::new(Mutex::new(String::new()));
        let keeps = kept.clone();
        let errors = std::thread::Builder::new()
            .name("nfm-claude-errors".into())
            .spawn(move || {
                for line in BufReader::new(errors).lines().map_while(Result::ok) {
                    let mut kept = keeps.lock().unwrap();
                    kept.push_str(&line);
                    kept.push('\n');
                    if kept.len() > ERRORS_KEPT {
                        let mut cut = kept.len() - ERRORS_KEPT;
                        while !kept.is_char_boundary(cut) {
                            cut += 1;
                        }
                        kept.drain(..cut);
                    }
                }
            })?;
        let (ended, recorded) = (child.clone(), record.clone());
        std::thread::Builder::new()
            .name("nfm-claude-heard".into())
            .spawn(move || hear(printed, sender, recorded, ended, errors, kept))?;
        let host = Self {
            child,
            said: Mutex::new(Some(said)),
            record,
            next_request: AtomicU64::new(1),
            _tree: tree,
        };
        Ok((host, heard))
    }

    /// Says `text` as the person: a prompt, or a command that starts with
    /// `/`. Said while a turn is under way, it waits its turn.
    pub fn prompt(&self, text: &str) -> std::io::Result<()> {
        self.say(&stream::prompt_line(text))
    }

    /// Stops the turn under way. The answer is an `Event::Answered` that
    /// names the request this gives, and the turn then ends as any does.
    pub fn interrupt(&self) -> std::io::Result<String> {
        let request = format!("host-{}", self.next_request.fetch_add(1, Ordering::Relaxed));
        self.say(&stream::interrupt_line(&request))?;
        Ok(request)
    }

    /// Lets the tool of an `Event::Asks` run with `input`: what it asked
    /// for, or what the person changed that to. `rules` are those of its
    /// `suggestions` to add so that the like is not asked again, or null.
    pub fn allow(&self, request: &str, input: &Value, rules: &Value) -> std::io::Result<()> {
        self.say(&stream::allow_line(request, input, rules))
    }

    /// Refuses the tool of an `Event::Asks`, telling Claude `why`.
    pub fn deny(&self, request: &str, why: &str) -> std::io::Result<()> {
        self.say(&stream::deny_line(request, why))
    }

    /// Says nothing more to Claude Code, which ends once the turn under way
    /// has: the way to leave it to finish rather than stop it.
    pub fn finish(&self) {
        self.said.lock().unwrap().take();
    }

    fn say(&self, line: &str) -> std::io::Result<()> {
        record(&self.record, "> ", line);
        let mut said = self.said.lock().unwrap();
        let Some(said) = said.as_mut() else {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        };
        said.write_all(line.as_bytes())?;
        said.write_all(b"\n")?;
        said.flush()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

/// The file Claude Code keeps session `id` in, which it started in `cwd`:
/// what `nfm_transcript::claude::session` reads. In the folder Claude Code
/// names after `cwd`, or failing that whichever of its folders has it.
pub fn session_file(cwd: &std::path::Path, id: &str) -> Option<PathBuf> {
    let root = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(root) => PathBuf::from(root),
        None => {
            PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?)
                .join(".claude")
        }
    }
    .join("projects");
    let file = format!("{id}.jsonl");
    let named = root
        .join(project_folder(&cwd.to_string_lossy()))
        .join(&file);
    if named.is_file() {
        return Some(named);
    }
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|folder| folder.path().join(&file))
        .find(|path| path.is_file())
}

/// What Claude Code calls the folder of the sessions started in `cwd`: the
/// path with a dash for all that is not a letter or a digit.
fn project_folder(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Reads what Claude Code prints until it ends, and says how it ended.
fn hear(
    printed: impl std::io::Read,
    sender: Sender<Heard>,
    recorded: Record,
    child: Arc<Mutex<Child>>,
    errors: std::thread::JoinHandle<()>,
    kept: Arc<Mutex<String>>,
) {
    let mut stream = Stream::new();
    for line in BufReader::new(printed).lines().map_while(Result::ok) {
        record(&recorded, "< ", &line);
        for event in stream.line(&line) {
            if sender.send(Heard::Event(event)).is_err() {
                return;
            }
        }
    }
    // Its output has ended, so it has or is about to.
    let _ = errors.join();
    let code = loop {
        match child.lock().unwrap().try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {}
            Err(_) => break None,
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let errors = kept.lock().unwrap().trim_end().to_owned();
    let _ = sender.send(Heard::Gone { code, errors });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sessions_folder_is_named_after_where_it_started() {
        assert_eq!(project_folder("E:\\src\\nterm"), "E--src-nterm");
        assert_eq!(project_folder("/home/me/my.app"), "-home-me-my-app");
    }

    #[test]
    fn claude_is_started_to_speak_in_lines_and_ask_before_its_tools() {
        let line = Options::default().command_line();
        assert_eq!(line[0], "--print");
        let follows = |name: &str| {
            let at = line.iter().position(|argument| argument == name).unwrap();
            line[at + 1].as_str()
        };
        assert_eq!(follows("--input-format"), "stream-json");
        assert_eq!(follows("--output-format"), "stream-json");
        assert_eq!(follows("--permission-prompt-tool"), "stdio");
        assert!(line.contains(&"--include-partial-messages".to_owned()));
        assert!(line.contains(&"--replay-user-messages".to_owned()));
        assert!(!line.contains(&"--model".to_owned()));

        let line = Options {
            model: Some("claude-haiku-5-5".into()),
            resume: Some("abc".into()),
            mcp_config: vec!["a.json".into(), "b.json".into()],
            arguments: vec!["--last".into()],
            ..Default::default()
        }
        .command_line();
        let follows = |name: &str| {
            let at = line.iter().position(|argument| argument == name).unwrap();
            line[at + 1].as_str()
        };
        assert_eq!(follows("--model"), "claude-haiku-5-5");
        assert_eq!(follows("--resume"), "abc");
        assert_eq!(line.iter().filter(|a| *a == "--mcp-config").count(), 2);
        assert_eq!(line.last().map(String::as_str), Some("--last"));
    }
}
