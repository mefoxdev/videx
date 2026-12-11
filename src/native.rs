//! The agent's own tools, the same for every kind of project (ViDE, Godot,
//! Phaser, anything): `bash` runs a command in the project folder, `edit`
//! changes or writes a file of the project, `view` shows a file (pictures to
//! a model that sees them). Everything a project's own programs can do (a
//! plugin like ViDE's `vide`, `godot --headless`, `npm test`) goes through
//! bash.
//!
//! bash runs in a sandbox when it can (bubblewrap on Linux): the system is
//! read-only, only the project, a scratch folder and the build caches can be
//! written, keys and settings are not there at all, and the variables that
//! hold secrets are taken out. Without a sandbox, every command waits for the
//! person's yes (in the "ask" mode).

use crate::config::{self, Config};
use crate::mcp::{Kind, Part, ToolInfo, ToolResult};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The most of a command's output the model gets (the start and the end).
const OUTPUT_MAX: usize = 30_000;
const TIMEOUT_DEFAULT: u64 = 120;
const TIMEOUT_MAX: u64 = 1800;

pub struct Native {
    pub project: PathBuf,
    /// Where commands keep their temporary files (TMPDIR): pictures a plugin
    /// writes land here, and `view` may read them.
    pub scratch: PathBuf,
    /// The sandbox, when bash runs in one.
    sandbox: Option<Bwrap>,
    /// bash may run at all (no: "bwrap" was asked for and does not work, or
    /// read-only mode without a sandbox).
    bash_ok: bool,
    read_only: bool,
    /// Why there is no sandbox, for the person.
    pub note: String,
}

struct Bwrap {
    program: PathBuf,
    network: bool,
    hide: Vec<PathBuf>,
    write: Vec<PathBuf>,
}

