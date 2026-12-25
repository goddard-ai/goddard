//go:build (!darwin && !linux) || !cgo

package backend

import "errors"

func accountDefaultShell() (string, error) {
	return "", errors.New("account shell lookup is unavailable")
}
