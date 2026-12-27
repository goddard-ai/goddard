package backend

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type routeTarget struct {
	Provider string  `json:"provider"`
	Model    *string `json:"model,omitempty"`
	Effort   *string `json:"effort,omitempty"`
}

func (b *CandidateSettingsBackend) recordRoute(kind string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "sessionId", "target", "class", "providerMap")
	if err != nil {
		return nil, err
	}
	var target routeTarget
	var session string
	if json.Unmarshal(fields["target"], &target) != nil || json.Unmarshal(fields["sessionId"], &session) != nil {
		return nil, errors.New("invalid route record")
	}
	session, err = wireuuid.Normalize(session)
	if err != nil {
		return nil, err
	}
	if target.Provider == "openCode2" {
		target.Provider = "openCode"
	}
	if _, _, ok := providers.FallbackCatalog(target.Provider, nil); !ok {
		return nil, errors.New("invalid route provider")
	}
	record := map[string]any{"ts": time.Now().Unix(), "feature": "route-override", "sessionId": session, "resolvedProvider": target.Provider, "reason": "user-override"}
	if target.Model != nil {
		record["resolvedModel"] = *target.Model
	}
	if kind == "recordRouteClass" {
		var class string
		var providerMap *bool
		if json.Unmarshal(fields["class"], &class) != nil || evalRouteClass(class) == "" || json.Unmarshal(fields["providerMap"], &providerMap) != nil || providerMap == nil {
			return nil, errors.New("invalid route class record")
		}
		record["feature"] = "route-class"
		record["class"] = evalRouteClass(class)
		record["reason"] = "global-class-map"
		if *providerMap {
			record["reason"] = "provider-class-map"
		}
		if target.Effort != nil {
			record["resolvedEffort"] = *target.Effort
		}
	}
	b.logDecision(record)
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

// Logging is best-effort. Rotate at a complete record boundary, keeping
// only lines after the midpoint, as in the Rust decision log.
func (b *CandidateSettingsBackend) logDecision(record map[string]any) {
	if b.EvalLogPath == "" {
		return
	}
	raw, err := json.Marshal(record)
	if err != nil {
		return
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	_ = appendDecision(b.EvalLogPath, append(raw, '\n'), 16<<20)
}

func appendDecision(path string, line []byte, limit int64) error {
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return err
	}
	file, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0600)
	if err != nil {
		return err
	}
	_, err = file.Write(line)
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	info, err := os.Stat(path)
	if err != nil || info.Size() <= limit {
		return err
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	tail := raw[len(raw)/2:]
	_, rest, _ := bytes.Cut(tail, []byte{'\n'})
	return os.WriteFile(path, rest, 0600)
}
