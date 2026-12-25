//go:build cgo

// Package sqlitetestutil exposes SQLite allocator counters to isolated tests.
package sqlitetestutil

/*
#include <stdint.h>
extern int sqlite3_status64(int, int64_t*, int64_t*, int);
static int goddard_memory_status(int64_t *current, int64_t *peak, int reset) {
    return sqlite3_status64(0, current, peak, reset);
}
*/
import "C"

import (
	"fmt"
	_ "github.com/mattn/go-sqlite3"
)

func Memory(reset bool) (int64, int64, error) {
	var current, peak C.int64_t
	flag := C.int(0)
	if reset {
		flag = 1
	}
	if rc := C.goddard_memory_status(&current, &peak, flag); rc != 0 {
		return 0, 0, fmt.Errorf("sqlite memory status: %d", rc)
	}
	return int64(current), int64(peak), nil
}
