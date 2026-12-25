package storage

import (
	"context"
	"database/sql"
	"fmt"
	"io/fs"
	"path"
	"sort"
	"strconv"
	"strings"
	"time"
)

// Migration holds one repository-authored, ordered SQLite schema change.
type Migration struct {
	Tag, SQL string
	index    int
}

// LoadMigrations reads the same numbered SQL files embedded by waku-store.
// The caller must provide an immutable copy from the same application build.
func LoadMigrations(source fs.FS, directory string) ([]Migration, error) {
	entries, err := fs.ReadDir(source, directory)
	if err != nil {
		return nil, err
	}
	var migrations []Migration
	for _, entry := range entries {
		name := entry.Name()
		if entry.IsDir() || path.Ext(name) != ".sql" {
			continue
		}
		tag := strings.TrimSuffix(name, ".sql")
		prefix, _, ok := strings.Cut(tag, "_")
		if !ok {
			return nil, fmt.Errorf("migration %s has no numeric prefix", tag)
		}
		index, err := strconv.ParseUint(prefix, 10, 32)
		if err != nil {
			return nil, fmt.Errorf("migration %s has no numeric prefix", tag)
		}
		data, err := fs.ReadFile(source, path.Join(directory, name))
		if err != nil {
			return nil, err
		}
		if strings.TrimSpace(string(data)) == "" {
			return nil, fmt.Errorf("migration %s is empty", tag)
		}
		migrations = append(migrations, Migration{Tag: tag, SQL: string(data), index: int(index)})
	}
	sort.Slice(migrations, func(i, j int) bool { return migrations[i].index < migrations[j].index })
	for position, migration := range migrations {
		if migration.index != position {
			return nil, fmt.Errorf("migration %s breaks sequence; expected %04d", migration.Tag, position)
		}
	}
	if len(migrations) == 0 {
		return nil, fmt.Errorf("no database migrations found")
	}
	return migrations, nil
}

// ApplyMigrations applies each missing migration in an immediate transaction,
// rechecking its tag after acquiring the writer lock. The caller must own the
// daemon data-directory lock and configure its SQLite connection before use.
func ApplyMigrations(ctx context.Context, conn *sql.Conn, migrations []Migration) (int, error) {
	if _, err := conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS migrations (tag TEXT PRIMARY KEY, applied_at INTEGER NOT NULL)`); err != nil {
		return 0, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT tag FROM migrations`)
	if err != nil {
		return 0, err
	}
	known := map[string]bool{}
	for rows.Next() {
		var tag string
		if err := rows.Scan(&tag); err != nil {
			rows.Close()
			return 0, err
		}
		known[tag] = true
	}
	if err := rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err := rows.Close(); err != nil {
		return 0, err
	}
	supported := make(map[string]struct{}, len(migrations))
	for _, migration := range migrations {
		supported[migration.Tag] = struct{}{}
	}
	for tag := range known {
		if _, ok := supported[tag]; !ok {
			return 0, fmt.Errorf("database contains unsupported migration %q", tag)
		}
	}
	applied := 0
	for _, migration := range migrations {
		if known[migration.Tag] {
			continue
		}
		if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			return applied, err
		}
		didApply, err := applyOne(ctx, conn, migration)
		if err != nil {
			_, _ = conn.ExecContext(context.Background(), "ROLLBACK")
			return applied, err
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			_, _ = conn.ExecContext(context.Background(), "ROLLBACK")
			return applied, err
		}
		if didApply {
			applied++
		}
	}
	return applied, nil
}
func applyOne(ctx context.Context, conn *sql.Conn, migration Migration) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM migrations WHERE tag = ?)`, migration.Tag).Scan(&exists); err != nil {
		return false, err
	}
	if exists {
		return false, nil
	}
	if _, err := conn.ExecContext(ctx, migration.SQL); err != nil {
		return false, fmt.Errorf("migration %s failed: %w", migration.Tag, err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO migrations(tag, applied_at) VALUES(?, ?)`, migration.Tag, time.Now().Unix()); err != nil {
		return false, err
	}
	return true, nil
}
