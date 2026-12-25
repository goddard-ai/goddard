package storage

import (
	"context"
	"database/sql"
	"errors"
	"io/fs"
	"net/url"
	"path/filepath"

	_ "github.com/mattn/go-sqlite3"
)

// OpenApplicationDatabase opens and migrates app.db. The caller must hold the
// data-directory lock throughout the returned database's lifetime. A preflight
// can reject unsupported existing data before migrations change it.
func OpenApplicationDatabase(ctx context.Context, root string, source fs.FS, fullSync bool, preflight func(context.Context, *sql.DB) error) (*sql.DB, error) {
	if !filepath.IsAbs(root) || source == nil {
		return nil, errors.New("application database requires an absolute data directory and migration source")
	}
	migrations, err := LoadMigrations(source, ".")
	if err != nil {
		return nil, err
	}
	uri := url.URL{Scheme: "file", Path: filepath.Join(root, "app.db")}
	query := uri.Query()
	query.Set("_journal_mode", "WAL")
	query.Set("_busy_timeout", "5000")
	if fullSync {
		query.Set("_synchronous", "FULL")
	}
	uri.RawQuery = query.Encode()
	db, err := sql.Open("sqlite3", uri.String())
	if err != nil {
		return nil, err
	}
	closeOnError := func(err error) (*sql.DB, error) {
		return nil, errors.Join(err, db.Close())
	}
	if preflight != nil {
		if err := preflight(ctx, db); err != nil {
			return closeOnError(err)
		}
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return closeOnError(err)
	}
	_, migrationErr := ApplyMigrations(ctx, conn, migrations)
	if err = errors.Join(migrationErr, conn.Close()); err != nil {
		return closeOnError(err)
	}
	return db, nil
}
