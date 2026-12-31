//go:build darwin || linux

package main

import (
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

func TestCandidateOpenCodeACP(t *testing.T) {
	for _, mode := range []string{"ask", "auto", "autoAcceptEdits", "fullAccess"} {
		t.Run(mode, func(t *testing.T) { testACP(t, "openCode", mode, false) })
	}
}

func registerOpenCodeFixture(t *testing.T, home, repo, mode string) {
	type object = map[string]any
	events := make(chan object, 32)
	var mu sync.Mutex
	session := ""
	switched := false
	compactions := 0
	if mode == "auto" {
		session = "ses_resume"
	}
	cwd, err := filepath.EvalSymlinks(repo)
	if err != nil {
		t.Fatal(err)
	}
	registered := false
	hintPath := ""
	connected := false
	emit := func(kind string, d object) {
		d["sessionID"] = session
		events <- object{"type": kind, "data": d}
	}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		user, pw, ok := r.BasicAuth()
		if !ok || user != "opencode" || pw != "test-only" {
			w.WriteHeader(401)
			return
		}
		if r.URL.Path == "/api/info" {
			fmt.Fprint(w, `{"pid":42,"version":"2"}`)
			return
		}
		if r.URL.Path == "/api/event" {
			mu.Lock()
			connected = true
			mu.Unlock()
			w.Header().Set("Content-Type", "text/event-stream")
			fmt.Fprint(w, "data: {\"type\":\"server.connected\",\"id\":\"evt_0\",\"data\":{}}\n\n")
			w.(http.Flusher).Flush()
			for i := 1; ; i++ {
				select {
				case <-r.Context().Done():
					return
				case e := <-events:
					e["id"] = fmt.Sprintf("evt_%d", i)
					raw, _ := json.Marshal(e)
					fmt.Fprintf(w, "data: %s\n\n", raw)
					w.(http.Flusher).Flush()
				}
			}
		}
		mu.Lock()
		defer mu.Unlock()
		if !connected {
			t.Error("request before subscription")
		}
		var p object
		if r.Method == "POST" || r.Method == "PATCH" || r.Method == "PUT" {
			_ = json.NewDecoder(r.Body).Decode(&p)
		}
		if r.URL.Path == "/api/session" {
			if mode == "auto" || session != "" || p["agent"] != "code review" {
				t.Error("unexpected create")
			}
			session, _ = p["id"].(string)
			if len(session) != 30 || !strings.HasPrefix(session, "ses_") {
				t.Error("invalid session ID")
			}
			if p["location"].(object)["directory"] != cwd {
				t.Error("wrong workspace")
			}
		}
		if strings.HasPrefix(r.URL.Path, "/api/experimental/session/"+session+"/instructions/entries/goddard-subagents-") {
			switch r.Method {
			case "PUT":
				value, _ := p["value"].(string)
				if mode != "auto" || hintPath != "" || !strings.Contains(value, "`reader`, `helper`") || strings.Contains(value, "private") || strings.Contains(value, "code review") {
					t.Error("invalid OpenCode subagent hint")
				}
				hintPath = r.URL.Path
			case "DELETE":
				if r.URL.Path != hintPath {
					t.Error("removed unrelated session hint")
				}
				hintPath = ""
			default:
				t.Error("unexpected instruction request")
			}
			w.WriteHeader(204)
			return
		}
		base := "/api/session/" + session
		switch r.URL.Path {
		case "/api/experimental/mcp/goddard_remote":
			config, _ := p["config"].(object)
			endpoint, _ := config["url"].(string)
			headers, _ := config["headers"].(object)
			auth, _ := headers["Authorization"].(string)
			if registered || r.Method != "PUT" || r.URL.Query().Get("location[directory]") != cwd || config["type"] != "remote" || config["enabled"] != true || !strings.HasPrefix(endpoint, "http://127.0.0.1:") || !strings.HasSuffix(endpoint, "/mcp/remote") || !strings.HasPrefix(auth, "Bearer ") || strings.Contains(auth, "upstream-only") {
				t.Error("invalid directory MCP registration")
			}
			registered = true
			if mode == "auto" {
				w.WriteHeader(503)
			} else {
				w.WriteHeader(204)
			}
		case "/api/agent":
			if r.URL.Query().Get("location[directory]") != cwd {
				t.Error("wrong agent catalog location")
			}
			_ = json.NewEncoder(w).Encode(object{"data": []object{{"id": "code review", "name": "Review", "mode": "primary", "hidden": false},
				{"id": "reader", "name": "Reader", "mode": "subagent", "hidden": false},
				{"id": "private", "name": "Private", "mode": "subagent", "hidden": true},
				{"id": "helper", "name": "Helper", "mode": "all", "hidden": false}}})
		case base + "/agent":
			if p["agent"] != "code review" {
				t.Error("incorrect resumed agent")
			}
			w.WriteHeader(204)
		case "/api/session", base:
			_ = json.NewEncoder(w).Encode(object{"data": object{"id": session, "location": object{"directory": cwd}}})
		case base + "/model":
			m := p["model"].(object)
			if m["providerID"] != "vendor" {
				t.Error("wrong provider")
			}
			if m["id"] == "model-b" {
				switched = true
				if m["variant"] != "high" {
					t.Error("wrong variant")
				}
			}
			w.WriteHeader(204)
		case base + "/compact":
			if r.Method != "POST" || len(p) != 1 || p["delivery"] != "steer" {
				t.Error("wrong compaction delivery")
			}
			compactions++
			if compactions == 1 {
				events <- object{"type": "session.compaction.failed", "data": object{"sessionID": "ses_other"}}
				emit("session.compaction.started", object{})
				emit("session.compaction.delta", object{"text": "summary"})
				emit("session.compaction.ended", object{})
			} else {
				emit("session.compaction.failed", object{"error": object{"message": "fixture compaction rejected"}})
			}
			w.WriteHeader(204)
		case base + "/inbox/queued":
			if r.Method != "PATCH" || p["delivery"] != "steer" {
				t.Error("missing inbox promotion")
			}
			w.WriteHeader(204)
		case base + "/prompt":
			if registered != (mode == "ask" || mode == "auto") {
				t.Error("wrong OpenCode registration state")
			}
			if (hintPath != "") != (mode == "auto") {
				t.Error("unexpected subagent instruction state")
			}
			if p["delivery"] == "steer" {
				if !switched || p["text"] != "bridge note" {
					t.Error("unexpected steer")
				}
				_ = json.NewEncoder(w).Encode(object{"data": object{"id": "queued", "sessionID": session, "delivery": "queue"}})
				return
			}
			if switched != (p["text"] != "first") {
				t.Error("model switch missing")
			}
			events <- object{"type": "session.execution.failed", "data": object{"sessionID": "ses_other"}}
			events <- object{"type": "form.created", "data": object{"sessionID": session, "form": object{"id": "other", "sessionID": "ses_other"}}}
			emit("session.execution.started", object{})
			switch p["text"] {
			case "first":
				emit("permission.asked", object{"action": "bash", "id": "perm"})
			case "second":
				emit("form.created", object{"form": object{"sessionID": session, "id": "label", "title": "Label?", "fields": []object{{"key": "answer", "type": "string", "options": []object{{"label": "fixture", "value": "selected"}}}}}})
			default:
				emit("session.execution.failed", object{"error": object{"message": "fixture quota exhausted"}})
			}
			_ = json.NewEncoder(w).Encode(object{"data": object{"id": "inbox", "sessionID": session}})
		case base + "/permission/perm/reply", base + "/form/label/reply":
			if strings.Contains(r.URL.Path, "/permission/") {
				if p["decision"] != "once" {
					t.Error("expected one-shot permission")
				}
			} else if p["answer"].(object)["answer"] != "selected" {
				t.Error("form value mismatch")
			}
			emit("session.text.delta", object{"delta": "done"})
			emit("session.step.ended", object{"tokens": object{"input": 39, "reasoning": 2, "cache": object{"read": 1}}})
			emit("session.execution.succeeded", object{})
			w.WriteHeader(204)
		default:
			t.Errorf("unexpected path %q", r.URL.Path)
			w.WriteHeader(404)
		}
	}))
	t.Cleanup(func() { server.CloseClientConnections(); server.Close() })
	state := filepath.Join(home, ".local", "state")
	t.Setenv("XDG_STATE_HOME", state)
	dir := filepath.Join(state, "opencode")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	raw, _ := json.Marshal(object{"id": "fixture", "url": server.URL, "pid": 42, "version": "2", "password": "test-only"})
	if err := os.WriteFile(filepath.Join(dir, "service.json"), raw, 0600); err != nil {
		t.Fatal(err)
	}
}
