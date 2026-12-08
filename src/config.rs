//! Settings: which model the agent talks to, how far it may go, and which MCP
//! servers give it tools. They live in `<config dir>/videx/agent.json`
//! (readable only by its owner: it may hold the API key). The environment
//! overrides the model: VIDEX_AI_BASE_URL, VIDEX_AI_MODEL, VIDEX_AI_KEY (the
//! older VIDE_AI_* names work too).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// An OpenAI-compatible API, like https://api.deepseek.com or
    /// http://localhost:11434/v1 (Ollama).
    pub base_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// An environment variable that holds the key instead.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key_env: String,
    pub model: String,
    /// The model understands images (screenshots, pictures).
    pub vision: bool,
    /// "ask" (default: changes go ahead, destructive tools ask), "auto"
    /// (nothing asks), "read" (only tools that change nothing).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,

    /// Limits; 0 means the default.
    #[serde(skip_serializing_if = "is_zero")]
    pub max_steps: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub max_tokens: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub context_tokens: u32,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub budget_tokens: u64,
    /// Money per million tokens, and a limit for a whole session (0: none).
    #[serde(skip_serializing_if = "is_zero_f")]
    pub price_in: f64,
    #[serde(skip_serializing_if = "is_zero_f")]
    pub price_out: f64,
    #[serde(skip_serializing_if = "is_zero_f")]
    pub budget_money: f64,

    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The service this was set up from (see PRESETS), "" for any other.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preset: String,
    /// Extra fields of every request body (service switches).
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
    /// Where to ask for updates (latest.json); "" the default
    /// (vide.mefox.dev), "off" only the Downloads folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub update_url: String,
    /// The window's scale (Ctrl+= / Ctrl+-); 0 is the default, 0.8.
    #[serde(skip_serializing_if = "no_zoom")]
    pub zoom: f32,
    /// The window's look: "system" (default), "light" or "dark".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// Text added to the system prompt.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    /// The project the window had open last: a launch from a menu (in the
    /// home folder) opens it again.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_project: String,

    /// More tools from MCP servers. Missing: the default list (ViDE's MCP
    /// servers, both off: the ViDE tools come from the vide plugin).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub servers: Option<Vec<ServerConfig>>,
    /// Plugins turned off (by id); every other plugin found is on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disabled_plugins: Vec<String>,

    /// The agent's own tools, for any project (ViDE, Godot, Phaser...):
    /// bash, edit, view. "on" (default) or "off".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub native: String,
    /// Where bash runs: "auto" (default: in bubblewrap when it is installed
    /// and works), "bwrap" (only there: without it bash is off), "off" (on
    /// the computer itself; every command then waits for the person's yes
    /// in the "ask" mode).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sandbox: String,
    /// The sandbox reaches the network (npm, go get). Default: yes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_network: Option<bool>,
    /// Folders the sandbox may write besides the project (build caches).
    /// Missing: ~/.cache, ~/go, ~/.npm, ~/.cargo/registry,
    /// ~/.local/share/godot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_write: Option<Vec<String>>,
    /// Folders and files the sandbox does not see at all (keys, mail,
    /// browsers, settings). Missing: the list in default_hidden().
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_hide: Option<Vec<String>>,

    /// Toolsets that come as programs the agent runs through bash. Missing:
    /// the vide-dev plugin (ViDE's `vide`) in ViDE projects.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Vec<PluginConfig>>,

    #[serde(skip)]
    pub key_from_env: bool,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
fn is_zero_f(v: &f64) -> bool {
    *v == 0.0
}
fn yes() -> bool {
    true
}

/// One MCP server: a program started over stdio (`command`), or an HTTP
/// address (`url`). In `args`, `cwd` and `token_file`, `{project}` is the
/// project folder and `{config}` the user's config folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ServerConfig {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The bearer token for `url`: from this variable, or this file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token_env: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token_file: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Start the server only when this file is in the project folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub when_file: String,
    /// Resources read once and put into the system prompt (like vide://guide).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preload: Vec<String>,
    /// The folder of the plugin this server comes from ({plugin}).
    #[serde(skip)]
    pub plugin_dir: String,
    /// Only the window's panels come from this server; its tools are not the
    /// agent's (they reach it another way, like ViDE's through bash).
    #[serde(skip)]
    pub panels_only: bool,
}

