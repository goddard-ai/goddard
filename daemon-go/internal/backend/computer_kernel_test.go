//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// A text-only protocol peer. No JavaScript, browser, or desktop is run.
func TestComputerKernelPeer(t *testing.T) {
	if os.Getenv("GODDARD_COMPUTER_USE_SERVER") != "fixture-text-only" {
		return
	}
	if os.Getenv("GODDARD_AGENT_TOKEN") != "" || os.Getenv("GODDARD_COMPUTER_USE_SESSIONS_DIRECTORY") != "" {
		os.Exit(4)
	}
	scanner := bufio.NewScanner(os.Stdin)
	scanner.Buffer(nil, 2<<20)
	count := 0
	for scanner.Scan() {
		var req struct {
			ID, Method string
			Params     struct {
				Name      string
				Arguments struct {
					Code    string
					Timeout uint64 `json:"timeout_ms"`
				}
			}
		}
		if json.Unmarshal(scanner.Bytes(), &req) != nil || req.ID == "" || req.Method != "tools/call" {
			os.Exit(2)
		}
		count++
		if req.Params.Name == "js_reset" {
			count = 0
		} else if req.Params.Name != "js" || req.Params.Arguments.Timeout == 0 {
			os.Exit(3)
		}
		switch req.Params.Arguments.Code {
		case "lost":
			_ = os.WriteFile("attempt", []byte("one"), 0600)
			os.Exit(1)
		case "wait":
			_ = os.WriteFile("started", nil, 0600)
			time.Sleep(20 * time.Second)
		case "wrong":
			req.ID = "other"
		}
		var result any = count
		if strings.HasPrefix(req.Params.Arguments.Code, "var goddardJevResult = await cua.") {
			sequence := []string{"start_session", "browser_prepare", "list_windows", "get_browser_state", "browser_navigate", "get_browser_state", "end_session"}
			if count > len(sequence) || !strings.Contains(req.Params.Arguments.Code, "cua."+sequence[count-1]+"(") {
				os.Exit(6)
			}
			reply := []string{"{}", `{"prepared_pid":42}`, `{"windows":[{"pid":42,"window_id":2}]}`, `{"target_id":"one","tabs":[{"active":true,"tab_id":"tab"}]}`, "{}", `{"status":"ok","outline":"saved","page":{"url":"https://example.test/?token=fixture"}}`, "{}"}
			result = browserFixtureReply(reply[count-1])
		}
		if json.NewEncoder(os.Stdout).Encode(map[string]any{"id": req.ID, "result": result}) != nil {
			os.Exit(5)
		}
	}
	os.Exit(0)
}

func testTextKernel(t *testing.T) *computerKernel {
	t.Helper()
	t.Setenv("GODDARD_AGENT_TOKEN", "fixture")
	t.Setenv("GODDARD_COMPUTER_USE_SESSIONS_DIRECTORY", "shared")
	binary, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	k := newComputerKernel(t.TempDir(), t.TempDir(), "fixture-text-only", binary)
	k.command = func() *exec.Cmd {
		return exec.CommandContext(context.Background(), binary, "-test.run=^TestComputerKernelPeer$")
	}
	t.Cleanup(k.close)
	return k
}

