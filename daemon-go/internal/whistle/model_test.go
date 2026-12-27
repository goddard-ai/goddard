package whistle

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestWhistleModelIntegrity(t *testing.T) {
	m := New(t.TempDir(), t.TempDir())
	if _, present := m.Status(); present {
		t.Fatal("missing model reported present")
	}
	if err := m.install(strings.NewReader("corrupt")); err == nil {
		t.Fatal("accepted corrupt download")
	}
	if !nativeAvailable {
		if err := m.Download(t.Context()); !errors.Is(err, unavailable) {
			t.Fatal(err)
		}
		if _, err := m.Transcribe([]int16{0}, "", ""); !errors.Is(err, unavailable) {
			t.Fatal(err)
		}
	} else {
		for _, samples := range [][]int16{nil, make([]int16, 480001)} {
			if _, err := m.Transcribe(samples, "", ""); err == nil || !strings.Contains(err.Error(), "30 seconds") {
				t.Fatal(err)
			}
		}
	}
	if err := os.MkdirAll(filepath.Dir(m.path), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(m.path, make([]byte, modelSize), 0600); err != nil {
		t.Fatal(err)
	}
	if _, present := m.Status(); present {
		t.Fatal("accepted corrupt model")
	}
}

func TestWhistleModelReplacement(t *testing.T) {
	model := os.Getenv("GODDARD_TEST_WHISTLE_MODEL")
	if model == "" {
		t.Skip("supply the pinned test model")
	}
	data, err := os.ReadFile(model)
	if err != nil {
		t.Fatal(err)
	}
	m := New(t.TempDir(), t.TempDir())
	if err = m.install(bytes.NewReader(data)); err != nil {
		t.Fatal(err)
	}
	if _, present := m.Status(); !present {
		t.Fatal("model was not installed")
	}
	data[0] ^= 1
	if err = m.install(bytes.NewReader(data)); err == nil {
		t.Fatal("accepted invalid digest")
	}
	if _, present := m.Status(); !present {
		t.Fatal("invalid download displaced good file")
	}
	info, err := os.Stat(m.path)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(m.path, data, 0600); err != nil {
		t.Fatal(err)
	}
	if err = os.Chtimes(m.path, info.ModTime(), info.ModTime()); err != nil {
		t.Fatal(err)
	}
	if _, present := m.Status(); present {
		t.Fatal("missed same-size corruption")
	}
}
