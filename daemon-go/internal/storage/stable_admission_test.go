package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestStableLaunchPolicyAndUnsupportedFeatures(t *testing.T) {
	for _, tc := range []struct{ mode, approval, sandbox string }{
		{"ask", "untrusted", "read-only"}, {"autoAcceptEdits", "on-request", "workspace-write"}, {"fullAccess", "never", "danger-full-access"},
	} {
		session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"` + tc.mode + `"`)}
		launch, err := stableLaunchPayload(StableAdmissionOptions{Provider: "codex", Mode: tc.mode, CWD: "/tmp/project", Binary: "/tmp/codex"}, session, SessionColumns{Provider: "codex"})
		if err != nil || !strings.Contains(string(launch), `"approvalPolicy":"`+tc.approval+`"`) || !strings.Contains(string(launch), `"sandbox":"`+tc.sandbox+`"`) {
			t.Fatalf("launch %s: %s %v", tc.mode, launch, err)
		}
	}
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`)}
	base := StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: "/tmp/project"}
	if _, err := stableLaunchPayload(base, session, SessionColumns{Provider: "devin"}); err != nil {
		t.Fatal(err)
	}
	base.Agent = true
	if _, err := stableLaunchPayload(base, session, SessionColumns{Provider: "devin"}); err == nil {
		t.Fatal("unqualified agent ingress accepted")
	}
	base.Agent = false
	session["provider_cursor"] = json.RawMessage(`{"kind":"legacy"}`)
	if _, err := stableLaunchPayload(base, session, SessionColumns{Provider: "devin"}); err == nil {
		t.Fatal("legacy provider resume accepted")
	}
}

func TestStableLaunchRequiresRequestedConfigurationToMatchSavedTask(t *testing.T) {
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`)}
	model, other := "model-a", "model-b"
	opts := StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: "/tmp", Model: &model, ValidateConfiguration: true}
	columns := SessionColumns{Provider: "devin", Model: &model}
	if _, err := stableLaunchPayload(opts, session, columns); err != nil {
		t.Fatal(err)
	}
	columns.Model = &other
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("start silently replaced the requested model with the saved model")
	}
}

func TestPersistentCodexLaunchUsesDurableCursor(t *testing.T) {
	cursor := json.RawMessage(`{"provider":"codex","threadId":"durable"}`)
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "provider_cursor": cursor}
	opts := StableAdmissionOptions{Provider: "codex", Mode: "ask", CWD: "/tmp/project", Binary: "/tmp/codex", PersistentCodex: true, ResumeCursor: cursor}
	columns := SessionColumns{Provider: "codex"}
	launch, err := stableLaunchPayload(opts, session, columns)
	if err != nil || !strings.Contains(string(launch), `"persistent":true`) || !strings.Contains(string(launch), `"resumeThreadId":"durable"`) {
		t.Fatalf("persistent launch = %s, err %v", launch, err)
	}
	opts.ResumeCursor = json.RawMessage(`{"provider":"codex","threadId":"different"}`)
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("client cursor overrode the durable thread identity")
	}
	opts.ResumeCursor, opts.PersistentCodex = nil, false
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("resume attempted with an adapter that lacks persistent threads")
	}
}

func TestLaunchIgnoresOnlyValidForeignProviderCursors(t *testing.T) {
	old := json.RawMessage(`{"provider":"claude","sessionId":"previous"}`)
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "provider_cursor": old}
	opts := StableAdmissionOptions{Provider: "codex", PersistentCodex: true, Mode: "ask", CWD: "/tmp/project", Binary: "/tmp/codex", ResumeCursor: old}
	columns := SessionColumns{Provider: "codex"}
	launch, err := stableLaunchPayload(opts, session, columns)
	if err != nil || strings.Contains(string(launch), "resumeThreadId") || string(session["provider_cursor"]) != string(old) {
		t.Fatalf("foreign cursor launch %s: %v", launch, err)
	}
	opts.ResumeCursor = json.RawMessage(`{"provider":"codex","threadId":"substituted"}`)
	if _, err = stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("client supplied a thread without matching durable state")
	}
	session["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"durable","THREADID":"ignored"}`)
	opts.ResumeCursor = old
	launch, err = stableLaunchPayload(opts, session, columns)
	if err != nil || !strings.Contains(string(launch), `"resumeThreadId":"durable"`) {
		t.Fatalf("lost durable thread %s: %v", launch, err)
	}
	for _, invalid := range []string{`{"provider":"claude"}`, `{"provider":"codex","threadId":"other","threadId":"durable"}`, `{"provider":"unknown","sessionId":"x"}`} {
		opts.ResumeCursor = json.RawMessage(invalid)
		if _, err = stableLaunchPayload(opts, session, columns); err == nil {
			t.Errorf("accepted malformed cursor %s", invalid)
		}
	}
}

