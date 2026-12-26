package backend

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestResolveBossProject(t *testing.T) {
	const id = "20000000-0000-4000-8000-000000000042"
	projects := []CanonicalBossProject{
		{ID: id, Name: "Archive", Path: "/work/archive", Temporary: true},
		{ID: "20000000-0000-4000-8000-000000000043", Name: "ARCHIVE", Path: "/work/stable"},
	}
	for _, test := range []struct{ selector, path, failure string }{
		{`"` + id + `"`, "/work/archive", ""},
		{`{"name":"archive"}`, "", "matches 2 registered projects"},
		{`"/work/archive"`, "", "temporary project registration"},
		{`{"path":"/work/./stable"}`, "/work/stable", ""},
		{`"~/stable"`, "", "absolute registered project"},
		{`{"id":"` + id + `","name":"Archive"}`, "", "exactly one"},
	} {
		t.Run(test.selector, func(t *testing.T) {
			got, err := ResolveBossProject(projects, json.RawMessage(test.selector))
			if test.failure != "" {
				if err == nil || !strings.Contains(err.Error(), test.failure) {
					t.Fatalf("expected %q, got %v", test.failure, err)
				}
			} else if err != nil || got.Path != test.path {
				t.Fatalf("expected %q, got %+v, %v", test.path, got, err)
			}
		})
	}
}
