# videx plugins

A plugin is a folder with `plugin.json`. It can give two things, together or
apart:

- **bash tools** for the agent: a program whose tools the agent runs through
  its own bash, `<program> <tool> <arguments>`. Everything after the tool's
  name is the tool's. No protocol: the same commands serve a person in a
  terminal, a script and any agent with a shell, and the prompt holds only a
  short list. ViDE: `vide node_set node=coin fields='{"x":40}'`; a Telegram
  bot plugin: `tgbot send chat=@me text=hi`.
- **panels** for the window: an MCP server that speaks the `videx/ui`
  extension (and may give MCP tools too).

videx itself keeps only its own `bash`, `edit` and `view`; everything else
comes from plugins. ViDE is the plugin `vide-dev` from the ViDe2D repository
(`videx plugin install ~/Desktop/projects/ViDe2D`): bash tools from its
program `vide`, and the Project and History panels from `vide mcp`.

```
videx (Rust, egui)                         a plugin (any language)
 agent ── bash ──────────────────────────  <program> <tool> <arguments>
 window ── MCP (stdio/HTTP) ─────────────  videx/ui.render, .event → panels
                                            tools/list, tools/call (optional)
```

## Where plugins come from

| | where | |
|---|---|---|
| built in | inside videx | `workspace` (files of a plugin being made, only when the agent's own bash/edit/view are off) |
| installed | `~/.config/videx/plugins/<id>/plugin.json` | `videx plugin install <folder>` |
| developed | the open folder has `plugin.json` | built and started from there; **Reload** in the window builds it again |

A later one with the same id wins, so a plugin being developed replaces its
installed copy. `videx plugins` lists them; `plugin enable|disable <id>`
turns one on or off (also in Settings → Plugins).

**ViDE Studio is videx with the vide-dev plugin.** Vimg and Vtune can live in
the same way: as plugins that bring their own panels.

## plugin.json

```json
{
  "id": "hello",
  "name": "Hello",
  "version": "0.1.0",
  "description": "What it does, in one line.",
  "author": "Mint",
  "license": "AGPL-3.0-or-later",
  "permissions": ["project.read"],
  "when_file": "",
  "build": ["go", "build", "-o", "plugin", "."],
  "bash": {
    "command": "{plugin}/plugin",
    "args": [],
    "guide": ["guide"],
    "tools": ["tools"],
    "confirm": [],
    "history": false
  },
  "command": "{plugin}/plugin",
  "args": ["mcp", "{project}"],
  "panels_only": true
}
```

- `id`: lowercase letters, digits and `-`.
- `bash`: the tools the agent runs through bash (below). Leave it out for a
  plugin with panels only.
- `files`: when the folder is the plugin's source (a whole repository, like
  ViDe2D), the build runs there and an install keeps only these files
  (`["plugin.json", "vide"]`). Without it, the whole folder is copied.
- `command` + `args` start the MCP server for the panels (stdio); or `url` for an MCP server
  over HTTP. `{plugin}` is the plugin's folder, `{project}` the open folder,
  `{config}` the config folder, `{self}` videx itself.
- `build`: run in the plugin's folder when it is installed and every time a
  developed plugin is (re)loaded.
- `when_file`: start only in folders that have this file (`project.vide.json`
  for ViDE).
- `permissions`: `project.read`, `project.write`, `network`, `run`. Shown to
  the person before installing. Today a plugin is a program with the person's
  own rights, so these are a promise, not a fence; the WebAssembly runtime
  planned for the store will enforce them.
