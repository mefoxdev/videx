# videx-agent

An AI agent that works in a project through the tools of MCP servers. It is
independent of ViDE: ViDE's tools come in the same way any other tools would,
from ViDE's own `videx mcp` (Go). Written in Rust, with a native window on
egui (no web view, no Tauri). The window's look follows the DeepSeek Harness
web client (MIT): its palette for light and dark, the sidebar, the turn folded
into "Done in N s" with a row per tool and thought, the rounded composer that
turns into an approval card, and settings as a dialog with sections. videx is
not affiliated with DeepSeek.

```
videx-agent (Rust)                         videx mcp (Go, ViDE)
 window · terminal · JSON-lines   ── MCP ──  files, scenes, Vimg, Vtune,
 model, loop, permissions, limits  stdio/    check_project, playtest,
                                   HTTP      autosave history
```

- **Any OpenAI-compatible model**: DeepSeek and Qwen presets (thinking kept
  and sent back, as DeepSeek needs), OpenAI, OpenRouter, Ollama, LM Studio.
- **Any MCP server**, over stdio or streamable HTTP (with a bearer token),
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
videx-agent                        # the window, in the current folder
videx-agent -C ~/games/forest      # the window, in that project
videx-agent setup deepseek         # choose the model and the key
videx-agent chat                   # talk in the terminal
videx-agent ask "add a double jump to the hero"
videx-agent servers                # the servers and their tools
videx-agent serve                  # JSON-lines protocol (PROTOCOL.md)
```

For ViDE, Go's `videx` must be on PATH (or set its full path in Settings →
MCP servers → vide → Command). Nothing else is needed: in a folder with
`project.vide.json` the agent starts `videx -C <project> mcp` by itself.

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
  "servers": [
    { "name": "vide", "command": "videx", "args": ["-C", "{project}", "mcp"],
      "when_file": "project.vide.json", "preload": ["vide://guide"] },
    { "name": "vide-studio", "enabled": false, "url": "http://127.0.0.1:7802/mcp",
      "token_file": "{config}/vide/mcp-token", "preload": ["vide://guide"] }
  ]
}
```

Without `servers` the list above is used. `{project}` is the project folder,
`{config}` the config folder; `when_file` starts a server only in projects
that have that file; `preload` reads resources once into the instructions.
To let the agent see and use ViDE Studio's window, turn the studio's MCP on
(AI → MCP) and enable `vide-studio` instead of `vide`.

## Embedding in Go

`go/videxagent` starts the agent as a process and speaks the protocol, so a
Go program (ViDE Studio's AI panel, a bot) needs no cgo and is not taken down
if the agent fails:

```go
a, err := videxagent.Start(ctx, videxagent.Options{Project: dir})
defer a.Close()
answer, err := a.Ask(ctx, "make the coins spin", videxagent.Handlers{
	Text:    func(s string) { panel.Append(s) },
	Confirm: func(tool, args string) bool { return panel.AskYesNo(tool, args) },
})
```

## Build

```sh
cargo build --release          # target/release/videx-agent
```

Linux needs only OpenGL at run time (X11 or Wayland). The folder and file
pickers use the desktop portal (xdg-desktop-portal).

Tests: `cargo test`; the end-to-end test of the Go client runs a real agent:
`VIDEX_AGENT_BIN=target/release/videx-agent VIDEX_TEST_PROJECT=<a ViDE project> go test ./...`
in `go/`.

## License

AGPL-3.0-or-later, like ViDE.
