package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"
)

type objectSettingsCodec struct{}

func (objectSettingsCodec) Decode(raw []byte) ([]byte, bool, error) {
	var value map[string]json.RawMessage
	if err := json.Unmarshal(raw, &value); err != nil || value == nil {
		return nil, false, errors.New("invalid fixture document")
	}
	out, err := json.Marshal(value)
	return out, false, err
}

func TestSettingsStoreImportsLegacyAndPreservesCorruptData(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	legacy1, legacy2 := filepath.Join(root, "old-invalid.json"), filepath.Join(root, "old-valid.json")
	if err := os.WriteFile(legacy1, []byte(`[`), 0600); err != nil {
		t.Fatal(err)
	}
	original := []byte(`{"future":{"enabled":true},"chosen":"legacy"}`)
	if err := os.WriteFile(legacy2, original, 0600); err != nil {
		t.Fatal(err)
	}
	store, err := OpenSettingsStore(path, []string{legacy1, legacy2}, []byte(`{"chosen":"default"}`), objectSettingsCodec{})
	if err != nil {
		t.Fatal(err)
	}
	var got map[string]json.RawMessage
	if err = json.Unmarshal(store.Get(), &got); err != nil || string(got["chosen"]) != `"legacy"` || len(got["future"]) == 0 {
		t.Fatalf("legacy not imported: %v", err)
	}
	if raw, err := os.ReadFile(legacy2); err != nil || string(raw) != string(original) {
		t.Fatal("legacy source changed")
	}
	if err = os.WriteFile(path, []byte(`{broken`), 0600); err != nil {
		t.Fatal(err)
	}
	store, err = OpenSettingsStore(path, []string{legacy2}, []byte(`{"chosen":"default"}`), objectSettingsCodec{})
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(store.Get(), &got); err != nil || string(got["chosen"]) != `"default"` {
		t.Fatal("corrupt current settings did not use defaults")
	}
	backups, err := filepath.Glob(filepath.Join(root, "settings.json.corrupt-*"))
	if err != nil || len(backups) != 1 {
		t.Fatal("corrupt data was not quarantined")
	}
	if raw, err := os.ReadFile(backups[0]); err != nil || string(raw) != `{broken` {
		t.Fatal("corrupt data changed")
	}
}

func TestSettingsStorePublishesOnlyAfterWriteAndSerializesWriters(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	store, err := OpenSettingsStore(path, nil, []byte(`{"value":0}`), objectSettingsCodec{})
	if err != nil {
		t.Fatal(err)
	}
	if err = store.Replace([]byte(`{"value":1}`)); err != nil {
		t.Fatal(err)
	}
	snapshot := store.Get()
	snapshot[0] = '['
	if !json.Valid(store.Get()) {
		t.Fatal("caller mutated the stored snapshot")
	}
	temp := filepath.Join(root, "settings.json.tmp")
	if err = os.Mkdir(temp, 0700); err != nil {
		t.Fatal(err)
	}
	if err = store.Replace([]byte(`{"value":2}`)); err == nil {
		t.Fatal("write unexpectedly succeeded")
	}
	var current struct {
		Value int `json:"value"`
	}
	if err = json.Unmarshal(store.Get(), &current); err != nil || current.Value != 1 {
		t.Fatal("failed write changed snapshot")
	}
	if err = os.Remove(temp); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	errCh := make(chan error, 20)
	for i := 2; i < 22; i++ {
		wg.Add(1)
		go func(i int) { defer wg.Done(); errCh <- store.Replace([]byte(fmt.Sprintf(`{"value":%d}`, i))) }(i)
	}
	wg.Wait()
	close(errCh)
	for err := range errCh {
		if err != nil {
			t.Fatal(err)
		}
	}
	disk, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var onDisk, observed any
	if json.Unmarshal(disk, &onDisk) != nil || json.Unmarshal(store.Get(), &observed) != nil || fmt.Sprint(onDisk) != fmt.Sprint(observed) {
		t.Fatal("persisted settings and snapshot disagree")
	}
}

type blockingSettingsCodec struct {
	armed   bool
	entered chan struct{}
	release chan struct{}
}

func (c *blockingSettingsCodec) Decode(raw []byte) ([]byte, bool, error) {
	if c.armed {
		close(c.entered)
		<-c.release
	}
	return (objectSettingsCodec{}).Decode(raw)
}

func TestSettingsReadsRemainAvailableDuringAWrite(t *testing.T) {
	codec := &blockingSettingsCodec{entered: make(chan struct{}), release: make(chan struct{})}
	store, err := OpenSettingsStore(filepath.Join(t.TempDir(), "settings.json"), nil, []byte(`{"value":1}`), codec)
	if err != nil {
		t.Fatal(err)
	}
	codec.armed = true
	done := make(chan error, 1)
	go func() { done <- store.Replace([]byte(`{"value":2}`)) }()
	<-codec.entered
	read := make(chan []byte, 1)
	go func() { read <- store.Get() }()
	select {
	case raw := <-read:
		var value struct {
			Value int `json:"value"`
		}
		if json.Unmarshal(raw, &value) != nil || value.Value != 1 {
			close(codec.release)
			t.Fatal("read did not return the committed snapshot")
		}
	case <-time.After(time.Second):
		close(codec.release)
		t.Fatal("read waited for the writer")
	}
	close(codec.release)
	if err = <-done; err != nil {
		t.Fatal(err)
	}
}
