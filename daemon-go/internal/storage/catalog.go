package storage

import (
	"context"
	"database/sql"
)

// Catalog contains the persisted startup list, before daemon-owned in-memory
// state, Boss projections, and request-specific filtering are applied.
// Session details and transcripts are intentionally left unloaded.
type Catalog struct {
	Projects []Project
	Sessions []map[string]any
}

// LoadCatalog reads project and session lists on one SQLite snapshot. The
// caller owns the data-directory lock and the connection for this operation.
// Malformed session rows are omitted, as in the Rust store's startup load.
func LoadCatalog(ctx context.Context, conn *sql.Conn) (Catalog, error) {
	if _, err := conn.ExecContext(ctx, "BEGIN"); err != nil {
		return Catalog{}, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")

	projects, err := LoadProjects(ctx, conn)
	if err != nil {
		return Catalog{}, err
	}
	rows, err := LoadSessionColumns(ctx, conn)
	if err != nil {
		return Catalog{}, err
	}
	sessions := make([]map[string]any, 0, len(rows))
	for _, row := range rows {
		session, err := ProjectSession(row)
		if err == nil {
			sessions = append(sessions, session)
		}
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		return Catalog{}, err
	}
	return Catalog{Projects: projects, Sessions: sessions}, nil
}