impl Native {
    pub fn new(cfg: &Config, project: &Path) -> Native {
        static SESSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let scratch = std::env::temp_dir().join(format!(
            "videx-{}-{}",
            std::process::id(),
            SESSIONS.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&scratch);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700));
        }
        let read_only = cfg.mode() == "read";
        let mut n = Native {
            project: project.to_path_buf(),
            scratch,
            sandbox: None,
            bash_ok: true,
            read_only,
            note: String::new(),
        };
        let want = cfg.sandbox();
        if want != "off" {
            match Bwrap::find(cfg) {
                Ok(b) => n.sandbox = Some(b),
                Err(e) if want == "bwrap" => {
                    n.bash_ok = false;
                    n.note = format!("bash is off: the sandbox does not work ({e})");
                }
                Err(e) => n.note = format!("no sandbox ({e}): every command asks first"),
            }
        } else {
            n.note = "no sandbox (sandbox: off): every command asks first".into();
        }
        if read_only && n.sandbox.is_none() {
            n.bash_ok = false;
            n.note = "bash is off in the read-only mode without a sandbox".into();
        }
        if n.note.is_empty() {
            n.note = format!(
                "sandbox: bubblewrap, {}",
                if n.sandbox.as_ref().unwrap().network {
                    "with network"
                } else {
                    "no network"
                }
            );
        }
        n
    }

    pub fn sandboxed(&self) -> bool {
        self.sandbox.is_some()
    }

    /// The tools as the model sees them.
    pub fn tools(&self) -> Vec<ToolInfo> {
        let mut out = vec![];
        if self.bash_ok {
            let kind = if self.read_only {
                Kind::Read // the project is mounted read-only
            } else if self.sandboxed() {
                Kind::Write
            } else {
                Kind::Destructive
            };
            out.push(ToolInfo {
                name: "bash".into(),
                description: format!(
                    "Run a bash command in the project folder and get its output (stdout and stderr together) and exit code. Every call starts a new shell in the project folder: chain steps with && or ;. Use it to look around (ls, rg, find, git log), to run the project's own tools (a plugin's commands, godot --headless, npm run build, go test) and to change many files at once. For one change in one file prefer edit. Output over {OUTPUT_MAX} characters is cut in the middle. {}",
                    if self.read_only {
                        "Read-only mode: the project cannot be changed."
                    } else if self.sandboxed() {
                        "It runs in a sandbox: only the project folder, the temporary folder and build caches can be written; the rest of the system is read-only. Programs left running in the background stop when the command ends."
                    } else {
                        "It runs on the author's computer, and the author approves every command."
                    }
                ),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "command": {"type": "string", "description": "the bash command"},
                        "timeout": {"type": "integer", "description": format!("seconds before it is stopped (default {TIMEOUT_DEFAULT}, at most {TIMEOUT_MAX})")}
                    },
                    "required": ["command"],
                    "additionalProperties": false
                }),
                kind,
            });
        }
        if !self.read_only {
            out.push(ToolInfo {
                name: "edit".into(),
                description: "Change a file of the project. With old and new: replace the exact text old (it must occur exactly once; include nearby lines to make it unique, or set all) by new; new may be empty to delete. With content: write the whole file (made, with its folders, if it does not exist). Keep the file's indentation (tabs stay tabs).".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "relative to the project folder"},
                        "old": {"type": "string", "description": "the exact text to replace"},
                        "new": {"type": "string", "description": "what replaces it"},
                        "all": {"type": "boolean", "description": "replace every occurrence of old"},
                        "content": {"type": "string", "description": "the whole new file, instead of old and new"}
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }),
                kind: Kind::Write,
            });
        }
        out.push(ToolInfo {
            name: "view".into(),
            description: "Look at a file: a text file comes with line numbers (from offset, up to limit lines); a picture (png, jpg, gif, webp, bmp) is shown to you as an image. The path is relative to the project folder, or a picture a command wrote to the temporary folder.".into(),
            schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer", "description": "first line, from 1 (default 1)"},
                    "limit": {"type": "integer", "description": "how many lines (default 400)"}
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            kind: Kind::Read,
        });
        out
    }

    pub fn call(&self, name: &str, args: &Value, cancel: &Arc<AtomicBool>) -> ToolResult {
        let s = |k: &str| args[k].as_str();
        match name {
            "bash" => match s("command") {
                Some(c) if !c.trim().is_empty() => self.bash(
                    c,
                    args["timeout"].as_u64().unwrap_or(TIMEOUT_DEFAULT),
                    cancel,
                ),
                _ => ToolResult::fail("give a command"),
            },
            "edit" => match s("path") {
                Some(p) => self.edit(p, args),
                None => ToolResult::fail("give a path"),
            },
            "view" => match s("path") {
                Some(p) => self.view(
                    p,
                    args["offset"].as_u64().unwrap_or(1).max(1) as usize,
                    args["limit"].as_u64().unwrap_or(400).clamp(1, 5000) as usize,
                ),
                None => ToolResult::fail("give a path"),
            },
            _ => ToolResult::fail(format!("there is no tool {name:?}")),
        }
    }

    // -----------------------------------------------------------------------
    // bash

    /// The program and arguments that run `command`, in the sandbox or not.
    pub fn command_line(&self, command: &str) -> Vec<String> {
        let shell = if cfg!(windows) && which("bash").is_none() {
            vec![
                "powershell".to_string(),
                "-NoProfile".into(),
                "-Command".into(),
            ]
        } else {
            vec!["bash".to_string(), "-c".into()]
        };
        let mut v = match &self.sandbox {
            Some(b) => {
                let mut v = b.args(&self.project, &self.scratch, self.read_only);
                v.push("--".into());
                v
            }
            None => vec![],
        };
        v.extend(shell);
        v.push(command.to_string());
        v
    }

    pub fn bash(&self, command: &str, timeout: u64, cancel: &Arc<AtomicBool>) -> ToolResult {
        let timeout = Duration::from_secs(timeout.clamp(1, TIMEOUT_MAX));
        let line = self.command_line(command);
        // the output goes to a file: background programs that keep it open
        // do not hold the answer back
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let out_path = self
            .scratch
            .join(format!("out-{}.txt", N.fetch_add(1, Ordering::Relaxed)));
        let file = match std::fs::File::create(&out_path) {
            Ok(f) => f,
            Err(e) => return ToolResult::fail(format!("cannot make the output file: {e}")),
        };
        let mut cmd = Command::new(&line[0]);
        cmd.args(&line[1..])
            .current_dir(&self.project)
            .stdin(Stdio::null())
            .stdout(Stdio::from(file.try_clone().unwrap()))
            .stderr(Stdio::from(file));
        clean_env(&mut cmd);
        cmd.env("TMPDIR", &self.scratch);
        if let Some(b) = &self.sandbox {
            cmd.env("VIDEX_SANDBOX", if b.network { "net" } else { "nonet" });
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let start = Instant::now();
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_file(&out_path);
                return ToolResult::fail(format!("cannot start {}: {e}", line[0]));
            }
        };
        let mut stopped = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {}
                Err(e) => {
                    stopped = Some(format!("lost the command: {e}"));
                    break None;
                }
            }
            if cancel.load(Ordering::Relaxed) {
                stopped = Some("stopped by the author".into());
            } else if start.elapsed() > timeout {
                stopped = Some(format!(
                    "stopped after {}s (the timeout; give a bigger timeout, or run less at once)",
                    timeout.as_secs()
                ));
            }
            if stopped.is_some() {
                kill_tree(&mut child);
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        let output = read_capped(&out_path, OUTPUT_MAX);
        let _ = std::fs::remove_file(&out_path);
        let mut text = output.trim_end().to_string();
        if !text.is_empty() {
            text.push('\n');
        }
        match (status, stopped) {
            (_, Some(why)) => {
                text.push_str(&format!("({why})"));
                ToolResult {
                    parts: vec![Part::Text(text)],
                    is_error: true,
                }
            }
            (Some(st), None) => {
                let code = st.code().unwrap_or(-1);
                if code == 0 {
                    if text.is_empty() {
                        text = "(no output, exit code 0)".into();
                    } else {
                        text.push_str("(exit code 0)");
                    }
                } else {
                    text.push_str(&format!("(exit code {code})"));
                }
                ToolResult {
                    parts: vec![Part::Text(text)],
                    is_error: code != 0,
                }
            }
            (None, None) => ToolResult::fail("the command ended in an unknown way"),
        }
    }

    // -----------------------------------------------------------------------
    // edit

    fn edit(&self, path: &str, args: &Value) -> ToolResult {
        let full = match self.inside(path) {
            Ok(p) => p,
            Err(e) => return ToolResult::fail(e),
        };
        if let Some(content) = args["content"].as_str() {
            if args.get("old").is_some() || args.get("new").is_some() {
                return ToolResult::fail("give content, or old and new, not both");
            }
            if let Some(dir) = full.parent()
                && let Err(e) = std::fs::create_dir_all(dir)
            {
                return ToolResult::fail(format!("cannot make the folder: {e}"));
            }
            let existed = full.exists();
            return match std::fs::write(&full, content) {
                Ok(()) => ToolResult {
                    parts: vec![Part::Text(format!(
                        "{} {path} ({} lines)",
                        if existed { "wrote" } else { "made" },
                        content.lines().count()
                    ))],
                    is_error: false,
                },
                Err(e) => ToolResult::fail(format!("{path}: {e}")),
            };
        }
        let (Some(old), Some(new)) = (args["old"].as_str(), args["new"].as_str()) else {
            return ToolResult::fail(
                "give old and new (the text to replace and its replacement), or content (the whole file)",
            );
        };
        if old.is_empty() {
            return ToolResult::fail(
                "old is empty: give the text to replace, or content for a whole file",
            );
        }
        let text = match std::fs::read_to_string(&full) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return ToolResult::fail(format!("{path} does not exist; write it with content"));
            }
            Err(e) => return ToolResult::fail(format!("{path}: {e}")),
        };
        // models often send \n where the file has \r\n
        let crlf = text.contains("\r\n") && !old.contains("\r\n");
        let (old, new) = if crlf {
            (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"))
        } else {
            (old.to_string(), new.to_string())
        };
        let n = text.matches(&old).count();
        let all = args["all"].as_bool().unwrap_or(false);
        if n == 0 {
            return ToolResult::fail(format!(
                "old was not found in {path}{}; view the file and copy the text exactly (tabs, spaces)",
                near_miss(&text, &old)
            ));
        }
        if n > 1 && !all {
            return ToolResult::fail(format!(
                "old occurs {n} times in {path}: add nearby lines to make it unique, or set all"
            ));
        }
        let out = if all {
            text.replace(&old, &new)
        } else {
            text.replacen(&old, &new, 1)
        };
        match std::fs::write(&full, &out) {
            Ok(()) => {
                let line = text[..text.find(&old).unwrap()].lines().count().max(1);
                ToolResult {
                    parts: vec![Part::Text(format!(
                        "changed {path}: {n} place{} (first at line {line})",
                        if n == 1 { "" } else { "s" }
                    ))],
                    is_error: false,
                }
            }
            Err(e) => ToolResult::fail(format!("{path}: {e}")),
        }
    }

    /// A project-relative path, checked: it stays inside the project, also
    /// through links.
    fn inside(&self, path: &str) -> Result<PathBuf, String> {
        let p = Path::new(path.trim());
        let rel: PathBuf = if p.is_absolute() {
            match p.strip_prefix(&self.project) {
                Ok(r) => r.to_path_buf(),
                Err(_) => {
                    return Err(format!(
                        "{path} is outside the project folder; give a path relative to it"
                    ));
                }
            }
        } else {
            p.to_path_buf()
        };
        if rel.as_os_str().is_empty()
            || rel
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "{path}: give a path inside the project, without \"..\""
            ));
        }
        let full = self.project.join(&rel);
        // the deepest part that exists must really be inside the project
        let root = std::fs::canonicalize(&self.project).map_err(|e| e.to_string())?;
        let mut probe = full.clone();
        loop {
            if let Ok(real) = std::fs::canonicalize(&probe) {
                if !real.starts_with(&root) {
                    return Err(format!("{path} leads outside the project (a link)"));
                }
                break;
            }
            if !probe.pop() {
                break;
            }
        }
        Ok(full)
    }

    // -----------------------------------------------------------------------
    // view

    fn view(&self, path: &str, offset: usize, limit: usize) -> ToolResult {
        let p = Path::new(path.trim());
        let full = if p.is_absolute() && p.starts_with(&self.scratch) {
            if p.components().any(|c| matches!(c, Component::ParentDir)) {
                return ToolResult::fail("no \"..\" in the path");
            }
            p.to_path_buf()
        } else {
            match self.inside(path) {
                Ok(f) => f,
                Err(e) => return ToolResult::fail(e),
            }
        };
        let meta = match std::fs::metadata(&full) {
            Ok(m) => m,
            Err(e) => return ToolResult::fail(format!("{path}: {e}")),
        };
        if meta.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(&full)
                .map(|d| {
                    d.filter_map(|e| e.ok())
                        .map(|e| {
                            let n = e.file_name().to_string_lossy().into_owned();
                            if e.path().is_dir() { n + "/" } else { n }
                        })
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            return text_result(format!("{path}/ (a folder):\n{}", names.join("\n")));
        }
        let ext = full
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
        ) {
            return view_image(&full, path);
        }
        let mut f = match std::fs::File::open(&full) {
            Ok(f) => f,
            Err(e) => return ToolResult::fail(format!("{path}: {e}")),
        };
        let mut head = vec![0u8; 8192.min(meta.len() as usize)];
        let _ = f.read_exact(&mut head);
        if head.contains(&0) {
            return text_result(format!(
                "{path}: a binary file of {} bytes (use bash, or the project's tools, to look into it)",
                meta.len()
            ));
        }
        if meta.len() > 20 << 20 {
            return ToolResult::fail(format!(
                "{path} is {} MB: look at a part with bash (head, sed -n, rg)",
                meta.len() >> 20
            ));
        }
        let text = match std::fs::read(&full) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => return ToolResult::fail(format!("{path}: {e}")),
        };
        let total = text.lines().count();
        let mut out = String::new();
        for (i, l) in text.lines().enumerate().skip(offset - 1).take(limit) {
            let l = if l.chars().count() > 2000 {
                l.chars().take(2000).collect::<String>() + "…"
            } else {
                l.to_string()
            };
            out.push_str(&format!("{:>6}\t{l}\n", i + 1));
        }
        if total == 0 {
            out = format!("{path} is empty\n");
        } else if offset > total {
            out = format!("{path} has {total} lines\n");
        } else if offset - 1 + limit < total {
            out.push_str(&format!(
                "({} more lines: offset={})\n",
                total - (offset - 1 + limit),
                offset + limit
            ));
        }
        text_result(out)
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

