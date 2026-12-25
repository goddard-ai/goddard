package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type agentAskOption struct {
	Label       string  `json:"label"`
	Description *string `json:"description,omitempty"`
}
type agentAskQuestion struct {
	ID          string           `json:"id"`
	Header      string           `json:"header"`
	Question    string           `json:"question"`
	Options     []agentAskOption `json:"options"`
	MultiSelect bool             `json:"multiSelect"`
}

func requiredString(raw json.RawMessage) (string, error) {
	var value *string
	if len(raw) == 0 || json.Unmarshal(raw, &value) != nil || value == nil {
		return "", errors.New("invalid agent question field")
	}
	return *value, nil
}

func agentAskQuestions(raw json.RawMessage) ([]agentAskQuestion, error) {
	var entries []json.RawMessage
	if len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &entries) != nil || len(entries) == 0 {
		return nil, errors.New("`ask` takes at least one question")
	}
	questions := make([]agentAskQuestion, 0, len(entries))
	for _, entry := range entries {
		fields, err := exactObject(entry, "id", "header", "question", "options", "multiSelect")
		if err != nil {
			return nil, err
		}
		id, err := requiredString(fields["id"])
		if err != nil {
			return nil, err
		}
		header, err := requiredString(fields["header"])
		if err != nil {
			return nil, err
		}
		question, err := requiredString(fields["question"])
		if err != nil {
			return nil, err
		}
		item := agentAskQuestion{ID: id, Header: header, Question: question, Options: []agentAskOption{}}
		if rawOptions, exists := fields["options"]; exists {
			var options []json.RawMessage
			if bytes.Equal(bytes.TrimSpace(rawOptions), []byte("null")) || json.Unmarshal(rawOptions, &options) != nil || options == nil {
				return nil, errors.New("invalid agent question options")
			}
			for _, rawOption := range options {
				option, err := exactObject(rawOption, "label", "description")
				if err != nil {
					return nil, err
				}
				label, err := requiredString(option["label"])
				if err != nil {
					return nil, err
				}
				var description *string
				if rawDescription, ok := option["description"]; ok && json.Unmarshal(rawDescription, &description) != nil {
					return nil, errors.New("invalid agent question description")
				}
				item.Options = append(item.Options, agentAskOption{Label: label, Description: description})
			}
		}
		if rawMulti, exists := fields["multiSelect"]; exists {
			var value *bool
			if json.Unmarshal(rawMulti, &value) != nil || value == nil {
				return nil, errors.New("invalid agent question selection mode")
			}
			item.MultiSelect = *value
		}
		questions = append(questions, item)
	}
	return questions, nil
}

