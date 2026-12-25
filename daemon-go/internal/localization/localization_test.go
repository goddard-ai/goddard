package localization

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"testing"
)

func TestCatalogMatchesSharedSource(t *testing.T) {
	source, err := os.ReadFile("../../../locales/app.yml")
	if err != nil {
		t.Fatal(err)
	}
	var generated struct {
		SourceSHA256 string `json:"sourceSHA256"`
	}
	if err := json.Unmarshal(catalogJSON, &generated); err != nil {
		t.Fatal(err)
	}
	digest := sha256.Sum256(source)
	if generated.SourceSHA256 != hex.EncodeToString(digest[:]) {
		t.Fatal("shared locale changed; run go generate ./internal/localization")
	}
}

func TestRenderWireTranslation(t *testing.T) {
	if got := Render("background.stop_named", map[string]string{"name": "shell"}); got != "Stop shell" {
		t.Fatalf("rendered translation: %q", got)
	}
	// Rust replaces arguments in key order, even when a value itself contains
	// another placeholder; missing keys render as their wire key.
	if got := Render("unknown.%{a}.%{b}", map[string]string{"b": "done", "a": "%{b}"}); got != "unknown.done.done" {
		t.Fatalf("rendered unknown key: %q", got)
	}
}
