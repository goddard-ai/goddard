package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestWorkspaceDiffMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	repo := setupWorktreeRepo(t, t.TempDir())
	write := func(name, text string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(repo, name), []byte(text), 0600); err != nil {
			t.Fatal(err)
		}
	}
	id := 680
	check := func(operation map[string]any) map[string]any {
		t.Helper()
		id++
		want := worktreeRequest(t, rustClient, id, operation)
		got := worktreeRequest(t, goClient, id, operation)
		if want["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatalf("%+v: Rust %+v, Go %+v", operation, want, got)
		}
		return got["payload"].(map[string]any)["result"].(map[string]any)["data"].(map[string]any)
	}
	commit := func(sha string) map[string]any {
		t.Helper()
		return check(map[string]any{"type": "commitDiff", "cwd": repo, "sha": sha})
	}
	file := func(path string, staged bool) map[string]any {
		t.Helper()
		return check(map[string]any{"type": "fileDiff", "cwd": repo, "path": path, "staged": staged})
	}
	const path = "packages/app/file.txt"

	root := commit("main")
	if root["source"] != "commit" || !strings.Contains(root["patch"].(string), "new file mode") {
		t.Fatalf("root diff = %+v", root)
	}
	worktreeTestGit(t, repo, "switch", "main")
	worktreeTestGit(t, repo, "merge", "--no-ff", "-m", "Merge feature", "feature")
	merge := commit("HEAD")
	if got := merge["numstat"]; got != "1\t1\t"+path+"\n" {
		t.Fatalf("merge diff did not use first parent: %v", got)
	}

	write(path, "feature\nstaged version\n")
	worktreeTestGit(t, repo, "add", "--", path)
	write(path, "feature\nstaged version\nworking version\n")
	staged := file(path, true)
	if staged["source"] != "staged" || strings.Contains(staged["patch"].(string), "working version") {
		t.Fatalf("staged diff = %+v", staged)
	}
	unstaged := file(path, false)
	if unstaged["source"] != "unstaged" || !strings.Contains(unstaged["patch"].(string), "+working version") {
		t.Fatalf("unstaged diff = %+v", unstaged)
	}
	write("preview.txt", "untracked\n")
	if got := file("preview.txt", false)["patch"].(string); !strings.Contains(got, "+untracked") {
		t.Fatalf("untracked diff = %q", got)
	}
	write("-preview.txt", "option-like filename\n")
	id++
	literal := worktreeRequest(t, goClient, id, map[string]any{"type": "fileDiff", "cwd": repo, "path": "-preview.txt", "staged": false})
	if literal["status"] != "ok" {
		t.Fatalf("option-like filename diff = %+v", literal)
	}
	write("binary.dat", "\x00\xff\x00")
	if got := file("binary.dat", false)["patch"].(string); !strings.Contains(got, "Binary files") {
		t.Fatalf("binary diff = %q", got)
	}

	const large = "large.txt"
	before := strings.Repeat(strings.Repeat("x", 1023)+"\n", 33*1024)
	write(large, before)
	worktreeTestGit(t, repo, "add", "--", large)
	worktreeTestGit(t, repo, "commit", "-m", "Record large file")
	write(large, "first change\n"+before[1024:len(before)-1024]+"last change\n")
	bounded := file(large, false)
	patch := bounded["patch"].(string)
	if bounded["completeContext"] != false || !strings.Contains(patch, "+first change") ||
		!strings.Contains(patch, "+last change") || bounded["numstat"] != "2\t2\tlarge.txt\n" {
		t.Fatalf("bounded diff missing changes (patch length %d, context %v, numstat %q)", len(patch), bounded["completeContext"], bounded["numstat"])
	}
}

func TestWorkspaceDiffFallbackUsesEncodedSize(t *testing.T) {
	// The patch fits the raw Git limit but escaping each byte would exceed
	// the message limit. Verify the second read requests a bounded context.
	large := strings.Repeat("&", reviewWireLimit/6+1)
	var modes []string
	outcome, err := boundedWorkspaceDiff("commit", func(mode string, _ int) (string, error) {
		modes = append(modes, mode)
		switch mode {
		case "--numstat":
			return "2\t0\tf.txt\n", nil
		case "--unified=2147483647":
			return large, nil
		default:
			return "+first\n+last\n", nil
		}
	})
	if err != nil || !reflect.DeepEqual(modes, []string{"--numstat", "--unified=2147483647", "--unified=3"}) ||
		!strings.Contains(string(outcome), `"completeContext":false`) {
		t.Fatalf("wire-size fallback: %s, %v, %v", outcome, modes, err)
	}
}
