//go:build cgo

package storage

/*
#include <stdint.h>
#include <stdlib.h>

typedef struct sqlite3 sqlite3;
typedef struct sqlite3_context sqlite3_context;
typedef struct sqlite3_value sqlite3_value;
typedef struct sqlite3_blob sqlite3_blob;
extern sqlite3 *sqlite3_context_db_handle(sqlite3_context*);
extern int64_t sqlite3_value_int64(sqlite3_value*);
extern int sqlite3_value_int(sqlite3_value*);
extern int sqlite3_blob_open(sqlite3*, const char*, const char*, const char*, int64_t, int, sqlite3_blob**);
extern int sqlite3_blob_bytes(sqlite3_blob*);
extern int sqlite3_blob_read(sqlite3_blob*, void*, int, int);
extern int sqlite3_blob_close(sqlite3_blob*);
extern void sqlite3_result_blob(sqlite3_context*, const void*, int, void(*)(void*));
extern void sqlite3_result_error_code(sqlite3_context*, int);
extern int sqlite3_create_function(sqlite3*, const char*, int, int, void*,
    void(*)(sqlite3_context*,int,sqlite3_value**),
    void(*)(sqlite3_context*,int,sqlite3_value**), void(*)(sqlite3_context*));
extern int sqlite3_auto_extension(void(*)(void));

// This function only reads known message columns and always closes its handle
// before returning to the SELECT that owns the same connection and snapshot.
static void goddard_transcript_prefix(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc;
    sqlite3 *db = sqlite3_context_db_handle(ctx);
    const char *column = sqlite3_value_int(argv[1]) == 0 ? "content" : "display_content";
    sqlite3_blob *blob = NULL;
    int rc = sqlite3_blob_open(db, "main", "messages", column, sqlite3_value_int64(argv[0]), 0, &blob);
    if (rc != 0) { sqlite3_result_error_code(ctx, rc); return; }
    int n = sqlite3_blob_bytes(blob);
    if (n > 32776) n = 32776;
    unsigned char data[32776];
    if (n > 0) rc = sqlite3_blob_read(blob, data, n, 0);
    int close_rc = sqlite3_blob_close(blob);
    if (rc == 0) rc = close_rc;
    if (rc != 0) { sqlite3_result_error_code(ctx, rc); return; }
    sqlite3_result_blob(ctx, data, n, (void(*)(void*))-1);
}
// Range selectors are fixed by the daemon, not supplied as SQL identifiers.
// Clamp after opening to preserve SQLite substr's empty range past EOF.
static void goddard_transcript_range(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc;
    sqlite3 *db = sqlite3_context_db_handle(ctx);
    int which = sqlite3_value_int(argv[1]);
    const char *table = which == 5 ? "transcript_payloads" : "messages";
    const char *column;
    switch (which) {
        case 0: case 5: column = "content"; break;
        case 1: column = "display_content"; break;
        case 2: column = "attachments"; break;
        case 3: column = "atoms"; break;
        case 4: column = "notice"; break;
        default: sqlite3_result_error_code(ctx, 21); return;
    }
    int64_t offset = sqlite3_value_int64(argv[2]);
    int64_t requested = sqlite3_value_int64(argv[3]);
    if (offset < 0 || requested < 0 || requested > 65544) { sqlite3_result_error_code(ctx, 21); return; }
    sqlite3_blob *blob = NULL;
    int rc = sqlite3_blob_open(db, "main", table, column, sqlite3_value_int64(argv[0]), 0, &blob);
    if (rc != 0) { sqlite3_result_error_code(ctx, rc); return; }
    int total = sqlite3_blob_bytes(blob);
    int n = 0;
    unsigned char data[65544];
    if (offset < total) {
        n = total - (int)offset;
        if (n > requested) n = (int)requested;
        if (n > 0) rc = sqlite3_blob_read(blob, data, n, (int)offset);
    }
    int close_rc = sqlite3_blob_close(blob);
    if (rc == 0) rc = close_rc;
    if (rc != 0) { sqlite3_result_error_code(ctx, rc); return; }
    sqlite3_result_blob(ctx, data, n, (void(*)(void*))-1);
}
static int goddard_transcript_extension(sqlite3 *db, char **err, const void *api) {
    (void)err; (void)api;
    // SQLITE_UTF8 | SQLITE_DIRECTONLY: this private reader must not be callable
    // from schema objects such as views or triggers.
    int rc = sqlite3_create_function(db, "goddard_transcript_prefix", 2, 0x80001, NULL, goddard_transcript_prefix, NULL, NULL);
    if (rc != 0) return rc;
    return sqlite3_create_function(db, "goddard_transcript_range", 4, 0x80001, NULL, goddard_transcript_range, NULL, NULL);
}
static int goddard_register_transcript_extension(void) {
    return sqlite3_auto_extension((void(*)(void))goddard_transcript_extension);
}
*/
import "C"

import (
	"fmt"
	_ "github.com/mattn/go-sqlite3"
)

const transcriptContentPrefixSQL = "goddard_transcript_prefix(rowid,0)"
const transcriptDisplayPrefixSQL = "CASE WHEN display_content IS NULL THEN X'' ELSE goddard_transcript_prefix(rowid,1) END"

func transcriptMessageRangeSQL(field string) string {
	selector := map[string]int{"content": 0, "display_content": 1, "attachments": 2, "atoms": 3, "notice": 4}[field]
	return fmt.Sprintf("CASE WHEN %s IS NULL THEN NULL ELSE goddard_transcript_range(rowid,%d,?,?) END", field, selector)
}

const transcriptPayloadRangeSQL = "goddard_transcript_range(rowid,5,?,?)"

func init() {
	if rc := C.goddard_register_transcript_extension(); rc != 0 {
		panic("could not register bounded transcript reader")
	}
}
