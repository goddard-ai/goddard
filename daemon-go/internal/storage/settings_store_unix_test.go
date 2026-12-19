//go:build darwin || linux

package storage

import (
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestDaemonSettingsReadDuringFailedPersistence(t *testing.T) {
	path := filepath.Join(t.TempDir(), "settings.json")
	codec := PartialDaemonSettingsCodec{Development: true}
	store, err := OpenSettingsStore(path, nil, codec.DefaultDocument(), codec)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.Replace([]byte(`{"disabled_providers":["claude"]}`)); err != nil {
		t.Fatal(err)
	}
	committed := store.Get()

	// A payload larger than the pipe buffer holds the writer inside Write.
	// Closing the only reader then fails that write before the atomic rename.
	pipe := path + ".tmp"
	if err := syscall.Mkfifo(pipe, 0600); err != nil {
		t.Fatal(err)
	}
	fd, err := syscall.Open(pipe, syscall.O_RDONLY|syscall.O_NONBLOCK, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		if fd >= 0 {
			_ = syscall.Close(fd)
		}
	}()
	rejected := []byte(`{"test_payload":"` + strings.Repeat("x", 2*1024*1024) + `"}`)
	done := make(chan error, 1)
	go func() { done <- store.Replace(rejected) }()
	deadline := time.Now().Add(5 * time.Second)
	var buf [1]byte
	for {
		n, err := syscall.Read(fd, buf[:])
		if n == 1 {
			break
		}
		if err != nil && err != syscall.EAGAIN && err != syscall.EINTR {
			t.Fatal(err)
		}
		if time.Now().After(deadline) {
			t.Fatal("writer never reached the temporary file")
		}
		time.Sleep(2 * time.Millisecond)
	}
	read := make(chan []byte, 1)
	go func() { read <- store.Get() }()
	select {
	case data := <-read:
		equalSettingsJSON(t, data, committed)
	case <-time.After(5 * time.Second):
		t.Fatal("read blocked behind file persistence")
	}
	if err := os.Remove(pipe); err != nil {
		t.Fatal(err)
	}
	if err := syscall.Close(fd); err != nil {
		t.Fatal(err)
	}
	fd = -1
	select {
	case err := <-done:
		if err == nil {
			t.Fatal("write succeeded after reader closed")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("writer did not unblock")
	}
	equalSettingsJSON(t, store.Get(), committed)
	reopened, err := OpenSettingsStore(path, nil, codec.DefaultDocument(), codec)
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, reopened.Get(), committed)
}
