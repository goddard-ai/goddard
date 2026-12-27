package backend

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type workspaceCheckpointFile struct {
	Path string `json:"path"`
	gitPanelCount
}

type workspaceCheckpoint struct {
	TurnCount uint64                    `json:"turn_count"`
	GitRef    string                    `json:"git_ref"`
	Status    string                    `json:"status"`
	Files     []workspaceCheckpointFile `json:"files"`
	gitPanelCount
	CreatedAt int64 `json:"created_at"`
}

func (b *WorkspaceFileBackend) captureTurnEndOperation(ctx context.Context, cwd, session string, count uint64, encodedSize int, fields map[string]json.RawMessage) (json.RawMessage, error) {
	var untouched bool
	if raw := fields["untouched"]; raw != nil && (string(raw) == "null" || json.Unmarshal(raw, &untouched) != nil) {
		return nil, errors.New("invalid untouched checkpoint flag")
	}
	var requested *storage.TurnCheckpointIdentity
	if raw := fields["identity"]; raw != nil && string(raw) != "null" {
		identity, err := exactObject(raw, "turn_id", "history_generation")
		if err != nil {
			return nil, err
		}
		var turnID string
		if err := requiredWorkspaceString(identity, "turn_id", &turnID); err != nil {
			return nil, err
		}
		turnID, err = wireuuid.Normalize(turnID)
		if err != nil {
			return nil, err
		}
		var generation *uint64
		if json.Unmarshal(identity["history_generation"], &generation) != nil || generation == nil {
			return nil, errors.New("invalid checkpoint identity generation")
		}
		requested = &storage.TurnCheckpointIdentity{TurnID: turnID, HistoryGeneration: *generation}
	}
	if b.Sessions == nil {
		return nil, errors.New("checkpoint task storage is unavailable")
	}
	identity, existing, err := b.Sessions.WorkspaceCheckpointTarget(ctx, session, count)
	if err != nil {
		return nil, err
	}
	if (requested == nil && identity.HistoryGeneration != 0) || (requested != nil && *requested != identity) {
		return nil, storage.ErrObsoleteCheckpoint
	}
	if existing == nil {
		cwd, release, err := b.checkpointCaptures.acquire(ctx, cwd, true, encodedSize)
		if err != nil {
			return nil, err
		}
		defer release()
		current, saved, err := b.Sessions.WorkspaceCheckpointTarget(ctx, session, count)
		if err != nil {
			return nil, err
		}
		if identity != current {
			return nil, storage.ErrObsoleteCheckpoint
		}
		if saved != nil {
			return workspaceResult(map[string]any{"type": "checkpoint", "checkpoint": saved})
		}
		checkpoint, commands, err := workspaceCaptureTurnEnd(ctx, cwd, session, count, untouched)
		if err != nil {
			return nil, err
		}
		encoded, err := json.Marshal(checkpoint)
		if err != nil {
			return nil, err
		}
		existing, err = b.Sessions.SaveWorkspaceTurnCheckpoint(ctx, session, count, identity, encoded, func() error {
			if commands == "" {
				return nil
			}
			return updateWorkspaceCheckpointRefs(ctx, cwd, commands)
		})
		if err != nil {
			return nil, err
		}
	}
	return workspaceResult(map[string]any{"type": "checkpoint", "checkpoint": existing})
}

