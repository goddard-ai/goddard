//go:build darwin || linux

package main

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
)

// The host runs the pinned Go binary as a child, without a daemon listener.
func TestMain(m *testing.M) {
	if len(os.Args) > 1 && os.Args[1] == "--provider-bridge" {
		main()
		return
	}
	os.Exit(m.Run())
}

func TestCandidateClaudeACP(t *testing.T) { testNativeACP(t, "claude") }

// Exercise the shipping ACP adapter with the runtime crate's deterministic
// peer. No installed CLI, user profile, or service credentials are needed.
func TestCandidateResumeACP(t *testing.T) {
	for _, tc := range []struct{ provider, field string }{
		{"devin", "sessionId"}, {"cursor", "sessionId"}, {"antigravity", "conversationId"},
	} {
		t.Run(tc.provider, func(t *testing.T) {
			testACPWithCursor(t, tc.provider, "ask", false, map[string]string{"provider": tc.provider, tc.field: "original"})
		})
	}
}

func TestCandidateResumeMCP(t *testing.T) {
	for _, provider := range []string{"devin", "cursor"} {
		t.Run(provider, func(t *testing.T) {
			testACPWithCursor(t, provider, "ask", true, map[string]string{"provider": provider, "sessionId": "original"})
		})
	}
}

func TestCandidateDevinACP(t *testing.T) {
	t.Run("manual", func(t *testing.T) { testACP(t, "devin", "ask", false) })
	t.Run("readonly", func(t *testing.T) { testACP(t, "devin", "ask", true) })
}

func TestCandidateGrokACP(t *testing.T) {
	t.Run("manual", func(t *testing.T) { testACP(t, "grok", "ask", false) })
	t.Run("readonly", func(t *testing.T) { testACP(t, "grok", "ask", true) })
}

func TestCandidateCursorBranch(t *testing.T) {
	testACPWithCursor(t, "cursor", "ask", false, map[string]string{"provider": "cursor", "sessionId": "", "forkContext": `[{"role":"user","content":"héllo"}]`})
}

func TestCandidateCursorACP(t *testing.T) {
	t.Run("manual", func(t *testing.T) { testACP(t, "cursor", "ask", false) })
	t.Run("readonly", func(t *testing.T) { testACP(t, "cursor", "ask", true) })
}

func TestCandidateKimiACP(t *testing.T) {
	t.Run("manual", func(t *testing.T) { testACP(t, "kimi", "ask", false) })
	t.Run("readonly", func(t *testing.T) { testACP(t, "kimi", "ask", true) })
}

func TestCandidateGooseACP(t *testing.T) {
	t.Run("manual", func(t *testing.T) { testACP(t, "goose", "ask", false) })
	t.Run("readonly", func(t *testing.T) { testACP(t, "goose", "ask", true) })
}

func TestCandidateAntigravityACP(t *testing.T) { testNativeACP(t, "antigravity") }
func TestCandidateDroidACP(t *testing.T)       { testNativeACP(t, "droid") }
func TestCandidateMuseACP(t *testing.T) {
	for _, mode := range []string{"ask", "auto", "autoAcceptEdits", "fullAccess"} {
		t.Run(mode, func(t *testing.T) { testACP(t, "muse", mode, false) })
	}
}
func TestCandidateDeepSeekACP(t *testing.T) {
	for _, mode := range []string{"ask", "auto", "autoAcceptEdits", "fullAccess"} {
		t.Run(mode, func(t *testing.T) { testACP(t, "deepSeek", mode, false) })
	}
}
func TestCandidateCopilotACP(t *testing.T) {
	for _, mode := range []string{"ask", "fullAccess", "autoAcceptEdits", "auto"} {
		t.Run(mode, func(t *testing.T) { testACP(t, "copilot", mode, false) })
	}
}
func TestCandidatePiACP(t *testing.T) {
	for _, provider := range []string{"pi", "ohMyPi"} {
		t.Run(provider, func(t *testing.T) { testACP(t, provider, "fullAccess", false) })
		t.Run(provider+"/resume", func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "saved session.jsonl")
			if err := os.WriteFile(path, []byte(`{"type":"session","id":"pi-fixture"}`), 0600); err != nil {
				t.Fatal(err)
			}
			testACPWithCursor(t, provider, "fullAccess", false, map[string]string{"provider": provider, "sessionId": "pi-fixture", "sessionFile": path})
		})
	}
}

func TestCandidateAmpACP(t *testing.T) {
	t.Run("fresh", func(t *testing.T) { testACP(t, "amp", "fullAccess", false) })
	t.Run("resume", func(t *testing.T) {
		testACPWithCursor(t, "amp", "fullAccess", false, map[string]string{"provider": "amp", "threadId": "T-fixture", "forkContext": `[{"role":"user","content":"café"}]`})
	})
}
func TestCandidateFxACP(t *testing.T) { testNativeACP(t, "fx") }

func testNativeACP(t *testing.T, provider string) {
	for _, mode := range []string{"autoAcceptEdits", "auto", "fullAccess"} {
		t.Run(mode, func(t *testing.T) { testACP(t, provider, mode, false) })
	}
	t.Run("manual", func(t *testing.T) { testACP(t, provider, "ask", false) })
	t.Run("readonly", func(t *testing.T) { testACP(t, provider, "ask", true) })
}

func testACP(t *testing.T, provider, mode string, readonly bool) {
	testACPWithCursor(t, provider, mode, readonly, nil)
}