func TestComputerKernelIsolationAndRecovery(t *testing.T) {
	a, b := testTextKernel(t), testTextKernel(t)
	call := func(k *computerKernel, code, want string) {
		t.Helper()
		got, err := k.call(t.Context(), k.current(), &code, nil, nil)
		if err != nil || string(got) != want {
			t.Fatalf("call %s: got %s, %v", code, got, err)
		}
	}
	call(a, "first", "1")
	call(a, "second", "2")
	call(b, "first", "1")
	for _, code := range []string{"wrong", "lost"} {
		if _, err := a.call(t.Context(), a.current(), &code, nil, nil); err == nil {
			t.Fatal("accepted missing or mismatched reply")
		}
		call(a, "fresh", "1")
	}
	if _, err := os.Stat(filepath.Join(a.cwd, "attempt")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(a.directory, "computer-use-disabled"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	code := "disabled"
	if _, err := a.call(t.Context(), a.current(), &code, nil, nil); err == nil {
		t.Fatal("disabled session executed")
	}
}

func TestComputerKernelResetInvalidatesRunAndQueue(t *testing.T) {
	k := testTextKernel(t)
	generation := k.current()
	done := make(chan error, 1)
	go func() { code := "wait"; _, err := k.call(t.Context(), generation, &code, nil, nil); done <- err }()
	deadline := time.Now().Add(5 * time.Second)
	for {
		if _, err := os.Stat(filepath.Join(k.cwd, "started")); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("peer did not start")
		}
		time.Sleep(time.Millisecond * 5)
	}
	timeout := uint64(20)
	code := "queued"
	if _, err := k.call(t.Context(), generation, &code, &timeout, nil); err == nil || !strings.Contains(err.Error(), "queue wait") {
		t.Fatal("deadline excluded queue time")
	}
	if v, err := k.call(t.Context(), generation, nil, nil, nil); err != nil || string(v) != "0" {
		t.Fatalf("reset: %s %v", v, err)
	}
	if err := <-done; err == nil || !strings.Contains(err.Error(), "cancelled") {
		t.Fatal("old action survived reset")
	}
	if _, err := k.call(t.Context(), generation, &code, nil, nil); err == nil {
		t.Fatal("stale action accepted")
	}
	if v, err := k.call(t.Context(), k.current(), &code, nil, nil); err != nil || string(v) != "1" {
		t.Fatal("old action leaked into new kernel")
	}
	k.close()
	if _, err := k.call(t.Context(), k.current(), &code, nil, nil); err == nil {
		t.Fatal("closed kernel restarted")
	}
}

func TestComputerKernelRuntimeOwnership(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub}
	if err = b.Bind(fixtureID, fixtureProject, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	k := testTextKernel(t)
	b.bindComputer(t.Context(), fixtureID, b.routes[fixtureID], k)
	settings := evaluationFixture(t, `{"computer_use_enabled":true,"computer_use_experiment_enabled":true}`)
	settings.ComputerRuntime = b
	settings.ComputerUsePrincipal = func(context.Context, string) (bool, error) { return false, nil }
	cmd := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, Command: json.RawMessage(`{"type":"agentComputerUse","code":"fixture"}`), StableIngress: true}
	if _, err = settings.Handle(t.Context(), cmd, fixtureID); err == nil {
		t.Fatal("synchronous ingress")
	}
	cmd.DeferredIngress = true
	cmd.RuntimeID = fixtureID
	if _, err = settings.Handle(t.Context(), cmd, fixtureID); err == nil {
		t.Fatal("stale runtime")
	}
	cmd.RuntimeID = fixtureProject
	if out, err := settings.Handle(t.Context(), cmd, fixtureID); err != nil || !strings.Contains(string(out), `"result":1`) {
		t.Fatalf("%s %v", out, err)
	}
	cmd.Command = json.RawMessage(`{"type":"agentComputerUseReset"}`)
	if out, err := settings.Handle(t.Context(), cmd, fixtureID); err != nil || !strings.Contains(string(out), `"result":0`) {
		t.Fatalf("%s %v", out, err)
	}
	cmd.Command = json.RawMessage(`{"type":"agentComputerUse","code":"wait"}`)
	done := make(chan error, 1)
	go func() { _, err := settings.Handle(t.Context(), cmd, fixtureID); done <- err }()
	deadline := time.Now().Add(3 * time.Second)
	for {
		if _, err := os.Stat(filepath.Join(k.cwd, "started")); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("kernel not started")
		}
		time.Sleep(time.Millisecond)
	}
	cancel := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, Command: json.RawMessage(`{"type":"cancelComputerUse"}`)}
	if _, err = b.Handle(t.Context(), cancel, ""); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-done:
		if err == nil || !strings.Contains(err.Error(), "cancelled") {
			t.Fatal(err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("cancel blocked")
	}
	gen := k.current()
	b.Unbind(fixtureID, fixtureProject)
	select {
	case <-gen:
	case <-time.After(3 * time.Second):
		t.Fatal("kernel survived runtime retirement")
	}
	if _, err = settings.Handle(t.Context(), cmd, fixtureID); err == nil {
		t.Fatal("retired kernel")
	}
}

