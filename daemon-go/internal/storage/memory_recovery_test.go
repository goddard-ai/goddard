package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestMemoryRecovery(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "memory-guard")
	path := filepath.Join(dir, "recovery.json")
	const first = "11111111-aaaa-4111-8111-111111111111"
	const second = "22222222-bbbb-4222-8222-222222222222"
	m, err := OpenMemoryRecovery(root)
	if err != nil || m.CheckAdmission(first) != nil || m.UserResume(first) != nil {
		t.Fatal(err)
	}
	if _, err = os.Stat(dir); !os.IsNotExist(err) {
		t.Fatal("empty ledger created", err)
	}
	if err = os.Mkdir(dir, 0700); err != nil {
		t.Fatal(err)
	}
	for _, invalid := range []string{"null", `{"bad":{}}`, `{"` + first + `":{"paused":null,"restarted":false}}`} {
		if err = os.WriteFile(path, []byte(invalid), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err = OpenMemoryRecovery(root); err == nil {
			t.Fatal("invalid ledger accepted")
		}
	}
	original := `{"` + first + `":{"paused":true,"restarted":true,"newerField":42},"` + second + `":{"paused":true,"restarted":false}}`
	if err = os.WriteFile(path, []byte(original), 0600); err != nil {
		t.Fatal(err)
	}
	m, err = OpenMemoryRecovery(root)
	if err != nil || m.CheckAdmission(strings.ToUpper(first)) == nil {
		t.Fatal("missing pause", err)
	}
	if err = os.Rename(dir, dir+"-moved"); err != nil {
		t.Fatal(err)
	}
	if m.UserResume(first) == nil || m.CheckAdmission(first) == nil {
		t.Fatal("failed write released pause")
	}
	if err = os.Rename(dir+"-moved", dir); err != nil {
		t.Fatal(err)
	}
	if err = m.UserResume(first); err != nil {
		t.Fatal(err)
	}
	m, err = OpenMemoryRecovery(root)
	if err != nil || m.CheckAdmission(first) != nil || m.CheckAdmission(second) == nil {
		t.Fatal("wrong recovery state after restart", err)
	}
	data, err := os.ReadFile(path)
	var rows map[string]struct {
		Restarted  bool
		NewerField int
	}
	if err != nil || json.Unmarshal(data, &rows) != nil || !rows[first].Restarted || rows[first].NewerField != 42 {
		t.Fatal("lost restart history", err)
	}
}

func TestMemoryPressureAdmission(t *testing.T) {
	if macMemoryLevel(15) != elevatedMemory || macMemoryLevel(14) != criticalMemory || macMemoryLevel(25) != normalMemory || macMemoryLevel(24) != elevatedMemory {
		t.Fatal("wrong macOS critical threshold")
	}
	for input, want := range map[string]bool{
		"some avg10=49.99 avg60=99\nfull avg10=90":          false,
		"full avg10=100\nsome avg60=0 avg10=50.00 total=40": true,
		"some avg10=invalid":                                false,
		"full avg10=99":                                     false,
	} {
		if (linuxMemoryLevel(input) == criticalMemory) != want {
			t.Fatal(input)
		}
	}
	if linuxMemoryLevel("some avg10=20.0") != normalMemory || linuxMemoryLevel("some avg10=20.1") != elevatedMemory {
		t.Fatal("wrong Linux pressure threshold")
	}
	const task = "11111111-aaaa-4111-8111-111111111111"
	m := &MemoryRecovery{}
	m.critical.Store(true)
	if err := m.UserResume(task); err != nil || m.CheckAdmission(task) == nil {
		t.Fatal("human resume bypassed critical pressure", err)
	}
	m.critical.Store(false)
	if err := m.CheckAdmission(task); err != nil {
		t.Fatal(err)
	}
}