func testACPWithCursor(t *testing.T, provider, mode string, readonly bool, savedCursor map[string]string) {
	host := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if host == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the Rust runtime host")
	}
	root, home, repo := t.TempDir(), t.TempDir(), t.TempDir()
	if savedCursor["sessionId"] == "original" || savedCursor["conversationId"] == "original" {
		if err := os.WriteFile(filepath.Join(repo, "restore"), nil, 0600); err != nil {
			t.Fatal(err)
		}
	}
	if provider == "devin" && !readonly {
		if err := os.WriteFile(filepath.Join(repo, "advertise-compact"), nil, 0600); err != nil {
			t.Fatal(err)
		}
	}
	pi := provider == "pi" || provider == "ohMyPi"
	model := "model-a"
	if pi {
		model = "vendor/model-a"
	}
	executable := provider
	if provider == "openCode" {
		executable = "opencode"
		model = "vendor/model-a"
		registerOpenCodeFixture(t, home, repo, mode)
		if mode == "auto" {
			savedCursor = map[string]string{"provider": "openCode", "sessionId": "ses_resume"}
		}
	}
	if provider == "deepSeek" {
		executable = "dsh"
		model = "vendor/model-a"
	}
	if provider == "ohMyPi" {
		executable = "omp"
	}
	if provider == "cursor" {
		executable = "cursor-agent"
	}
	if provider == "antigravity" {
		executable = "agy"
	}
	binary := filepath.Join(home, executable)
	raw, err := os.ReadFile("../../../crates/waku-runtime-devin/src/fixture.py")
	if err != nil {
		t.Fatal(err)
	}
	if provider == "claude" || provider == "amp" || pi || provider == "copilot" || provider == "deepSeek" || provider == "openCode" || provider == "muse" {
		bridge, err := os.Executable()
		if err != nil {
			t.Fatal(err)
		}
		t.Setenv("WAKU_RUNTIME_GO_BRIDGE", bridge)
		fixture := provider
		if pi {
			fixture = "pi"
		}
		if provider == "openCode" {
			raw = []byte("#!/bin/sh\nexit 1\n")
		} else {
			raw, err = os.ReadFile("testdata/" + fixture + ".py")
		}
		if err != nil {
			t.Fatal(err)
		}
	}
	if provider == "deepSeek" || provider == "muse" {
		raw = bytes.ReplaceAll(raw, []byte("EXPECTED_MODE"), []byte(mode))
	}
	if pi && savedCursor != nil {
		raw = bytes.Replace(raw, []byte(`"get_state","set_model"`), []byte(`"get_state","switch_session","set_model"`), 1)
	}
	if provider == "amp" && savedCursor != nil {
		raw = bytes.Replace(raw, []byte(`["--execute"`), []byte(`["threads","continue","T-fixture","--execute"`), 1)
	}
	if provider == "claude" {
		t.Setenv("CLAUDE_CONFIG_DIR", filepath.Join(home, ".claude"))
		native := map[string]string{"ask": "default", "autoAcceptEdits": "acceptEdits", "auto": "auto", "fullAccess": "bypassPermissions"}[mode]
		raw = bytes.Replace(raw, []byte("EXPECTED_MODE"), []byte(native), 1)
		if mode == "auto" {
			raw = bytes.ReplaceAll(raw, []byte("model-a"), []byte("model-a[1m]"))
			raw = bytes.Replace(raw, []byte(`session = arg("--session-id")`), []byte(`session = arg("--resume")
assert session == "41111111-0000-4000-8000-000000000001" and "--session-id" not in sys.argv`), 1)
		}
		if mode == "fullAccess" {
			raw = bytes.ReplaceAll(raw, []byte("model-b"), []byte("model-b[1m]"))
		}
		if readonly {
			raw = bytes.Replace(raw, []byte("fixture command"), []byte("goddard-agent read task"), 1)
		}
	}
	effortID := "thought_level"
	if provider == "droid" {
		effortID = "reasoning_effort"
		expected := map[string]string{"ask": "Normal", "autoAcceptEdits": "auto-low", "auto": "auto-medium", "fullAccess": "auto-high"}[mode]
		raw = bytes.Replace(raw, []byte(`read_text() == "Normal"`), []byte(`read_text() == "`+expected+`"`), 1)
	} else if provider != "grok" {
		raw = bytes.Replace(raw, []byte("pending = None"), []byte("assert sys.argv[1:] == ['acp']\npending = None"), 1)
	}
	if provider == "goose" && !readonly {
		// Let the initial dispatch wait expire so the scheduler has to recover
		// the recorded uncertain receipt while the turn is still open.
		raw = bytes.Replace(raw, []byte("prompt_count += 1"), []byte(`if "Delayed review" in str(request["params"]["prompt"]):
            import time
            time.sleep(1)
        prompt_count += 1`), 1)
	}
	if provider == "kimi" {
		t.Setenv("KIMI_CODE_HOME", filepath.Join(home, ".kimi-code"))
		effortID = "thinking"
	}
	if provider == "cursor" {
		effortID = "effort"
		if savedCursor["forkContext"] != "" {
			raw = bytes.Replace(raw, []byte("prompt_count += 1"), []byte(`text = request["params"]["prompt"][0]["text"]
        if prompt_count == 0 and "Delayed review" not in text:
            history = '[{"role":"user","content":"héllo"}]'
            assert text.startswith(f"GODDARD_CURSOR_BRANCH_CONTEXT_V1 {len(history.encode())}\n{history}\nGODDARD_CURSOR_BRANCH_INSTRUCTIONS_V1\n")
            assert text.endswith("GODDARD_CURSOR_CURRENT_PROMPT_V1 8\napproval")
        else:
            assert "GODDARD_CURSOR_BRANCH_CONTEXT_V1" not in text
        prompt_count += 1`), 1)
		}
	}
	nextModel := "model-b"
	if provider == "fx" {
		nextModel = "vendor/model-b"
		if mode != "ask" {
			raw = bytes.Replace(raw, []byte(`read_text() == "ask"`), []byte(`read_text() == "code"`), 1)
		}
	}
	if provider == "antigravity" {
		expected := map[string]string{"ask": "default", "autoAcceptEdits": "accept-edits", "auto": "auto", "fullAccess": "default"}[mode]
		raw = bytes.Replace(raw, []byte(`read_text() == "default"`), []byte(`read_text() == "`+expected+`"`), 1)
	}
	helper := ""
	named := (provider == "claude" || provider == "copilot" || provider == "openCode") && mode == "auto" || pi && savedCursor == nil
	if named && provider != "ohMyPi" {
		if err := os.WriteFile(filepath.Join(repo, "named"), nil, 0600); err != nil {
			t.Fatal(err)
		}
	}
	bridgeMCP := (provider == "deepSeek" || provider == "openCode") && (mode == "ask" || mode == "auto")
	if mode == "ask" || named || bridgeMCP {
		doc := map[string]any{"subagents_enabled": named,
			"provider_route_classes":  map[string]any{provider: map[string]any{"easy": map[string]string{"model": "fixture-fast", "effort": "low"}}},
			"boss_experiment_enabled": !readonly, "provider_binary_overrides": map[string]string{provider: binary}}
		if bridgeMCP {
			doc["integrations_enabled"] = true
			servers := []map[string]any{{"id": "remote", "providers": []string{provider}, "transport": "http", "url": "https://example.invalid", "headers": map[string]string{"Authorization": "upstream-only"}}}
			if provider == "deepSeek" {
				servers = append(servers, map[string]any{"id": "probe", "providers": []string{provider}, "transport": "stdio", "command": "/mock/command", "args": []string{"two words"}, "env": map[string]string{"PARAM": "value"}})
			}
			doc["mcp_servers"] = servers
		}
		if provider == "copilot" {
			doc["integrations_enabled"] = true
			doc["mcp_servers"] = []map[string]any{
				{"id": "local", "providers": []string{"copilot"}, "transport": "stdio", "command": "fixture-mcp", "args": []string{"serve"}, "env": map[string]string{"FIXTURE_VALUE": "local-only"}},
				{"id": "remote", "providers": []string{"copilot"}, "transport": "http", "url": "https://example.invalid", "headers": map[string]string{"Authorization": "upstream-only"}},
				{"id": "other", "providers": []string{"claude"}, "transport": "stdio", "command": "other"},
			}
			if err := os.WriteFile(filepath.Join(repo, "mcp"), nil, 0600); err != nil {
				t.Fatal(err)
			}
		}
		if readonly {
			switch provider {
			case "devin", "cursor", "droid", "fx", "grok", "kimi", "goose":
				doc["integrations_enabled"] = true
				doc["mcp_servers"] = []map[string]any{
					{"id": "remote", "providers": []string{provider}, "transport": "http", "url": "https://example.invalid", "headers": map[string]string{"Authorization": "upstream-only"}},
					{"id": "probe", "providers": []string{provider}, "transport": "stdio", "command": "/fixture/mcp", "args": []string{"--serve"}, "env": map[string]string{"FIXTURE_TOOL": "stdio-only"}},
					{"id": "empty", "providers": []string{provider}, "transport": "stdio", "command": "/fixture/empty"},
					{"id": "other", "providers": []string{"codex"}, "transport": "stdio", "command": "/fixture/other"},
				}
				if provider == "cursor" || provider == "devin" || provider == "goose" {
					if err := os.WriteFile(filepath.Join(repo, "http-mcp-capable"), nil, 0600); err != nil {
						t.Fatal(err)
					}
				}
				if err := os.WriteFile(filepath.Join(repo, "expect-stdio-mcp"), nil, 0600); err != nil {
					t.Fatal(err)
				}
			}
		}
		settings, err := json.Marshal(doc)
		if err != nil {
			t.Fatal(err)
		}
		if err := os.Mkdir(filepath.Join(home, ".goddard"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(home, ".goddard", "settings.json"), settings, 0600); err != nil {
			t.Fatal(err)
		}
	}
	if readonly {
		helper = os.Getenv("GODDARD_AGENT_CLI_BINARY")
		if helper != "" {
			// Runtime credentials are published after host admission. Check the
			// child environment on spawn and the private descriptor on each turn.
			raw = bytes.Replace(raw, []byte(`assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)`), []byte(`keys = {k for k in os.environ if k.startswith(("GODDARD_", "WAKU_"))}
assert keys == {"GODDARD_RUNTIME_INGRESS", "GODDARD_TASK_ID"}
assert Path(os.environ["PATH"].split(os.pathsep)[0], "goddard-agent").is_file()`), 1)
			raw = bytes.Replace(raw, []byte("prompt_count += 1"), []byte(`assert Path(os.environ["GODDARD_RUNTIME_INGRESS"]).is_file()
        prompt_count += 1`), 1)
		}
		raw = bytes.Replace(raw, []byte(`"title": "controlled tool"`), []byte(`"title": "controlled tool", "kind":"execute", "rawInput":{"command":"goddard-agent read task"}`), 1)
	}
	if err = os.WriteFile(binary, raw, 0700); err != nil {
		t.Fatal(err)
	}
	runtimeRoot := filepath.Join(root, "host")
	for key, value := range map[string]string{
		"HOME": home, "SHELL": "/bin/sh", "GODDARD_DEV_DATA_DIR": root, "GODDARD_DAEMON_TOKEN": "isolated-acp", "WAKU_RUNTIME_HOST_BIN": host,
		"WAKU_STABLE_RUNTIME_ROOT": runtimeRoot, "WAKU_RUNTIME_" + strings.ToUpper(provider) + "_BINARY": binary, "GODDARD_AGENT_CLI_BINARY": helper, "GODDARD_TEST_BOSS_AGENT_HELPER": "",
	} {
		t.Setenv(key, value)
	}
	if (provider == "goose" || provider == "antigravity" || provider == "cursor") && readonly {
		// Exercise normal PATH discovery as well as the explicit host override.
		if err := os.Unsetenv("WAKU_RUNTIME_" + strings.ToUpper(provider) + "_BINARY"); err != nil {
			t.Fatal(err)
		}
		t.Setenv("PATH", home+":"+os.Getenv("PATH"))
	}
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	startOwnedRuntimeHost(t, ctx, host, runtimeRoot)
	ws, stop := connectCandidate(t, ctx)
	defer stop()
	const project = "40000000-0000-4000-8000-000000000001"
	const task = "40000000-0000-4000-8000-000000000002"
	runtime := "40000000-0000-4000-8000-000000000003"
	sequence := 10
	var permission string
	var finished, uncertain int
	automaticApproval := readonly || (mode == "fullAccess" && provider != "claude" && provider != "copilot" && provider != "muse")
	var providerError string
	var tokens, window int
	var startedRead, failedRead, titled, compacted bool
	var settlement struct {
		Success bool
		Summary string
	}
	steering := provider != "fx" && provider != "droid"
	var accepted []string
	warnings := 0
	read := func() string {
		t.Helper()
		var msg struct {
			Type, RequestID string
			Outcome         struct {
				Status  string
				Payload struct {
					Type                     string
					SupportsUserInputActions bool
					SupportsSteer            bool
				}
				Error struct{ Message string }
			}
			Event struct {
				Kind    string
				Payload json.RawMessage
			}
		}
		if err := ws.ReadJSON(&msg); err != nil {
			t.Fatal(err)
		}
		if msg.Type == "response" {
			if msg.Outcome.Status != "ok" {
				t.Fatalf("request %d: %s", sequence, msg.Outcome.Error.Message)
			}
			if (msg.Outcome.Payload.Type == "started" || msg.Outcome.Payload.Type == "sessionRuntime") && msg.Outcome.Payload.SupportsUserInputActions != (provider == "muse") {
				t.Fatalf("input action capability on %s: %+v", provider, msg.Outcome.Payload)
			}
			if (msg.Outcome.Payload.Type == "started" || msg.Outcome.Payload.Type == "sessionRuntime") && msg.Outcome.Payload.SupportsSteer != steering {
				t.Fatalf("steer capability on %s: %+v", provider, msg.Outcome.Payload)
			}
			return msg.RequestID
		}
		if bytes.Contains(msg.Event.Payload, []byte("historical ACP message")) {
			t.Fatal("restored history leaked into the current turn")
		}
		if bytes.Contains(msg.Event.Payload, []byte("fixture preamble")) {
			t.Fatal("Fx startup notice leaked into transcript")
		}
		switch msg.Event.Kind {
		case "localizedError":
			if bytes.Contains(msg.Event.Payload, []byte("errors.subagents_unsupported_provider")) {
				if !bytes.Contains(msg.Event.Payload, []byte(`"provider":"Oh My Pi"`)) {
					t.Fatal("wrong provider in warning")
				}
				warnings++
			}
		case "steerAccepted":
			var event struct{ Message, SubmissionID string }
			if err := json.Unmarshal(msg.Event.Payload, &event); err != nil || event.SubmissionID == "" {
				t.Fatalf("missing steer submission: %s", msg.Event.Payload)
			}
			accepted = append(accepted, event.Message)
		case "autoTitleUpdated":
			if string(msg.Event.Payload) == `"Claude fixture title"` {
				titled = true
			}
		case "richActivity":
			var item struct {
				Kind, Title, Output string
				Source              string `json:"source_id"`
				Complete, Failed    bool
			}
			if err := json.Unmarshal(msg.Event.Payload, &item); err != nil {
				t.Fatal(err)
			}
			if item.Complete && !item.Failed && strings.HasPrefix(item.Source, "compaction:ses_") && item.Title == "Compacted context" {
				compacted = true
			}
			if item.Kind == "fileRead" && item.Title == "Read" && item.Source == "read-fixture" {
				if !item.Complete {
					startedRead = true
				} else if startedRead && item.Failed && item.Output == "fixture missing" {
					failedRead = true
				}
			}
		case "usageUpdated":
			var usage struct{ ContextTokens, ContextWindow *int }
			if err := json.Unmarshal(msg.Event.Payload, &usage); err != nil {
				t.Fatal(err)
			}
			if usage.ContextTokens != nil {
				tokens = *usage.ContextTokens
			}
			if usage.ContextWindow != nil {
				window = *usage.ContextWindow
			}
		case "permission", "userInputRequested":
			if automaticApproval && msg.Event.Kind == "permission" {
				t.Fatal("automatic request reached client")
			}
			var card struct{ RequestID string }
			if err := json.Unmarshal(msg.Event.Payload, &card); err != nil || card.RequestID == "" {
				t.Fatalf("invalid %s request: %v", msg.Event.Kind, err)
			}
			if provider == "cursor" && msg.Event.Kind == "userInputRequested" {
				var input struct {
					Questions []struct {
						ID          string
						MultiSelect bool
						Options     []struct{ Label string }
					}
				}
				if json.Unmarshal(msg.Event.Payload, &input) != nil || len(input.Questions) != 3 || input.Questions[0].ID != "label" || !input.Questions[1].MultiSelect || len(input.Questions[2].Options) != 1 || input.Questions[2].Options[0].Label != "OK" {
					t.Fatalf("unexpected Cursor questions: %s", msg.Event.Payload)
				}
			}
			permission = card.RequestID
		case "error":
			var detail string
			if json.Unmarshal(msg.Event.Payload, &detail) == nil {
				if detail == "runtime answer acceptance is uncertain" {
					uncertain++
				} else {
					providerError = detail
				}
			}
		case "turnFinished":
			if err := json.Unmarshal(msg.Event.Payload, &settlement); err != nil {
				t.Fatal(err)
			}
			finished++
		}
		return ""
	}
	send := func(cmd map[string]any) {
		t.Helper()
		sequence++
		id := fmt.Sprintf("40000000-0000-4000-8000-%012d", sequence)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": runtime, "command": cmd}); err != nil {
			t.Fatal(err)
		}
		for read() != id {
		}
	}
	if provider == "copilot" && mode == "ask" {
		raw, err := os.ReadFile(filepath.Join(home, ".goddard", "settings.json"))
		var settings map[string]any
		if err != nil || json.Unmarshal(raw, &settings) != nil {
			t.Fatal("missing fixture settings")
		}
		checkFile := func(enabled bool) {
			t.Helper()
			data, err := os.ReadFile(filepath.Join(home, ".copilot", "mcp-config.json"))
			if err != nil || bytes.Contains(data, []byte("goddard_local")) != enabled || bytes.Contains(data, []byte("goddard_remote")) != enabled || bytes.Contains(data, []byte("upstream-only")) {
				t.Fatal("Copilot file did not track daemon integration settings")
			}
		}
		checkFile(true)
		for _, enabled := range []bool{false, true} {
			settings["integrations_enabled"] = enabled
			send(map[string]any{"type": "updateSettings", "settings": settings})
			checkFile(enabled)
		}
	}
	var windowChoice, serviceTier, preset any
	if provider == "copilot" {
		windowChoice = "long_context"
	}
	if provider == "openCode" || provider == "copilot" || provider == "deepSeek" {
		preset = "code review"
	}
	if provider == "muse" && mode == "auto" {
		savedCursor = map[string]string{"provider": "muse", "sessionId": "muse-session", "viewCursor": "old"}
	}
	if (provider == "copilot" || provider == "deepSeek") && mode == "auto" {
		savedCursor = map[string]string{"provider": provider, "sessionId": "40000000-0000-4000-8000-000000000777"}
	}
	if provider == "amp" && savedCursor != nil {
		serviceTier = "fast"
	}
	if provider == "claude" && mode == "auto" {
		windowChoice = "1m"
		savedCursor = map[string]string{"provider": "claude", "sessionId": "41111111-0000-4000-8000-000000000001"}
	}
	send(map[string]any{"type": "saveTaskState", "liveSessionIds": []string{}, "projects": []map[string]any{{"id": project, "name": "Devin", "path": repo}}, "sessions": []map[string]any{{
		"id": task, "project_id": project, "title": "ACP", "agent_preset": preset, "provider_cursor": savedCursor, "service_tier": serviceTier, "context_window": windowChoice, "provider": provider, "model": model, "runtime_mode": mode, "status": "idle", "created_at": 1, "updated_at": 2,
		"messages": []map[string]any{{"id": "40000000-0000-4000-8000-000000000004", "role": "user", "content": "Fixture", "created_at": 2, "streaming": false}}, "turns": []any{}, "transcript_blocks": []any{},
	}}})
	send(map[string]any{"type": "upsertAutomation", "input": map[string]any{
		"name": "ACP review", "prompt": "Review", "projectPath": repo, "workspace": "existing",
		"sessionId": task, "provider": provider, "enabled": false,
	}})
	// Effective runtime configuration changes leave the saved user selection intact.
	start := map[string]any{"type": "start", "options": map[string]any{"provider": provider, "binary": binary, "cwd": repo, "mode": mode, "computerUseEnabled": false, "model": model, "agentPreset": preset, "providerCursor": savedCursor, "serviceTier": serviceTier, "contextWindow": windowChoice}}
	if provider == "openCode" && mode == "auto" {
		start["options"].(map[string]any)["provider"] = "openCode2"
	}
	send(start)
	if readonly && (provider == "cursor" || provider == "devin" || provider == "grok") {
		path := filepath.Join(home, "."+provider, "mcp.json")
		if provider == "devin" {
			path = filepath.Join(home, ".config/devin/mcp_config.json")
		}
		if provider == "grok" {
			path = filepath.Join(home, ".grok/config.toml")
		}
		data, err := os.ReadFile(path)
		if err != nil || bytes.Contains(data, []byte("goddard_remote")) != (provider == "grok") || bytes.Contains(data, []byte("upstream-only")) || bytes.Contains(data, []byte("goddard_probe")) {
			t.Fatalf("incorrect %s fallback config: %v", provider, err)
		}
		if provider != "grok" {
			cache, err := os.ReadFile(filepath.Join(root, "integration-http-capable-providers.json"))
			if err != nil || !bytes.Contains(cache, []byte(provider)) {
				t.Fatalf("missing %s negotiated capability: %v", provider, err)
			}
		}
	}
	if provider == "muse" {
		send(map[string]any{"type": "attachSession"})
	}
	if provider == "copilot" || provider == "deepSeek" || provider == "openCode" || provider == "muse" {
		nextModel := "model-b"
		if provider == "openCode" {
			nextModel = "vendor/model-b"
		}
		for i, prompt := range []string{"first", "second", "failure"} {
			permission = ""
			if i == 1 {
				send(map[string]any{"type": "applyOptions", "options": map[string]any{"mode": mode, "model": nextModel, "reasoningEffort": "high"}})
			}
			send(map[string]any{"type": "prompt", "prompt": prompt, "runtimeMode": mode, "turnId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 100+i), "messageId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 200+i)})
			autoApproveShell := provider == "openCode" && mode == "fullAccess" || provider == "deepSeek" && (mode == "fullAccess" || mode == "autoAcceptEdits")
			if i == 1 || (i == 0 && !autoApproveShell) {
				for permission == "" {
					if finished > i {
						t.Fatal("provider bypassed the user decision")
					}
					read()
				}
				if i == 1 {
					send(map[string]any{"type": "steer", "prompt": "bridge note"})
					for len(accepted) == 0 && finished == i {
						read()
					}
					if finished != i || len(accepted) != 1 || accepted[0] != "bridge note" {
						t.Fatalf("steer lost pending question: %v, finished=%d", accepted, finished)
					}
				}
				if i == 0 {
					send(map[string]any{"type": "respond", "requestId": permission, "optionId": "allow"})
				} else if provider == "muse" && mode == "auto" {
					send(map[string]any{"type": "clarifyUserInput", "requestId": permission, "content": strings.Repeat("é", 501)})
				} else if provider == "muse" && mode == "autoAcceptEdits" {
					send(map[string]any{"type": "cancelUserInput", "requestId": permission})
				} else {
					send(map[string]any{"type": "respondUserInput", "requestId": permission, "answers": []any{map[string]any{"questionId": "answer", "answers": []string{"fixture"}}}})
				}
			}
			for finished <= i {
				read()
			}
			if i < 2 && (!settlement.Success || tokens != 42 || ((provider == "copilot" || provider == "muse") && window != 128000) || (providerError != "" && !strings.HasPrefix(providerError, "runtime prompt uncertain:"))) {
				t.Fatalf("provider turn: %+v %s", settlement, providerError)
			}
		}
		if settlement.Success || providerError != "fixture quota exhausted" {
			t.Fatalf("missing provider error: %q", providerError)
		}
		if provider == "openCode" {
			for i := 0; i < 2; i++ {
				providerError = ""
				send(map[string]any{"type": "compact"})
				for finished < 4+i {
					read()
				}
				if i == 0 && (!compacted || !settlement.Success) || i == 1 && (settlement.Success || providerError != "fixture compaction rejected") {
					t.Fatalf("compaction %d: card=%v settlement=%+v error=%s", i, compacted, settlement, providerError)
				}
			}
		}
		if provider == "muse" {
			db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?mode=ro&_busy_timeout=500")
			if err != nil {
				t.Fatal(err)
			}
			defer db.Close()
			var cursor string
			if err := db.QueryRowContext(ctx, `SELECT json_extract(data, '$.provider_cursor.viewCursor') FROM session_details WHERE session_id=?`, task).Scan(&cursor); err != nil || cursor != "latest" {
				t.Fatalf("Muse view cursor %q: %v", cursor, err)
			}
		}
		return
	}
	if provider == "amp" || pi {
		for i, prompt := range []string{"first", "second", "failure"} {
			if pi && i == 1 {
				send(map[string]any{"type": "applyOptions", "options": map[string]any{"mode": mode, "model": "vendor/model-b", "reasoningEffort": "high"}})
			}
			send(map[string]any{"type": "prompt", "prompt": prompt, "runtimeMode": mode, "turnId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 100+i), "messageId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 200+i)})
			if i == 0 {
				for !startedRead && finished == 0 {
					read()
				}
				if !startedRead || finished != 0 {
					t.Fatal("provider did not pause mid-turn")
				}
				send(map[string]any{"type": "steer", "prompt": "bridge note"})
			}
			for finished <= i {
				read()
			}
			if i == 0 && (len(accepted) != 1 || accepted[0] != "bridge note") {
				t.Fatalf("missing steer before turn settlement: %v", accepted)
			}
			if i < 2 && (!settlement.Success || tokens != 42 || !failedRead) {
				t.Fatalf("provider stopped before settlement: %+v %d %v %s", settlement, tokens, failedRead, providerError)
			}
			if pi && i == 1 && window != 128000 {
				t.Fatalf("missing new model context window: %d", window)
			}
			tokens, failedRead, startedRead = 0, false, false
		}
		if settlement.Success || providerError != "fixture quota exhausted" {
			t.Fatalf("missing provider failure: %+v %q", settlement, providerError)
		}
		send(map[string]any{"type": "compact"})
		for finished < 4 {
			read()
		}
		wantWarnings := 0
		if provider == "ohMyPi" && named {
			wantWarnings = 1
		}
		if warnings != wantWarnings {
			t.Fatalf("unexpected named agent warning count %d", warnings)
		}
		if !settlement.Success {
			t.Fatalf("builtin compaction failed: %+v", settlement)
		}
		return
	}
	for i, text := range []string{"approval", "input"} {
		permission = ""
		cmd := map[string]any{"prompt": text, "turnId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 100+i), "messageId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 200+i)}
		if i == 0 {
			cmd["type"], cmd["runtimeMode"] = "prompt", mode
		} else {
			opts := map[string]any{"mode": mode, "model": nextModel, "reasoningEffort": "high"}
			if provider == "claude" {
				delete(opts, "reasoningEffort")
				if mode == "fullAccess" {
					opts["contextWindow"] = "1m"
				} else if mode == "auto" {
					opts["contextWindow"] = "200k"
				}
			}
			send(map[string]any{"type": "applyOptions", "options": opts})
			cmd["type"] = "promptWithConfiguration"
			cmd["configuration"] = map[string]any{"provider": provider, "options": opts}
		}
		send(cmd)
		if i == 0 && automaticApproval {
			for finished == 0 {
				read()
			}
			continue
		}
		for permission == "" {
			if finished > i {
				t.Fatalf("turn ended before %s", text)
			}
			read()
		}
		if i == 0 {
			if steering {
				for index, note := range []string{"early steer", "late steer"} {
					send(map[string]any{"type": "steer", "prompt": note})
					for len(accepted) <= index && finished == 0 {
						read()
					}
					if finished != 0 || accepted[index] != note {
						t.Fatalf("steer settled pending approval: %v, finished=%d", accepted, finished)
					}
				}
			}
			send(map[string]any{"type": "respond", "requestId": permission, "optionId": "allow"})
		} else if readonly {
			original := permission
			permission = ""
			if err := ws.Close(); err != nil {
				t.Fatal(err)
			}
			stop()
			ws, stop = connectCandidate(t, ctx)
			defer stop()
			runtime = "40000000-0000-4000-8000-000000000005"
			send(start)
			for permission == "" {
				read()
			}
			if permission != original {
				t.Fatal("ACP input request changed after daemon restart")
			}
			send(map[string]any{"type": "cancelUserInput", "requestId": permission})
		} else {
			answers := []any{map[string]any{"questionId": "label", "answers": []string{"fixture"}}}
			if provider == "claude" {
				answers[0] = map[string]any{"questionId": "Label?", "answers": []string{"fixture"}}
			}
			if provider == "grok" {
				answers = append(answers, map[string]any{"questionId": "notes", "answers": []string{"custom"}})
			}
			if provider == "cursor" {
				answers = append(answers, map[string]any{"questionId": "targets", "answers": []string{"two", "one"}})
			}
			send(map[string]any{"type": "respondUserInput", "requestId": permission, "answers": answers})
		}
		for finished <= i {
			read()
		}
		if i == 0 && steering && (!settlement.Success || finished != 1 || len(accepted) != 2) {
			t.Fatalf("steer settlement: %+v, %v, finished=%d", settlement, accepted, finished)
		}
	}
	if provider != "claude" {
		db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?mode=ro&_busy_timeout=500")
		if err != nil {
			t.Fatal(err)
		}
		defer db.Close()
		field := "sessionId"
		if provider == "antigravity" {
			field = "conversationId"
		}
		var id string
		if err := db.QueryRowContext(ctx, `SELECT json_extract(data, ?) FROM session_details WHERE session_id=?`, "$.provider_cursor."+field, task).Scan(&id); err != nil || id != "original" {
			t.Fatalf("saved ACP session %q: %v", id, err)
		}
	}
	if provider == "claude" && !titled {
		t.Fatal("missing Claude native title")
	}
	if provider == "claude" && !failedRead {
		t.Fatal("missing Claude tool start or failure")
	}
	if provider == "claude" && (tokens != 127 || window != 200000) {
		t.Fatalf("Claude context usage = %d/%d", tokens, window)
	}
	if uncertain != 2 {
		t.Fatalf("got %d answer uncertainty events, want 2", uncertain)
	}
	prompts, err := os.ReadFile(filepath.Join(repo, "prompts"))
	if err != nil || string(prompts) != "2\n" {
		t.Fatalf("prompt count: %q %v", prompts, err)
	}
	writes, err := os.ReadFile(filepath.Join(repo, "config-writes"))
	if err != nil {
		t.Fatal(err)
	}
	want := map[string]string{"model": nextModel, effortID: "high"}
	if provider == "claude" {
		delete(want, effortID)
		if mode == "fullAccess" {
			want["model"] += "[1m]"
		}
	}
	if provider == "fx" {
		want["provider"] = "gateway"
	}
	if provider == "antigravity" {
		want = map[string]string{"model": "model-b-high"}
	}
	for _, line := range bytes.Split(bytes.TrimSpace(writes), []byte("\n")) {
		var update struct{ ConfigID, Value string }
		if json.Unmarshal(line, &update) != nil || update.Value == "" || want[update.ConfigID] != update.Value {
			t.Fatalf("unexpected config write %s", line)
		}
		delete(want, update.ConfigID)
	}
	if len(want) != 0 {
		t.Fatalf("missing config writes %v", want)
	}
	var answer struct {
		Action  string
		Content map[string]string
	}
	raw, err = os.ReadFile(filepath.Join(repo, "input-answer"))
	if provider == "claude" {
		var decision struct {
			Behavior     string
			UpdatedInput struct{ Answers map[string]string }
		}
		if err != nil || json.Unmarshal(raw, &decision) != nil || (readonly && decision.Behavior != "deny") || (!readonly && (decision.Behavior != "allow" || decision.UpdatedInput.Answers["Label?"] != "fixture")) {
			t.Fatalf("Claude input: %s %v", raw, err)
		}
	} else if provider == "grok" {
		var native map[string]any
		if err != nil || json.Unmarshal(raw, &native) != nil {
			t.Fatalf("Grok response: %v", err)
		}
		got, _ := json.Marshal(native)
		want := `{"annotations":{"Choose":{"preview":"Run fixture"},"Notes":{"notes":"custom"}},"answers":{"Choose":["fixture"],"Notes":["Other"]},"outcome":"accepted"}`
		if readonly {
			want = `{"outcome":"cancelled"}`
		}
		if string(got) != want {
			t.Fatalf("Grok answer: %s", got)
		}
	} else if provider == "cursor" {
		var native struct{ Answers map[string]any }
		if err != nil || json.Unmarshal(raw, &native) != nil || native.Answers == nil {
			t.Fatalf("invalid Cursor response: %s %v", raw, err)
		}
		got, _ := json.Marshal(native.Answers)
		want := `{"label":"fixture","ready":"","targets":["two","one"]}`
		if readonly {
			want = "{}"
		}
		if string(got) != want {
			t.Fatalf("Cursor answers: %s", got)
		}
	} else if err != nil || json.Unmarshal(raw, &answer) != nil || (readonly && answer.Action != "cancel") || (!readonly && (answer.Action != "accept" || answer.Content["label"] != "fixture")) {
		t.Fatalf("ACP answer: %s %v", raw, err)
	}
	if (provider == "kimi" || provider == "grok" || provider == "claude") && !readonly {
		send(map[string]any{"type": "prompt", "prompt": "silent-failure", "runtimeMode": mode,
			"turnId": "40000000-0000-4000-8000-000000000102", "messageId": "40000000-0000-4000-8000-000000000202"})
		for finished < 3 {
			read()
		}
		wantFailure := "fixture quota exhausted"
		if provider == "grok" {
			wantFailure = "Grok stopped: rate_limit"
		}
		if settlement.Success || settlement.Summary != "" || providerError != wantFailure {
			t.Fatalf("expected the current native failure, got %+v %q", settlement, providerError)
		}
	}
	if (provider == "devin" || provider == "claude") && !readonly {
		expected := finished + 1
		send(map[string]any{"type": "compact"})
		for finished < expected {
			read()
		}
		if !settlement.Success {
			t.Fatalf("%s compaction: %+v", provider, settlement)
		}
	}
	if mode == "ask" && !readonly {
		send(map[string]any{"type": "boss", "operation": map[string]any{
			"type": "open", "provider": "codex", "model": "fixture", "mode": "ask",
		}})
		send(map[string]any{"type": "boss", "operation": map[string]any{
			"type": "summon", "jobTitle": "ACP review", "project": repo,
			"provider": provider, "model": "model-a", "workGoal": "actor", "purpose": "building", "prompt": "Delayed review",
			"newOutcome": map[string]string{"outcome": "Verify ACP dispatch"},
		}})
		db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=500")
		if err != nil {
			t.Fatal(err)
		}
		defer db.Close()
		ticker := time.NewTicker(50 * time.Millisecond)
		defer ticker.Stop()
		for {
			data, _, err := boss.ReadSnapshot(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			var roster struct {
				Employees []struct{ State, SessionID string }
			}
			if err := json.Unmarshal(data, &roster); err != nil {
				t.Fatal(err)
			}
			if len(roster.Employees) == 1 && roster.Employees[0].State == "working" {
				count, err := os.ReadFile(filepath.Join(repo, "prompts"))
				if err != nil || string(count) != "1\n" {
					t.Fatalf("employee prompt count: %q, %v", count, err)
				}
				send(map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": roster.Employees[0].SessionID, "action": map[string]string{"type": "stop"}}})
				break
			}
			select {
			case <-ctx.Done():
				t.Fatalf("employee dispatch not confirmed: %+v", roster.Employees)
			case <-ticker.C:
			}
		}
	}
	if readonly {
		send(map[string]any{"type": "upsertAutomation", "input": map[string]any{
			"name": "Local review", "projectPath": repo, "provider": provider, "model": "model-a",
			"workspace": "local", "enabled": true, "webhook": true, "prompt": "approval",
		}})
		path := filepath.Join(root, "automations.json")
		var doc struct {
			Automations []struct{ ID, Name string }
			Runs        []struct{ Status, Error, SessionID string }
		}
		refresh := func() {
			t.Helper()
			raw, err := os.ReadFile(path)
			if err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(raw, &doc); err != nil {
				t.Fatal(err)
			}
		}
		refresh()
		var id string
		for _, a := range doc.Automations {
			if a.Name == "Local review" {
				id = a.ID
			}
		}
		send(map[string]any{"type": "runAutomationNow", "automationId": id})
		ticker := time.NewTicker(50 * time.Millisecond)
		defer ticker.Stop()
		for {
			refresh()
			if len(doc.Runs) == 1 {
				run := doc.Runs[0]
				if run.Status == "completed" && run.SessionID != "" && run.SessionID != task {
					break
				}
				if run.Error != "" {
					t.Fatalf("automation failed: %s", run.Error)
				}
			}
			select {
			case <-ctx.Done():
				t.Fatalf("automation did not finish: %+v", doc.Runs)
			case <-ticker.C:
			}
		}
	}
}
