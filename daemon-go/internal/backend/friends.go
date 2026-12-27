package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type FriendsBackend struct {
	Store    *friends.Store
	Fallback transport.RequestBackend
}

func (b *FriendsBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	var key string
	switch kind {
	case "getFriends":
	case "setFriendDisplayName":
		key = "name"
	case "withdrawFriendRequest":
		key = "nodeId"
	default:
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("friends requires a desktop client")
	}
	if kind == "getFriends" {
		if _, err := exactObject(request.Command, "type"); err != nil {
			return nil, err
		}
		state, err := b.Store.State()
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "friends", "state": state}})
	}
	fields, err = exactObject(request.Command, "type", key)
	if err != nil {
		return nil, err
	}
	var value *string
	if json.Unmarshal(fields[key], &value) != nil || value == nil {
		return nil, errors.New("invalid friend field")
	}
	if kind == "setFriendDisplayName" {
		err = b.Store.SetDisplayName(*value)
	} else {
		err = b.Store.Withdraw(*value)
	}
	if err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
