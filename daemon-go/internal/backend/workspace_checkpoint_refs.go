package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type workspaceCheckpointRef struct {
	kind  string
	count uint64
	sha   string
}

func (r workspaceCheckpointRef) name(session string) string {
	return workspaceTurnRefPrefix(session) + r.kind + strconv.FormatUint(r.count, 10)
}

func listWorkspaceCheckpointRefs(ctx context.Context, cwd, session string) ([]workspaceCheckpointRef, error) {
	prefix := workspaceTurnRefPrefix(session)
	raw, err := gitPanelOptional(ctx, cwd, "for-each-ref", "--format=%(refname)%09%(objectname)", prefix+"*")
	if err != nil || raw == nil {
		return nil, err
	}
	var refs []workspaceCheckpointRef
	for _, line := range strings.Split(*raw, "\n") {
		name, sha, ok := strings.Cut(line, "\t")
		if !ok {
			continue
		}
		suffix, ok := strings.CutPrefix(name, prefix)
		if !ok {
			continue
		}
		var kind string
		for _, candidate := range []string{"start-", "diff-", "base-"} {
			if tail, ok := strings.CutPrefix(suffix, candidate); ok {
				kind, suffix = candidate, tail
				break
			}
		}
		count, err := strconv.ParseUint(suffix, 10, 64)
		if err == nil && suffix == strconv.FormatUint(count, 10) {
			refs = append(refs, workspaceCheckpointRef{kind, count, sha})
		}
	}
	return refs, nil
}

func checkpointSessionField(fields map[string]json.RawMessage, key string) (string, error) {
	var id string
	if err := requiredWorkspaceString(fields, key, &id); err != nil {
		return "", err
	}
	return wireuuid.Normalize(id)
}

func (b *WorkspaceFileBackend) workspaceCheckpointRefMutation(ctx context.Context, cwd, action string, encodedSize int, fields map[string]json.RawMessage) (json.RawMessage, error) {
	ack := func() (json.RawMessage, error) {
		return workspaceResult(map[string]any{"type": "ack"})
	}
	var source, target string
	var retain, through uint64
	var err error
	if action == "copySessionRefs" {
		source, err = checkpointSessionField(fields, "source_session_id")
		if err != nil {
			return nil, err
		}
		target, err = checkpointSessionField(fields, "target_session_id")
		if err != nil {
			return nil, err
		}
		through, err = workspaceHistoryIndex(fields["through_turn_count"])
	} else {
		source, err = checkpointSessionField(fields, "session_id")
		if err != nil {
			return nil, err
		}
		if action == "deleteTurnRefsAfter" {
			retain, err = workspaceHistoryIndex(fields["retained_turn_count"])
			if err != nil {
				return nil, err
			}
			through, err = workspaceHistoryIndex(fields["previous_turn_count"])
		}
	}
	if err != nil {
		return nil, err
	}
	if action == "deleteTurnRefsAfter" && retain >= through {
		return ack()
	}

	inside, err := gitPanelOptional(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil {
		return nil, err
	}
	if inside == nil {
		return ack()
	}
	cwd, release, err := b.checkpointCaptures.acquire(ctx, cwd, true, encodedSize)
	if err != nil {
		return nil, err
	}
	defer release()
	refs, err := listWorkspaceCheckpointRefs(ctx, cwd, source)
	if err != nil {
		return nil, err
	}
	var commands strings.Builder
	for _, ref := range refs {
		switch action {
		case "copySessionRefs":
			if ref.count <= through && (ref.count > 0 || ref.kind == "") {
				fmt.Fprintf(&commands, "option no-deref\nupdate %s %s\n", ref.name(target), ref.sha)
			}
		case "deleteTurnRefsAfter":
			if ref.count > retain && ref.count <= through {
				fmt.Fprintf(&commands, "option no-deref\ndelete %s %s\n", ref.name(source), ref.sha)
			}
		case "deleteSessionRefs":
			fmt.Fprintf(&commands, "option no-deref\ndelete %s %s\n", ref.name(source), ref.sha)
		}
	}
	if commands.Len() != 0 {
		if err := updateWorkspaceCheckpointRefs(ctx, cwd, commands.String()); err != nil {
			return nil, err
		}
	}
	return ack()
}
