//go:build darwin || linux

package backend

import (
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func fixtureGH(t *testing.T, script string) string {
	t.Helper()
	dir := t.TempDir()
	t.Setenv("HOME", dir)
	t.Setenv("GH_CONFIG_DIR", dir)
	t.Setenv("GH_HOST", "127.0.0.1:1")
	t.Setenv("GH_TOKEN", "fixture")
	t.Setenv("GH_ENTERPRISE_TOKEN", "fixture")
	t.Setenv("GH_REPO", "")
	t.Setenv("PATH", dir+string(os.PathListSeparator)+"/usr/bin:/bin")
	if err := os.WriteFile(filepath.Join(dir, "gh"), []byte("#!/bin/sh\nset -eu\n"+script), 0700); err != nil {
		t.Fatal(err)
	}
	if newGHClient(dir).binary != filepath.Join(dir, "gh") {
		t.Fatal("fixture CLI unavailable")
	}
	return dir
}

func TestWorkspaceGitHubActivityMatchesRust(t *testing.T) {
	dir := fixtureGH(t, `
case "$1 $2" in
"repo view")
 case "$(cat mode)" in
  auth) echo 'please run gh auth login' >&2; exit 1;;
  none) echo 'no git remotes' >&2;exit 1;;
  other) echo 'network error' >&2;exit 1;;
  bad) echo '{}';;
  *) echo '{"nameWithOwner":"owner/sample","url":"https://git.example.invalid/owner/sample","defaultBranchRef":{"name":"trunk"}}';;
 esac;;
"release list") echo '[{"tagName":"v1","name":"One","isDraft":false,"isPrerelease":true,"publishedAt":"2024-12-01T00:00:00Z"}]';;
"release view")
 case "$3" in
  missing) exit 1;;
  malformed) echo '{}';;
  *) echo '{"tagName":"v1","name":"One","isDraft":false,"isPrerelease":true,"body":"notes","assets":[{"name":"asset","size":7}]}' ;;
 esac;;
"run list") echo '[{"databaseId":5,"name":"review","displayTitle":"Review","status":"completed","attempt":1}]';;
"run view")
 if [ "$4" = "--log-failed" ];then echo 'synthetic log';exit;fi
 echo '{"databaseId":5,"name":"review","displayTitle":"Review","status":"completed","attempt":1,"conclusion":"failure","jobs":[{"name":"job","status":"completed","steps":[{"name":"step","status":"completed"}]}]}' ;;
*) exit 1;;
esac
`)
	goClient, rustClient := worktreeOracleClients(t)
	n := 3300
	compare := func(kind string, fields map[string]any, success bool) map[string]any {
		t.Helper()
		n++
		fields["type"], fields["cwd"] = kind, dir
		got, want := worktreeRequest(t, goClient, n, fields), worktreeRequest(t, rustClient, n, fields)
		if (got["status"] == "ok") != success || !reflect.DeepEqual(got, want) {
			t.Fatal(kind, got, want)
		}
		if !success {
			return nil
		}
		return got["payload"].(map[string]any)["result"].(map[string]any)
	}
	for mode, status := range map[string]string{"ok": "ready", "auth": "unauthenticated", "bad": "unavailable", "none": "ready", "other": "unavailable"} {
		if err := os.WriteFile(filepath.Join(dir, "mode"), []byte(mode), 0600); err != nil {
			t.Fatal(err)
		}
		if result := compare("resolveGitHubRepo", map[string]any{}, true); result["availability"] != status {
			t.Fatal(mode, result)
		}
	}
	compare("listGitHubActivity", map[string]any{}, true)
	compare("getGitHubRelease", map[string]any{"tag": "v1"}, true)
	compare("getGitHubRelease", map[string]any{"tag": "missing"}, true)
	compare("getGitHubRelease", map[string]any{"tag": "malformed"}, false)
	result := compare("getGitHubWorkflowRun", map[string]any{"run_id": 5}, true)
	if result["detail"].(map[string]any)["failedLog"] != "synthetic log\n" {
		t.Fatal(result)
	}
}

func TestWorkspaceGitHubLogLimit(t *testing.T) {
	var tail ghLogTail
	for range 257 {
		_, _ = tail.Write([]byte(strings.Repeat("a", 1024)))
	}
	_, _ = tail.Write([]byte("end"))
	if !tail.clipped || len(tail.data) != 256<<10 || !strings.HasSuffix(string(tail.data), "end") {
		t.Fatal("failed to retain log tail")
	}
}

func TestWorkspaceGitHubIssuesMatchRust(t *testing.T) {
	dir := fixtureGH(t, `
case "$1 $2" in
 "issue list")
 case "$4" in
 open) exit 1;;
 closed) echo '[]';;
 all)
 [ "$9" = "--search" ] && [ "${10}" = "two words" ] || exit 1
 echo '[{"number":3,"title":"Topic","url":"https://example.invalid/issues/3","state":"CLOSED","stateReason":"NOT_PLANNED","author":{"login":"author"},"labels":[{"name":"needs review"}],"assignees":[{"login":"owner"}],"createdAt":"2026-01-02T12:45:00Z","updatedAt":"invalid"},{"number":8,"title":"skip","url":"x","state":"FUTURE"}]'
 esac;;
 "issue view")
 echo '{"number":8,"title":"Thread","url":"x","state":"FUTURE","body":"body","comments":[{"body":"hello","author":{"login":"author"},"url":"comment","createdAt":"2026-01-02T12:45:00Z"},{}]}' ;;
 "issue create")
 [ "$3" = "--title" ] && [ "$4" = "two words" ] && [ "$5" = "--body" ] && [ "$6" = "fixture" ] && [ "$7" = "--label" ] && [ "$8" = "needs review" ] && [ "$9" = "--assignee" ] && [ "${10}" = "owner" ] && [ "${11}" = "--milestone" ] && [ "${12}" = "release" ] || exit 1
 echo 'https://example.invalid/owner/repo/issues/42/' ;;
 "issue comment"|"pr comment")
 [ "$4" = "--body" ] || exit 1
 if [ "$5" = "reject" ];then echo 'fixture rejected' >&2;exit 1;fi
 [ "$5" = "fixture message" ] ;;
 *) exit 1;;
esac
`)
	goClient, rustClient := worktreeOracleClients(t)
	n := 3400
	compare := func(kind string, fields map[string]any, success bool) map[string]any {
		t.Helper()
		n++
		fields["type"], fields["cwd"] = kind, dir
		got, want := worktreeRequest(t, goClient, n, fields), worktreeRequest(t, rustClient, n, fields)
		if (got["status"] == "ok") != success || !reflect.DeepEqual(got, want) {
			t.Fatal(kind, got, want)
		}
		if !success {
			return nil
		}
		return got["payload"].(map[string]any)["result"].(map[string]any)
	}
	for _, state := range []string{"open", "closed", "all"} {
		result := compare("listIssues", map[string]any{"state": state, "query": " two words "}, true)
		if state == "all" && len(result["entries"].([]any)) != 1 {
			t.Fatal(result)
		}
	}
	compare("getIssue", map[string]any{"number": 8}, true)
	result := compare("createIssue", map[string]any{"input": map[string]any{"title": "two words", "body": "fixture", "labels": []string{"needs review"}, "assignees": []string{"owner"}, "milestone": " release "}}, true)
	if result["number"] != float64(42) {
		t.Fatal(result)
	}
	for _, kind := range []string{"issue", "pullRequest"} {
		compare("postWorkItemComment", map[string]any{"kind": kind, "number": 8, "body": "fixture message"}, true)
		compare("postWorkItemComment", map[string]any{"kind": kind, "number": 8, "body": "reject"}, false)
	}
}

func TestWorkspaceGitHubPullsMatchRust(t *testing.T) {
	dir := fixtureGH(t, `
case "$1 $2" in
 "pr list")
 echo '[{"number":2,"title":"One","url":"u","state":"MERGED","author":{"login":"bob"},"headRefName":"branch","baseRefName":"main","additions":10,"deletions":0,"reviewDecision":"APPROVED","statusCheckRollup":[{"state":"EXPECTED"},{"state":"ERROR"}]},{"number":4,"title":"Legacy","url":"u","state":"UNKNOWN"}]';;
 "pr view")
 echo '{"number":3,"title":"Two","url":"url","state":"OPEN","isDraft":true,"reviewDecision":"CHANGES_REQUESTED","statusCheckRollup":[{"status":"IN_PROGRESS","name":"waiting"},{"name":"tests","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://example.invalid/actions/runs/123/job/42","startedAt":"2026-01-01T00:00:00Z","completedAt":"2026-01-01T00:00:07Z"},{"state":"FAILURE","context":"ci","targetUrl":"u"}],"comments":[{"body":"hi"}],"files":[{"path":"file","additions":3}],"commits":[{"oid":"sha","authors":[{"login":""},{"login":"first"}],"authoredDate":"2026-01-01T00:00:00Z"}]}' ;;
 "api --paginate")
 [ "$4" = "repos/{owner}/{repo}/pulls/3/comments" ] || exit 1
 echo '[[{"line":14,"body":"older"}],[{"user":{"login":"check[bot]"},"path":"file","body":"new","original_start_line":2,"original_line":4,"created_at":"2026-01-02T00:00:00Z"}]]';;
 *) exit 1;;
esac
`)
	goClient, rustClient := worktreeOracleClients(t)
	for i, op := range []map[string]any{
		{"type": "listRepoPullRequests", "state": "all", "query": "feature"},
		{"type": "listPullRequests", "head_branch": "branch"},
		{"type": "getPullRequest", "number": 3},
		{"type": "getPullRequest", "number": 4},
	} {
		op["cwd"] = dir
		got, want := worktreeRequest(t, goClient, 3500+i, op), worktreeRequest(t, rustClient, 3500+i, op)
		if got["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatal(op, got, want)
		}
		if i == 2 {
			detail := got["payload"].(map[string]any)["result"].(map[string]any)["detail"].(map[string]any)
			if len(detail["reviewComments"].([]any)) != 2 {
				t.Fatal(detail)
			}
		}
	}
}

func TestWorkspaceGitHubFetchHead(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	root := t.TempDir()
	repo := setupWorktreeRepo(t, root)
	origin := filepath.Join(root, "remote.git")
	worktreeTestGit(t, root, "init", "--bare", "-b", "main", origin)
	worktreeTestGit(t, repo, "remote", "add", "origin", origin)
	worktreeTestGit(t, repo, "push", "origin", "feature:refs/pull/7/head")
	for i, branch := range []string{"fixture-go", "fixture-rust"} {
		client := goClient
		if i == 1 {
			client = rustClient
		}
		got := worktreeRequest(t, client, 3550+i, map[string]any{"type": "fetchPullRequestHead", "cwd": repo, "branch": branch, "number": 7})
		if got["status"] != "ok" {
			t.Fatal(got)
		}
		if worktreeTestGit(t, repo, "rev-parse", branch) != worktreeTestGit(t, repo, "rev-parse", "HEAD") {
			t.Fatal("wrong head")
		}
	}
}

func TestWorkspaceGitHubNotificationsMatchRust(t *testing.T) {
	fixtureGH(t, `
case "$*" in
 "auth token") exit 1;;
 "api -X PATCH notifications/threads/42"|"api -X DELETE notifications/threads/42"|"api -X PUT repos/org/repo/notifications"|"api -X PATCH notifications") exit 0;;
 *) echo 'unexpected fixture argument' >&2;exit 1;;
esac
`)
	goClient, rustClient := worktreeOracleClients(t)
	for i, op := range []map[string]any{
		{"type": "listNotifications", "all": false},
		{"type": "markNotificationRead", "thread_id": "42"},
		{"type": "markNotificationDone", "thread_id": "42"},
		{"type": "markRepoNotificationsRead", "repo": "org/repo"},
		{"type": "markAllNotificationsRead"},
	} {
		got, want := worktreeRequest(t, goClient, 3600+i, op), worktreeRequest(t, rustClient, 3600+i, op)
		if got["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatal(op, got, want)
		}
	}
}

func TestWorkspaceGitHubNotificationPoll(t *testing.T) {
	fixtureGH(t, `[ "$*" = "auth token" ] || exit 1
echo synthetic`)
	c := newGHClient("")
	for _, status := range []int{200, 304, 401, 503} {
		transport := evalTransportFunc(func(req *http.Request) (*http.Response, error) {
			if req.URL.String() != "https://api.github.com/notifications?per_page=50&all=true" || req.Header.Get("Authorization") != "Bearer synthetic" || req.Header.Get("If-None-Match") != "old" || req.Header.Get("If-Modified-Since") != "previous" {
				t.Fatal("wrong poll request")
			}
			resp, _ := evalReply(status, `[{"id":"42","unread":true,"reason":"review_requested","updated_at":"2026-01-01T00:00:00Z","subject":{"type":"PullRequest","url":"https://api.github.com/repos/team/repo/pulls/5","latest_comment_url":"https://api.github.com/repos/team/repo/pulls/comments/17","title":"review"},"repository":{"full_name":"team/repo","html_url":"https://github.com/team/repo"}}]`)
			resp.Header = http.Header{"X-Poll-Interval": {"61"}, "Etag": {"new"}, "Last-Modified": {"now"}}
			return resp, nil
		})
		raw := json.RawMessage(`{"type":"listNotifications","all":true,"etag":"old","if_modified_since":"previous"}`)
		result, err := c.notifications(t.Context(), "listNotifications", raw, transport)
		if status == 503 {
			if err == nil || !strings.Contains(err.Error(), "503") {
				t.Fatal(err)
			}
			continue
		}
		if err != nil || strings.Contains(string(result), "synthetic") {
			t.Fatal("invalid poll response")
		}
		var response struct {
			Payload struct{ Result struct{ Poll map[string]any } }
		}
		if err := json.Unmarshal(result, &response); err != nil {
			t.Fatal(err)
		}
		poll := response.Payload.Result.Poll
		if status != 401 && poll["poll_interval_seconds"] != float64(61) {
			t.Fatal(poll)
		}
		switch status {
		case 200:
			if poll["status"] != "changed" || poll["etag"] != "new" || poll["last_modified"] != "now" {
				t.Fatal(poll)
			}
			thread := poll["threads"].([]any)[0].(map[string]any)
			if thread["reason"] != "reviewRequested" || thread["url"] != "https://github.com/team/repo/pull/5#discussion_r17" || thread["number"] != float64(5) || thread["updatedAt"] != float64(1767225600) {
				t.Fatal(thread)
			}
		case 304:
			if poll["status"] != "unchanged" || poll["threads"] != nil {
				t.Fatal(poll)
			}
		case 401:
			if poll["availability"] != "unauthenticated" {
				t.Fatal(poll)
			}
		}
	}
}