impl ServerConfig {
    /// Older settings ran ViDE's Go `videx`; that name is videx itself now
    /// (ViDE is the vide-dev plugin).
    pub fn is_legacy_vide(&self) -> bool {
        self.command == "videx"
    }

    pub fn expand(&self, s: &str, project: &Path) -> String {
        let cfg = dirs::config_dir().unwrap_or_default();
        let mut out = s.replace("{project}", &project.to_string_lossy());
        out = out.replace("{config}", &cfg.to_string_lossy());
        out = out.replace("{plugin}", &self.plugin_dir);
        if out.contains("{self}")
            && let Ok(exe) = std::env::current_exe()
        {
            out = out.replace("{self}", &exe.to_string_lossy());
        }
        if let Some(rest) = out.strip_prefix("~/")
            && let Some(h) = dirs::home_dir()
        {
            out = h.join(rest).to_string_lossy().into_owned();
        }
        out
    }

    pub fn applies_to(&self, project: &Path) -> bool {
        self.enabled && (self.when_file.is_empty() || project.join(&self.when_file).exists())
    }
}

pub fn default_servers() -> Vec<ServerConfig> {
    vec![] // ViDE's tools and panels come from the vide-dev plugin
}

/// A plugin: a program whose commands are the tools of a kind of project,
/// run by the agent through bash. The agent reads its guide at the start
/// (`command args.. guide..`) and its list of tools (`.. tools`, lines of
/// "name kind description"); with `history`, it saves what a request changed
/// through `.. history_pending` and `.. save_checkpoint`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PluginConfig {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The program, as bash finds it (on PATH) or a full path.
    pub command: String,
    /// What goes before every command ({project} is the project folder).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Use the plugin only when this file is in the project folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub when_file: String,
    /// The command that prints the guide for the model.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guide: Vec<String>,
    /// The command that lists the tools ("name kind description" a line).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// More words that make a command of this plugin wait for the person's
    /// yes in the "ask" mode (its destructive tools always do).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub confirm: Vec<String>,
    /// The plugin keeps a history of saves (ViDE's vide/autosave).
    pub history: bool,
    /// The folder of the plugin package this toolset comes from ({plugin}).
    #[serde(skip)]
    pub plugin_dir: String,
}

impl PluginConfig {
    /// ViDE's toolset as older settings listed it: now the vide-dev plugin's.
    pub fn is_legacy_vide(&self) -> bool {
        self.command == "videx"
    }

    pub fn applies_to(&self, project: &Path) -> bool {
        self.enabled && (self.when_file.is_empty() || project.join(&self.when_file).exists())
    }

    /// The command line a model writes for `words`: "videx -C '/games/x' guide".
    pub fn expand(&self, project: &Path) -> Vec<String> {
        let as_server = ServerConfig {
            plugin_dir: self.plugin_dir.clone(),
            ..Default::default()
        };
        std::iter::once(as_server.expand(&self.command, project))
            .chain(self.args.iter().map(|a| as_server.expand(a, project)))
            .collect()
    }
}

/// Toolsets of the settings themselves; ViDE's comes from the vide-dev plugin
/// (plugins.rs).
pub fn default_plugins() -> Vec<PluginConfig> {
    vec![]
}

/// What the sandbox never shows: keys, passwords, mail, browsers, settings.
pub fn default_hidden() -> Vec<String> {
    [
        "~/.ssh",
        "~/.gnupg",
        "~/.config",
        "~/.mozilla",
        "~/.thunderbird",
        "~/thunderbird",
        "~/.password-store",
        "~/.local/share/keyrings",
        "~/.aws",
        "~/.docker",
        "~/.kube",
        "~/.netrc",
        "~/.git-credentials",
        "~/.npmrc",
        "~/.cargo/credentials",
        "~/.cargo/credentials.toml",
        "~/.bash_history",
        "~/.zsh_history",
        "~/.pki",
        "~/.var",
        "~/.dsh",
        "~/.opencode",
    ]
    .map(String::from)
    .to_vec()
}

