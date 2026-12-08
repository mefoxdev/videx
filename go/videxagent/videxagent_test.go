package videxagent

import (
	"context"
	"os"
	"strings"
	"testing"
	"time"
)

// TestAsk runs a real videx-agent against a project. It needs:
//
//	VIDEX_AGENT_BIN       the built videx-agent
//	VIDEX_TEST_PROJECT    a ViDE project folder (with `videx` on PATH)
//
// and a model in the agent's settings (a stub server is fine).
func TestAsk(t *testing.T) {
	bin, dir := os.Getenv("VIDEX_AGENT_BIN"), os.Getenv("VIDEX_TEST_PROJECT")
	if bin == "" || dir == "" {
		t.Skip("set VIDEX_AGENT_BIN and VIDEX_TEST_PROJECT")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	a, err := Start(ctx, Options{Binary: bin, Project: dir})
	if err != nil {
		t.Fatal(err)
	}
	defer a.Close()
	if len(a.Ready().Servers) == 0 || len(a.Ready().Servers[0].Tools) == 0 {
		t.Fatalf("no tools: %+v", a.Ready())
	}
	var text strings.Builder
	var calls, pictures int
	var asked []string
	answer, err := a.Ask(ctx, "test the project", Handlers{
		Text:     func(s string) { text.WriteString(s) },
		ToolCall: func(tool, args string) { calls++ },
		ToolDone: func(tool, out string, images [][]byte, isError bool) { pictures += len(images) },
		Confirm: func(tool, args string) bool {
			asked = append(asked, tool)
			return false
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("answer %q, %d calls, %d pictures, asked %v", answer, calls, pictures, asked)
	if answer == "" || calls == 0 {
		t.Fatal("the agent did nothing")
	}
}