func TestNativeACPLaunchPermissionsSurviveReattachment(t *testing.T) {
	row := StableLink{RuntimeSessionID: "40000000-0000-4000-8000-000000000001"}
	for _, provider := range []string{"fx", "droid", "antigravity", "claude"} {
		for _, mode := range []string{"ask", "autoAcceptEdits", "auto", "fullAccess"} {
			key, native := "runtimeMode", mode
			if provider == "droid" {
				key = "accessMode"
				native = map[string]string{"ask": "normal", "autoAcceptEdits": "auto-low", "auto": "auto-medium", "fullAccess": "auto-high"}[mode]
			}
			opts := StableAdmissionOptions{Provider: provider, Mode: mode, Binary: "/bin/" + provider, CWD: "/tmp/project"}
			launch, err := stableLaunchPayload(opts, map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"` + mode + `"`)}, SessionColumns{Provider: provider})
			if err != nil || !strings.Contains(string(launch), `"`+key+`":"`+native+`"`) {
				t.Fatalf("launch %s: %s %v", mode, launch, err)
			}
			inventory := json.RawMessage(`{"sessions":[{"session":{"sessionId":"` + row.RuntimeSessionID + `"},"launch":` + string(launch) + `}]}`)
			for _, desired := range []string{"ask", "autoAcceptEdits", "auto", "fullAccess"} {
				if err := validateStableLaunch(inventory, row, provider, desired, false); (err == nil) != (mode == desired) {
					t.Fatalf("mode %s reattached as %s: %v", mode, desired, err)
				}
			}
		}
	}
}

func TestStableLaunchClaudeContextWindow(t *testing.T) {
	model, long, standard, invalid := "opus", "1m", "200k", "2m"
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "context_window": json.RawMessage(`"1m"`)}
	opts := StableAdmissionOptions{Provider: "claude", Mode: "ask", CWD: "/tmp", Binary: "/tmp/claude", Model: &model, ContextWindow: &long, ValidateConfiguration: true}
	columns := SessionColumns{Provider: "claude", Model: &model}
	if _, err := stableLaunchPayload(opts, session, columns); err != nil {
		t.Fatal(err)
	}
	wire := nativeStableModel("claude", &model, &long)
	if model != "opus" || *wire != "opus[1m]" || *nativeStableModel("claude", wire, &long) != *wire {
		t.Fatalf("catalog %q, wire %q", model, *wire)
	}
	opts.ContextWindow = &standard
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("accepted mismatched window")
	}
	if ValidStableWindow("claude", nil, &long) || ValidStableWindow("claude", &model, &invalid) || ValidStableWindow("devin", &model, &long) {
		t.Fatal("accepted unsupported context selection")
	}
}

func TestStableLaunchClaudeResumeOwnership(t *testing.T) {
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`)}
	opts := StableAdmissionOptions{Provider: "claude", Mode: "ask", CWD: "/tmp", Binary: "/tmp/claude"}
	cols := SessionColumns{Provider: "claude"}
	config := json.RawMessage(`{"options":{"nativeSessionId":"41111111-0000-4000-8000-000000000001"}}`)
	cursor := json.RawMessage(`{"provider":"claude","sessionId":"41111111-0000-4000-8000-000000000001"}`)
	opts.ResumeCursor = cursor
	if _, err := stableLaunchPayload(opts, session, cols); err == nil {
		t.Fatal("accepted client-only resume")
	}
	if err := activateNativeCursor("claude", session, config); err != nil {
		t.Fatal(err)
	}
	launch, err := stableLaunchPayload(opts, session, cols)
	if err != nil || !strings.Contains(string(launch), `"resumeSessionId":"41111111-0000-4000-8000-000000000001"`) {
		t.Fatalf("launch: %s %v", launch, err)
	}
	checkpoint := json.RawMessage(`{"provider":"claude","sessionId":"41111111-0000-4000-8000-000000000001","resumeAt":"checkpoint"}`)
	session["provider_cursor"] = checkpoint
	if _, err := stableLaunchPayload(opts, session, cols); err == nil {
		t.Fatal("accepted stale checkpoint")
	}
	if err := activateNativeCursor("claude", session, config); err != nil || string(session["provider_cursor"]) != string(checkpoint) {
		t.Fatal("lost rewind checkpoint")
	}
	if err := activateNativeCursor("claude", session, json.RawMessage(`{"options":{"nativeSessionId":"41111111-0000-4000-8000-000000000002"}}`)); err == nil {
		t.Fatal("rebound to a different native session")
	}
}

func TestStableLaunchAmpRequiresFullAccessAndSavedThread(t *testing.T) {
	session := map[string]json.RawMessage{}
	opts := StableAdmissionOptions{Provider: "amp", Binary: "/tmp/amp", CWD: "/tmp/project"}
	columns := SessionColumns{Provider: "amp"}
	for _, mode := range []string{"ask", "auto", "autoAcceptEdits", "fullAccess"} {
		opts.Mode = mode
		session["runtime_mode"], _ = json.Marshal(mode)
		launch, err := stableLaunchPayload(opts, session, columns)
		if (err == nil) != (mode == "fullAccess") || strings.Contains(string(launch), "resumeThreadId") {
			t.Fatalf("Amp %s: %s %v", mode, launch, err)
		}
	}
	opts.ResumeCursor = json.RawMessage(`{"provider":"amp","threadId":"T-one"}`)
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("accepted thread from client alone")
	}
	if err := recordAmpThread(session, json.RawMessage(`{"ampThreadId":"T-one"}`)); err != nil {
		t.Fatal(err)
	}
	if err := recordAmpThread(session, json.RawMessage(`{"ampThreadId":"T-other"}`)); err == nil {
		t.Fatal("rebound thread")
	}
	launch, err := stableLaunchPayload(opts, session, columns)
	if err != nil || !strings.Contains(string(launch), `"resumeThreadId":"T-one"`) {
		t.Fatalf("resume: %s %v", launch, err)
	}
}