pub fn default_writable() -> Vec<String> {
    [
        "~/.cache",
        "~/go",
        "~/.npm",
        "~/.cargo/registry",
        "~/.local/share/godot",
    ]
    .map(String::from)
    .to_vec()
}

/// A ready way in to an AI service. Prices are dollars per million tokens at
/// the busier rate (0: unknown).
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub models: &'static [PresetModel],
    pub key_env: &'static str,
    pub key_page: &'static str,
    /// Added to requests that need no thinking (commit messages).
    pub no_thinking: fn() -> Value,
    pub note: &'static str,
}

pub struct PresetModel {
    pub id: &'static str,
    pub label: &'static str,
    pub vision: bool,
    pub context: u32,
    pub price_in: f64,
    pub price_out: f64,
}

const QWEN_MODELS: &[PresetModel] = &[
    PresetModel {
        id: "qwen3.7-plus",
        label: "3.7 Plus: balanced, sees images",
        vision: true,
        context: 128000,
        price_in: 0.0,
        price_out: 0.0,
    },
    PresetModel {
        id: "qwen4-max",
        label: "4 Max: strongest, sees images",
        vision: true,
        context: 128000,
        price_in: 0.0,
        price_out: 0.0,
    },
    PresetModel {
        id: "qwen3.8-flash",
        label: "3.8 Flash: fast and cheap",
        vision: false,
        context: 128000,
        price_in: 0.0,
        price_out: 0.0,
    },
];

fn deepseek_no_thinking() -> Value {
    json!({"thinking": {"type": "disabled"}})
}
fn qwen_no_thinking() -> Value {
    json!({"enable_thinking": false})
}

/// The services videx knows how to reach (the same as ViDE's, December 2026).
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "deepseek",
        name: "DeepSeek",
        base_url: "https://api.deepseek.com",
        models: &[
            PresetModel {
                id: "deepseek-flash",
                label: "Flash: fast and cheap, sees images",
                vision: true,
                context: 128000,
                price_in: 0.3,
                price_out: 1.2,
            },
            PresetModel {
                id: "deepseek-v4-pro",
                label: "V4 Pro: stronger, no images",
                vision: false,
                context: 128000,
                price_in: 1.32,
                price_out: 3.96,
            },
        ],
        key_env: "DEEPSEEK_API_KEY",
        key_page: "https://platform.deepseek.com/api_keys",
        no_thinking: deepseek_no_thinking,
        note: "Off-peak hours (outside 01-04 and 06-10 UTC on weekdays) cost half.",
    },
    Preset {
        id: "qwen",
        name: "Qwen (Alibaba Cloud, Singapore)",
        base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        models: QWEN_MODELS,
        key_env: "DASHSCOPE_API_KEY",
        key_page: "https://modelstudio.console.alibabacloud.com/",
        no_thinking: qwen_no_thinking,
        note: "Keys are per region: a Singapore key works only with the Singapore address.",
    },
    Preset {
        id: "qwen-us",
        name: "Qwen (Alibaba Cloud, Virginia)",
        base_url: "https://dashscope-us.aliyuncs.com/compatible-mode/v1",
        models: QWEN_MODELS,
        key_env: "DASHSCOPE_API_KEY",
        key_page: "https://modelstudio.console.alibabacloud.com/",
        no_thinking: qwen_no_thinking,
        note: "Keys are per region: a Virginia key works only with the Virginia address.",
    },
    Preset {
        id: "qwen-cn",
        name: "Qwen (Aliyun Bailian, Beijing)",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        models: QWEN_MODELS,
        key_env: "DASHSCOPE_API_KEY",
        key_page: "https://bailian.console.aliyun.com/",
        no_thinking: qwen_no_thinking,
        note: "For accounts of mainland China. Newer Beijing workspaces may give their own address: put it in Address if so.",
    },
];

pub fn find_preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

impl Preset {
    pub fn model(&self, id: &str) -> Option<&'static PresetModel> {
        self.models.iter().find(|m| id.is_empty() || m.id == id)
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("videx")
}

