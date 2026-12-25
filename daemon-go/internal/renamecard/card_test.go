package renamecard

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestValidateRejectsChangedPermissionAndIdentity(t *testing.T) {
	const id = "agent-rename-10000000-0000-4000-8000-000000000010"
	const title = "New <name> & more"
	const current = "Current “name”"
	raw, err := Encode(id, title, current)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := Validate(raw, id, title); err != nil || got != current {
		t.Fatalf("valid card: %q %v", got, err)
	}
	for _, mutate := range []func(map[string]any){
		func(v map[string]any) { v["title"] = "Different title" },
		func(v map[string]any) { v["requestId"] = "agent-rename-other" },
		func(v map[string]any) { v["options"].([]any)[1].(map[string]any)["allow"] = true },
		func(v map[string]any) {
			v["titleI18n"].(map[string]any)["args"].(map[string]any)["title"] = "Different title"
		},
		func(v map[string]any) { v["detail"] = "Different current title" },
		func(v map[string]any) { v["extra"] = true },
	} {
		var value map[string]any
		if err := json.Unmarshal(raw, &value); err != nil {
			t.Fatal(err)
		}
		mutate(value)
		changed, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		if _, err = Validate(changed, id, title); err == nil {
			t.Fatalf("changed card accepted: %s", changed)
		}
	}
	if _, err = Validate(raw, id, "different"); err == nil {
		t.Fatal("different admitted title accepted")
	}
	duplicate := strings.Replace(string(raw), `"requestId":`, `"requestId":"other","requestId":`, 1)
	if _, err = Validate(json.RawMessage(duplicate), id, title); err == nil {
		t.Fatal("duplicate field accepted")
	}
}
