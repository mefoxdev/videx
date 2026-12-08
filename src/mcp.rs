//! A Model Context Protocol client: the agent's tools come from MCP servers,
//! started as programs over stdio (like ViDE's `vide mcp`) or reached over
//! HTTP (like ViDE Studio's server). Newline-delimited JSON-RPC 2.0.

use crate::config::ServerConfig;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// What a tool may change, from the server's annotations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Write,
    Destructive,
}

#[derive(Clone, Debug)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub schema: Value,
    pub kind: Kind,
}

/// One piece of a tool's answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Png(Vec<u8>),
}

#[derive(Clone, Debug, Default)]
pub struct ToolResult {
    pub parts: Vec<Part>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn fail(msg: impl Into<String>) -> ToolResult {
        ToolResult {
            parts: vec![Part::Text(msg.into())],
            is_error: true,
        }
    }

    /// The text of the result (images as a note).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (i, p) in self.parts.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            match p {
                Part::Text(t) => out.push_str(t),
                Part::Png(b) => out.push_str(&format!("[image, {} bytes of PNG]", b.len())),
            }
        }
        out
    }

    pub fn images(&self) -> Vec<Vec<u8>> {
        self.parts
            .iter()
            .filter_map(|p| {
                if let Part::Png(b) = p {
                    Some(b.clone())
                } else {
                    None
                }
            })
            .collect()
    }
}

enum Transport {
    Stdio {
        child: Child,
        stdin: Mutex<Option<ChildStdin>>,
        incoming: Mutex<Receiver<Value>>,
    },
    Http {
        url: String,
        token: String,
        headers: Vec<(String, String)>,
        session: Mutex<String>,
    },
}

/// A connected MCP server.
pub struct Server {
    pub name: String,
    pub instructions: String,
    /// What the server said it can do (plugins put their panels here).
    pub capabilities: Value,
    /// Its tools are not the agent's: it is here for its panels.
    pub panels_only: bool,
    pub tools: Vec<ToolInfo>,
    /// Text of the resources read at the start (config `preload`).
    pub preloaded: Vec<(String, String)>,
    transport: Transport,
    next_id: AtomicU64,
    /// The last lines the program wrote to stderr.
    pub stderr: Arc<Mutex<VecDeque<String>>>,
    /// One request at a time: ViDE's tools edit the same files.
    busy: Mutex<()>,
}

const STDERR_LINES: usize = 200;

