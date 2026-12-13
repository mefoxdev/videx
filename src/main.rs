//! videx: an AI agent for game projects. Its own tools (bash, edit,
//! view) work in any project; plugins (ViDE's `vide` first of all) are
//! programs whose commands it runs through bash; MCP servers add more. A
//! native window (egui), the terminal, and a JSON-lines protocol for programs
//! that embed it (a Go client is in go/videx).

mod account;
mod agent;
mod attach;
mod config;
mod files;
mod gui;
mod llm;
mod login;
mod markdown;
mod mcp;
mod media;
mod native;
mod plugin;
mod plugins;
mod teams;
mod ui;
mod update;
mod vimg;
mod vtune;
mod workspace;

use agent::{Event, Session};
use base64::Engine;
use config::Config;
use serde_json::{Value, json};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

const USAGE: &str = "videx — an AI agent for game projects (ViDE, Godot, Phaser...)

usage: videx [-C project-folder] [command] [arguments]

The project is -C, or the current folder (a ViDE project: the folder with
project.vide.json at it or above it).

  (no command), gui         open the window
  chat                      talk with the agent in the terminal
  ask \"request\"             one request, then exit
  setup [deepseek|qwen|qwen-us|qwen-cn [model]]
                            choose the AI service, model and key
  servers                   the toolsets: the agent's own, plugins, MCP servers
  servers                   the MCP servers and their tools
  update [--check]          install a newer videx from Downloads
                            (videx-<version>-….AppImage) or the site
  plugins                   the plugins (built in, installed, this folder's)
  plugin install <folder>   install a plugin from its folder (built first)
  plugin remove <id>        remove an installed plugin
  plugin enable|disable <id>
  plugin new <id>           make a new plugin (Go) in ./<id>: open that
                            folder in videx and ask the agent to build it
  serve                     the JSON-lines protocol on stdin/stdout, for
                            programs that embed the agent (see PROTOCOL.md)
  login                     sign in to your ViDE account with Telegram (the
                            account is made the first time; no passwords)
  logout                    sign out
  account                   the signed-in ViDE account
  config                    where the settings are

Two toolsets: the agent's own (bash, edit, view: any project; bash runs in
a bubblewrap sandbox when it is installed), and plugins, programs whose
commands the model runs through bash: a ViDE project gets the vide plugin
(`vide <tool> key=value`). MCP servers (settings: \"servers\") add more.

Plugins with panels (plugin.json, PLUGINS.md) add tools and panels too:
ViDE comes from the vide-dev plugin: videx plugin install <ViDe2D folder>.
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
        "plugins" => list_plugins(&cfg, &project),
        "update" => update_cmd(&cfg, &args),
        "login" => login_cmd(),
        "logout" => account::logout().map(|()| println!("Signed out.")),
        "account" | "whoami" => account_cmd(),
        "plugin" => plugin_cmd(cfg, &args),
        "workspace-mcp" => workspace::serve(&dir.clone().unwrap_or_else(|| PathBuf::from("."))),
        "config" => {
            println!("{}", config::config_path().display());
            Ok(())
        }
        _ => Err(format!("unknown command {cmd:?}; see videx help")),
    };
    if let Err(e) = r {
        die(&e);
    }
}

