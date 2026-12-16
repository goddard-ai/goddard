package storage

import "testing"

func TestStoredMetadataUsesExactFieldsAndRejectsDuplicates(t *testing.T) {
	for _, raw := range []string{`{"generation":1,"generation":2,"revision":1}`, `{"Generation":1,"revision":1}`} {
		if decodeActivation(raw) != nil {
			t.Errorf("activation accepted %s", raw)
		}
	}
	if decodeActivation(`{"generation":1,"revision":2,"future":1,"future":2}`) == nil {
		t.Fatal("duplicate unknown field rejected")
	}
	if decodePlanning(`{"planFile":"p","idea":"i","label":{"key":"k","key":"other"}}`) != nil {
		t.Fatal("duplicate translation key accepted")
	}
	base := SessionColumns{ID: "id", ProjectID: "project", Provider: "codex", Status: "idle"}
	for _, raw := range []string{
		`{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"auto"}},"auto_route":true,"auto_route":false}`,
		`{"type":"configuration","configuration":{"Provider":"claude","options":{"mode":"auto"}},"auto_route":true}`,
		`{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"auto","mode":"ask"}},"auto_route":true}`,
		`{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"auto"}},"auto_route":true,"route_decision":{"target":{"provider":"codex","provider":"claude"},"reason":"x"}}`,
	} {
		base.TaskConfiguration = &raw
		projection, err := ProjectSession(base)
		if err != nil || projection["provider"] != "codex" {
			t.Errorf("bad edit applied: %s %+v %v", raw, projection, err)
		}
	}
}

func TestStoredJSONRejectsUnpairedSurrogates(t *testing.T) {
	for _, raw := range []string{`{"planFile":"p","idea":"\ud800","label":{"key":"k"}}`, `{"planFile":"p","idea":"\udc00","label":{"key":"k"}}`} {
		if decodePlanning(raw) != nil {
			t.Errorf("accepted %s", raw)
		}
	}
	if decodePlanning(`{"planFile":"p","idea":"\ud83d\ude00","label":{"key":"k"}}`) == nil {
		t.Fatal("valid surrogate pair rejected")
	}
	if decodeActivation(`{"generation":1,"revision":2,"unused":"\ud800"}`) == nil {
		t.Fatal("unknown field should be ignored")
	}
}