fn text_result(s: String) -> ToolResult {
    ToolResult {
        parts: vec![Part::Text(s)],
        is_error: false,
    }
}

fn view_image(full: &Path, path: &str) -> ToolResult {
    let img = match image::open(full) {
        Ok(i) => i,
        Err(e) => return ToolResult::fail(format!("{path}: not a picture I can read: {e}")),
    };
    let (w, h) = (img.width(), img.height());
    // small pixel art is enlarged (nearest) so the model sees the pixels;
    // big pictures are made smaller
    let img = if w.max(h) < 256 {
        let k = (512 / w.max(h).max(1)).max(1);
        img.resize(w * k, h * k, image::imageops::FilterType::Nearest)
    } else if w.max(h) > 1600 {
        img.resize(1600, 1600, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut png = std::io::Cursor::new(Vec::new());
    if let Err(e) = img.write_to(&mut png, image::ImageFormat::Png) {
        return ToolResult::fail(format!("{path}: {e}"));
    }
    ToolResult {
        parts: vec![
            Part::Text(format!("{path}: {w}x{h} pixels")),
            Part::Png(png.into_inner()),
        ],
        is_error: false,
    }
}

/// Where the text almost matched: the first line of old, found alone.
fn near_miss(text: &str, old: &str) -> String {
    let first = old
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if first.is_empty() {
        return String::new();
    }
    for (i, l) in text.lines().enumerate() {
        if l.trim() == first {
            return format!(
                " (its first line is at line {}: the lines after it, or the indentation, differ)",
                i + 1
            );
        }
    }
    String::new()
}

/// Reads at most `max` characters of the file: the start and the end.
fn read_capped(path: &Path, max: usize) -> String {
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len() as usize).unwrap_or(0);
    let mut buf = Vec::new();
    if len <= max {
        let _ = f.read_to_end(&mut buf);
        return String::from_utf8_lossy(&buf).into_owned();
    }
    let head = max / 3;
    let tail = max - head;
    let mut a = vec![0u8; head];
    let _ = f.read_exact(&mut a);
    let _ = f.seek(SeekFrom::Start((len - tail) as u64));
    let _ = f.read_to_end(&mut buf);
    format!(
        "{}\n… ({} characters left out) …\n{}",
        String::from_utf8_lossy(&a),
        len - max,
        String::from_utf8_lossy(&buf)
    )
}

/// Takes the variables that hold secrets out of a command's environment:
/// the model's API key first of all.
fn clean_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        let name = k.to_string_lossy().to_uppercase();
        let secret = [
            "KEY",
            "TOKEN",
            "SECRET",
            "PASSWORD",
            "PASSWD",
            "CREDENTIAL",
            "COOKIE",
        ]
        .iter()
        .any(|w| name.contains(w))
            || name.starts_with("VIDEX_AI_")
            || name.starts_with("VIDE_AI_")
            || name == "SSH_AUTH_SOCK"
            || name == "GPG_AGENT_INFO";
        if secret {
            cmd.env_remove(&k);
        }
    }
}

