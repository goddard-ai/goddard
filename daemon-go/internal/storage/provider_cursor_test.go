package storage

import (
	"encoding/json"
	"testing"
)

func TestProviderCursorVariantsAndInvalidData(t *testing.T) {
	for _, tc := range []struct{ raw, provider, key string }{
		{`{"provider":"antigravity","conversationId":"x"}`, "antigravity", "conversationId"},
		{`{"provider":"amp","threadId":"x","forkContext":"c"}`, "amp", "threadId"},
		{`{"provider":"codex","threadId":"x"}`, "codex", "threadId"},
		{`{"provider":"claude","sessionId":"x","resumeAt":"m"}`, "claude", "sessionId"},
		{`{"provider":"cursor","sessionId":"x","forkContext":"c"}`, "cursor", "sessionId"},
		{`{"provider":"devin","sessionId":"x"}`, "devin", "sessionId"},
		{`{"provider":"droid","sessionId":"x"}`, "droid", "sessionId"},
		{`{"provider":"openCode2","sessionId":"x","directory":"/p"}`, "openCode", "sessionId"},
		{`{"provider":"muse","sessionId":"x","viewCursor":"v"}`, "muse", "sessionId"},
		{`{"provider":"ohMyPi","sessionId":"x","sessionFile":"/f"}`, "ohMyPi", "sessionId"},
		{`{"provider":"pi","sessionId":"x","sessionFile":"/f"}`, "pi", "sessionId"},
		{`{"provider":"deepSeek","sessionId":"x"}`, "deepSeek", "sessionId"},
	} {
		value, ok := decodeProviderCursor([]byte(tc.raw))
		if !ok || value["provider"] != tc.provider || value[tc.key] != "x" {
			t.Errorf("%s: %+v %v", tc.raw, value, ok)
		}
	}
	for _, raw := range []string{`{"provider":"codex","threadId":null}`, `{"provider":"codex","threadId":"a","threadId":"b"}`, `{"provider":"codex","ThreadId":"a"}`, `{"provider":"future","sessionId":"x"}`} {
		if _, ok := decodeProviderCursor([]byte(raw)); ok {
			t.Errorf("accepted %s", raw)
		}
	}
	for _, raw := range []string{`null`, `[{"provider":"codex","cursor":{"provider":"codex","threadId":"x"},"boundary":{"messages":-1,"blocks":0}}]`} {
		_, err := normalizeProviderCursors(map[string]json.RawMessage{"suspended_provider_sessions": json.RawMessage(raw)})
		if err == nil {
			t.Errorf("accepted suspended %s", raw)
		}
	}
}