func workspaceCaptureTurnEnd(ctx context.Context, cwd, session string, count uint64, untouched bool) (workspaceCheckpoint, string, error) {
	prefix := workspaceTurnRefPrefix(session)
	checkpoint := workspaceCheckpoint{
		TurnCount: count, GitRef: fmt.Sprintf("%s%d", prefix, count), Status: "unavailable",
		Files: []workspaceCheckpointFile{}, CreatedAt: time.Now().Unix(),
	}
	inside, err := gitPanelOptional(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil || inside == nil || *inside != "true" {
		return checkpoint, "", err
	}
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return checkpoint, "", err
	}
	branch, err := gitPanelOptional(ctx, cwd, "symbolic-ref", "-q", "HEAD")
	if err != nil {
		return checkpoint, "", err
	}
	start, err := resolveHistoryCommit(ctx, cwd, fmt.Sprintf("%sstart-%d", prefix, count))
	if err != nil {
		return checkpoint, "", err
	}
	var end, diffBase, commands string
	useStart := start != nil && count > 0
	if useStart || (untouched && start != nil) {
		metadata, err := readWorkspaceTurnStart(ctx, cwd, *start)
		if err != nil {
			return checkpoint, "", err
		}
		if untouched && equalCheckpointRef(metadata.Head, head) && equalCheckpointRef(metadata.Branch, branch) {
			checkpoint.Status = "ready"
			return checkpoint, fmt.Sprintf("update %s %s\n", checkpoint.GitRef, *start), nil
		}
		if useStart {
			diffBase, err = workspaceTurnDiffBase(ctx, cwd, *start, metadata, head, branch)
			if err != nil {
				return checkpoint, "", err
			}
			commands = fmt.Sprintf("update %sdiff-%d %s\n", prefix, count, diffBase)
		}
	}

	seed := head
	if useStart {
		seed = start
	}
	tree, err := workspaceWorkingTree(ctx, cwd, seed)
	if err != nil {
		return checkpoint, "", err
	}
	if useStart {
		startTree, err := branchRequired(ctx, cwd, "rev-parse", "--verify", *start+"^{tree}")
		if err != nil {
			return checkpoint, "", err
		}
		if tree == startTree {
			end = *start
		}
	}
	if end == "" {
		var parents []string
		if useStart && head != nil {
			parents = []string{*head}
		}
		end, err = workspaceCheckpointCommit(ctx, cwd, tree, "Goddard worktree snapshot", parents)
		if err != nil {
			return checkpoint, "", err
		}
	}
	if !useStart && count > 0 {
		for _, ref := range []string{fmt.Sprintf("%s%d", prefix, count-1), fmt.Sprintf("%sbase-%d", prefix, count)} {
			resolved, err := resolveHistoryCommit(ctx, cwd, ref)
			if err != nil {
				return checkpoint, "", err
			}
			if resolved != nil {
				diffBase = *resolved
				break
			}
		}
	}
	if diffBase != "" {
		numstat, err := gitPanelRaw(ctx, cwd, "diff", "--numstat", diffBase, end, "--", ".")
		if err != nil {
			return checkpoint, "", err
		}
		for _, line := range strings.Split(numstat, "\n") {
			parts := strings.SplitN(line, "\t", 3)
			if len(parts) != 3 {
				continue
			}
			added, _ := strconv.ParseUint(parts[0], 10, 64)
			deleted, _ := strconv.ParseUint(parts[1], 10, 64)
			checkpoint.Files = append(checkpoint.Files, workspaceCheckpointFile{parts[2], gitPanelCount{added, deleted}})
			checkpoint.Additions += added
			checkpoint.Deletions += deleted
		}
	}
	checkpoint.Status = "ready"
	return checkpoint, commands + fmt.Sprintf("update %s %s\n", checkpoint.GitRef, end), nil
}

func equalCheckpointRef(a, b *string) bool {
	return (a == nil && b == nil) || (a != nil && b != nil && *a == *b)
}

func readWorkspaceTurnStart(ctx context.Context, cwd, start string) (workspaceTurnStartMetadata, error) {
	var metadata workspaceTurnStartMetadata
	message, err := gitPanelRaw(ctx, cwd, "log", "-1", "--format=%B", start, "--")
	if err != nil {
		return metadata, err
	}
	for _, line := range strings.Split(message, "\n") {
		encoded, ok := strings.CutPrefix(line, "Waku-Turn-Start: ")
		if !ok {
			continue
		}
		if err := json.Unmarshal([]byte(encoded), &metadata); err != nil {
			return metadata, err
		}
		validObject := func(sha string) bool {
			if len(sha) != len(start) {
				return false
			}
			_, err := hex.DecodeString(sha)
			return err == nil
		}
		if metadata.Head != nil && !validObject(*metadata.Head) {
			return metadata, errors.New("invalid turn start HEAD")
		}
		for _, sha := range metadata.Refs {
			if !validObject(sha) {
				return metadata, errors.New("invalid turn start ref tip")
			}
		}
		return metadata, nil
	}
	return metadata, errors.New("turn starting checkpoint metadata is unavailable")
}

