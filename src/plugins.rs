//! Plugins: what videx can do beyond talking to a model comes from plugins.
//! A plugin is a folder with `plugin.json`. It can give:
//! - **bash tools**: a program whose commands the agent runs through its own
//!   bash, `<program> <tool> <arguments>` (`"bash"` in the manifest; run by
//!   plugin.rs). The cheapest kind: no protocol, a short list in the prompt.
//! - **panels** (and MCP tools): an MCP server (`command`/`url`) that also
//!   speaks the `videx/ui` extension (PLUGINS.md), drawn in the window.
//!
//! ViDE itself is a plugin, `vide-dev`, installed from the ViDe2D repository:
//! `vide <tool> key=value` for the agent, the Project and History panels for
//! the window.
//!
//! Where plugins come from, in order (a later one with the same id wins):
//! - built in (`workspace`);
//! - installed: `<config dir>/videx/plugins/<id>/plugin.json`;
//! - the open folder itself, when it has `plugin.json` (a plugin being
//!   developed: it is built and started from there, reloaded on demand).
//!
//! A plugin runs as a program with the person's own rights. The permissions in
//! its manifest are shown before it is installed; they are enforced only by
//! the WebAssembly runtime planned for plugins from the store.

use crate::config::{Config, PluginConfig, ServerConfig, config_dir};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const MANIFEST: &str = "plugin.json";

/// `plugin.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Manifest {
    /// Letters, digits and '-', like `vide-dev`.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub license: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub homepage: String,
    /// What the plugin says it needs: "project.read", "project.write",
    /// "network", "run" (starts other programs). Shown before installing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
    /// Start the plugin only in folders that have this file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub when_file: String,
    /// A command run in the plugin's folder before it starts, when it is
    /// developed or installed from source (like ["go", "build", "-o", "plugin", "."]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub build: Vec<String>,
    /// How to start it: `command` + `args` (stdio) or `url`. `{plugin}` is the
    /// plugin's folder, `{project}` the project, `{config}` the config folder,
    /// `{self}` videx itself.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token_file: String,
    /// Resources read once into the agent's instructions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preload: Vec<String>,
    /// The server gives the window its panels only: its tools are not shown
    /// to the agent (vide-dev: the agent reaches ViDE through bash).
    #[serde(skip_serializing_if = "is_false")]
    pub panels_only: bool,
    /// What an install keeps, when the folder is the plugin's source (like a
    /// whole repository): the build runs there, then only these files are
    /// copied (`["plugin.json", "vide"]`). Empty: the whole folder.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Tools the agent runs through bash: `<command> <args> <tool> ...`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bash: Option<Bash>,
}

/// The `"bash"` part of plugin.json: a program as the agent's toolset.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Bash {
    /// The program (`{plugin}/bin`, or one on PATH).
    pub command: String,
    /// What goes before the tool's name (`["-C", "{project}"]`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The command that prints the guide for the model (`["guide"]`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guide: Vec<String>,
    /// The command that lists the tools, "name kind description" a line,
    /// kind = read, write or destructive (`["tools"]`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// More words that make a command wait for the person's yes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub confirm: Vec<String>,
    /// It keeps a history of saves (`<tool> history_pending`, `save_checkpoint`).
    #[serde(skip_serializing_if = "is_false")]
    pub history: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    Installed,
    /// The open folder is this plugin's source.
    Dev,
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub manifest: Manifest,
    /// The folder of an installed or developed plugin.
    pub dir: Option<PathBuf>,
    pub origin: Origin,
}

impl Plugin {
    /// The MCP server this plugin starts, when it has one.
    pub fn server(&self) -> Option<ServerConfig> {
        let m = &self.manifest;
        if m.command.is_empty() && m.url.is_empty() {
            return None;
        }
        Some(ServerConfig {
            name: m.id.clone(),
            enabled: true,
            command: m.command.clone(),
            args: m.args.clone(),
            env: m.env.clone(),
            url: m.url.clone(),
            token_file: m.token_file.clone(),
            when_file: m.when_file.clone(),
            preload: m.preload.clone(),
            panels_only: m.panels_only,
            plugin_dir: self
                .dir
                .as_ref()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
            cwd: self
                .dir
                .as_ref()
                .filter(|_| self.origin == Origin::Dev)
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ..Default::default()
        })
    }

