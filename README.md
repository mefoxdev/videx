# videx

An AI agent for game projects: ViDE first, and just as well Godot, Phaser or
any other folder of code. It is independent of ViDE: ViDE's tools come as a
plugin, the same way any other program's would, and its Project and History
panels come from the plugin `vide-dev` of the ViDe2D repository. **ViDE
Studio is videx with the vide-dev plugin.** Written in Rust, with a native window on
egui (no web view, no Tauri). The window's look follows the DeepSeek Harness
web client (MIT): its palette for light and dark, the sidebar, the turn folded
into "Done in N s" with a row per tool and thought, the rounded composer that
turns into an approval card, and settings as a dialog with sections. videx is
not affiliated with DeepSeek.

```
videx (Rust)
 window · terminal · JSON-lines · model, loop, permissions, limits
 ├─ its own tools (any project):  bash · edit · view
 │    bash runs in a bubblewrap sandbox
 ├─ plugin bash tools:           vide <tool> key=value (ViDE), tgbot <tool> …
 │    (ViDE: files, scenes, Vimg, Vtune, check, playtest, history)
 ├─ MCP servers (optional):       ViDE Studio's window tools, anything else
 └─ panel plugins (plugin.json):  vide-dev → Project, History (vide mcp)
      a tree of widgets the plugin returns, drawn by the window
```

## Two toolsets

**The agent's own** (`videx` in the sidebar), for every project:

- `bash` — a command in the project folder: output and exit code, a timeout
  (120 s by default), long output cut in the middle. Through it the model
  reaches the project's own tools: a plugin, `godot --headless`, `npm run`,
  `go test`.
- `edit` — replace an exact piece of a file (once, or `all`), or write a
  whole file. Paths stay inside the project, links included.
- `view` — a file with line numbers, or a picture (png, jpg, gif, webp, bmp)
  shown to a model that sees images; small pixel art is enlarged.

**Plugins** (`plugin.json`, PLUGINS.md): programs whose commands are a kind
of project's tools, `<program> <tool> <arguments>` with everything after the
tool's name being the tool's. The agent reads the plugin's guide into the
instructions and its list of tools into the sidebar; the model runs the
commands with bash. A ViDE project (a folder with `project.vide.json`) gets
the `vide-dev` plugin (install it once: `videx plugin install
~/Desktop/projects/ViDe2D`): ViDE's Go program `vide` (`vide guide`,
`vide tools`, `vide <tool> key=value`), plus its panels. The same
commands work for a person in a terminal, a script, CI or another agent.
Commands of a plugin's destructive tools (`delete_file`, `review_accept`…)
and `accept` / `revert` wait for the person's yes in the `ask` mode. After a
request that changed something, the change is saved to the plugin's history
with a commit message the model writes.

Fewer, plainer tools mean a shorter prompt (cheaper requests) and one CLI for
everyone; the price is that the model must be good with a shell, and that
bash needs a sandbox.

## The sandbox

On Linux, with bubblewrap installed (`sudo apt install bubblewrap`), bash
runs in it: the system is read-only; only the project, a scratch folder
(`$TMPDIR`, removed at the end) and build caches (`~/.cache`, `~/go`,
`~/.npm`, `~/.cargo/registry`, `~/.local/share/godot`) can be written;
`~/.ssh`, `~/.gnupg`, `~/.config`, browsers, mail, keyrings, shell history
and credential files are not there at all; the variables that hold keys
(`*KEY*`, `*TOKEN*`, `*SECRET*`, the AI key) are taken out of every command;
programs left in the background stop when the command ends. In the `read`
mode the project is read-only too.

Without a sandbox (`"sandbox": "off"`, or no bubblewrap: macOS, Windows)
every bash command waits for the person's yes in the `ask` mode, and bash is
off in the `read` mode. `"sandbox": "bwrap"` turns bash off rather than run it
outside.

## Panel plugins

