package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestCodexShellPatchProjection(t *testing.T) {
	command := "apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: src/one.rs\n@@\n-old\n+new\n*** Move to: src/moved.rs\n*** Add File: src/two.rs\n+first\n+second\n*** End Patch\nPATCH"
	raw, _ := json.Marshal(map[string]any{"type": "commandExecution", "id": "exec", "command": command})
	activity, work, err := codexCommandActivity(raw, true, 4000)
	if err != nil || activity["kind"] != "fileChange" || activity["title"] != command || activity["arguments"] != command || activity["display_target"] != nil || work["command"] != command {
		t.Fatalf("patch activity: %+v work=%+v err=%v", activity, work, err)
	}
	rows := activity["file_changes"].([]map[string]any)
	if len(rows) != 2 || rows[0]["path"] != "src/moved.rs" || rows[0]["status"] != "modified" || rows[0]["additions"] != uint64(1) || rows[0]["deletions"] != uint64(1) || rows[0]["diff"] != "@@\n-old\n+new\n" || rows[1]["path"] != "src/two.rs" || rows[1]["status"] != "added" || rows[1]["additions"] != uint64(2) {
		t.Fatalf("patch rows: %+v", rows)
	}
	raw, _ = json.Marshal(map[string]any{"type": "commandExecution", "id": "help", "command": "git apply_patch --help"})
	activity, _, err = codexCommandActivity(raw, true, 4000)
	if err != nil || activity["kind"] != "command" || activity["file_changes"] != nil {
		t.Fatalf("non-patch command: %+v %v", activity, err)
	}
}

func TestCodexShellPatchCountsBeyondDisplayLimit(t *testing.T) {
	command := "apply_patch\n*** Begin Patch\n*** Add File: x\n" + strings.Repeat("+line\n", 1001) + "*** End Patch"
	rows := codexShellPatch(command)
	if len(rows) != 1 || rows[0]["additions"] != uint64(1001) || strings.Count(rows[0]["diff"].(string), "\n") != 1000 {
		t.Fatalf("patch cap: %+v", rows)
	}
}
