# The JSON-lines protocol

`videx-agent -C <project> serve` reads commands on stdin and writes events on
stdout, one JSON object per line. Every request runs to its `done` event; one
request at a time.

## Commands (stdin)

| op | fields | does |
|---|---|---|
| `send` | `text`, `images` (base64 PNG, optional) | starts a request |
| `confirm` | `id`, `allow` (bool) | answers a `confirm` event |
| `cancel` | | stops the request (a pending `confirm` is refused) |
| `reset` | | forgets the conversation (usage stays) |
| `context` | `text` | what the person has open (goes into the system prompt) |
| `reload` | | reads the settings again, reconnects the servers |
| `quit` | | ends the agent |

## Events (stdout)

| event | fields |
|---|---|
| `ready` | `model`, `servers`: `[{name, tools: [names], error, stderr: [lines]}]` (also after `reload`) |
| `text` | `text`: a piece of the answer as it streams |
| `reasoning` | `text`: a piece of the model's thinking (models that show it) |
| `tool_call` | `call_id`, `tool`, `args` (JSON text) |
| `tool_done` | `call_id`, `tool`, `text`, `is_error`, `images` (base64 PNG) |
| `usage` | `prompt_tokens`, `completion_tokens`, `money` (the whole session) |
| `notice` | `text` (a limit reached, a save made to the history) |
| `confirm` | `id`, `tool`, `args`: a destructive tool waits for `confirm` |
| `done` | `answer`, `error` (null, `"stopped"` after `cancel`, or the reason) |
| `error` | `text`: a bad command (the agent keeps running) |

## Example

```
→ {"op":"send","text":"remove the unused coin sound"}
← {"event":"tool_call","call_id":"c0","tool":"search_text","args":"{\"text\":\"coin.wav\"}"}
← {"event":"tool_done","call_id":"c0","tool":"search_text","text":"no matches","is_error":false,"images":[]}
← {"event":"confirm","id":1,"tool":"delete_file","args":"{\"path\":\"assets/coin.wav\"}"}
→ {"op":"confirm","id":1,"allow":true}
← {"event":"tool_done","call_id":"c1","tool":"delete_file","text":"deleted assets/coin.wav","is_error":false,"images":[]}
← {"event":"notice","text":"Saved to the history: Remove the unused coin sound"}
← {"event":"done","answer":"Removed assets/coin.wav: no script used it.","error":null}
```
