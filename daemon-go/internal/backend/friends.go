package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type FriendsBackend struct {
	RenameSessions func(context.Context, string, string) error
	renameMu       sync.Mutex
	Store          *friends.Store
	Network        *friends.Network
	Fallback       transport.RequestBackend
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
	case "watchFriendSession", "unwatchFriendSession", "friendSyncNow", "friendSyncAlertAction", "sendFileToFriend", "sendMessageToFriend", "cancelTransfer", "disableFriendSync", "enableFriendSync", "syncProjectWithFriend", "unshareProjectWithFriend", "shareProjectWithFriend", "setFriendSessionSharing", "getFriendSessions", "setFriendNickname", "sendFriendRequest", "respondFriendRequest", "probeFriend", "getFriends", "setFriendSyncConfig", "getFriendSyncBranches":
	case "setFriendDisplayName":
		key = "name"
	case "withdrawFriendRequest", "removeFriend":
		key = "nodeId"
	default:
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("friends requires a desktop client")
	}
	switch kind {
	case "sendFileToFriend":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		fields, err := exactObject(request.Command, "type", "path", "nodeId", "note", "title")
		var peer, path string
		if err != nil || requiredWorkspaceString(fields, "nodeId", &peer) != nil || requiredWorkspaceString(fields, "path", &path) != nil {
			return nil, errors.New("invalid friend file transfer")
		}
		var title, note *string
		for key, dst := range map[string]**string{"title": &title, "note": &note} {
			if raw := fields[key]; raw != nil && json.Unmarshal(raw, dst) != nil {
				return nil, errors.New("invalid file transfer " + key)
			}
		}
		if err = b.Network.SendFile(ctx, peer, path, title, note); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "cancelTransfer":
		fields, err := exactObject(request.Command, "type", "transferId")
		var id string
		if err != nil || requiredWorkspaceString(fields, "transferId", &id) != nil {
			return nil, errors.New("invalid transfer id")
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		if err = b.Store.CancelTransfer(id); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "sendMessageToFriend", "sendFriendRequest", "respondFriendRequest", "probeFriend":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		if err := b.peer(ctx, request.Command, kind); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "friendSyncNow", "friendSyncAlertAction":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		idKey, argKey := "linkId", "branch"
		if kind == "friendSyncAlertAction" {
			idKey, argKey = "alertId", "action"
		}
		fields, err := exactObject(request.Command, "type", idKey, argKey)
		var id, arg string
		if err != nil || requiredWorkspaceString(fields, idKey, &id) != nil || requiredWorkspaceString(fields, argKey, &arg) != nil || id == "" || arg == "" {
			return nil, errors.New("invalid friend sync command")
		}
		if kind == "friendSyncNow" {
			err = b.Network.SyncNow(id, arg)
		} else {
			err = b.Network.AlertAction(id, arg)
		}
		if err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "disableFriendSync":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		fields, err := exactObject(request.Command, "type", "linkId")
		var id string
		if err != nil || requiredWorkspaceString(fields, "linkId", &id) != nil || id == "" {
			return nil, errors.New("invalid sync link id")
		}
		if err = b.Network.DisableSync(id); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "enableFriendSync", "syncProjectWithFriend", "unshareProjectWithFriend", "shareProjectWithFriend", "setFriendSessionSharing":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		var peer, origin, path string
		if kind == "unshareProjectWithFriend" || kind == "enableFriendSync" {
			fields, err := exactObject(request.Command, "type", "nodeId", "originUrl")
			if err != nil || requiredWorkspaceString(fields, "nodeId", &peer) != nil || requiredWorkspaceString(fields, "originUrl", &origin) != nil {
				return nil, errors.New("invalid project share")
			}
			if kind == "enableFriendSync" {
				err = b.Network.EnableSync(ctx, peer, origin)
			} else {
				err = b.Network.Unshare(peer, origin)
			}
			if err != nil {
				return nil, err
			}
		} else if kind == "shareProjectWithFriend" || kind == "syncProjectWithFriend" {
			fields, err := exactObject(request.Command, "type", "nodeId", "projectPath")
			if err != nil || requiredWorkspaceString(fields, "nodeId", &peer) != nil || requiredWorkspaceString(fields, "projectPath", &path) != nil {
				return nil, errors.New("invalid project share")
			}
			if kind == "syncProjectWithFriend" {
				err = b.Network.SyncProject(ctx, peer, path)
			} else {
				err = b.Network.Share(ctx, peer, path)
			}
			if err != nil {
				return nil, err
			}
		} else {
			fields, err := exactObject(request.Command, "type", "nodeId", "originUrl", "enabled")
			var enabled *bool
			if err != nil || requiredWorkspaceString(fields, "nodeId", &peer) != nil || requiredWorkspaceString(fields, "originUrl", &origin) != nil || json.Unmarshal(fields["enabled"], &enabled) != nil || enabled == nil {
				return nil, errors.New("invalid session sharing configuration")
			}
			if err = b.Network.SetSessionSharing(peer, origin, *enabled); err != nil {
				return nil, err
			}
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "watchFriendSession", "unwatchFriendSession":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		keys := []string{"type", "sessionId"}
		if kind == "watchFriendSession" {
			keys = append(keys, "nodeId", "originUrl")
		}
		fields, err := exactObject(request.Command, keys...)
		var id, peer, origin string
		if err != nil || requiredWorkspaceString(fields, "sessionId", &id) != nil {
			return nil, errors.New("invalid friend session")
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		if kind == "unwatchFriendSession" {
			b.Network.Unwatch(id)
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		}
		if requiredWorkspaceString(fields, "nodeId", &peer) != nil || requiredWorkspaceString(fields, "originUrl", &origin) != nil {
			return nil, errors.New("invalid friend session")
		}
		snapshot, err := b.Network.Watch(ctx, peer, origin, id)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "friendSession", "session": snapshot}})
	case "getFriendSessions":
		if b.Network == nil {
			return nil, errors.New("friend transport unavailable")
		}
		fields, err := exactObject(request.Command, "type", "nodeId", "originUrl")
		if err != nil {
			return nil, err
		}
		var peer, origin string
		if requiredWorkspaceString(fields, "nodeId", &peer) != nil || requiredWorkspaceString(fields, "originUrl", &origin) != nil {
			return nil, errors.New("invalid friend session request")
		}
		sessions, err := b.Network.Sessions(ctx, peer, origin)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "friendSessions", "sessions": sessions}})
	case "setFriendNickname":
		fields, err := exactObject(request.Command, "type", "nodeId", "nickname")
		if err != nil {
			return nil, err
		}
		var peer *string
		var nickname string
		if json.Unmarshal(fields["nodeId"], &peer) != nil || peer == nil || fields["nickname"] != nil && json.Unmarshal(fields["nickname"], &nickname) != nil {
			return nil, errors.New("invalid friend nickname")
		}
		// Serialize the document and catalog writes so concurrent edits finish
		// with the same label in both stores.
		b.renameMu.Lock()
		defer b.renameMu.Unlock()
		label, err := b.Store.SetNickname(*peer, nickname)
		if err != nil {
			return nil, err
		}
		if b.RenameSessions != nil {
			if err := b.RenameSessions(ctx, *peer, label); err != nil {
				return nil, err
			}
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	case "getFriends":
		if _, err := exactObject(request.Command, "type"); err != nil {
			return nil, err
		}
		state, err := b.Store.State()
		if err != nil {
			return nil, err
		}
		if b.Network != nil {
			go b.Network.Start()
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "friends", "state": state}})
	}
	if kind == "getFriendSyncBranches" || kind == "setFriendSyncConfig" {
		return b.sync(ctx, request.Command, kind)
	}
	fields, err = exactObject(request.Command, "type", key)
	if err != nil {
		return nil, err
	}
	var value *string
	if json.Unmarshal(fields[key], &value) != nil || value == nil {
		return nil, errors.New("invalid friend field")
	}
	switch kind {
	case "removeFriend":
		err = b.Store.Remove(*value)
	case "setFriendDisplayName":
		err = b.Store.SetDisplayName(*value)
	case "withdrawFriendRequest":
		err = b.Store.Withdraw(*value)
	}
	if err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func (b *FriendsBackend) sync(ctx context.Context, cmd json.RawMessage, kind string) (json.RawMessage, error) {
	keys := []string{"type", "linkId"}
	if kind == "setFriendSyncConfig" {
		keys = append(keys, "autoPush", "enabledBranches")
	}
	fields, err := exactObject(cmd, keys...)
	if err != nil {
		return nil, err
	}
	var id *string
	if json.Unmarshal(fields["linkId"], &id) != nil || id == nil {
		return nil, errors.New("invalid sync link id")
	}
	if kind == "setFriendSyncConfig" {
		var auto *bool
		var names []*string
		if json.Unmarshal(fields["autoPush"], &auto) != nil || auto == nil || json.Unmarshal(fields["enabledBranches"], &names) != nil || names == nil {
			return nil, errors.New("invalid sync configuration")
		}
		enabled := make([]string, len(names))
		for i, name := range names {
			if name == nil {
				return nil, errors.New("invalid branch name")
			}
			enabled[i] = *name
		}
		if err := b.Store.SetSyncConfig(*id, *auto, enabled); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	repo, err := b.Store.SyncRepository(*id)
	if err != nil {
		return nil, err
	}
	out, err := branchRequired(ctx, repo, "for-each-ref", "--format=%(refname:short)", "refs/heads")
	if err != nil {
		return nil, err
	}
	names := []string{}
	if out != "" {
		names = strings.Split(out, "\n")
	}
	def, err := FriendDefaultBranch(ctx, repo)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "friendSyncBranches", "linkId": *id, "branches": names, "defaultBranch": def}})
}

