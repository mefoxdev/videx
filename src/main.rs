//! videx-agent: an AI agent that works in a project through the tools of MCP
//! servers (ViDE's `videx mcp` first of all). A native window (egui), the
//! terminal, and a JSON-lines protocol for programs that embed it (a Go
//! client is in go/videxagent).

mod agent;
mod attach;
mod config;
mod gui;
mod llm;
mod mcp;

use agent::{Event, Session};
use base64::Engine;
use config::Config;
use serde_json::{Value, json};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

const USAGE: &str = "videx-agent — an AI agent that works through MCP tools

usage: videx-agent [-C project-folder] [command] [arguments]

The project is -C, or the current folder (a ViDE project: the folder with
project.vide.json at it or above it).

  (no command), gui         open the window
  chat                      talk with the agent in the terminal
  ask \"request\"             one request, then exit
  setup [deepseek|qwen|qwen-us|qwen-cn [model]]
                            choose the AI service, model and key
  servers                   the MCP servers and their tools
  serve                     the JSON-lines protocol on stdin/stdout, for
                            programs that embed the agent (see PROTOCOL.md)
  config                    where the settings are

The tools come from MCP servers (settings: \"servers\"). Without settings,
a ViDE project gets ViDE's tools from `videx -C <project> mcp`.
";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut dir: Option<PathBuf> = None;
    if args.first().map(|a| a == "-C").unwrap_or(false) {
        if args.len() < 2 {
            die("-C needs a folder");
        }
        dir = Some(PathBuf::from(args.remove(1)));
        args.remove(0);
    }
    let cmd = if args.is_empty() {
        "gui".to_string()
    } else {
        args.remove(0)
    };
    if matches!(cmd.as_str(), "help" | "-h" | "--help") {
        print!("{USAGE}");
        return;
    }
    let cfg = Config::load().unwrap_or_else(|e| die(&e));
    let project = agent::find_project(
        &dir.clone().unwrap_or_else(|| PathBuf::from(".")),
        "project.vide.json",
    );
    let r = match cmd.as_str() {
        "gui" => {
            let p = match args.first() {
                Some(d) => agent::find_project(&PathBuf::from(d), "project.vide.json"),
                None if dir.is_none() && !project.join("project.vide.json").exists() => {
                    // started from a menu: the last project, if it is still there
                    let last = PathBuf::from(&cfg.last_project);
                    if !cfg.last_project.is_empty() && last.join("project.vide.json").exists() {
                        last
                    } else {
                        project
                    }
                }
                None => project,
            };
            gui::run(cfg, p)
        }
        "chat" => chat(cfg, project, None),
        "ask" => chat(cfg, project, Some(args.join(" "))),
        "setup" => setup(cfg, &args),
        "servers" => servers(cfg, project),
        "serve" => serve(cfg, project),
        "config" => {
            println!("{}", config::config_path().display());
            Ok(())
        }
        _ => Err(format!("unknown command {cmd:?}; see videx-agent help")),
    };
    if let Err(e) = r {
        die(&e);
    }
}

fn die(e: &str) -> ! {
    eprintln!("videx-agent: {e}");
    std::process::exit(1)
}

fn prompt(q: &str) -> String {
    eprint!("{q}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.trim().to_string()
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        s.chars().take(n - 3).collect::<String>() + "..."
    } else {
        s.to_string()
    }
}

