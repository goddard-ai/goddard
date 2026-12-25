//go:build (!darwin && !linux) || (darwin && !cgo)

package runtimeipc

import (
	"errors"
	"net"
)

func sameUser(*net.UnixConn) (bool, error) {
	return false, errors.New("runtime peer verification is unavailable on this platform")
}

func peerPID(*net.UnixConn) (uint32, error) {
	return 0, errors.New("runtime peer process verification is unavailable on this platform")
}
