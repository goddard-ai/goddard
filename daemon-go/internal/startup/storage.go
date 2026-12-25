package startup

import (
	"context"
	"database/sql"
	"errors"
	"io/fs"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/db/migrations"
)

// State owns the application database and the daemon's data-directory lock.
type State struct {
	Owner *storage.DataDirectoryOwner
	DB    *sql.DB
	Live  *storage.LiveSessions
}

// OpenState loads an exclusively owned application database. An empty root
// selects the release location and a nil source uses the embedded schema.
func OpenState(ctx context.Context, root string, source fs.FS, logf func(string, ...any)) (*State, error) {
	if root == "" {
		var err error
		root, err = storage.ProductionDataDirectory()
		if err != nil {
			return nil, err
		}
	}
	if source == nil {
		source = migrations.Files
	}
	owner, err := storage.OpenDataDirectoryOwner(root, logf)
	if err != nil {
		return nil, err
	}
	db, err := owner.OpenApplicationDatabase(ctx, source)
	if err != nil {
		return nil, errors.Join(err, owner.Close())
	}
	state := &State{Owner: owner, DB: db}
	state.Live, err = storage.LoadLiveSessions(ctx, db)
	if err != nil {
		return nil, errors.Join(err, state.Close())
	}
	return state, nil
}

func (s *State) Close() error {
	return errors.Join(s.DB.Close(), s.Owner.Close())
}
