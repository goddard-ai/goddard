//go:build (darwin || linux) && cgo

package backend

/*
#include <errno.h>
#include <pwd.h>
#include <stdlib.h>
#include <unistd.h>

static int goddard_account_shell(char *buffer, size_t size, char **shell) {
    struct passwd entry;
    struct passwd *result = NULL;
    int status = getpwuid_r(geteuid(), &entry, buffer, size, &result);
    if (status != 0) return status;
    if (result == NULL || entry.pw_shell == NULL || entry.pw_shell[0] == '\0') return ENOENT;
    *shell = entry.pw_shell;
    return 0;
}
*/
import "C"

import "unsafe"

// accountDefaultShell uses the account database rather than assuming that
// /etc/passwd contains directory-service users (notably on macOS).
func accountDefaultShell() (string, error) {
	size := int(C.sysconf(C._SC_GETPW_R_SIZE_MAX))
	if size <= 0 {
		size = 16 << 10
	}
	const max = 1 << 20
	if size > max {
		size = max
	}
	for {
		buffer := C.malloc(C.size_t(size))
		if buffer == nil {
			return "", nil
		}
		var shell *C.char
		status := C.goddard_account_shell((*C.char)(buffer), C.size_t(size), &shell)
		value := ""
		if status == 0 {
			value = C.GoString(shell)
		}
		C.free(unsafe.Pointer(buffer))
		if status == C.ERANGE && size < max {
			size = min(size*2, max)
			continue
		}
		return value, nil
	}
}