impl Server {
    /// Starts or reaches the server, shakes hands and lists its tools.
    pub fn connect(cfg: &ServerConfig, project: &Path) -> Result<Server, String> {
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let transport = if !cfg.command.is_empty() {
            let mut cmd = Command::new(cfg.expand(&cfg.command, project));
            cmd.args(cfg.args.iter().map(|a| cfg.expand(a, project)));
            for (k, v) in &cfg.env {
                cmd.env(k, cfg.expand(v, project));
            }
            cmd.current_dir(if cfg.cwd.is_empty() {
                project.to_string_lossy().into_owned()
            } else {
                cfg.expand(&cfg.cwd, project)
            });
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| format!("{}: cannot start {}: {e}", cfg.name, cfg.command))?;
            let stdin = child.stdin.take().unwrap();
            let stdout = child.stdout.take().unwrap();
            let err = child.stderr.take().unwrap();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match r.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if let Ok(v) = serde_json::from_str::<Value>(line.trim())
                                && tx.send(v).is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            });
            let log = stderr.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let mut l = log.lock().unwrap();
                    if l.len() >= STDERR_LINES {
                        l.pop_front();
                    }
                    l.push_back(line);
                }
            });
            Transport::Stdio {
                child,
                stdin: Mutex::new(Some(stdin)),
                incoming: Mutex::new(rx),
            }
        } else if !cfg.url.is_empty() {
            let mut token = String::new();
            if !cfg.token_env.is_empty() {
                token = std::env::var(&cfg.token_env).unwrap_or_default();
            }
            if token.is_empty() && !cfg.token_file.is_empty() {
                let p = cfg.expand(&cfg.token_file, project);
                token = std::fs::read_to_string(&p)
                    .map_err(|e| format!("{}: the token {p}: {e}", cfg.name))?
                    .trim()
                    .to_string();
            }
            Transport::Http {
                url: cfg.expand(&cfg.url, project),
                token,
                headers: cfg
                    .headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                session: Mutex::new(String::new()),
            }
        } else {
            return Err(format!("{}: give a command or a url", cfg.name));
        };
        let mut s = Server {
            name: cfg.name.clone(),
            instructions: String::new(),
            capabilities: Value::Null,
            panels_only: cfg.panels_only,
            tools: vec![],
            preloaded: vec![],
            transport,
            next_id: AtomicU64::new(1),
            stderr,
            busy: Mutex::new(()),
        };
        let never = Arc::new(AtomicBool::new(false));
        let init = s
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "videx", "version": env!("CARGO_PKG_VERSION")}
                }),
                Some(Duration::from_secs(30)),
                &never,
            )
            .map_err(|e| s.explain(e))?;
        s.instructions = init["instructions"].as_str().unwrap_or("").to_string();
        s.capabilities = init["capabilities"].clone();
        s.notify("notifications/initialized", json!({}))?;
        // a plugin may give only panels, no tools
        let has_tools = s.capabilities.get("tools").is_some() || s.capabilities.is_null();
        let mut cursor: Option<String> = None;
        loop {
            if !has_tools {
                break;
            }
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let r = s
                .request("tools/list", params, Some(Duration::from_secs(30)), &never)
                .map_err(|e| s.explain(e))?;
            for t in r["tools"].as_array().into_iter().flatten() {
                let ann = &t["annotations"];
                let kind = if ann["destructiveHint"] == json!(true) {
                    Kind::Destructive
                } else if ann["readOnlyHint"] == json!(true) {
                    Kind::Read
                } else {
                    Kind::Write
                };
                s.tools.push(ToolInfo {
                    name: t["name"].as_str().unwrap_or("").into(),
                    description: t["description"].as_str().unwrap_or("").into(),
                    schema: if t["inputSchema"].is_object() {
                        t["inputSchema"].clone()
                    } else {
                        json!({"type": "object"})
                    },
                    kind,
                });
            }
            cursor = r["nextCursor"].as_str().map(String::from);
            if cursor.is_none() {
                break;
            }
        }
        for uri in &cfg.preload {
            if let Ok(r) = s.request(
                "resources/read",
                json!({"uri": uri}),
                Some(Duration::from_secs(30)),
                &never,
            ) {
                let text: String = r["contents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["text"].as_str())
                    .collect();
                if !text.is_empty() {
                    s.preloaded.push((uri.clone(), text));
                }
            }
        }
        Ok(s)
    }

    fn explain(&self, e: String) -> String {
        let tail: Vec<String> = self
            .stderr
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(5)
            .rev()
            .cloned()
            .collect();
        if tail.is_empty() {
            format!("{}: {e}", self.name)
        } else {
            format!("{}: {e}\n{}", self.name, tail.join("\n"))
        }
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr.lock().unwrap().iter().cloned().collect()
    }

    /// Calls a tool. `cancel` stops waiting (and tells the server).
    pub fn call_tool(&self, name: &str, args: Value, cancel: &Arc<AtomicBool>) -> ToolResult {
        let args = if args.is_null() { json!({}) } else { args };
        match self.request(
            "tools/call",
            json!({"name": name, "arguments": args}),
            None,
            cancel,
        ) {
            Ok(r) => parse_result(&r),
            Err(e) => ToolResult::fail(e),
        }
    }

    fn send_line(&self, msg: &Value) -> Result<(), String> {
        match &self.transport {
            Transport::Stdio { stdin, .. } => {
                let mut g = stdin.lock().unwrap();
                let w = g.as_mut().ok_or("the server is closed")?;
                let mut line = serde_json::to_vec(msg).unwrap();
                line.push(b'\n');
                w.write_all(&line)
                    .and_then(|_| w.flush())
                    .map_err(|e| format!("the server stopped: {e}"))
            }
            Transport::Http { .. } => self.post(msg, 0).map(|_| ()),
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send_line(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Sends a request and waits for its answer.
    pub fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value, String> {
        let _one = self.busy.lock().unwrap();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let answer = match &self.transport {
            Transport::Http { .. } => self.post(&msg, id)?,
            Transport::Stdio { incoming, .. } => {
                self.send_line(&msg)?;
                let rx = incoming.lock().unwrap();
                let start = Instant::now();
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        let _ = self.notify(
                            "notifications/cancelled",
                            json!({"requestId": id, "reason": "stopped by the user"}),
                        );
                        return Err(crate::llm::CANCELLED.into());
                    }
                    if let Some(t) = timeout
                        && start.elapsed() > t
                    {
                        return Err(format!("{method}: no answer in {}s", t.as_secs()));
                    }
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(v) => {
                            if v["id"] == json!(id)
                                && (v.get("result").is_some() || v.get("error").is_some())
                            {
                                break v;
                            }
                            self.answer_server_request(&v);
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            return Err("the server stopped".into());
                        }
                    }
                }
            }
        };
        if let Some(e) = answer.get("error") {
            return Err(format!(
                "{method}: {}",
                e["message"].as_str().unwrap_or("error")
            ));
        }
        Ok(answer["result"].clone())
    }

    /// Servers may ask the client things too (ping); videx offers nothing else.
    fn answer_server_request(&self, v: &Value) {
        let (Some(method), Some(id)) = (v["method"].as_str(), v.get("id")) else {
            return;
        };
        let reply = if method == "ping" {
            json!({"jsonrpc": "2.0", "id": id, "result": {}})
        } else {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported by videx"}})
        };
        let _ = self.send_line(&reply);
    }

    /// One HTTP exchange (streamable HTTP: a JSON answer, or server-sent
    /// events carrying it). id 0: a notification or a reply, no answer awaited.
    fn post(&self, msg: &Value, id: u64) -> Result<Value, String> {
        let Transport::Http {
            url,
            token,
            headers,
            session,
        } = &self.transport
        else {
            unreachable!()
        };
        let agent = crate::llm::http_agent(Duration::from_secs(1800));
        let mut r = agent
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL_VERSION);
        if !token.is_empty() {
            r = r.header("Authorization", &format!("Bearer {token}"));
        }
        for (k, v) in headers {
            r = r.header(k, v);
        }
        let sid = session.lock().unwrap().clone();
        if !sid.is_empty() {
            r = r.header("Mcp-Session-Id", &sid);
        }
        let mut resp = r
            .send(&serde_json::to_vec(msg).unwrap()[..])
            .map_err(|e| format!("cannot reach {url}: {e}"))?;
        let code = resp.status().as_u16();
        if let Some(s) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            *session.lock().unwrap() = s.to_string();
        }
        let ct = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = resp.body_mut().as_reader().take(64 << 20);
        if code == 401 {
            return Err("unauthorized: check the token".into());
        }
        if code == 202 || id == 0 {
            return Ok(Value::Null);
        }
        if code != 200 {
            let mut s = String::new();
            let _ = body.take(4096).read_to_string(&mut s);
            return Err(format!("HTTP {code}: {}", s.trim()));
        }
        if ct.starts_with("text/event-stream") {
            for line in BufReader::new(body).lines() {
                let line = line.map_err(|e| e.to_string())?;
                if let Some(d) = line.strip_prefix("data:")
                    && let Ok(v) = serde_json::from_str::<Value>(d.trim())
                    && v["id"] == json!(id)
                {
                    return Ok(v);
                }
            }
            return Err("the server closed the stream without an answer".into());
        }
        serde_json::from_reader(body).map_err(|e| format!("a bad answer: {e}"))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        match &mut self.transport {
            Transport::Stdio { child, stdin, .. } => {
                // closing stdin ends a well-behaved server; then make sure
                drop(stdin.get_mut().unwrap().take());
                let end = Instant::now() + Duration::from_millis(500);
                while Instant::now() < end {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = child.kill();
                let _ = child.wait();
            }
            Transport::Http {
                url,
                token,
                session,
                ..
            } => {
                let sid = session.get_mut().unwrap().clone();
                if !sid.is_empty() {
                    let mut r = crate::llm::http_agent(Duration::from_secs(2))
                        .delete(url.as_str())
                        .header("Mcp-Session-Id", &sid);
                    if !token.is_empty() {
                        r = r.header("Authorization", &format!("Bearer {token}"));
                    }
                    let _ = r.call();
                }
            }
        }
    }
}

