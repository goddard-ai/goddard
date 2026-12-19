//go:build darwin || linux

package backend

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestProjectGitStopsAtCapAndKillsOnDeadline(t *testing.T) {
	dir := t.TempDir()
	script := "#!/bin/sh\nif [ \"$3\" = records ]; then printf 'one\\0two\\0three\\0four\\0'; fi\nif [ \"$3\" = overflow ]; then head -c 33554433 /dev/zero; exit; fi\nsleep 30 &\nwait\n"
	if err := os.WriteFile(filepath.Join(dir, "git"), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	start := time.Now()
	output, ok := runProjectGit(context.Background(), dir, 3, "records")
	if !ok || string(output) != "one\x00two\x00three\x00" || time.Since(start) > 2*time.Second {
		t.Fatalf("bounded capture %q %v after %v", output, ok, time.Since(start))
	}
	if _, ok := runProjectGit(context.Background(), dir, -1, "overflow"); ok {
		t.Fatal("oversized Git output accepted")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	start = time.Now()
	_, ok = runProjectGit(ctx, dir, -1, "wait")
	if ok || time.Since(start) > 2*time.Second {
		t.Fatalf("deadline %v after %v", ok, time.Since(start))
	}
}

func TestProjectListingRejectsMalformedFields(t *testing.T) {
	for _, raw := range []string{`null`, `{"kind":"baseRefWithUntracked","paths":[null]}`, `{"kind":"baseRefWithUntracked","paths":null}`, `{"kind":"baseRef","base_ref":42}`, `{"kind":"unknown"}`} {
		if _, err := decodeProjectListing([]byte(raw)); err == nil {
			t.Fatalf("accepted %s", raw)
		}
	}
	if listing, err := decodeProjectListing([]byte(`{"kind":"baseRef","base_ref":null}`)); err != nil || listing.kind != "baseRef" || listing.base != nil {
		t.Fatalf("null base %v %v", listing, err)
	}
	listing, err := decodeProjectListing([]byte(`{"kind":"baseRefWithUntracked","paths":["a\u0000b",""]}`))
	if err != nil {
		t.Fatal(err)
	}
	got, ok := gitLinkedFiles(context.Background(), t.TempDir(), 3, listing.paths)
	if !ok || len(got) != 0 {
		t.Fatalf("invalid linked candidates: %v %v", got, ok)
	}
}

func TestProjectGitAdmissionHonorsDeadline(t *testing.T) {
	for i := 0; i < cap(projectGitSlots); i++ {
		projectGitSlots <- struct{}{}
	}
	defer func() {
		for i := 0; i < cap(projectGitSlots); i++ {
			<-projectGitSlots
		}
	}()
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if _, ok := runProjectGit(ctx, t.TempDir(), -1, "status"); ok {
		t.Fatal("spawn admitted after deadline")
	}
}

func TestBranchMetadataPropagatesGitFailures(t *testing.T) {
	dir := t.TempDir()
	script := "#!/bin/sh\ncase \"$3\" in\nrev-parse) printf '%s\\n' \"$2\";;\nbranch) printf 'main\\n';;\nfor-each-ref) :;;\nsymbolic-ref) echo 'injected ref failure' >&2; exit 2;;\nesac\n"
	if err := os.WriteFile(filepath.Join(dir, "git"), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	if snapshot, err := inspectBranchMetadata(context.Background(), dir, true); err != nil || snapshot == nil {
		t.Fatalf("identity-only: %+v %v", snapshot, err)
	}
	if _, err := inspectBranchMetadata(context.Background(), dir, false); err == nil || err.Error() != "injected ref failure" {
		t.Fatalf("lost Git failure: %v", err)
	}
}
