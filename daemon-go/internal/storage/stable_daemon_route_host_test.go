//go:build darwin || linux

package storage

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestDaemonRouteEpochClaimAgainstRustHost(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY")
	}
	root := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-route-epoch", "--enable-fake-adapter")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	t.Cleanup(func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, s := range sockets {
			if info, err := os.Lstat(s.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	})
	var endpoint runtimeipc.Endpoint
	deadline := time.Now().Add(15 * time.Second)
	for {
		var err error
		endpoint, err = runtimeipc.ReadEndpoint(root)
		if err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("host endpoint unavailable")
		}
		time.Sleep(10 * time.Millisecond)
	}
	paths := []string{endpoint.Socket}
	if endpoint.EmergencySocket != nil {
		paths = append(paths, *endpoint.EmergencySocket)
	}
	for _, path := range paths {
		if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
			sockets = append(sockets, socket{path, info})
		}
	}
	raw, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
		t.Fatal("host identity unavailable")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	first, err := (&runtimeipc.ControllerRegistry{}).Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const hostSession = "10000000-0000-4000-8000-000000000021"
	const task = "10000000-0000-4000-8000-000000000011"
	const runtime = "10000000-0000-4000-8000-000000000041"
	_, err = first.Execute(ctx, "10000000-0000-4000-8000-000000000042", nil, json.RawMessage(`{"op":"admitSession","sessionId":"`+hostSession+`","adapter":"fake","launch":null,"requested":{"options":null}}`))
	if err != nil {
		t.Fatal(err)
	}
	dbPath := filepath.Join(t.TempDir(), "app.db")
	db, conn := sqliteConn(t, dbPath)
	if _, err = ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	namespace, instance := first.Identity()
	row := StableLink{SessionID: task, Namespace: namespace, RuntimeInstance: instance, RuntimeSessionID: hostSession, Generation: 1, Status: "live"}
	if err = SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, runtime, first.Grant().Epoch, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, row, runtime, first.Grant().Epoch, true); err != nil {
		t.Fatal(err)
	}
	// Kill a separate daemon-owner process after it commits the reservation.
	session := runtimeipc.SessionRef{SessionID: hostSession, Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000043", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentReadSession"}`)}
	previous := readIngressOwner{namespace: namespace, instance: instance, epoch: first.Grant().Epoch}
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	child := exec.CommandContext(ctx, self, "-test.run=^TestReadIngressReservationCrashHelper$")
	child.Env = []string{"PATH=/usr/bin:/bin", "GODDARD_READ_CRASH_DB=" + dbPath, "GODDARD_READ_CRASH_NAMESPACE=" + namespace, "GODDARD_READ_CRASH_INSTANCE=" + instance, "GODDARD_READ_CRASH_EPOCH=" + strconv.FormatUint(previous.epoch, 10)}
	stdin, err := child.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := child.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = child.Start(); err != nil {
		t.Fatal(err)
	}
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil || strings.TrimSpace(line) != "reserved" {
		_ = child.Process.Kill()
		_ = child.Wait()
		t.Fatalf("reservation child: %q %v", line, err)
	}
	_ = child.Process.Kill()
	_ = child.Wait()
	_ = stdin.Close()
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	second := NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
	count, err := second.ClaimDaemonRouteEpoch(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil || count != 1 {
		t.Fatalf("immediate successor: %d %v", count, err)
	}
	got, err := LoadDaemonRouteForEpoch(ctx, conn, task, namespace, instance, first.Grant().Epoch+1)
	if err != nil || got != runtime {
		t.Fatalf("claimed identity: %q %v", got, err)
	}
	var stored string
	if err = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&stored); err != nil || stored != string(stableIngressPending) {
		t.Fatalf("abandoned read receipt: %q %v", stored, err)
	}
	if err = completeReadIngress(ctx, db, task, session, request, previous, json.RawMessage(`{"outcome":"completed","result":{}}`)); err == nil {
		t.Fatal("previous controller completed after takeover")
	}
	// A non-Go controller acquisition must prevent the next Go owner from
	// treating an older mapping as uninterrupted lineage.
	foreign, _, err := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	grant, err := foreign.AcquireControl(ctx, runtimeipc.CurrentHello())
	_ = foreign.Close()
	if err != nil || grant.Epoch != first.Grant().Epoch+2 {
		t.Fatalf("intervening controller: %v", err)
	}
	third := NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
	count, err = third.ClaimDaemonRouteEpoch(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil || count != 0 {
		t.Fatalf("intervening controller claimed: %d %v", count, err)
	}
	got, err = LoadDaemonRouteForEpoch(ctx, conn, task, namespace, instance, grant.Epoch+1)
	if err != nil || got != "" {
		t.Fatalf("stale route authorized: %q %v", got, err)
	}
	_, _ = third.Reattach(ctx, "10000000-0000-4000-8000-000000000099", root, identity.Controller, runtimeipc.CurrentHello())
	if _, err := third.ClaimDaemonRouteEpoch(ctx, root, identity.Controller, runtimeipc.CurrentHello()); err == nil {
		t.Fatal("late lineage claim accepted")
	}
}

// The parent kills this child while it is parked after durable acceptance.
func TestReadIngressReservationCrashHelper(t *testing.T) {
	path := os.Getenv("GODDARD_READ_CRASH_DB")
	if path == "" {
		t.Skip("subprocess helper")
	}
	db, err := sql.Open("sqlite3", path+"?_busy_timeout=5000&_journal_mode=WAL")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	epoch, err := strconv.ParseUint(os.Getenv("GODDARD_READ_CRASH_EPOCH"), 10, 64)
	if err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000021", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000043", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"agentReadSession"}`)}
	owner := readIngressOwner{namespace: os.Getenv("GODDARD_READ_CRASH_NAMESPACE"), instance: os.Getenv("GODDARD_READ_CRASH_INSTANCE"), epoch: epoch}
	claimed, fenced, outcome := reserveReadIngress(context.Background(), db, "10000000-0000-4000-8000-000000000011", session, request, 1, owner)
	if !claimed || !fenced {
		t.Fatalf("reservation: %s", outcome)
	}
	fmt.Fprintln(os.Stdout, "reserved")
	var input [1]byte
	_, _ = os.Stdin.Read(input[:])
}
