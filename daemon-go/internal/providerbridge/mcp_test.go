package providerbridge

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"os"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBridgeMCPBootstrapBoundaries(t *testing.T) {
	var buf bytes.Buffer
	config := storage.MCPLaunch{ProxyToken: "fixture", HTTP: map[string]string{"repo": "http://127.0.0.1:1234/mcp/repo"}}
	write := func(config storage.MCPLaunch) {
		raw, err := json.Marshal(config)
		if err != nil {
			t.Fatal(err)
		}
		buf.Reset()
		if err := binary.Write(&buf, binary.BigEndian, uint32(len(raw))); err != nil {
			t.Fatal(err)
		}
		buf.Write(raw)
	}
	args := []string{"--mcp-stdin", "--subagents", "{}"}
	write(config)
	buf.WriteString("next")
	got, remaining, err := bridgeMCP(args, &buf)
	if err != nil || len(remaining) != 2 || remaining[0] != "--subagents" || buf.String() != "next" || got.HTTP["repo"] != config.HTTP["repo"] {
		t.Fatal("lost shared ACP stream or arguments")
	}
	path, cleanup, err := deepSeekPatch(got)
	if err != nil {
		t.Fatal(err)
	}
	cleanup()
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("temporary patch unexpectedly retained")
	}
	for _, url := range []string{"http://127.0.0.1:1234/mcp/other", "http://127.0.0.1:1234@other.invalid/mcp/repo", "http://127.0.0.1:0/mcp/repo"} {
		config.HTTP["repo"] = url
		write(config)
		if _, _, err := bridgeMCP(args, &buf); err == nil {
			t.Fatal("invalid proxy accepted")
		}
	}
	for _, frame := range [][]byte{nil, {0, 0, 0, 0}, {0, 0, 0, 4, '{'}, {0, 16, 0, 1}} {
		if _, _, err := bridgeMCP(args, bytes.NewReader(frame)); err == nil {
			t.Fatal("invalid bootstrap frame accepted")
		}
	}
}
