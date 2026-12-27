//go:build darwin && cgo

package backend

/*
#include <libproc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int computer_bundle_busy(const char *root) {
    int bytes = proc_listpids(PROC_ALL_PIDS, 0, NULL, 0);
    if (bytes <= 0) return 1;
    bytes += 128 * sizeof(pid_t);
    pid_t *pids = malloc(bytes);
    if (!pids) return 1;
    int n = proc_listpids(PROC_ALL_PIDS, 0, pids, bytes);
    int busy = n <= 0 || n >= bytes;
    size_t len = strlen(root);
    for (int i = 0; !busy && i < n / sizeof(pid_t); ++i) {
        char path[PROC_PIDPATHINFO_MAXSIZE];
        if (pids[i] <= 0 || proc_pidpath(pids[i], path, sizeof(path)) <= 0) continue;
        busy = strncmp(path, root, len) == 0 && path[len] == '/';
    }
    free(pids);
    return busy;
}
*/
import "C"

import (
	"path/filepath"
	"unsafe"
)

func computerBundleBusy(path string) bool {
	resolved, err := filepath.EvalSymlinks(path)
	if err != nil {
		return true
	}
	root := C.CString(resolved)
	defer C.free(unsafe.Pointer(root))
	return C.computer_bundle_busy(root) != 0
}

func swapComputerBundle(source, target string) error {
	a, b := C.CString(source), C.CString(target)
	defer C.free(unsafe.Pointer(a))
	defer C.free(unsafe.Pointer(b))
	if rc, err := C.renamex_np(a, b, C.RENAME_SWAP); rc != 0 {
		return err
	}
	return nil
}
