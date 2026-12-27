package backend

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func skillFixture(t *testing.T) (string, string) {
	t.Helper()
	home, project := t.TempDir(), t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("CLAUDE_CONFIG_DIR", filepath.Join(home, "custom"))
	t.Setenv("XDG_CONFIG_HOME", filepath.Join(home, "config"))
	write := func(path, body string) {
		t.Helper()
		if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(body), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write(filepath.Join(home, "custom", "skills", "review", skillFile), "User instructions")
	dir := filepath.Join(project, ".agents", "skills", "review")
	write(filepath.Join(dir, disabledSkillFile), "---\ndescription: >-\n  A folded\n  description\nallowed-tools: [Read, Write]\n---\n Body ")
	write(filepath.Join(dir, "nested", "notes"), "support")
	write(filepath.Join(dir, ".hidden"), "ignored")
	write(filepath.Join(project, ".github", "skills", "copy", skillFile), "---\nname: review\n---\nAlternate")
	write(filepath.Join(project, ".codex", "skills", ".internal", skillFile), "ignored")
	write(filepath.Join(project, "skills", "big", skillFile), strings.Repeat("x", maxSkillBytes+1))
	write(filepath.Join(project, ".omp", "skills", "preview", skillFile), strings.Repeat("x", maxSkillPreview-1)+"🌍")
	return project, dir
}

func TestSkillCatalogAndMutations(t *testing.T) {
	project, dir := skillFixture(t)
	b := &WorkspaceFileBackend{}
	call := func(cmd map[string]any) json.RawMessage {
		t.Helper()
		raw, _ := json.Marshal(cmd)
		request := transport.Request{Command: raw}
		if _, err := b.Handle(t.Context(), request, fixtureID); err == nil {
			t.Fatal("agent managed skills")
		}
		reply, err := b.Handle(t.Context(), request, "")
		if err != nil {
			t.Fatal(err)
		}
		return reply
	}
	load := func() []skillEntry {
		t.Helper()
		raw := call(map[string]any{"type": "loadSkills", "projects": [][]string{{"Fixture", project}}})
		var reply struct {
			Payload struct{ Catalog struct{ Skills []skillEntry } }
		}
		if err := json.Unmarshal(raw, &reply); err != nil {
			t.Fatal(err)
		}
		return reply.Payload.Catalog.Skills
	}
	entries := load()
	if len(entries) != 3 || entries[0].Scope != "user" || entries[0].Duplicates != 1 || len(entries[1].Body) != maxSkillPreview-1 {
		t.Fatal("scope, limits or duplicate counts differ")
	}
	review := entries[2]
	if !review.Enabled || len(review.Installs) != 2 || review.Installs[0].Enabled || review.Description != "A folded description" || review.Body != "Body" || review.SupportingFiles != 1 || review.AllowedTools == nil || *review.AllowedTools != "[Read, Write]" {
		t.Fatal("lost merged metadata")
	}
	toggle := func(enabled bool) {
		call(map[string]any{"type": "setSkillsEnabled", "dirs": []string{dir, dir}, "enabled": enabled})
	}
	toggle(true)
	if current := load()[2]; !current.Installs[0].Enabled || current.RowKey == review.RowKey {
		t.Fatal("enable did not update install and key")
	}
	if err := os.WriteFile(filepath.Join(dir, disabledSkillFile), []byte("stale"), 0600); err != nil {
		t.Fatal(err)
	}
	toggle(true)
	toggle(false)
	if current := load()[2]; current.Body != "Body" || current.RowKey != review.RowKey {
		t.Fatal("stale disabled file replaced live contents")
	}
}

func TestSkillCatalogMatchesRust(t *testing.T) {
	project, _ := skillFixture(t)
	goClient, rustClient := worktreeOracleClients(t)
	load := func(client *websocket.Conn) any {
		t.Helper()
		id := "00000000-0000-4000-8000-000000002211"
		cmd := map[string]any{"type": "loadSkills", "projects": [][]string{{"Fixture", project}}}
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": cmd}); err != nil {
			t.Fatal(err)
		}
		for {
			_, raw, err := client.ReadMessage()
			if err != nil {
				t.Fatal(err)
			}
			var msg map[string]any
			d := json.NewDecoder(bytes.NewReader(raw))
			d.UseNumber()
			if err := d.Decode(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["requestId"] == id && msg["type"] == "response" {
				outcome := msg["outcome"].(map[string]any)
				if outcome["status"] != "ok" {
					t.Fatal("skill catalog request failed")
				}
				return outcome
			}
		}
	}
	got, want := load(goClient), load(rustClient)
	if !reflect.DeepEqual(got, want) {
		brief := func(v any) string {
			raw, _ := json.Marshal(v)
			return strings.ReplaceAll(string(raw), strings.Repeat("x", maxSkillPreview-1), "<preview>")
		}
		t.Fatalf("Go %s\nRust %s", brief(got), brief(want))
	}
}
