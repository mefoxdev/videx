//! Plugins: toolsets that are programs. A plugin (ViDE's `vide` first of
//! all) gives the model a guide and a list of commands, and the model runs
//! them through its own bash: `<program> <tool> <arguments>`, like
//! `vide -C <project> node_set node=coin fields='{"x":40}'`; everything
//! after the tool's name is the tool's. No protocol in between, so the same commands serve a
//! person in a terminal, a script, CI and any other agent with a shell.

use crate::config::PluginConfig;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Plugin {
    pub name: String,
    /// The command line before a plugin command: ["videx", "-C", "/games/x"].
    pub prefix: Vec<String>,
    pub guide: String,
    /// (name, kind, first line of the description)
    pub tools: Vec<(String, String, String)>,
    /// Words that make a bash command of this plugin wait for a yes.
    pub confirm: Vec<String>,
    pub history: bool,
    project: PathBuf,
}

impl Plugin {
    /// Starts the plugin once for its guide and its list of tools.
    pub fn load(cfg: &PluginConfig, project: &Path) -> Result<Plugin, String> {
        let mut prefix = cfg.expand(project);
        // the full path: the sandbox may not see every folder of PATH
        if !prefix[0].contains('/')
            && !prefix[0].contains('\\')
            && let Some(full) = crate::native::which(&prefix[0])
        {
            prefix[0] = full.to_string_lossy().into_owned();
        }
        let mut p = Plugin {
            name: cfg.name.clone(),
            prefix,
            guide: String::new(),
            tools: vec![],
            confirm: cfg.confirm.clone(),
            history: cfg.history,
            project: project.to_path_buf(),
        };
        if !cfg.tools.is_empty() {
            let out = p
                .run(&cfg.tools, None, Duration::from_secs(30))
                .map_err(|e| format!("{}: {e}", cfg.name))?;
            for line in out.lines() {
                let first = |s: &str| -> (String, String) {
                    let s = s.trim_start();
                    let end = s.find(char::is_whitespace).unwrap_or(s.len());
                    (s[..end].to_string(), s[end..].to_string())
                };
                let (name, rest) = first(line);
                let (kind, rest) = first(&rest);
                if !name.is_empty() && !kind.is_empty() {
                    p.tools.push((name, kind, rest.trim().to_string()));
                }
            }
        }
        for (name, kind, _) in &p.tools {
            if kind == "destructive" {
                p.confirm.push(name.clone());
            }
        }
        if !cfg.guide.is_empty() {
            p.guide = p
                .run(&cfg.guide, None, Duration::from_secs(30))
                .map_err(|e| format!("{}: {e}", cfg.name))?;
        }
        Ok(p)
    }

    /// How the model calls the plugin, as a shell line.
    pub fn shell_prefix(&self) -> String {
        self.prefix
            .iter()
            .map(|w| shell_quote(w))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Does this bash command use one of the plugin's commands that need the
    /// person's yes?
    pub fn needs_yes(&self, command: &str) -> Option<String> {
        let program = Path::new(&self.prefix[0])
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !command.contains(&program) {
            return None;
        }
        let words: Vec<&str> = command
            .split(|c: char| c.is_whitespace() || ";|&()'\"`".contains(c))
            .collect();
        self.confirm
            .iter()
            .find(|w| words.contains(&w.as_str()))
            .cloned()
    }

    /// Runs a plugin command directly (not through the model's bash): its
    /// output, or what went wrong.
    pub fn run(
        &self,
        words: &[String],
        stdin: Option<&str>,
        timeout: Duration,
    ) -> Result<String, String> {
        let mut cmd = Command::new(&self.prefix[0]);
        cmd.args(&self.prefix[1..])
            .args(words)
            .current_dir(&self.project)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.prefix[0]))?;
        if let Some(s) = stdin {
            let mut w = child.stdin.take().unwrap();
            let _ = w.write_all(s.as_bytes());
        }
        // read in threads so a big output does not block the program
        let mut out = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let ro = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut out, &mut s);
            s
        });
        let re = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut err, &mut s);
            s
        });
        let start = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
                break st;
            }
            if start.elapsed() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} {} took longer than {}s",
                    self.prefix[0],
                    words.join(" "),
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (out, err) = (ro.join().unwrap_or_default(), re.join().unwrap_or_default());
        if status.success() {
            Ok(out)
        } else {
            let msg = if err.trim().is_empty() { out } else { err };
            Err(msg.trim().to_string())
        }
    }

    /// The pending changes (a diff), when the plugin keeps a history.
    pub fn pending(&self) -> Option<String> {
        if !self.history {
            return None;
        }
        let out = self
            .run(&["history_pending".into()], None, Duration::from_secs(60))
            .ok()?;
        if out.trim().is_empty() || out.trim_start().starts_with("nothing changed") {
            None
        } else {
            Some(out)
        }
    }

    pub fn save(&self, message: &str) -> Result<String, String> {
        let args = serde_json::json!({ "message": message }).to_string();
        self.run(
            &["save_checkpoint".into(), args],
            None,
            Duration::from_secs(60),
        )
    }
}

/// Quotes a word for bash when it needs it.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("/games/forest"), "/games/forest");
        assert_eq!(shell_quote("/my games/it's"), "'/my games/it'\\''s'");
    }

    #[test]
    fn destructive_commands_need_yes() {
        let p = Plugin {
            name: "vide".into(),
            prefix: vec!["/usr/bin/vide".into(), "-C".into(), "/g".into()],
            guide: String::new(),
            tools: vec![],
            confirm: vec!["delete_file".into(), "accept".into()],
            history: true,
            project: PathBuf::from("/g"),
        };
        assert_eq!(
            p.needs_yes("vide delete_file path=a.png").as_deref(),
            Some("delete_file")
        );
        assert_eq!(
            p.needs_yes("vide accept -m done").as_deref(),
            Some("accept")
        );
        assert_eq!(p.needs_yes("vide read_file path=accept.txt"), None);
        assert_eq!(p.needs_yes("rm -rf delete_file"), None);
    }

    #[cfg(unix)]
    #[test]
    fn loads_guide_and_tools_from_a_program() {
        let d = std::env::temp_dir().join(format!("videx-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let prog = d.join("fake");
        std::fs::write(
            &prog,
            "#!/bin/sh\ncase \"$1\" in\n guide) echo 'use fake tool';;\n tools) printf 'look   read   looks\\nzap    destructive zaps it\\n';;\n *) echo \"ran $1 $2\";;\nesac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = PluginConfig {
            name: "fake".into(),
            enabled: true,
            command: prog.to_string_lossy().into(),
            guide: vec!["guide".into()],
            tools: vec!["tools".into()],
            history: true,
            ..Default::default()
        };
        let p = Plugin::load(&cfg, &d).unwrap();
        assert_eq!(p.guide.trim(), "use fake tool");
        assert_eq!(p.tools.len(), 2);
        assert_eq!(p.tools[1].2, "zaps it");
        assert!(p.confirm.contains(&"zap".to_string()));
        assert_eq!(
            p.save("Add coins").unwrap().trim(),
            "ran save_checkpoint {\"message\":\"Add coins\"}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
