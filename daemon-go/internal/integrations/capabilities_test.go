package integrations

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"sync"
	"testing"
)

func TestCapabilitiesLoadRecordAndRestart(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "capabilities.json")
	if err := os.WriteFile(path, []byte(`["cursor","kimi","claude","unknown","cursor"]`), 0600); err != nil {
		t.Fatal(err)
	}
	c := OpenCapabilities(path)
	if !c.Supports("cursor") || !c.Supports("kimi") || c.Supports("claude") {
		t.Fatal("invalid cache filtering")
	}
	calls := 0
	callback := func(provider string) {
		calls++
		if provider != "devin" || !c.Supports(provider) {
			t.Error("sync did not observe update")
		}
	}
	if err := c.Record("devin", true, callback); err != nil {
		t.Fatal(err)
	}
	if err := c.Record("devin", true, callback); err != nil {
		t.Fatal(err)
	}
	if err := c.Record("claude", true, callback); err != nil {
		t.Fatal(err)
	}
	if calls != 1 {
		t.Fatal("unchanged or non-ACP capability triggered sync")
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var ids []string
	if json.Unmarshal(data, &ids) != nil || !reflect.DeepEqual(ids, []string{"cursor", "devin", "kimi"}) {
		t.Fatal("capability cache differs")
	}
	reloaded := OpenCapabilities(path)
	if !reloaded.Supports("devin") || !reloaded.Supports("cursor") {
		t.Fatal("capability did not persist")
	}
	for _, invalid := range [][]byte{[]byte(`null`), []byte(`["cursor",null]`), []byte(`["cursor",5]`), []byte(`["cursor","\ud800"]`), {0xff}} {
		if err := os.WriteFile(path, invalid, 0600); err != nil {
			t.Fatal(err)
		}
		loaded := OpenCapabilities(path)
		if loaded.Supports("cursor") {
			t.Fatal("malformed cache was partially applied")
		}
		after, err := os.ReadFile(path)
		if err != nil || !reflect.DeepEqual(after, invalid) {
			t.Fatal("malformed cache changed")
		}
	}
}

func TestCapabilityPersistenceFailureStillPublishesAndSynchronizes(t *testing.T) {
	root := t.TempDir()
	block := filepath.Join(root, "not-directory")
	if err := os.WriteFile(block, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	c := OpenCapabilities(filepath.Join(block, "cache.json"))
	calls := 0
	err := c.Record("cursor", true, func(string) {
		calls++
		if !c.Supports("cursor") {
			t.Error("capability not published")
		}
	})
	if err == nil || calls != 1 || !c.Supports("cursor") {
		t.Fatal("failed persistence did not retain in-memory change and sync")
	}
	if err = c.Record("cursor", true, func(string) { calls++ }); err != nil || calls != 1 {
		t.Fatal("unchanged update unexpectedly retried")
	}
}

func TestConcurrentCapabilityUpdatesPersistTogether(t *testing.T) {
	path := filepath.Join(t.TempDir(), "cache.json")
	c := OpenCapabilities(path)
	var wg sync.WaitGroup
	for _, provider := range acpProviders {
		wg.Add(1)
		go func(provider string) {
			defer wg.Done()
			if err := c.Record(provider, true, nil); err != nil {
				t.Error(err)
			}
		}(provider)
	}
	wg.Wait()
	reloaded := OpenCapabilities(path)
	for _, provider := range acpProviders {
		if !reloaded.Supports(provider) {
			t.Fatal("concurrent capability update lost")
		}
	}
}
