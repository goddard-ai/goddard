package storage

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func equalSettingsJSON(t *testing.T, got, want []byte) {
	t.Helper()
	var a, b any
	if json.Unmarshal(got, &a) != nil || json.Unmarshal(want, &b) != nil || !reflect.DeepEqual(a, b) {
		t.Fatalf("settings mismatch\ngot: %s\nwant: %s", got, want)
	}
}

func TestPartialSettingsCodecMatchesRustDefaults(t *testing.T) {
	codec := PartialDaemonSettingsCodec{Development: true}
	for _, tc := range []struct {
		name string
		doc  []byte
	}{
		{"empty", []byte(`{}`)}, {"default", codec.DefaultDocument()},
	} {
		want, err := os.ReadFile(filepath.Join("testdata", "rust-settings-"+tc.name+".json"))
		if err != nil {
			t.Fatal(err)
		}
		got, changed, err := codec.Decode(tc.doc)
		if err != nil || changed {
			t.Fatalf("%s: %v %v", tc.name, changed, err)
		}
		equalSettingsJSON(t, got, want)
	}
	release := PartialDaemonSettingsCodec{}
	normalized, _, err := release.Decode([]byte(`{}`))
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(normalized, &fields) != nil {
		t.Fatal("invalid release settings")
	}
	for _, field := range daemonSettingsExperiments {
		if string(fields[field]) != "false" {
			t.Fatalf("%s did not default off", field)
		}
	}
}

func TestPartialSettingsCodecPreservesUnknownAndRejectsUnsupported(t *testing.T) {
	codec := PartialDaemonSettingsCodec{Development: true}
	raw := []byte(`{"qa_branch":"feature","disabled_providers":["openCode2","codex"],"provider_binary_overrides":{"openCode2":"/custom"},"auto_prompts":[],"employee_chat_search_days":0,"future_setting":{"kept":true},"project_map_enabled":true,"theme":"legacy"}`)
	got, changed, err := codec.Decode(raw)
	if err != nil || !changed {
		t.Fatalf("decode: %v %v", changed, err)
	}
	var fields map[string]json.RawMessage
	if json.Unmarshal(got, &fields) != nil {
		t.Fatal("invalid result")
	}
	if string(fields["disabled_providers"]) != `["openCode","codex"]` || string(fields["provider_binary_overrides"]) != `{"openCode":"/custom"}` || string(fields["auto_prompts"]) != `[]` || string(fields["employee_chat_search_days"]) != "0" || len(fields["future_setting"]) == 0 || fields["theme"] != nil || fields["project_map_enabled"] != nil {
		t.Fatal("settings were not normalized as expected")
	}
	for _, data := range []string{`{"provider_binary_overrides":{"openCode":"a","openCode2":"b"}}`, `{"inference":{"typeSafe":{"apiKey":"fixture"}}}`} {
		if _, _, err = codec.Decode([]byte(data)); !errors.Is(err, ErrSettingsUnsupported) {
			t.Fatalf("unsupported document: %v", err)
		}
	}
	for _, data := range []string{`null`, `{"keep_awake":null}`, `{"employee_chat_search_days":-1}`, `{"disabled_providers":["future-provider"]}`, `{"qa_branch":false}`, `{"qa_branch":"a","qa_branch":"b"}`, `{"future":"\ud800"}`} {
		if _, _, err = codec.Decode([]byte(data)); err == nil || errors.Is(err, ErrSettingsUnsupported) {
			t.Fatalf("invalid input accepted or unsupported: %v", err)
		}
	}
}

func TestUnsupportedSettingsNeverQuarantineOrReplace(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	unsupported := []byte(`{"inference":{"typeSafe":{"apiKey":"synthetic-input"}}}`)
	if err := os.WriteFile(path, unsupported, 0600); err != nil {
		t.Fatal(err)
	}
	codec := PartialDaemonSettingsCodec{Development: true}
	if _, err := OpenSettingsStore(path, nil, codec.DefaultDocument(), codec); !errors.Is(err, ErrSettingsUnsupported) {
		t.Fatalf("open error: %v", err)
	}
	if after, err := os.ReadFile(path); err != nil || string(after) != string(unsupported) {
		t.Fatal("unsupported current settings changed")
	}
	matches, _ := filepath.Glob(filepath.Join(root, "settings.json.corrupt-*"))
	if len(matches) != 0 {
		t.Fatal("unsupported settings quarantined")
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	legacy := filepath.Join(root, "legacy.json")
	if err := os.WriteFile(legacy, unsupported, 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := OpenSettingsStore(path, []string{legacy}, codec.DefaultDocument(), codec); !errors.Is(err, ErrSettingsUnsupported) {
		t.Fatalf("legacy open error: %v", err)
	}
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("unsupported legacy settings replaced")
	}
	store, err := OpenSettingsStore(path, nil, codec.DefaultDocument(), codec)
	if err != nil {
		t.Fatal(err)
	}
	if err = store.Replace(unsupported); !errors.Is(err, ErrSettingsUnsupported) {
		t.Fatalf("replace error: %v", err)
	}
	if _, err = os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("unsupported replacement wrote settings")
	}
}