func FriendDefaultBranch(ctx context.Context, repo string) (*string, error) {
	remote, err := branchOptional(ctx, repo, "symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD")
	if err != nil {
		return nil, err
	}
	if remote != nil {
		if name, ok := strings.CutPrefix(*remote, "origin/"); ok {
			return &name, nil
		}
	}
	current, err := branchRequired(ctx, repo, "branch", "--show-current")
	if err != nil {
		return nil, err
	}
	if current != "" {
		return &current, nil
	}
	for _, name := range []string{"main", "master"} {
		rev, err := branchOptional(ctx, repo, "rev-parse", "--verify", "--quiet", "refs/heads/"+name)
		if err != nil {
			return nil, err
		}
		if rev != nil {
			return &name, nil
		}
	}
	return nil, nil
}

func (b *FriendsBackend) peer(ctx context.Context, cmd json.RawMessage, kind string) error {
	keys := []string{"type", "nodeId"}
	switch kind {
	case "sendMessageToFriend":
		keys = append(keys, "text")
	case "sendFriendRequest":
		keys = []string{"type", "code", "name"}
	case "respondFriendRequest":
		keys = append(keys, "accept")
	}
	fields, err := exactObject(cmd, keys...)
	if err != nil {
		return err
	}
	if kind == "sendFriendRequest" {
		var code, name *string
		if json.Unmarshal(fields["code"], &code) != nil || code == nil || json.Unmarshal(fields["name"], &name) != nil || name == nil {
			return errors.New("invalid friend request")
		}
		return b.Network.Request(ctx, *code, *name)
	}
	var node *string
	if json.Unmarshal(fields["nodeId"], &node) != nil || node == nil {
		return errors.New("invalid friend id")
	}
	if kind == "sendMessageToFriend" {
		var text string
		if requiredWorkspaceString(fields, "text", &text) != nil {
			return errors.New("invalid friend message")
		}
		return b.Network.SendChat(ctx, *node, text)
	}
	if kind == "probeFriend" {
		return b.Network.Probe(ctx, *node)
	}
	var accept *bool
	if json.Unmarshal(fields["accept"], &accept) != nil || accept == nil {
		return errors.New("invalid friend decision")
	}
	return b.Network.Respond(*node, *accept)
}
