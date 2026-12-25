//go:build darwin && cgo

package runtimeipc

/*
#include <sys/types.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <errno.h>
static int peer_uid(int fd, uid_t *uid) { gid_t gid; return getpeereid(fd, uid, &gid); }
static int peer_pid(int fd, pid_t *pid) {
    socklen_t length = sizeof(*pid);
    if (getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, pid, &length) != 0 || length != sizeof(*pid)) return -1;
    return 0;
}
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

func peerPID(conn *net.UnixConn) (uint32, error) {
	raw, err := conn.SyscallConn()
	if err != nil {
		return 0, err
	}
	var pid C.pid_t
	var failed bool
	if err = raw.Control(func(fd uintptr) { failed = C.peer_pid(C.int(fd), &pid) != 0 }); err != nil {
		return 0, err
	}
	if failed || pid <= 1 {
		return 0, errors.New("could not verify runtime peer process")
	}
	return uint32(pid), nil
}