- `preload`: MCP resources read once into the agent's instructions.
- `panels_only`: the server's tools are not given to the agent; it is there
  for its panels (vide-dev: the agent's ViDE tools come through bash).

## Bash tools

`bash.command` + `bash.args` is what goes before a tool's name: for ViDE
`{plugin}/vide -C {project}`, so the agent runs `…/vide -C /games/forest node_get
node=Hero`. The program needs:

- `<program> <tool> <arguments…>`: runs the tool; everything after its name
  is its arguments, in whatever form the program likes (ViDE: `key=value`
  words, one JSON object, `key=@file`). Output on stdout; a failure exits
  with a non-zero code and says why on stderr.
- `bash.tools` (like `["tools"]`): prints the list, one tool a line:
  `name kind description`, kind = `read`, `write` or `destructive`.
  `destructive` tools wait for the person's yes in the `ask` mode, like the
  words in `confirm`.
- `bash.guide` (like `["guide"]`): prints how to use it; it goes into the
  agent's instructions.
- `history: true`: the program keeps a history of saves; videx calls
  `<program> history_pending` and `<program> save_checkpoint '{"message":…}'`
  after the agent's work.

The agent sees the list and the guide, not one schema per tool, so a plugin
with fifty tools costs the prompt a few lines.

## MCP tools

Plain MCP (protocol 2025-06-18, newline-delimited JSON-RPC over stdio):
`initialize`, `tools/list`, `tools/call`. The annotations decide the
permissions: `readOnlyHint` tools always run, `destructiveHint` tools wait for
the person's yes. A plugin with panels only may leave out the `tools`
capability.

## The panels: the `videx/ui` extension

A plugin says which panels it has in its `initialize` answer:

```json
"capabilities": {
  "tools": {},
  "experimental": {"videx/ui": {"panels": [
    {"id": "project", "title": "Project", "icon": "folder"}
  ]}}
}
```

Then videx asks for a panel and sends what the person does in it:

| request | params | answer |
|---|---|---|
| `videx/ui.render` | `panel` | `{ui}` |
| `videx/ui.event` | `panel`, `widget`, `kind` (`click`, `change`, `select`), `value`, `state` | `{ui?, notice?, context?, ask?, open?}` |

- `ui`: the panel's widget tree (below). The plugin keeps all the state;
  videx draws what it gets.
- `notice`: a short message shown under the panel.
- `context`: what the person has open ("the object hero of scenes/main"):
  it goes into the agent's instructions, so "make it jump higher" means this.
- `open`: a file of the project (relative path) to open in a videx tab:
  text in the editor, pictures and sounds in videx's own viewer and player.
- `ask`: a request for the agent, put into the composer. The person reads
  it and sends it (videx never sends it by itself).
- `state`: what is typed in the panel's inputs and not sent yet, by id.

videx renders a panel again when it is opened, after **Refresh**, and after
the agent changed something through that plugin's tools.

### Widgets

Every widget is an object with `type`. Those that the person can use have an
`id`: events carry it as `widget`.

| type | fields | event |
|---|---|---|
| `column`, `row` | `children` | |
| `group` | `title`, `children` (a card) | |
| `scroll` | `height`, `children` | |
| `heading` | `text` | |
| `label` | `text`, `style`: `muted`, `small`, `error`, `success`, `accent`, `mono`, `strong` | |
| `separator`, `space` | `size` | |
| `button` | `id`, `text`, `style`: `primary`, `enabled`, `tooltip` | `click` |
| `input` | `id`, `value`, `hint`, `mono` | `change` (Enter, or leaving it) |
| `textarea` | `id`, `value`, `rows`, `mono` | `change` (leaving it) |
| `checkbox` | `id`, `text`, `value` | `change`, value true/false |
| `slider` | `id`, `text`, `value`, `min`, `max`, `step` | `change` (on release) |
| `select` | `id`, `text`, `value`, `options`: `["a", …]` or `[{value, text}]` | `change` |
| `list` | `id`, `items`: `[{id, text, detail}]`, `selected` | `select`, value = item id |
| `tree` | `id`, `items`: `[{id, text, detail, open, children}]`, `selected` | `select`, value = item id (the arrow folds a branch, the name selects it) |
| `image` | `id`, `png` (base64), `width`, `pixelated` (default true) | `click`, value `{x, y}` in the picture's pixels |
| `code` | `text` | |
| `progress` | `value` 0..1, `text` | |

An unknown type is drawn as a note, so a plugin made for a newer videx
still opens.

### Example

```
→ {"jsonrpc":"2.0","id":7,"method":"videx/ui.render","params":{"panel":"main"}}
← {"jsonrpc":"2.0","id":7,"result":{"ui":{"type":"column","children":[
     {"type":"heading","text":"Hello"},
     {"type":"input","id":"name","value":"world"},
     {"type":"button","id":"hello","text":"Say hello","style":"primary"}]}}}
→ {"jsonrpc":"2.0","id":8,"method":"videx/ui.event","params":{"panel":"main",
     "widget":"hello","kind":"click","value":null,"state":{"name":"Mint"}}}
← {"jsonrpc":"2.0","id":8,"result":{"notice":"Hello, Mint!","ui":{…}}}
```

## Making a plugin with videx

```sh
videx plugin new my-tool      # a Go plugin with a tool and a panel
videx -C my-tool              # open it: the agent gets the workspace tools
```

The template has both: two bash tools (`plugin count_files`,
`plugin hello Mint`) and a panel (`plugin mcp <project>`). Ask the agent
what the plugin should do. In a folder with plugin.json it gets
this file in its instructions, edits the code with `edit` and builds it with
`bash` (in the sandbox). With the agent's own tools off, the built-in
`workspace` plugin gives it file tools, `check_manifest` and `build_plugin`
instead. Press **Reload** in the panel bar to start the new version, then
`videx plugin install my-tool` when it is ready.

## Next

- **WebAssembly plugins** (wasmtime): the same tools and panels, but sandboxed,
  with the permissions enforced. The protocol above does not change.
- **videx-store**: a catalogue of signed plugins, paid ones through ViDe Pay,
  installed from the Plugins settings.
