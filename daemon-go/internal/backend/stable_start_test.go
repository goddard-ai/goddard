package backend

import (
	"encoding/json"
	"testing"
)

func TestStableStartRejectsUnsupportedOrMalformedWireOptions(t *testing.T) {
	for _, tc := range []struct {
		raw   string
		valid bool
	}{
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false}}`, true},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"model":"m","reasoningEffort":"high"}}`, true},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask"}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":true}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"readOwnTranscript":true}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"providerCursor":{"provider":"devin"}}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","computerUseEnabled":false,"model":1}}`, false},
		{`{"type":"start","options":{"provider":"devin","binary":"","cwd":"/tmp","mode":"ask","mode":"ask","computerUseEnabled":false}}`, false},
	} {
		_, err := parseStableStart(json.RawMessage(tc.raw))
		if (err == nil) != tc.valid {
			t.Fatalf("%s: %v", tc.raw, err)
		}
	}
}
