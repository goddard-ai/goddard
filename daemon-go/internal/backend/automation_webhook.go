package backend

import (
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// WithWebhookRoute serves the daemon's automation trigger beside its
// WebSocket endpoint. Admission validates the stored key in the same
// transaction that records the run.
func (b AutomationReads) WithWebhookRoute(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		path, matched := strings.CutPrefix(r.URL.Path, "/automations/")
		if !matched {
			next.ServeHTTP(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Cache-Control", "no-store")
		respond := func(status int, body map[string]string) {
			w.WriteHeader(status)
			_ = json.NewEncoder(w).Encode(body)
		}
		if r.Method != http.MethodPost {
			w.Header().Set("Allow", http.MethodPost)
			respond(http.StatusMethodNotAllowed, map[string]string{"error": "automation triggers require POST"})
			return
		}
		value, ok := strings.CutSuffix(path, "/trigger")
		id, err := wireuuid.Normalize(value)
		if !ok || err != nil {
			respond(http.StatusNotFound, map[string]string{"error": "unknown webhook endpoint"})
			return
		}
		key := r.URL.Query().Get("key")
		if key == "" || b.Dispatch == nil {
			respond(http.StatusNotFound, map[string]string{"error": "unknown automation"})
			return
		}
		run, err := b.runExisting(r.Context(), id, time.Now(), "webhook", key)
		if errors.Is(err, storage.ErrUnknownAutomation) {
			respond(http.StatusNotFound, map[string]string{"error": "unknown automation"})
			return
		}
		if err != nil {
			respond(http.StatusConflict, map[string]string{"error": "automation could not be started"})
			return
		}
		respond(http.StatusOK, map[string]string{"runId": run.ID, "status": run.Status})
	})
}
