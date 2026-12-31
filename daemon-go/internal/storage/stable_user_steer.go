package storage

import (
	"context"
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
	eligible := track != nil && userSteerProvider(track.columns.Provider) && a.stream.SupportsCapability(track.columns.Provider+"-user-steer-v1") && track.columns.ArchivedAt == nil && !track.columns.BossManaged && !track.reserved && !track.dirty && !track.cold && !track.ephemeral && !metadataBool(snapshot, "boss_managed")
	live.mu.Unlock()
	if !eligible {
		return false, ErrSessionWriteConflict
	}
	var turns []sessionFields
	if json.Unmarshal(snapshot["turns"], &turns) != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["status"]) != "running" || jsonString(turns[len(turns)-1]["id"]) != product {
		return false, nil
	}
	if !hidden {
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
	_ = conn.Close()
	if err != nil {
		return false, err
	}
	if stored == nil || *stored != attachment.row {
		return false, errors.New("stable runtime attachment owner changed")
	}
	action, err := json.Marshal(map[string]any{"op": "steer", "turnId": gate.active, "deliveryId": id, "input": map[string]any{"message": prompt, "hidden": hidden}})
	if err != nil {
		return false, err
	}
	ref := &runtimeipc.SessionRef{SessionID: stored.RuntimeSessionID, Generation: stored.Generation}
	receipt, err := owner.ExecuteOnce(ctx, id, ref, action)
	if err == nil && receipt.CommandID == id {
		fields, e := strictFields(receipt.Disposition, "state", "outcome")
		if e == nil {
			switch jsonString(fields["state"]) {
			case "rejected":
				return false, nil
			case "providerAccepted", "terminal":
				return true, nil
			}
		}
	}
	return false, errors.New("steer acceptance is uncertain; awaiting provider confirmation")
}
