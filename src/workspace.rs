//! `videx workspace-mcp`: the tools of the built-in `workspace` plugin,
//! an MCP server over stdio for a folder that holds a videx plugin being made
//! (it has plugin.json). With them the agent writes plugins for videx: it
//! reads and edits the files, checks the manifest, reads the protocol and
//! builds the plugin. Paths stay inside the folder; nothing else is touched.

use crate::plugins;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};

const DOCS: &str = include_str!("../PLUGINS.md");

const INSTRUCTIONS: &str = "This folder is a videx plugin (it has plugin.json). A plugin is a program that speaks MCP over stdio: its tools go to the agent, its panels (the videx/ui extension) go to the videx window.
Read plugin_docs first. After a change: check_manifest, then build_plugin (it runs the manifest's build command and shows the errors). The author presses Reload in videx to start the new version.";

struct Tool {
    name: &'static str,
    description: &'static str,
    schema: Value,
    /// "read", "write" or "destructive".
    kind: &'static str,
}

fn tools() -> Vec<Tool> {
    let path =
        json!({"type": "string", "description": "relative to the plugin folder, like main.go"});
    vec![
        Tool {
            name: "plugin_docs",
            description: "The plugin protocol: plugin.json, MCP over stdio, the videx/ui panels and their widgets, with examples.",
            schema: json!({"type": "object", "properties": {}}),
            kind: "read",
        },
        Tool {
            name: "list_files",
            description: "Lists the files of the plugin folder (or of a subfolder), with sizes.",
            schema: json!({"type": "object", "properties": {"path": path}}),
            kind: "read",
        },
        Tool {
            name: "read_file",
            description: "Reads a text file of the plugin.",
            schema: json!({"type": "object", "properties": {"path": path}, "required": ["path"]}),
            kind: "read",
        },
        Tool {
            name: "search_text",
            description: "Finds lines that contain the text in the plugin's files.",
            schema: json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}),
            kind: "read",
        },
        Tool {
            name: "write_file",
            description: "Writes a whole file (makes the folders it needs).",
            schema: json!({"type": "object", "properties": {"path": path, "content": {"type": "string"}}, "required": ["path", "content"]}),
            kind: "write",
        },
        Tool {
            name: "edit_file",
            description: "Replaces one exact piece of a file (old must occur exactly once) with new.",
            schema: json!({"type": "object", "properties": {"path": path, "old": {"type": "string"}, "new": {"type": "string"}}, "required": ["path", "old", "new"]}),
            kind: "write",
        },
        Tool {
            name: "delete_file",
            description: "Deletes a file of the plugin.",
            schema: json!({"type": "object", "properties": {"path": path}, "required": ["path"]}),
            kind: "destructive",
        },
        Tool {
            name: "check_manifest",
            description: "Checks plugin.json: the id, the version, how the plugin starts, the permissions.",
            schema: json!({"type": "object", "properties": {}}),
            kind: "read",
        },
        Tool {
            name: "build_plugin",
            description: "Runs the build command of plugin.json in the folder (like go build) and returns its output. It runs a program, so the author is asked first.",
            schema: json!({"type": "object", "properties": {}}),
            kind: "destructive",
        },
    ]
}

/// Serves the tools until stdin ends.
pub fn serve(root: &Path) -> Result<(), String> {
    let root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            continue; // a notification
        };
        let reply = match handle(&root, req["method"].as_str().unwrap_or(""), &req["params"]) {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": e}}),
        };
        let mut b = serde_json::to_vec(&reply).unwrap();
        b.push(b'\n');
        out.write_all(&b)
            .and_then(|_| out.flush())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn handle(root: &Path, method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": crate::mcp::PROTOCOL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "workspace", "version": env!("CARGO_PKG_VERSION")},
            "instructions": INSTRUCTIONS,
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools().iter().map(|t| json!({
            "name": t.name,
            "description": t.description,
            "inputSchema": t.schema,
            "annotations": {"readOnlyHint": t.kind == "read", "destructiveHint": t.kind == "destructive"},
        })).collect::<Vec<_>>()})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let (text, is_error) = match call(root, name, &params["arguments"]) {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
        }
        _ => Err(format!("method not found: {method}")),
    }
}

/// A path the agent gave, kept inside the folder.
fn inside(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = rel.trim().trim_start_matches("./");
    let p = Path::new(rel);
    if rel.is_empty()
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!(
            "{rel:?}: give a path relative to the plugin folder, without \"..\""
        ));
    }
    let full = root.join(p);
    // a link must not lead out of the folder
    let mut probe = full.clone();
    while !probe.exists() {
        match probe.parent() {
            Some(q) => probe = q.to_path_buf(),
            None => break,
        }
    }
    let real = std::fs::canonicalize(&probe).map_err(|e| e.to_string())?;
    if !real.starts_with(root) {
        return Err(format!("{rel}: leads out of the plugin folder"));
    }
    if full.components().any(|c| c.as_os_str() == ".git") {
        return Err("the .git folder is not for tools".into());
    }
    Ok(full)
}

fn arg<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a[k].as_str().ok_or_else(|| format!("{k} is needed"))
}