func TestStableAmpReattachmentPreservesTier(t *testing.T) {
	row := StableLink{RuntimeSessionID: "40000000-0000-4000-8000-000000000001"}
	inventory := json.RawMessage(`{"sessions":[{"session":{"sessionId":"` + row.RuntimeSessionID + `"},"launch":{"runtimeMode":"fullAccess","serviceTier":"fast"}}]}`)
	if err := validateStableLaunch(inventory, row, "amp", "fullAccess", true); err != nil {
		t.Fatal(err)
	}
	if err := validateStableLaunch(inventory, row, "amp", "fullAccess", false); err == nil {
		t.Fatal("reattached a standard session to a fast runtime")
	}
}

func TestStablePiResumeMatchesSavedSession(t *testing.T) {
	for _, provider := range []string{"pi", "ohMyPi"} {
		session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"fullAccess"`)}
		opts := StableAdmissionOptions{Provider: provider, Mode: "fullAccess", CWD: "/tmp", Binary: "/tmp/pi"}
		cols := SessionColumns{Provider: provider}
		if err := recordPiSession(session, provider, json.RawMessage(`{"piSessionId":"one","piSessionFile":"/tmp/one.jsonl"}`)); err != nil {
			t.Fatal(err)
		}
		launch, err := stableLaunchPayload(opts, session, cols)
		if err != nil || !strings.Contains(string(launch), `"sessionFile":"/tmp/one.jsonl"`) {
			t.Fatalf("missing session: %s %v", launch, err)
		}
		opts.ResumeCursor = json.RawMessage(`{"provider":"` + provider + `","sessionId":"one","sessionFile":"/tmp/two.jsonl"}`)
		if _, err := stableLaunchPayload(opts, session, cols); err == nil {
			t.Fatal("accepted client-selected file")
		}
		opts.ResumeCursor = nil
		opts.Mode = "ask"
		session["runtime_mode"] = json.RawMessage(`"ask"`)
		if _, err := stableLaunchPayload(opts, session, cols); err == nil {
			t.Fatal("accepted supervised mode")
		}
	}
}

func TestStableLaunchPresetOwnership(t *testing.T) {
	preset := "review"
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "agent_preset": json.RawMessage(`"review"`)}
	for _, provider := range []string{"openCode", "deepSeek", "copilot", "claude"} {
		opts := StableAdmissionOptions{Provider: provider, Mode: "ask", CWD: "/tmp", Binary: "/tmp/agent"}
		cols := SessionColumns{Provider: provider}
		if _, err := stableLaunchPayload(opts, session, cols); err == nil {
			t.Fatal("omitted saved preset")
		}
		opts.AgentPreset = &preset
		raw, err := stableLaunchPayload(opts, session, cols)
		if provider == "claude" {
			if err == nil {
				t.Fatal("unsupported agent preset accepted")
			}
			continue
		}
		if err != nil || !strings.Contains(string(raw), `"agentPreset":"review"`) {
			t.Fatalf("preset lost: %s %v", raw, err)
		}
	}
}

func TestStableLaunchSurvivingPreset(t *testing.T) {
	row := StableLink{RuntimeSessionID: "41111111-0000-4000-8000-000000000001"}
	inventory := json.RawMessage(`{"sessions":[{"session":{"sessionId":"41111111-0000-4000-8000-000000000001"},"launch":{"runtimeMode":"ask","agentPreset":"review"}}]}`)
	for _, name := range []string{`"review"`, `"build"`, `null`} {
		session := map[string]json.RawMessage{"agent_preset": json.RawMessage(name)}
		err := validateStableLaunchWithPreset(inventory, row, "openCode", "ask", false, session)
		if (err == nil) != (name == `"review"`) {
			t.Fatalf("surviving preset %s: %v", name, err)
		}
	}
}

func TestStableCopilotTierConfirmation(t *testing.T) {
	model, window := "model-a", "1m"
	opts := StableSessionOptions{Model: &model, ContextWindow: &window}
	for _, tier := range []string{"default", "long_context", ""} {
		raw, _ := json.Marshal(map[string]any{"revision": 2, "config": map[string]any{"provider": "copilot", "model": model, "options": map[string]string{"contextTier": tier}}})
		reached, confirmed, err := stableEffectiveActivation("copilot", opts, raw, 2)
		if err != nil || !reached || confirmed != (tier == "long_context") {
			t.Fatalf("wrong activation for tier %q: %v %v", tier, confirmed, err)
		}
		confirmed, err = stableConfigurationConfirmed("copilot", opts, stableInventoryRequests{Effective: raw})
		if err != nil || confirmed != (tier == "long_context") {
			t.Fatalf("wrong inventory match for tier %q", tier)
		}
	}
}

func TestStableLaunchACPIdentity(t *testing.T) {
	for _, provider := range []string{"devin", "goose", "droid", "kimi", "antigravity", "fx", "cursor", "grok"} {
		t.Run(provider, func(t *testing.T) {
			session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`)}
			opts := StableAdmissionOptions{Provider: provider, Mode: "ask", Binary: "/tmp/acp", CWD: "/tmp/project"}
			columns := SessionColumns{Provider: provider}
			if err := activateNativeCursor(provider, session, json.RawMessage(`{"options":{"nativeSessionId":"saved"}}`)); err != nil {
				t.Fatal(err)
			}
			saved := session["provider_cursor"]
			if err := activateNativeCursor(provider, session, json.RawMessage(`{"options":{"nativeSessionId":"other"}}`)); err == nil {
				t.Fatal("rebound task to a different session")
			}
			launch, err := stableLaunchPayload(opts, session, columns)
			if err != nil || !strings.Contains(string(launch), `"resumeSessionId":"saved"`) {
				t.Fatalf("restore %s: %v", launch, err)
			}
			opts.ResumeCursor = json.RawMessage(strings.Replace(string(saved), "saved", "other", 1))
			if _, err := stableLaunchPayload(opts, session, columns); err == nil {
				t.Fatal("substituted client cursor accepted")
			}
			delete(session, "provider_cursor")
			if _, err := stableLaunchPayload(opts, session, columns); err == nil {
				t.Fatal("client cursor without durable binding accepted")
			}
		})
	}
}

