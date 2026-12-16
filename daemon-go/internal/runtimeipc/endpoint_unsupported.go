//go:build !darwin && !linux

package runtimeipc

import "errors"

func ReadEndpoint(string) (Endpoint, error) {
	return Endpoint{}, errors.New("runtime endpoint verification is unavailable on this platform")
}
