package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestDecodeSessionSaveInputValidatesEntireEnvelope(t *testing.T) {
	raw := `{"type":"saveTaskState","projects":[{"id":"00000000000040008000000000000001","name":"p","path":"/p","bookmark":[0,255]}],"liveSessionIds":["00000000000040008000000000000002"],"sessions":[{"id":"00000000000040008000000000000002","project_id":"00000000000040008000000000000001","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2}],"sessionTails":[{"sessionId":"00000000000040008000000000000002","messagesFrom":1,"transcriptBlocksFrom":2,"prefixSignature":18446744073709551615}]}`
	decoded, err := DecodeSessionSaveInput(json.RawMessage(raw))
	if err != nil {
		t.Fatal(err)
	}
	if len(decoded.Projects) != 1 || decoded.Projects[0].ID != "00000000-0000-4000-8000-000000000001" || len(decoded.Sessions) != 1 || decoded.LiveSessionIDs[0] != "00000000-0000-4000-8000-000000000002" || decoded.Tails[0].PrefixSignature != ^uint64(0) {
		t.Fatalf("decoded: %+v", decoded)
	}
	for name, bad := range map[string]string{
		"missing live ids": strings.Replace(raw, `"liveSessionIds":["00000000000040008000000000000002"],`, "", 1),
		"null sessions":    strings.Replace(raw, `"sessions":[{`, `"sessions":null,"ignored":[{`, 1),
		"duplicate type":   strings.Replace(raw, `"type":"saveTaskState"`, `"type":"saveTaskState","type":"saveTaskState"`, 1),
		"bad bookmark":     strings.Replace(raw, `"bookmark":[0,255]`, `"bookmark":[0,256]`, 1),
		"bad session":      strings.Replace(raw, `"status":"idle"`, `"status":null`, 1),
		"bad tail count":   strings.Replace(raw, `"messagesFrom":1`, `"messagesFrom":4294967296`, 1),
		"null tails":       strings.Replace(raw, `"sessionTails":[{`, `"sessionTails":null,"ignored":[{`, 1),
	} {
		if _, err := DecodeSessionSaveInput(json.RawMessage(bad)); err == nil {
			t.Errorf("accepted %s", name)
		}
	}
}
