//go:build darwin || linux

package backend

import (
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
