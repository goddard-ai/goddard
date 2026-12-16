//go:build darwin && cgo

package runtimeipc

/*
#include <sys/types.h>
#include <sys/socket.h>
#include <unistd.h>
#include <errno.h>
static int peer_uid(int fd, uid_t *uid) { gid_t gid; return getpeereid(fd, uid, &gid); }
*/
import "C"
import (
	"errors"
	"net"
	"os"
)

func sameUser(conn *net.UnixConn) (bool, error) {
	raw, err := conn.SyscallConn()
	if err != nil {
		return false, err
	}
	var uid C.uid_t
	var failed bool
	if err = raw.Control(func(fd uintptr) { failed = C.peer_uid(C.int(fd), &uid) != 0 }); err != nil {
		return false, err
	}
	if failed {
		return false, errors.New("could not verify runtime peer")
	}
	return uint32(uid) == uint32(os.Geteuid()), nil
}
