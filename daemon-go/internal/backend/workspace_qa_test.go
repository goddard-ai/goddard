package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/gorilla/websocket"
)

func TestWorkspaceQAInterop(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	n := 2300
	call := func(client *websocket.Conn, cwd, kind string, fields map[string]any, ok bool) map[string]any {
		t.Helper()
		n++
		op := map[string]any{"type": kind, "cwd": cwd}
		for key, value := range fields {
			op[key] = value
		}
		got := worktreeRequest(t, client, n, op)
		if (got["status"] == "ok") != ok {
			t.Fatal(kind, got)
		}
		if !ok {
			return got
		}
		return got["payload"].(map[string]any)["result"].(map[string]any)
	}
	for _, primary := range []bool{true, false} {
		repo, origin, commits := reviewFixture(t)
		repo = canonicalBranchPath(repo)
		write := func(path, text string) {
			t.Helper()
			if err := os.WriteFile(path, []byte(text), 0600); err != nil {
				t.Fatal(err)
			}
		}
		write(filepath.Join(repo, "package.json"), `{"scripts":{"start":"serve","dev":"run"}}`)
		write(filepath.Join(repo, "pnpm-lock.yaml"), "")
		preferred := map[string]any{"preferred_branch": "main"}
		goDefaults := call(goClient, repo, "qaDefaults", preferred, true)
		rustDefaults := call(rustClient, repo, "qaDefaults", preferred, true)
		if !reflect.DeepEqual(goDefaults, rustDefaults) {
			t.Fatalf("defaults Go %v Rust %v", goDefaults, rustDefaults)
		}
		start := map[string]any{"branch": "dev", "primary_checkout": primary}
		if primary {
			if a, b := call(goClient, repo, "qaStart", start, false), call(rustClient, repo, "qaStart", start, false); !reflect.DeepEqual(a, b) {
				t.Fatal(a, b)
			}
		}
		for _, name := range []string{"package.json", "pnpm-lock.yaml"} {
			if err := os.Remove(filepath.Join(repo, name)); err != nil {
				t.Fatal(err)
			}
		}
		for i, owner := range []*websocket.Conn{goClient, rustClient} {
			other := rustClient
			if owner == rustClient {
				other = goClient
			}
			result := call(owner, repo, "qaStart", start, true)
			checkout := result["checkout"].(map[string]any)
			if checkout["commit"].(map[string]any)["sha"] != commits[i] {
				t.Fatal("wrong candidate", checkout)
			}
			path := checkout["worktree"].(map[string]any)["path"].(string)
			if primary {
				if path != repo {
					t.Fatal(path)
				}
				if resumed := call(other, repo, "qaStart", start, true); !reflect.DeepEqual(resumed, result) {
					t.Fatal("journal mismatch", result, resumed)
				}
			}
			args := map[string]any{"checkout": checkout}
			call(other, path, "qaCheck", args, true)
			dirty := filepath.Join(path, "keep")
			write(dirty, "local")
			for _, kind := range []string{"qaCheck", "qaPromote", "qaFinish"} {
				a, b := call(goClient, path, kind, args, false), call(rustClient, path, kind, args, false)
				if !reflect.DeepEqual(a, b) {
					t.Fatal(kind, a, b)
				}
			}
			if data, err := os.ReadFile(dirty); err != nil || string(data) != "local" {
				t.Fatal("lost local file")
			}
			if err := os.Remove(dirty); err != nil {
				t.Fatal(err)
			}
			call(other, path, "qaPromote", args, true)
			call(owner, path, "qaPromote", args, true)
			if got := worktreeTestGit(t, origin, "rev-parse", "main"); got != commits[i] {
				t.Fatal("promoted wrong commit", got)
			}
			worktreeTestGit(t, origin, "notes", "--ref", "qa", "show", commits[i])
			call(other, path, "qaFinish", args, true)
			if primary {
				call(owner, path, "qaFinish", args, true)
				if got := worktreeTestGit(t, repo, "branch", "--show-current"); got != "dev" {
					t.Fatal(got)
				}
				if _, err := os.Stat(filepath.Join(repo, ".git", "goddard-qa-checkout.json")); !os.IsNotExist(err) {
					t.Fatal("journal left behind")
				}
			} else if _, err := os.Stat(path); !os.IsNotExist(err) {
				t.Fatal("checkout left behind")
			}
		}
	}
}

func TestWorkspaceQARejectsStaleIdentity(t *testing.T) {
	repo, origin, commits := reviewFixture(t)
	ctx := t.Context()
	q, err := startQA(ctx, repo, "dev", true)
	if err != nil {
		t.Fatal(err)
	}
	stale := *q
	stale.Session = nil
	if err := stale.finish(ctx, repo); err == nil || err.Error() != "QA recovery identity changed" {
		t.Fatal(err)
	}
	if err := q.unchanged(ctx, repo); err != nil {
		t.Fatal(err)
	}
	worktreeTestGit(t, origin, "update-ref", "refs/heads/main", commits[1])
	if err := q.promote(ctx, repo); err == nil {
		t.Fatal("promoted over a moved default branch")
	}
	if got := worktreeTestGit(t, origin, "rev-parse", "main"); got != commits[1] {
		t.Fatal("overwrote remote", got)
	}
	if notes := worktreeTestGit(t, origin, "for-each-ref", "refs/notes/qa"); notes != "" {
		t.Fatal("approved stale checkout")
	}
	worktreeTestGit(t, repo, "branch", "-f", "dev", commits[2])
	if err := q.finish(ctx, repo); err == nil || err.Error() != "original branch moved; checkout preserved for recovery" {
		t.Fatal(err)
	}
	if err := q.unchanged(ctx, repo); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(repo, ".git", "goddard-qa-checkout.json")); err != nil {
		t.Fatal(err)
	}
}