    /// The toolset the agent runs through bash, when it has one.
    pub fn toolset(&self) -> Option<PluginConfig> {
        let b = self.manifest.bash.as_ref()?;
        Some(PluginConfig {
            name: self.manifest.id.clone(),
            enabled: true,
            command: b.command.clone(),
            args: b.args.clone(),
            when_file: self.manifest.when_file.clone(),
            guide: b.guide.clone(),
            tools: b.tools.clone(),
            confirm: b.confirm.clone(),
            history: b.history,
            plugin_dir: self
                .dir
                .as_ref()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
    }

    pub fn label(&self) -> &str {
        if self.manifest.name.is_empty() {
            &self.manifest.id
        } else {
            &self.manifest.name
        }
    }
}

pub fn plugins_dir() -> PathBuf {
    config_dir().join("plugins")
}

/// The plugins built into videx.
pub fn builtin() -> Vec<Plugin> {
    let workspace = Manifest {
        id: "workspace".into(),
        name: "Plugin workspace".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        description: "Files of a videx plugin being made (a folder with plugin.json): read, write, search, check, build. Used when the agent's own tools (bash, edit, view) are off; with them on, the agent makes plugins with those.".into(),
        author: "NF Group".into(),
        license: "AGPL-3.0-or-later".into(),
        permissions: vec!["project.read".into(), "project.write".into()],
        when_file: MANIFEST.into(),
        command: "{self}".into(),
        args: vec!["-C".into(), "{project}".into(), "workspace-mcp".into()],
        ..Default::default()
    };
    vec![Plugin {
        manifest: workspace,
        dir: None,
        origin: Origin::Builtin,
    }]
}

pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let p = dir.join(MANIFEST);
    let data = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let m: Manifest = serde_json::from_str(&data).map_err(|e| format!("{}: {e}", p.display()))?;
    check(&m).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(m)
}

/// What a manifest must have.
pub fn check(m: &Manifest) -> Result<(), String> {
    if m.id.is_empty()
        || m.id.len() > 48
        || !m
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || m.id.starts_with('-')
    {
        return Err(format!(
            "the id {:?} must be lowercase letters, digits and '-' (up to 48)",
            m.id
        ));
    }
    if m.version.is_empty() {
        return Err("a version is needed, like \"0.1.0\"".into());
    }
    if !m.command.is_empty() && !m.url.is_empty() {
        return Err("give either a command (a program over stdio) or a url, not both".into());
    }
    match &m.bash {
        Some(b) if b.command.is_empty() => {
            return Err("\"bash\" needs a command".into());
        }
        None if m.command.is_empty() && m.url.is_empty() => {
            return Err(
                "the plugin gives nothing: add \"bash\" (tools through bash) or a command/url (an MCP server with panels)"
                    .into(),
            );
        }
        _ => {}
    }
    const KNOWN: &[&str] = &["project.read", "project.write", "network", "run"];
    for p in &m.permissions {
        if !KNOWN.contains(&p.as_str()) {
            return Err(format!(
                "unknown permission {p:?}; known: {}",
                KNOWN.join(", ")
            ));
        }
    }
    Ok(())
}

/// Every plugin videx knows, for the folder `project` (its own plugin, when
/// the folder is one, comes last). Broken manifests are returned as errors.
pub fn discover(project: &Path) -> (Vec<Plugin>, Vec<String>) {
    let mut out = builtin();
    let mut errors = vec![];
    if let Ok(rd) = std::fs::read_dir(plugins_dir()) {
        let mut dirs: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            match read_manifest(&d) {
                Ok(m) => put(
                    &mut out,
                    Plugin {
                        manifest: m,
                        dir: Some(d),
                        origin: Origin::Installed,
                    },
                ),
                Err(e) => errors.push(e),
            }
        }
    }
    if project.join(MANIFEST).exists() {
        match read_manifest(project) {
            Ok(m) => put(
                &mut out,
                Plugin {
                    manifest: m,
                    dir: Some(project.to_path_buf()),
                    origin: Origin::Dev,
                },
            ),
            Err(e) => errors.push(e),
        }
    }
    (out, errors)
}

fn put(list: &mut Vec<Plugin>, p: Plugin) {
    list.retain(|o| o.manifest.id != p.manifest.id);
    list.push(p);
}

/// What the agent uses in a project: MCP servers and bash toolsets.
#[derive(Default)]
pub struct Collected {
    pub servers: Vec<ServerConfig>,
    pub toolsets: Vec<PluginConfig>,
    pub errors: Vec<String>,
}

