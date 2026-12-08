// Command plugin is a videx plugin. Only the standard library; PLUGINS.md in
// videx has the whole protocol. It works two ways:
//
//	plugin <tool> [arguments]   a tool, for the agent's bash (and for you):
//	                            everything after the tool's name is the tool's
//	plugin tools | guide        the list of tools, the guide for the model
//	plugin mcp <project>        an MCP server over stdio with a panel for the
//	                            videx window (the videx/ui extension)
//
// Ask videx to change it: "add a tool that lists the biggest files". After a
// change, press Reload in the panel bar (videx builds it again).
package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// project is the folder videx works in (the first argument).
var project = "."

// The panel's state lives in the plugin: videx only draws what render returns.
var (
	clicks int
	name   = "world"
)

func main() {
	args := os.Args[1:]
	if len(args) == 0 {
		fmt.Fprintln(os.Stderr, "usage: plugin <tool> [arguments] | tools | guide | mcp <project>")
		os.Exit(2)
	}
	switch args[0] {
	case "tools": // "name kind description", kind = read, write or destructive
		fmt.Println("count_files read    counts the files of the folder by extension")
		fmt.Println("hello       read    says hello: hello [name]")
	case "guide":
		fmt.Println("{{id}}: tools for the current folder. Run them as commands; everything after the tool's name is its arguments.")
	case "count_files":
		fmt.Println(countFiles())
	case "hello":
		who := "world"
		if len(args) > 1 {
			who = strings.Join(args[1:], " ")
		}
		fmt.Printf("Hello, %s!\n", who)
	case "mcp":
		if len(args) > 1 {
			project = args[1]
		}
		serve()
	default:
		fmt.Fprintf(os.Stderr, "no tool %q; plugin tools lists them\n", args[0])
		os.Exit(1)
	}
}

// serve answers MCP requests on stdin, one JSON line each.
func serve() {
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 64<<10), 16<<20)
	out := bufio.NewWriter(os.Stdout)
	for in.Scan() {
		var req struct {
			ID     json.RawMessage `json:"id"`
			Method string          `json:"method"`
			Params json.RawMessage `json:"params"`
		}
		if json.Unmarshal(in.Bytes(), &req) != nil {
			continue
		}
		result, err := handle(req.Method, req.Params)
		if len(req.ID) == 0 { // a notification: no answer
			continue
		}
		msg := map[string]any{"jsonrpc": "2.0", "id": req.ID}
		if err != nil {
			msg["error"] = map[string]any{"code": -32601, "message": err.Error()}
		} else {
			msg["result"] = result
		}
		b, _ := json.Marshal(msg)
		out.Write(append(b, '\n'))
		out.Flush()
	}
}

func handle(method string, params json.RawMessage) (any, error) {
	switch method {
	case "initialize":
		return map[string]any{
			"protocolVersion": "2025-06-18",
			"serverInfo":      map[string]any{"name": "{{id}}", "version": "0.1.0"},
			"capabilities": map[string]any{
				"tools": map[string]any{},
				// the panels this plugin adds to the videx window
				"experimental": map[string]any{"videx/ui": map[string]any{
					"panels": []map[string]any{{"id": "main", "title": "{{id}}", "icon": "puzzle"}},
				}},
			},
			"instructions": "The {{id}} plugin's panel.",
		}, nil
	case "ping":
		return map[string]any{}, nil
	case "tools/list":
		return map[string]any{"tools": []map[string]any{{
			"name":        "count_files",
			"description": "Counts the files of the project by extension.",
			"inputSchema": map[string]any{"type": "object", "properties": map[string]any{}},
			"annotations": map[string]any{"readOnlyHint": true},
		}}}, nil
	case "tools/call":
		var p struct {
			Name string `json:"name"`
		}
		json.Unmarshal(params, &p)
		if p.Name != "count_files" {
			return nil, fmt.Errorf("no tool %q", p.Name)
		}
		return map[string]any{"content": []map[string]any{{"type": "text", "text": countFiles()}}}, nil
	case "videx/ui.render":
		return map[string]any{"ui": panel()}, nil
	case "videx/ui.event":
		var e struct {
			Widget string                     `json:"widget"`
			Kind   string                     `json:"kind"`
			Value  json.RawMessage            `json:"value"`
			State  map[string]json.RawMessage `json:"state"` // typed, not sent yet
		}
		json.Unmarshal(params, &e)
		if v, ok := e.State["name"]; ok {
			json.Unmarshal(v, &name)
		}
		answer := map[string]any{}
		switch e.Widget {
		case "name":
			json.Unmarshal(e.Value, &name)
		case "hello":
			clicks++
			answer["notice"] = fmt.Sprintf("Hello, %s!", name)
		case "ask":
			// hand a request to the agent: it lands in the composer
			answer["ask"] = "Look at count_files and suggest what to clean up in this project."
		}
		answer["ui"] = panel()
		return answer, nil
	}
	if strings.HasPrefix(method, "notifications/") {
		return nil, nil
	}
	return nil, fmt.Errorf("method not found: %s", method)
}

// panel is the panel's widget tree.
func panel() map[string]any {
	return map[string]any{"type": "column", "children": []any{
		map[string]any{"type": "heading", "text": "{{id}}"},
		map[string]any{"type": "label", "text": "A panel drawn by videx from what the plugin returns.", "style": "muted"},
		map[string]any{"type": "input", "id": "name", "value": name, "hint": "your name"},
		map[string]any{"type": "row", "children": []any{
			map[string]any{"type": "button", "id": "hello", "text": "Say hello", "style": "primary"},
			map[string]any{"type": "button", "id": "ask", "text": "Ask the agent"},
		}},
		map[string]any{"type": "label", "text": fmt.Sprintf("Clicked %d times", clicks)},
		map[string]any{"type": "group", "title": "Files", "children": []any{
			map[string]any{"type": "code", "text": countFiles()},
		}},
	}}
}

func countFiles() string {
	n := map[string]int{}
	filepath.WalkDir(project, func(p string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() && strings.HasPrefix(d.Name(), ".") && p != project {
			return filepath.SkipDir
		}
		if !d.IsDir() {
			ext := filepath.Ext(d.Name())
			if ext == "" {
				ext = "(none)"
			}
			n[ext]++
		}
		return nil
	})
	var exts []string
	for e := range n {
		exts = append(exts, e)
	}
	sort.Strings(exts)
	var b strings.Builder
	for _, e := range exts {
		fmt.Fprintf(&b, "%-10s %d\n", e, n[e])
	}
	return strings.TrimSpace(b.String())
}
