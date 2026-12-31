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

// Queue visible user input before dispatch. Only a confirmed host event
// consumes the queue entry and publishes acceptance.
func (b *StableRuntimeBackend) handleUserSteer(ctx context.Context, task, runtime string, route *stableStopRoute, raw json.RawMessage) (json.RawMessage, error) {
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
		pending, err := b.Sessions.RecordOrdinaryUserSteerSubmission(ctx, task, prompt, queued, now)
		if err != nil {
			return nil, err
		}
		b.Hub.BroadcastTaskStateChanged(nil)
		if !pending {
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		}
		submissionID = &id
	}
	reason := "the stable runtime adapter cannot steer an executing turn"
	if route.userSteer {
		delivery := ""
		if submissionID != nil {
			delivery = *submissionID
		} else {
			delivery, err = runtimeUUID()
			if err != nil {
				return nil, err
			}
		}
		owner, ok := route.owner.(interface {
			SubmitUserSteer(context.Context, string, string, bool) (bool, error)
		})
		if !ok {
			return nil, errors.New("user steer runtime was replaced")
		}
		accepted, err := owner.SubmitUserSteer(ctx, delivery, prompt, hidden)
		if err != nil {
			return nil, err
		}
		if accepted {
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		}
		reason = "The provider could not steer the current turn"
	}
	payload, err := json.Marshal(map[string]any{"submissionId": submissionID, "message": prompt, "reason": reason, "reasonI18n": nil, "hidden": hidden})
	if err != nil {
		return nil, err
	}
	b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "steerRejected", Payload: payload}, true)
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