func workspaceTurnDiffBase(ctx context.Context, cwd, start string, metadata workspaceTurnStartMetadata, head, branch *string) (string, error) {
	sameBranch := metadata.Branch != nil && branch != nil && *metadata.Branch == *branch
	sameDetached := metadata.Branch == nil && branch == nil && equalCheckpointRef(metadata.Head, head)
	if sameBranch || sameDetached {
		return start, nil
	}
	target, err := workspaceTargetBranchStart(ctx, cwd, start, metadata, head, branch)
	if err != nil {
		return "", err
	}
	if metadata.Head == nil {
		return target, nil
	}
	if *metadata.Head == target {
		return start, nil
	}
	dirty, err := branchRequired(ctx, cwd, "diff", "--name-only", *metadata.Head, start, "--")
	if err != nil || dirty == "" {
		return target, err
	}
	merged, err := branchRequired(ctx, cwd, "merge-tree", "--write-tree", "--merge-base", *metadata.Head, target, start)
	if err != nil {
		return "", err
	}
	tree, _, _ := strings.Cut(merged, "\n")
	if tree == "" {
		return "", errors.New("git merge-tree returned no tree")
	}
	return workspaceCheckpointCommit(ctx, cwd, tree, "Goddard turn diff base", nil)
}

func workspaceTargetBranchStart(ctx context.Context, cwd, start string, metadata workspaceTurnStartMetadata, head, branch *string) (string, error) {
	if branch != nil && metadata.Refs[*branch] != "" {
		return metadata.Refs[*branch], nil
	}
	if head != nil {
		options := workspaceGitOptions{stdin: turnRevisionInput(*head, start, metadata, "")}
		commits, err := workspaceCheckpointGit(ctx, cwd, options, "rev-list", "--first-parent", "--reverse", "--stdin")
		if err != nil {
			return "", err
		}
		if commits == "" {
			return *head, nil
		}
		first, _, _ := strings.Cut(commits, "\n")
		parent, err := resolveHistoryCommit(ctx, cwd, first+"^1")
		if err != nil {
			return "", err
		}
		if parent != nil {
			return *parent, nil
		}
	}
	tree, err := workspaceEmptyTree(ctx, cwd)
	if err != nil {
		return "", err
	}
	return workspaceCheckpointCommit(ctx, cwd, tree, "Goddard empty turn diff base", nil)
}

// Exclude every ref that already existed at turn start, including branches
// that only became reachable by switching or merging during the turn.
func turnRevisionInput(tips, start string, metadata workspaceTurnStartMetadata, base string) *strings.Reader {
	var input strings.Builder
	fmt.Fprintf(&input, "%s\n--not\n%s\n", tips, start)
	if base != "" {
		fmt.Fprintln(&input, "refs/heads/"+base)
	}
	if metadata.Head != nil {
		fmt.Fprintln(&input, *metadata.Head)
	}
	for _, sha := range metadata.Refs {
		fmt.Fprintln(&input, sha)
	}
	return strings.NewReader(input.String())
}

func turnHasUnlandedCommits(ctx context.Context, cwd, session string, count uint64, recorded *string) (bool, error) {
	prefix := workspaceTurnRefPrefix(session)
	start, err := resolveHistoryCommit(ctx, cwd, fmt.Sprintf("%sstart-%d", prefix, count))
	if err != nil || start == nil {
		return false, err
	}
	end, err := resolveHistoryCommit(ctx, cwd, fmt.Sprintf("%s%d", prefix, count))
	if err != nil || end == nil || *end == *start {
		return false, err
	}
	settled, err := resolveHistoryCommit(ctx, cwd, *end+"^1")
	if err != nil || settled == nil {
		return false, err
	}
	metadata, err := readWorkspaceTurnStart(ctx, cwd, *start)
	if err != nil || metadata.Head != nil && *metadata.Head == *settled {
		return false, err
	}
	current, err := branchOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return false, err
	}
	base, err := checkoutLandBase(ctx, cwd, current, recorded)
	if err != nil || base == "" {
		return false, err
	}
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil || head == nil {
		return false, err
	}
	common := *settled
	if *head != *settled {
		common, err = branchRequired(ctx, cwd, "merge-base", "--all", *settled, *head)
		if err != nil {
			return false, err
		}
	}
	options := workspaceGitOptions{stdin: turnRevisionInput(common, *start, metadata, base)}
	commits, err := workspaceCheckpointGit(ctx, cwd, options, "rev-list", "--max-count=1", "--stdin")
	return commits != "", err
}
