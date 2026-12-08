// Package videxagent runs videx-agent from a Go program (ViDE Studio, a
// bot, a tool): it starts `videx-agent -C <project> serve` and talks to it
// over the JSON-lines protocol (PROTOCOL.md). The agent is a separate
// process: a crash in it never takes the host down, and the host needs no cgo.
//
//	a, err := videxagent.Start(ctx, videxagent.Options{Project: dir})
//	...
//	answer, err := a.Ask(ctx, "add a double jump to the hero", videxagent.Handlers{
//		Text:    func(s string) { fmt.Print(s) },
//		Confirm: func(tool, args string) bool { return askTheUser(tool, args) },
//	})
package videxagent

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"sync"
)

// Event is one line the agent writes. Kind is its "event" field: ready, text,
// reasoning, tool_call, tool_done, usage, notice, confirm, done, error.
type Event struct {
	Kind string `json:"event"`

	Text   string `json:"text,omitempty"`    // text, notice, error
	Model  string `json:"model,omitempty"`   // ready
	CallID string `json:"call_id,omitempty"` // tool_call, tool_done
	Tool   string `json:"tool,omitempty"`    // tool_call, tool_done, confirm
	Args   string `json:"args,omitempty"`    // tool_call, confirm (JSON)
	// Images of a tool's result, PNG (decoded from base64).
	Images  [][]byte `json:"images,omitempty"`
	IsError bool     `json:"is_error,omitempty"`
	// ID of a confirm: answer it with Confirm.
	ID uint64 `json:"id,omitempty"`

	// done
	Answer string  `json:"answer,omitempty"`
	Error  *string `json:"error,omitempty"`

	// usage (of the whole session)
	PromptTokens     int64   `json:"prompt_tokens,omitempty"`
	CompletionTokens int64   `json:"completion_tokens,omitempty"`
	Money            float64 `json:"money,omitempty"`

	// ready
	Servers []Server `json:"servers,omitempty"`
}

// Server is an MCP server of the agent, as it connected.
type Server struct {
	Name   string   `json:"name"`
	Tools  []string `json:"tools"`
	Error  *string  `json:"error"`
	Stderr []string `json:"stderr"`
}

// Options say how to start the agent.
type Options struct {
	// Binary is the videx-agent program ("videx-agent" from PATH if empty).
	Binary string
	// Project is the folder the agent works in.
	Project string
	// Env is added to the agent's environment (like VIDEX_AI_KEY=...).
	Env []string
}

// Agent is a running videx-agent.
type Agent struct {
	cmd    *exec.Cmd
	stdin  io.WriteCloser
	events chan Event
	ready  Event
	wmu    sync.Mutex
	done   chan struct{}
	err    error
}

// Start starts the agent and waits until its servers are connected.
func Start(ctx context.Context, o Options) (*Agent, error) {
	bin := o.Binary
	if bin == "" {
		bin = "videx-agent"
	}
	cmd := exec.Command(bin, "-C", o.Project, "serve")
	cmd.Env = append(cmd.Environ(), o.Env...)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	a := &Agent{cmd: cmd, stdin: stdin, events: make(chan Event, 256), done: make(chan struct{})}
	go a.read(stdout)
	select {
	case e, ok := <-a.events:
		if !ok {
			return nil, fmt.Errorf("videx-agent stopped: %v", a.err)
		}
		if e.Kind != "ready" {
			a.Close()
			return nil, fmt.Errorf("videx-agent: expected ready, got %s %s", e.Kind, e.Text)
		}
		a.ready = e
	case <-ctx.Done():
		a.Close()
		return nil, ctx.Err()
	}
	return a, nil
}

func (a *Agent) read(r io.Reader) {
	defer close(a.events)
	defer close(a.done)
	sc := bufio.NewScanner(r)
	sc.Buffer(make([]byte, 64<<10), 64<<20)
	for sc.Scan() {
		var e Event
		if err := json.Unmarshal(sc.Bytes(), &e); err != nil {
			continue
		}
		a.events <- e
	}
	a.err = sc.Err()
	if a.err == nil {
		a.err = io.EOF
	}
}

