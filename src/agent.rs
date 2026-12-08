//! The agent: a model reached through any OpenAI-compatible API works in a
//! project with the tools of its MCP servers, under the person's permissions
//! and limits. The window, the terminal and the JSON-lines protocol all drive
//! it through a Session.

use crate::config::Config;
use crate::llm::{self, Client, Message, Request};
use crate::mcp::{Kind, Server, ToolInfo, ToolResult};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub money: f64,
}

/// Something that happened, for the window or the terminal to show.
#[derive(Clone, Debug)]
pub enum Event {
    /// Servers are connected (or not): (name, tool count or error).
    Ready {
        model: String,
        servers: Vec<ServerStatus>,
    },
    Text(String),
    /// The model's thinking, as it streams.
    Reasoning(String),
    ToolCall {
        id: String,
        tool: String,
        args: String,
    },
    ToolDone {
        id: String,
        tool: String,
        text: String,
        images: Vec<Vec<u8>>,
        is_error: bool,
    },
    Usage(Usage),
    Notice(String),
    /// The person must allow a destructive tool: answer with Session::confirm.
    Confirm {
        id: u64,
        tool: String,
        args: String,
    },
    /// A request finished: its answer, or what stopped it.
    Done {
        answer: String,
        error: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct ServerStatus {
    pub name: String,
    pub tools: Vec<String>,
    pub error: Option<String>,
    pub stderr: Vec<String>,
}

/// A tool as the model sees it: its name may carry the server's name when two
/// servers have tools of the same name.
struct Tool {
    exposed: String,
    server: usize,
    info: ToolInfo,
}

pub struct Agent {
    pub config: Config,
    pub project: PathBuf,
    /// Extra text for the system prompt (an editor says which file is open).
    pub context: String,
    servers: Vec<Server>,
    tools: Vec<Tool>,
    client: Client,
    msgs: Vec<Message>,
    usage: Usage,
    cancel: Arc<AtomicBool>,
}

const SYSTEM_PROMPT: &str = "You are videx, an AI agent working inside one project together with its author.
You change the project only through your tools; they are the whole world you can act on. Paths are relative to the project folder.

How to work:
- Understand before changing: look at the files and everything the request involves.
- Make the smallest change that does what was asked, in the style of the project.
- After a change, use the tools that check and test (when the servers offer them) and fix what you find. Say plainly what you could not verify.
- Changes may be kept in a history that waits for the author's review: never accept a review yourself unless the author asked for it.
- Do not invent features of an engine or a format: look them up with the tools that give documentation.
- Answer in the language the author writes in. Be brief: say what you changed and what the author should look at.
";

impl Agent {
    /// Connects the servers that apply to the project.
    pub fn new(
        config: Config,
        project: PathBuf,
        cancel: Arc<AtomicBool>,
    ) -> (Agent, Vec<ServerStatus>) {
        let mut servers = vec![];
        let mut status = vec![];
        for sc in config.servers().iter().filter(|s| s.applies_to(&project)) {
            match Server::connect(sc, &project) {
                Ok(s) => {
                    status.push(ServerStatus {
                        name: s.name.clone(),
                        tools: s.tools.iter().map(|t| t.name.clone()).collect(),
                        error: None,
                        stderr: vec![],
                    });
                    servers.push(s);
                }
                Err(e) => status.push(ServerStatus {
                    name: sc.name.clone(),
                    tools: vec![],
                    error: Some(e),
                    stderr: vec![],
                }),
            }
        }
        let tools = expose(&servers);
        let client = client_of(&config);
        (
            Agent {
                config,
                project,
                context: String::new(),
                servers,
                tools,
                client,
                msgs: vec![],
                usage: Usage::default(),
                cancel,
            },
            status,
        )
    }

    /// Forgets the conversation (the usage stays).
    pub fn reset(&mut self) {
        self.msgs.clear();
    }

    fn system(&self) -> String {
        let mut s = String::from(SYSTEM_PROMPT);
        s.push_str(&format!(
            "\nThe project folder: {}\n",
            self.project.display()
        ));
        if self.tools.is_empty() {
            s.push_str("No tools are connected in this session (the folder is not a project any MCP server serves). You cannot read or change files: answer in text only, never write tool calls or tool markup. If the author asks for work on a project, tell them to open the project folder (the folder button in the sidebar) or to add an MCP server in Settings.\n");
        }
        if self.config.mode() == "read" {
            s.push_str(
                "You are in read-only mode: you can look and explain, but not change anything.\n",
            );
        }
        if !self.config.vision {
            s.push_str("Your model does not see images: prefer the text views the tools offer (a grid of characters, lists of objects) to screenshots.\n");
        }
        if !self.config.instructions.is_empty() {
            s.push_str(&format!("\n{}\n", self.config.instructions));
        }
        if !self.context.is_empty() {
            s.push_str(&format!(
                "\nWhat the author has open now:\n{}\n",
                self.context
            ));
        }
        for srv in &self.servers {
            if !srv.instructions.is_empty() {
                s.push_str(&format!(
                    "\n## Tools of \"{}\"\n{}\n",
                    srv.name, srv.instructions
                ));
            }
            for (_, text) in &srv.preloaded {
                s.push_str(&format!("\n{text}\n"));
            }
        }
        s
    }

    fn tool_list(&self) -> Vec<Value> {
        self.tools
            .iter()
            .filter(|t| self.config.mode() != "read" || t.info.kind == Kind::Read)
            .map(|t| llm::tool(&t.exposed, &t.info.description, &t.info.schema))
            .collect()
    }

    fn over_budget(&self) -> Option<String> {
        let (c, u) = (&self.config, &self.usage);
        let tokens = u.prompt_tokens + u.completion_tokens;
        if c.budget_tokens > 0 && tokens >= c.budget_tokens {
            return Some(format!(
                "the limit of the session is reached: {tokens} tokens (limit {})",
                c.budget_tokens
            ));
        }
        if c.budget_money > 0.0 && u.money >= c.budget_money {
            return Some(format!(
                "the limit of the session is reached: {:.4} spent (limit {:.4})",
                u.money, c.budget_money
            ));
        }
        None
    }

    /// Runs a request (with optional PNG images) to the end: the model
    /// answers, calls tools, sees their results, until it is done.
    pub fn send(
        &mut self,
        text: &str,
        images: &[Vec<u8>],
        emit: &dyn Fn(Event),
        confirm: &dyn Fn(&str, &str) -> bool,
    ) -> Result<String, String> {
        if let Some(e) = self.over_budget() {
            return Err(e);
        }
        if self.msgs.is_empty() {
            self.msgs.push(Message::text("system", self.system()));
        } else {
            self.msgs[0].content = Value::String(self.system()); // the open file may have changed
        }
        self.msgs
            .push(user_message(text, images, self.config.vision));
        let tool_list = self.tool_list();
        let mut wrote: Vec<usize> = vec![];
        let result = (|| {
            for step in 0.. {
                if step >= self.config.max_steps() {
                    emit(Event::Notice(format!(
                        "Stopped after {step} steps (the max_steps limit)."
                    )));
                    return Err(format!(
                        "stopped after {step} tool rounds; say \"continue\" to go on"
                    ));
                }
                self.trim();
                let mut on_text = |s: &str, thinking: bool| {
                    emit(if thinking {
                        Event::Reasoning(s.to_string())
                    } else {
                        Event::Text(s.to_string())
                    })
                };
                let resp = self.client.complete(
                    Request {
                        messages: &self.msgs,
                        tools: &tool_list,
                        max_tokens: self.config.max_tokens(),
                        ..Default::default()
                    },
                    Some(&mut on_text),
                    &self.cancel,
                )?;
                self.count(resp.usage);
                emit(Event::Usage(self.usage));
                let mut msg = resp.message;
                msg.role = "assistant".into();
                if msg.content.is_null() {
                    msg.content = Value::String(String::new());
                }
                let text = msg.content_text();
                if msg.tool_calls.is_empty() && llm::has_dsml(&text) {
                    // the model wrote its call as text: run what can be run
                    let leaked = llm::parse_dsml(&text);
                    msg.content = Value::String(llm::strip_dsml(&text));
                    let known: Vec<_> = leaked
                        .into_iter()
                        .filter(|(n, _)| self.tools.iter().any(|t| &t.exposed == n))
                        .collect();
                    if known.is_empty() {
                        emit(Event::Notice(if self.tools.is_empty() {
                            "The model tried to use a tool, but no tools are connected here: open a project folder (or add an MCP server in Settings).".into()
                        } else {
                            "The model wrote a tool call as text for a tool that does not exist; it was ignored.".into()
                        }));
                    } else {
                        msg.tool_calls = known
                            .into_iter()
                            .enumerate()
                            .map(|(i, (name, arguments))| llm::ToolCall {
                                id: format!("dsml_{step}_{i}"),
                                kind: "function".into(),
                                function: llm::FunctionCall { name, arguments },
                            })
                            .collect();
                    }
                }
                let calls = msg.tool_calls.clone();
                self.msgs.push(msg);
                if calls.is_empty() {
                    return Ok(self.msgs.last().unwrap().content_text());
                }
                let mut pics = vec![];
                for call in &calls {
                    let (res, server) = self.run(call, emit, confirm);
                    if let Some(i) = server
                        && !wrote.contains(&i)
                    {
                        wrote.push(i);
                    }
                    let mut text = res.text();
                    if res.is_error {
                        text = format!("ERROR: {text}");
                    }
                    for png in res.images() {
                        if self.config.vision {
                            pics.push(llm::image_part(&png));
                        } else {
                            text.push_str("\n(the image is not shown: the model has no vision)");
                        }
                    }
                    let mut m = Message::text("tool", text);
                    m.tool_call_id = call.id.clone();
                    self.msgs.push(m);
                }
                if !pics.is_empty() {
                    // tool messages carry text only: the pictures come as the
                    // author's message right after them
                    let mut parts = vec![llm::text_part("(images returned by the tools above)")];
                    parts.extend(pics);
                    self.msgs.push(Message {
                        role: "user".into(),
                        content: Value::Array(parts),
                        ..Default::default()
                    });
                }
                if let Some(e) = self.over_budget() {
                    emit(Event::Notice(e.clone()));
                    return Err(e);
                }
                if self.cancel.load(Ordering::Relaxed) {
                    return Err(llm::CANCELLED.into());
                }
            }
            unreachable!()
        })();
        // whatever happened, what was changed is saved for review
        for i in wrote {
            self.checkpoint(i, emit);
        }
        result
    }

    fn count(&mut self, u: llm::Usage) {
        self.usage.prompt_tokens += u.prompt_tokens;
        self.usage.completion_tokens += u.completion_tokens;
        self.usage.money += u.prompt_tokens as f64 * self.config.price_in / 1e6
            + u.completion_tokens as f64 * self.config.price_out / 1e6;
    }

    /// Calls one tool under the permissions; says which server changed.
    fn run(
        &self,
        call: &llm::ToolCall,
        emit: &dyn Fn(Event),
        confirm: &dyn Fn(&str, &str) -> bool,
    ) -> (ToolResult, Option<usize>) {
        let (name, args) = (&call.function.name, &call.function.arguments);
        let Some(t) = self.tools.iter().find(|t| &t.exposed == name) else {
            return (ToolResult::fail(format!("there is no tool {name:?}")), None);
        };
        let parsed: Value = if args.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(args) {
                Ok(v) => v,
                Err(_) => return (ToolResult::fail("the arguments are not valid JSON"), None),
            }
        };
        emit(Event::ToolCall {
            id: call.id.clone(),
            tool: name.clone(),
            args: args.clone(),
        });
        let mode = self.config.mode();
        let mut changed = None;
        let res = if mode == "read" && t.info.kind != Kind::Read {
            ToolResult::fail(format!(
                "read-only mode: {name} changes the project and is not allowed"
            ))
        } else if t.info.kind == Kind::Destructive && mode != "auto" && !confirm(name, args) {
            ToolResult::fail(format!(
                "the author did not allow {name}; ask them or do something else"
            ))
        } else {
            if t.info.kind != Kind::Read {
                changed = Some(t.server);
            }
            self.servers[t.server].call_tool(&t.info.name, parsed, &self.cancel)
        };
        emit(Event::ToolDone {
            id: call.id.clone(),
            tool: name.clone(),
            text: res.text(),
            images: res.images(),
            is_error: res.is_error,
        });
        (res, changed)
    }

    /// Keeps the conversation inside the model's context: old tool results
    /// and pictures are replaced by a note, oldest first.
    fn trim(&mut self) {
        let limit = self.config.context_tokens() as usize * 3; // about 3-4 characters a token
        let size = |msgs: &[Message]| -> usize {
            msgs.iter()
                .map(|m| m.content_text().len() + m.tool_calls.len() * 200 + m.image_count() * 3000)
                .sum()
        };
        let keep = self.msgs.len().saturating_sub(8); // the latest exchange stays whole
        let mut i = 1;
        while i < keep && size(&self.msgs) > limit {
            let m = &mut self.msgs[i];
            if m.role == "tool" && m.content_text().len() > 200 {
                m.content = Value::String("(an old tool result, removed to save space)".into());
            } else if m.role == "user" && m.image_count() > 0 {
                m.content = Value::String(format!(
                    "{} (images removed to save space)",
                    m.content_text()
                ));
            }
            i += 1;
        }
    }

    /// Saves what a server's tools changed, when the server keeps a history
    /// (ViDE: history_pending + save_checkpoint on the branch vide/autosave).
    fn checkpoint(&self, i: usize, emit: &dyn Fn(Event)) {
        let s = &self.servers[i];
        let has = |n: &str| s.tools.iter().any(|t| t.name == n);
        if !has("history_pending") || !has("save_checkpoint") {
            return;
        }
        let never = Arc::new(AtomicBool::new(false));
        let pending = s.call_tool("history_pending", json!({}), &never);
        let patch = pending.text();
        if pending.is_error || patch.starts_with("nothing changed") || patch.trim().is_empty() {
            return;
        }
        let msg = summarize(&self.config, &patch).unwrap_or_else(|_| {
            let files = patch
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("files: ");
            format!("Save {}", shorten(files, 60))
        });
        let r = s.call_tool("save_checkpoint", json!({"message": msg}), &never);
        let title = msg.lines().next().unwrap_or("");
        emit(Event::Notice(if r.is_error {
            format!("Not saved: {}", r.text())
        } else {
            format!("Saved to the history: {title}")
        }));
    }
}

fn shorten(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

/// The model's names: plain, unless two servers share a tool name.
fn expose(servers: &[Server]) -> Vec<Tool> {
    let mut out = vec![];
    for (i, s) in servers.iter().enumerate() {
        for t in &s.tools {
            let clash = servers
                .iter()
                .enumerate()
                .any(|(j, o)| j != i && o.tools.iter().any(|x| x.name == t.name));
            let name = if clash {
                format!("{}__{}", sanitize(&s.name), t.name)
            } else {
                t.name.clone()
            };
            out.push(Tool {
                exposed: sanitize(&name),
                server: i,
                info: t.clone(),
            });
        }
    }
    out
}

/// OpenAI's rule for function names: letters, digits, _ and -, up to 64.
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect()
}

pub fn client_of(c: &Config) -> Client {
    let mut c = c.clone();
    c.resolve_key();
    Client {
        base_url: c.base_url,
        api_key: c.api_key,
        model: c.model,
        headers: c.headers,
        extra: c.extra,
    }
}

fn user_message(text: &str, images: &[Vec<u8>], vision: bool) -> Message {
    if images.is_empty() || !vision {
        return Message::text("user", text);
    }
    let mut parts = vec![llm::text_part(text)];
    parts.extend(images.iter().map(|i| llm::image_part(i)));
    Message {
        role: "user".into(),
        content: Value::Array(parts),
        ..Default::default()
    }
}

/// Writes a commit message for a patch, with the service's thinking off.
pub fn summarize(c: &Config, patch: &str) -> Result<String, String> {
    let mut patch = patch.to_string();
    if patch.len() > 40000 {
        let mut cut = 40000;
        while !patch.is_char_boundary(cut) {
            cut -= 1;
        }
        patch.truncate(cut);
        patch.push_str("\n(cut)");
    }
    let msgs = [
        Message::text(
            "system",
            "You write git commit messages for a project. Reply with the message only: a title in the imperative mood under 72 characters, then, if the change is not trivial, a blank line and up to 5 short lines of what changed and why. No quotes, no markdown fences. Write in English unless the diff's comments are in another language.",
        ),
        Message::text("user", patch),
    ];
    let never = Arc::new(AtomicBool::new(false));
    let r = client_of(c).complete(
        Request {
            messages: &msgs,
            max_tokens: 300,
            temperature: Some(0.2),
            extra: c.no_thinking(),
            ..Default::default()
        },
        None,
        &never,
    )?;
    let msg = r
        .message
        .content_text()
        .trim()
        .trim_matches('`')
        .trim()
        .to_string();
    if msg.is_empty() {
        Err("the AI wrote no message".into())
    } else {
        Ok(msg)
    }
}

/// Sends the model a tiny request and says what went wrong, if anything.
pub fn test_config(c: &Config) -> Result<(), String> {
    if !c.ready() {
        return Err("the address and the model are needed".into());
    }
    let mut c = c.clone();
    c.resolve_key();
    if c.api_key.is_empty()
        && !c.base_url.contains("localhost")
        && !c.base_url.contains("127.0.0.1")
    {
        return Err("no API key".into());
    }
    let msgs = [Message::text("user", "Answer with one word: ready")];
    let never = Arc::new(AtomicBool::new(false));
    client_of(&c).complete(
        Request {
            messages: &msgs,
            max_tokens: 20,
            extra: c.no_thinking(),
            ..Default::default()
        },
        None,
        &never,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Session: the agent in its own thread, driven by commands.

enum Cmd {
    Send {
        text: String,
        images: Vec<Vec<u8>>,
    },
    Reset,
    Context(String),
    Reopen {
        config: Box<Config>,
        project: PathBuf,
    },
    Quit,
}

/// The agent running in a thread of its own. Events go to `on_event` (from
/// that thread); destructive tools wait for `confirm`.
pub struct Session {
    tx: Sender<Cmd>,
    cancel: Arc<AtomicBool>,
    confirms: Confirms,
    busy: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub type OnEvent = Arc<dyn Fn(Event) + Send + Sync>;
type Confirms = Arc<Mutex<Vec<(u64, Sender<bool>)>>>;

impl Session {
    pub fn start(config: Config, project: PathBuf, on_event: OnEvent) -> Session {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let confirms: Confirms = Arc::default();
        let busy = Arc::new(AtomicBool::new(false));
        let thread = {
            let (cancel, confirms, busy) = (cancel.clone(), confirms.clone(), busy.clone());
            std::thread::spawn(move || {
                worker(rx, config, project, on_event, cancel, confirms, busy)
            })
        };
        Session {
            tx,
            cancel,
            confirms,
            busy,
            thread: Some(thread),
        }
    }

    pub fn send(&self, text: String, images: Vec<Vec<u8>>) {
        self.cancel.store(false, Ordering::Relaxed);
        self.busy.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Cmd::Send { text, images });
    }

    /// Stops the request that runs (a pending question is answered no).
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        for (_, tx) in self.confirms.lock().unwrap().drain(..) {
            let _ = tx.send(false);
        }
    }

    pub fn confirm(&self, id: u64, allow: bool) {
        let mut c = self.confirms.lock().unwrap();
        if let Some(i) = c.iter().position(|(k, _)| *k == id) {
            let (_, tx) = c.remove(i);
            let _ = tx.send(allow);
        }
    }

    pub fn reset(&self) {
        let _ = self.tx.send(Cmd::Reset);
    }

    pub fn set_context(&self, text: String) {
        let _ = self.tx.send(Cmd::Context(text));
    }

    /// Restarts with new settings or another project (the servers reconnect).
    pub fn reopen(&self, config: Config, project: PathBuf) {
        let _ = self.tx.send(Cmd::Reopen {
            config: Box::new(config),
            project,
        });
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::Relaxed)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn worker(
    rx: Receiver<Cmd>,
    config: Config,
    project: PathBuf,
    on_event: OnEvent,
    cancel: Arc<AtomicBool>,
    confirms: Confirms,
    busy: Arc<AtomicBool>,
) {
    let open = |config: Config, project: PathBuf| -> Agent {
        let (agent, mut status) = Agent::new(config, project, cancel.clone());
        for (st, s) in status.iter_mut().zip(agent.servers.iter()) {
            st.stderr = s.stderr_tail();
        }
        on_event(Event::Ready {
            model: agent.config.model.clone(),
            servers: status,
        });
        agent
    };
    let mut agent = open(config, project);
    let next_id = AtomicU64::new(1);
    let emit = |e: Event| on_event(e);
    let confirm = |tool: &str, args: &str| -> bool {
        let (tx, rx) = channel();
        let id = next_id.fetch_add(1, Ordering::Relaxed);
        confirms.lock().unwrap().push((id, tx));
        on_event(Event::Confirm {
            id,
            tool: tool.into(),
            args: args.into(),
        });
        rx.recv().unwrap_or(false)
    };
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Send { text, images } => {
                let r = agent.send(&text, &images, &emit, &confirm);
                busy.store(false, Ordering::Relaxed);
                match r {
                    Ok(answer) => on_event(Event::Done {
                        answer,
                        error: None,
                    }),
                    Err(e) => on_event(Event::Done {
                        answer: String::new(),
                        error: Some(e),
                    }),
                }
            }
            Cmd::Reset => agent.reset(),
            Cmd::Context(t) => agent.context = t,
            Cmd::Reopen { config, project } => {
                let usage = agent.usage;
                drop(agent);
                agent = open(*config, project);
                agent.usage = usage;
            }
            Cmd::Quit => break,
        }
    }
}

/// Finds the project: the folder with `marker` at dir or above it, else dir.
pub fn find_project(dir: &Path, marker: &str) -> PathBuf {
    let abs = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut d = abs.as_path();
    loop {
        if d.join(marker).exists() {
            return d.to_path_buf();
        }
        match d.parent() {
            Some(p) => d = p,
            None => return abs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe() {
        assert_eq!(sanitize("vide studio__read_file"), "vide_studio__read_file");
    }

    #[test]
    fn trim_keeps_the_latest() {
        let mut a = Agent {
            config: Config {
                context_tokens: 100,
                ..Default::default()
            },
            project: PathBuf::new(),
            context: String::new(),
            servers: vec![],
            tools: vec![],
            client: Client::default(),
            msgs: vec![Message::text("system", "s")],
            usage: Usage::default(),
            cancel: Arc::default(),
        };
        for _ in 0..12 {
            let mut m = Message::text("tool", "x".repeat(1000));
            m.tool_call_id = "c".into();
            a.msgs.push(m);
        }
        a.trim();
        assert!(a.msgs[1].content_text().starts_with("(an old tool result"));
        assert_eq!(a.msgs.last().unwrap().content_text().len(), 1000);
    }
}
