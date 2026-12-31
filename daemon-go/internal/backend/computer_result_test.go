package backend

import (
	"encoding/json"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestComputerResultActivity(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime(fixtureID, fixtureProject)
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	k := &computerKernel{approvals: &computerApprovals{hub: hub, task: fixtureID, runtime: fixtureProject}, blobs: storage.NewBlobStore(t.TempDir())}
	raw := json.RawMessage(`{"content":[{"type":"text","text":"failed\nsecond line"},{"type":"image","data":"dGV4dC1vbmx5LWZpeHR1cmU="}],"isError":true,"sequence":9007199254740993}`)
	title := "Fixture"
	result, err := k.finish(fixtureID, &title, map[string]any{"code": strings.Repeat("é", 9000)}, raw)
	if err != nil || strings.Contains(string(result), "dGV4dC") || !strings.Contains(string(result), `"path":`) || !strings.Contains(string(result), "9007199254740993") {
		t.Fatalf("invalid local result %v", err)
	}
	select {
	case msg := <-sub.Messages:
		var activity struct {
			Title, Detail, Arguments, Output string
			Failed                           bool
			Truncated                        bool     `json:"output_truncated"`
			Refs                             []string `json:"image_urls"`
		}
		if msg.Event.Kind != "richActivity" || json.Unmarshal(msg.Event.Payload, &activity) != nil || activity.Title != title || activity.Detail != "failed" || activity.Output != "failed\nsecond line" || !activity.Failed || !activity.Truncated || utf8.RuneCountInString(activity.Arguments) != 8000 || len(activity.Refs) != 1 || !strings.HasPrefix(activity.Refs[0], "waku-blob:") {
			t.Fatal("incorrect activity")
		}
	case <-time.After(time.Second):
		t.Fatal("no activity")
	}
	for _, bad := range []string{`{"type":"image","mimeType":"text/plain","data":"YQ=="}`, `{"type":"image","data":"!"}`, `{"type":"image"}`} {
		if _, _, err := computerResult(json.RawMessage(`{"content":[`+bad+`]}`), k.blobs); err == nil {
			t.Fatal("invalid content accepted")
		}
	}
}
