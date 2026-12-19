package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// rejectUnsupportedSteer is called under the current route's ownership lock.
// Qualified stable adapters cannot steer; they retain visible submissions and
// report rejection rather than submitting another prompt or claiming delivery.
func (b *StableRuntimeBackend) rejectUnsupportedSteer(ctx context.Context, task, runtime string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "prompt", "hidden", "queuedMessage")
	if err != nil {
		return nil, err
	}
	var prompt string
	value := bytes.TrimSpace(fields["prompt"])
	if len(value) == 0 || bytes.Equal(value, []byte("null")) || json.Unmarshal(value, &prompt) != nil {
		return nil, errors.New("invalid steer prompt")
	}
	var hidden bool
	if value, exists := fields["hidden"]; exists && (bytes.Equal(bytes.TrimSpace(value), []byte("null")) || json.Unmarshal(value, &hidden) != nil) {
		return nil, errors.New("invalid steer visibility")
	}
	if queued := bytes.TrimSpace(fields["queuedMessage"]); len(queued) > 0 && !bytes.Equal(queued, []byte("null")) && !storage.ValidQueuedMessage(queued) {
		return nil, errors.New("invalid queued steer")
	}
	var submissionID *string
	if !hidden {
		if b.Sessions == nil {
			return nil, errors.New("task state coordination unavailable")
		}
		// Boss identity and rotation are not yet owned by the Go fixture.
		snapshot, _, err := b.Sessions.BeginSessionUpdate(ctx, task)
		if err != nil {
			return nil, err
		}
		var managed bool
		_ = json.Unmarshal(snapshot["boss_managed"], &managed)
		if managed {
			return nil, errors.New("Boss-managed steering is unavailable")
		}
		now := uint64(time.Now().Unix())
		if b.Now != nil {
			now = b.Now()
		}
		queued := bytes.TrimSpace(fields["queuedMessage"])
		var identity struct {
			ID string `json:"id"`
		}
		if len(queued) == 0 || bytes.Equal(queued, []byte("null")) {
			newID := b.NewID
			if newID == nil {
				newID = runtimeUUID
			}
			identity.ID, err = newID()
			if err != nil {
				return nil, err
			}
			queued, err = json.Marshal(map[string]any{"id": identity.ID, "content": prompt, "created_at": now})
			if err != nil {
				return nil, err
			}
		} else if json.Unmarshal(queued, &identity) != nil {
			return nil, errors.New("invalid queued steer")
		}
		id, err := wireuuid.Normalize(identity.ID)
		if err != nil {
			return nil, err
		}
		pending, err := b.Sessions.RecordUserSteerSubmission(ctx, task, prompt, queued, false, now)
		if err != nil {
			return nil, err
		}
		b.Hub.BroadcastTaskStateChanged(nil)
		if !pending {
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		}
		submissionID = &id
	}
	payload, err := json.Marshal(map[string]any{"submissionId": submissionID, "message": prompt, "reason": "the stable runtime adapter cannot steer an executing turn", "reasonI18n": nil, "hidden": hidden})
	if err != nil {
		return nil, err
	}
	b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "steerRejected", Payload: payload}, true)
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