A folder with `plugin.json` whose program speaks MCP: the window draws its
panels (the `videx/ui` extension: a tree of widgets the plugin returns; what
the person does goes back as events), the agent gets its tools unless it is
`panels_only`. Installed in `~/.config/videx/plugins`
(`videx plugin install <folder>`), or the open folder itself while one
is being made: `videx plugin new my-tool`, open it, and ask the agent
(it builds it with bash; **Reload** in the panel bar starts the new version).
A panel can tell the agent what is open (the selected node) and put a request
into the composer ("Ask videx to fix it"). Settings → Plugins turns them on
and off. The protocol is in PLUGINS.md.

- **Any OpenAI-compatible model**: DeepSeek and Qwen presets (thinking kept
  and sent back, as DeepSeek needs), OpenAI, OpenRouter, Ollama, LM Studio.
- **Any MCP server** too, over stdio or streamable HTTP (with a bearer token),
  several at once. Tool names that clash get the server's name in front.
- **Permissions** from the servers' own annotations: `ask` (destructive tools
  wait for the person's yes), `auto`, `read` (only read-only tools).
- **Limits**: tool rounds per request, context trimming, tokens and money per
  session.
- **Pictures**: tool images (playtest screenshots, Vimg pictures) are shown in
  the window and sent to a model that sees images; pictures can be dropped on
  the window.
- **Autosave**: after a request that changed something, a server that keeps a
  history (`history_pending` + `save_checkpoint`, as ViDE's does) gets a save
  with a commit message the model writes.

## Use

```sh
videx                        # the window, in the current folder
videx -C ~/games/forest      # the window, in that project
videx setup deepseek         # choose the model and the key
videx chat                   # talk in the terminal
videx ask "add a double jump to the hero"
videx servers                # the servers and their tools
videx serve                  # JSON-lines protocol (PROTOCOL.md)
videx plugins                # the plugins
videx plugin install ./my-tool
videx plugin new my-tool     # a new plugin (Go) to make with the agent
videx login                  # sign in to your ViDE account with Telegram
videx account                # who is signed in
videx logout
```

## ViDE account

Settings → Account → **Sign in with Telegram** (or `videx login`). The
browser opens Telegram's page; after you confirm, videx is signed in. The
ViDE account is made the first time and is bound to your Telegram account:
there are no passwords. The account lives on vide.mefox.dev (vide-site);
videx signs in as a native app does (RFC 8252: a one-time code to
`127.0.0.1` and PKCE), and keeps the session token in
`~/.config/videx/account.json` (0600). `VIDEX_ACCOUNT_SERVER` points at
another server.

For ViDE, Go's `videx` must be on PATH (or give its full path in the
settings: `plugins` → `vide` → `command`). Nothing else is needed: in a folder
with `project.vide.json` the agent loads the vide plugin by itself.

## Settings

`<config dir>/videx/agent.json` (on Linux `~/.config/videx/agent.json`,
readable only by you). When it does not exist, ViDE's own
`~/.config/vide/agent.json` is read, so a model set up for ViDE works at
once. `VIDEX_AI_BASE_URL`, `VIDEX_AI_MODEL`, `VIDEX_AI_KEY` (or the `VIDE_AI_*`
names) override it.

```json
{
  "preset": "deepseek",
  "base_url": "https://api.deepseek.com",
  "api_key_env": "DEEPSEEK_API_KEY",
  "model": "deepseek-flash",
  "vision": true,
  "mode": "ask",
  "max_steps": 40,
  "budget_money": 2,
  "native": "on",
  "sandbox": "auto",
  "sandbox_network": true,
  "plugins": [
    { "name": "mine", "command": "my-tool", "args": ["-C", "{project}"],
      "guide": ["guide"], "tools": ["tools"] }
  ],
  "servers": [
    { "name": "vide", "enabled": false, "command": "videx", "args": ["-C", "{project}", "mcp"],
      "when_file": "project.vide.json", "preload": ["vide://guide"] },
    { "name": "vide-studio", "enabled": false, "url": "http://127.0.0.1:7802/mcp",
      "token_file": "{config}/vide/mcp-token", "preload": ["vide://guide"] }
  ],
  "disabled_plugins": []
}
```

