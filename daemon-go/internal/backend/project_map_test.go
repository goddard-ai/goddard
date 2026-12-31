package backend

import (
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/repomap"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestProjectMapRankingAndSessionScope(t *testing.T) {
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	dir := t.TempDir()
	for _, file := range []string{"a", "b"} {
		if err := os.WriteFile(filepath.Join(dir, file+".go"), []byte("package fixture\nfunc "+file+"() {}\n"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	settings := evaluationFixture(t, `{"eval":{"backend":"typeSafe"}}`)
	calls := 0
	settings.evalTransport = evalTransportFunc(func(req *http.Request) (*http.Response, error) {
		calls++
		var body struct {
			State     struct{ Candidates []repomap.Candidate }
			Questions evalItems
		}
		if json.NewDecoder(req.Body).Decode(&body) != nil || len(body.State.Candidates) != 2 || len(body.Questions) != 2 || body.Questions["candidate_001"]["type"] != "noul" {
			t.Fatal("expected one batched evaluation")
		}
		return evalReply(200, `{"model":"jev","answers":{"candidate_000":{"type":"noul","noul":0.2},"candidate_001":{"type":"noul","noul":0.84}},"usage":{"input_tokens":4,"output_tokens":1}}`)
	})
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Hub: hub, Maps: &ProjectMaps{DB: db, Settings: settings}}
	if err := b.Bind(fixtureID, fixtureProject, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	b.bindIndex(t.Context(), b.routes[fixtureID], dir)
	req := transport.Request{SessionID: fixtureID, RuntimeID: fixtureProject, StableIngress: true, Command: json.RawMessage(`{"type":"agentProjectMap","query":"find entry","intent":"change"}`)}
	for _, agent := range []string{"", fixtureProject} {
		if _, err := b.Handle(t.Context(), req, agent); err == nil {
			t.Fatal("unscoped access")
		}
	}
	raw, err := b.Handle(t.Context(), req, fixtureID)
	var reply struct {
		Payload struct{ Result repomap.Result }
	}
	if err != nil || json.Unmarshal(raw, &reply) != nil {
		t.Fatal(err)
	}
	r := reply.Payload.Result
	if r.Ranking != "jev" || !strings.HasPrefix(r.Text, "b.go:2") || r.Mapped != 1 || calls != 1 || readEvalUsage(settings.EvalLogPath).Features["project-map"].OutputTokens != 1 {
		t.Fatalf("rank: %+v calls %d", r, calls)
	}
	b.Unbind(fixtureID, fixtureProject)
	if _, err := b.Handle(t.Context(), req, fixtureID); err == nil || calls != 1 {
		t.Fatal("retired index was used")
	}
}
