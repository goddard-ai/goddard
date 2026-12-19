package providers

import (
	"bufio"
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

var cacheCases = []string{
	`[]`, `null`, `invalid`,
	`[{"id":"m","name":"Model"}]`,
	`[["m","Model"]]`,
	`[{"id":"m","name":"Model","sub_provider":"vendor","name_i18n":{"key":"k","args":{"n":"2"}},"reasoning_efforts":[{"id":"high","label":"High","label_i18n":{"key":"effort"}}]}]`,
	`[{"id":"m","name":"Model","name_i18n":["key"],"reasoning_efforts":[["hi","High"]]}]`,
	`[{"id":"m","name":"Model","future":1,"future":2}]`,
	`[{"id":"m","id":"n","name":"Model"}]`,
	`[{"id":"m"}]`, `[{"id":null,"name":"Model"}]`,
	`[{"id":"m","name":"Model","is_default":null}]`,
	`[{"id":"m","name":"Model","reasoning_efforts":null}]`,
	`[{"id":"m","name":"Model","reasoning_efforts":[{"id":"high"}]}]`,
	`[{"id":"m","name":"Model","name_i18n":{"key":"k","args":{"n":null}}}]`,
	`[{"id":"m","name":"Model","service_tiers":{}}]`,
}

func TestCachedModelsCompatibilityAndAtomicWrite(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "opencode.json")
	value := `[{"id":"m","name":"Model","sub_provider":"vendor","name_i18n":{"key":"k","args":{"n":"2"}}}]`
	if err := os.WriteFile(path, []byte(value), 0600); err != nil {
		t.Fatal(err)
	}
	models, ok := CachedModels(dir, "openCode2")
	if !ok || len(models) != 1 || models[0].SubProvider == nil || *models[0].SubProvider != "vendor" || models[0].NameI18n.Args["n"] != "2" || models[0].ReasoningEfforts == nil {
		t.Fatalf("legacy cache did not round-trip: %+v", models)
	}
	if err := WriteCachedModels(dir, "openCode", models); err != nil {
		t.Fatal(err)
	}
	read, ok := CachedModels(dir, "openCode")
	if !ok || !reflect.DeepEqual(models, read) {
		t.Fatalf("write/read: %+v", read)
	}
	if _, err := os.Stat(path + ".tmp"); !os.IsNotExist(err) {
		t.Fatalf("temporary cache still present: %v", err)
	}
	if err := WriteCachedModels(dir, "../escape", models); err == nil {
		t.Fatal("unknown provider accepted")
	}
	if err := os.WriteFile(filepath.Join(dir, "amp.json"), []byte(value), 0600); err != nil {
		t.Fatal(err)
	}
	if _, ok := CachedModels(dir, "amp"); ok {
		t.Fatal("cache used for non-discovering provider")
	}
	if err := os.WriteFile(path, []byte(`[{"id":"m","name":"Model","reasoning_efforts":null}]`), 0600); err != nil {
		t.Fatal(err)
	}
	if _, ok := CachedModels(dir, "openCode"); ok {
		t.Fatal("malformed cache accepted")
	}
}

// An optional oracle built against the Rust protocol types compares cache
// decoding and its serialized result, including serde defaults and errors.
// Build with mbx build -p waku-protocol --example model_cache_oracle.
// The compatibility script sets GODDARD_COMPAT_MODEL_ORACLE.
func TestCachedModelsAgainstRustSerde(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_MODEL_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_MODEL_ORACLE to the Rust model oracle")
	}
	// Include the exact bytes published by the Go cache writer.
	dir := t.TempDir()
	if err := WriteCachedModels(dir, "codex", codexCacheFixture()); err != nil {
		t.Fatal(err)
	}
	published, err := os.ReadFile(filepath.Join(dir, "codex.json"))
	if err != nil {
		t.Fatal(err)
	}
	cases := append([]string{string(published)}, cacheCases...)
	cmd := exec.CommandContext(t.Context(), binary)
	cmd.Stdin = strings.NewReader(strings.Join(cases, "\n") + "\n")
	output, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	scanner := bufio.NewScanner(bytes.NewReader(output))
	for i, data := range cases {
		if !scanner.Scan() {
			t.Fatalf("missing Rust result %d: %v", i, scanner.Err())
		}
		if err := os.WriteFile(filepath.Join(dir, "codex.json"), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
		models, ok := CachedModels(dir, "codex")
		var goValue any
		if ok {
			encoded, err := json.Marshal(models)
			if err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(encoded, &goValue); err != nil {
				t.Fatal(err)
			}
		}
		var rustValue any
		if err := json.Unmarshal(scanner.Bytes(), &rustValue); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(goValue, rustValue) {
			t.Errorf("case %d %s: Go %v, Rust %v", i, data, goValue, rustValue)
		}
	}
	if scanner.Scan() || scanner.Err() != nil {
		t.Fatal("unexpected Rust oracle output")
	}
}

func codexCacheFixture() []Model {
	model := newModel("gpt-5.6-sol", "GPT-5.6-Sol")
	model.IsDefault = true
	model.ReasoningEfforts = []ModelOption{
		{ID: "low", Label: "Low", LabelI18n: &Translation{Key: "model_option.low"}},
		{ID: "high", Label: "High", LabelI18n: &Translation{Key: "model_option.high"}},
	}
	model.DefaultReasoningEffort = stringPtr("high")
	return []Model{model}
}

func TestCodexModelCacheLifecycle(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "model-cache")
	assertAbsent := func() {
		t.Helper()
		if got, ok := CachedModels(dir, "codex"); ok || got != nil {
			t.Fatalf("unexpected cache: %+v", got)
		}
	}
	assertAbsent()
	want := codexCacheFixture()
	if err := WriteCachedModels(dir, "codex", want); err != nil {
		t.Fatal(err)
	}
	if got, ok := CachedModels(dir, "codex"); !ok || !reflect.DeepEqual(got, want) {
		t.Fatalf("cache round trip: %+v", got)
	}
	if err := WriteCachedModels(dir, "codex", []Model{}); err != nil {
		t.Fatal(err)
	}
	assertAbsent()
	if err := os.WriteFile(filepath.Join(dir, "codex.json"), []byte("not json"), 0600); err != nil {
		t.Fatal(err)
	}
	assertAbsent()
}
