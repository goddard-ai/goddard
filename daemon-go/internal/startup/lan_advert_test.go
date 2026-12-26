package startup

import (
	"io"
	"net"
	"path/filepath"
	"reflect"
	"testing"
)

func TestLANAdvertMetadataAndPersistentIdentity(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "lan-instance-id")
	id, err := lanInstanceID(path)
	if err != nil {
		t.Fatal(err)
	}
	reopened, err := lanInstanceID(path)
	if err != nil || reopened != id {
		t.Fatalf("LAN identity did not survive reopen: %v", err)
	}
	program, args, err := lanAdvertCommand("darwin", "Fixture host", id, 12345, 21)
	want := []string{"-R", "Fixture host", "_waku._tcp", "local.", "12345", "v=1", "pv=21", "id=" + id, "name=Fixture host"}
	if err != nil || program != "/usr/bin/dns-sd" || !reflect.DeepEqual(args, want) {
		t.Fatalf("unexpected Bonjour registration: %q %v, %v", program, args, err)
	}
	stop, err := StartLANAdvert(t.Context(), filepath.Join(root, "missing"), "Fixture host",
		&net.TCPAddr{IP: net.ParseIP("127.0.0.1"), Port: 12345}, 21, io.Discard)
	if err != nil {
		t.Fatal(err)
	}
	stop()
}