fn parse_result(r: &Value) -> ToolResult {
    use base64::Engine;
    let mut out = ToolResult {
        parts: vec![],
        is_error: r["isError"] == json!(true),
    };
    for c in r["content"].as_array().into_iter().flatten() {
        match c["type"].as_str() {
            Some("text") => out
                .parts
                .push(Part::Text(c["text"].as_str().unwrap_or("").into())),
            Some("image") => {
                let data = c["data"].as_str().unwrap_or("");
                match base64::engine::general_purpose::STANDARD.decode(data) {
                    Ok(b) if c["mimeType"] == "image/png" => out.parts.push(Part::Png(b)),
                    Ok(b) => match image::load_from_memory(&b) {
                        Ok(img) => {
                            let mut png = std::io::Cursor::new(Vec::new());
                            if img.write_to(&mut png, image::ImageFormat::Png).is_ok() {
                                out.parts.push(Part::Png(png.into_inner()));
                            }
                        }
                        Err(_) => out.parts.push(Part::Text(format!(
                            "[an image of type {} that cannot be shown]",
                            c["mimeType"]
                        ))),
                    },
                    Err(_) => out.parts.push(Part::Text("[a broken image]".into())),
                }
            }
            Some("resource") => {
                if let Some(t) = c["resource"]["text"].as_str() {
                    out.parts.push(Part::Text(t.into()));
                }
            }
            _ => {}
        }
    }
    if out.parts.is_empty()
        && let Some(sc) = r.get("structuredContent")
    {
        out.parts.push(Part::Text(sc.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_parts() {
        let r = parse_result(
            &json!({"content":[{"type":"text","text":"ok"},{"type":"image","mimeType":"image/png","data":"iVBORw=="}],"isError":false}),
        );
        assert_eq!(r.parts[0], Part::Text("ok".into()));
        assert!(matches!(r.parts[1], Part::Png(_)));
        assert!(r.text().contains("[image,"));
        assert!(parse_result(&json!({"content":[],"isError":true})).is_error);
    }
}