// Ready is the ready event: the model and the servers with their tools.
func (a *Agent) Ready() Event { return a.ready }

// Events delivers everything the agent says. Use it, or Ask, not both.
func (a *Agent) Events() <-chan Event { return a.events }

func (a *Agent) write(v any) error {
	b, err := json.Marshal(v)
	if err != nil {
		return err
	}
	a.wmu.Lock()
	defer a.wmu.Unlock()
	_, err = a.stdin.Write(append(b, '\n'))
	return err
}

// Send starts a request (PNG images are optional). The answer comes as
// events, ending with "done".
func (a *Agent) Send(text string, images ...[]byte) error {
	return a.write(map[string]any{"op": "send", "text": text, "images": images})
}

// Confirm answers a confirm event.
func (a *Agent) Confirm(id uint64, allow bool) error {
	return a.write(map[string]any{"op": "confirm", "id": id, "allow": allow})
}

// Cancel stops the request that runs.
func (a *Agent) Cancel() error { return a.write(map[string]any{"op": "cancel"}) }

// Reset forgets the conversation.
func (a *Agent) Reset() error { return a.write(map[string]any{"op": "reset"}) }

// SetContext tells the agent what the person has open (a file, a scene).
func (a *Agent) SetContext(text string) error {
	return a.write(map[string]any{"op": "context", "text": text})
}

// Reload reads the settings again and reconnects the servers.
func (a *Agent) Reload() error { return a.write(map[string]any{"op": "reload"}) }

// Close ends the agent.
func (a *Agent) Close() error {
	a.write(map[string]any{"op": "quit"})
	a.stdin.Close()
	go func() {
		for range a.events {
		}
	}()
	return a.cmd.Wait()
}

// Handlers receive what happens during Ask. All may be nil; a nil Confirm
// refuses every destructive tool.
type Handlers struct {
	Text      func(string)
	Reasoning func(string)
	ToolCall  func(tool, args string)
	ToolDone  func(tool, text string, images [][]byte, isError bool)
	Notice    func(string)
	Usage     func(Event)
	Confirm   func(tool, args string) bool
}

// ErrStopped means the agent process ended.
var ErrStopped = errors.New("videx-agent stopped")

// Ask runs one request to the end and returns the final answer. Cancelling
// ctx stops the request.
func (a *Agent) Ask(ctx context.Context, text string, h Handlers, images ...[]byte) (string, error) {
	if err := a.Send(text, images...); err != nil {
		return "", err
	}
	for {
		select {
		case <-ctx.Done():
			a.Cancel()
			ctx = context.Background() // wait for "done" after the stop
		case e, ok := <-a.events:
			if !ok {
				return "", ErrStopped
			}
			switch e.Kind {
			case "text":
				if h.Text != nil {
					h.Text(e.Text)
				}
			case "reasoning":
				if h.Reasoning != nil {
					h.Reasoning(e.Text)
				}
			case "tool_call":
				if h.ToolCall != nil {
					h.ToolCall(e.Tool, e.Args)
				}
			case "tool_done":
				if h.ToolDone != nil {
					h.ToolDone(e.Tool, e.Text, e.Images, e.IsError)
				}
			case "notice":
				if h.Notice != nil {
					h.Notice(e.Text)
				}
			case "usage":
				if h.Usage != nil {
					h.Usage(e)
				}
			case "confirm":
				allow := h.Confirm != nil && h.Confirm(e.Tool, e.Args)
				a.Confirm(e.ID, allow)
			case "error":
				return "", errors.New(e.Text)
			case "done":
				if e.Error != nil {
					return e.Answer, errors.New(*e.Error)
				}
				return e.Answer, nil
			}
		}
	}
}
