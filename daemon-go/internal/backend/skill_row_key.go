package backend

import (
	"encoding/binary"
	"math/bits"
	"path/filepath"
	"strings"
)

// Match the Rust catalog's Path and bool Hash inputs on 64-bit Unix hosts.
// A row changes identity when an install moves or its enabled flag changes.
func skillRowKey(installs []skillInstall) uint64 {
	var payload []byte
	for _, install := range installs {
		var lengths uint64
		for i, part := range strings.Split(filepath.ToSlash(install.Dir), "/") {
			if part == "" || (part == "." && i > 0) {
				continue
			}
			payload = append(payload, part...)
			lengths = bits.RotateLeft64(lengths+uint64(len(part)), -2)
		}
		payload = binary.LittleEndian.AppendUint64(payload, lengths)
		if install.Enabled {
			payload = append(payload, 1)
		} else {
			payload = append(payload, 0)
		}
	}
	return rustCatalogHash(payload)
}

// DefaultHasher::new uses SipHash-1-3 with zero keys for deterministic IDs.
func rustCatalogHash(data []byte) uint64 {
	a, b, c, d := uint64(0x736f6d6570736575), uint64(0x646f72616e646f6d), uint64(0x6c7967656e657261), uint64(0x7465646279746573)
	round := func() {
		a += b
		b = bits.RotateLeft64(b, 13) ^ a
		a = bits.RotateLeft64(a, 32)
		c += d
		d = bits.RotateLeft64(d, 16) ^ c
		a += d
		d = bits.RotateLeft64(d, 21) ^ a
		c += b
		b = bits.RotateLeft64(b, 17) ^ c
		c = bits.RotateLeft64(c, 32)
	}
	mix := func(word uint64) { d ^= word; round(); a ^= word }
	tail := uint64(len(data)) << 56
	for len(data) >= 8 {
		mix(binary.LittleEndian.Uint64(data))
		data = data[8:]
	}
	for i, v := range data {
		tail |= uint64(v) << (8 * i)
	}
	mix(tail)
	c ^= 0xff
	for range 3 {
		round()
	}
	return a ^ b ^ c ^ d
}
