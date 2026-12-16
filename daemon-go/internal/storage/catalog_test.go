package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestLoadCatalogRollsBackAfterFailure(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, "DROP TABLE sessions"); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadCatalog(ctx, conn); err == nil {
		t.Fatal("missing sessions table should fail the catalog read")
	}
	// A failed read must not leave a transaction open on the owned connection.
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatalf("transaction leaked: %v", err)
	}
	if _, err := conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
}