func TestStableCursorBranchBeforeFirstTurn(t *testing.T) {
	opts := StableAdmissionOptions{Provider: "cursor", Mode: "ask", CWD: "/tmp/project", Binary: "/tmp/cursor-agent"}
	columns := SessionColumns{Provider: "cursor"}
	session := map[string]json.RawMessage{"runtime_mode": json.RawMessage(`"ask"`), "provider": json.RawMessage(`"cursor"`)}
	for _, branch := range []string{`{"provider":"cursor","sessionId":""}`, `{"provider":"cursor","sessionId":"","forkContext":"[]"}`} {
		session["provider_cursor"] = json.RawMessage(branch)
		launch, err := stableLaunchPayload(opts, session, columns)
		if err != nil || strings.Contains(string(launch), "resumeSessionId") {
			t.Fatalf("new branch %s: %v", launch, err)
		}
		if err := activateNativeCursor("cursor", session, json.RawMessage(`{"options":{"nativeSessionId":"native"}}`)); err != nil {
			t.Fatal(err)
		}
		launch, err = stableLaunchPayload(opts, session, columns)
		if err != nil || !strings.Contains(string(launch), `"resumeSessionId":"native"`) {
			t.Fatalf("retry %s: %v", launch, err)
		}
		input, err := providerSwitchInput(session, "go")
		if err != nil || strings.Contains(input, "GODDARD_CURSOR_BRANCH_CONTEXT_V1") != strings.Contains(branch, "forkContext") {
			t.Fatalf("lost branch history: %q %v", input, err)
		}
	}
	session["provider_cursor"] = json.RawMessage(`{"provider":"cursor","sessionId":"","forkContext":"bad"}`)
	if _, err := stableLaunchPayload(opts, session, columns); err == nil {
		t.Fatal("malformed history accepted")
	}
}
