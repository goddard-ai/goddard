package storage

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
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
