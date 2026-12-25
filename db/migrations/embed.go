// Package migrations embeds the repository's canonical SQLite migrations.
package migrations

import "embed"

//go:embed *.sql
var Files embed.FS