fn call(root: &Path, name: &str, a: &Value) -> Result<String, String> {
    match name {
        "plugin_docs" => Ok(DOCS.to_string()),
        "list_files" => {
            let base = match a["path"].as_str().filter(|s| !s.is_empty() && *s != ".") {
                Some(p) => inside(root, p)?,
                None => root.to_path_buf(),
            };
            let mut out = vec![];
            walk(root, &base, &mut out, 0);
            out.sort();
            if out.is_empty() {
                Ok("(no files)".into())
            } else {
                Ok(out.join("\n"))
            }
        }
        "read_file" => {
            let p = inside(root, arg(a, "path")?)?;
            let b = std::fs::read(&p).map_err(|e| e.to_string())?;
            if b.len() > 512 << 10 {
                return Err("the file is over 512 KB".into());
            }
            String::from_utf8(b).map_err(|_| "not a text file".to_string())
        }
        "search_text" => {
            let needle = arg(a, "text")?;
            let mut files = vec![];
            walk(root, root, &mut files, 0);
            let mut hits = vec![];
            for f in files {
                let rel = f.split('\t').next().unwrap_or("");
                if let Ok(t) = std::fs::read_to_string(root.join(rel)) {
                    for (i, l) in t.lines().enumerate() {
                        if l.contains(needle) {
                            hits.push(format!("{rel}:{}: {}", i + 1, l.trim()));
                        }
                    }
                }
                if hits.len() > 200 {
                    break;
                }
            }
            Ok(if hits.is_empty() {
                "no matches".into()
            } else {
                hits.join("\n")
            })
        }
        "write_file" => {
            let p = inside(root, arg(a, "path")?)?;
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let content = arg(a, "content")?;
            std::fs::write(&p, content).map_err(|e| e.to_string())?;
            Ok(format!(
                "wrote {} ({} bytes)",
                arg(a, "path")?,
                content.len()
            ))
        }
        "edit_file" => {
            let rel = arg(a, "path")?;
            let p = inside(root, rel)?;
            let (old, new) = (arg(a, "old")?, arg(a, "new")?);
            let t = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
            match t.matches(old).count() {
                0 => Err(format!(
                    "{rel}: the old text is not there; read the file again"
                )),
                1 => {
                    std::fs::write(&p, t.replacen(old, new, 1)).map_err(|e| e.to_string())?;
                    Ok(format!("edited {rel}"))
                }
                n => Err(format!(
                    "{rel}: the old text occurs {n} times; give more of it"
                )),
            }
        }
        "delete_file" => {
            let rel = arg(a, "path")?;
            let p = inside(root, rel)?;
            if !p.is_file() {
                return Err(format!("{rel} is not a file"));
            }
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
            Ok(format!("deleted {rel}"))
        }
        "check_manifest" => {
            let m = plugins::read_manifest(root)?;
            let start = if m.url.is_empty() {
                format!("{} {}", m.command, m.args.join(" "))
            } else {
                m.url.clone()
            };
            Ok(format!(
                "plugin.json is valid: {} {} — starts with: {start}; build: {}; permissions: {}",
                m.id,
                m.version,
                if m.build.is_empty() {
                    "none".into()
                } else {
                    m.build.join(" ")
                },
                if m.permissions.is_empty() {
                    "none".into()
                } else {
                    m.permissions.join(", ")
                }
            ))
        }
        "build_plugin" => {
            let m = plugins::read_manifest(root)?;
            if m.build.is_empty() {
                return Ok("plugin.json has no build command: nothing to build".into());
            }
            let p = plugins::Plugin {
                manifest: m,
                dir: Some(root.to_path_buf()),
                origin: plugins::Origin::Dev,
            };
            plugins::build(&p)
                .map(|_| "built: press Reload in videx to start the new version".into())
        }
        _ => Err(format!("no tool {name:?}")),
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > 8 || out.len() > 2000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') || n == "target" || n == "node_modules" {
            continue;
        }
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() {
            walk(root, &e.path(), out, depth + 1);
        } else if ty.is_file() {
            let rel = e
                .path()
                .strip_prefix(root)
                .unwrap_or(&e.path())
                .to_string_lossy()
                .into_owned();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(format!("{rel}\t{size}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        let dir = std::env::temp_dir().join(format!("videx-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = std::fs::canonicalize(&dir).unwrap();
        assert!(inside(&root, "../x").is_err());
        assert!(inside(&root, "/etc/passwd").is_err());
        assert!(inside(&root, "a/b.go").is_ok());
        assert!(inside(&root, ".git/config").is_err());
        call(
            &root,
            "write_file",
            &json!({"path": "a/b.txt", "content": "one two"}),
        )
        .unwrap();
        call(
            &root,
            "edit_file",
            &json!({"path": "a/b.txt", "old": "two", "new": "three"}),
        )
        .unwrap();
        assert_eq!(
            call(&root, "read_file", &json!({"path": "a/b.txt"})).unwrap(),
            "one three"
        );
        assert!(
            call(&root, "search_text", &json!({"text": "three"}))
                .unwrap()
                .contains("a/b.txt:1")
        );
        assert!(call(&root, "check_manifest", &json!({})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
