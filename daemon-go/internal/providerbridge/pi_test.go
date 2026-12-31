package providerbridge

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestPiChunkIntegrity(t *testing.T) {
	frame := func(index int, data string) object {
		return object{"type": "rpc_chunk", "chunkId": "x", "count": float64(2), "index": float64(index), "byteLength": float64(2), "data": data}
	}
	for _, invalid := range []object{
		frame(0, "ew=="), frame(1, "bad!"), frame(1, "e30="), {"type": "agent_end"},
		{"type": "rpc_chunk", "chunkId": "other", "index": float64(1), "count": float64(2), "byteLength": float64(2), "data": "fQ=="},
	} {
		var a piChunks
		if msg, err := a.accept(frame(0, "ew==")); msg != nil || err != nil {
			t.Fatal("premature dispatch")
		}
		if _, err := a.accept(invalid); err == nil {
			t.Fatal("accepted invalid chunk sequence")
		}
	}
}

func TestPiSettleAndCancellation(t *testing.T) {
	for _, omp := range []bool{false, true} {
		var out, child bytes.Buffer
		c := streamSession{session: "s", prompt: "turn", pi: &piSession{omp: omp, started: true, request: "id"}, out: json.NewEncoder(&out), child: json.NewEncoder(&child)}
		if err := c.piMessage(object{"type": "extension_ui_request", "method": "select", "id": "selection"}); err != nil {
			t.Fatal(err)
		}
		if err := c.host(object{"method": "session/cancel", "params": object{"sessionId": "s"}}); err != nil {
			t.Fatal(err)
		}
		if !bytes.Contains(child.Bytes(), []byte(`"cancelled":true`)) || !bytes.Contains(child.Bytes(), []byte(`"type":"abort"`)) {
			t.Fatal(child.String())
		}
		terminal, intermediate := "agent_settled", "agent_end"
		if omp {
			terminal, intermediate = intermediate, terminal
		}
		for _, m := range []object{{"type": intermediate}, {"type": terminal, "isTerminal": false}} {
			if err := c.piMessage(m); err != nil || out.Len() != 0 {
				t.Fatal("intermediate event settled turn")
			}
		}
		if err := c.piMessage(object{"type": terminal}); err != nil || !bytes.Contains(out.Bytes(), []byte(`"stopReason":"cancelled"`)) {
			t.Fatal(out.String())
		}
	}
}

func TestPiResumeChecksBothFileAndSwitchedState(t *testing.T) {
	path := filepath.Join(t.TempDir(), "session.jsonl")
	if err := os.WriteFile(path, []byte(`{"type":"session","id":"native"}`), 0600); err != nil {
		t.Fatal(err)
	}
	if !piSessionMatches(path, "native") || piSessionMatches(path, "other") {
		t.Fatal("session header mismatch")
	}
	for _, response := range []object{
		{"sessionId": "other", "sessionFile": path},
		{"sessionId": "native", "sessionFile": path + "-other"},
		{"sessionId": "native", "sessionFile": path, "cancelled": true},
	} {
		c := streamSession{pi: &piSession{open: "open", resumeID: "native", path: path, request: "request", command: "get_state"}}
		if err := c.piMessage(object{"type": "response", "success": true, "id": "request", "data": response}); err == nil {
			t.Fatal("accepted a mismatched or cancelled session switch")
		}
	}
}
