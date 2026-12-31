//go:build darwin || linux

package boss

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestBossPlanApprovalReview(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "boss", "files", "plans")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "draft.md"), []byte("exact\n"), 0600); err != nil {
		t.Fatal(err)
	}
	const owner = "10000000-0000-4000-8000-000000000001"
	const id = "20000000-0000-4000-8000-000000000001"
	plan, err := continuityObject(json.RawMessage(`{"id":"` + id + `","planFile":"plans/draft.md","items":[{"id":"30000000-0000-4000-8000-000000000001","title":"Draft","state":"done"}]}`))
	if err != nil {
		t.Fatal(err)
	}
	review := func(owner, body string) json.RawMessage {
		raw, _ := json.Marshal(map[string]string{"ownerId": owner, "planId": id, "contentDigest": fmt.Sprintf("%x", sha256.Sum256([]byte(body)))})
		return raw
	}
	op := planFields{"items": json.RawMessage(`[" New "]`)}
	for _, r := range []json.RawMessage{nil, review(id, "exact\n"), review(owner, "exact")} {
		op["reviewed"] = r
		if err := approvePlan(root, owner, plan, op, 10); err == nil || plan["finalizedAt"] != nil {
			t.Fatal("unreviewed approval", err)
		}
	}
	op["reviewed"] = review(owner, "exact\n")
	legacy := planFields{}
	for k, v := range plan {
		legacy[k] = v
	}
	legacy["finalizedAt"] = json.RawMessage("3")
	if err := approvePlan(root, owner, plan, op, 10); err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{`"title":"New"`, `"state":"dropped"`, `"actor":"user"`} {
		if !strings.Contains(string(plan["items"]), want) {
			t.Fatal(string(plan["items"]))
		}
	}
	if err := approvePlan(root, owner, plan, op, 11); err == nil {
		t.Fatal("double approval")
	}
	if err := approvePlan(root, owner, legacy, op, 12); err == nil {
		t.Fatal("legacy approval replaced items")
	}
	delete(op, "items")
	if err := approvePlan(root, owner, legacy, op, 12); err != nil || string(legacy["finalizedAt"]) != "3" || !strings.Contains(string(legacy["items"]), `"state":"done"`) || !strings.Contains(string(legacy["approvedRevisions"]), `"approvedAt":12`) {
		t.Fatal(err, legacy)
	}
}