/// Talks with the agent: one request, or a conversation in the terminal.
fn chat(cfg: Config, project: PathBuf, once: Option<String>) -> Result<(), String> {
    if !cfg.ready() {
        return Err("the AI is not set up: run \"videx-agent setup\" (or set VIDEX_AI_BASE_URL and VIDEX_AI_MODEL)".into());
    }
    let model = cfg.model.clone();
    let (tx, rx) = mpsc::channel::<Event>();
    let session = Session::start(
        cfg,
        project.clone(),
        Arc::new(move |e| {
            let _ = tx.send(e);
        }),
    );
    // wait for the servers
    for e in rx.iter() {
        if let Event::Ready { servers, .. } = e {
            for s in servers {
                match s.error {
                    Some(err) => eprintln!("! {err}"),
                    None => eprintln!("{}: {} tools", s.name, s.tools.len()),
                }
            }
            break;
        }
    }
    let interactive = std::io::stdin().is_terminal();
    let turn = |text: String| -> Result<(), String> {
        session.send(text, vec![]);
        let mut usage = agent::Usage::default();
        let (mut full, mut shown) = (String::new(), 0usize);
        for e in rx.iter() {
            match e {
                Event::Text(t) => {
                    // leaked tool markup is held back, never printed
                    full.push_str(&t);
                    let mut safe = llm::strip_dsml(&full);
                    if let Some(lt) = safe
                        .rfind('<')
                        .filter(|&i| !safe[i..].contains('>') && safe.len() - i < 12)
                    {
                        safe.truncate(lt); // may be the start of markup
                    }
                    if safe.len() > shown && safe.is_char_boundary(shown) {
                        print!("{}", &safe[shown..]);
                        shown = safe.len();
                        let _ = std::io::stdout().flush();
                    }
                }
                Event::ToolCall { tool, args, .. } => {
                    full.clear();
                    shown = 0;
                    eprintln!("\n  · {tool} {}", cut(&args, 120));
                }
                Event::ToolDone {
                    text,
                    is_error: true,
                    ..
                } => eprintln!("    ! {}", text.lines().next().unwrap_or("")),
                Event::Notice(t) => eprintln!("\n{t}"),
                Event::Usage(u) => usage = u,
                Event::Confirm { id, tool, args } => {
                    let allow = interactive
                        && prompt(&format!(
                            "\nThe agent wants to run {tool} {args}. Allow? (y/N) "
                        ))
                        .to_lowercase()
                        .starts_with('y');
                    session.confirm(id, allow);
                }
                Event::Done { error, .. } => {
                    println!();
                    let mut s =
                        format!("[{} tokens", usage.prompt_tokens + usage.completion_tokens);
                    if usage.money > 0.0 {
                        s += &format!(", {:.4}", usage.money);
                    }
                    eprintln!("{s}]");
                    return error.map_or(Ok(()), Err);
                }
                _ => {}
            }
        }
        Ok(())
    };
    if let Some(q) = once {
        return turn(q);
    }
    eprintln!(
        "videx agent in {} ({model}). Empty line or Ctrl+D to quit; /reset forgets the conversation.",
        project.display()
    );
    loop {
        eprint!("\n> ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty()
        {
            return Ok(());
        }
        let line = line.trim().to_string();
        if line == "/reset" {
            session.reset();
            continue;
        }
        if let Err(e) = turn(line) {
            eprintln!("videx-agent: {e}");
        }
    }
}

fn setup(mut c: Config, args: &[String]) -> Result<(), String> {
    if let Some(p) = args.first() {
        c.use_preset(p, args.get(1).map(String::as_str).unwrap_or(""))?;
    } else {
        println!("Which AI?");
        for (i, p) in config::PRESETS.iter().enumerate() {
            println!("  {}  {}", i + 1, p.name);
        }
        println!(
            "  {}  another OpenAI-compatible service (OpenAI, OpenRouter, Ollama...)",
            config::PRESETS.len() + 1
        );
        let n: usize = prompt("Number: ").parse().unwrap_or(0);
        if (1..=config::PRESETS.len()).contains(&n) {
            let p = &config::PRESETS[n - 1];
            println!("Model:");
            for (i, m) in p.models.iter().enumerate() {
                println!("  {}  {} — {}", i + 1, m.id, m.label);
            }
            let k: usize = prompt("Number [1]: ").parse().unwrap_or(1).max(1);
            let m = p.models.get(k - 1).ok_or("no such model")?;
            c.api_key.clear();
            c.api_key_env.clear();
            c.use_preset(p.id, m.id)?;
        } else if n == config::PRESETS.len() + 1 {
            println!(
                "Examples: https://api.openai.com/v1   https://openrouter.ai/api/v1   http://localhost:11434/v1 (Ollama)"
            );
            let ask = |q: &str, cur: &str| {
                let v = prompt(&format!("{q} [{cur}]: "));
                if v.is_empty() { cur.to_string() } else { v }
            };
            c.preset.clear();
            c.extra.clear();
            c.base_url = ask("Address", &c.base_url);
            c.model = ask("Model", &c.model);
            c.vision = ask(
                "Does the model see images? (yes/no)",
                if c.vision { "yes" } else { "no" },
            )
            .starts_with('y');
        } else {
            return Err("no such choice".into());
        }
    }
    if let Some(p) = config::find_preset(&c.preset) {
        if !p.note.is_empty() {
            println!("{}", p.note);
        }
        println!("The key is made at {}.", p.key_page);
        if !c.api_key_env.is_empty() && std::env::var(&c.api_key_env).is_ok() {
            println!("(Empty: take it from ${}.)", c.api_key_env);
        }
    }
    match prompt("API key (empty: keep; \"-\": none): ").as_str() {
        "-" => c.api_key.clear(),
        "" => {}
        k => {
            c.api_key = k.into();
            c.api_key_env.clear();
            c.key_from_env = false;
        }
    }
    print!("Checking... ");
    let _ = std::io::stdout().flush();
    match agent::test_config(&c) {
        Ok(()) => println!("works."),
        Err(e) => {
            println!("it does not work: {e}");
            if !prompt("Save anyway? (y/N) ")
                .to_lowercase()
                .starts_with('y')
            {
                return Ok(());
            }
        }
    }
    c.save()?;
    println!(
        "Saved to {}: {}, model {}",
        config::config_path().display(),
        c.base_url,
        c.model
    );
    Ok(())
}

fn servers(cfg: Config, project: PathBuf) -> Result<(), String> {
    for sc in cfg.servers() {
        if !sc.applies_to(&project) {
            println!("{} (off here)", sc.name);
            continue;
        }
        match mcp::Server::connect(&sc, &project) {
            Ok(s) => {
                println!("{}: {} tools", s.name, s.tools.len());
                for t in &s.tools {
                    let kind = match t.kind {
                        mcp::Kind::Read => "read",
                        mcp::Kind::Write => "write",
                        mcp::Kind::Destructive => "destructive",
                    };
                    println!(
                        "  {:<18} {:<11} {}",
                        t.name,
                        kind,
                        t.description.lines().next().unwrap_or("")
                    );
                }
            }
            Err(e) => println!("{}: {e}", sc.name),
        }
    }
    Ok(())
}

/// The JSON-lines protocol: commands on stdin, events on stdout, one JSON
/// object a line. See PROTOCOL.md.
fn serve(cfg: Config, project: PathBuf) -> Result<(), String> {
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let w = out.clone();
    let b64 = |b: &Vec<u8>| base64::engine::general_purpose::STANDARD.encode(b);
    let session = Session::start(
        cfg,
        project.clone(),
        Arc::new(move |e| {
            let v = match e {
                Event::Ready { model, servers } => {
                    json!({"event": "ready", "model": model, "servers": servers})
                }
                Event::Text(t) => json!({"event": "text", "text": t}),
                Event::Reasoning(t) => json!({"event": "reasoning", "text": t}),
                Event::ToolCall { id, tool, args } => {
                    json!({"event": "tool_call", "call_id": id, "tool": tool, "args": args})
                }
                Event::ToolDone {
                    id,
                    tool,
                    text,
                    images,
                    is_error,
                } => json!({
                    "event": "tool_done", "call_id": id, "tool": tool, "text": text, "is_error": is_error,
                    "images": images.iter().map(b64).collect::<Vec<_>>()
                }),
                Event::Usage(u) => {
                    json!({"event": "usage", "prompt_tokens": u.prompt_tokens, "completion_tokens": u.completion_tokens, "money": u.money})
                }
                Event::Notice(t) => json!({"event": "notice", "text": t}),
                Event::Confirm { id, tool, args } => {
                    json!({"event": "confirm", "id": id, "tool": tool, "args": args})
                }
                Event::Done { answer, error } => {
                    json!({"event": "done", "answer": answer, "error": error})
                }
            };
            let mut o = w.lock().unwrap();
            let _ = writeln!(o, "{v}");
            let _ = o.flush();
        }),
    );
    let reply_err = |msg: String| {
        let mut o = out.lock().unwrap();
        let _ = writeln!(o, "{}", json!({"event": "error", "text": msg}));
        let _ = o.flush();
    };
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                reply_err(format!("bad JSON: {e}"));
                continue;
            }
        };
        match v["op"].as_str().unwrap_or("") {
            "send" => {
                if session.busy() {
                    reply_err("busy: a request is running (send \"cancel\" first)".into());
                    continue;
                }
                let images = v["images"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i.as_str())
                    .filter_map(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                    .collect();
                session.send(v["text"].as_str().unwrap_or("").to_string(), images);
            }
            "confirm" => session.confirm(v["id"].as_u64().unwrap_or(0), v["allow"] == json!(true)),
            "cancel" => session.stop(),
            "reset" => session.reset(),
            "context" => session.set_context(v["text"].as_str().unwrap_or("").to_string()),
            "reload" => match Config::load() {
                Ok(c) => session.reopen(c, project.clone()),
                Err(e) => reply_err(e),
            },
            "quit" => break,
            other => reply_err(format!("unknown op {other:?}")),
        }
    }
    Ok(())
}