pub fn config_path() -> PathBuf {
    config_dir().join("agent.json")
}

/// ViDE's own settings, read once when videx has none of its own.
fn vide_config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("vide")
        .join("agent.json")
}

fn env(names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
}

impl Config {
    /// Reads the settings; a missing file is empty settings (or ViDE's).
    pub fn load() -> Result<Config, String> {
        let mut c = Config::default();
        let p = config_path();
        let src = if p.exists() { p } else { vide_config_path() };
        match std::fs::read_to_string(&src) {
            Ok(data) => {
                c = serde_json::from_str(&data).map_err(|e| format!("{}: {e}", src.display()))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", src.display())),
        }
        if let Some(v) = env(&["VIDEX_AI_BASE_URL", "VIDE_AI_BASE_URL"]) {
            c.base_url = v;
        }
        if let Some(v) = env(&["VIDEX_AI_MODEL", "VIDE_AI_MODEL"]) {
            c.model = v;
        }
        if let Some(v) = env(&["VIDEX_AI_KEY", "VIDE_AI_KEY"]) {
            c.api_key = v;
        }
        c.resolve_key();
        Ok(c)
    }

    pub fn resolve_key(&mut self) {
        if self.api_key.is_empty() && !self.api_key_env.is_empty() {
            self.api_key = std::env::var(&self.api_key_env).unwrap_or_default();
            self.key_from_env = !self.api_key.is_empty();
        }
    }

    /// Writes the settings (0600; a key from the environment stays there).
    pub fn save(&self) -> Result<(), String> {
        let p = config_path();
        let dir = p.parent().unwrap();
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        let mut saved = self.clone();
        if self.key_from_env {
            saved.api_key.clear();
        }
        let data = serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())? + "\n";
        let tmp = p.with_extension("json.tmp");
        write_private(&tmp, data.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
    }

    /// Sets only "last_project" in the settings file and leaves every other
    /// field (the key first of all) exactly as it is there.
    pub fn set_last_project(path: &str) -> Result<(), String> {
        Self::set_field("last_project", json!(path))
    }

    /// Sets one field in the settings file, leaving the others as they are.
    pub fn set_field(key: &str, value: Value) -> Result<(), String> {
        let p = config_path();
        let mut v: Value = match std::fs::read_to_string(&p) {
            Ok(data) => serde_json::from_str(&data).map_err(|e| format!("{}: {e}", p.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(e.to_string()),
        };
        let Some(obj) = v.as_object_mut() else {
            return Err(format!("{}: not an object", p.display()));
        };
        obj.insert(key.into(), value);
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = p.with_extension("json.tmp");
        write_private(
            &tmp,
            (serde_json::to_string_pretty(&v).unwrap() + "\n").as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
    }

    pub fn ready(&self) -> bool {
        !self.base_url.is_empty() && !self.model.is_empty()
    }

    /// Sets the settings up for a preset and one of its models ("" = first).
    pub fn use_preset(&mut self, preset: &str, model: &str) -> Result<(), String> {
        let p = find_preset(preset).ok_or_else(|| format!("unknown preset {preset}"))?;
        let m = p.model(model).ok_or_else(|| {
            let ids: Vec<_> = p.models.iter().map(|m| m.id).collect();
            format!("{} has no model {model}; it has {}", p.name, ids.join(", "))
        })?;
        self.preset = p.id.into();
        self.base_url = p.base_url.into();
        self.model = m.id.into();
        self.vision = m.vision;
        self.context_tokens = m.context;
        self.price_in = m.price_in;
        self.price_out = m.price_out;
        if self.api_key.is_empty() && self.api_key_env.is_empty() {
            self.api_key_env = p.key_env.into();
        }
        Ok(())
    }

    /// What turns thinking off for the configured service.
    pub fn no_thinking(&self) -> Map<String, Value> {
        match find_preset(&self.preset).map(|p| (p.no_thinking)()) {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    pub fn mode(&self) -> &str {
        if self.mode.is_empty() {
            "ask"
        } else {
            &self.mode
        }
    }
    pub fn max_steps(&self) -> u32 {
        or(self.max_steps, 40)
    }
    pub fn max_tokens(&self) -> u32 {
        or(self.max_tokens, 32000)
    }
    pub fn context_tokens(&self) -> u32 {
        or(self.context_tokens, 64000)
    }

    pub fn servers(&self) -> Vec<ServerConfig> {
        self.servers.clone().unwrap_or_else(default_servers)
    }

    pub fn plugin_enabled(&self, id: &str) -> bool {
        !self.disabled_plugins.iter().any(|d| d == id)
    }

    pub fn plugins(&self) -> Vec<PluginConfig> {
        self.plugins.clone().unwrap_or_else(default_plugins)
    }

    pub fn native_on(&self) -> bool {
        self.native != "off"
    }

    pub fn sandbox(&self) -> &str {
        if self.sandbox.is_empty() {
            "auto"
        } else {
            &self.sandbox
        }
    }
}

fn or(v: u32, d: u32) -> u32 {
    if v > 0 { v } else { d }
}

pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_sets_model_and_prices() {
        let mut c = Config::default();
        c.use_preset("deepseek", "deepseek-v4-pro").unwrap();
        assert_eq!(c.model, "deepseek-v4-pro");
        assert!(!c.vision);
        assert_eq!(c.api_key_env, "DEEPSEEK_API_KEY");
        assert_eq!(c.no_thinking()["thinking"]["type"], "disabled");
        assert!(c.use_preset("deepseek", "nope").is_err());
    }

    #[test]
    fn reads_vide_settings() {
        // the Go agent's file must load as it is
        let c: Config = serde_json::from_str(
            r#"{"base_url":"https://api.deepseek.com/v1","api_key_env":"DEEPSEEK_API_KEY","model":"deepseek-chat",
            "vision":false,"mode":"ask","max_steps":40,"budget_tokens":2000000,"price_in":0.27,"price_out":1.1,"budget_money":2,
            "extra":{"thinking":{"type":"disabled"}}}"#,
        )
        .unwrap();
        assert_eq!(c.max_steps(), 40);
        assert_eq!(c.budget_money, 2.0);
        assert!(c.servers.is_none());
        assert!(
            c.servers().is_empty(),
            "ViDE comes from the vide-dev plugin"
        );
        assert!(
            c.plugins().is_empty(),
            "ViDE's toolset is the vide-dev plugin's"
        );
        assert!(c.native_on());
        assert_eq!(c.sandbox(), "auto");
    }

    #[test]
    fn last_project_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("videx-cfg-{}", std::process::id()));
        // SAFETY: tests in this module do not read XDG_CONFIG_HOME concurrently
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &dir) };
        std::fs::create_dir_all(config_dir()).unwrap();
        std::fs::write(
            config_path(),
            r#"{"api_key":"sk-secret","model":"m","unknown_field":1}"#,
        )
        .unwrap();
        Config::set_last_project("/games/forest").unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(config_path()).unwrap()).unwrap();
        assert_eq!(v["api_key"], "sk-secret");
        assert_eq!(v["unknown_field"], 1);
        assert_eq!(v["last_project"], "/games/forest");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expands_placeholders() {
        let s = ServerConfig {
            name: "x".into(),
            enabled: true,
            command: "{plugin}/bin".into(),
            args: vec!["-C".into(), "{project}".into(), "mcp".into()],
            when_file: "project.vide.json".into(),
            plugin_dir: "/plugins/x".into(),
            ..Default::default()
        };
        let p = Path::new("/games/forest");
        let args: Vec<_> = s.args.iter().map(|a| s.expand(a, p)).collect();
        assert_eq!(args, ["-C", "/games/forest", "mcp"]);
        assert_eq!(s.expand(&s.command, p), "/plugins/x/bin");
        assert!(!s.applies_to(p));
    }
}

fn no_zoom(z: &f32) -> bool {
    *z == 0.0
}

/// The window's scale when none is saved.
pub const DEFAULT_ZOOM: f32 = 0.8;

impl Config {
    /// The scale to start the window with.
    pub fn zoom(&self) -> f32 {
        if self.zoom > 0.0 {
            self.zoom.clamp(0.2, 5.0)
        } else {
            DEFAULT_ZOOM
        }
    }
}
