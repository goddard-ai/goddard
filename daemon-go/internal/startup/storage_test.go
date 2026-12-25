//go:build unix

package startup

import (
	"context"
	"testing"
)

func TestOpenStateUsesReleaseOverrideAndEmbeddedSchema(t *testing.T) {
	root := t.TempDir()
	t.Setenv("GODDARD_DEV_DATA_DIR", root)
	ctx := context.Background()
	state, err := OpenState(ctx, "", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer state.Close()
	if state.Owner.Root() != root || state.Live == nil {
		t.Fatalf("startup did not load sessions from %s", root)
	}
	var migrated bool
	if err := state.DB.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM migrations WHERE tag='0000_init')").Scan(&migrated); err != nil {
		t.Fatal(err)
	}
	if !migrated {
		t.Fatal("embedded baseline migration was not applied")
	}
}