fn die(e: &str) -> ! {
    eprintln!("videx: {e}");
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
        return Err("the AI is not set up: run \"videx setup\" (or set VIDEX_AI_BASE_URL and VIDEX_AI_MODEL)".into());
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
            eprintln!("videx: {e}");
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

fn login_cmd() -> Result<(), String> {
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s = account::login(
        |url| {
            eprintln!("Signing in with Telegram. If the browser does not open, open:\n  {url}");
            if let Err(e) = account::open_browser(url) {
                eprintln!("{e}");
            }
        },
        &cancel,
    )?;
    println!(
        "Signed in to ViDE as {} (account {}).",
        s.account.label(),
        s.account.id
    );
    Ok(())
}

fn account_cmd() -> Result<(), String> {
    let Some(s) = account::load() else {
        println!("Not signed in. videx login signs in with Telegram.");
        return Ok(());
    };
    let s = match account::refresh(&s) {
        Ok(s) => s,
        Err(e) if e == account::SIGNED_OUT => return Err(e),
        Err(e) => {
            eprintln!("({e}; showing what is saved)");
            s
        }
    };
    let a = &s.account;
    println!("ViDE account  {}", a.id);
    println!("name          {}", a.name);
    if a.telegram.username.is_empty() {
        println!("Telegram      id {}", a.telegram.id);
    } else {
        println!(
            "Telegram      @{} (id {})",
            a.telegram.username, a.telegram.id
        );
    }
    println!("server        {}", s.server);
    Ok(())
}

fn update_cmd(cfg: &Config, args: &[String]) -> Result<(), String> {
    println!("videx {}", update::current());
    let Some(u) = update::check(&cfg.update_url)? else {
        println!("No newer version (in Downloads or on the site).");
        return Ok(());
    };
    println!("Version {} from {}", u.version, u.from());
    if !u.notes.is_empty() {
        println!("{}", u.notes);
    }
    if args.first().map(String::as_str) == Some("--check") {
        return Ok(());
    }
    let target = update::target()?;
    if !prompt(&format!("Replace {}? (y/N) ", target.display()))
        .to_lowercase()
        .starts_with('y')
    {
        return Ok(());
    }
    update::install(&u, &target)?;
    println!(
        "Updated to {}; the old one is {}.old",
        u.version,
        target.display()
    );
    Ok(())
}

fn list_plugins(cfg: &Config, project: &std::path::Path) -> Result<(), String> {
    let (list, errors) = plugins::discover(project);
    for p in &list {
        let m = &p.manifest;
        let origin = match p.origin {
            plugins::Origin::Builtin => "built in",
            plugins::Origin::Installed => "installed",
            plugins::Origin::Dev => "this folder",
        };
        let state = if cfg.plugin_enabled(&m.id) {
            ""
        } else {
            ", off"
        };
        println!(
            "{:<16} {:<8} ({origin}{state}) {}",
            m.id,
            m.version,
            m.description.lines().next().unwrap_or("")
        );
        if !m.permissions.is_empty() {
            println!("{:<16} permissions: {}", "", m.permissions.join(", "));
        }
    }
    for e in errors {
        eprintln!("broken: {e}");
    }
    println!(
        "\nInstalled plugins live in {}",
        plugins::plugins_dir().display()
    );
    Ok(())
}

fn plugin_cmd(mut cfg: Config, args: &[String]) -> Result<(), String> {
    let usage = "usage: videx plugin install <folder> | remove <id> | enable <id> | disable <id> | new <id>";
    let (Some(op), Some(arg)) = (args.first(), args.get(1)) else {
        return Err(usage.into());
    };
    match op.as_str() {
        "install" => {
            let src = PathBuf::from(arg);
            let m = plugins::read_manifest(&src)?;
            println!("{} {} — {}", m.id, m.version, m.description);
            println!(
                "It runs as a program with your rights. It asks for: {}",
                if m.permissions.is_empty() {
                    "nothing".to_string()
                } else {
                    m.permissions.join(", ")
                }
            );
            if !m.build.is_empty() {
                println!("It is built with: {}", m.build.join(" "));
            }
            if !prompt("Install? (y/N) ").to_lowercase().starts_with('y') {
                return Ok(());
            }
            let p = plugins::install(&src)?;
            println!("Installed in {}", p.dir.unwrap().display());
            Ok(())
        }
        "remove" => {
            plugins::remove(arg)?;
            println!("Removed {arg}");
            Ok(())
        }
        "enable" | "disable" => {
            cfg.disabled_plugins.retain(|d| d != arg);
            if op == "disable" {
                cfg.disabled_plugins.push(arg.clone());
            }
            Config::set_field("disabled_plugins", json!(cfg.disabled_plugins))?;
            println!("{arg}: {}", if op == "disable" { "off" } else { "on" });
            Ok(())
        }
        "new" => {
            let root =
                plugins::scaffold(&std::env::current_dir().map_err(|e| e.to_string())?, arg)?;
            println!(
                "Made {}.\nOpen it: videx -C {} — then ask the agent what the plugin should do.",
                root.display(),
                root.display()
            );
            Ok(())
        }
        _ => Err(usage.into()),
    }
}

fn servers(cfg: Config, project: PathBuf) -> Result<(), String> {
    if cfg.native_on() {
        let n = native::Native::new(&cfg, &project);
        println!("videx (the agent's own tools): {}", n.note);
        for t in n.tools() {
            println!(
                "  {:<18} {}",
                t.name,
                t.description.split(". ").next().unwrap_or("")
            );
        }
    } else {
        println!("videx (the agent's own tools): off");
    }
    for pc in plugins::collect(&cfg, &project).toolsets {
        if !pc.applies_to(&project) {
            println!("{} plugin (off here)", pc.name);
            continue;
        }
        match plugin::Plugin::load(&pc, &project) {
            Ok(p) => {
                println!(
                    "{} plugin: {} tools, run as `{} <tool> ...`",
                    p.name,
                    p.tools.len(),
                    p.shell_prefix()
                );
                for (name, kind, desc) in &p.tools {
                    println!("  {name:<18} {kind:<11} {desc}");
                }
            }
            Err(e) => println!("{} plugin: {e}", pc.name),
        }
    }
    let (list, errors) = plugins::servers(&cfg, &project);
    for e in errors {
        println!("{e}");
    }
    for sc in list {
        if !sc.applies_to(&project) && sc.plugin_dir.is_empty() {
            println!("{} (off here)", sc.name);
            continue;
        }
        match mcp::Server::connect(&sc, &project) {
            Ok(s) => {
                let panels = ui::panels_of(&s.name, &s.capabilities);
                let titles: Vec<_> = panels.iter().map(|p| p.title.as_str()).collect();
                if s.panels_only {
                    println!(
                        "{}: panels {} (its tools are not the agent's)",
                        s.name,
                        titles.join(", ")
                    );
                    continue;
                }
                println!("{}: {} tools", s.name, s.tools.len());
                if !titles.is_empty() {
                    println!("  panels: {}", titles.join(", "));
                }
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
