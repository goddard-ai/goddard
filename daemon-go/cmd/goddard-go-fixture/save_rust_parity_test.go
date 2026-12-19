package main

import (
	"bufio"
	"bytes"
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/gorilla/websocket"
)

func TestFixtureTaskStateSaveOverWebSocket(t *testing.T) {
	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			root, migrations := prepareFixture(t)
			var stdout io.ReadCloser
			if kind == "go" {
				_, stdout = startFixture(t, root, migrations)
			} else {
				binary := os.Getenv("GODDARD_COMPAT_DAEMON")
				if binary == "" {
					t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
				}
				cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
				cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
				var err error
				stdout, err = cmd.StdoutPipe()
				if err != nil {
					t.Fatal(err)
				}
				if err := cmd.Start(); err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
			}
			ready := make(chan string, 1)
			go func() {
				var row struct {
					Address string `json:"address"`
				}
				_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&row)
				ready <- row.Address
			}()
			var address string
			select {
			case address = <-ready:
			case <-time.After(15 * time.Second):
				t.Fatal("readiness timed out")
			}
			if address == "" {
				t.Fatal("daemon did not start")
			}
			ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
			if err != nil {
				t.Fatal(err)
			}
			defer ws.Close()
			_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
			if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
				t.Fatal(err)
			}
			var hello map[string]any
			if err := ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
				t.Fatalf("hello: %v %v", hello, err)
			}
			send := func(n int, command map[string]any) map[string]any {
				t.Helper()
				id := fmt.Sprintf("00000000-0000-4000-8000-%012d", n)
				if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
					t.Fatal(err)
				}
				for {
					var response map[string]any
					if err := ws.ReadJSON(&response); err != nil {
						t.Fatal(err)
					}
					if response["type"] == "response" && response["requestId"] == id {
						return response["outcome"].(map[string]any)
					}
				}
			}
			payload := func(outcome map[string]any) map[string]any {
				t.Helper()
				if outcome["status"] != "ok" {
					t.Fatalf("request: %+v", outcome)
				}
				return outcome["payload"].(map[string]any)
			}
			session := payload(send(10, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}))["session"].(map[string]any)
			session["title"] = "renamed"
			session["updated_at"] = 10
			session["messages"] = append(session["messages"].([]any), map[string]any{"id": "00000000-0000-4000-8000-000000000011", "role": "assistant", "content": "reply", "created_at": 4, "streaming": false})
			command := map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{session}}
			saved := payload(send(12, command))["sessions"].([]any)
			if len(saved) != 1 || saved[0].(map[string]any)["title"] != "renamed" || len(saved[0].(map[string]any)["messages"].([]any)) != 2 {
				t.Fatalf("save reply: %+v", saved)
			}
			session = saved[0].(map[string]any)
			session["updated_at"] = 11
			largeOutput := strings.Repeat("x", 64*1024)
			syntheticBytes := bytes.Repeat([]byte{0x5a}, 8192)
			dataURL := "data:image/png;base64," + base64.StdEncoding.EncodeToString(syntheticBytes)
			session["transcript_blocks"] = []any{map[string]any{"after_message": 2, "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": "00000000-0000-4000-8000-000000000017", "kind": "tool", "title": "work", "tool_name": "image_gen", "detail": "small", "output": largeOutput, "image_urls": []any{dataURL}, "complete": true}}}}}
			largeSaved := payload(send(17, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{session}}))["sessions"].([]any)
			if len(largeSaved) != 1 {
				t.Fatalf("large save: %+v", largeSaved)
			}
			savedBlocks := largeSaved[0].(map[string]any)["transcript_blocks"].([]any)
			savedActivities := savedBlocks[0].(map[string]any)["content"].(map[string]any)["data"].([]any)
			ref := savedActivities[0].(map[string]any)["image_urls"].([]any)[0].(string)
			if !strings.HasPrefix(ref, "waku-blob:") {
				t.Fatal("synthetic payload was not externalized")
			}
			expectedRef, _, err := storage.NewBlobStore(t.TempDir()).Store("image/png", syntheticBytes)
			if err != nil || ref != expectedRef {
				t.Fatalf("synthetic payload reference mismatch: %v", err)
			}
			storedBytes, err := storage.NewBlobStore(root).Read(ref)
			if err != nil || !bytes.Equal(storedBytes, syntheticBytes) {
				t.Fatalf("stored synthetic payload differs: %v", err)
			}
			windowPayload := payload(send(22, map[string]any{"type": "readTranscriptWindow", "request": map[string]any{"sessionId": fixtureSession, "target": map[string]any{"kind": "latest"}}}))
			window, ok := windowPayload["window"].(map[string]any)
			if !ok {
				t.Fatal("missing transcript window")
			}
			foundImage := false
			for _, entry := range window["entries"].([]any) {
				data := entry.(map[string]any)["data"].(map[string]any)
				if data["kind"] != "activity" {
					continue
				}
				activity := data["activity"].(map[string]any)
				if activity["id"] == "00000000-0000-4000-8000-000000000017" {
					urls, ok := activity["image_urls"].([]any)
					if !ok || len(urls) != 1 || urls[0] != ref {
						t.Fatalf("window did not preserve blob reference: %+v", activity)
					}
					foundImage = true
				}
			}
			if !foundImage {
				t.Fatal("generated image activity missing from transcript window")
			}
			db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
			if err != nil {
				t.Fatal(err)
			}
			var detail string
			var split, payloadCount int
			if err := db.QueryRow(`SELECT data, tool_text_fields FROM session_details WHERE session_id=?`, fixtureSession).Scan(&detail, &split); err != nil {
				t.Fatal(err)
			}
			if err := db.QueryRow(`SELECT count(*) FROM transcript_payloads WHERE session_id=? AND field IN ('detail','output')`, fixtureSession).Scan(&payloadCount); err != nil {
				t.Fatal(err)
			}
			// Rebuild the catalog from disk without using the daemon's save reply.
			reopened, err := storage.LoadLiveSessions(context.Background(), db)
			if err != nil {
				t.Fatal(err)
			}
			restored, err := reopened.Hydrate(context.Background(), fixtureSession)
			if err != nil {
				t.Fatal(err)
			}
			var restoredBlocks []struct {
				Content struct {
					Data []struct {
						Output    string   `json:"output"`
						ImageURLs []string `json:"image_urls"`
					} `json:"data"`
				} `json:"content"`
			}
			if err := json.Unmarshal(restored["transcript_blocks"], &restoredBlocks); err != nil || len(restoredBlocks) != 1 || len(restoredBlocks[0].Content.Data) != 1 || restoredBlocks[0].Content.Data[0].Output != largeOutput {
				t.Fatalf("stored tool text was not restored: %v", err)
			}
			urls := restoredBlocks[0].Content.Data[0].ImageURLs
			if len(urls) != 1 || urls[0] != ref {
				t.Fatal("reopened transcript lost the saved blob reference")
			}
			_ = db.Close()
			if split != 2 || payloadCount != 2 || strings.Contains(detail, largeOutput) {
				t.Fatalf("tool text split=%d payloads=%d detail-bytes=%d", split, payloadCount, len(detail))
			}
			session = largeSaved[0].(map[string]any)
			payload(send(15, map[string]any{"type": "setTaskView", "detail": false, "generation": 1}))
			filtered := make(map[string]any, len(session))
			for key, value := range session {
				filtered[key] = value
			}
			filtered["title"] = "view update"
			filtered["updated_at"] = 12
			filtered["messages"] = session["messages"].([]any)[:1]
			viewSaved := payload(send(16, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{filtered}}))["sessions"].([]any)
			if len(viewSaved) != 1 || viewSaved[0].(map[string]any)["title"] != "view update" || len(viewSaved[0].(map[string]any)["messages"].([]any)) != 2 {
				t.Fatal("filtered save did not preserve the transcript and title")
			}
			bad := make(map[string]any, len(session))
			for key, value := range session {
				bad[key] = value
			}
			bad["title"] = "must not save"
			bad["status"] = nil
			badResult := send(13, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{bad}})
			if badResult["status"] != "error" {
				t.Fatalf("invalid save accepted: %+v", badResult)
			}
			hydrated := payload(send(14, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}))["session"].(map[string]any)
			messages := hydrated["messages"].([]any)
			if hydrated["title"] != "view update" || len(messages) != 2 || messages[1].(map[string]any)["content"] != "reply" {
				t.Fatal("hydrated save lost transcript or title")
			}
			blocks := hydrated["transcript_blocks"].([]any)
			activities := blocks[0].(map[string]any)["content"].(map[string]any)["data"].([]any)
			if activities[0].(map[string]any)["output"] != largeOutput {
				t.Fatal("hydration did not restore external tool output")
			}
			privateBytes := bytes.Repeat([]byte{0x7b}, 8192)
			privateURL := "data:image/png;base64," + base64.StdEncoding.EncodeToString(privateBytes)
			private := make(map[string]any, len(session))
			for key, value := range session {
				private[key] = value
			}
			private["id"] = "00000000-0000-4000-8000-000000000019"
			private["incognito"] = true
			private["messages"] = []any{
				map[string]any{"id": "00000000-0000-4000-8000-000000000020", "role": "user", "content": "private", "created_at": 1, "streaming": false},
				map[string]any{"id": "00000000-0000-4000-8000-000000000022", "role": "assistant", "content": "private fixture reply", "created_at": 2, "streaming": false},
			}
			private["transcript_blocks"] = []any{map[string]any{"after_message": 1, "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": "00000000-0000-4000-8000-000000000021", "kind": "tool", "title": "private", "image_urls": []any{privateURL}, "complete": true}}}}}
			privateSaved := payload(send(18, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{private}}))["sessions"].([]any)
			if len(privateSaved) != 1 {
				t.Fatal("private session was not saved in memory")
			}
			privateBlocks := privateSaved[0].(map[string]any)["transcript_blocks"].([]any)
			privateImages := privateBlocks[0].(map[string]any)["content"].(map[string]any)["data"].([]any)[0].(map[string]any)["image_urls"].([]any)
			if len(privateImages) != 1 || privateImages[0] != privateURL {
				t.Fatal("private payload was externalized")
			}
			privateRef, _, err := storage.NewBlobStore(t.TempDir()).Store("image/png", privateBytes)
			if err != nil {
				t.Fatal(err)
			}
			privatePath, err := storage.NewBlobStore(root).PathFor(privateRef)
			if err != nil {
				t.Fatal(err)
			}
			if _, err := os.Stat(privatePath); !os.IsNotExist(err) {
				t.Fatalf("private payload touched blob store: %v", err)
			}
			checkPrivateSessionAbsent(t, root, private["id"].(string))
		})
	}
}

func checkPrivateSessionAbsent(t *testing.T, root, id string) {
	t.Helper()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	var sessions, messages int
	if err := db.QueryRow(`SELECT
		(SELECT count(*) FROM sessions WHERE id = ?),
		(SELECT count(*) FROM messages WHERE session_id = ? OR content = 'private fixture reply')`, id, id).Scan(&sessions, &messages); err != nil {
		t.Fatal(err)
	}
	if sessions != 0 || messages != 0 {
		t.Fatalf("private save persisted %d sessions and %d messages", sessions, messages)
	}
	reopened, err := storage.LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	if session, err := reopened.Get(id); err != nil || session != nil {
		t.Fatalf("private session appeared after reopening: %v", err)
	}
}
