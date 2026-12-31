package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

type ghClient struct {
	cwd, binary string
	env         []string
}

func newGHClient(cwd string) ghClient {
	search := providers.CurrentSearchEnvironment()
	binary, _ := search.FindExecutable("gh")
	if !filepath.IsAbs(binary) {
		binary = ""
	}
	env := []string{}
	for _, pair := range os.Environ() {
		key, _, _ := strings.Cut(pair, "=")
		if !strings.HasPrefix(key, "GODDARD_") {
			env = append(env, pair)
		}
	}
	if path, ok := search.ChildSearchPath(binary); ok {
		env = append(env, "PATH="+path)
	}
	return ghClient{cwd: cwd, binary: binary, env: env}
}

func (c ghClient) run(ctx context.Context, out io.Writer, args ...string) (string, error) {
	if c.binary == "" {
		return "", exec.ErrNotFound
	}
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, c.binary, args...)
	cmd.Dir, cmd.Env, cmd.WaitDelay = c.cwd, c.env, time.Second
	prepareProjectCommand(cmd)
	var stderr providerVersionPrefix
	cmd.Stdout, cmd.Stderr = out, &stderr
	err := subprocess.Run(ctx, cmd, "gh")
	if ctx.Err() != nil {
		return "", ctx.Err()
	}
	return strings.TrimSpace(strings.ToValidUTF8(string(stderr.data), "�")), err
}

// A failed CLI read means the host could not answer. A successful CLI with
// an incompatible schema is an error, so it cannot masquerade as an empty list.
func (c ghClient) read(ctx context.Context, dest any, args ...string) (bool, error) {
	out := helperOutput{limit: 32 << 20}
	if _, err := c.run(ctx, &out, args...); err != nil {
		return false, ctx.Err()
	}
	data := out.buf.Bytes()
	if out.overflow || !providers.ValidCatalogJSON(data) || bytes.Equal(bytes.TrimSpace(data), []byte("null")) {
		return false, ghParseError(args[0] + " " + args[1])
	}
	if err := json.Unmarshal(data, dest); err != nil {
		return false, fmt.Errorf("%w: %w", ghParseError(args[0]+" "+args[1]), err)
	}
	return true, nil
}

func missingGHField(data []byte, keys ...string) error {
	var fields map[string]json.RawMessage
	if json.Unmarshal(data, &fields) == nil {
		for _, key := range keys {
			if _, ok := fields[key]; !ok {
				return fmt.Errorf("missing field `%s` at line %d column %d", key, bytes.Count(data, []byte("\n"))+1, len(data)-bytes.LastIndexByte(data, '\n')-1)
			}
		}
	}
	return errors.New("invalid GitHub response fields")
}

func ghParseError(command string) error { return fmt.Errorf("could not parse `gh %s` output", command) }

func (c ghClient) repo(ctx context.Context) (json.RawMessage, error) {
	result := func(repo any, status string) (json.RawMessage, error) {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "gitHubRepo", "repo": repo, "availability": status})
	}
	out := helperOutput{limit: 1 << 20}
	stderr, err := c.run(ctx, &out, "repo", "view", "--json", "nameWithOwner,url,defaultBranchRef")
	if err != nil {
		msg := strings.ToLower(stderr)
		switch {
		case errors.Is(err, exec.ErrNotFound), errors.Is(err, os.ErrNotExist):
			return result(nil, "missingCli")
		case strings.Contains(msg, "not a git repository"), strings.Contains(msg, "no git remotes"), strings.Contains(msg, "no remotes found"), strings.Contains(msg, "none of the git remotes configured for this repository"):
			return result(nil, "ready")
		case strings.Contains(msg, "gh auth login"), strings.Contains(msg, "not logged"), strings.Contains(msg, "requires authentication"):
			return result(nil, "unauthenticated")
		default:
			return result(nil, "unavailable")
		}
	}
	var view struct {
		NameWithOwner, URL *string
		DefaultBranchRef   *struct{ Name *string }
	}
	if out.overflow || json.Unmarshal(out.buf.Bytes(), &view) != nil || view.URL == nil || view.NameWithOwner == nil {
		return result(nil, "unavailable")
	}
	owner, name, ok := strings.Cut(*view.NameWithOwner, "/")
	if !ok {
		owner = ""
	}
	repo := map[string]string{"owner": owner, "name": name, "webUrl": *view.URL}
	if rest, ok := strings.CutPrefix(*view.URL, "https://"); ok {
		host, _, _ := strings.Cut(rest, "/")
		if !strings.EqualFold(host, "github.com") {
			repo["host"] = host
		}
	}
	if view.DefaultBranchRef != nil {
		if view.DefaultBranchRef.Name == nil {
			return result(nil, "unavailable")
		}
		repo["defaultBranch"] = *view.DefaultBranchRef.Name
	}
	return result(repo, "ready")
}

func workspaceGitHub(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "tag", "run_id", "state", "query", "number", "input", "kind", "body", "branch", "head_branch")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	c := newGHClient(cwd)
	switch action {
	case "listPullRequests", "listRepoPullRequests", "getPullRequest", "fetchPullRequestHead":
		return c.pullRequestAction(ctx, action, fields)
	case "listIssues", "getIssue", "createIssue", "postWorkItemComment":
		return c.issueAction(ctx, action, fields)
	case "resolveGitHubRepo":
		return c.repo(ctx)
	case "listGitHubActivity":
		var releases []ghRelease
		var runs []ghRun
		if _, err := c.read(ctx, &releases, "release", "list", "--limit", "10", "--json", releaseFields); err != nil {
			return nil, err
		}
		if _, err := c.read(ctx, &runs, "run", "list", "--limit", "20", "--json", runFields); err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "gitHubActivity", "releases": releases, "runs": runs})
	case "getGitHubRelease":
		var tag string
		if err := requiredWorkspaceString(fields, "tag", &tag); err != nil {
			return nil, err
		}
		args := []string{"release", "view", tag, "--json", releaseFields + ",body,assets"}
		if strings.HasPrefix(tag, "-") {
			args = []string{"release", "view", "--json", releaseFields + ",body,assets", "--", tag}
		}
		var release *ghRelease
		if _, err := c.read(ctx, &release, args...); err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "gitHubRelease", "detail": release})
	case "getGitHubWorkflowRun":
		var id *uint64
		if json.Unmarshal(fields["run_id"], &id) != nil || id == nil {
			return nil, errors.New("invalid workflow run id")
		}
		return c.workflowRun(ctx, strconv.FormatUint(*id, 10))
	}
	return nil, errors.New("unknown GitHub operation")
}