`plugins` here are toolsets of the settings themselves (no plugin.json);
ViDE's comes from the vide-dev plugin. Without `servers` the list above is
used. `sandbox_write` and
`sandbox_hide` (lists of folders) replace the default writable and hidden
ones. `{project}` is the project folder, `{config}` the config folder;
`when_file` uses a plugin or starts a server only in projects that have that
file; `preload` reads resources once into the instructions. An enabled MCP
server named like a plugin replaces the plugin: turn the `vide` server on to
get ViDE's tools over MCP as before. To let the agent see and use ViDE
Studio's window, turn the studio's MCP on (AI → MCP) and enable
`vide-studio`.
`disabled_plugins` turns panel plugins (plugin.json) off by id.

## Files

**Files** in the sidebar's panels is videx's own (not a plugin's): the
project's folder as a tree, with a search. A file opens in a tab beside the
chat:

- **text**: an editor with line numbers; **Save** or Ctrl+S, **Revert**;
- **pictures**: PNG, JPEG, GIF (animated), WebP, BMP, ICO, TIFF, TGA, QOI and
  Vimg's `.vimg` with its frames and animations, pixel-exact, zoom 1×–8×;
- **sounds**: WAV, MP3, OGG, FLAC, AAC/M4A, ALAC and Vtune's `.vtune`
  (synthesized by videx itself), with the waveform, Play/Stop, Loop and a click
  to play from anywhere. Sound goes out through the desktop's `pw-cat`,
  `paplay` or `aplay`, so videx needs no audio library to build.

`.vimg` and `.vtune` also open as text (**Edit as text**). A file the agent
changes is read again unless it has unsaved edits. A plugin's panel can open
a file too (`open` in PLUGINS.md); vide-dev's Project panel has **Open**.

The chat shows the model's markdown: headings, bold, italic, code, lists,
code blocks, quotes and tables.

## Updates

The window shows **Update** at the bottom of the sidebar when a newer
videx is

- in **Downloads**, named with its version: `videx-0.2.0-x86_64.AppImage`
  (videx reads the version from the name, it never runs the file to ask);
  Downloads is looked at again every minute, so a fresh download shows up;
- or on the **site**: `latest.json` at `"update_url"` (default
  `https://vide.mefox.dev/videx/latest.json`, a stub for now; `"off"` never
  asks the site):

  ```json
  {"version": "0.2.0", "url": "https://vide.mefox.dev/videx/videx-0.2.0-x86_64.AppImage",
   "sha256": "…", "notes": "What is new"}
  ```

  The download is installed only if its sha256 matches.

**Update** puts the new file in place of the running AppImage (`$APPIMAGE`)
or binary; the old one stays beside it as `<name>.old`. **Restart** starts
the new one. From a terminal: `videx update` (or `update --check`).

## Embedding in Go

`go/videx` starts the agent as a process and speaks the protocol, so a
Go program (ViDE Studio's AI panel, a bot) needs no cgo and is not taken down
if the agent fails:

```go
a, err := videx.Start(ctx, videx.Options{Project: dir})
defer a.Close()
answer, err := a.Ask(ctx, "make the coins spin", videx.Handlers{
	Text:    func(s string) { panel.Append(s) },
	Confirm: func(tool, args string) bool { return panel.AskYesNo(tool, args) },
})
```

## Build

```sh
cargo build --release          # target/release/videx
```

Linux needs only OpenGL at run time (X11 or Wayland). The folder and file
pickers use the desktop portal (xdg-desktop-portal).

Tests: `cargo test`; the end-to-end test of the Go client runs a real agent:
`VIDEX_BIN=target/release/videx VIDEX_TEST_PROJECT=<a ViDE project> go test ./...`
in `go/`.

## License

AGPL-3.0-or-later, like ViDE.
