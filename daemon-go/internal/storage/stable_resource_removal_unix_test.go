//go:build darwin || linux

package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

func TestRemovedResourceCandidatesRetryBrokerCleanup(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	for _, schema := range []string{stableResourceRemovalSchema, stableResourceCandidateSchema} {
		if _, err := conn.ExecContext(ctx, schema); err != nil {
			t.Fatal(err)
		}
	}
	task := "20000000-0000-4000-8000-000000000001"
	instance := "30000000-0000-4000-8000-000000000001"
	session := "40000000-0000-4000-8000-000000000001"
	id := "50000000-0000-4000-8000-000000000001"
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_removals VALUES(?)`, task); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_candidates VALUES(?,?,?,?,?,?)`, task, instance, session, 1, id, ""); err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = broker.Operate(task, "", resourcebroker.Operation{Action: "acquire", ID: id, Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "removal", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	injected := errors.New("lost cleanup result")
	if err = DrainRemovedResourceCandidates(ctx, conn, func(task, id string) error {
		if err := broker.CancelPrepared(task, id); err != nil {
			return err
		}
		return injected
	}); !errors.Is(err, injected) {
		t.Fatalf("lost result: %v", err)
	}
	var markers, candidates int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_removals`).Scan(&markers); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_candidates`).Scan(&candidates); err != nil || markers != 1 || candidates != 1 {
		t.Fatalf("lost recovery evidence: %d %d %v", markers, candidates, err)
	}
	if err = DrainRemovedResourceCandidates(ctx, conn, broker.CancelPrepared); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_removals`).Scan(&markers); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_candidates`).Scan(&candidates); err != nil || markers != 0 || candidates != 0 {
		t.Fatalf("cleanup did not settle: %d %d %v", markers, candidates, err)
	}
	status, err := broker.Operate(task, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("reservation survived cleanup: %+v %v", status, err)
	}
}