func (b *StableRuntimeBackend) handleAgentAsk(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	// Only deferred host ingress can wait for a human without holding the
	// controller gate and blocking other forwarded commands.
	if request.StableIngress && !request.DeferredIngress {
		return nil, errors.New("agent questions are not yet available through stable host ingress")
	}
	if b.AgentAskEnabled == nil || !b.AgentAskEnabled() {
		return nil, errors.New("agent tools are disabled")
	}
	fields, err := exactObject(request.Command, "type", "questions")
	if err != nil {
		return nil, err
	}
	questions, err := agentAskQuestions(fields["questions"])
	if err != nil {
		return nil, err
	}
	target := agent
	if target == "" {
		target = request.SessionID
	}
	target, err = wireuuid.Normalize(target)
	if err != nil || target == nilTask {
		return nil, errors.New("`ask` needs a known task")
	}
	b.mu.Lock()
	route := b.routes[target]
	b.mu.Unlock()
	if route == nil || b.Hub == nil {
		return nil, errors.New("task has no running runtime to show the question")
	}
	recovery := runtimeipc.IngressRecoveryFromContext(ctx)
	id := ""
	if recovery == nil {
		newID := b.NewID
		if newID == nil {
			newID = runtimeUUID
		}
		id, err = newID()
		if err != nil {
			return nil, err
		}
		id, err = wireuuid.Normalize(id)
		if err != nil || id == nilTask {
			return nil, errors.New("invalid agent question identity")
		}
	} else if !request.StableIngress || !request.DeferredIngress || recovery.Request.RequestID != request.RequestID {
		return nil, errors.New("invalid agent question recovery")
	}
	questionJSON, err := json.Marshal(questions)
	if err != nil {
		return nil, err
	}
	var result <-chan json.RawMessage
	noProgress := false
	for {
		route.mu.Lock()
		b.mu.Lock()
		current := b.routes[target] == route
		b.mu.Unlock()
		if !current || request.StableIngress && request.RuntimeID != route.runtime {
			route.mu.Unlock()
			return nil, errors.New("agent question runtime was replaced")
		}
		_, sequence, active := b.Hub.AgentTurnObservation(target, route.runtime)
		catchUp := false
		verified := false
		verifiedTurn := ""
		if active {
			owner, ok := route.owner.(interface {
				RecoveryWorkingTurn(context.Context) (bool, error)
			})
			identified, hasIdentity := route.owner.(interface {
				RecoveryWorkingTurnID(context.Context) (string, error)
			})
			if ok || hasIdentity {
				var recovered bool
				var recoveryErr error
				if hasIdentity {
					turn, err := identified.RecoveryWorkingTurnID(ctx)
					recovered, recoveryErr = turn != "", err
					verifiedTurn = turn
				} else {
					recovered, recoveryErr = owner.RecoveryWorkingTurn(ctx)
				}
				if errors.Is(recoveryErr, storage.ErrWorkingTurnEventsPending) {
					pump := route.pump
					catchUp = pump != nil && pump.ctx != nil && pump.ctx.Err() == nil && !pump.stopped.Load()
					if !catchUp {
						route.mu.Unlock()
						return nil, recoveryErr
					}
				} else if recoveryErr != nil {
					route.mu.Unlock()
					return nil, recoveryErr
				} else if !recovered {
					route.mu.Unlock()
					return nil, errors.New("agent question requires a working turn")
				} else {
					verified = true
				}
			}
		}
		if !catchUp {
			if err := ctx.Err(); err != nil {
				route.mu.Unlock()
				return nil, err
			}
			if request.StableIngress && request.DeferredIngress {
				result, err = func() (<-chan json.RawMessage, error) {
					completion := runtimeipc.IngressCompletionFromContext(ctx)
					if completion == nil {
						return nil, errors.New("agent question completion is unavailable")
					}
					if !verified || verifiedTurn == "" {
						return nil, errors.New("agent question durable admission is unavailable")
					}
					gate, ok := route.owner.(interface {
						LockAgentAskPublication(context.Context) (func(), error)
					})
					if !ok {
						return nil, errors.New("agent question publication gate is unavailable")
					}
					unlock, err := gate.LockAgentAskPublication(ctx)
					if err != nil {
						return nil, err
					}
					if unlock == nil {
						return nil, errors.New("agent question publication gate is unavailable")
					}
					defer unlock()
					if recovery != nil {
						owner, ok := route.owner.(interface {
							ClaimPreparedAgentAsk(context.Context, string, *runtimeipc.InspectedIngress) (string, json.RawMessage, json.RawMessage, error)
						})
						if !ok {
							return nil, errors.New("agent question takeover is unavailable")
						}
						card, saved, intent, err := owner.ClaimPreparedAgentAsk(ctx, verifiedTurn, recovery)
						if err != nil {
							return nil, err
						}
						if card == "" && len(saved) == 0 {
							newID := b.NewID
							if newID == nil {
								newID = runtimeUUID
							}
							id, err = newID()
							if err != nil {
								return nil, err
							}
							id, err = wireuuid.Normalize(id)
							if err != nil || id == nilTask {
								return nil, errors.New("invalid agent question identity")
							}
							preparer, ok := route.owner.(interface {
								PrepareAgentAskCard(context.Context, string, string, string, json.RawMessage) error
							})
							if !ok {
								return nil, errors.New("agent question durable admission is unavailable")
							}
							if err := preparer.PrepareAgentAskCard(ctx, request.RequestID, verifiedTurn, "agent-ask-"+id, questionJSON); err != nil {
								return nil, err
							}
						} else {
							if !strings.HasPrefix(card, "agent-ask-") || !bytes.Equal(saved, questionJSON) {
								return nil, errors.New("agent question recovery payload changed")
							}
							id = strings.TrimPrefix(card, "agent-ask-")
						}
						if len(intent) != 0 {
							var saved struct {
								Result struct {
									Outcome json.RawMessage `json:"outcome"`
								} `json:"result"`
							}
							if json.Unmarshal(intent, &saved) != nil || len(saved.Result.Outcome) == 0 {
								return nil, errors.New("agent question answer requires reconciliation")
							}
							return b.Hub.ResumeAnsweredAgentAsk(target, route.runtime, card, saved.Result.Outcome, sequence, completion.Done())
						}
					} else {
						owner, ok := route.owner.(interface {
							PrepareAgentAskCard(context.Context, string, string, string, json.RawMessage) error
						})
						if !ok {
							return nil, errors.New("agent question durable admission is unavailable")
						}
						if err := owner.PrepareAgentAskCard(ctx, request.RequestID, verifiedTurn, "agent-ask-"+id, questionJSON); err != nil {
							return nil, err
						}
					}
					if err := ctx.Err(); err != nil {
						return nil, err
					}
					return b.Hub.ParkDurableAgentAsk(target, route.runtime, "agent-ask-"+id, questionJSON, sequence, completion.Done())
				}()
			} else if verified {
				result, err = b.Hub.ParkVerifiedAgentAsk(target, route.runtime, "agent-ask-"+id, questionJSON, sequence)
			} else {
				result, err = b.Hub.ParkAgentAsk(target, route.runtime, "agent-ask-"+id, questionJSON)
			}
			route.mu.Unlock()
			break
		}
		if noProgress {
			route.mu.Unlock()
			return nil, storage.ErrWorkingTurnEventsPending
		}
		route.mu.Unlock()
		// Poll outside the route gate; pollRuntimeExpected reacquires it and
		// refuses a replaced owner. The normal pump uses the same path.
		page, pollErr := b.pollRuntimeExpected(ctx, target, route.runtime, route)
		if pollErr != nil {
			return nil, pollErr
		}
		noProgress = !page.Committed
	}
	if err != nil {
		return nil, err
	}
	var outcome json.RawMessage
	select {
	case outcome = <-result:
	case <-ctx.Done():
		if !b.Hub.CancelClaimedAgentAsk(target, route.runtime, "agent-ask-"+id) {
			b.Hub.ResolveAgentAsk(target, route.runtime, "agent-ask-"+id, json.RawMessage(`{"type":"cancelled"}`))
		}
		outcome = <-result
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentAskResult", "outcome": outcome}})
}

func (b *StableRuntimeBackend) tryResolveAgentAsk(ctx context.Context, request transport.Request, kind string) (bool, error) {
	names := []string{"type", "requestId"}
	if kind == "respondUserInput" {
		names = append(names, "answers")
	}
	if kind == "clarifyUserInput" {
		names = append(names, "content")
	}
	fields, err := exactObject(request.Command, names...)
	if err != nil {
		return false, err
	}
	id, err := requiredString(fields["requestId"])
	if err != nil {
		return false, err
	}
	if !strings.HasPrefix(id, "agent-ask-") {
		return false, nil
	}
	var outcome any
	switch kind {
	case "cancelUserInput":
		outcome = map[string]any{"type": "cancelled"}
	case "clarifyUserInput":
		content, err := requiredString(fields["content"])
		if err != nil {
			return false, err
		}
		outcome = map[string]any{"type": "clarified", "content": content}
	case "respondUserInput":
		var rows []json.RawMessage
		raw := fields["answers"]
		if len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &rows) != nil || rows == nil {
			return false, errors.New("invalid agent question answers")
		}
		answers := make([]map[string]any, 0, len(rows))
		for _, row := range rows {
			fields, err := exactObject(row, "questionId", "answers")
			if err != nil {
				return false, err
			}
			questionID, err := requiredString(fields["questionId"])
			if err != nil {
				return false, err
			}
			var values []json.RawMessage
			if len(fields["answers"]) == 0 || bytes.Equal(bytes.TrimSpace(fields["answers"]), []byte("null")) || json.Unmarshal(fields["answers"], &values) != nil || values == nil {
				return false, errors.New("invalid agent question answers")
			}
			chosen := make([]string, 0, len(values))
			for _, raw := range values {
				value, err := requiredString(raw)
				if err != nil {
					return false, err
				}
				chosen = append(chosen, value)
			}
			answers = append(answers, map[string]any{"questionId": questionID, "answers": chosen})
		}
		outcome = map[string]any{"type": "answers", "answers": answers}
	default:
		return false, nil
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return false, err
	}
	runtime, err := wireuuid.Normalize(request.RuntimeID)
	if err != nil {
		return false, err
	}
	encoded, err := json.Marshal(outcome)
	if err != nil {
		return false, err
	}
	if b.Hub == nil {
		return false, errors.New("agent question service is unavailable")
	}
	claim, durable, found := b.Hub.ClaimAgentAskReply(task, runtime, id)
	if !found {
		return true, errors.New("agent question is no longer awaiting an answer")
	}
	var resolved bool
	var completion <-chan error
	if durable {
		b.mu.Lock()
		route := b.routes[task]
		b.mu.Unlock()
		if route == nil {
			b.Hub.AbortAgentAskReply(claim)
			return true, errors.New("agent question runtime is unavailable")
		}
		route.mu.Lock()
		b.mu.Lock()
		current := b.routes[task] == route && route.runtime == runtime
		b.mu.Unlock()
		owner, ok := route.owner.(interface {
			RecoveryWorkingTurnID(context.Context) (string, error)
			RecordAgentAskAnswerIntent(context.Context, string, string, json.RawMessage) error
		})
		if !current || !ok {
			route.mu.Unlock()
			b.Hub.AbortAgentAskReply(claim)
			return true, errors.New("agent question runtime requires reconciliation")
		}
		turn, err := owner.RecoveryWorkingTurnID(ctx)
		if err != nil || turn == "" {
			route.mu.Unlock()
			b.Hub.AbortAgentAskReply(claim)
			return true, errors.New("agent question turn requires reconciliation")
		}
		forwarded, err := json.Marshal(map[string]any{"outcome": "completed", "result": map[string]any{"type": "agentAskResult", "outcome": json.RawMessage(encoded)}})
		if err != nil {
			route.mu.Unlock()
			b.Hub.AbortAgentAskReply(claim)
			return true, err
		}
		err = owner.RecordAgentAskAnswerIntent(ctx, turn, id, forwarded)
		route.mu.Unlock()
		if err != nil {
			return true, err
		}
		resolved, completion = b.Hub.CompleteAgentAskReply(claim, encoded)
	} else {
		resolved, completion = b.Hub.ResolveAgentAskForReply(task, runtime, id, encoded)
	}
	if !resolved {
		return true, errors.New("agent question changed during answer")
	}
	if resolved && completion != nil {
		select {
		case err := <-completion:
			if err != nil {
				return true, err
			}
		case <-ctx.Done():
			return true, ctx.Err()
		}
	}
	return resolved, nil
}