/// The servers and toolsets the agent uses in `project`: the settings' own,
/// then the enabled plugins that apply (a later one with the same name wins).
/// A plugin being developed is built first.
pub fn collect(cfg: &Config, project: &Path) -> Collected {
    let (plugins, errors) = discover(project);
    // older settings ran ViDE's Go `videx`: that name is videx itself now
    let mut c = Collected {
        servers: cfg
            .servers()
            .into_iter()
            .filter(|s| !s.is_legacy_vide())
            .collect(),
        toolsets: cfg
            .plugins()
            .into_iter()
            .filter(|t| !t.is_legacy_vide())
            .collect(),
        errors,
    };
    for p in plugins {
        let id = &p.manifest.id;
        if !cfg.plugin_enabled(id) {
            continue;
        }
        // the agent's own bash, edit and view do the workspace's job
        if id == "workspace" && cfg.native_on() {
            continue;
        }
        let dev = p.origin == Origin::Dev;
        let applies =
            p.manifest.when_file.is_empty() || project.join(&p.manifest.when_file).exists();
        if !applies && !dev {
            continue;
        }
        if dev
            && !p.manifest.build.is_empty()
            && let Err(e) = build(&p)
        {
            c.errors.push(format!("{id}: the build failed:\n{e}"));
            continue;
        }
        if let Some(s) = p.server() {
            c.servers.retain(|o| o.name != s.name);
            c.servers.push(s);
        }
        if let Some(t) = p.toolset() {
            c.toolsets.retain(|o| o.name != t.name);
            c.toolsets.push(t);
        }
    }
    c
}

/// The servers the agent starts (see collect).
pub fn servers(cfg: &Config, project: &Path) -> (Vec<ServerConfig>, Vec<String>) {
    let c = collect(cfg, project);
    (c.servers, c.errors)
}

/// Runs the manifest's build command in the plugin's folder.
pub fn build(p: &Plugin) -> Result<(), String> {
    let (Some(dir), Some((prog, args))) = (&p.dir, p.manifest.build.split_first()) else {
        return Ok(());
    };
    let out = std::process::Command::new(prog)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("cannot run {prog}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let mut s = String::from_utf8_lossy(&out.stderr).into_owned();
        s.push_str(&String::from_utf8_lossy(&out.stdout));
        let tail: Vec<&str> = s.lines().rev().take(30).collect();
        Err(tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
    }
}

/// Copies a plugin folder into the plugins folder (building it when it has a
/// build command). Returns the installed plugin.
pub fn install(src: &Path) -> Result<Plugin, String> {
    install_into(src, &plugins_dir())
}

fn install_into(src: &Path, root: &Path) -> Result<Plugin, String> {
    let m = read_manifest(src)?;
    if builtin().iter().any(|b| b.manifest.id == m.id) {
        return Err(format!("{} is built into videx", m.id));
    }
    let dest = root.join(&m.id);
    let tmp = root.join(format!(".{}.installing", m.id));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let p = if m.files.is_empty() {
        // the whole folder, built in its new place
        copy_dir(src, &tmp).map_err(|e| format!("copying: {e}"))?;
        let p = Plugin {
            manifest: m,
            dir: Some(tmp.clone()),
            origin: Origin::Installed,
        };
        if let Err(e) = build(&p) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("the build failed:\n{e}"));
        }
        p
    } else {
        // built where the source is, then only its files
        let at_src = Plugin {
            manifest: m.clone(),
            dir: Some(src.to_path_buf()),
            origin: Origin::Dev,
        };
        if let Err(e) = build(&at_src) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("the build failed:\n{e}"));
        }
        for f in &m.files {
            let rel = Path::new(f);
            if rel.is_absolute()
                || rel
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(format!(
                    "files: {f:?} must be a path inside the plugin's folder"
                ));
            }
            let to = tmp.join(rel);
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            if let Err(e) = std::fs::copy(src.join(rel), &to) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(format!("{f}: {e}"));
            }
        }
        Plugin {
            manifest: m,
            dir: Some(tmp.clone()),
            origin: Origin::Installed,
        }
    };
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(Plugin {
        dir: Some(dest),
        ..p
    })
}

pub fn remove(id: &str) -> Result<(), String> {
    if builtin().iter().any(|b| b.manifest.id == id) {
        return Err(format!("{id} is built in: disable it instead"));
    }
    let d = plugins_dir().join(id);
    if !d.join(MANIFEST).exists() {
        return Err(format!("{id} is not installed"));
    }
    std::fs::remove_dir_all(&d).map_err(|e| e.to_string())
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        let n = name.to_string_lossy();
        if n == ".git" || n == "target" || n == "node_modules" {
            continue;
        }
        let ty = e.file_type()?;
        let to = dst.join(&name);
        if ty.is_dir() {
            std::fs::create_dir_all(&to)?;
            copy_dir(&e.path(), &to)?;
        } else if ty.is_file() {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

/// Writes a new plugin from the Go template into `dir/<id>`.
pub fn scaffold(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let m = Manifest {
        id: id.into(),
        name: id.into(),
        version: "0.1.0".into(),
        command: "{plugin}/plugin".into(),
        build: vec![
            "go".into(),
            "build".into(),
            "-o".into(),
            "plugin".into(),
            ".".into(),
        ],
        ..Default::default()
    };
    check(&m)?;
    let root = dir.join(id);
    if root.exists() {
        return Err(format!("{} already exists", root.display()));
    }
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let manifest = format!(
        r#"{{
  "id": "{id}",
  "name": "{id}",
  "version": "0.1.0",
  "description": "A videx plugin: tools for the agent's bash and a panel for the window.",
  "license": "AGPL-3.0-or-later",
  "permissions": ["project.read"],
  "build": ["go", "build", "-o", "plugin", "."],
  "bash": {{
    "command": "{{plugin}}/plugin",
    "guide": ["guide"],
    "tools": ["tools"]
  }},
  "command": "{{plugin}}/plugin",
  "args": ["mcp", "{{project}}"],
  "panels_only": true
}}
"#
    );
    let files: [(&str, String); 4] = [
        ("plugin.json", manifest),
        ("go.mod", format!("module {id}\n\ngo 1.23\n")),
        ("main.go", TEMPLATE_GO.replace("{{id}}", id)),
        (".gitignore", "/plugin\n/plugin.exe\n".into()),
    ];
    for (name, body) in files {
        std::fs::write(root.join(name), body).map_err(|e| e.to_string())?;
    }
    Ok(root)
}