func TestComputerSettingsRevokeLiveAccess(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub}
	if err = b.Bind(fixtureID, fixtureProject, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	defer b.Unbind(fixtureID, fixtureProject)
	k := testTextKernel(t)
	b.bindComputer(t.Context(), fixtureID, b.routes[fixtureID], k)
	const on = `{"computer_use_enabled":true,"computer_use_experiment_enabled":true}`
	const verified = `{"computer_use_enabled":true,"computer_use_experiment_enabled":true,"computer_use_allowed_apps":[{"bundleId":"app","appName":"Example","verified":true}]}`
	current := []byte(on)
	settings := &CandidateSettingsBackend{Hub: hub, ComputerRuntime: b, Read: func() ([]byte, error) { return current, nil }, Write: func(_ context.Context, _, proposed []byte) (json.RawMessage, error) {
		current = proposed
		return proposed, nil
	}}
	update := func(doc string) {
		t.Helper()
		_, err := settings.Handle(t.Context(), transport.Request{Command: json.RawMessage(`{"type":"updateSettings","settings":` + doc + `}`)}, "")
		if err != nil {
			t.Fatal(err)
		}
	}
	cmd := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, Command: json.RawMessage(`{"type":"agentComputerUse","code":"fixture"}`)}
	check := func(n string) {
		t.Helper()
		out, err := settings.Handle(t.Context(), cmd, "")
		if err != nil || !strings.Contains(string(out), `"result":`+n) {
			t.Fatalf("expected %s: %s %v", n, out, err)
		}
	}
	check("1")
	update(verified)
	check("2")
	stale := k.current()
	update(on)
	if _, err = k.call(t.Context(), stale, nil, nil, nil); err == nil {
		t.Fatal("stale reset")
	}
	check("1")
	wait := cmd
	wait.Command = json.RawMessage(`{"type":"agentComputerUse","code":"wait"}`)
	done := make(chan error, 1)
	go func() { _, err := settings.Handle(t.Context(), wait, ""); done <- err }()
	deadline := time.Now().Add(3 * time.Second)
	for {
		if _, err := os.Stat(filepath.Join(k.cwd, "started")); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("kernel not started")
		}
		time.Sleep(time.Millisecond)
	}
	update(`{"computer_use_enabled":true,"computer_use_experiment_enabled":false}`)
	select {
	case err := <-done:
		if err == nil || !strings.Contains(err.Error(), "cancelled") {
			t.Fatal(err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("settings did not cancel active work")
	}
	if _, err = settings.Handle(t.Context(), cmd, ""); err == nil {
		t.Fatal("disabled experiment")
	}
	update(on)
	check("1")
}

func TestComputerBrowserThroughSettings(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub}
	if err = b.Bind(fixtureID, fixtureProject, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	defer b.Unbind(fixtureID, fixtureProject)
	b.bindComputer(t.Context(), fixtureID, b.routes[fixtureID], testTextKernel(t))
	settings := evaluationFixture(t, `{"computer_use_enabled":true,"computer_use_experiment_enabled":true,"eval":{"backend":"typeSafe"}}`)
	settings.ComputerRuntime = b
	settings.ComputerUsePrincipal = func(context.Context, string) (bool, error) { return false, nil }
	calls := 0
	settings.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
		calls++
		var body evalFields
		if json.NewDecoder(req.Body).Decode(&body) != nil || body["questions"].(evalFields)["action"].(evalFields)["type"] != "choice" {
			t.Fatal("expected choice")
		}
		return evalReply(200, `{"model":"jev","answers":{"action":{"type":"choice","choice":"done","confidence":0.95,"probabilities":{"done":0.95,"abstain":0.03,"reobserve":0.02}}},"usage":{"input_tokens":4,"output_tokens":1}}`)
	})
	cmd := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, StableIngress: true, DeferredIngress: true, Command: json.RawMessage(`{"type":"agentComputerUseRun","request":{"url":"https://example.test/?token=fixture","goal":"Check status","verify":{"textContains":["saved"]}}}`)}
	out, err := settings.Handle(t.Context(), cmd, fixtureID)
	if err != nil || calls != 1 || !strings.Contains(string(out), `"status":"verified"`) || !strings.Contains(string(out), `"cleanup":"ended"`) {
		t.Fatalf("runner: %s, %v, calls %d", out, err, calls)
	}
	log, err := os.ReadFile(settings.EvalLogPath)
	if err != nil || strings.Contains(string(log), "token=fixture") || strings.Contains(string(log), "saved") || readEvalUsage(settings.EvalLogPath).Features["computer-use"].OutputTokens != 1 {
		t.Fatal("unexpected evaluation log")
	}
}

func TestComputerKernelDaemonShutdown(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := &StableRuntimeBackend{Hub: hub}
	if err = runtime.Bind(fixtureID, fixtureProject, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	k := testTextKernel(t)
	cleaned := make(chan struct{})
	k.cleanup = func() { close(cleaned) }
	runtime.bindComputer(ctx, fixtureID, runtime.routes[fixtureID], k)
	code := "fixture"
	if _, err := k.call(t.Context(), k.current(), &code, nil, nil); err != nil {
		t.Fatal(err)
	}
	cancel()
	done := make(chan struct{})
	go func() { runtime.WaitComputerShutdown(); close(done) }()
	select {
	case <-done:
	case <-time.After(3 * time.Second):
		t.Fatal("kernel shutdown blocked")
	}
	select {
	case <-cleaned:
	default:
		t.Fatal("shutdown did not wait for cleanup")
	}
	if k.conn != nil {
		t.Fatal("kernel still connected")
	}
	late := testTextKernel(t)
	runtime.bindComputer(t.Context(), fixtureID, &stableStopRoute{}, late)
	select {
	case <-late.current():
	default:
		t.Fatal("late startup survived shutdown")
	}
}
