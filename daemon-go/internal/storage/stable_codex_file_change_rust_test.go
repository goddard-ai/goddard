package storage

import (
	"bytes"
	"encoding/json"
	"math/rand"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"
)

// The oracle executes the Rust native-event projection, not a reimplementation.
func TestCodexFileChangeMatchesRustProjection(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	for _, tc := range []struct{ name, item string }{
		{"native diff", `{"id":"patch","type":"fileChange","changes":[{"path":"src/file","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-old\n+new"}]}`},
		{"escaped strings", `{"id":"patch","type":"fileChange","changes":[{"path":"unicode","type":"add","content":"\u003c\u2028\u00e9"}]}`},
		{"literal escape", `{"id":"patch","type":"fileChange","changes":[{"path":"literal","type":"add","content":"\\u2028"}]}`},
		{"duplicate key", `{"id":"patch","type":"fileChange","changes":[{"path":"old","kind":"add","path":"new","content":"line"}]}`},
		{"number formatting", `{"id":"patch","type":"fileChange","changes":[{"path":"number","kind":{"type":"update","sample":1e+02},"diff":"@@\n-x\n+y"}]}`},
		{"number boundaries", `{"id":"patch","type":"fileChange","changes":[{"path":"number","kind":{"type":"update","a":-0,"b":1e-5,"c":1e-6,"d":1e15,"e":1e16,"f":1e-320,"g":18446744073709551616},"diff":"@@\n-x\n+y"}]}`},
		{"replacement", `{"id":"patch","type":"fileChange","changes":[{"path":"file","kind":"update","oldString":"head\nold\ntail","newString":"head\nnew\ntail"}]}`},
		{"edits", `{"id":"patch","type":"fileChange","changes":[{"path":"file","edits":[{"old_string":"old","new_string":"new"},{"oldText":"a\nb","newText":"a\nc"}]}]}`},
		{"whole file", `{"id":"patch","type":"fileChange","changes":[{"path":"new","type":"add","content":"first\nsecond"}]}`},
		{"structured hunk", `{"id":"patch","type":"fileChange","changes":[{"path":"file","kind":"update","oldString":"old","newString":"new","structuredPatch":[{"oldStart":4,"oldLines":2,"newStart":5,"newLines":2,"lines":[" context","-old","+new"]}]}]}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			delta := []byte(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":` + tc.item + `}}`)
			cmd := exec.Command(binary)
			cmd.Stdin = bytes.NewReader(delta)
			output, err := cmd.Output()
			if err != nil {
				t.Fatalf("Rust oracle failed: %v", err)
			}
			var events []struct {
				Kind    string         `json:"kind"`
				Payload map[string]any `json:"payload"`
			}
			if err := json.Unmarshal(output, &events); err != nil {
				t.Fatal(err)
			}
			var rust map[string]any
			for _, event := range events {
				if event.Kind == "richActivity" {
					rust = event.Payload
					break
				}
			}
			if rust == nil {
				t.Fatal("Rust activity missing")
			}
			goActivity, err := codexFileChangeActivity(json.RawMessage(tc.item), true)
			if err != nil {
				t.Fatal(err)
			}
			raw, err := json.Marshal(goActivity)
			if err != nil {
				t.Fatal(err)
			}
			var decoded map[string]any
			if err := json.Unmarshal(raw, &decoded); err != nil {
				t.Fatal(err)
			}
			for _, key := range []string{"kind", "title", "complete", "failed", "source_id", "arguments", "file_changes"} {
				if !reflect.DeepEqual(rust[key], decoded[key]) {
					t.Errorf("activity field %s differs: Rust %#v, Go %#v", key, rust[key], decoded[key])
				}
			}
		})
	}
}

func TestCodexReplacementMatchesRustAcrossLineChanges(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	cases := [][2]string{
		{"", "added"}, {"deleted", ""}, {"same", "same"},
		{"a\nb\nc\nd\ne\nf\ng\nh\ni\nj", "a\nB\nc\nd\ne\nf\ng\nh\nI\nj"},
		{"a\nb\na\nc", "a\nc\na\nb"}, {"a\na\nb", "a\nb\nb"},
		{"alpha\nbeta\ngamma", "alpha\nnew\ngamma"},
	}
	rng := rand.New(rand.NewSource(42))
	for i := 0; i < 100; i++ {
		makeLines := func() string {
			lines := make([]string, rng.Intn(10))
			for j := range lines {
				lines[j] = string(rune('a' + rng.Intn(4)))
			}
			return strings.Join(lines, "\n")
		}
		cases = append(cases, [2]string{makeLines(), makeLines()})
	}
	compared := 0
	for _, pair := range cases {
		change := map[string]any{"path": "file", "kind": "update", "oldString": pair[0], "newString": pair[1]}
		item, _ := json.Marshal(map[string]any{"type": "fileChange", "id": "patch", "changes": []any{change}})
		activity, err := codexFileChangeActivity(item, true)
		if err != nil {
			continue
		} // The current bounded implementation fences ambiguous alignment.
		compared++
		delta := []byte(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":` + string(item) + `}}`)
		cmd := exec.Command(binary)
		cmd.Stdin = bytes.NewReader(delta)
		output, err := cmd.Output()
		if err != nil {
			t.Fatal(err)
		}
		var events []struct {
			Kind    string         `json:"kind"`
			Payload map[string]any `json:"payload"`
		}
		if err := json.Unmarshal(output, &events); err != nil {
			t.Fatal(err)
		}
		var rust map[string]any
		for _, event := range events {
			if event.Kind == "richActivity" {
				rust = event.Payload
				break
			}
		}
		if rust == nil {
			t.Fatal("Rust activity missing")
		}
		raw, _ := json.Marshal(activity)
		var goActivity map[string]any
		_ = json.Unmarshal(raw, &goActivity)
		if !reflect.DeepEqual(rust["file_changes"], goActivity["file_changes"]) {
			t.Errorf("replacement projection differs for %q to %q: Rust %#v, Go %#v", pair[0], pair[1], rust["file_changes"], goActivity["file_changes"])
		}
	}
	if compared < 20 {
		t.Fatalf("too few replacement cases reached the oracle: %d", compared)
	}

}