const TEMPLATE_GO: &str = include_str!("../templates/plugin-go/main.go");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_are_checked() {
        let mut m = Manifest {
            id: "my-tool".into(),
            version: "0.1.0".into(),
            command: "{plugin}/x".into(),
            ..Default::default()
        };
        assert!(check(&m).is_ok());
        m.id = "My Tool".into();
        assert!(check(&m).is_err());
        m.id = "ok".into();
        m.url = "http://127.0.0.1:1/mcp".into();
        assert!(check(&m).is_err(), "command and url together");
        m.url.clear();
        m.permissions = vec!["root".into()];
        assert!(check(&m).is_err());
    }

    #[test]
    fn only_the_workspace_is_built_in() {
        let b = builtin();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].manifest.id, "workspace");
    }

    #[test]
    fn a_bash_only_plugin_is_valid() {
        let m: Manifest = serde_json::from_str(
            r#"{"id":"tg-bot","version":"0.1.0","bash":{"command":"{plugin}/tgbot","tools":["tools"]}}"#,
        )
        .unwrap();
        check(&m).unwrap();
        let p = Plugin {
            manifest: m,
            dir: Some("/plugins/tg-bot".into()),
            origin: Origin::Installed,
        };
        assert!(p.server().is_none());
        let t = p.toolset().unwrap();
        assert_eq!(t.expand(Path::new("/p")), ["/plugins/tg-bot/tgbot"]);
        let empty = Manifest {
            id: "x".into(),
            version: "1".into(),
            ..Default::default()
        };
        assert!(check(&empty).is_err(), "a plugin that gives nothing");
    }

    #[test]
    fn old_settings_that_ran_vides_videx_are_dropped() {
        let cfg: Config = serde_json::from_str(
            r#"{"plugins":[{"name":"vide","command":"videx","args":["-C","{project}"]},{"name":"mine","command":"my"}],
               "servers":[{"name":"vide","command":"videx","args":["-C","{project}","mcp"]},{"name":"s","command":"srv"}]}"#,
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("videx-coll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = collect(&cfg, &dir);
        let names: Vec<_> = c.toolsets.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["mine"], "videx is the agent itself now");
        let names: Vec<_> = c.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["s"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn install_keeps_only_the_listed_files() {
        let base = std::env::temp_dir().join(format!("videx-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, root) = (base.join("repo"), base.join("plugins"));
        std::fs::create_dir_all(src.join("big")).unwrap();
        std::fs::write(src.join("big/source.go"), "lots").unwrap();
        std::fs::write(
            src.join(MANIFEST),
            r#"{"id":"vide-dev","version":"0.1.0","build":["sh","-c","printf built > vide"],
               "files":["plugin.json","vide"],"bash":{"command":"{plugin}/vide"}}"#,
        )
        .unwrap();
        let p = install_into(&src, &root).unwrap();
        let dir = p.dir.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("vide")).unwrap(), "built");
        assert!(!dir.join("big").exists(), "only the listed files");
        let mut bad: Manifest = read_manifest(&src).unwrap();
        bad.files = vec!["../x".into()];
        std::fs::write(src.join(MANIFEST), serde_json::to_string(&bad).unwrap()).unwrap();
        assert!(install_into(&src, &root).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scaffold_makes_a_valid_plugin() {
        let dir = std::env::temp_dir().join(format!("videx-plug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = scaffold(&dir, "hello").unwrap();
        let m = read_manifest(&root).unwrap();
        assert_eq!(m.id, "hello");
        assert!(
            std::fs::read_to_string(root.join("main.go"))
                .unwrap()
                .contains("videx/ui.render")
        );
        let (list, errs) = discover(&root);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(list.last().unwrap().origin, Origin::Dev);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