#[cfg(unix)]
fn kill_tree(child: &mut std::process::Child) {
    // the command runs in its own process group: stop all of it
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{}", child.id())])
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
}

#[cfg(not(unix))]
fn kill_tree(child: &mut std::process::Child) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
}

/// Finds a program on PATH.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
        #[cfg(windows)]
        {
            let p = dir.join(format!("{name}.exe"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

impl Bwrap {
    /// Finds bubblewrap and makes sure it can start here (user namespaces
    /// may be closed).
    fn find(cfg: &Config) -> Result<Bwrap, String> {
        if !cfg!(target_os = "linux") {
            return Err("bubblewrap is Linux only".into());
        }
        let program = which("bwrap").ok_or("bubblewrap (bwrap) is not installed")?;
        let expand = |list: Vec<String>| -> Vec<PathBuf> {
            let e = config::ServerConfig::default();
            list.iter()
                .map(|s| PathBuf::from(e.expand(s, Path::new(""))))
                .collect()
        };
        let b = Bwrap {
            program,
            network: cfg.sandbox_network.unwrap_or(true),
            hide: expand(
                cfg.sandbox_hide
                    .clone()
                    .unwrap_or_else(config::default_hidden),
            ),
            write: expand(
                cfg.sandbox_write
                    .clone()
                    .unwrap_or_else(config::default_writable),
            ),
        };
        let st = Command::new(&b.program)
            .args(["--ro-bind", "/", "/", "--dev", "/dev", "--", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        if !st.status.success() {
            let err = String::from_utf8_lossy(&st.stderr).trim().to_string();
            return Err(format!("bwrap cannot start here: {err}"));
        }
        Ok(b)
    }

    fn args(&self, project: &Path, scratch: &Path, read_only: bool) -> Vec<String> {
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let mut v: Vec<String> = vec![
            s(&self.program),
            "--ro-bind".into(),
            "/".into(),
            "/".into(),
            "--dev".into(),
            "/dev".into(),
            "--proc".into(),
            "/proc".into(),
            "--tmpfs".into(),
            "/tmp".into(),
        ];
        for h in &self.hide {
            match std::fs::symlink_metadata(h) {
                Ok(m) if m.is_dir() => v.extend(["--tmpfs".into(), s(h)]),
                Ok(_) => v.extend(["--ro-bind".into(), "/dev/null".into(), s(h)]),
                Err(_) => {}
            }
        }
        for w in &self.write {
            if w.is_dir() {
                v.extend(["--bind".into(), s(w), s(w)]);
            }
        }
        v.extend(["--bind".into(), s(scratch), s(scratch)]);
        v.extend([
            if read_only { "--ro-bind" } else { "--bind" }.into(),
            s(project),
            s(project),
        ]);
        v.extend([
            "--unshare-pid".into(),
            "--unshare-ipc".into(),
            "--die-with-parent".into(),
            "--new-session".into(),
        ]);
        if !self.network {
            v.push("--unshare-net".into());
        }
        v.extend(["--chdir".into(), s(project)]);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(dir: &Path, sandbox: &str) -> Native {
        let cfg = Config {
            sandbox: sandbox.into(),
            ..Default::default()
        };
        Native::new(&cfg, dir)
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("videx-native-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    #[test]
    fn edit_replaces_once_and_writes() {
        let d = tmp("edit");
        let n = native(&d, "off");
        let ok = |r: ToolResult| {
            assert!(!r.is_error, "{}", r.text());
            r.text()
        };
        ok(n.edit(
            "src/a.txt",
            &json!({"path":"src/a.txt","content":"one\n\ttwo\none\n"}),
        ));
        let r = n.edit(
            "src/a.txt",
            &json!({"path":"src/a.txt","old":"one","new":"1"}),
        );
        assert!(r.is_error && r.text().contains("2 times"));
        ok(n.edit(
            "src/a.txt",
            &json!({"path":"src/a.txt","old":"\ttwo\none","new":"\t2\none"}),
        ));
        ok(n.edit(
            "src/a.txt",
            &json!({"path":"src/a.txt","old":"one","new":"1","all":true}),
        ));
        assert_eq!(
            std::fs::read_to_string(d.join("src/a.txt")).unwrap(),
            "1\n\t2\n1\n"
        );
        let r = n.edit(
            "src/a.txt",
            &json!({"path":"src/a.txt","old":"  2","new":"x"}),
        );
        assert!(r.is_error && r.text().contains("not found"), "{}", r.text());
        assert!(
            n.edit("../x", &json!({"path":"../x","content":""}))
                .is_error
        );
        assert!(
            n.edit("/etc/passwd", &json!({"path":"/etc/passwd","content":""}))
                .is_error
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn links_cannot_lead_out() {
        let d = tmp("link");
        let outside = tmp("outside");
        std::os::unix::fs::symlink(&outside, d.join("out")).unwrap();
        let n = native(&d, "off");
        let r = n.edit("out/x", &json!({"path":"out/x","content":"no"}));
        assert!(r.is_error && r.text().contains("outside"), "{}", r.text());
        assert!(!outside.join("x").exists());
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn view_numbers_lines_and_pages() {
        let d = tmp("view");
        let n = native(&d, "off");
        let body: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        std::fs::write(d.join("f.txt"), body).unwrap();
        let t = n.view("f.txt", 3, 2).text();
        assert!(
            t.contains("     3\tline 3") && t.contains("     4\tline 4"),
            "{t}"
        );
        assert!(t.contains("6 more lines: offset=5"), "{t}");
        // a picture comes as an image
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
        img.save(d.join("p.png")).unwrap();
        let r = n.view("p.png", 1, 10);
        assert!(!r.is_error && r.images().len() == 1, "{}", r.text());
        // and pictures in the scratch folder too
        std::fs::copy(d.join("p.png"), n.scratch.join("shot.png")).unwrap();
        let r = n.view(&n.scratch.join("shot.png").to_string_lossy(), 1, 10);
        assert!(!r.is_error, "{}", r.text());
        assert!(n.view("/etc/hostname", 1, 10).is_error);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn bash_runs_in_the_project_and_stops() {
        let d = tmp("bash");
        let n = native(&d, "off");
        let never = Arc::new(AtomicBool::new(false));
        // SAFETY: tests set no other variable that runs concurrently with this one
        unsafe { std::env::set_var("VIDEX_TEST_API_KEY", "sk-secret") };
        let r = n.bash(
            "pwd; echo \"[$VIDEX_TEST_API_KEY]\"; echo err >&2",
            10,
            &never,
        );
        let t = r.text();
        assert!(!r.is_error, "{t}");
        assert!(
            t.contains(&*d.to_string_lossy()) && t.contains("[]") && t.contains("err"),
            "{t}"
        );
        let r = n.bash("exit 3", 10, &never);
        assert!(r.is_error && r.text().contains("exit code 3"));
        let start = Instant::now();
        let r = n.bash("sleep 30", 1, &never);
        assert!(r.is_error && r.text().contains("timeout"), "{}", r.text());
        assert!(start.elapsed() < Duration::from_secs(5));
        let r = n.bash("seq 1 100000", 10, &never);
        assert!(r.text().contains("left out") && r.text().len() < OUTPUT_MAX + 500);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Runs only where bubblewrap works.
    #[test]
    fn sandbox_keeps_the_rest_safe() {
        let d = tmp("sbx");
        // outside /tmp (the sandbox has its own /tmp anyway)
        let away = |n: &str| {
            let p = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("sbx-{n}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            p
        };
        let secret = away("secret");
        std::fs::write(secret.join("key"), "sk-secret").unwrap();
        let outside = away("outside");
        let cfg = Config {
            sandbox: "bwrap".into(),
            sandbox_hide: Some(vec![secret.to_string_lossy().into()]),
            sandbox_write: Some(vec![]),
            ..Default::default()
        };
        let n = Native::new(&cfg, &d);
        if !n.sandboxed() {
            eprintln!("skipped: {}", n.note);
            return;
        }
        let never = Arc::new(AtomicBool::new(false));
        let r = n.bash(
            &format!(
                "echo in > inside.txt; echo out > {0}/x.txt; cat {1}/key; echo pic > \"$TMPDIR/shot.txt\"; echo done",
                outside.display(),
                secret.display()
            ),
            20,
            &never,
        );
        let t = r.text();
        assert!(t.contains("done"), "{t}");
        assert!(!t.contains("sk-secret"), "{t}");
        assert_eq!(
            std::fs::read_to_string(d.join("inside.txt")).unwrap(),
            "in\n"
        );
        assert!(!outside.join("x.txt").exists(), "{t}");
        assert!(n.scratch.join("shot.txt").exists(), "{t}");
        // read-only mode: the project cannot be written either
        let ro = Native::new(
            &Config {
                mode: "read".into(),
                ..cfg
            },
            &d,
        );
        let r = ro.bash("echo x > inside.txt", 20, &never);
        assert!(r.is_error, "{}", r.text());
        assert_eq!(
            std::fs::read_to_string(d.join("inside.txt")).unwrap(),
            "in\n"
        );
        for p in [&d, &secret, &outside] {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    #[test]
    fn bwrap_line_hides_and_binds() {
        let d = tmp("bw");
        let home = tmp("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".netrc"), "x").unwrap();
        let b = Bwrap {
            program: "bwrap".into(),
            network: false,
            hide: vec![
                home.join(".ssh"),
                home.join(".netrc"),
                home.join(".nothing"),
            ],
            write: vec![home.clone()],
        };
        let v = b.args(&d, Path::new("/tmp/scratch"), true).join(" ");
        assert!(
            v.contains(&format!("--tmpfs {}", home.join(".ssh").display())),
            "{v}"
        );
        assert!(v.contains(&format!(
            "--ro-bind /dev/null {}",
            home.join(".netrc").display()
        )));
        assert!(!v.contains(".nothing"));
        assert!(
            v.contains(&format!("--ro-bind {0} {0}", d.display())),
            "{v}"
        );
        assert!(v.contains("--unshare-net"));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&home);
    }
}
