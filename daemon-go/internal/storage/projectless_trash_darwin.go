//go:build darwin && cgo

package storage

/*
#cgo LDFLAGS: -framework Foundation
#include <stdlib.h>
int goddard_trash_workspace(const char *path, char **message);
*/
import "C"
import (
	"errors"
	"unsafe"
)

func trashProjectlessWorkspace(path string) error {
	p := C.CString(path)
	defer C.free(unsafe.Pointer(p))
	var message *C.char
	if C.goddard_trash_workspace(p, &message) == 0 {
		return nil
	}
	if message == nil {
		return errors.New("Trash operation failed")
	}
	defer C.free(unsafe.Pointer(message))
	return errors.New(C.GoString(message))
}