func TestDaemonSettingsMigrationAndReopen(t *testing.T) {
	codec := PartialDaemonSettingsCodec{Development: true}
	defaults, err := os.ReadFile(filepath.Join("testdata", "rust-settings-default.json"))
	if err != nil {
		t.Fatal(err)
	}
	var rust map[string]json.RawMessage
	if err := json.Unmarshal(defaults, &rust); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name, initial            string
		legacy, corrupt, rewrite bool
		want                     map[string]string
	}{
		{name: "combined", rewrite: true, initial: `{"theme":"dark","analytics_enabled":false,"computer_use_enabled":true,"project_map_enabled":false,"boss_rotation_enabled":false,"future":42}`, want: map[string]string{"computer_use_enabled": "true", "future": "42"}},
		{name: "debug checkout", legacy: true, initial: `{"theme":"dark","disabled_providers":["claude"]}`, want: map[string]string{"disabled_providers": `["claude"]`}},
		{name: "missing prompts", initial: `{"computer_use_enabled":true}`, want: map[string]string{"auto_prompts": string(rust["auto_prompts"])}},
		{name: "empty prompts", initial: `{"auto_prompts":[]}`, want: map[string]string{"auto_prompts": "[]"}},
		{name: "corrupt", corrupt: true, initial: `{ definitely not json`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			root := t.TempDir()
			path := filepath.Join(root, "home", "settings.json")
			source := path
			var legacy []string
			if tc.legacy {
				source = filepath.Join(root, "checkout", "temp", "settings.json")
				legacy = []string{source}
			}
			if err := os.MkdirAll(filepath.Dir(source), 0700); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(source, []byte(tc.initial), 0600); err != nil {
				t.Fatal(err)
			}
			store, err := OpenSettingsStore(path, legacy, codec.DefaultDocument(), codec)
			if err != nil {
				t.Fatal(err)
			}
			snapshot := store.Get()
			var fields map[string]json.RawMessage
			if err := json.Unmarshal(snapshot, &fields); err != nil {
				t.Fatal(err)
			}
			for key, want := range tc.want {
				equalSettingsJSON(t, fields[key], []byte(want))
			}
			for _, key := range []string{"theme", "analytics_enabled", "project_map_enabled", "boss_rotation_enabled"} {
				if _, ok := fields[key]; ok {
					t.Fatalf("kept desktop field %s", key)
				}
			}
			checkDisk := func() {
				t.Helper()
				data, err := os.ReadFile(path)
				if err != nil {
					t.Fatal(err)
				}
				equalSettingsJSON(t, data, snapshot)
			}
			if tc.legacy || tc.corrupt || tc.rewrite {
				checkDisk()
			}
			if tc.corrupt {
				equalSettingsJSON(t, snapshot, defaults)
				backups, err := filepath.Glob(path + ".corrupt-*")
				if err != nil || len(backups) != 1 {
					t.Fatalf("expected one quarantined document: %v", err)
				}
				if data, err := os.ReadFile(backups[0]); err != nil || string(data) != tc.initial {
					t.Fatal("lost original corrupt bytes")
				}
			}
			if err := store.Replace(snapshot); err != nil {
				t.Fatal(err)
			}
			checkDisk()
			reopened, err := OpenSettingsStore(path, nil, codec.DefaultDocument(), codec)
			if err != nil {
				t.Fatal(err)
			}
			equalSettingsJSON(t, reopened.Get(), snapshot)
			if tc.legacy {
				if data, err := os.ReadFile(source); err != nil || string(data) != tc.initial {
					t.Fatal("legacy source changed")
				}
			}
		})
	}
}
