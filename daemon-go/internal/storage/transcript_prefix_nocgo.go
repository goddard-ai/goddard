//go:build !cgo

package storage

import "fmt"

// The no-CGO sqlite driver cannot open a database. Keep the query portable for
// cross-compilation; supported sqlite builds use incremental prefix reads.
const transcriptContentPrefixSQL = "CAST(substr(CAST(content AS BLOB),1,32776) AS BLOB)"
const transcriptDisplayPrefixSQL = "CAST(substr(CAST(COALESCE(display_content,'') AS BLOB),1,32776) AS BLOB)"

func transcriptMessageRangeSQL(field string) string {
	return fmt.Sprintf("CAST(substr(CAST(%s AS BLOB),?+1,?) AS BLOB)", field)
}

const transcriptPayloadRangeSQL = "CAST(substr(content,?+1,?) AS BLOB)"
