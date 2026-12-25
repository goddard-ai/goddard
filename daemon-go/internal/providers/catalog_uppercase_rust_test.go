package providers

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"unicode"
)

func TestCatalogUppercaseMatchesRustUnicode(t *testing.T) {
	oracle := os.Getenv("GODDARD_CATALOG_ORACLE")
	if oracle == "" {
		t.Skip("set GODDARD_CATALOG_ORACLE to the Rust waku-drivers test binary")
	}
	dir := t.TempDir()
	request := filepath.Join(dir, "request.json")
	output := filepath.Join(dir, "result.json")
	input, err := json.Marshal(map[string]string{"provider": "unicode", "output": output})
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(request, input, 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.CommandContext(t.Context(), oracle, "--exact", "model_catalog::tests::go_catalog_discovery_oracle")
	cmd.Env = append(os.Environ(), "GODDARD_GO_CATALOG_ORACLE_REQUEST="+request)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("Rust oracle: %v: %s", err, out)
	}
	data, err := os.ReadFile(output)
	if err != nil {
		t.Fatal(err)
	}
	var rust map[string]string
	if err := json.Unmarshal(data, &rust); err != nil {
		t.Fatal(err)
	}
	if len(rust) != len(rustCatalogUppercase) {
		t.Fatalf("Unicode mapping count differs: Go %d Rust %d; run go generate ./internal/providers", len(rustCatalogUppercase), len(rust))
	}
	for r := rune(0); r <= unicode.MaxRune; r++ {
		if r >= 0xd800 && r <= 0xdfff {
			continue
		}
		want, exists := rust[string(r)]
		if !exists {
			want = string(r)
		}
		got, exists := rustCatalogUppercase[r]
		if !exists {
			got = string(r)
		}
		if got != want {
			t.Fatalf("Unicode uppercase U+%04X: Go %q Rust %q; run go generate ./internal/providers", r, got, want)
		}
	}
}
