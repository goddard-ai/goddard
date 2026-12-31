package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func userSteerProvider(provider string) bool {
	return oneOf(provider, "codex", "devin", "goose", "cursor", "antigravity", "kimi", "grok", "amp", "claude", "pi", "ohMyPi", "deepSeek", "openCode", "copilot", "muse")
}

func (a *ManagedStableAttachment) SupportsUserSteer(provider string) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	return !a.closed && a.stream != nil && userSteerProvider(provider) && a.stream.SupportsCapability(provider+"-user-steer-v1")
}

// The delivery ID also names the host command. Replaying the same queued
// submission cannot issue a second turn/steer while acceptance is in flight.
// An ambiguous response is never reported as a rejection: the host may
// still publish the original acceptance on its ordered event stream.
func (a *ManagedStableAttachment) SubmitUserSteer(ctx context.Context, delivery, prompt string, hidden bool) (bool, error) {
	return a.submitUserSteer(ctx, SubmittedPrompt{MessageID: delivery, Message: prompt, Hidden: hidden}, nil)
}

type EmployeeSteerDelivery struct {
	Turn      string
	Transport string // provider envelope, empty for an unwrapped human prompt
	Accepted  bool
	Rejected  bool
}

type ComposerSteerReceipt func(context.Context, *sql.Conn, EmployeeSteerDelivery) error

func (a *ManagedStableAttachment) SubmitComposerSteer(ctx context.Context, delivery, prompt, sender string, receipt ComposerSteerReceipt) (bool, error) {
	if receipt == nil {
		return false, errors.New("employee steer authority is missing")
	}
	return a.submitUserSteer(ctx, SubmittedPrompt{MessageID: delivery, Message: prompt, SentByTask: &sender}, receipt)
}

func (a *ManagedStableAttachment) submitUserSteer(ctx context.Context, input SubmittedPrompt, composer ComposerSteerReceipt) (bool, error) {
	delivery, prompt, hidden := input.MessageID, input.Message, input.Hidden
	sender := ""
	if input.SentByTask != nil {
		sender = *input.SentByTask
	}
	id, err := wireuuid.Normalize(delivery)
	if err != nil || id != delivery || id == "00000000-0000-0000-0000-000000000000" {
		return false, errors.New("invalid steer identity")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || a.closed || a.manager == nil || a.attachment == nil || a.stream == nil {
		return false, errors.New("user steering is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return false, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	gate := attachment.gate
	product := attachment.state.RuntimeTurnProducts[gate.active]
	if attachment.stopped || gate.terminated || gate.active == "" || product == "" || len(gate.cancelling) > 0 || len(gate.inherited) > 0 || gate.releasePending || a.switchStopConfirmed || a.localHold {
		return false, nil
	}
	live := attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	live.mu.Lock()
	track := live.updates[a.taskID]
	snapshot := live.sessions[a.taskID]
	employee := composer != nil
	eligible := track != nil && track.columns.ArchivedAt == nil && track.columns.BossManaged == employee &&
		!track.reserved && !track.dirty && !track.cold && !track.ephemeral && metadataBool(snapshot, "boss_managed") == employee
	supported := eligible && userSteerProvider(track.columns.Provider) && a.stream.SupportsCapability(track.columns.Provider+"-user-steer-v1")
	live.mu.Unlock()
	if employee && eligible && !supported {
		return false, nil
	}
	if composer != nil && (!sessionDetailLoaded(snapshot) || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "quarantined")) {
		return false, ErrSessionWriteConflict
	}
	if !supported {
		return false, ErrSessionWriteConflict
	}
	var turns []sessionFields
	if json.Unmarshal(snapshot["turns"], &turns) != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["status"]) != "running" || jsonString(turns[len(turns)-1]["id"]) != product {
		return false, nil
	}
	if composer != nil && hidden {
		// Recheck the exact head, sender, content and trigger after taking
		// the live write lock. An open turn is expected for this delivery.
		var queue []sessionFields
		if json.Unmarshal(snapshot["queued_messages"], &queue) != nil {
			return false, ErrAgentQueueRetry
		}
		if err := validateAgentQueueSubmission(input, queue, nil, ""); err != nil {
			return false, err
		}
	} else if composer != nil {
		queue, err := savedQueue(snapshot)
		if err != nil {
			return false, err
		}
		for _, item := range queue {
			if item.id == id {
				return false, errors.New("employee steer conflicts with a queued message")
			}
		}
	} else if !hidden {
		queue, err := savedQueue(snapshot)
		if err != nil {
			return false, err
		}
		found := false
		for _, item := range queue {
			if item.id == id {
				entry, ok := decodeQueuedMessage(item.raw)
				if !ok || entry["source"] != nil || entry["hidden"] == true || entry["content"] != prompt {
					return false, errors.New("queued steer was changed")
				}
				found = true
				break
			}
		}
		if !found {
			return false, errors.New("queued steer is no longer pending")
		}
	}
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	if composer != nil {
		defer conn.Close()
	} else {
		_ = conn.Close()
	}
	if err != nil {
		return false, err
	}
	if stored == nil || *stored != attachment.row {
		return false, errors.New("stable runtime attachment owner changed")
	}
	transport := ""
	if sender != "" && sender != a.taskID {
		transport = agentPromptEnvelope(a.taskID, live.agentPromptSender(sender), prompt)
		prompt = transport
	}
	action, err := json.Marshal(map[string]any{"op": "steer", "turnId": gate.active, "deliveryId": id, "input": map[string]any{"message": prompt, "hidden": hidden}})
	if err != nil {
		return false, err
	}
	ref := &runtimeipc.SessionRef{SessionID: stored.RuntimeSessionID, Generation: stored.Generation}
	steer := EmployeeSteerDelivery{Turn: product, Transport: transport}
	if composer != nil {
		var exists bool
		if err := conn.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?)", id).Scan(&exists); err != nil {
			return false, err
		}
		if exists {
			return false, errors.New("employee steer conflicts with an existing message")
		}
		if err := composer(ctx, conn, steer); err != nil {
			return false, err
		}
	}
	receipt, err := owner.ExecuteOnce(ctx, id, ref, action)
	if err == nil && receipt.CommandID == id {
		switch steerDeliveryState(receipt.Disposition) {
		case "rejected":
			if hidden && composer != nil {
				steer.Rejected = true
				return false, composer(context.WithoutCancel(ctx), conn, steer)
			}
			if composer != nil {
				// Intent is durable. Never enqueue the same interrupt again.
				return false, errors.New("the provider rejected the employee steer")
			}
			return false, nil
		case "providerAccepted":
			if composer != nil {
				steer.Accepted = true
				return true, composer(context.WithoutCancel(ctx), conn, steer)
			}
			return true, nil
		}
	}
	if composer != nil && hidden {
		return false, ErrReportSteerPending
	}
	return false, errors.New("steer acceptance is uncertain; awaiting provider confirmation")
}
