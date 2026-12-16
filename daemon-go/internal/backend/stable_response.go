package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type stableRequestResponder interface {
	ResolvePendingRequest(context.Context, string, string, string, string, []storage.StableInputAnswer) error
}

func (b *StableRuntimeBackend) handleStableResponse(ctx context.Context, route *stableStopRoute, request transport.Request, kind string) (json.RawMessage, error) {
	names := []string{"type", "requestId"}
	if kind == "respond" {
		names = append(names, "optionId")
	}
	if kind == "respondUserInput" {
		names = append(names, "answers")
	}
	fields, err := exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	var id, option *string
	if json.Unmarshal(fields["requestId"], &id) != nil || id == nil {
		return nil, errors.New("invalid runtime request identity")
	}
	var answers []storage.StableInputAnswer
	if kind == "respond" {
		if json.Unmarshal(fields["optionId"], &option) != nil || option == nil {
			return nil, errors.New("invalid runtime response option")
		}
	} else if kind == "respondUserInput" {
		var rows []json.RawMessage
		if raw := bytes.TrimSpace(fields["answers"]); len(raw) == 0 || bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, &rows) != nil || rows == nil {
			return nil, errors.New("invalid runtime input answers")
		}
		for _, row := range rows {
			values, e := exactObject(row, "questionId", "answers")
			if e != nil {
				return nil, e
			}
			var question *string
			var rawAnswers []json.RawMessage
			if json.Unmarshal(values["questionId"], &question) != nil || question == nil || json.Unmarshal(values["answers"], &rawAnswers) != nil || rawAnswers == nil {
				return nil, errors.New("invalid runtime input answer")
			}
			chosen := make([]string, 0, len(rawAnswers))
			for _, raw := range rawAnswers {
				var answer *string
				if json.Unmarshal(raw, &answer) != nil || answer == nil {
					return nil, errors.New("invalid runtime input answer")
				}
				chosen = append(chosen, *answer)
			}
			answers = append(answers, storage.StableInputAnswer{QuestionID: *question, Answers: chosen})
		}
	}
	responder, ok := route.owner.(stableRequestResponder)
	if !ok {
		return nil, errors.New("stable runtime cannot answer requests")
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	command, err := newID()
	if err != nil {
		return nil, err
	}
	choice := ""
	if option != nil {
		choice = *option
	}
	if err = responder.ResolvePendingRequest(ctx, *id, command, kind, choice, answers); err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
